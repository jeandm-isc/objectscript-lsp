use crate::common::{generic_exit_statements, start_of_function, successful_exit};
use crate::local_semantic::LocalSemanticModel;
use crate::override_index::OverrideIndex;
use crate::parse_structures::{
    Class, ClassId, DfsState, Language, LocalSemanticModelId, Method, MethodRef, Oref,
    PrivateMethodId, Procedure, PublicMethodId, PublicMethodRef, PublicOrefId, PublicVarId,
    Routine, RoutineId, Subroutine, Variable,
};
use crate::scope_structures::{
    ClassGlobalSymbol, ClassGlobalSymbolId, MethodGlobalSymbol, MethodGlobalSymbolId,
    ProcedureGlobalSymbol, ProcedureGlobalSymbolId, RoutineGlobalSymbol, RoutineGlobalSymbolId,
    SubroutineGlobalSymbol, SubroutineGlobalSymbolId, VariableGlobalSymbol, VariableGlobalSymbolId,
};
use std::collections::HashMap;
use tower_lsp::lsp_types::Url;
use tree_sitter::Range;

/// Holds the semantic information and symbols for classes, public methods, and public variables.
#[derive(Clone, Debug)]
pub struct GlobalSemanticModel {
    /// Stores public variables per class.
    pub variables: HashMap<ClassId, Vec<Variable>>,
    /// Stores public variables per routine.
    pub routine_variables: HashMap<RoutineId, Vec<Variable>>,

    /// Stores public orefs per class.
    pub orefs: HashMap<ClassId, Vec<Oref>>,
    /// Stores public orefs per routine.
    pub routine_orefs: HashMap<RoutineId, Vec<Oref>>,

    /// Stores all classes in a workspace.
    pub classes: Vec<Class>,
    /// Stores all routines in a workspace.
    pub routines: Vec<Routine>,
    /// Stores public methods per class.
    pub methods: HashMap<ClassId, Vec<Method>>,
    /// Stores public procedures per routine.
    pub procedures: HashMap<RoutineId, Vec<Procedure>>,
    /// Stores public subroutines per routine.
    pub subroutines: HashMap<RoutineId, Vec<Subroutine>>,
    /// Stores all local semantic models in a workspace.
    pub private: Vec<LocalSemanticModel>,
    /// Stores all class symbols in a workspace.
    pub class_defs: Vec<ClassGlobalSymbol>,
    /// Stores all routine symbols in a workspace.
    pub routine_defs: Vec<RoutineGlobalSymbol>,
    /// Stores Method Global Symbols per Class Global Symbol
    pub method_defs: HashMap<ClassGlobalSymbolId, Vec<MethodGlobalSymbol>>,
    /// Stores Procedure Global Symbols per Routine Global Symbol
    pub procedure_defs: HashMap<RoutineGlobalSymbolId, Vec<ProcedureGlobalSymbol>>,
    /// Stores Subroutine Global Symbols per Routine Global Symbol
    pub subroutine_defs: HashMap<RoutineGlobalSymbolId, Vec<SubroutineGlobalSymbol>>,
    /// Stores Variable Global Symbols per Class Global Symbol
    pub variable_defs: HashMap<ClassGlobalSymbolId, Vec<VariableGlobalSymbol>>,
    /// Stores Variable Global Symbols per Routine Global Symbol
    pub routine_variable_defs: HashMap<RoutineGlobalSymbolId, Vec<VariableGlobalSymbol>>,
}

impl GlobalSemanticModel {
    /// Creates an empty `GlobalSemanticModel` with all tables initialized.
    ///
    /// This initializes storage for classes, methods, variables, local semantic models, and
    /// symbol-definition maps, but does not populate any semantic data.
    pub fn new() -> Self {
        Self {
            variables: HashMap::new(),
            routine_variables: HashMap::new(),
            orefs: HashMap::new(),
            routine_orefs: HashMap::new(),
            classes: Vec::new(),
            routines: Vec::new(),
            methods: HashMap::new(),
            procedures: HashMap::new(),
            subroutines: HashMap::new(),
            private: Vec::new(),
            class_defs: Vec::new(),
            routine_defs: Vec::new(),
            method_defs: HashMap::new(),
            procedure_defs: HashMap::new(),
            subroutine_defs: HashMap::new(),
            variable_defs: HashMap::new(),
            routine_variable_defs: HashMap::new(),
        }
    }

    /// Given a Variable, adds the variable to the vec corresponding to the class the variable is defined in.
    /// Returns PublicVarId, which corresponds to the index which the Variable is stored.
    pub fn new_variable(&mut self, variable: Variable, class_id: &ClassId) -> PublicVarId {
        start_of_function("GlobalSemanticModel", "new_variable");
        let vars = self.variables.entry(class_id.clone()).or_insert(Vec::new());
        let id = PublicVarId(vars.len());
        eprintln!(
            "current variables for associated class are: {sep} {:?} {sep}",
            vars,
            sep = "\n\n"
        );
        eprintln!(
            "Info: Adding variable to global semantic model: {sep} {:?} {sep}",
            variable,
            sep = "\n\n"
        );
        vars.push(variable);
        successful_exit("GlobalSemanticModel", "new_variable");
        id
    }

