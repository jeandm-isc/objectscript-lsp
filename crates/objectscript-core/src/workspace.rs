use crate::common::{
    build_method_calls, build_method_calls_from_unresolved, find_class_definition,
    find_routine_definition, generic_exit_statements, generic_skipping_statements,
    get_class_name_from_root, get_node_children, get_routine_name_from_root,
    get_string_at_byte_range, initial_build_routine_scope_tree, initial_build_scope_tree,
    print_statements_exit_method_overrides_fn, refactor_conditionals, refactor_for_statements,
};
use crate::config::Config;
use crate::dependency_tracker::{ClassDependencyRef, ClassDependencyTracker, MethodCallSite};
use crate::document::Document;
use crate::global_semantic::GlobalSemanticModel;
use crate::local_semantic::LocalSemanticModel;
use crate::override_index::OverrideIndex;
use crate::parse_structures::{
    Class, ClassId, FileType, Language, LocalSemanticModelId, Oref, PrivateMethodId,
    PrivateProcedureId, PrivateSubroutineId, PublicMethodId, PublicMethodRef, PublicProcedureId,
    PublicSubroutineId, RefactorLevel, Routine, RoutineId, VarType, Variable,
};
use crate::routine::{refactor_old_dotted_do_commands, subroutine_body_nodes};
use crate::scope_structures::{
    ClassGlobalSymbolId, MethodGlobalSymbol, MethodGlobalSymbolId, ProcedureGlobalSymbolId,
    RoutineGlobalSymbolId, SubroutineGlobalSymbolId, VariableGlobalSymbolId,
};
use crate::scope_tree::ScopeTree;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tower_lsp::lsp_types::Url;
use tree_sitter::{Node, Parser, Point, Range, Tree};
use tree_sitter_objectscript::LANGUAGE_OBJECTSCRIPT_UDL;
use tree_sitter_objectscript_routine::LANGUAGE_OBJECTSCRIPT_ROUTINE;
use tree_sitter_xml::LANGUAGE_XML;

pub struct WorkspaceParsers {
    pub routine: Mutex<Parser>,
    pub cls: Mutex<Parser>,
    pub xml: Mutex<Parser>,
}

impl Debug for WorkspaceParsers {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}

impl WorkspaceParsers {
    /// Construct a `WorkspaceParsers` with ObjectScript grammars initialized.
    ///
    /// - `cls` uses `LANGUAGE_OBJECTSCRIPT_UDL`
    /// - `routine` uses `LANGUAGE_OBJECTSCRIPT_ROUTINE`
    /// - `xml` uses `LANGUAGE_XML`
    ///
    /// Panics if either grammar fails to load (intended to fail-fast during startup).
    pub fn new() -> Self {
        let mut cls_parser = Parser::new();
        cls_parser
            .set_language(&LANGUAGE_OBJECTSCRIPT_UDL.into())
            .expect("Error loading ObjectScript UDL grammar");

        let mut routine_parser = Parser::new();
        routine_parser
            .set_language(&LANGUAGE_OBJECTSCRIPT_ROUTINE.into())
            .expect("Error loading ObjectScript routine grammar");

        let mut xml_parser = Parser::new();
        xml_parser
            .set_language(&LANGUAGE_XML.into())
            .expect("Error loading XML grammar");

        Self {
            routine: Mutex::new(routine_parser),
            cls: Mutex::new(cls_parser),
            xml: Mutex::new(xml_parser),
        }
    }
}

/// Stores all workspace-wide state needed to serve LSP features.
///
/// `ProjectData` is the in-memory “database” for a single workspace: it owns the
/// current configuration, parsed documents, semantic models, and symbol indexes
/// used for lookups like go-to-definition, references, and override resolution.
///
#[derive(Debug)]
pub struct ProjectData {
    /// Stores the User Settings for this Workspace.
    pub config: Config,
    /// Maps Url -> Document for each `.cls`, `.mac`, and `.inc` document in this Workspace.
    pub documents: HashMap<Url, Document>,
    /// Stores all semantic information for this Workspace.
    pub global_semantic_model: GlobalSemanticModel,
    /// Maps class name -> ClassId(index) for each class in this workspace.
    pub classes: HashMap<String, ClassId>,
    /// Maps routine name -> RoutineId(index) for each routine in this workspace.
    pub routines: HashMap<String, RoutineId>,
    /// Maps Oref Name -> another hashmap which maps Class name -> a list of VariableGlobalSymbolId for that oref (as oref definitions are all variable definitions as well).
    pub pub_oref_defs: HashMap<String, HashMap<String, Vec<VariableGlobalSymbolId>>>,
    /// Maps Oref Name -> another hashmap which maps Routine name -> a list of VariableGlobalSymbolId for that oref.
    pub routine_pub_oref_defs: HashMap<String, HashMap<String, Vec<VariableGlobalSymbolId>>>,
    /// Maps class name -> ClassGlobalSymbolId(Index) for each class in this workspace.
    pub class_defs: HashMap<String, ClassGlobalSymbolId>,
    /// Maps routine name -> RoutineGlobalSymbolId(Index) for each routine in this workspace.
    pub routine_defs: HashMap<String, RoutineGlobalSymbolId>,
    /// Maps Class Name -> another hashmap which maps Method Name -> MethodGlobalSymbolId for all public methods
    pub pub_method_defs: HashMap<String, HashMap<String, MethodGlobalSymbolId>>,
    /// Maps Routine Name -> another hashmap which maps Procedure Name -> ProcedureGlobalSymbolId for all public procedures.
    pub pub_procedure_defs: HashMap<String, HashMap<String, ProcedureGlobalSymbolId>>,
    /// Maps Routine Name -> another hashmap which maps Subroutine Name -> SubroutineGlobalSymbolId for all public subroutines.
    pub pub_subroutine_defs: HashMap<String, HashMap<String, SubroutineGlobalSymbolId>>,
    /// Maps Var Name -> another hashmap which maps Class name -> a list of VariableGlobalSymbolId for that variable.
    pub pub_var_defs: HashMap<String, HashMap<String, Vec<VariableGlobalSymbolId>>>,
    /// Maps Var Name -> another hashmap which maps Routine name -> a list of VariableGlobalSymbolId for that variable.
    pub routine_pub_var_defs: HashMap<String, HashMap<String, Vec<VariableGlobalSymbolId>>>,
    /// Holds the OverrideIndex for the workspace.
    pub override_index: OverrideIndex,
    /// Stores resolved dependency summaries keyed by class id.
    pub dependency_trackers: HashMap<ClassId, ClassDependencyTracker>,
}

/// Concurrency wrapper for a workspace’s state and parsers.
///
/// `ProjectState` holds the project root path and a lock-protected `ProjectData`,
/// along with Tree-sitter parsers shared across requests. This is the primary
/// entry point for workspace-level operations (open/update/index).
#[derive(Debug)]
pub struct ProjectState {
    /// Workspace root path (set once during initialize()).
    pub project_root_path: OnceLock<Option<PathBuf>>,
    /// Lock-protected workspace data (documents, semantics, symbols, indexes).
    pub data: RwLock<ProjectData>,
    /// Reusable parsers for `.cls` and routine files.
    pub parsers: WorkspaceParsers,
}

impl ProjectData {
    /// Return basic immutable snapshot information for a document.
    ///
    /// Produces `(file_type, content, version, tree)` for the document at `url`. The text and tree
    /// are cloned so callers can use them without holding a borrow on `ProjectData`.
    ///
    /// Returns `None` if the document is not currently tracked.
    pub fn get_document_info(&self, url: &Url) -> Option<(FileType, String, i32, Tree)> {
        let Some(document) = self.get_document(url) else {
            generic_exit_statements("ProjectData", "get_document_info");
            return None;
        };
        let curr_version = document.version.unwrap_or(0);
        let current_text = document.content.clone();
        let curr_tree = document.tree.clone();
        Some((
            document.file_type.clone(),
            current_text,
            curr_version,
            curr_tree,
        ))
    }

    pub fn get_document_from_routine_name(
        &self,
        routine_name: String,
    ) -> Option<(FileType, String, i32, Tree)> {
        for document in self.documents.values() {
            if document.routine_name == Some(routine_name.clone()) {
                let curr_version = document.version.unwrap_or(0);
                let current_text = document.content.clone();
                let curr_tree = document.tree.clone();
                return Some((
                    document.file_type.clone(),
                    current_text,
                    curr_version,
                    curr_tree,
                ));
            }
        }
        None
    }

    /// Add a document only if it is not already present.
    /// Returns true if the document was present, false otherwise.
    pub fn add_document_if_absent(
        &mut self,
        url: Url,
        code: String,
        tree: Tree,
        filetype: FileType,
        class_name: Option<String>,
        routine_name: Option<String>,
        version: Option<i32>,
    ) -> bool {
        if self.documents.contains_key(&url) {
            eprintln!("Document already exists for file at :{:?}", url.path());
            return true;
        }
        self.add_document(url, code, tree, filetype, class_name, routine_name, version);
        false
    }

    pub fn refactor_document(&self, url: &Url, refactor_level: RefactorLevel) -> Option<String> {
        let (filetype, content) = {
            let Some(document) = self.get_document(url) else {
                eprintln!(
                    "Tried to refactor document {:?}, but it does not exist ",
                    url.path()
                );
                return None;
            };
            (document.file_type.clone(), document.content.clone())
        };
        if filetype == FileType::Xml {
            return None;
        }
        let updated_content = match refactor_level {
            RefactorLevel::DoCommands => {
                if filetype != FileType::Routine {
                    return None;
                }
                refactor_old_dotted_do_commands(content.as_str())
            }
            RefactorLevel::Conditionals => {
                refactor_conditionals(content.as_str(), filetype.clone())
            }
            RefactorLevel::ForCommands => {
                refactor_for_statements(content.as_str(), filetype.clone())
            }
            RefactorLevel::All => {
                let content_after_do_refactor = if filetype == FileType::Routine {
                    refactor_old_dotted_do_commands(content.as_str())
                } else {
                    content.clone()
                };
                let content_after_if_refactor =
                    refactor_conditionals(content_after_do_refactor.as_str(), filetype.clone());
                refactor_for_statements(content_after_if_refactor.as_str(), filetype.clone())
            }
        };
        if content == updated_content.as_str() {
            None
        } else {
            Some(updated_content)
        }
    }

    pub fn refactor(&self, refactor_level: RefactorLevel) -> Vec<(String, Url)> {
        let mut changed = Vec::new();
        let urls: Vec<&Url>;
        if refactor_level == RefactorLevel::DoCommands {
            urls = self
                .documents
                .iter()
                .filter_map(|(url, document)| {
                    (document.file_type == FileType::Routine).then_some(url)
                })
                .collect();
        } else {
            urls = self.documents.keys().collect();
        }
        for url in urls {
            let Some(refactored) = self.refactor_document(url, refactor_level) else {
                continue;
            };
            changed.push((refactored, url.clone()));
        }
        changed
    }

    /// Parse and register a new document, initializing semantic + symbol state for `.cls` files.
    ///
    /// For class files (`FileType::Cls`), this:
    /// - Extracts the class definition/range
    /// - Builds an initial `Class` and method list from the tree-sitter tree
    /// - Creates a `ClassGlobalSymbol`, `ScopeTree`, and `Document`
    /// - Adds public methods into the global semantic model and method symbol tables
    /// - Adds private methods into the local semantic model and scope tree symbols
    /// - Registers class ids and local semantic model ids for later rebuilds
    ///
    /// Non-CLS file types are currently ignored by this function.
    pub fn add_document(
        &mut self,
        url: Url,
        code: String,
        tree: Tree,
        filetype: FileType,
        class_name: Option<String>,
        routine_name: Option<String>,
        version: Option<i32>,
    ) {
        if filetype == FileType::Xml {
            let document = Document::new(
                code,
                tree,
                filetype,
                None,
                None,
                ScopeTree::new_empty_document(),
                version,
            );
            self.documents.insert(url, document);
            return;
        }

        if filetype == FileType::Routine {
            let Some(routine_name) = routine_name else {
                eprintln!(
                    "Warning: missing routine name while adding routine document for: {}",
                    url.path()
                );
                generic_exit_statements("ProjectData", "add_document");
                return;
            };

            let routine_range = find_routine_definition(tree.root_node())
                .map(|node| node.range())
                .unwrap_or_else(|| tree.root_node().range());
            let content = code.as_str();
            let mut local_semantic_model = LocalSemanticModel::new();
            let mut gsm_procedures = Vec::new();
            let mut gsm_subroutines = Vec::new();
            let mut routine = Routine::new(routine_name.clone());
            let (procedures, subroutines) = routine.initial_build(tree.root_node(), content);
            let routine_symbol_id = self.global_semantic_model.new_routine_symbol(
                routine_name.clone(),
                routine_range,
                url.clone(),
            );
            let scope_tree = initial_build_routine_scope_tree(tree.clone(), routine_symbol_id);
            let mut document = Document::new(
                code,
                tree,
                filetype,
                None,
                Some(routine_name.clone()),
                scope_tree,
                version,
            );

            for (procedure, range) in procedures {
                let procedure_name = procedure.name.clone();
                if procedure.is_public {
                    let procedure_id = PublicProcedureId(gsm_procedures.len());
                    gsm_procedures.push(procedure);
                    routine
                        .public_procedures
                        .insert(procedure_name.clone(), procedure_id);
                    let Some(procedure_symbol_id) =
                        self.global_semantic_model.new_procedure_symbol(
                            procedure_name.clone(),
                            range,
                            url.clone(),
                            routine_symbol_id,
                        )
                    else {
                        generic_skipping_statements(
                            "add_document",
                            procedure_name.as_str(),
                            "Procedure Symbol Named",
                        );
                        continue;
                    };
                    self.pub_procedure_defs
                        .entry(routine_name.clone())
                        .or_insert_with(HashMap::new)
                        .insert(procedure_name.clone(), procedure_symbol_id);
                } else {
                    let procedure_id = local_semantic_model.new_procedure(procedure);
                    routine
                        .private_procedures
                        .insert(procedure_name.clone(), procedure_id);
                    document
                        .scope_tree
                        .new_procedure_symbol(procedure_name.clone(), range);
                }
            }

            for (subroutine, range) in subroutines {
                let subroutine_name = subroutine.name.clone();
                if subroutine.is_public {
                    let subroutine_id = PublicSubroutineId(gsm_subroutines.len());
                    gsm_subroutines.push(subroutine);
                    routine
                        .public_subroutines
                        .insert(subroutine_name.clone(), subroutine_id);
                    let Some(subroutine_symbol_id) =
                        self.global_semantic_model.new_subroutine_symbol(
                            subroutine_name.clone(),
                            range,
                            url.clone(),
                            routine_symbol_id,
                        )
                    else {
                        generic_skipping_statements(
                            "add_document",
                            subroutine_name.as_str(),
                            "Subroutine Symbol Named",
                        );
                        continue;
                    };
                    self.pub_subroutine_defs
                        .entry(routine_name.clone())
                        .or_insert_with(HashMap::new)
                        .insert(subroutine_name.clone(), subroutine_symbol_id);
                } else {
                    let subroutine_id = local_semantic_model.new_subroutine(subroutine);
                    routine
                        .private_subroutines
                        .insert(subroutine_name.clone(), subroutine_id);
                    document
                        .scope_tree
                        .new_subroutine_symbol(subroutine_name.clone(), range);
                }
            }

            let routine_id = self.global_semantic_model.new_routine(routine);
            for procedure in gsm_procedures {
                self.global_semantic_model
                    .new_procedure(procedure, routine_id);
            }
            for subroutine in gsm_subroutines {
                self.global_semantic_model
                    .new_subroutine(subroutine, routine_id);
            }

            self.routines.insert(routine_name.clone(), routine_id);
            let local_semantic_id = self
                .global_semantic_model
                .new_local_semantic(local_semantic_model);
            document.local_semantic_model_id = Some(local_semantic_id);
            document.routine_id = Some(routine_id);
            self.documents.insert(url.clone(), document);
            self.routine_defs
                .insert(routine_name.clone(), routine_symbol_id);
            return;
        }
        if matches!(filetype.clone(), FileType::Cls) {
            let Some(class_name) = class_name else {
                eprintln!(
                    "Warning: missing class name while adding cls document for url: {}",
                    url.path()
                );
                generic_exit_statements("ProjectData", "add_document");
                return;
            };
            let Some(node) = find_class_definition(tree.root_node()) else {
                generic_exit_statements("ProjectData", "add_document");
                return;
            };
            let class_range = node.range();
            let content = code.as_str();
            // create class struct
            let mut local_semantic_model = LocalSemanticModel::new();
            // build vec of public methods to add to gsm at the end
            let mut gsm_methods = Vec::new();
            let mut class = Class::new(class_name.clone());
            let methods = class.initial_build(node, content);
            let class_symbol_id = self.global_semantic_model.new_class_symbol(
                class_name.clone(),
                class_range,
                url.clone(),
            );
            let scope_tree = initial_build_scope_tree(tree.clone(), class_symbol_id);
            let mut document = Document::new(
                code,
                tree,
                filetype,
                Some(class_name.clone()),
                None,
                scope_tree,
                version,
            );

            // class id dne yet, because it gets added after. instead, we can just create the method ids here
            for (method, range) in methods {
                let method_name = method.name.clone();
                if method.is_public {
                    // add method to global semantic model
                    let method_id = PublicMethodId(gsm_methods.len());
                    gsm_methods.push(method);
                    // add methodId to class public methods field
                    class.public_methods.insert(method_name.clone(), method_id);
                    // creates method global symbol in global semantic model
                    let Some(method_symbol_id) = self.global_semantic_model.new_method_symbol(
                        method_name.clone(),
                        range,
                        url.clone(),
                        class_symbol_id,
                    ) else {
                        generic_skipping_statements(
                            "add_document",
                            method_name.as_str(),
                            "Method Symbol Named",
                        );
                        continue;
                    };
                    // add method symbol
                    self.pub_method_defs
                        .entry(class_name.clone())
                        .or_insert_with(HashMap::new)
                        .insert(method_name.clone(), method_symbol_id);
                } else {
                    // add method to local semantic model
                    let method_id = local_semantic_model.new_method(method);
                    // add methodId to class private methods field
                    class.private_methods.insert(method_name.clone(), method_id);
                    // find current scope and build symbol and add it to the scope
                    // this creates the symbol and adds the symbol id to the scope tree
                    document
                        .scope_tree
                        .new_method_symbol(method_name.clone(), range);
                }
            }
            // add class to global semantic model
            let class_id = self.global_semantic_model.new_class(class);
            for method in gsm_methods {
                self.global_semantic_model.new_method(method, class_id);
            }

            // add class id corresponding to class struct
            self.classes.insert(class_name.clone(), class_id);

            let local_semantic_id = self
                .global_semantic_model
                .new_local_semantic(local_semantic_model);
            // this creates the symbol and adds the symbol id to the scope tree
            document.local_semantic_model_id = Some(local_semantic_id);
            document.class_id = Some(class_id);
            self.documents.insert(url.clone(), document);
            self.class_defs.insert(class_name.clone(), class_symbol_id);
        }
    }

    /// Update a tracked document after text edits or reparse.
    ///
    /// This function:
    /// - Re-parses/derives the current class name from the new `tree` + `content`
    /// - Rebuilds the document's scope tree
    /// - Clears old symbol/semantic state for the document (class/method/variable symbols, local model)
    /// - Rebuilds class + method headers into semantic models (`rebuild_semantics`)
    /// - Updates the stored `Document` fields (content/tree/version/type/name)
    /// - Recomputes imports, inheritance, overrides, calls, and variables for the project
    pub fn update_document(
        &mut self,
        url: Url,
        tree: Tree,
        file_type: FileType,
        version: i32,
        content: &str,
    ) {
        if file_type == FileType::Xml {
            let Some(document) = self.get_document_mut(&url) else {
                generic_exit_statements("ProjectData", "update_document");
                return;
            };
            document.version = Some(version);
            document.file_type = file_type;
            document.tree = tree;
            document.content = content.to_string();
            document.class_name = None;
            document.routine_name = None;
            document.class_id = None;
            document.routine_id = None;
            document.local_semantic_model_id = None;
            document.scope_tree = ScopeTree::new_empty_document();
            return;
        }

        if file_type == FileType::Routine {
            let Some(routine_name) =
                get_routine_name_from_root(content, tree.root_node(), Path::new(url.path()))
            else {
                eprintln!(
                    "Warning: Failed to get routine name from root node for file with content: {:?}",
                    content
                );
                generic_exit_statements("ProjectData", "update_document");
                return;
            };

            let (routine_symbol_id, routine_id, local_semantic_id, old_routine_name) = {
                let Some(doc) = self.get_document(&url) else {
                    generic_exit_statements("ProjectData", "update_document");
                    return;
                };
                let Some(routine_id) = doc.routine_id else {
                    generic_exit_statements("ProjectData", "update_document");
                    return;
                };
                let Some(local_semantic_model_id) = doc.local_semantic_model_id else {
                    generic_exit_statements("ProjectData", "update_document");
                    return;
                };
                let Some(old_routine_name) = doc.routine_name.clone() else {
                    generic_exit_statements("ProjectData", "update_document");
                    return;
                };
                let Some(routine_symbol_id) = doc.scope_tree.routine_def else {
                    generic_exit_statements("ProjectData", "update_document");
                    return;
                };
                (
                    routine_symbol_id,
                    routine_id,
                    local_semantic_model_id,
                    old_routine_name,
                )
            };

            {
                let Some(doc) = self.get_document_mut(&url) else {
                    generic_exit_statements("ProjectData", "update_document");
                    return;
                };
                doc.scope_tree = initial_build_routine_scope_tree(tree.clone(), routine_symbol_id);
            }

            self.global_semantic_model
                .remove_routine_document_symbols(routine_symbol_id);
            self.global_semantic_model.reset_routine_doc_semantics(
                routine_id,
                routine_name.clone(),
                local_semantic_id,
            );

            self.routine_defs.remove(&old_routine_name);
            self.pub_procedure_defs.remove(&old_routine_name);
            self.pub_subroutine_defs.remove(&old_routine_name);
            self.routines.remove(&old_routine_name);

            self.routines.insert(routine_name.clone(), routine_id);
            self.routine_defs
                .insert(routine_name.clone(), routine_symbol_id);

            for (_, routine_map) in &mut self.routine_pub_var_defs {
                routine_map.remove(&old_routine_name);
            }
            for (_, routine_map) in &mut self.routine_pub_oref_defs {
                routine_map.remove(&old_routine_name);
            }

            self.rebuild_routine_semantics(
                url.clone(),
                tree.root_node(),
                content,
                routine_id,
                routine_symbol_id,
                local_semantic_id,
                routine_name.clone(),
                file_type.clone(),
            );

            {
                let Some(document) = self.get_document_mut(&url) else {
                    generic_exit_statements("ProjectData", "update_document");
                    return;
                };
                document.version = Some(version);
                document.file_type = file_type;
                document.tree = tree;
                document.content = content.to_string();
                document.class_name = None;
                document.routine_name = Some(routine_name);
                document.class_id = None;
                document.routine_id = Some(routine_id);
            }

            self.build_inheritance_and_variables(Some(url), Vec::new());
            return;
        }
        // println!("---------------------------------");
        // println!("Before Update:");
        // println!("---------------------------------");
        // println!("Public Variables: {:#?}", self.pub_var_defs);
        // println!("Variable Defs in GSM: {:#?}", self.global_semantic_model.variable_defs);
        // println!("Class Name -> ID {:#?}", self.class_defs);
        let Some(class_name) = get_class_name_from_root(content, tree.root_node()) else {
            eprintln!("Warning: Failed to get class name from root node for file with the following content: {:?}", content);
            generic_exit_statements("ProjectData", "update_document");
            return;
        };

        let (class_symbol_id, class_id, local_semantic_id, old_class_name) = {
            let Some(doc) = self.get_document(&url) else {
                generic_exit_statements("ProjectData", "update_document");
                return;
            };
            let Some(class_id) = doc.class_id else {
                eprintln!(
                    "Error: Cannot update document, no class id found in document for url: {}",
                    url.path()
                );
                generic_exit_statements("ProjectData", "update_document");
                return;
            };

            let Some(local_semantic_model_id) = doc.local_semantic_model_id else {
                eprintln!(
                    "Warning: No local_semantic_model_id found in document for url: {}",
                    url.path()
                );
                generic_exit_statements("ProjectData", "update_document");
                return;
            };
            let Some(old_class_name) = doc.class_name.clone() else {
                eprintln!(
                    "Error: Cannot update cls document without class name for url: {}",
                    url.path()
                );
                generic_exit_statements("ProjectData", "update_document");
                return;
            };
            let Some(class_symbol_id) = doc.scope_tree.class_def else {
                eprintln!(
                    "Error: Cannot update cls document without class symbol id for url: {}",
                    url.path()
                );
                generic_exit_statements("ProjectData", "update_document");
                return;
            };
            (
                class_symbol_id,
                class_id,
                local_semantic_model_id,
                old_class_name,
            )
        };

        // Update scope tree
        {
            let Some(doc) = self.get_document_mut(&url) else {
                generic_exit_statements("ProjectData", "update_document");
                return;
            };
            doc.scope_tree = initial_build_scope_tree(tree.clone(), class_symbol_id);
        }

        // Clear semantics
        self.global_semantic_model
            .remove_document_symbols(class_symbol_id);
        self.global_semantic_model.reset_doc_semantics(
            class_id,
            class_name.clone(),
            local_semantic_id,
        );

        self.class_defs.remove(&old_class_name);
        self.pub_method_defs.remove(&old_class_name);
        self.classes.remove(&old_class_name);

        self.classes.insert(class_name.clone(), class_id);
        self.class_defs.insert(class_name.clone(), class_symbol_id);

        {
            for (_, class_map) in &mut self.pub_var_defs {
                if class_map.contains_key(&old_class_name) {
                    class_map.remove(&old_class_name);
                }
            }
            for (_, class_map) in &mut self.pub_oref_defs {
                if class_map.contains_key(&old_class_name) {
                    class_map.remove(&old_class_name);
                }
            }
        }

        let Some(node) = tree
            .root_node()
            .named_child(tree.root_node().named_child_count().saturating_sub(1) as u32)
        else {
            eprintln!(
                "Failed to get class definition node from tree for content {:?}",
                content
            );
            generic_exit_statements("ProjectData", "update_document");
            return;
        };

        // Rebuild semantics (no document borrow alive here)
        self.rebuild_semantics(
            url.clone(),
            node,
            content,
            class_id,
            class_symbol_id,
            local_semantic_id,
            class_name.clone(),
            file_type.clone(),
        );

        // Update document fields in another short mutable borrow
        {
            let Some(document) = self.get_document_mut(&url) else {
                generic_exit_statements("ProjectData", "update_document");
                return;
            };
            document.version = Some(version);
            document.file_type = file_type;
            document.tree = tree;
            document.content = content.to_string();
            document.class_name = Some(class_name);
            document.routine_name = None;
            document.routine_id = None;
        }

        // Recompute inheritance/override/calls/vars
        self.build_inheritance_and_variables(Some(url), Vec::new());
    }

    /// Rebuild class + method header semantics for a document after a reparse.
    ///
    /// This reconstructs the `Class` for `class_id` from the given class definition `node`, then:
    /// - Updates the class symbol (name/range/url)
    /// - Re-registers public methods and method symbols into the global semantic model
    /// - Re-registers private methods into the local semantic model and scope tree
    /// - Replaces the class slot in the global semantic model at `class_id`
    ///
    /// Note: This function does not rebuild statement-level variables/calls; those are handled by
    /// `build_inheritance_and_variables`.
    pub fn rebuild_semantics(
        &mut self,
        url: Url,
        node: Node,
        content: &str,
        class_id: ClassId,
        class_symbol_id: ClassGlobalSymbolId,
        local_semantic_model_id: LocalSemanticModelId,
        class_name: String,
        file_type: FileType,
    ) {
        if file_type != FileType::Cls {
            eprintln!("File Type not yet implemented");
            generic_exit_statements("ProjectData", "rebuild_semantics");
            return;
        }
        // build vec of public methods to add to gsm at the end
        let mut gsm_methods = Vec::new();
        let mut lsm_methods = Vec::new();
        // Create a new class, will reassign the class at class_id to this new class.
        let mut class = Class::new(class_name.clone());
        let methods = class.initial_build(node, content);
        self.global_semantic_model.update_class_symbol(
            class_name.clone(),
            node.range(),
            url.clone(),
            class_symbol_id,
        );
        // class id dne yet, because it gets added after. instead, we can just create the method ids here
        for (method, range) in methods {
            let method_name = method.name.clone();
            if method.is_public {
                // add method to global semantic model
                let method_id = PublicMethodId(gsm_methods.len());
                gsm_methods.push(method);
                let Some(method_symbol_id) = self.global_semantic_model.new_method_symbol(
                    method_name.clone(),
                    range,
                    url.clone(),
                    class_symbol_id,
                ) else {
                    generic_skipping_statements(
                        "rebuild_semantics",
                        method_name.as_str(),
                        "Method Symbol for method named",
                    );
                    continue;
                };
                // add method symbol
                self.pub_method_defs
                    .entry(class_name.clone())
                    .or_insert_with(HashMap::new)
                    .insert(method_name.clone(), method_symbol_id);
                // add methodId to class public methods field
                class.public_methods.insert(method_name.clone(), method_id);
            } else {
                // add method to local semantic model
                let method_id = PrivateMethodId(lsm_methods.len());
                lsm_methods.push(method);
                // add methodId to class private methods field
                class.private_methods.insert(method_name.clone(), method_id);
                // find current scope and build symbol and add it to the scope
                let Some(document) = self.get_document_mut(&url) else {
                    generic_exit_statements("ProjectData", "rebuild_semantics");
                    return;
                };
                document
                    .scope_tree
                    .new_method_symbol(method_name.clone(), range);
            }
        }

        if let Some(slot) = self.global_semantic_model.classes.get_mut(class_id.0) {
            *slot = class;
        } else {
            eprintln!(
                "Warning: tried to assign class to classes vec in global semantic model, but index {:?} is out of bounds (len={})",
                class_id.0,
                self.global_semantic_model.classes.len()
            );
            generic_exit_statements("ProjectData", "rebuild_semantics");
            return;
        }

        for method in gsm_methods {
            self.global_semantic_model.new_method(method, class_id);
        }

        let Some(local_semantic_model) = self
            .global_semantic_model
            .get_local_semantic_mut(local_semantic_model_id)
        else {
            generic_exit_statements("ProjectData", "rebuild_semantics");
            return;
        };
        for method in lsm_methods {
            local_semantic_model.new_method(method);
        }
        local_semantic_model.active = true;
        let Some(doc) = self.get_document_mut(&url) else {
            generic_exit_statements("ProjectData", "rebuild_semantics");
            return;
        };
        // this creates the symbol and adds the symbol id to the scope tree
        doc.local_semantic_model_id = Some(local_semantic_model_id);
        doc.class_id = Some(class_id);
    }