    /// Given a Variable, adds the variable to the vec corresponding to the routine the variable is defined in.
    pub fn new_routine_variable(
        &mut self,
        variable: Variable,
        routine_id: &RoutineId,
    ) -> PublicVarId {
        start_of_function("GlobalSemanticModel", "new_routine_variable");
        let vars = self
            .routine_variables
            .entry(*routine_id)
            .or_insert(Vec::new());
        let id = PublicVarId(vars.len());
        vars.push(variable);
        successful_exit("GlobalSemanticModel", "new_routine_variable");
        id
    }

    /// Given an Oref, adds the Oref to the vec corresponding to the class the oref is defined in.
    /// Returns PublicOrefId, which corresponds to the index which the Oref is stored.
    pub fn new_oref(&mut self, oref: Oref, class_id: &ClassId) -> PublicOrefId {
        start_of_function("GlobalSemanticModel", "new_oref");
        let orefs = self.orefs.entry(class_id.clone()).or_insert(Vec::new());
        let id = PublicOrefId(orefs.len());
        eprintln!(
            "current orefs for associated class are: {sep} {:?} {sep}",
            orefs,
            sep = "\n\n"
        );
        eprintln!(
            "Info: Adding variable to global semantic model: {sep} {:?} {sep}",
            oref,
            sep = "\n\n"
        );
        orefs.push(oref);
        successful_exit("GlobalSemanticModel", "new_oref");
        id
    }

    /// Given an Oref, adds the Oref to the vec corresponding to the routine the oref is defined in.
    pub fn new_routine_oref(&mut self, oref: Oref, routine_id: &RoutineId) -> PublicOrefId {
        start_of_function("GlobalSemanticModel", "new_routine_oref");
        let orefs = self.routine_orefs.entry(*routine_id).or_insert(Vec::new());
        let id = PublicOrefId(orefs.len());
        orefs.push(oref);
        successful_exit("GlobalSemanticModel", "new_routine_oref");
        id
    }

    /// Given a Class, adds the class to the `self.classes` vec, returning ClassId, which
    /// corresponds to the index that the Class is stored.
    pub fn new_class(&mut self, class: Class) -> ClassId {
        start_of_function("GlobalSemanticModel", "new_class");
        let id = ClassId(self.classes.len());
        let classes = &mut self.classes;
        eprintln!(
            "Info: Current classes in global semantic model are {sep} {:?} {sep}",
            classes,
            sep = "\n\n"
        );
        eprintln!(
            "Info: Adding class {} to global semantic model",
            class.name.clone()
        );
        classes.push(class);
        successful_exit("GlobalSemanticModel", "new_class");
        id
    }

    /// Given a Routine, adds the routine to the `self.routines` vec, returning RoutineId.
    pub fn new_routine(&mut self, routine: Routine) -> RoutineId {
        start_of_function("GlobalSemanticModel", "new_routine");
        let id = RoutineId(self.routines.len());
        self.routines.push(routine);
        successful_exit("GlobalSemanticModel", "new_routine");
        id
    }

    /// Given a Method, adds the method to the vec corresponding to the class the method is defined in.
    pub fn new_method(&mut self, method: Method, class_id: ClassId) {
        start_of_function("GlobalSemanticModel", "new_method");
        let methods = self.methods.entry(class_id.clone()).or_insert(Vec::new());
        eprintln!(
            "Info: Current public methods for associated class are {sep} {:?} {sep}",
            methods,
            sep = "\n\n"
        );
        eprintln!(
            "Info: Adding method {} to global semantic model",
            method.name.clone()
        );
        methods.push(method);
        successful_exit("GlobalSemanticModel", "new_method");
    }

    /// Given a Procedure, adds the procedure to the vec corresponding to the routine it belongs to.
    pub fn new_procedure(&mut self, procedure: Procedure, routine_id: RoutineId) {
        start_of_function("GlobalSemanticModel", "new_procedure");
        self.procedures
            .entry(routine_id)
            .or_insert(Vec::new())
            .push(procedure);
        successful_exit("GlobalSemanticModel", "new_procedure");
    }

    /// Given a Subroutine, adds the subroutine to the vec corresponding to the routine it belongs to.
    pub fn new_subroutine(&mut self, subroutine: Subroutine, routine_id: RoutineId) {
        start_of_function("GlobalSemanticModel", "new_subroutine");
        self.subroutines
            .entry(routine_id)
            .or_insert(Vec::new())
            .push(subroutine);
        successful_exit("GlobalSemanticModel", "new_subroutine");
    }

    /// Appends a new `LocalSemanticModel` to the global store `self.private` and returns its stable id.
    ///
    /// The returned `LocalSemanticModelId` is the index in the internal `private` vector.
    pub fn new_local_semantic(
        &mut self,
        local_semantic: LocalSemanticModel,
    ) -> LocalSemanticModelId {
        start_of_function("GlobalSemanticModel", "new_local_semantic");
        let id = LocalSemanticModelId(self.private.len());
        let lsms = &mut self.private;
        eprintln!(
            "Info: Current local semantic models are {sep} {:?} {sep}",
            lsms,
            sep = "\n\n"
        );
        lsms.push(local_semantic);
        successful_exit("GlobalSemanticModel", "new_local_semantic");
        id
    }

    /// Returns a mutable reference to the local semantic model with the given id.
    ///
    /// Logs a warning and returns `None` if `lsm_id` is out of bounds.
    pub fn get_local_semantic_mut(
        &mut self,
        lsm_id: LocalSemanticModelId,
    ) -> Option<&mut LocalSemanticModel> {
        let result = self.private.get_mut(lsm_id.0);
        start_of_function("GlobalSemanticModel", "get_local_semantic_mut");
        match result {
            None => {
                generic_exit_statements("GlobalSemanticModel", "get_local_semantic_mut");
                eprintln!("Warning: Failed to get local semantic model: Index {:?} out of bounds for local semantic models vector: {sep} {:?} {sep}", lsm_id.0,result, sep= "\n");
                result
            }
            Some(_) => {
                successful_exit("GlobalSemanticModel", "get_local_semantic_mut");
                result
            }
        }
    }