    pub fn rebuild_routine_semantics(
        &mut self,
        url: Url,
        node: Node,
        content: &str,
        routine_id: RoutineId,
        routine_symbol_id: RoutineGlobalSymbolId,
        local_semantic_model_id: LocalSemanticModelId,
        routine_name: String,
        file_type: FileType,
    ) {
        if file_type != FileType::Routine {
            generic_exit_statements("ProjectData", "rebuild_routine_semantics");
            return;
        }

        let mut gsm_procedures = Vec::new();
        let mut gsm_subroutines = Vec::new();
        let mut lsm_procedures = Vec::new();
        let mut lsm_subroutines = Vec::new();
        let mut routine = Routine::new(routine_name.clone());
        let (procedures, subroutines) = routine.initial_build(node, content);

        let routine_range = find_routine_definition(node)
            .map(|routine_definition| routine_definition.range())
            .unwrap_or_else(|| node.range());
        self.global_semantic_model.update_routine_symbol(
            routine_name.clone(),
            routine_range,
            url.clone(),
            routine_symbol_id,
        );

        for (procedure, range) in procedures {
            let procedure_name = procedure.name.clone();
            if procedure.is_public {
                let procedure_id = PublicProcedureId(gsm_procedures.len());
                gsm_procedures.push(procedure);
                let Some(procedure_symbol_id) = self.global_semantic_model.new_procedure_symbol(
                    procedure_name.clone(),
                    range,
                    url.clone(),
                    routine_symbol_id,
                ) else {
                    generic_skipping_statements(
                        "rebuild_routine_semantics",
                        procedure_name.as_str(),
                        "Procedure Symbol",
                    );
                    continue;
                };
                self.pub_procedure_defs
                    .entry(routine_name.clone())
                    .or_insert_with(HashMap::new)
                    .insert(procedure_name.clone(), procedure_symbol_id);
                routine
                    .public_procedures
                    .insert(procedure_name.clone(), procedure_id);
            } else {
                let procedure_id = PrivateProcedureId(lsm_procedures.len());
                lsm_procedures.push(procedure);
                routine
                    .private_procedures
                    .insert(procedure_name.clone(), procedure_id);
                let Some(document) = self.get_document_mut(&url) else {
                    generic_exit_statements("ProjectData", "rebuild_routine_semantics");
                    return;
                };
                document
                    .scope_tree
                    .new_procedure_symbol(procedure_name.clone(), range);
            }
        }

        for (subroutine, range) in subroutines {
            let subroutine_name = subroutine.name.clone();
            if subroutine.is_public {
                let subroutine_id = PublicSubroutineId(gsm_subroutines.len());
                gsm_subroutines.push(subroutine);
                let Some(subroutine_symbol_id) = self.global_semantic_model.new_subroutine_symbol(
                    subroutine_name.clone(),
                    range,
                    url.clone(),
                    routine_symbol_id,
                ) else {
                    generic_skipping_statements(
                        "rebuild_routine_semantics",
                        subroutine_name.as_str(),
                        "Subroutine Symbol",
                    );
                    continue;
                };
                self.pub_subroutine_defs
                    .entry(routine_name.clone())
                    .or_insert_with(HashMap::new)
                    .insert(subroutine_name.clone(), subroutine_symbol_id);
                routine
                    .public_subroutines
                    .insert(subroutine_name.clone(), subroutine_id);
            } else {
                let subroutine_id = PrivateSubroutineId(lsm_subroutines.len());
                lsm_subroutines.push(subroutine);
                routine
                    .private_subroutines
                    .insert(subroutine_name.clone(), subroutine_id);
                let Some(document) = self.get_document_mut(&url) else {
                    generic_exit_statements("ProjectData", "rebuild_routine_semantics");
                    return;
                };
                document
                    .scope_tree
                    .new_subroutine_symbol(subroutine_name.clone(), range);
            }
        }

        if let Some(slot) = self.global_semantic_model.routines.get_mut(routine_id.0) {
            *slot = routine;
        } else {
            generic_exit_statements("ProjectData", "rebuild_routine_semantics");
            return;
        }

        for procedure in gsm_procedures {
            self.global_semantic_model
                .new_procedure(procedure, routine_id);
        }
        for subroutine in gsm_subroutines {
            self.global_semantic_model
                .new_subroutine(subroutine, routine_id);
        }

        let Some(local_semantic_model) = self
            .global_semantic_model
            .get_local_semantic_mut(local_semantic_model_id)
        else {
            generic_exit_statements("ProjectData", "rebuild_routine_semantics");
            return;
        };
        for procedure in lsm_procedures {
            local_semantic_model.new_procedure(procedure);
        }
        for subroutine in lsm_subroutines {
            local_semantic_model.new_subroutine(subroutine);
        }
        local_semantic_model.active = true;

        let Some(doc) = self.get_document_mut(&url) else {
            generic_exit_statements("ProjectData", "rebuild_routine_semantics");
            return;
        };
        doc.local_semantic_model_id = Some(local_semantic_model_id);
        doc.routine_id = Some(routine_id);
    }

    /// Compute imports, inheritance, override resolution, call sites, and variable symbols.
    ///
    /// If `only` is provided, only that document is scanned for import/extends changes; the
    /// inheritance/override index is still rebuilt globally, and method calls/variables are
    /// recomputed for all classes in the semantic model.
    pub fn build_inheritance_and_variables(&mut self, only: Option<Url>, exclude: Vec<Url>) {
        let only_for_routines = only.clone();
        let exclude_for_routines = exclude.clone();
        let mut indices_to_exclude = Vec::new();
        // Which documents should update imports/extends?
        if let Some(url) = only {
            if exclude.contains(&url) {
                eprintln!("Error: Url specified as only one to change is also included in the exclude field.");
                generic_exit_statements("ProjectData", "build_inheritance_and_variables");
                return;
            }
            let Some((document_file_type, document_class_id)) = self
                .documents
                .get(&url)
                .map(|document| (document.file_type.clone(), document.class_id))
            else {
                eprintln!("Error: Failed to get document for url {:?}", url.path());
                generic_exit_statements("ProjectData", "build_inheritance_and_variables");
                return;
            };
            if document_file_type == FileType::Cls {
                self.recompute_imports_for_url(&url);
                self.recompute_extends_for_url(&url);
                let Some(index) = document_class_id else {
                    eprintln!(
                        "Error: Failed to get class id from document. {:?}",
                        url.path()
                    );
                    generic_exit_statements("ProjectData", "build_inheritance_and_variables");
                    return;
                };
                indices_to_exclude = (0..self.global_semantic_model.classes.len())
                    .filter(|&i| i != index.0)
                    .collect();
            } else {
                indices_to_exclude = (0..self.global_semantic_model.classes.len()).collect();
            }
        } else {
            let urls: Vec<Url> = self
                .documents
                .keys()
                .cloned()
                .into_iter()
                .filter(|url| !exclude.contains(url))
                .collect();
            for url in &urls {
                if self
                    .documents
                    .get(url)
                    .map(|document| document.file_type == FileType::Cls)
                    .unwrap_or(false)
                {
                    self.recompute_imports_for_url(url);
                    self.recompute_extends_for_url(url);
                }
            }
            for url in &exclude {
                let Some(document) = self.documents.get(url) else {
                    eprintln!("Error: Tried to get document to exclude this class from being rebuilt. Failed to get document for url {:?}", url.path());
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        url.path(),
                        "document",
                    );
                    continue;
                };
                if document.file_type != FileType::Cls {
                    continue;
                }
                let Some(index) = document.class_id else {
                    eprintln!("Error: Tried to exclude class from being rebuilt. Failed to get class id from document. {:?}", url.path());
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        document
                            .class_name
                            .as_deref()
                            .unwrap_or("<non-cls-document>"),
                        "document",
                    );
                    continue;
                };

                indices_to_exclude.push(index.0);
            }
        }

        // Recompute inheritance + override index
        self.global_semantic_model.class_keyword_inheritance();
        let idx = self.global_semantic_model.build_override_index();
        self.override_index = idx.clone();

        // need to calculate which classes to actually rebuild semantics for

        // TODO: update this
        for c in &mut self.global_semantic_model.classes {
            c.method_calls.clear();
        }

        let class_len = self.global_semantic_model.classes.len();
        let classes_map = self.classes.clone();

        for i in 0..class_len {
            let (
                class_name,
                public_method_ids,
                private_method_ids,
                is_procedure_block,
                default_language,
            ) = {
                let Some(class) = self.global_semantic_model.get_class(i) else {
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        "Couldn't find",
                        "class",
                    );
                    continue;
                };
                eprintln!(
                    "Info: Building method keyword inheritance and variables for class: {:?}",
                    class.name
                );
                let is_procedure_block = if class.is_procedure_block.is_none() {
                    false
                } else {
                    class.is_procedure_block.unwrap()
                };

                let default_language = if class.default_language.is_none() {
                    Language::Objectscript
                } else {
                    class.default_language.clone().unwrap()
                };
                (
                    class.name.clone(),
                    class.public_methods.values().cloned().collect::<Vec<_>>(),
                    class.private_methods.values().cloned().collect::<Vec<_>>(),
                    is_procedure_block,
                    default_language,
                )
            };

            if indices_to_exclude.contains(&i) {
                generic_skipping_statements(
                    "build_inheritance_and_variables",
                    class_name.as_str(),
                    "class",
                );
                continue;
            }

            let class_symbol_id = match self.class_defs.get(&class_name).copied() {
                Some(id) => id,
                None => {
                    eprintln!(
                        "Warning: Couldn't find class symbol id for class named {:?}.",
                        class_name
                    );
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        class_name.as_str(),
                        "class",
                    );
                    continue;
                }
            };
            let class_id = match self.classes.get(&class_name).copied() {
                Some(id) => id,
                None => {
                    eprintln!(
                        "Warning: Couldn't find class id for class named {:?}",
                        class_name
                    );
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        class_name.as_str(),
                        "class",
                    );
                    continue;
                }
            };

            let url = {
                let Some(class_global_symbol) = self
                    .global_semantic_model
                    .get_class_symbol(class_symbol_id.0, class_name.as_str())
                else {
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        class_name.as_str(),
                        "class",
                    );
                    continue;
                };

                class_global_symbol.url.clone()
            };

            let (content, tree, scope_tree_snapshot, local_semantic_id) = {
                let Some(document) = self.get_document(&url) else {
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        class_name.as_str(),
                        "class",
                    );
                    continue;
                };
                let content = document.content.clone();
                let tree = document.tree.clone();
                let scope_tree_snapshot = document.scope_tree.clone(); // for private method symbol lookup
                let local_semantic_id = match document.local_semantic_model_id {
                    Some(id) => id,
                    None => {
                        eprintln!(
                            "Warning: No local semantic model found in document for class named: {:?}",
                            document.class_name
                        );
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            class_name.as_str(),
                            "class",
                        );
                        continue;
                    }
                };
                (content, tree, scope_tree_snapshot, local_semantic_id)
            };
            let content = content.as_str();
            let tree_root_node = tree.root_node();

            // ---------- public methods ----------
            for pub_method_id in public_method_ids {
                // inherit class keywords if not explicitly assigned
                {
                    let Some(method) = self.global_semantic_model.get_mut_method(
                        class_id,
                        class_name.as_str(),
                        pub_method_id.0,
                    ) else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            "Couldn't Find Method",
                            "Method",
                        );
                        continue;
                    };

                    method.update_keywords(is_procedure_block, default_language.clone());
                }

                let (method_name, loc) = {
                    let Some(method) = self.global_semantic_model.get_method(
                        class_id,
                        class_name.as_str(),
                        pub_method_id.0,
                    ) else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            "Couldn't Find Method",
                            "Method",
                        );
                        continue;
                    };
                    let method_name = method.name.clone();
                    let Some(sym) = self.get_public_method_symbol(
                        class_name.as_str(),
                        method_name.as_str(),
                        class_symbol_id,
                    ) else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            method_name.as_str(),
                            "Method",
                        );
                        continue;
                    };

                    (method_name, sym.location)
                };

                let method_name = method_name.as_str();

                eprintln!(
                    "Info: Building inheritance for variables in public method {:?}",
                    method_name
                );

                let Some(method_definition_node) =
                    tree_root_node.named_descendant_for_byte_range(loc.start_byte, loc.end_byte)
                else {
                    eprintln!(
                        "Warning: Failed to get method definition node from tree: {:?}",
                        tree_root_node
                    );
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        method_name,
                        "Method",
                    );
                    continue;
                };

                let calls = build_method_calls(&class_name, method_definition_node, content);

                let new_sites: Vec<MethodCallSite> = build_method_calls_from_unresolved(
                    classes_map.clone(),
                    idx.clone(),
                    calls,
                    String::from(method_name),
                );

                self.global_semantic_model.classes[i]
                    .method_calls
                    .extend(new_sites);

                // Variables: compute first (immutable), then apply (mutable) to avoid long borrows
                let var_results = {
                    let Some(method) = self.global_semantic_model.get_method(
                        class_id,
                        class_name.as_str(),
                        pub_method_id.0,
                    ) else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            method_name,
                            "Method",
                        );
                        continue;
                    };
                    method.build_method_variables_and_ref(method_definition_node, content)
                };
                for (variable, variable_range, refs_to_other_vars, refs_to_other_methods) in
                    var_results
                {
                    let var_name = variable.name.clone();
                    let var_is_public = variable.is_public;
                    let var_is_oref = variable.is_oref;
                    let oref = if var_is_oref {
                        let oref_class_name = refs_to_other_methods
                            .iter()
                            .find(|(_, method_name)| method_name.eq_ignore_ascii_case("%new"))
                            .map(|(class_name, _)| class_name.clone());
                        match oref_class_name {
                            Some(class_name) => Some(Oref {
                                name: var_name.clone(),
                                class_id: self.classes.get(&class_name).copied(),
                                class_name,
                            }),
                            None => {
                                eprintln!(
                                    "Warning: variable {:?} is marked as oref, but no %New class call was captured",
                                    var_name
                                );
                                None
                            }
                        }
                    } else {
                        None
                    };

                    if refs_to_other_vars.contains(&var_name) {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            var_name.as_str(),
                            "Variable",
                        );
                        continue;
                    }

                    if var_is_public {
                        let var_id = self.global_semantic_model.new_variable(variable, &class_id);

                        {
                            let Some(method) = self.global_semantic_model.get_mut_method(
                                class_id,
                                class_name.as_str(),
                                pub_method_id.0,
                            ) else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            method.public_variables.insert(var_name.clone(), var_id);
                        }

                        let Some(symbol_id) = self.global_semantic_model.new_variable_symbol(
                            var_name.clone(),
                            variable_range,
                            url.clone(),
                            refs_to_other_vars.clone(),
                            class_symbol_id,
                        ) else {
                            generic_skipping_statements(
                                "build_inheritance_and_variables",
                                var_name.as_str(),
                                "Variable",
                            );
                            continue;
                        };

                        {
                            let Some(document) = self.get_document_mut(&url) else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            document.scope_tree.new_public_var_symbol(
                                var_name.clone(),
                                variable_range,
                                symbol_id,
                            );
                        }

                        if var_is_oref {
                            self.pub_oref_defs
                                .entry(var_name.clone())
                                .or_insert_with(HashMap::new)
                                .entry(class_name.clone())
                                .or_insert_with(Vec::new)
                                .push(symbol_id);
                            if let Some(oref) = oref.clone() {
                                self.global_semantic_model.new_oref(oref, &class_id);
                            }
                        }

                        self.pub_var_defs
                            .entry(var_name.clone())
                            .or_insert_with(HashMap::new)
                            .entry(class_name.clone())
                            .or_insert_with(Vec::new)
                            .push(symbol_id);
                    } else {
                        let var_id = {
                            let Some(lsm) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            lsm.new_variable(variable)
                        };

                        {
                            let Some(method) = self.global_semantic_model.get_mut_method(
                                class_id,
                                class_name.as_str(),
                                pub_method_id.0,
                            ) else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            method.private_variables.insert(var_name.clone(), var_id);
                        }

                        {
                            let Some(document) = self.get_document_mut(&url) else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            let private_symbol_id = document.scope_tree.new_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                refs_to_other_vars,
                            );
                            if var_is_oref {
                                if let Some(sym_id) = private_symbol_id {
                                    let _ = document.scope_tree.new_private_oref_symbol(
                                        var_name.clone(),
                                        variable_range,
                                        sym_id,
                                    );
                                }
                            }
                        }

                        if var_is_oref {
                            if let Some(oref) = oref {
                                let Some(lsm) = self
                                    .global_semantic_model
                                    .get_local_semantic_mut(local_semantic_id)
                                else {
                                    generic_skipping_statements(
                                        "build_inheritance_and_variables",
                                        var_name.as_str(),
                                        "Variable",
                                    );
                                    continue;
                                };
                                lsm.new_oref(oref);
                            }
                        }
                    }
                }
            }

            // ---------- private methods ----------
            for private_method_id in private_method_ids {
                {
                    // inherit class keywords if not specified in method
                    let Some(lsm) = self
                        .global_semantic_model
                        .get_local_semantic_mut(local_semantic_id)
                    else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            "Method not yet obtained.",
                            "Method",
                        );
                        continue;
                    };
                    let Some(method) = lsm.get_method_mut(private_method_id.0) else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            "Method not found.",
                            "Method",
                        );
                        continue;
                    };

                    // inherit class keywords if not explicitly assigned
                    method.update_keywords(is_procedure_block, default_language.clone());
                }
                let (method_name, loc) = {
                    let Some(lsm) = self
                        .global_semantic_model
                        .get_local_semantic(local_semantic_id)
                    else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            "Method not yet obtained.",
                            "Method",
                        );
                        continue;
                    };
                    let Some(m) = lsm.get_method(private_method_id.0) else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            "Method not found.",
                            "Method",
                        );
                        continue;
                    };

                    let Some(sym) = scope_tree_snapshot.get_private_method_symbol(m.name.as_str())
                    else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            m.name.as_str(),
                            "Method",
                        );
                        continue;
                    };

                    (m.name.clone(), sym.location)
                };
                eprintln!(
                    "Info: Building inheritance for variables in private method {:?}",
                    method_name
                );

                let Some(method_definition_node) =
                    tree_root_node.named_descendant_for_byte_range(loc.start_byte, loc.end_byte)
                else {
                    eprintln!(
                        "Failed to get method definition node for method named {:?}",
                        method_name
                    );
                    generic_skipping_statements(
                        "build_inheritance_and_variables",
                        method_name.as_str(),
                        "Method",
                    );
                    continue;
                };

                let calls = build_method_calls(&class_name, method_definition_node, content);

                let new_sites: Vec<MethodCallSite> = build_method_calls_from_unresolved(
                    classes_map.clone(),
                    idx.clone(),
                    calls,
                    method_name.clone(),
                );

                self.global_semantic_model.classes[i]
                    .method_calls
                    .extend(new_sites);

                let var_results = {
                    let Some(local_semantic_model) = self
                        .global_semantic_model
                        .get_local_semantic(local_semantic_id)
                    else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            method_name.as_str(),
                            "Method",
                        );
                        continue;
                    };
                    let Some(method) = local_semantic_model.get_method(private_method_id.0) else {
                        generic_skipping_statements(
                            "build_inheritance_and_variables",
                            method_name.as_str(),
                            "Method",
                        );
                        continue;
                    };
                    method.build_method_variables_and_ref(method_definition_node, content)
                };

                for (variable, variable_range, refs_to_other_vars, refs_to_other_methods) in
                    var_results
                {
                    let var_name = variable.name.clone();
                    let var_is_public = variable.is_public;
                    let var_is_oref = variable.is_oref;
                    let oref = if var_is_oref {
                        let oref_class_name = refs_to_other_methods
                            .iter()
                            .find(|(_, method_name)| method_name.eq_ignore_ascii_case("%new"))
                            .map(|(class_name, _)| class_name.clone());
                        match oref_class_name {
                            Some(class_name) => Some(Oref {
                                name: var_name.clone(),
                                class_id: self.classes.get(&class_name).copied(),
                                class_name,
                            }),
                            None => {
                                eprintln!(
                                    "Warning: variable {:?} is marked as oref, but no %New class call was captured",
                                    var_name
                                );
                                None
                            }
                        }
                    } else {
                        None
                    };
                    if refs_to_other_vars.contains(&var_name) {
                        eprintln!(
                            "Skipping var named {:?}, definition contains ref to itself",
                            var_name
                        );
                        continue;
                    }

                    if var_is_public {
                        let var_id = self.global_semantic_model.new_variable(variable, &class_id);

                        {
                            let Some(local_semantic_model) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            let Some(method) =
                                local_semantic_model.get_method_mut(private_method_id.0)
                            else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            method.public_variables.insert(var_name.clone(), var_id);
                        }

                        let Some(symbol_id) = self.global_semantic_model.new_variable_symbol(
                            var_name.clone(),
                            variable_range,
                            url.clone(),
                            refs_to_other_vars.clone(),
                            class_symbol_id,
                        ) else {
                            generic_skipping_statements(
                                "build_inheritance_and_variables",
                                var_name.as_str(),
                                "Variable",
                            );
                            continue;
                        };

                        {
                            let Some(document) = self.get_document_mut(&url) else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            document.scope_tree.new_public_var_symbol(
                                var_name.clone(),
                                variable_range,
                                symbol_id,
                            );
                        }

                        self.pub_var_defs
                            .entry(var_name.clone())
                            .or_insert_with(HashMap::new)
                            .entry(class_name.clone())
                            .or_insert_with(Vec::new)
                            .push(symbol_id);

                        if var_is_oref {
                            self.pub_oref_defs
                                .entry(var_name.clone())
                                .or_insert_with(HashMap::new)
                                .entry(class_name.clone())
                                .or_insert_with(Vec::new)
                                .push(symbol_id);
                            if let Some(oref) = oref.clone() {
                                self.global_semantic_model.new_oref(oref, &class_id);
                            }
                        }
                    } else {
                        let var_id = {
                            let Some(lsm) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            lsm.new_variable(variable)
                        };

                        {
                            let Some(local_semantic_model) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            let Some(method) =
                                local_semantic_model.get_method_mut(private_method_id.0)
                            else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            method.private_variables.insert(var_name.clone(), var_id);
                        }
                        {
                            let Some(document) = self.get_document_mut(&url) else {
                                generic_skipping_statements(
                                    "build_inheritance_and_variables",
                                    var_name.as_str(),
                                    "Variable",
                                );
                                continue;
                            };
                            let private_symbol_id = document.scope_tree.new_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                refs_to_other_vars,
                            );
                            if var_is_oref {
                                if let Some(sym_id) = private_symbol_id {
                                    let _ = document.scope_tree.new_private_oref_symbol(
                                        var_name.clone(),
                                        variable_range,
                                        sym_id,
                                    );
                                }
                            }
                        }

                        if var_is_oref {
                            if let Some(oref) = oref {
                                let Some(lsm) = self
                                    .global_semantic_model
                                    .get_local_semantic_mut(local_semantic_id)
                                else {
                                    generic_skipping_statements(
                                        "build_inheritance_and_variables",
                                        var_name.as_str(),
                                        "Variable",
                                    );
                                    continue;
                                };
                                lsm.new_oref(oref);
                            }
                        }
                    }
                }
            }
        }
        self.rebuild_dependency_trackers();
        self.build_routine_variables(only_for_routines, exclude_for_routines);
    }

    fn build_routine_variables(&mut self, only: Option<Url>, exclude: Vec<Url>) {
        let urls: Vec<Url> = if let Some(url) = only {
            if exclude.contains(&url) {
                Vec::new()
            } else if self
                .documents
                .get(&url)
                .map(|document| document.file_type == FileType::Routine)
                .unwrap_or(false)
            {
                vec![url]
            } else {
                Vec::new()
            }
        } else {
            self.documents
                .iter()
                .filter_map(|(url, document)| {
                    if document.file_type == FileType::Routine && !exclude.contains(url) {
                        Some(url.clone())
                    } else {
                        None
                    }
                })
                .collect()
        };

        let classes_map = self.classes.clone();
        let idx = self.override_index.clone();

        for url in urls {
            let (
                routine_name,
                routine_id,
                routine_symbol_id,
                local_semantic_id,
                content,
                tree,
                scope_tree_snapshot,
                public_procedure_ids,
                private_procedure_ids,
                public_subroutine_ids,
                private_subroutine_ids,
            ) = {
                let Some(document) = self.get_document(&url) else {
                    continue;
                };
                let Some(routine_id) = document.routine_id else {
                    continue;
                };
                let Some(routine_symbol_id) = document.scope_tree.routine_def else {
                    continue;
                };
                let Some(local_semantic_id) = document.local_semantic_model_id else {
                    continue;
                };
                let Some(routine_name) = document.routine_name.clone() else {
                    continue;
                };
                let Some(routine) = self.global_semantic_model.get_routine(routine_id.0) else {
                    continue;
                };
                (
                    routine_name,
                    routine_id,
                    routine_symbol_id,
                    local_semantic_id,
                    document.content.clone(),
                    document.tree.clone(),
                    document.scope_tree.clone(),
                    routine
                        .public_procedures
                        .values()
                        .copied()
                        .collect::<Vec<_>>(),
                    routine
                        .private_procedures
                        .values()
                        .copied()
                        .collect::<Vec<_>>(),
                    routine
                        .public_subroutines
                        .values()
                        .copied()
                        .collect::<Vec<_>>(),
                    routine
                        .private_subroutines
                        .values()
                        .copied()
                        .collect::<Vec<_>>(),
                )
            };

            let Some(routine) = self
                .global_semantic_model
                .get_mut_routine(routine_id, routine_name.as_str())
            else {
                continue;
            };
            routine.method_calls.clear();

            let content = content.as_str();

            for public_procedure_id in public_procedure_ids {
                let (procedure_name, loc) = {
                    let Some(procedure) = self.global_semantic_model.get_procedure(
                        routine_id,
                        routine_name.as_str(),
                        public_procedure_id.0,
                    ) else {
                        continue;
                    };
                    let Some(sym_id) = self
                        .pub_procedure_defs
                        .get(&routine_name)
                        .and_then(|defs| defs.get(&procedure.name))
                        .copied()
                    else {
                        continue;
                    };
                    let Some(symbol) = self.global_semantic_model.get_procedure_symbol(
                        routine_symbol_id,
                        routine_name.as_str(),
                        sym_id.0,
                    ) else {
                        continue;
                    };
                    (procedure.name.clone(), symbol.location)
                };

                let Some(procedure_node) = tree
                    .root_node()
                    .named_descendant_for_byte_range(loc.start_byte, loc.end_byte)
                else {
                    continue;
                };

                let calls = build_method_calls(&routine_name, procedure_node, content);
                let new_sites = build_method_calls_from_unresolved(
                    classes_map.clone(),
                    idx.clone(),
                    calls,
                    procedure_name.clone(),
                );
                if let Some(routine) = self
                    .global_semantic_model
                    .get_mut_routine(routine_id, routine_name.as_str())
                {
                    routine.method_calls.extend(new_sites);
                }

                let var_results = {
                    let Some(procedure) = self.global_semantic_model.get_procedure(
                        routine_id,
                        routine_name.as_str(),
                        public_procedure_id.0,
                    ) else {
                        continue;
                    };
                    procedure.build_procedure_variables_and_ref(procedure_node, content)
                };

                for (variable, variable_range, refs_to_other_vars, refs_to_other_methods) in
                    var_results
                {
                    let var_name = variable.name.clone();
                    let var_is_public = variable.is_public;
                    let var_is_oref = variable.is_oref;
                    let oref = if var_is_oref {
                        let oref_class_name = refs_to_other_methods
                            .iter()
                            .find(|(_, method_name)| method_name.eq_ignore_ascii_case("%new"))
                            .map(|(class_name, _)| class_name.clone());
                        oref_class_name.map(|class_name| Oref {
                            name: var_name.clone(),
                            class_id: self.classes.get(&class_name).copied(),
                            class_name,
                        })
                    } else {
                        None
                    };

                    if refs_to_other_vars.contains(&var_name) {
                        continue;
                    }

                    if var_is_public {
                        let var_id = self
                            .global_semantic_model
                            .new_routine_variable(variable, &routine_id);
                        if let Some(procedure) = self.global_semantic_model.get_mut_procedure(
                            routine_id,
                            routine_name.as_str(),
                            public_procedure_id.0,
                        ) {
                            procedure.public_variables.insert(var_name.clone(), var_id);
                        }
                        let Some(symbol_id) =
                            self.global_semantic_model.new_routine_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                url.clone(),
                                refs_to_other_vars.clone(),
                                routine_symbol_id,
                            )
                        else {
                            continue;
                        };
                        if let Some(document) = self.get_document_mut(&url) {
                            document.scope_tree.new_public_var_symbol(
                                var_name.clone(),
                                variable_range,
                                symbol_id,
                            );
                        }
                        self.routine_pub_var_defs
                            .entry(var_name.clone())
                            .or_insert_with(HashMap::new)
                            .entry(routine_name.clone())
                            .or_insert_with(Vec::new)
                            .push(symbol_id);
                        if var_is_oref {
                            self.routine_pub_oref_defs
                                .entry(var_name.clone())
                                .or_insert_with(HashMap::new)
                                .entry(routine_name.clone())
                                .or_insert_with(Vec::new)
                                .push(symbol_id);
                            if let Some(oref) = oref.clone() {
                                self.global_semantic_model
                                    .new_routine_oref(oref, &routine_id);
                            }
                        }
                    } else {
                        let var_id = {
                            let Some(lsm) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                continue;
                            };
                            lsm.new_variable(variable)
                        };
                        if let Some(procedure) = self.global_semantic_model.get_mut_procedure(
                            routine_id,
                            routine_name.as_str(),
                            public_procedure_id.0,
                        ) {
                            procedure.private_variables.insert(var_name.clone(), var_id);
                        }
                        if let Some(document) = self.get_document_mut(&url) {
                            let private_symbol_id = document.scope_tree.new_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                refs_to_other_vars,
                            );
                            if var_is_oref {
                                if let Some(sym_id) = private_symbol_id {
                                    let _ = document.scope_tree.new_private_oref_symbol(
                                        var_name.clone(),
                                        variable_range,
                                        sym_id,
                                    );
                                }
                            }
                        }
                        if var_is_oref {
                            if let Some(oref) = oref {
                                if let Some(lsm) = self
                                    .global_semantic_model
                                    .get_local_semantic_mut(local_semantic_id)
                                {
                                    lsm.new_oref(oref);
                                }
                            }
                        }
                    }
                }
            }

            for private_procedure_id in private_procedure_ids {
                let (procedure_name, loc) = {
                    let Some(lsm) = self
                        .global_semantic_model
                        .get_local_semantic(local_semantic_id)
                    else {
                        continue;
                    };
                    let Some(procedure) = lsm.get_procedure(private_procedure_id.0) else {
                        continue;
                    };
                    let Some(sym) =
                        scope_tree_snapshot.get_private_procedure_symbol(procedure.name.as_str())
                    else {
                        continue;
                    };
                    (procedure.name.clone(), sym.location)
                };

                let Some(procedure_node) = tree
                    .root_node()
                    .named_descendant_for_byte_range(loc.start_byte, loc.end_byte)
                else {
                    continue;
                };

                let calls = build_method_calls(&routine_name, procedure_node, content);
                let new_sites = build_method_calls_from_unresolved(
                    classes_map.clone(),
                    idx.clone(),
                    calls,
                    procedure_name.clone(),
                );
                if let Some(routine) = self
                    .global_semantic_model
                    .get_mut_routine(routine_id, routine_name.as_str())
                {
                    routine.method_calls.extend(new_sites);
                }

                let var_results = {
                    let Some(lsm) = self
                        .global_semantic_model
                        .get_local_semantic(local_semantic_id)
                    else {
                        continue;
                    };
                    let Some(procedure) = lsm.get_procedure(private_procedure_id.0) else {
                        continue;
                    };
                    procedure.build_procedure_variables_and_ref(procedure_node, content)
                };

                for (variable, variable_range, refs_to_other_vars, refs_to_other_methods) in
                    var_results
                {
                    let var_name = variable.name.clone();
                    let var_is_public = variable.is_public;
                    let var_is_oref = variable.is_oref;
                    let oref = if var_is_oref {
                        let oref_class_name = refs_to_other_methods
                            .iter()
                            .find(|(_, method_name)| method_name.eq_ignore_ascii_case("%new"))
                            .map(|(class_name, _)| class_name.clone());
                        oref_class_name.map(|class_name| Oref {
                            name: var_name.clone(),
                            class_id: self.classes.get(&class_name).copied(),
                            class_name,
                        })
                    } else {
                        None
                    };

                    if refs_to_other_vars.contains(&var_name) {
                        continue;
                    }

                    if var_is_public {
                        let var_id = self
                            .global_semantic_model
                            .new_routine_variable(variable, &routine_id);
                        if let Some(lsm) = self
                            .global_semantic_model
                            .get_local_semantic_mut(local_semantic_id)
                        {
                            if let Some(procedure) = lsm.get_procedure_mut(private_procedure_id.0) {
                                procedure.public_variables.insert(var_name.clone(), var_id);
                            }
                        }
                        let Some(symbol_id) =
                            self.global_semantic_model.new_routine_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                url.clone(),
                                refs_to_other_vars.clone(),
                                routine_symbol_id,
                            )
                        else {
                            continue;
                        };
                        if let Some(document) = self.get_document_mut(&url) {
                            document.scope_tree.new_public_var_symbol(
                                var_name.clone(),
                                variable_range,
                                symbol_id,
                            );
                        }
                        self.routine_pub_var_defs
                            .entry(var_name.clone())
                            .or_insert_with(HashMap::new)
                            .entry(routine_name.clone())
                            .or_insert_with(Vec::new)
                            .push(symbol_id);
                        if var_is_oref {
                            self.routine_pub_oref_defs
                                .entry(var_name.clone())
                                .or_insert_with(HashMap::new)
                                .entry(routine_name.clone())
                                .or_insert_with(Vec::new)
                                .push(symbol_id);
                            if let Some(oref) = oref.clone() {
                                self.global_semantic_model
                                    .new_routine_oref(oref, &routine_id);
                            }
                        }
                    } else {
                        let var_id = {
                            let Some(lsm) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                continue;
                            };
                            lsm.new_variable(variable)
                        };
                        if let Some(lsm) = self
                            .global_semantic_model
                            .get_local_semantic_mut(local_semantic_id)
                        {
                            if let Some(procedure) = lsm.get_procedure_mut(private_procedure_id.0) {
                                procedure.private_variables.insert(var_name.clone(), var_id);
                            }
                        }
                        if let Some(document) = self.get_document_mut(&url) {
                            let private_symbol_id = document.scope_tree.new_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                refs_to_other_vars,
                            );
                            if var_is_oref {
                                if let Some(sym_id) = private_symbol_id {
                                    let _ = document.scope_tree.new_private_oref_symbol(
                                        var_name.clone(),
                                        variable_range,
                                        sym_id,
                                    );
                                }
                            }
                        }
                        if var_is_oref {
                            if let Some(oref) = oref {
                                if let Some(lsm) = self
                                    .global_semantic_model
                                    .get_local_semantic_mut(local_semantic_id)
                                {
                                    lsm.new_oref(oref);
                                }
                            }
                        }
                    }
                }
            }

            for public_subroutine_id in public_subroutine_ids {
                let (subroutine_name, loc) = {
                    let Some(subroutine) = self.global_semantic_model.get_subroutine(
                        routine_id,
                        routine_name.as_str(),
                        public_subroutine_id.0,
                    ) else {
                        continue;
                    };
                    let Some(sym_id) = self
                        .pub_subroutine_defs
                        .get(&routine_name)
                        .and_then(|defs| defs.get(&subroutine.name))
                        .copied()
                    else {
                        continue;
                    };
                    let Some(symbol) = self.global_semantic_model.get_subroutine_symbol(
                        routine_symbol_id,
                        routine_name.as_str(),
                        sym_id.0,
                    ) else {
                        continue;
                    };
                    (subroutine.name.clone(), symbol.location)
                };

                let body_nodes = subroutine_body_nodes(tree.root_node(), loc);
                if body_nodes.is_empty() {
                    continue;
                }

                let mut unresolved_calls = Vec::new();
                for body_node in body_nodes.iter().copied() {
                    unresolved_calls.extend(build_method_calls(&routine_name, body_node, content));
                }
                let new_sites = build_method_calls_from_unresolved(
                    classes_map.clone(),
                    idx.clone(),
                    unresolved_calls,
                    subroutine_name.clone(),
                );
                if let Some(routine) = self
                    .global_semantic_model
                    .get_mut_routine(routine_id, routine_name.as_str())
                {
                    routine.method_calls.extend(new_sites);
                }

                let var_results = {
                    let Some(subroutine) = self.global_semantic_model.get_subroutine(
                        routine_id,
                        routine_name.as_str(),
                        public_subroutine_id.0,
                    ) else {
                        continue;
                    };
                    subroutine.build_subroutine_variables_and_ref(&body_nodes, content)
                };

                for (variable, variable_range, refs_to_other_vars, refs_to_other_methods) in
                    var_results
                {
                    let var_name = variable.name.clone();
                    let var_is_public = variable.is_public;
                    let var_is_oref = variable.is_oref;
                    let oref = if var_is_oref {
                        let oref_class_name = refs_to_other_methods
                            .iter()
                            .find(|(_, method_name)| method_name.eq_ignore_ascii_case("%new"))
                            .map(|(class_name, _)| class_name.clone());
                        oref_class_name.map(|class_name| Oref {
                            name: var_name.clone(),
                            class_id: self.classes.get(&class_name).copied(),
                            class_name,
                        })
                    } else {
                        None
                    };

                    if refs_to_other_vars.contains(&var_name) {
                        continue;
                    }

                    if var_is_public {
                        let var_id = self
                            .global_semantic_model
                            .new_routine_variable(variable, &routine_id);
                        if let Some(subroutine) = self.global_semantic_model.get_mut_subroutine(
                            routine_id,
                            routine_name.as_str(),
                            public_subroutine_id.0,
                        ) {
                            subroutine.public_variables.insert(var_name.clone(), var_id);
                        }
                        let Some(symbol_id) =
                            self.global_semantic_model.new_routine_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                url.clone(),
                                refs_to_other_vars.clone(),
                                routine_symbol_id,
                            )
                        else {
                            continue;
                        };
                        if let Some(document) = self.get_document_mut(&url) {
                            document.scope_tree.new_public_var_symbol(
                                var_name.clone(),
                                variable_range,
                                symbol_id,
                            );
                        }
                        self.routine_pub_var_defs
                            .entry(var_name.clone())
                            .or_insert_with(HashMap::new)
                            .entry(routine_name.clone())
                            .or_insert_with(Vec::new)
                            .push(symbol_id);
                        if var_is_oref {
                            self.routine_pub_oref_defs
                                .entry(var_name.clone())
                                .or_insert_with(HashMap::new)
                                .entry(routine_name.clone())
                                .or_insert_with(Vec::new)
                                .push(symbol_id);
                            if let Some(oref) = oref.clone() {
                                self.global_semantic_model
                                    .new_routine_oref(oref, &routine_id);
                            }
                        }
                    } else {
                        let var_id = {
                            let Some(lsm) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                continue;
                            };
                            lsm.new_variable(variable)
                        };
                        if let Some(subroutine) = self.global_semantic_model.get_mut_subroutine(
                            routine_id,
                            routine_name.as_str(),
                            public_subroutine_id.0,
                        ) {
                            subroutine
                                .private_variables
                                .insert(var_name.clone(), var_id);
                        }
                        if let Some(document) = self.get_document_mut(&url) {
                            let private_symbol_id = document.scope_tree.new_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                refs_to_other_vars,
                            );
                            if var_is_oref {
                                if let Some(sym_id) = private_symbol_id {
                                    let _ = document.scope_tree.new_private_oref_symbol(
                                        var_name.clone(),
                                        variable_range,
                                        sym_id,
                                    );
                                }
                            }
                        }
                        if var_is_oref {
                            if let Some(oref) = oref {
                                if let Some(lsm) = self
                                    .global_semantic_model
                                    .get_local_semantic_mut(local_semantic_id)
                                {
                                    lsm.new_oref(oref);
                                }
                            }
                        }
                    }
                }
            }

            for private_subroutine_id in private_subroutine_ids {
                let (subroutine_name, loc) = {
                    let Some(lsm) = self
                        .global_semantic_model
                        .get_local_semantic(local_semantic_id)
                    else {
                        continue;
                    };
                    let Some(subroutine) = lsm.get_subroutine(private_subroutine_id.0) else {
                        continue;
                    };
                    let Some(sym) =
                        scope_tree_snapshot.get_private_subroutine_symbol(subroutine.name.as_str())
                    else {
                        continue;
                    };
                    (subroutine.name.clone(), sym.location)
                };

                let body_nodes = subroutine_body_nodes(tree.root_node(), loc);
                if body_nodes.is_empty() {
                    continue;
                }

                let mut unresolved_calls = Vec::new();
                for body_node in body_nodes.iter().copied() {
                    unresolved_calls.extend(build_method_calls(&routine_name, body_node, content));
                }
                let new_sites = build_method_calls_from_unresolved(
                    classes_map.clone(),
                    idx.clone(),
                    unresolved_calls,
                    subroutine_name.clone(),
                );
                if let Some(routine) = self
                    .global_semantic_model
                    .get_mut_routine(routine_id, routine_name.as_str())
                {
                    routine.method_calls.extend(new_sites);
                }

                let var_results = {
                    let Some(lsm) = self
                        .global_semantic_model
                        .get_local_semantic(local_semantic_id)
                    else {
                        continue;
                    };
                    let Some(subroutine) = lsm.get_subroutine(private_subroutine_id.0) else {
                        continue;
                    };
                    subroutine.build_subroutine_variables_and_ref(&body_nodes, content)
                };

                for (variable, variable_range, refs_to_other_vars, refs_to_other_methods) in
                    var_results
                {
                    let var_name = variable.name.clone();
                    let var_is_public = variable.is_public;
                    let var_is_oref = variable.is_oref;
                    let oref = if var_is_oref {
                        let oref_class_name = refs_to_other_methods
                            .iter()
                            .find(|(_, method_name)| method_name.eq_ignore_ascii_case("%new"))
                            .map(|(class_name, _)| class_name.clone());
                        oref_class_name.map(|class_name| Oref {
                            name: var_name.clone(),
                            class_id: self.classes.get(&class_name).copied(),
                            class_name,
                        })
                    } else {
                        None
                    };

                    if refs_to_other_vars.contains(&var_name) {
                        continue;
                    }

                    if var_is_public {
                        let var_id = self
                            .global_semantic_model
                            .new_routine_variable(variable, &routine_id);
                        if let Some(lsm) = self
                            .global_semantic_model
                            .get_local_semantic_mut(local_semantic_id)
                        {
                            if let Some(subroutine) =
                                lsm.get_subroutine_mut(private_subroutine_id.0)
                            {
                                subroutine.public_variables.insert(var_name.clone(), var_id);
                            }
                        }
                        let Some(symbol_id) =
                            self.global_semantic_model.new_routine_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                url.clone(),
                                refs_to_other_vars.clone(),
                                routine_symbol_id,
                            )
                        else {
                            continue;
                        };
                        if let Some(document) = self.get_document_mut(&url) {
                            document.scope_tree.new_public_var_symbol(
                                var_name.clone(),
                                variable_range,
                                symbol_id,
                            );
                        }
                        self.routine_pub_var_defs
                            .entry(var_name.clone())
                            .or_insert_with(HashMap::new)
                            .entry(routine_name.clone())
                            .or_insert_with(Vec::new)
                            .push(symbol_id);
                        if var_is_oref {
                            self.routine_pub_oref_defs
                                .entry(var_name.clone())
                                .or_insert_with(HashMap::new)
                                .entry(routine_name.clone())
                                .or_insert_with(Vec::new)
                                .push(symbol_id);
                            if let Some(oref) = oref.clone() {
                                self.global_semantic_model
                                    .new_routine_oref(oref, &routine_id);
                            }
                        }
                    } else {
                        let var_id = {
                            let Some(lsm) = self
                                .global_semantic_model
                                .get_local_semantic_mut(local_semantic_id)
                            else {
                                continue;
                            };
                            lsm.new_variable(variable)
                        };
                        if let Some(lsm) = self
                            .global_semantic_model
                            .get_local_semantic_mut(local_semantic_id)
                        {
                            if let Some(subroutine) =
                                lsm.get_subroutine_mut(private_subroutine_id.0)
                            {
                                subroutine
                                    .private_variables
                                    .insert(var_name.clone(), var_id);
                            }
                        }
                        if let Some(document) = self.get_document_mut(&url) {
                            let private_symbol_id = document.scope_tree.new_variable_symbol(
                                var_name.clone(),
                                variable_range,
                                refs_to_other_vars,
                            );
                            if var_is_oref {
                                if let Some(sym_id) = private_symbol_id {
                                    let _ = document.scope_tree.new_private_oref_symbol(
                                        var_name.clone(),
                                        variable_range,
                                        sym_id,
                                    );
                                }
                            }
                        }
                        if var_is_oref {
                            if let Some(oref) = oref {
                                if let Some(lsm) = self
                                    .global_semantic_model
                                    .get_local_semantic_mut(local_semantic_id)
                                {
                                    lsm.new_oref(oref);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Rebuild per-class dependency trackers from already-indexed semantic state.
    ///
    /// This should be called after method calls, variable symbols, imports/extends and orefs are
    /// rebuilt. Dependencies are keyed by `ClassId`.
    fn rebuild_dependency_trackers(&mut self) {
        fn collect_variable_dependencies(
            variables: &[Variable],
            current_class_name: &str,
            pub_var_defs: &HashMap<String, HashMap<String, Vec<VariableGlobalSymbolId>>>,
            out: &mut HashSet<String>,
        ) {
            for variable in variables {
                for var_type in &variable.var_type {
                    let VarType::VarRef(var_name) = var_type else {
                        continue;
                    };
                    // Treat as cross-class when the name resolves to at least one class other than
                    // the current class in the public variable index.
                    if let Some(defs_by_class) = pub_var_defs.get(var_name) {
                        if defs_by_class
                            .keys()
                            .any(|class_name| class_name != current_class_name)
                        {
                            out.insert(var_name.clone());
                        }
                    }
                }
            }
        }

        fn normalize_ws(value: &str) -> String {
            value.split_whitespace().collect::<Vec<_>>().join(" ")
        }

        fn push_sql_dep(out: &mut HashSet<String>, key: &str, value: String) {
            let normalized = normalize_ws(value.trim());
            if !normalized.is_empty() {
                out.insert(format!("{key}:{normalized}"));
            }
        }

        fn unquote_objectscript_string(value: &str) -> Option<String> {
            let trimmed = value.trim();
            if trimmed.len() < 2 || !trimmed.starts_with('"') || !trimmed.ends_with('"') {
                return None;
            }
            let inner = &trimmed[1..trimmed.len() - 1];
            Some(inner.replace("\"\"", "\""))
        }

        fn looks_like_sql_statement(value: &str) -> bool {
            let upper = value.to_ascii_uppercase();
            upper.starts_with("SELECT ")
                || upper.contains(" SELECT ")
                || upper.starts_with("INSERT ")
                || upper.contains(" INSERT ")
                || upper.starts_with("UPDATE ")
                || upper.contains(" UPDATE ")
                || upper.starts_with("DELETE ")
                || upper.contains(" DELETE ")
                || upper.starts_with("MERGE ")
                || upper.contains(" MERGE ")
                || upper.contains("CREATE FOREIGN TABLE")
                || upper.contains("CREATE FOREIGN SERVER")
        }

        fn sanitize_sql_identifier(value: &str) -> Option<String> {
            let trimmed = value
                .trim_matches(|c: char| matches!(c, ',' | ';'))
                .trim_start_matches('(')
                .trim_end_matches(|c: char| matches!(c, ',' | ';' | ')' | '('))
                .trim_matches('"')
                .trim_matches('`')
                .trim_matches('\'');

            if trimmed.is_empty() {
                return None;
            }

            let upper = trimmed.to_ascii_uppercase();
            if matches!(
                upper.as_str(),
                "SELECT"
                    | "FROM"
                    | "JOIN"
                    | "UPDATE"
                    | "INTO"
                    | "WHERE"
                    | "ON"
                    | "SET"
                    | "AS"
                    | "GROUP"
                    | "ORDER"
                    | "BY"
                    | "LEFT"
                    | "RIGHT"
                    | "INNER"
                    | "OUTER"
                    | "FULL"
                    | "CROSS"
                    | "UNION"
                    | "ALL"
                    | "VALUES"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "NULL"
            ) {
                return None;
            }

            Some(trimmed.to_string())
        }

        fn collect_sql_dependencies_from_text(sql_text: &str, out: &mut HashSet<String>) {
            let normalized = normalize_ws(sql_text);
            if normalized.is_empty() || !looks_like_sql_statement(normalized.as_str()) {
                return;
            }

            let tokens: Vec<&str> = normalized.split_whitespace().collect();
            if tokens.is_empty() {
                return;
            }
            let upper_tokens: Vec<String> = tokens
                .iter()
                .map(|token| token.to_ascii_uppercase())
                .collect();

            for i in 0..upper_tokens.len() {
                let current = upper_tokens[i].as_str();
                match current {
                    "FROM" | "JOIN" | "UPDATE" => {
                        if let Some(next) = tokens
                            .get(i + 1)
                            .and_then(|token| sanitize_sql_identifier(token))
                        {
                            push_sql_dep(out, "sql_table_ref", next);
                        }
                    }
                    "INTO" => {
                        if i > 0 {
                            let prev = upper_tokens[i - 1].as_str();
                            if matches!(prev, "INSERT" | "MERGE") {
                                if let Some(next) = tokens
                                    .get(i + 1)
                                    .and_then(|token| sanitize_sql_identifier(token))
                                {
                                    push_sql_dep(out, "sql_table_ref", next);
                                }
                            }
                        }
                    }
                    "DELETE" => {
                        if upper_tokens.get(i + 1).map(|s| s.as_str()) == Some("FROM") {
                            if let Some(next) = tokens
                                .get(i + 2)
                                .and_then(|token| sanitize_sql_identifier(token))
                            {
                                push_sql_dep(out, "sql_table_ref", next);
                            }
                        }
                    }
                    "CREATE" => {
                        if upper_tokens.get(i + 1).map(|s| s.as_str()) == Some("FOREIGN")
                            && upper_tokens.get(i + 2).map(|s| s.as_str()) == Some("SERVER")
                        {
                            if let Some(server_name) = tokens
                                .get(i + 3)
                                .and_then(|token| sanitize_sql_identifier(token))
                            {
                                push_sql_dep(out, "sql_gateway_server", server_name);
                            }
                        } else if upper_tokens.get(i + 1).map(|s| s.as_str()) == Some("FOREIGN")
                            && upper_tokens.get(i + 2).map(|s| s.as_str()) == Some("TABLE")
                        {
                            if let Some(table_name) = tokens
                                .get(i + 3)
                                .and_then(|token| sanitize_sql_identifier(token))
                            {
                                push_sql_dep(out, "sql_gateway_foreign_table", table_name);
                            }

                            for j in (i + 4)..upper_tokens.len().saturating_sub(1) {
                                if upper_tokens[j] == "SERVER" {
                                    if let Some(server_name) = tokens
                                        .get(j + 1)
                                        .and_then(|token| sanitize_sql_identifier(token))
                                    {
                                        push_sql_dep(out, "sql_gateway_server_ref", server_name);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        fn rhs_text(node: Node, content: &str) -> Option<String> {
            let rhs = get_node_children(node)
                .into_iter()
                .find(|child| child.kind() == "rhs")?;
            get_string_at_byte_range(content, rhs.byte_range())
        }

        fn collect_sql_dependencies_from_tree(root: Node, content: &str) -> Vec<String> {
            fn walk(node: Node, content: &str, out: &mut HashSet<String>) {
                match node.kind() {
                    "embedded_sql_amp" | "embedded_sql_hash" => {
                        let text = get_node_children(node)
                            .into_iter()
                            .find(|child| child.kind() == "paren_fenced_text")
                            .and_then(|sql_body| {
                                get_string_at_byte_range(content, sql_body.byte_range())
                            })
                            .or_else(|| get_string_at_byte_range(content, node.byte_range()));
                        if let Some(text) = text {
                            push_sql_dep(out, "embedded_sql", text.clone());
                            collect_sql_dependencies_from_text(text.as_str(), out);
                        }
                    }
                    "sql_field_reference" => {
                        if let Some(field_ref) =
                            get_string_at_byte_range(content, node.byte_range())
                        {
                            push_sql_dep(out, "sql_field_ref", field_ref);
                        }
                    }
                    "class_keyword_sql_table_name" => {
                        if let Some(table_name) = rhs_text(node, content) {
                            push_sql_dep(out, "sql_table", table_name);
                        }
                    }
                    "query_keyword_sql_view_name" => {
                        if let Some(view_name) = rhs_text(node, content) {
                            push_sql_dep(out, "sql_view", view_name);
                        }
                    }
                    "method_keyword_sql_name" => {
                        if let Some(method_sql_name) = rhs_text(node, content) {
                            push_sql_dep(out, "sql_method_name", method_sql_name);
                        }
                    }
                    "property_keyword_sql_field_name" => {
                        if let Some(property_sql_field_name) = rhs_text(node, content) {
                            push_sql_dep(out, "sql_property_field", property_sql_field_name);
                        }
                    }
                    "query_body_content" => {
                        if let Some(query_sql) =
                            get_string_at_byte_range(content, node.byte_range())
                        {
                            collect_sql_dependencies_from_text(query_sql.as_str(), out);
                        }
                    }
                    "string_literal" => {
                        if let Some(raw_literal) =
                            get_string_at_byte_range(content, node.byte_range())
                        {
                            if let Some(unquoted) =
                                unquote_objectscript_string(raw_literal.as_str())
                            {
                                collect_sql_dependencies_from_text(unquoted.as_str(), out);
                            }
                        }
                    }
                    _ => {}
                }

                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    walk(child, content, out);
                }
            }

            let mut deps: HashSet<String> = HashSet::new();
            walk(root, content, &mut deps);
            let mut deps_vec: Vec<String> = deps.into_iter().collect();
            deps_vec.sort();
            deps_vec
        }

        fn collect_oref_method_call_vars_from_tree(root: Node, content: &str) -> Vec<String> {
            fn walk(node: Node, content: &str, out: &mut HashSet<String>) {
                match node.kind() {
                    "instance_method_call" => {
                        if let Some(base) = get_node_children(node).first().copied() {
                            if base.kind() == "lvn" {
                                if let Some(name) =
                                    get_string_at_byte_range(content, base.byte_range())
                                {
                                    let trimmed = name.trim();
                                    if !trimmed.is_empty() {
                                        out.insert(trimmed.to_string());
                                    }
                                }
                            }
                        }
                    }
                    "oref_chain_expr" => {
                        let children = get_node_children(node);
                        let has_method_segment = children.iter().any(|child| {
                            if child.kind() != "oref_chain_segment" {
                                return false;
                            }
                            child
                                .named_child(0)
                                .map(|inner| inner.kind() == "oref_method")
                                .unwrap_or(false)
                        });

                        if has_method_segment {
                            if let Some(base) = children.first().copied() {
                                if base.kind() == "lvn" {
                                    if let Some(name) =
                                        get_string_at_byte_range(content, base.byte_range())
                                    {
                                        let trimmed = name.trim();
                                        if !trimmed.is_empty() {
                                            out.insert(trimmed.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }

                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    walk(child, content, out);
                }
            }

            let mut vars: HashSet<String> = HashSet::new();
            walk(root, content, &mut vars);
            let mut vars_vec: Vec<String> = vars.into_iter().collect();
            vars_vec.sort();
            vars_vec
        }

        let mut trackers: HashMap<ClassId, ClassDependencyTracker> = HashMap::new();

        let mut local_semantic_by_class: HashMap<ClassId, LocalSemanticModelId> = HashMap::new();
        let mut sql_deps_by_class: HashMap<ClassId, Vec<String>> = HashMap::new();
        let mut oref_call_vars_by_class: HashMap<ClassId, Vec<String>> = HashMap::new();
        for document in self.documents.values() {
            let Some(class_id) = document.class_id else {
                continue;
            };
            let Some(lsm_id) = document.local_semantic_model_id else {
                continue;
            };
            local_semantic_by_class.insert(class_id, lsm_id);
            sql_deps_by_class.insert(
                class_id,
                collect_sql_dependencies_from_tree(
                    document.tree.root_node(),
                    document.content.as_str(),
                ),
            );
            oref_call_vars_by_class.insert(
                class_id,
                collect_oref_method_call_vars_from_tree(
                    document.tree.root_node(),
                    document.content.as_str(),
                ),
            );
        }

        let mut foreign_tables: HashSet<String> = HashSet::new();
        for deps in sql_deps_by_class.values() {
            for dep in deps {
                if let Some(table_name) = dep.strip_prefix("sql_gateway_foreign_table:") {
                    foreign_tables.insert(table_name.to_ascii_lowercase());
                }
            }
        }

        if !foreign_tables.is_empty() {
            for deps in sql_deps_by_class.values_mut() {
                let mut extra: HashSet<String> = HashSet::new();
                for dep in deps.iter() {
                    if let Some(table_name) = dep.strip_prefix("sql_table_ref:") {
                        if foreign_tables.contains(&table_name.to_ascii_lowercase()) {
                            extra.insert(format!("sql_gateway_table_ref:{table_name}"));
                        }
                    }
                }

                deps.extend(extra);
                deps.sort();
                deps.dedup();
            }
        }

        let class_len = self.global_semantic_model.classes.len();
        for class_index in 0..class_len {
            let class_id = ClassId(class_index);
            let Some(class) = self.global_semantic_model.get_class(class_index) else {
                continue;
            };
            if !class.active {
                continue;
            }

            let class_name = class.name.clone();
            let class_method_calls = class.method_calls.clone();
            let inherited_classes = class.inherited_classes.clone();
            let imported_classes = class.imports.clone();

            let mut tracker = ClassDependencyTracker::new();

            tracker.method_dependencies = class_method_calls
                .into_iter()
                .filter(|site| site.callee_class != class_name)
                .collect();

            let mut class_deps: HashSet<ClassDependencyRef> = HashSet::new();
            for dep_id in inherited_classes.iter().chain(imported_classes.iter()) {
                let Some(dep_class) = self.global_semantic_model.get_class(dep_id.0) else {
                    continue;
                };
                class_deps.insert(ClassDependencyRef {
                    class_name: dep_class.name.clone(),
                    class_id: Some(*dep_id),
                });
            }
            tracker.class_dependencies = class_deps.into_iter().collect();
            tracker
                .class_dependencies
                .sort_by(|a, b| a.class_name.cmp(&b.class_name));

            let mut oref_defs_by_name: HashMap<String, HashSet<ClassDependencyRef>> =
                HashMap::new();
            let mut oref_deps: HashSet<ClassDependencyRef> = HashSet::new();
            if let Some(public_orefs) = self.global_semantic_model.orefs.get(&class_id) {
                for oref in public_orefs {
                    if oref.class_name == class_name {
                        continue;
                    }
                    oref_defs_by_name
                        .entry(oref.name.clone())
                        .or_insert_with(HashSet::new)
                        .insert(ClassDependencyRef {
                            class_name: oref.class_name.clone(),
                            class_id: oref.class_id,
                        });
                }
            }

            let mut variable_deps: HashSet<String> = HashSet::new();
            if let Some(public_variables) = self.global_semantic_model.variables.get(&class_id) {
                collect_variable_dependencies(
                    public_variables,
                    class_name.as_str(),
                    &self.pub_var_defs,
                    &mut variable_deps,
                );
            }

            if let Some(local_semantic_id) = local_semantic_by_class.get(&class_id).copied() {
                if let Some(local_semantic_model) = self
                    .global_semantic_model
                    .get_local_semantic(local_semantic_id)
                {
                    for oref in &local_semantic_model.orefs {
                        if oref.class_name == class_name {
                            continue;
                        }
                        oref_defs_by_name
                            .entry(oref.name.clone())
                            .or_insert_with(HashSet::new)
                            .insert(ClassDependencyRef {
                                class_name: oref.class_name.clone(),
                                class_id: oref.class_id,
                            });
                    }

                    collect_variable_dependencies(
                        &local_semantic_model.variables,
                        class_name.as_str(),
                        &self.pub_var_defs,
                        &mut variable_deps,
                    );
                }
            }

            if let Some(oref_call_vars) = oref_call_vars_by_class.get(&class_id) {
                for oref_var_name in oref_call_vars {
                    if let Some(target_classes) = oref_defs_by_name.get(oref_var_name) {
                        for target in target_classes {
                            oref_deps.insert(ClassDependencyRef {
                                class_name: target.class_name.clone(),
                                class_id: target.class_id,
                            });
                        }
                    }
                }
            }

            tracker.oref_dependencies = oref_deps.into_iter().collect();
            tracker
                .oref_dependencies
                .sort_by(|a, b| a.class_name.cmp(&b.class_name));
            tracker.variable_dependencies = variable_deps.into_iter().collect();
            tracker.variable_dependencies.sort();
            tracker.sql_dependencies = sql_deps_by_class
                .get(&class_id)
                .cloned()
                .unwrap_or_default();

            trackers.insert(class_id, tracker);
        }

        self.dependency_trackers = trackers;
    }

    /// Recomputes the import list for the class defined in `url`.
    ///
    /// This scans the non-class-definition portion of the file (everything before the
    /// trailing `class_definition` node) for `import_code` statements, resolves imported
    /// class names to `ClassId`s using `self.classes`, and updates the corresponding
    /// `Class.imports` entry in the global semantic model.
    ///
    /// If the document or owning class cannot be found, the function logs a warning and
    /// returns early without modifying state.
    fn recompute_imports_for_url(&mut self, url: &Url) {
        let (tree, content, class_name) = match self.get_document(url) {
            Some(d) => {
                let Some(class_name) = d.class_name.clone() else {
                    generic_exit_statements("ProjectData", "recompute_imports_for_url");
                    return;
                };
                (d.tree.clone(), d.content.clone(), class_name)
            }
            None => {
                generic_exit_statements("ProjectData", "recompute_imports_for_url");
                return;
            }
        };

        let class_id = match self.classes.get(&class_name).copied() {
            Some(id) => id,
            None => {
                eprintln!("Failed to get class id for class named {:?}", class_name);
                generic_exit_statements("ProjectData", "recompute_imports_for_url");
                return;
            }
        };

        let children = get_node_children(tree.root_node());
        let class_def_node_location = tree.root_node().named_child_count() - 1;

        let mut imports = Vec::new();
        for node in children[..class_def_node_location].iter() {
            if node.kind() == "import_code" {
                if let Some(include_clause) = node.named_child(1) {
                    for imported_class in get_node_children(include_clause) {
                        let imported_name =
                            content.as_str()[imported_class.byte_range()].to_string();
                        if let Some(id) = self.classes.get(&imported_name).copied() {
                            imports.push(id);
                        }
                    }
                }
            }
        }

        if let Some(class) = self.global_semantic_model.classes.get_mut(class_id.0) {
            class.imports = imports;
        }
    }

    /// Recompute direct `extends` (inheritance) dependencies for the class defined in `url`.
    ///
    /// Parses the class definition's `class_extends` entries and updates `class.inherited_classes`
    /// with direct parent `ClassId`s (when resolvable). This should be run before building the
    /// override index, which assumes direct parents only.
    fn recompute_extends_for_url(&mut self, url: &Url) {
        let (tree, content, class_name) = match self.get_document(url) {
            Some(d) => {
                let Some(class_name) = d.class_name.clone() else {
                    generic_exit_statements("ProjectData", "recompute_extends_for_url");
                    return;
                };
                (d.tree.clone(), d.content.clone(), class_name)
            }
            None => {
                generic_exit_statements("ProjectData", "recompute_extends_for_url");
                return;
            }
        };

        let class_id = match self.classes.get(&class_name).copied() {
            Some(id) => id,
            None => {
                eprintln!("Failed to get class id for class named {:?}", class_name);
                generic_exit_statements("ProjectData", "recompute_extends_for_url");
                return;
            }
        };

        let Some(class_def_node) = tree
            .root_node()
            .named_child(tree.root_node().named_child_count().saturating_sub(1) as u32)
        else {
            return;
        };

        let children = get_node_children(class_def_node);

        let mut inherited = Vec::new();
        for node in children.iter() {
            if node.kind() != "class_extends" {
                continue;
            }
            for inh in get_node_children(*node) {
                // Newer grammar versions represent inherited entries as `class_name` children and
                // also include bracket nodes. Keep this resilient across versions by filtering.
                if inh.kind() != "class_name" && inh.kind() != "identifier" {
                    continue;
                }
                let Some(name) = get_string_at_byte_range(content.as_str(), inh.byte_range())
                    .map(|s| s.trim().to_string())
                else {
                    generic_skipping_statements(
                        "recompute_extends_for_url",
                        inh.kind(),
                        "Inherited class node",
                    );
                    continue;
                };
                if let Some(id) = self.classes.get(&name).copied() {
                    inherited.push(id);
                }
            }
        }

        if let Some(class) = self.global_semantic_model.classes.get_mut(class_id.0) {
            class.inherited_classes = inherited;
        }
    }

    /// Fetch a tracked document by URL.
    ///
    /// Returns `None` and logs an error if the URL is not present in `self.documents`.
    fn get_document(&self, url: &Url) -> Option<&Document> {
        let Some(document) = self.documents.get(url) else {
            eprintln!("Error: Couldn't find document for url: {}", url.path());
            return None;
        };
        Some(document)
    }

    /// Fetch a tracked document by URL as a mutable reference.
    ///
    /// Returns `None` and logs an error if the URL is not present in `self.documents`.
    fn get_document_mut(&mut self, url: &Url) -> Option<&mut Document> {
        let Some(document) = self.documents.get_mut(url) else {
            eprintln!("Error: Couldn't find document for url: {}", url.path());
            return None;
        };
        Some(document)
    }

    /// Lookup the global symbol (name/range/url) for a public method in a class.
    ///
    /// This first resolves the method's symbol id from `pub_method_defs[class_name][method_name]`,
    /// then retrieves the `MethodGlobalSymbol` from the global semantic model.
    fn get_public_method_symbol(
        &self,
        class_name: &str,
        method_name: &str,
        class_symbol_id: ClassGlobalSymbolId,
    ) -> Option<&MethodGlobalSymbol> {
        let Some(&sym_id) = self
            .pub_method_defs
            .get(class_name)
            .and_then(|m| m.get(method_name))
        else {
            eprintln!(
                "Warning: Failed to get public method symbol id from method locations hashmap: {:?}, for class named {:?}",
                self.pub_method_defs.get(class_name).clone(),
                class_name
            );
            return None;
        };

        let Some(sym) =
            self.global_semantic_model
                .get_method_symbol(class_symbol_id, class_name, sym_id.0)
        else {
            return None;
        };
        Some(sym)
    }

    /// Try to resolve a public variable definition in the current scope only.
    ///
    /// This checks the document's `ScopeTree` at `point` to see if `symbol_name` is mapped to a
    /// `VariableGlobalSymbolId` in the current scope. If found, it looks up the global symbol and
    /// returns `(url, range)`.
    ///
    /// Returns `None` if the symbol is not public in this scope or cannot be resolved.
    fn get_pub_var_symbol_from_current_scope(
        &self,
        symbol_name: &str,
        url: &Url,
        point: Point,
    ) -> Option<(Url, Range)> {
        let (class_symbol_id, var_symbol_id, class_name) = {
            let Some(document) = self.get_document(url) else {
                generic_exit_statements("ProjectData", "get_pub_var_symbol_from_current_scope");
                return None;
            };
            let Some((class_symbol_id, var_symbol_id)) = document
                .scope_tree
                .pub_variable_in_scope(point, symbol_name)
            else {
                generic_exit_statements("ProjectData", "get_pub_var_symbol_from_current_scope");
                return None;
            };
            let Some(class_name) = document.class_name.as_deref() else {
                generic_exit_statements("ProjectData", "get_pub_var_symbol_from_current_scope");
                return None;
            };

            (class_symbol_id, var_symbol_id, class_name)
        };

        let Some(var_symbol) = self.global_semantic_model.get_variable_symbol(
            &class_symbol_id,
            var_symbol_id.0,
            class_name,
        ) else {
            generic_exit_statements("ProjectData", "get_pub_var_symbol_from_current_scope");
            return None;
        };
        if url.clone() != var_symbol.url.clone() {
            eprintln!("ERROR: Expected Url and Var Symbol URL to be the same. URL: {:?}, VAR SYMBOL URL: {:?}", url.path(), var_symbol.url.path());
            generic_exit_statements("ProjectData", "get_pub_var_symbol_from_current_scope");
            return None;
        }
        Some((var_symbol.url.clone(), var_symbol.location))
    }

    /// Resolve a public variable symbol to one or more definition locations.
    ///
    /// If the variable is defined as public in the current scope, this returns only that single
    /// location. Otherwise, it falls back to `pub_var_defs` to return all known public definitions
    /// across classes.
    fn get_pub_variable_symbol(
        &self,
        symbol_name: &str,
        url: &Url,
        point: Point,
    ) -> Vec<(Url, Range)> {
        let mut locations = Vec::new();
        let var_in_scope = self.get_pub_var_symbol_from_current_scope(symbol_name, url, point);
        if var_in_scope.is_some() {
            locations.push(var_in_scope.unwrap());
            return locations;
        }
        let Some(symbol_defs_by_class) = self.pub_var_defs.get(symbol_name) else {
            eprintln!("Couldn't find hashmap associated with given symbol name: {:?}. Pub Var Defs is: \n {:?} \n\n", symbol_name, self.pub_var_defs);
            generic_exit_statements("ProjectData", "get_pub_variable_symbol");
            return locations;
        };
        for (class_name, symbols_defs) in symbol_defs_by_class {
            let Some(class_symbol_id) = self.class_defs.get(class_name) else {
                eprintln!(
                    "Couldn't find class symbol id in class defs for class named {:?}",
                    class_name
                );
                generic_skipping_statements(
                    "get_pub_variable_symbol",
                    class_name.as_str(),
                    "Class",
                );
                continue;
            };
            for def in symbols_defs {
                let Some(symbol) = self.global_semantic_model.get_variable_symbol(
                    class_symbol_id,
                    def.0,
                    class_name,
                ) else {
                    generic_skipping_statements(
                        "get_pub_variable_symbol",
                        class_name.as_str(),
                        "Class Symbol for class named",
                    );
                    continue;
                };
                locations.push((symbol.url.clone(), symbol.location));
            }
        }
        locations
    }

    /// Find the definition location(s) for a variable at a given cursor point in a method.
    ///
    /// Determines whether the symbol should be treated as private (procedure block + not explicitly
    /// declared public in the method) or public. Private symbols are resolved via the document's
    /// `ScopeTree`; public symbols are resolved using the project-wide public variable index.
    pub fn get_variable_symbol_location(
        &self,
        url: Url,
        point: Point,
        symbol_name: String,
        method_name: String,
    ) -> Vec<(Url, Range)> {
        let mut locations = Vec::new();
        let Some(document) = self.get_document(&url) else {
            generic_exit_statements("ProjectData", "get_variable_symbol_location");
            return locations;
        };

        let class_id = match document.class_id {
            Some(id) => id,
            None => {
                eprintln!(
                    "Error: failed to get class id from document for file {:?}",
                    url.path()
                );
                generic_exit_statements("ProjectData", "get_variable_symbol_location");
                return locations;
            }
        };

        let Some(class) = self.global_semantic_model.get_class(class_id.0) else {
            generic_exit_statements("ProjectData", "get_variable_symbol_location");
            return locations;
        };

        let class_name = class.name.as_str();

        let is_procedure_block;
        let mut symbol_is_public = false;

        if let Some(public_method_id) = class.get_public_method_id(&method_name) {
            let Some(method) = self.global_semantic_model.get_method(
                class_id,
                class.name.as_str(),
                public_method_id.0,
            ) else {
                generic_exit_statements("ProjectData", "get_variable_symbol_location");
                return locations;
            };
            let method_is_procedure_block = if method.is_procedure_block.is_some() {
                method.is_procedure_block.unwrap()
            } else if class.is_procedure_block.is_some() {
                class.is_procedure_block.unwrap()
            } else {
                true
            };
            is_procedure_block = method_is_procedure_block;
            if method.public_variables_declared.contains(&symbol_name) {
                symbol_is_public = true;
            }
        } else if let Some(private_method_id) = class.get_private_method_id(&method_name) {
            let Some(local_semantic_model_id) = document.local_semantic_model_id else {
                eprintln!(
                    "Error: document for file {:?} doesn't have local semantic model id",
                    url.path()
                );
                generic_exit_statements("ProjectData", "get_variable_symbol_location");
                return locations;
            };
            let Some(local_semantic_model) = self
                .global_semantic_model
                .get_local_semantic(local_semantic_model_id)
            else {
                generic_exit_statements("ProjectData", "get_variable_symbol_location");
                return locations;
            };
            let Some(method) = local_semantic_model.get_method(private_method_id.0) else {
                generic_exit_statements("ProjectData", "get_variable_symbol_location");
                return locations;
            };
            let method_is_procedure_block = if method.is_procedure_block.is_some() {
                method.is_procedure_block.unwrap()
            } else if class.is_procedure_block.is_some() {
                class.is_procedure_block.unwrap()
            } else {
                true
            };
            is_procedure_block = method_is_procedure_block;

            if method.public_variables_declared.contains(&symbol_name) {
                symbol_is_public = true;
            }
        } else {
            eprintln!(
                "Error: Failed to find a method named {:?} in class: {:?}",
                method_name, class_name
            );
            generic_exit_statements("ProjectData", "get_variable_symbol_location");
            return locations;
        }

        if is_procedure_block && !symbol_is_public {
            // variable is private
            let Some(range) = document
                .scope_tree
                .get_variable_definition(point, symbol_name.as_str())
            else {
                generic_exit_statements("ProjectData", "get_variable_symbol_location");
                return locations;
            };
            locations.push((url.clone(), range));
        } else {
            locations = self.get_pub_variable_symbol(&symbol_name, &url, point);
        }
        eprintln!("Leaving ProjectData function: get_variable_symbol_location.. the number of potential definitions for symbol named: {:?} in method {:?} are: \n {:?}", symbol_name, method_name, locations.len());
        eprintln!("------------------------");
        eprintln!();
        locations
    }

    /// Return locations of methods that override a given public method.
    ///
    /// Looks up the current document's class, confirms `method_name` is a public method, then uses
    /// `override_index.overridden_by` to find overriding methods (public or private) in subclasses.
    ///
    /// Each returned `(Url, Range)` points to the overriding method's definition location.
    pub fn get_method_overrides(&self, url: Url, method_name: String) -> Vec<(Url, Range)> {
        // eprintln!("------------------------");
        // eprintln!(
        //     "In ProjectData function: get_method_overrides.. for method: {:?}",
        //     method_name
        // );
        // eprintln!();
        let mut locations = Vec::new();
        let method_name_str = method_name.as_str();
        let Some(document) = self.get_document(&url) else {
            eprintln!("Aborting function early");
            print_statements_exit_method_overrides_fn(
                method_name_str,
                "Unknown, couldn't access document",
                locations.clone(),
            );
            return locations;
        };

        let class_id = match document.class_id {
            Some(id) => id,
            None => {
                eprintln!(
                    "Error: failed to get class id from document {:?}, aborting function",
                    document
                );
                print_statements_exit_method_overrides_fn(
                    method_name_str,
                    "Unknown, couldn't access document class id",
                    locations.clone(),
                );
                return locations;
            }
        };

        let Some(class) = self.global_semantic_model.get_class(class_id.0) else {
            eprintln!("Aborting function early");
            print_statements_exit_method_overrides_fn(
                method_name_str,
                "Unknown, class DNE",
                locations.clone(),
            );
            return locations;
        };

        let Some(&public_method_id) = class.get_public_method_id(method_name.as_str()) else {
            eprintln!("Aborting function early, method either DNE or is not public");
            print_statements_exit_method_overrides_fn(
                method_name_str,
                class.name.as_str(),
                locations.clone(),
            );
            return locations;
        };

        let method_ref = PublicMethodRef {
            class: class_id,
            id: public_method_id,
        };

        // ---- overridden-by list ----
        let overrides = match self.override_index.overridden_by.get(&method_ref) {
            Some(v) => v,
            None => {
                print_statements_exit_method_overrides_fn(
                    method_name_str,
                    class.name.as_str(),
                    locations.clone(),
                );
                return locations;
            }
        };

        for override_method_ref in overrides {
            let Some(class) = self
                .global_semantic_model
                .get_class(override_method_ref.class.0)
            else {
                generic_skipping_statements(
                    "get_method_overrides",
                    method_name_str,
                    "Override method ref of the method named",
                );
                continue;
            };

            let cls_name = &class.name;

            let overriding_subclass_class_symbol_id = match self.class_defs.get(cls_name).copied() {
                Some(id) => id,
                None => {
                    generic_skipping_statements(
                        "get_method_overrides",
                        method_name_str,
                        "Override method ref of the method named",
                    );
                    continue;
                }
            };

            if let Some(_) = override_method_ref.pub_id {
                let Some(sym) = self.get_public_method_symbol(
                    cls_name.as_str(),
                    method_name.as_str(),
                    overriding_subclass_class_symbol_id,
                ) else {
                    generic_skipping_statements(
                        "get_method_overrides",
                        method_name_str,
                        "Override method ref of the method named",
                    );
                    continue;
                };
                locations.push((sym.url.clone(), sym.location));
            } else {
                // method that is overriding is private.
                let Some(overriding_cls_symbol) = self
                    .global_semantic_model
                    .get_class_symbol(overriding_subclass_class_symbol_id.0, cls_name.as_str())
                else {
                    generic_skipping_statements(
                        "get_method_overrides",
                        method_name_str,
                        "Override method ref of the method named",
                    );
                    continue;
                };
                let cls_url = &overriding_cls_symbol.url;

                let doc = match self.get_document(cls_url) {
                    Some(d) => d,
                    None => continue,
                };

                let Some(sym) = doc
                    .scope_tree
                    .get_private_method_symbol(method_name.as_str())
                else {
                    generic_skipping_statements(
                        "get_method_overrides",
                        method_name_str,
                        "Override method ref of the method named",
                    );
                    continue;
                };
                locations.push((cls_url.clone(), sym.location));
            }
        }
        locations
    }

    /// Return dependency tracker snapshots, optionally filtered by class name.
    ///
    /// When `class_name` is provided, returns at most one entry for that class.
    /// When omitted, returns all tracked classes sorted by class name.
    pub fn get_dependency_trackers(
        &self,
        class_name: Option<&str>,
    ) -> Vec<(String, ClassDependencyTracker)> {
        let mut results = Vec::new();

        if let Some(class_name) = class_name {
            let Some(class_id) = self.classes.get(class_name).copied() else {
                return results;
            };
            if let Some(tracker) = self.dependency_trackers.get(&class_id) {
                results.push((class_name.to_string(), tracker.clone()));
            }
            return results;
        }

        for (name, class_id) in &self.classes {
            if let Some(tracker) = self.dependency_trackers.get(class_id) {
                results.push((name.clone(), tracker.clone()));
            }
        }
        results.sort_by(|a, b| a.0.cmp(&b.0));
        results
    }
}

impl ProjectState {
    /// Create a new `ProjectState` with default configuration and empty indexing state.
    ///
    /// Initializes shared parsers, an empty `ProjectData` store, and leaves `project_root_path`
    /// unset (expected to be populated during LSP initialization).
    pub fn new() -> Self {
        Self {
            project_root_path: OnceLock::new(),
            parsers: WorkspaceParsers::new(),
            data: RwLock::new(ProjectData {
                config: Config::default(),
                documents: HashMap::new(),
                global_semantic_model: GlobalSemanticModel::new(),
                classes: HashMap::new(),
                routines: HashMap::new(),
                class_defs: HashMap::new(),
                routine_defs: HashMap::new(),
                pub_method_defs: HashMap::new(),
                pub_procedure_defs: HashMap::new(),
                pub_subroutine_defs: HashMap::new(),
                pub_var_defs: HashMap::new(),
                routine_pub_var_defs: HashMap::new(),
                override_index: OverrideIndex::new(),
                pub_oref_defs: HashMap::new(),
                routine_pub_oref_defs: HashMap::new(),
                dependency_trackers: HashMap::new(),
            }),
        }
    }

    /// Handle an LSP `textDocument/didOpen` by parsing and committing the document.
    ///
    /// Parses the text with the appropriate Tree-sitter grammar, derives the class name for `.cls`
    /// files, then updates project state inside a single write lock:
    /// - Adds the document if new, or updates it if contents/type changed
    /// - Rebuilds inheritance/override/call/variable indexes for affected state
    pub fn handle_document_opened(
        &self,
        url: Url,
        text: String,
        file_type: FileType,
        version: i32,
    ) {
        // Parse OUTSIDE lock
        let tree = match file_type {
            FileType::Cls => match self.parsers.cls.lock().parse(&text, None) {
                Some(t) => t,
                None => {
                    eprintln!("parse failed for cls file with content: {}", text);
                    generic_exit_statements("ProjectState", "handle_document_opened");
                    return;
                }
            },
            FileType::Routine => match self.parsers.routine.lock().parse(&text, None) {
                Some(t) => t,
                None => {
                    eprintln!("parse failed for routine file with content: {}", text);
                    generic_exit_statements("ProjectState", "handle_document_opened");
                    return;
                }
            },
            FileType::Xml => match self.parsers.xml.lock().parse(&text, None) {
                Some(t) => t,
                None => {
                    eprintln!("parse failed for xml file with content: {}", text);
                    generic_exit_statements("ProjectState", "handle_document_opened");
                    return;
                }
            },
        };

        eprintln!(
            "IN HANDLE_DOCUMENT_OPENED: {:?}",
            tree.root_node().named_child(0)
        );

        if file_type == FileType::Xml {
            let mut data = self.data.write();
            let existing_snapshot = data
                .documents
                .get(&url)
                .map(|d| (d.content.clone(), d.file_type.clone()));

            match existing_snapshot {
                None => {
                    data.add_document(url, text, tree, file_type, None, None, Some(version));
                }
                Some((old_text, old_type)) => {
                    if old_text != text || old_type != file_type {
                        data.update_document(url, tree, file_type, version, &text);
                    } else if let Some(doc) = data.documents.get_mut(&url) {
                        doc.version = Some(version);
                    }
                }
            }
            return;
        }

        if file_type == FileType::Routine {
            let Some(routine_name) =
                get_routine_name_from_root(&text, tree.root_node(), Path::new(url.path()))
            else {
                generic_exit_statements("ProjectState", "handle_document_opened");
                return;
            };
            // Commit INSIDE one lock
            let mut data = self.data.write();

            let existing_snapshot = data
                .documents
                .get(&url)
                .map(|d| (d.content.clone(), d.file_type.clone()));

            match existing_snapshot {
                None => {
                    data.add_document(
                        url.clone(),
                        text,
                        tree,
                        file_type,
                        None,
                        Some(routine_name),
                        Some(version),
                    );
                    // IMPORTANT: build override index/calls/vars for new doc too
                    data.build_inheritance_and_variables(Some(url), Vec::new());
                }
                Some((old_text, old_type)) => {
                    if old_text != text || old_type != file_type {
                        data.update_document(url, tree, file_type, version, &text);
                    } else {
                        if let Some(doc) = data.documents.get_mut(&url) {
                            doc.version = Some(version);
                        }
                    }
                }
            }
        } else {
            let Some(class_name) = get_class_name_from_root(&text, tree.root_node()) else {
                generic_exit_statements("ProjectState", "handle_document_opened");
                return;
            };

            // Commit INSIDE one lock
            let mut data = self.data.write();

            let existing_snapshot = data
                .documents
                .get(&url)
                .map(|d| (d.content.clone(), d.file_type.clone()));

            match existing_snapshot {
                None => {
                    data.add_document(
                        url.clone(),
                        text,
                        tree,
                        file_type,
                        Some(class_name),
                        None,
                        Some(version),
                    );
                    // IMPORTANT: build override index/calls/vars for new doc too
                    data.build_inheritance_and_variables(Some(url), Vec::new());
                }
                Some((old_text, old_type)) => {
                    if old_text != text || old_type != file_type {
                        data.update_document(url, tree, file_type, version, &text);
                    } else {
                        if let Some(doc) = data.documents.get_mut(&url) {
                            doc.version = Some(version);
                        }
                    }
                }
            }
        }
    }

    /// Wrapper to read document info from the inner `ProjectData`.
    pub fn get_document_info(&self, url: &Url) -> Option<(FileType, String, i32, Tree)> {
        self.data.read().get_document_info(url)
    }

    /// Wrapper to update a document inside the inner `ProjectData`
    pub fn update_document(
        &self,
        url: Url,
        tree: Tree,
        file_type: FileType,
        version: i32,
        content: &str,
    ) {
        self.data
            .write()
            .update_document(url, tree, file_type, version, content);
    }

    pub fn refactor_document(&self, url: &Url, refactor_level: RefactorLevel) -> Option<String> {
        self.data.read().refactor_document(url, refactor_level)
    }

    pub fn refactor(&self, refactor_level: RefactorLevel) -> Vec<(String, Url)> {
        self.data.read().refactor(refactor_level)
    }

    /// Return the project root path, if initialized.
    pub fn root_path(&self) -> Option<&std::path::Path> {
        self.project_root_path.get().and_then(|o| o.as_deref())
    }
}