    /// Fetches an immutable reference to a method by `(class_id, index)`.
    ///
    /// Looks up the method vector for `class_id` and then indexes into it. Logs and returns `None`
    /// if the class has no recorded methods or `index` is out of bounds.
    pub fn get_method(&self, class_id: ClassId, class_name: &str, index: usize) -> Option<&Method> {
        start_of_function("GlobalSemanticModel", "get_method");
        let Some(methods) = self.methods.get(&class_id) else {
            eprintln!(
                "Warning: no methods are documented in global semantic model for class named {:?}",
                class_name
            );
            generic_exit_statements("GlobalSemanticModel", "get_method");
            return None;
        };
        let Some(method) = methods.get(index) else {
            eprintln!("Warning: Index {:?} is out of range, failed to get method from the methods vec: {:?} for class named: {:?}", index, methods, class_name);
            generic_exit_statements("GlobalSemanticModel", "get_method");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_method");
        Some(method)
    }

    /// Returns an immutable reference to the routine at `index` in the routines table.
    pub fn get_routine(&self, index: usize) -> Option<&Routine> {
        start_of_function("GlobalSemanticModel", "get_routine");
        let result = self.routines.get(index);
        match result {
            None => {
                generic_exit_statements("GlobalSemanticModel", "get_routine");
                result
            }
            Some(_) => {
                successful_exit("GlobalSemanticModel", "get_routine");
                result
            }
        }
    }

    /// Fetches an immutable reference to a public procedure by `(routine_id, index)`.
    pub fn get_procedure(
        &self,
        routine_id: RoutineId,
        routine_name: &str,
        index: usize,
    ) -> Option<&Procedure> {
        start_of_function("GlobalSemanticModel", "get_procedure");
        let Some(procedures) = self.procedures.get(&routine_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_procedure");
            eprintln!(
                "Warning: no procedures are documented in global semantic model for routine named {:?}",
                routine_name
            );
            return None;
        };
        let Some(procedure) = procedures.get(index) else {
            generic_exit_statements("GlobalSemanticModel", "get_procedure");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_procedure");
        Some(procedure)
    }

    /// Fetches an immutable reference to a public subroutine by `(routine_id, index)`.
    pub fn get_subroutine(
        &self,
        routine_id: RoutineId,
        routine_name: &str,
        index: usize,
    ) -> Option<&Subroutine> {
        start_of_function("GlobalSemanticModel", "get_subroutine");
        let Some(subroutines) = self.subroutines.get(&routine_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_subroutine");
            eprintln!(
                "Warning: no subroutines are documented in global semantic model for routine named {:?}",
                routine_name
            );
            return None;
        };
        let Some(subroutine) = subroutines.get(index) else {
            generic_exit_statements("GlobalSemanticModel", "get_subroutine");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_subroutine");
        Some(subroutine)
    }

    /// Returns an immutable reference to the class at `index` in the classes table.
    ///
    /// Logs a warning and returns `None` if `index` is out of bounds.
    pub fn get_class(&self, index: usize) -> Option<&Class> {
        start_of_function("GlobalSemanticModel", "get_class");
        let result = self.classes.get(index);

        match result {
            None => {
                eprintln!("Warning: Index {:?} is out of range, failed to get class from the classes vec: {:?}", index, self.classes);
                generic_exit_statements("GlobalSemanticModel", "get_class");
                result
            }
            Some(_) => {
                successful_exit("GlobalSemanticModel", "get_class");
                result
            }
        }
    }

    /// Returns the `ClassGlobalSymbol` at `index` in the class symbol table.
    ///
    /// Logs a warning and returns `None` if `index` is out of bounds.
    pub fn get_class_symbol(&self, index: usize, class_name: &str) -> Option<&ClassGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_class_symbol");
        let Some(class_global_symbol) = self.class_defs.get(index) else {
            eprintln!("Warning: Index {:?} is out of range, failed to get class symbol from the class defs vec: {:?} for class named {:?}", index, self.class_defs, class_name);
            generic_exit_statements("GlobalSemanticModel", "get_class_symbol");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_class_symbol");
        Some(class_global_symbol)
    }

    /// Returns the `RoutineGlobalSymbol` at `index` in the routine symbol table.
    pub fn get_routine_symbol(
        &self,
        index: usize,
        routine_name: &str,
    ) -> Option<&RoutineGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_routine_symbol");
        let Some(routine_global_symbol) = self.routine_defs.get(index) else {
            generic_exit_statements("GlobalSemanticModel", "get_routine_symbol");
            eprintln!(
                "Warning: failed to get routine symbol at index {:?} for routine {:?}",
                index, routine_name
            );
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_routine_symbol");
        Some(routine_global_symbol)
    }

    /// Fetches a mutable reference to a method by `(class_id, index)`.
    ///
    /// Logs and returns `None` if the class has no recorded methods or `index` is out of bounds.
    pub fn get_mut_method(
        &mut self,
        class_id: ClassId,
        class_name: &str,
        index: usize,
    ) -> Option<&mut Method> {
        start_of_function("GlobalSemanticModel", "get_mut_method");
        let Some(methods) = self.methods.get_mut(&class_id) else {
            eprintln!(
                "Warning: no methods are documented in global semantic model for class named {:?}",
                class_name
            );
            generic_exit_statements("GlobalSemanticModel", "get_mut_method");
            return None;
        };

        if index >= methods.len() {
            eprintln!("Warning: Index {:?} is out of range, failed to get method from the methods vec of len: {:?} for class named: {:?}", index, methods.len(), class_name);
            generic_exit_statements("GlobalSemanticModel", "get_mut_method");
        }
        let Some(method) = methods.get_mut(index) else {
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_mut_method");
        Some(method)
    }

    /// Fetches a mutable reference to a routine by `(routine_id)`.
    pub fn get_mut_routine(
        &mut self,
        routine_id: RoutineId,
        routine_name: &str,
    ) -> Option<&mut Routine> {
        start_of_function("GlobalSemanticModel", "get_mut_routine");
        let Some(routine) = self.routines.get_mut(routine_id.0) else {
            generic_exit_statements("GlobalSemanticModel", "get_mut_routine");
            eprintln!(
                "Warning: no routine documented in global semantic model for {:?}",
                routine_name
            );
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_mut_routine");
        Some(routine)
    }

    /// Fetches a mutable reference to a public procedure by `(routine_id, index)`.
    pub fn get_mut_procedure(
        &mut self,
        routine_id: RoutineId,
        routine_name: &str,
        index: usize,
    ) -> Option<&mut Procedure> {
        start_of_function("GlobalSemanticModel", "get_mut_procedure");
        let Some(procedures) = self.procedures.get_mut(&routine_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_mut_procedure");
            eprintln!(
                "Warning: no procedures are documented in global semantic model for routine named {:?}",
                routine_name
            );
            return None;
        };
        let Some(procedure) = procedures.get_mut(index) else {
            generic_exit_statements("GlobalSemanticModel", "get_mut_procedure");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_mut_procedure");
        Some(procedure)
    }

    /// Fetches a mutable reference to a public subroutine by `(routine_id, index)`.
    pub fn get_mut_subroutine(
        &mut self,
        routine_id: RoutineId,
        routine_name: &str,
        index: usize,
    ) -> Option<&mut Subroutine> {
        start_of_function("GlobalSemanticModel", "get_mut_subroutine");
        let Some(subroutines) = self.subroutines.get_mut(&routine_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_mut_subroutine");
            eprintln!(
                "Warning: no subroutines are documented in global semantic model for routine named {:?}",
                routine_name
            );
            return None;
        };
        let Some(subroutine) = subroutines.get_mut(index) else {
            generic_exit_statements("GlobalSemanticModel", "get_mut_subroutine");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_mut_subroutine");
        Some(subroutine)
    }

    /// Returns the `MethodGlobalSymbol` for a class symbol by symbol index.
    ///
    /// Logs and returns `None` if the class has no method symbols recorded or `method_symbol_id` is
    /// out of bounds.
    pub fn get_method_symbol(
        &self,
        class_symbol_id: ClassGlobalSymbolId,
        class_name: &str,
        method_symbol_id: usize,
    ) -> Option<&MethodGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_method_symbol");
        let Some(method_symbols) = self.method_defs.get(&class_symbol_id) else {
            eprintln!("Warning: no method symbols are documented in global semantic model for class named {:?}", class_name);
            generic_exit_statements("GlobalSemanticModel", "get_method_symbol");
            return None;
        };

        let Some(sym) = method_symbols.get(method_symbol_id) else {
            eprintln!("Warning: Index {:?} is out of range, failed to get method symbol from the method symbols vec: {:?} for class named: {:?}", method_symbol_id, method_symbols, class_name);
            generic_exit_statements("GlobalSemanticModel", "get_method_symbol");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_method_symbol");
        Some(sym)
    }

    /// Returns the `ProcedureGlobalSymbol` for a routine symbol by symbol index.
    pub fn get_procedure_symbol(
        &self,
        routine_symbol_id: RoutineGlobalSymbolId,
        routine_name: &str,
        procedure_symbol_id: usize,
    ) -> Option<&ProcedureGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_procedure_symbol");
        let Some(procedure_symbols) = self.procedure_defs.get(&routine_symbol_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_procedure_symbol");
            eprintln!(
                "Warning: no procedure symbols are documented in global semantic model for routine named {:?}",
                routine_name
            );
            return None;
        };
        let Some(sym) = procedure_symbols.get(procedure_symbol_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_procedure_symbol");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_procedure_symbol");
        Some(sym)
    }

    /// Returns the `SubroutineGlobalSymbol` for a routine symbol by symbol index.
    pub fn get_subroutine_symbol(
        &self,
        routine_symbol_id: RoutineGlobalSymbolId,
        routine_name: &str,
        subroutine_symbol_id: usize,
    ) -> Option<&SubroutineGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_subroutine_symbol");
        let Some(subroutine_symbols) = self.subroutine_defs.get(&routine_symbol_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_subroutine_symbol");
            eprintln!(
                "Warning: no subroutine symbols are documented in global semantic model for routine named {:?}",
                routine_name
            );
            return None;
        };
        let Some(sym) = subroutine_symbols.get(subroutine_symbol_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_subroutine_symbol");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_subroutine_symbol");
        Some(sym)
    }

    /// Returns an immutable reference to the local semantic model with the given id.
    ///
    /// Logs a warning and returns `None` if `lsm_id` is out of bounds.
    pub fn get_local_semantic(&self, lsm_id: LocalSemanticModelId) -> Option<&LocalSemanticModel> {
        start_of_function("GlobalSemanticModel", "get_local_semantic");
        let result = self.private.get(lsm_id.0);
        match result {
            None => {
                eprintln!("Warning: Failed to get local semantic model: Index {:?} out of bounds for local semantic models vector: {sep} {:?} {sep}", lsm_id.0, self.private, sep= "\n");
                generic_exit_statements("GlobalSemanticModel", "get_local_semantic");
                result
            }
            Some(_) => {
                successful_exit("GlobalSemanticModel", "get_local_semantic");
                result
            }
        }
    }

    /// Returns the `VariableGlobalSymbol` at the given index for an Oref within the given class.
    ///
    /// Logs and returns `None` if the class has no variable symbols recorded or `index` is out of bounds.
    pub fn get_oref_symbol(
        &self,
        class_symbol_id: &ClassGlobalSymbolId,
        index: usize,
        class_name: &str,
    ) -> Option<&VariableGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_variable_symbol");
        let Some(var_symbols) = self.variable_defs.get(class_symbol_id) else {
            eprintln!("Warning: no variable symbols are documented in global semantic model for class named {:?}", class_name);
            generic_exit_statements("GlobalSemanticModel", "get_variable_symbol");
            return None;
        };
        let Some(var_symbol) = var_symbols.get(index) else {
            eprintln!("Warning: Index {:?} is out of range, failed to get variable symbol from the methods vec: {:?} for class named: {:?}", index, var_symbols, class_name);
            generic_exit_statements("GlobalSemanticModel", "get_variable_symbol");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_variable_symbol");
        Some(var_symbol)
    }

    /// Returns the `VariableGlobalSymbol` for a class symbol by symbol index.
    ///
    /// Logs and returns `None` if the class has no variable symbols recorded or `index` is out of bounds.
    pub fn get_variable_symbol(
        &self,
        class_symbol_id: &ClassGlobalSymbolId,
        index: usize,
        class_name: &str,
    ) -> Option<&VariableGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_variable_symbol");
        let Some(var_symbols) = self.variable_defs.get(class_symbol_id) else {
            eprintln!("Warning: no variable symbols are documented in global semantic model for class named {:?}", class_name);
            generic_exit_statements("GlobalSemanticModel", "get_variable_symbol");
            return None;
        };
        let Some(var_symbol) = var_symbols.get(index) else {
            eprintln!("Warning: Index {:?} is out of range, failed to get variable symbol from the methods vec: {:?} for class named: {:?}", index, var_symbols, class_name);
            generic_exit_statements("GlobalSemanticModel", "get_variable_symbol");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_variable_symbol");
        Some(var_symbol)
    }

    /// Returns the `VariableGlobalSymbol` for a routine symbol by symbol index.
    pub fn get_routine_variable_symbol(
        &self,
        routine_symbol_id: &RoutineGlobalSymbolId,
        index: usize,
        routine_name: &str,
    ) -> Option<&VariableGlobalSymbol> {
        start_of_function("GlobalSemanticModel", "get_routine_variable_symbol");
        let Some(var_symbols) = self.routine_variable_defs.get(routine_symbol_id) else {
            generic_exit_statements("GlobalSemanticModel", "get_routine_variable_symbol");
            eprintln!(
                "Warning: no variable symbols are documented in global semantic model for routine named {:?}",
                routine_name
            );
            return None;
        };
        let Some(var_symbol) = var_symbols.get(index) else {
            generic_exit_statements("GlobalSemanticModel", "get_routine_variable_symbol");
            return None;
        };
        successful_exit("GlobalSemanticModel", "get_routine_variable_symbol");
        Some(var_symbol)
    }

    /// Clears all semantic state associated with a re-parsed document.
    ///
    /// Resets the class entry, removes method/variable tables for `class_id`, and clears the
    /// associated local semantic model. Use this when a document is being reparsed, not deleted.
    pub fn reset_doc_semantics(
        &mut self,
        class_id: ClassId,
        class_name: String,
        local_semantic_model_id: LocalSemanticModelId,
    ) {
        start_of_function("GlobalSemanticModel", "reset_doc_semantics");
        let Some(class) = self.classes.get_mut(class_id.0) else {
            eprintln!("Error: class named {:?} not found", class_name);
            generic_exit_statements("GlobalSemanticModel", "reset_doc_semantics");
            return;
        };
        class.clear(class_name, true);
        self.methods.remove(&class_id);
        self.variables.remove(&class_id);
        self.orefs.remove(&class_id);
        // reset everything in the local semantic model
        let Some(local_semantic_model) = self.private.get_mut(local_semantic_model_id.0) else {
            eprintln!("In reset doc semantics, Error: local model not found");
            generic_exit_statements("GlobalSemanticModel", "reset_doc_semantics");
            return;
        };
        local_semantic_model.clear();
        successful_exit("GlobalSemanticModel", "reset_doc_semantics");
    }

    /// Clears all semantic state associated with a re-parsed routine document.
    pub fn reset_routine_doc_semantics(
        &mut self,
        routine_id: RoutineId,
        routine_name: String,
        local_semantic_model_id: LocalSemanticModelId,
    ) {
        start_of_function("GlobalSemanticModel", "reset_routine_doc_semantics");
        let Some(routine) = self.routines.get_mut(routine_id.0) else {
            generic_exit_statements("GlobalSemanticModel", "reset_routine_doc_semantics");
            eprintln!("Error: routine named {:?} not found", routine_name);
            return;
        };
        routine.clear(routine_name, true);
        self.procedures.remove(&routine_id);
        self.subroutines.remove(&routine_id);
        self.routine_variables.remove(&routine_id);
        self.routine_orefs.remove(&routine_id);
        let Some(local_semantic_model) = self.private.get_mut(local_semantic_model_id.0) else {
            generic_exit_statements("GlobalSemanticModel", "reset_routine_doc_semantics");
            return;
        };
        local_semantic_model.clear();
        successful_exit("GlobalSemanticModel", "reset_routine_doc_semantics");
    }

    /// Marks the class symbol as inactive and removes all method/variable symbols for the document.
    pub fn remove_document_symbols(&mut self, class_symbol_id: ClassGlobalSymbolId) {
        start_of_function("GlobalSemanticModel", "remove_document_symbols");
        let Some(class_symbol) = self.class_defs.get_mut(class_symbol_id.0) else {
            eprintln!("In remove_document_symbols, Error: class symbol not found");
            generic_exit_statements("GlobalSemanticModel", "remove_document_symbols");
            return;
        };
        class_symbol.alive = false;
        // remove all the method and variables symbols defined in given class
        self.method_defs.remove(&class_symbol_id);
        self.variable_defs.remove(&class_symbol_id);
        successful_exit("GlobalSemanticModel", "remove_document_symbols");
    }

    /// Marks the routine symbol as inactive and removes all procedure/subroutine/variable symbols for the document.
    pub fn remove_routine_document_symbols(&mut self, routine_symbol_id: RoutineGlobalSymbolId) {
        start_of_function("GlobalSemanticModel", "remove_routine_document_symbols");
        let Some(routine_symbol) = self.routine_defs.get_mut(routine_symbol_id.0) else {
            generic_exit_statements("GlobalSemanticModel", "remove_routine_document_symbols");
            return;
        };
        routine_symbol.alive = false;
        self.procedure_defs.remove(&routine_symbol_id);
        self.subroutine_defs.remove(&routine_symbol_id);
        self.routine_variable_defs.remove(&routine_symbol_id);
        successful_exit("GlobalSemanticModel", "remove_routine_document_symbols");
    }

    /// Updates an existing class symbol’s metadata and marks it as alive.
    pub fn update_class_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
        symbol_id: ClassGlobalSymbolId,
    ) {
        start_of_function("GlobalSemanticModel", "update_class_symbol");
        let Some(symbol) = self.class_defs.get_mut(symbol_id.0) else {
            eprintln!("In update_class_symbol, Error: class symbol not found");
            generic_exit_statements("GlobalSemanticModel", "update_class_symbol");
            return;
        };
        symbol.alive = true;
        symbol.name = name;
        symbol.location = range;
        symbol.url = url;
        successful_exit("GlobalSemanticModel", "update_class_symbol");
    }

    /// Updates an existing routine symbol’s metadata and marks it as alive.
    pub fn update_routine_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
        symbol_id: RoutineGlobalSymbolId,
    ) {
        start_of_function("GlobalSemanticModel", "update_routine_symbol");
        let Some(symbol) = self.routine_defs.get_mut(symbol_id.0) else {
            generic_exit_statements("GlobalSemanticModel", "update_routine_symbol");
            return;
        };
        symbol.alive = true;
        symbol.name = name;
        symbol.location = range;
        symbol.url = url;
        successful_exit("GlobalSemanticModel", "update_routine_symbol");
    }

    /// Creates a new class symbol entry and returns its id.
    pub fn new_class_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
    ) -> ClassGlobalSymbolId {
        start_of_function("GlobalSemanticModel", "new_class_symbol");
        let id = ClassGlobalSymbolId(self.class_defs.len());
        eprintln!("Info: Adding new class symbol for class named {:?}", name);
        self.class_defs.push(ClassGlobalSymbol {
            name,
            url,
            location: range,
            alive: true,
        });
        successful_exit("GlobalSemanticModel", "new_class_symbol");
        id
    }

    /// Creates a new routine symbol entry and returns its id.
    pub fn new_routine_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
    ) -> RoutineGlobalSymbolId {
        start_of_function("GlobalSemanticModel", "new_routine_symbol");
        let id = RoutineGlobalSymbolId(self.routine_defs.len());
        self.routine_defs.push(RoutineGlobalSymbol {
            name,
            url,
            location: range,
            alive: true,
        });
        successful_exit("GlobalSemanticModel", "new_routine_symbol");
        id
    }

    /// Adds a new method symbol under `class_symbol_id` and returns its per-class symbol id.
    ///
    /// Returns `None` (and logs) if the per-class method symbol table cannot be retrieved.
    pub fn new_method_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
        class_symbol_id: ClassGlobalSymbolId,
    ) -> Option<MethodGlobalSymbolId> {
        start_of_function("GlobalSemanticModel", "new_method_symbol");
        eprintln!(
            "Info: Adding new public method symbol for method named {:?} for url path {:?}",
            name,
            url.path()
        );
        let defs = self
            .method_defs
            .entry(class_symbol_id)
            .or_insert(Vec::new());
        let id = MethodGlobalSymbolId(defs.len());
        defs.push(MethodGlobalSymbol {
            name,
            url,
            location: range,
        });
        successful_exit("GlobalSemanticModel", "new_method_symbol");
        Some(id)
    }

    /// Adds a new procedure symbol under `routine_symbol_id` and returns its per-routine symbol id.
    pub fn new_procedure_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
        routine_symbol_id: RoutineGlobalSymbolId,
    ) -> Option<ProcedureGlobalSymbolId> {
        start_of_function("GlobalSemanticModel", "new_procedure_symbol");
        let defs = self
            .procedure_defs
            .entry(routine_symbol_id)
            .or_insert(Vec::new());
        let id = ProcedureGlobalSymbolId(defs.len());
        defs.push(ProcedureGlobalSymbol {
            name,
            url,
            location: range,
        });
        successful_exit("GlobalSemanticModel", "new_procedure_symbol");
        Some(id)
    }

    /// Adds a new subroutine symbol under `routine_symbol_id` and returns its per-routine symbol id.
    pub fn new_subroutine_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
        routine_symbol_id: RoutineGlobalSymbolId,
    ) -> Option<SubroutineGlobalSymbolId> {
        start_of_function("GlobalSemanticModel", "new_subroutine_symbol");
        let defs = self
            .subroutine_defs
            .entry(routine_symbol_id)
            .or_insert(Vec::new());
        let id = SubroutineGlobalSymbolId(defs.len());
        defs.push(SubroutineGlobalSymbol {
            name,
            url,
            location: range,
        });
        successful_exit("GlobalSemanticModel", "new_subroutine_symbol");
        Some(id)
    }

    /// Adds a new variable symbol under `class_symbol_id` and returns its per-class symbol id.
    ///
    /// Returns `None` (and logs) if the per-class variable symbol table cannot be retrieved.
    pub fn new_variable_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
        var_dependencies: Vec<String>,
        class_symbol_id: ClassGlobalSymbolId,
    ) -> Option<VariableGlobalSymbolId> {
        start_of_function("GlobalSemanticModel", "new_variable_symbol");
        eprintln!(
            "Info: Adding new public variable symbol for variable named {:?} for url path {:?}",
            name,
            url.path()
        );
        let defs = self
            .variable_defs
            .entry(class_symbol_id)
            .or_insert(Vec::new());
        let id: VariableGlobalSymbolId = VariableGlobalSymbolId(defs.len());
        defs.push(VariableGlobalSymbol {
            url,
            location: range,
            var_dependencies,
        });
        successful_exit("GlobalSemanticModel", "new_variable_symbol");
        Some(id)
    }

    /// Adds a new variable symbol under `routine_symbol_id` and returns its per-routine symbol id.
    pub fn new_routine_variable_symbol(
        &mut self,
        name: String,
        range: Range,
        url: Url,
        var_dependencies: Vec<String>,
        routine_symbol_id: RoutineGlobalSymbolId,
    ) -> Option<VariableGlobalSymbolId> {
        start_of_function("GlobalSemanticModel", "new_routine_variable_symbol");
        let defs = self
            .routine_variable_defs
            .entry(routine_symbol_id)
            .or_insert(Vec::new());
        let id = VariableGlobalSymbolId(defs.len());
        let _ = name;
        defs.push(VariableGlobalSymbol {
            url,
            location: range,
            var_dependencies,
        });
        successful_exit("GlobalSemanticModel", "new_routine_variable_symbol");
        Some(id)
    }

    /// Computes effective class keyword values (procedure block + default language) from inheritance.
    ///
    /// Fills only missing (`None`) values using the primary parent (leftmost) transitively, with
    /// cycle protection via DFS state/memoization.
    pub fn class_keyword_inheritance(&mut self) {
        start_of_function("GlobalSemanticModel", "class_keyword_inheritance");
        #[derive(Clone)]
        struct Snap {
            declared_pb: Option<bool>,
            declared_lang: Option<Language>,
            primary_parent: Option<ClassId>, // leftmost only
        }

        let snaps: Vec<Snap> = self
            .classes
            .iter()
            .map(|c| Snap {
                declared_pb: c.is_procedure_block,
                declared_lang: c.default_language.clone(),
                primary_parent: c.inherited_classes.get(0).copied(),
            })
            .collect();

        let n = snaps.len();
        let mut memo: Vec<Option<(Option<bool>, Option<Language>)>> = vec![None; n];
        let mut state: Vec<DfsState> = vec![DfsState::Unvisited; n];

        fn dfs(
            idx: usize,
            snaps: &Vec<Snap>,
            memo: &mut Vec<Option<(Option<bool>, Option<Language>)>>,
            state: &mut Vec<DfsState>,
        ) -> (Option<bool>, Option<Language>) {
            if let Some(v) = memo[idx].clone() {
                return v;
            }

            if state[idx] == DfsState::Visiting {
                let s = &snaps[idx];
                return (s.declared_pb, s.declared_lang.clone());
            }

            state[idx] = DfsState::Visiting;

            let s = &snaps[idx];

            // start with declared values
            let mut pb = s.declared_pb;
            let mut lang = s.declared_lang.clone();

            // fill missing from primary parent transitively
            if pb.is_none() || lang.is_none() {
                if let Some(parent) = s.primary_parent {
                    if parent.0 < snaps.len() {
                        let (ppb, plang) = dfs(parent.0, snaps, memo, state);
                        if pb.is_none() {
                            pb = ppb;
                        }
                        if lang.is_none() {
                            lang = plang;
                        }
                    }
                }
            }

            state[idx] = DfsState::Done;
            memo[idx] = Some((pb, lang.clone()));
            (pb, lang)
        }

        // ---- Phase B: apply (only fill None) ----
        for i in 0..n {
            let (eff_pb, eff_lang) = dfs(i, &snaps, &mut memo, &mut state);

            let cls = &mut self.classes[i];

            if cls.is_procedure_block.is_none() {
                cls.is_procedure_block = eff_pb;
            }
            if cls.default_language.is_none() {
                cls.default_language = eff_lang;
            }
        }
        successful_exit("GlobalSemanticModel", "class_keyword_inheritance");
    }

    /// Builds an override/dispatch index for methods across the inheritance graph.
    ///
    /// Produces:
    /// - per-class effective public method table,
    /// - override relationships (`overrides` / `overridden_by`) for public and private declarations.
    ///
    /// IMPORTANT: `class.inherited_classes` must contain direct parents only when called.
    pub fn build_override_index(&self) -> OverrideIndex {
        start_of_function("GlobalSemanticModel", "build_override_index");
        #[derive(Clone)]
        struct ClassSnap {
            parents: Vec<ClassId>,
            inheritance_direction: String, // "left" or "right"
            public_methods: Vec<(String, PublicMethodId)>, // declared public methods in this class
            private_methods: Vec<(String, PrivateMethodId)>,
        }

        let snaps: Vec<ClassSnap> = self
            .classes
            .iter()
            .map(|c| ClassSnap {
                parents: c.inherited_classes.clone(),
                inheritance_direction: c.inheritance_direction.clone(),
                public_methods: c
                    .public_methods
                    .iter()
                    .map(|(n, id)| (n.clone(), *id))
                    .collect(),
                private_methods: c
                    .private_methods
                    .iter()
                    .map(|(n, id)| (n.clone(), *id))
                    .collect(),
            })
            .collect();

        let n = snaps.len();
        let mut memo: Vec<Option<HashMap<String, MethodRef>>> = vec![None; n];
        let mut state: Vec<DfsState> = vec![DfsState::Unvisited; n];
        let mut index = OverrideIndex::new();

        fn dfs(
            idx: usize,
            snaps: &Vec<ClassSnap>,
            memo: &mut Vec<Option<HashMap<String, MethodRef>>>,
            state: &mut Vec<DfsState>,
            index: &mut OverrideIndex,
        ) -> HashMap<String, MethodRef> {
            if let Some(cached) = memo[idx].clone() {
                return cached;
            }
            if state[idx] == DfsState::Visiting {
                eprintln!("Cycle detected in inheritance graph");
                generic_exit_statements("GlobalSemanticModel", "build_override_index");
                return HashMap::new();
            }

            state[idx] = DfsState::Visiting;

            let cls_id = ClassId(idx);
            let snap = &snaps[idx];

            // inherited effective table
            let mut table: HashMap<String, MethodRef> = HashMap::new();

            let parent_iter: Box<dyn Iterator<Item = &ClassId>> =
                if snap.inheritance_direction == "right" {
                    Box::new(snap.parents.iter().rev())
                } else {
                    Box::new(snap.parents.iter())
                };

            for parent in parent_iter {
                let parent_table = dfs(parent.0, snaps, memo, state, index);
                for (name, mref) in parent_table {
                    table.entry(name).or_insert(mref); // first wins
                }
            }

            // overlay declared methods for this class
            for (name, child_mid) in &snap.public_methods {
                let child_ref = MethodRef {
                    class: cls_id,
                    pub_id: Some(*child_mid),
                    priv_id: None,
                };

                if let Some(base_ref) = table.get(name).copied() {
                    if let Some(base_pid) = base_ref.pub_id {
                        let base_pub = PublicMethodRef {
                            class: base_ref.class,
                            id: base_pid,
                        };
                        index.overrides.insert(child_ref, base_pub);
                        index
                            .overridden_by
                            .entry(base_pub)
                            .or_default()
                            .push(child_ref);
                    }
                }

                table.insert(name.clone(), child_ref); // child wins
            }

            for (name, child_mid) in &snap.private_methods {
                let child_ref = MethodRef {
                    class: cls_id,
                    pub_id: None,
                    priv_id: Some(*child_mid),
                };

                if let Some(base_ref) = table.get(name).copied() {
                    let Some(id) = base_ref.pub_id else {
                        eprintln!("Warning: Expected Base Ref to have a Public Method Id");
                        generic_exit_statements("GlobalSemanticModel", "build_override_index");
                        return table;
                    };
                    let base_ref = PublicMethodRef {
                        class: base_ref.class,
                        id,
                    };
                    index.overrides.insert(child_ref, base_ref);
                    index
                        .overridden_by
                        .entry(base_ref)
                        .or_default()
                        .push(child_ref);
                }

                table.insert(name.clone(), child_ref); // child wins
            }

            let effective_public: HashMap<String, PublicMethodRef> = table
                .iter()
                .filter_map(|(name, mref)| {
                    mref.pub_id.map(|pid| {
                        (
                            name.clone(),
                            PublicMethodRef {
                                class: mref.class,
                                id: pid,
                            },
                        )
                    })
                })
                .collect();

            index
                .effective_public_methods
                .insert(cls_id, effective_public);

            state[idx] = DfsState::Done;
            memo[idx] = Some(table.clone());
            table
        }

        for i in 0..n {
            let _ = dfs(i, &snaps, &mut memo, &mut state, &mut index);
        }
        successful_exit("GlobalSemanticModel", "build_override_index");
        index
    }
}
