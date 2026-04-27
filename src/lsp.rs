use crate::common::diagnostic_message;
use crate::server::BackendWrapper;
use objectscript_core::common::{
    advance_point, generic_exit_statements, generic_skipping_statements, get_class_name_from_root,
    get_string_at_byte_range, method_name_from_identifier_node, point_to_byte, position_to_point,
    ts_range_to_lsp_range,
};
use objectscript_core::common::{collect_error_nodes, xml_objectscript_implementation_ranges};
use objectscript_core::config::Config;
use objectscript_core::parse_structures::{FileType, RefactorLevel};
use objectscript_core::workspace::ProjectState;
use parking_lot::RwLock;
use serde_json;
use serde_json::Value;
use std::collections::HashMap;
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::request::{GotoImplementationParams, GotoImplementationResponse};
use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOptions, CodeActionParams, CodeActionProviderCapability,
    CodeActionResponse, CodeActionTriggerKind, Command, Diagnostic, DiagnosticOptions,
    DiagnosticServerCapabilities, DiagnosticSeverity, DidChangeTextDocumentParams,
    DidChangeWatchedFilesParams, DidChangeWatchedFilesRegistrationOptions,
    DidOpenTextDocumentParams, DocumentDiagnosticParams, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, ExecuteCommandOptions, ExecuteCommandParams, FileChangeType,
    FileSystemWatcher, FullDocumentDiagnosticReport, GlobPattern, GotoDefinitionParams,
    GotoDefinitionResponse, ImplementationProviderCapability, InitializeParams, InitializeResult,
    InitializedParams, Location, MessageType, OneOf, Position, Range, Registration,
    RelatedFullDocumentDiagnosticReport, ServerCapabilities, ServerInfo,
    TextDocumentClientCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind, TextEdit,
    WatchKind, WorkspaceEdit,
};
use tower_lsp::LanguageServer;
use tree_sitter::{InputEdit, Parser, Tree};
use tree_sitter_objectscript_playground::LANGUAGE_OBJECTSCRIPT;

static ENABLE_SNIPPETS: AtomicBool = AtomicBool::new(false);
static CLIENT_CAPABILITIES: RwLock<Option<TextDocumentClientCapabilities>> = RwLock::new(None);
const REFACTOR_DOCUMENT_COMMAND: &str = "objectscript.refactorDocument";
const REFACTOR_WORKSPACE_COMMAND: &str = "objectscript.refactorWorkspace";
const LEGACY_REFACTOR_WORKSPACE_DO_COMMAND: &str = "objectscript.refactorWorkspaceDottedDo";
const USER_SELECTABLE_REFACTOR_LEVELS: [RefactorLevel; 4] = [
    RefactorLevel::DoCommands,
    RefactorLevel::Conditionals,
    RefactorLevel::ForCommands,
    RefactorLevel::All,
];

fn empty_diagnostic_report() -> DocumentDiagnosticReportResult {
    DocumentDiagnosticReport::Full(RelatedFullDocumentDiagnosticReport {
        related_documents: None,
        full_document_diagnostic_report: FullDocumentDiagnosticReport {
            result_id: None,
            items: vec![],
        },
    })
    .into()
}

fn set_client_text_document(text_document: Option<TextDocumentClientCapabilities>) {
    let mut data = CLIENT_CAPABILITIES.write();
    *data = text_document;
}

pub fn get_client_capabilities() -> Option<TextDocumentClientCapabilities> {
    let data = CLIENT_CAPABILITIES.read();
    data.clone()
}

fn file_type_from_path(path: &str) -> Option<FileType> {
    if path.ends_with(".cls") {
        Some(FileType::Cls)
    } else if path.ends_with(".inc")
        || path.ends_with(".rtn")
        || path.ends_with(".mac")
        || path.ends_with(".int")
    {
        Some(FileType::Routine)
    } else if path.ends_with(".xml") {
        Some(FileType::Xml)
    } else {
        None
    }
}

fn refactor_kind_requested(only: Option<&Vec<CodeActionKind>>) -> bool {
    only.map(|requested| {
        requested.iter().any(|kind| {
            CodeActionKind::REFACTOR_REWRITE
                .as_str()
                .starts_with(kind.as_str())
        })
    })
    .unwrap_or(true)
}

fn full_document_range(text: &str) -> Range {
    let line = text
        .as_bytes()
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count() as u32;
    let last_line_start = text.rfind('\n').map(|idx| idx + 1).unwrap_or(0);
    let character = text[last_line_start..].encode_utf16().count() as u32;

    Range {
        start: Position::new(0, 0),
        end: Position::new(line, character),
    }
}

fn refactor_title(refactor_level: RefactorLevel, scope: &str) -> String {
    let target = match refactor_level {
        RefactorLevel::All => "all code",
        RefactorLevel::DoCommands => "DO commands",
        RefactorLevel::Conditionals => "conditionals",
        RefactorLevel::ForCommands => "FOR statements",
    };
    format!("Refactor {target} {scope}")
}

fn workspace_refactor_noun(refactor_level: RefactorLevel) -> &'static str {
    match refactor_level {
        RefactorLevel::All => "code",
        RefactorLevel::DoCommands => "DO commands",
        RefactorLevel::Conditionals => "conditionals",
        RefactorLevel::ForCommands => "FOR statements",
    }
}

fn selectable_document_refactor_levels(file_type: FileType) -> &'static [RefactorLevel] {
    const ROUTINE_LEVELS: [RefactorLevel; 4] = [
        RefactorLevel::DoCommands,
        RefactorLevel::Conditionals,
        RefactorLevel::ForCommands,
        RefactorLevel::All,
    ];
    const CLASS_LEVELS: [RefactorLevel; 3] = [
        RefactorLevel::Conditionals,
        RefactorLevel::ForCommands,
        RefactorLevel::All,
    ];
    const XML_LEVELS: [RefactorLevel; 0] = [];

    match file_type {
        FileType::Routine => &ROUTINE_LEVELS,
        FileType::Cls => &CLASS_LEVELS,
        FileType::Xml => &XML_LEVELS,
    }
}

fn push_host_syntax_diagnostics(
    diagnostics: &mut Vec<Diagnostic>,
    content: &str,
    tree: &Tree,
    file_type: FileType,
) {
    let error_nodes = collect_error_nodes(tree.root_node());

    for node in error_nodes {
        let lsp_range = ts_range_to_lsp_range(content, node.range());
        let error_text =
            get_string_at_byte_range(content, node.byte_range()).unwrap_or_else(String::new);
        let message = if file_type == FileType::Xml {
            format!("XML syntax error: Unexpected {}", error_text)
        } else {
            diagnostic_message(node, error_text.as_str())
                .unwrap_or(format!("Syntax Error: Unexpected {}", error_text))
        };

        diagnostics.push(Diagnostic {
            range: lsp_range,
            severity: Some(DiagnosticSeverity::ERROR),
            code: None,
            code_description: None,
            source: None,
            message,
            related_information: None,
            tags: None,
            data: None,
        });
    }
}

fn push_xml_injected_objectscript_diagnostics(
    diagnostics: &mut Vec<Diagnostic>,
    content: &str,
    xml_tree: &Tree,
) {
    let ranges = xml_objectscript_implementation_ranges(xml_tree.root_node(), content);

    for range in ranges {
        let Some(text) = get_string_at_byte_range(content, range.start_byte..range.end_byte) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }

        let mut parser = Parser::new();
        if parser.set_language(&LANGUAGE_OBJECTSCRIPT.into()).is_err() {
            continue;
        }
        if parser.set_included_ranges(&[range]).is_err() {
            continue;
        }

        let Some(tree) = parser.parse(content, None) else {
            continue;
        };

        push_host_syntax_diagnostics(diagnostics, content, &tree, FileType::Routine);
    }
}

fn build_refactor_command(
    command: &str,
    uri: &tower_lsp::lsp_types::Url,
    refactor_level: RefactorLevel,
    scope: &str,
) -> Command {
    Command {
        title: refactor_title(refactor_level, scope),
        command: command.to_string(),
        arguments: Some(vec![
            Value::String(uri.to_string()),
            command_refactor_level_value(refactor_level),
        ]),
    }
}

fn build_document_refactor_edit(
    project: &ProjectState,
    uri: &tower_lsp::lsp_types::Url,
    refactor_level: RefactorLevel,
) -> Option<WorkspaceEdit> {
    let (_, content, _, _) = project.get_document_info(uri)?;
    let updated_content = project.refactor_document(uri, refactor_level)?;
    let mut changes = HashMap::new();
    changes.insert(
        uri.clone(),
        vec![TextEdit::new(
            full_document_range(content.as_str()),
            updated_content,
        )],
    );
    Some(WorkspaceEdit::new(changes))
}

fn collect_workspace_refactor_changes(
    project: &ProjectState,
    refactor_level: RefactorLevel,
) -> HashMap<tower_lsp::lsp_types::Url, Vec<TextEdit>> {
    let mut changes = HashMap::new();

    for (updated_content, url) in project.refactor(refactor_level) {
        let Some((_, content, _, _)) = project.get_document_info(&url) else {
            continue;
        };

        changes.insert(
            url.clone(),
            vec![TextEdit::new(
                full_document_range(content.as_str()),
                updated_content,
            )],
        );
    }

    changes
}

fn command_uri_argument(arguments: &[Value]) -> Option<tower_lsp::lsp_types::Url> {
    let first = arguments.first()?;
    let uri = serde_json::from_value::<String>(first.clone()).ok()?;
    tower_lsp::lsp_types::Url::parse(uri.as_str()).ok()
}

fn command_refactor_level_argument(command: &str, arguments: &[Value]) -> Option<RefactorLevel> {
    if command == LEGACY_REFACTOR_WORKSPACE_DO_COMMAND {
        return Some(RefactorLevel::DoCommands);
    }

    let level = arguments.get(1)?.as_str()?;
    match level {
        "all" => Some(RefactorLevel::All),
        "do" => Some(RefactorLevel::DoCommands),
        "conditionals" | "if" | "if/else" => Some(RefactorLevel::Conditionals),
        "for" => Some(RefactorLevel::ForCommands),
        _ => None,
    }
}

fn command_refactor_level_value(refactor_level: RefactorLevel) -> Value {
    let value = match refactor_level {
        RefactorLevel::All => "all",
        RefactorLevel::DoCommands => "do",
        RefactorLevel::Conditionals => "conditionals",
        RefactorLevel::ForCommands => "for",
    };
    Value::String(value.to_string())
}

fn build_caps(cfg: &Config) -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(
            TextDocumentSyncKind::INCREMENTAL,
        )),
        definition_provider: Some(OneOf::Left(true)),
        implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
        document_formatting_provider: cfg.enable_formatting.then_some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![CodeActionKind::REFACTOR_REWRITE]),
            resolve_provider: Some(false),
            work_done_progress_options: Default::default(),
        })),
        diagnostic_provider: Some(DiagnosticServerCapabilities::Options(DiagnosticOptions {
            identifier: None,
            inter_file_dependencies: false,
            workspace_diagnostics: false,
            work_done_progress_options: Default::default(),
        })),
        execute_command_provider: Some(ExecuteCommandOptions {
            commands: vec![
                REFACTOR_DOCUMENT_COMMAND.to_string(),
                REFACTOR_WORKSPACE_COMMAND.to_string(),
                LEGACY_REFACTOR_WORKSPACE_DO_COMMAND.to_string(),
            ],
            work_done_progress_options: Default::default(),
        }),
        experimental: Some(serde_json::json!({
            "objectscriptDependenciesProvider": true
        })),

        // TODO: need to do dotted statement formatting
        // document_formatting_provider: cfg.enable_formatting.then_some(OneOf::Left(true)),
        ..Default::default()
    }
}

pub fn are_snippets_enabled() -> bool {
    if !ENABLE_SNIPPETS.load(Ordering::Relaxed) {
        return false;
    }
    match get_client_capabilities() {
        Some(c) => c
            .completion
            .and_then(|item| item.completion_item)
            .and_then(|item| item.snippet_support)
            .unwrap_or(false),
        _ => false,
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for BackendWrapper {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        // negotiate w/ client to set config for formatting, lint, snippets
        let negotiations: Config = params
            .initialization_options
            .and_then(|v| serde_json::from_value::<Config>(v).ok())
            .unwrap_or_default();

        // set negotiated config
        ENABLE_SNIPPETS.store(negotiations.enable_snippets, Ordering::Relaxed);
        set_client_text_document(params.capabilities.text_document);

        if let Some(folders) = params.workspace_folders {
            for folder in folders {
                let Ok(project_root) = folder.uri.to_file_path() else {
                    self.0
                        .client
                        .log_message(MessageType::ERROR, "Failed to get project root path")
                        .await;
                    continue;
                };
                // create projectState and set the projectRoot
                let state = ProjectState::new();
                if state.project_root_path.set(Some(project_root)).is_err() {
                    self.0
                        .client
                        .log_message(
                            MessageType::WARNING,
                            "project_root_path was already set; ignoring duplicate initialize",
                        )
                        .await;
                }

                // add projectState to projects
                self.0.add_project(folder.uri, state);
            }
        }
        Ok(InitializeResult {
            capabilities: build_caps(&negotiations),
            server_info: Some(ServerInfo {
                name: "objectscript-lsp".to_string(),
                version: Some(env!("CARGO_PKG_VERSION").to_string()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        // register watchers for any .cls and .inc files in the workspace
        let globs = [
            "**/*.cls", "**/*.inc", "**/*.rtn", "**/*.mac", "**/*.int", "**/*.xml",
        ];
        let watchers = globs
            .into_iter()
            .map(|g| FileSystemWatcher {
                glob_pattern: GlobPattern::String(g.to_string()).into(),
                kind: Some(WatchKind::Create | WatchKind::Change | WatchKind::Delete),
            })
            .collect();
        let options = DidChangeWatchedFilesRegistrationOptions { watchers };

        let register_options = match serde_json::to_value(options) {
            Ok(v) => Some(v),
            Err(e) => {
                self.0
                    .client
                    .log_message(MessageType::ERROR, &e.to_string())
                    .await;
                None
            }
        };

        let registration = Registration {
            id: "ObjectScriptCacheWatcher".to_string(),
            method: "workspace/didChangeWatchedFiles".to_string(),
            register_options,
        };

        self.0
            .client
            .register_capability(vec![registration])
            .await
            .ok();

        if let Ok(Some(folders)) = self.0.client.workspace_folders().await {
            for workspace in folders {
                let backend = Arc::clone(&self.0);
                tokio::spawn(async move {
                    let _ = backend.index_workspace(&workspace.uri).await;
                });
            }
        }
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        if !refactor_kind_requested(params.context.only.as_ref()) {
            return Ok(None);
        }

        let uri = params.text_document.uri;
        let Some(project) = self.0.get_project_from_document_url(&uri) else {
            return Ok(None);
        };
        let Some((file_type, _, _, tree)) = project.get_document_info(&uri) else {
            return Ok(None);
        };
        let document_is_parseable = !tree.root_node().has_error();

        let mut actions = Vec::new();
        if document_is_parseable {
            for refactor_level in selectable_document_refactor_levels(file_type.clone()) {
                actions.push(
                    CodeAction {
                        title: refactor_title(*refactor_level, "in this document"),
                        kind: Some(CodeActionKind::REFACTOR_REWRITE),
                        diagnostics: None,
                        edit: None,
                        command: Some(build_refactor_command(
                            REFACTOR_DOCUMENT_COMMAND,
                            &uri,
                            *refactor_level,
                            "in this document",
                        )),
                        is_preferred: (*refactor_level == RefactorLevel::All).then_some(true),
                        disabled: None,
                        data: None,
                    }
                    .into(),
                );
            }
        }

        if file_type != FileType::Xml
            && params.context.trigger_kind != Some(CodeActionTriggerKind::AUTOMATIC)
        {
            for refactor_level in USER_SELECTABLE_REFACTOR_LEVELS {
                actions.push(
                    CodeAction {
                        title: refactor_title(refactor_level, "in workspace"),
                        kind: Some(CodeActionKind::REFACTOR_REWRITE),
                        diagnostics: None,
                        edit: None,
                        command: Some(build_refactor_command(
                            REFACTOR_WORKSPACE_COMMAND,
                            &uri,
                            refactor_level,
                            "in workspace",
                        )),
                        is_preferred: None,
                        disabled: None,
                        data: None,
                    }
                    .into(),
                );
            }
        }

        if actions.is_empty() {
            Ok(None)
        } else {
            Ok(Some(actions))
        }
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        for change in params.changes {
            let Some(file_type) = file_type_from_path(change.uri.path()) else {
                continue;
            };
            if change.typ == FileChangeType::DELETED {
                continue;
            }

            let Some(project) = self.0.get_project_from_document_url(&change.uri) else {
                continue;
            };
            let Ok(path) = change.uri.to_file_path() else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            let version = project
                .get_document_info(&change.uri)
                .map(|(_, _, version, _)| version)
                .unwrap_or(0);

            project.handle_document_opened(change.uri, text, file_type, version);
        }
    }

    async fn execute_command(&self, params: ExecuteCommandParams) -> Result<Option<Value>> {
        if params.command != REFACTOR_DOCUMENT_COMMAND
            && params.command != REFACTOR_WORKSPACE_COMMAND
            && params.command != LEGACY_REFACTOR_WORKSPACE_DO_COMMAND
        {
            return Ok(None);
        }

        let Some(uri) = command_uri_argument(params.arguments.as_slice()) else {
            self.0
                .client
                .log_message(
                    MessageType::ERROR,
                    "Workspace refactor command is missing a document URI argument.",
                )
                .await;
            return Ok(None);
        };
        let Some(refactor_level) =
            command_refactor_level_argument(params.command.as_str(), params.arguments.as_slice())
        else {
            self.0
                .client
                .log_message(
                    MessageType::ERROR,
                    "Workspace refactor command is missing a valid refactor level argument.",
                )
                .await;
            return Ok(None);
        };
        let Some(project) = self.0.get_project_from_document_url(&uri) else {
            return Ok(None);
        };

        if params.command == REFACTOR_DOCUMENT_COMMAND {
            let Some(edit) = build_document_refactor_edit(project.as_ref(), &uri, refactor_level)
            else {
                self.0
                    .client
                    .log_message(
                        MessageType::INFO,
                        format!(
                            "No {} were found to refactor in this document.",
                            workspace_refactor_noun(refactor_level)
                        ),
                    )
                    .await;
                return Ok(None);
            };

            let response = self.0.client.apply_edit(edit).await?;
            if !response.applied {
                let reason = response
                    .failure_reason
                    .unwrap_or_else(|| "Unknown failure".to_string());
                self.0
                    .client
                    .log_message(
                        MessageType::WARNING,
                        format!(
                            "Document {} refactor was not applied: {reason}",
                            workspace_refactor_noun(refactor_level)
                        ),
                    )
                    .await;
            }
        } else {
            let changes = collect_workspace_refactor_changes(project.as_ref(), refactor_level);
            if changes.is_empty() {
                self.0
                    .client
                    .log_message(
                        MessageType::INFO,
                        format!(
                            "No {} were found to refactor in this workspace.",
                            workspace_refactor_noun(refactor_level)
                        ),
                    )
                    .await;
                return Ok(None);
            }

            let response = self
                .0
                .client
                .apply_edit(WorkspaceEdit::new(changes))
                .await?;
            if !response.applied {
                let reason = response
                    .failure_reason
                    .unwrap_or_else(|| "Unknown failure".to_string());
                self.0
                    .client
                    .log_message(
                        MessageType::WARNING,
                        format!(
                            "Workspace {} refactor was not applied: {reason}",
                            workspace_refactor_noun(refactor_level)
                        ),
                    )
                    .await;
            }
        }

        Ok(None)
    }

    async fn diagnostic(
        &self,
        params: DocumentDiagnosticParams,
    ) -> Result<DocumentDiagnosticReportResult> {
        let uri = params.text_document.uri;
        let mut diagnostics: Vec<Diagnostic> = Vec::new();
        let Some(project) = self.0.get_project_from_document_url(&uri) else {
            self.0
                .client
                .log_message(MessageType::ERROR, "Failed to get project from document")
                .await;
            generic_exit_statements("LSP", "diagnostic");
            return Ok(empty_diagnostic_report());
        };
        let doc_snapshot: Option<(FileType, String, Tree)> = {
            let data = project.data.read();
            data.documents
                .get(&uri)
                .map(|d| (d.file_type.clone(), d.content.clone(), d.tree.clone()))
        };

        let (file_type, content, tree) = match doc_snapshot {
            Some(v) => v,
            None => {
                self.0
                    .client
                    .log_message(MessageType::ERROR, "Failed to get document")
                    .await;
                return Ok(empty_diagnostic_report());
            }
        };
        let content = content.as_str();
        push_host_syntax_diagnostics(&mut diagnostics, content, &tree, file_type.clone());
        if file_type == FileType::Xml {
            let host_count = diagnostics.len();
            push_xml_injected_objectscript_diagnostics(&mut diagnostics, content, &tree);
            self.0
                .client
                .log_message(
                    MessageType::INFO,
                    format!(
                        "XML diagnostic for {} -> host errors: {}, total errors after injected ObjectScript pass: {}",
                        uri,
                        host_count,
                        diagnostics.len()
                    ),
                )
                .await;
        }
        Ok(
            DocumentDiagnosticReport::Full(RelatedFullDocumentDiagnosticReport {
                related_documents: None,
                full_document_diagnostic_report: FullDocumentDiagnosticReport {
                    result_id: None,
                    items: diagnostics,
                },
            })
            .into(),
        )
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;

        let mut locations: Vec<Location> = Vec::new();
        let Some(project) = self.0.get_project_from_document_url(&uri) else {
            self.0
                .client
                .log_message(MessageType::ERROR, "Failed to get project from document")
                .await;
            generic_exit_statements("LSP", "goto_definition");
            return Ok(None);
        };
        let doc_snapshot: Option<(String, Tree)> = {
            let data = project.data.read();
            data.documents
                .get(&uri)
                .map(|d| (d.content.clone(), d.tree.clone()))
        };

        let (content, tree) = match doc_snapshot {
            Some(v) => v,
            None => {
                self.0
                    .client
                    .log_message(MessageType::ERROR, "Failed to get document")
                    .await;
                return Ok(None);
            }
        };
        let content = content.as_str();
        // find what node is at that position
        // convert position to point, and find smallest node that has the range of that Point
        let point = position_to_point(content, position);

        let Some(node) = tree
            .root_node()
            .named_descendant_for_point_range(point, point)
        else {
            eprintln!(
                "Error: failed to get node that encapsulates point: {:?}",
                point
            );
            generic_exit_statements("LSP", "goto_definition");
            return Ok(None);
        };

        let Some(symbol_string) = content.get(node.byte_range()) else {
            eprintln!(
                "Error: failed to get string content of the node: {:?}",
                node
            );
            generic_exit_statements("LSP", "goto_definition");
            return Ok(None);
        };

        if node.kind() == "objectscript_identifier" {
            // get method name
            let Some(method_name) = method_name_from_identifier_node(node, content, 0) else {
                generic_exit_statements("LSP", "goto_definition");
                return Ok(None);
            };

            self.0
                .client
                .log_message(
                    MessageType::INFO,
                    format!("Getting definitions for symbol: {}", symbol_string),
                )
                .await;
            let data = project.data.read();

            // get location of symbol
            for (url, range) in data.get_variable_symbol_location(
                uri,
                point,
                symbol_string.to_string(),
                method_name,
            ) {
                let Some(document) = data.documents.get(&url) else {
                    eprintln!("Error: Couldn't get document content");
                    generic_skipping_statements("goto_definition", url.path(), "Symbol location");
                    continue;
                };
                let document_content = document.content.as_str();
                let lsp_range = ts_range_to_lsp_range(document_content, range);
                let location = Location {
                    uri: url.clone(),
                    range: lsp_range,
                };
                locations.push(location);
            }

            return if locations.is_empty() {
                eprintln!("Error: Symbol is not defined in this workspace.");
                Ok(None)
            } else if locations.len() == 1 {
                Ok(Some(GotoDefinitionResponse::Scalar(locations[0].clone())))
            } else {
                Ok(Some(GotoDefinitionResponse::Array(locations)))
            };
        }

        self.0
            .client
            .log_message(
                MessageType::ERROR,
                format!("goto_definition not yet implemented for: {:?}", node.kind()),
            )
            .await;
        Ok(None)
    }

    async fn goto_implementation(
        &self,
        params: GotoImplementationParams,
    ) -> Result<Option<GotoImplementationResponse>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;
        let mut locations = Vec::new();
        let Some(project) = self.0.get_project_from_document_url(&uri) else {
            self.0
                .client
                .log_message(MessageType::ERROR, "Failed to get project from document")
                .await;
            generic_exit_statements("LSP", "goto_implementation");
            return Ok(None);
        };
        let doc_snapshot: Option<(String, Tree)> = {
            let data = project.data.read();
            data.documents
                .get(&uri)
                .map(|d| (d.content.clone(), d.tree.clone()))
        };

        let (content, tree) = match doc_snapshot {
            Some(v) => v,
            None => {
                self.0
                    .client
                    .log_message(
                        MessageType::ERROR,
                        format!("Failed to get document for url: {:?}", uri.path()),
                    )
                    .await;

                return Ok(None);
            }
        };
        let content = content.as_str();
        // find what node is at that position
        // convert position to point, and find smallest node that has the range of that Point
        let point = position_to_point(content, position);
        let Some(class_name) = get_class_name_from_root(content, tree.root_node()) else {
            return Ok(None);
        };
        let Some(node) = tree
            .root_node()
            .named_descendant_for_point_range(point, point)
        else {
            self.0
                .client
                .log_message(
                    MessageType::ERROR,
                    format!("Failed to get node at point: {:?}", point),
                )
                .await;
            generic_exit_statements("LSP", "goto_implementation");
            return Ok(None);
        };

        if node.kind() == "identifier" {
            let Some(parent_node) = node.parent() else {
                self.0
                    .client
                    .log_message(
                        MessageType::ERROR,
                        "Warning: Expected identifier node to have a parent, but it did not.",
                    )
                    .await;
                generic_exit_statements("LSP", "goto_implementation");
                return Ok(None);
            };

            if parent_node.kind() == "identifier" {
                let Some(second_parent_node) = parent_node.parent() else {
                    self.0
                        .client
                        .log_message(
                            MessageType::ERROR,
                            "Warning: Expected identifier node to have a parent, but it did not.",
                        )
                        .await;
                    generic_exit_statements("LSP", "goto_implementation");
                    return Ok(None);
                };

                if second_parent_node.kind() == "method_definition" {
                    let Some(method_name) = get_string_at_byte_range(content, node.byte_range())
                    else {
                        self.0
                            .client
                            .log_message(
                                MessageType::ERROR,
                                format!("Error: failed to get string for node {:?}", node),
                            )
                            .await;
                        generic_exit_statements("LSP", "goto_implementation");
                        return Ok(None);
                    };
                    // node is a method name
                    let overrides = {
                        let data = project.data.read();
                        data.get_method_overrides(uri, method_name.clone())
                    };
                    self.0.client.log_message(
                        MessageType::INFO,
                        format!("According to the Override Index, subclass method implementations of the method named {:?} from Class named {:?} are located here: {:?}", method_name.clone(), class_name, overrides),
                    ).await;
                    for (uri, range) in &overrides {
                        let data = project.data.read();
                        let Some(document_content) =
                            data.documents.get(uri).map(|d| d.content.as_str())
                        else {
                            eprintln!("Error: failed to get document of uri {}", uri.path());
                            generic_skipping_statements(
                                "goto_implementation",
                                uri.path(),
                                "Url, failed to get document",
                            );
                            continue;
                        };
                        let lsp_range = ts_range_to_lsp_range(document_content, *range);
                        let location = Location {
                            uri: uri.clone(),
                            range: lsp_range,
                        };
                        locations.push(location);
                    }
                } else {
                    self.0
                        .client
                        .log_message(
                            MessageType::INFO,
                            "Symbol is not a method name, goto_implementation is for methods only.",
                        )
                        .await;
                    generic_exit_statements("LSP", "goto_implementation");
                    return Ok(None);
                }
            } else {
                self.0
                    .client
                    .log_message(
                        MessageType::INFO,
                        "Symbol is not a method name, goto_implementation is for methods only.",
                    )
                    .await;
                generic_exit_statements("LSP", "goto_implementation");
                return Ok(None);
            }
        } else {
            self.0
                .client
                .log_message(
                    MessageType::INFO,
                    "Symbol is not a method name, goto_implementation is for methods only.",
                )
                .await;
            generic_exit_statements("LSP", "goto_implementation");
            return Ok(None);
        }
        if locations.len() == 1 {
            Ok(Some(GotoImplementationResponse::Scalar(
                locations[0].clone(),
            )))
        } else if locations.is_empty() {
            self.0
                .client
                .log_message(
                    MessageType::WARNING,
                    "No method implementations were found for the given symbol.",
                )
                .await;
            Ok(None)
        } else {
            Ok(Some(GotoImplementationResponse::Array(locations)))
        }
    }

    async fn shutdown(&self) -> Result<()> {
        // need to look more into if this is good for doing nothing
        exit(0)
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri;
        let path = uri.path();
        if !path.ends_with(".cls")
            && !path.ends_with(".inc")
            && !path.ends_with(".rtn")
            && !path.ends_with(".mac")
            && !path.ends_with(".int")
            && !path.ends_with(".xml")
        {
            return;
        }
        let file_type = if path.ends_with(".cls") {
            FileType::Cls
        } else if path.ends_with(".xml") {
            FileType::Xml
        } else {
            FileType::Routine
        };
        if file_type == FileType::Xml {
            self.0
                .client
                .log_message(
                    MessageType::INFO,
                    format!("Tracking XML document in objectscript-lsp: {}", uri),
                )
                .await;
        }
        self.0.handle_did_open(
            uri,
            params.text_document.text,
            file_type,
            params.text_document.version,
        );
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        self.0
            .client
            .log_message(MessageType::INFO, "Did Change called")
            .await;
        let uri = params.text_document.uri;
        let path = uri.path();
        if !path.ends_with(".cls")
            && !path.ends_with(".inc")
            && !path.ends_with(".rtn")
            && !path.ends_with(".mac")
            && !path.ends_with(".int")
            && !path.ends_with(".xml")
        {
            return;
        }
        let Some(project) = self.0.get_project_from_document_url(&uri) else {
            return;
        };
        let Some((file_type, mut old_text, old_version, mut old_tree)) =
            project.get_document_info(&uri)
        else {
            let new_version = params.text_document.version;
            let file_type = if path.ends_with(".cls") {
                FileType::Cls
            } else if path.ends_with(".xml") {
                FileType::Xml
            } else {
                FileType::Routine
            };
            // Try to get current cached doc

            // Base text: prefer disk if available, otherwise empty.
            let mut text = if let Ok(p) = uri.to_file_path() {
                std::fs::read_to_string(p).unwrap_or_default()
            } else {
                String::new()
            };

            // Apply ranged changes to the base text (Zed may send initial full contents as range edit).
            for change in &params.content_changes {
                let Some(range) = change.range else {
                    // (Zed likely won't do this, but handle it anyway)
                    text = change.text.clone();
                    continue;
                };

                let start_point = position_to_point(&text, range.start);
                let start_byte = point_to_byte(&text, start_point);

                let end_point = position_to_point(&text, range.end);
                let end_byte = point_to_byte(&text, end_point);

                text.replace_range(start_byte..end_byte, &change.text);
            }

            // Reuse normal open handling so XML docs are tracked and ObjectScript docs still
            // populate their semantic state when a change arrives before an explicit didOpen.
            project.handle_document_opened(uri, text, file_type, new_version);
            return;
        };

        let new_version = params.text_document.version;
        if new_version < old_version {
            self.0
                .client
                .log_message(
                    MessageType::ERROR,
                    "New version {new_version} is less than old version {old_version}",
                )
                .await;
        }

        let full_snapshot = params
            .content_changes
            .iter()
            .rev()
            .find(|c| c.range.is_none())
            .map(|c| c.text.clone());

        let did_full_replace = full_snapshot.is_some();
        self.0
            .client
            .log_message(
                MessageType::INFO,
                format!("Full Replace: {:?}", did_full_replace),
            )
            .await;
        if let Some(new_full_text) = full_snapshot {
            // Full replace: overwrite text, DO NOT edit the old tree incrementally.
            old_text = new_full_text;
        } else {
            // Incremental edits: apply each ranged edit sequentially.
            for change in &params.content_changes {
                let range = change
                    .range
                    .expect("no full snapshot, so all changes must have ranges");
                let new_text = change.text.as_str();

                let start_position = position_to_point(old_text.as_str(), range.start);
                let start_byte = point_to_byte(old_text.as_str(), start_position);

                let old_end_position = position_to_point(old_text.as_str(), range.end);
                let old_end_byte = point_to_byte(old_text.as_str(), old_end_position);

                let new_end_byte = start_byte + new_text.len();
                let new_end_position =
                    advance_point(start_position.row, start_position.column, new_text);

                let input_edit = InputEdit {
                    start_byte,
                    old_end_byte,
                    new_end_byte,
                    start_position,
                    old_end_position,
                    new_end_position,
                };
                old_text.replace_range(start_byte..old_end_byte, new_text);
                old_tree.edit(&input_edit);
            }
        }

        let parsed: Option<Tree> = match file_type {
            FileType::Cls => {
                let mut parser = project.parsers.cls.lock();
                if did_full_replace {
                    parser.parse(&old_text, None)
                } else {
                    parser.parse(&old_text, Some(&old_tree))
                }
            }
            FileType::Routine => {
                let mut parser = project.parsers.routine.lock();
                if did_full_replace {
                    parser.parse(&old_text, None)
                } else {
                    parser.parse(&old_text, Some(&old_tree))
                }
            }
            FileType::Xml => {
                let mut parser = project.parsers.xml.lock();
                parser.parse(&old_text, None)
            }
        }; // lock guard drops here

        let new_tree = match parsed {
            Some(t) => t,
            None => {
                self.0
                    .client
                    .log_message(
                        MessageType::WARNING,
                        "Incremental parse failed.".to_string(),
                    )
                    .await;
                return;
            }
        };

        {
            let mut data = project.data.write();
            if let Some(doc) = data.documents.get_mut(&uri) {
                doc.content = old_text.clone();
                doc.tree = new_tree.clone();
                doc.version = Some(new_version);
                doc.file_type = file_type.clone();
            }
        }

        if file_type == FileType::Xml {
            return;
        }

        if new_tree.root_node().has_error() {
            self.0
                .client
                .log_message(MessageType::ERROR, format!("New Tree has Errors"))
                .await;
        } else {
            project.update_document(uri, new_tree, file_type, new_version, old_text.as_str());
        }
    }

    // async fn did_close(&self, params: DidCloseTextDocumentParams) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend_testing::BackendTester;
    use objectscript_core::workspace::ProjectState;
    use std::env;
    use std::path::PathBuf;
    use tower_lsp::lsp_types::{
        DocumentDiagnosticReport, DocumentDiagnosticReportResult, PartialResultParams,
        TextDocumentIdentifier, Url, WorkDoneProgressParams,
    };
    use tower_lsp::LspService;

    async fn setup_backend_and_workspace(project_root: PathBuf) -> (BackendTester, Url) {
        let state = ProjectState::new();
        if state
            .project_root_path
            .set(Some(project_root.clone()))
            .is_err()
        {
            eprintln!("failed to set the root path");
        }
        let backend = BackendTester::new();
        let uri = Url::from_file_path(project_root).unwrap();
        backend.add_project(uri.clone(), state);
        let _ = backend.index_workspace(&uri).await;
        (backend, uri)
    }

    #[test]
    fn build_document_refactor_edit_returns_none_when_no_change() {
        let state = ProjectState::new();
        let uri = Url::parse("file:///tmp/example.mac").unwrap();
        let content = "ROUTINE test\n\nmain\n quit\n";
        state.handle_document_opened(uri.clone(), content.to_string(), FileType::Routine, 1);
        assert!(build_document_refactor_edit(&state, &uri, RefactorLevel::DoCommands).is_none());
    }

    #[test]
    fn build_refactor_command_uses_conditionals_label_and_argument() {
        let uri = Url::parse("file:///tmp/example.mac").unwrap();
        let command = build_refactor_command(
            REFACTOR_DOCUMENT_COMMAND,
            &uri,
            RefactorLevel::Conditionals,
            "in this document",
        );

        assert_eq!(command.command, REFACTOR_DOCUMENT_COMMAND);
        assert_eq!(command.title, "Refactor conditionals in this document");
        assert_eq!(
            command.arguments,
            Some(vec![
                Value::String(uri.to_string()),
                Value::String("conditionals".to_string()),
            ])
        );
    }

    #[test]
    fn command_refactor_level_argument_supports_new_and_legacy_commands() {
        let uri = Value::String("file:///tmp/example.mac".to_string());

        assert_eq!(
            command_refactor_level_argument(
                REFACTOR_WORKSPACE_COMMAND,
                &[uri.clone(), Value::String("all".to_string())]
            ),
            Some(RefactorLevel::All)
        );
        assert_eq!(
            command_refactor_level_argument(
                REFACTOR_WORKSPACE_COMMAND,
                &[uri.clone(), Value::String("conditionals".to_string())]
            ),
            Some(RefactorLevel::Conditionals)
        );
        assert_eq!(
            command_refactor_level_argument(
                REFACTOR_WORKSPACE_COMMAND,
                &[uri.clone(), Value::String("if/else".to_string())]
            ),
            Some(RefactorLevel::Conditionals)
        );
        assert_eq!(
            command_refactor_level_argument(
                REFACTOR_WORKSPACE_COMMAND,
                &[uri.clone(), Value::String("for".to_string())]
            ),
            Some(RefactorLevel::ForCommands)
        );
        assert_eq!(
            command_refactor_level_argument(LEGACY_REFACTOR_WORKSPACE_DO_COMMAND, &[uri]),
            Some(RefactorLevel::DoCommands)
        );
    }

    #[test]
    fn build_refactor_command_keeps_do_refactor_selectable_for_class_documents() {
        let uri = Url::parse("file:///tmp/example.cls").unwrap();
        let command = build_refactor_command(
            REFACTOR_DOCUMENT_COMMAND,
            &uri,
            RefactorLevel::DoCommands,
            "in this document",
        );

        assert_eq!(command.command, REFACTOR_DOCUMENT_COMMAND);
        assert_eq!(command.title, "Refactor DO commands in this document");
        assert_eq!(
            command.arguments,
            Some(vec![
                Value::String(uri.to_string()),
                Value::String("do".to_string()),
            ])
        );
    }

    #[test]
    fn selectable_document_refactor_levels_skip_do_commands_for_class_files() {
        assert_eq!(
            selectable_document_refactor_levels(FileType::Cls),
            &[
                RefactorLevel::Conditionals,
                RefactorLevel::ForCommands,
                RefactorLevel::All,
            ]
        );
        assert_eq!(
            selectable_document_refactor_levels(FileType::Routine),
            &[
                RefactorLevel::DoCommands,
                RefactorLevel::Conditionals,
                RefactorLevel::ForCommands,
                RefactorLevel::All,
            ]
        );
        assert!(selectable_document_refactor_levels(FileType::Xml).is_empty());
    }

    #[test]
    fn file_type_from_path_detects_xml_documents() {
        assert_eq!(file_type_from_path("/tmp/test.xml"), Some(FileType::Xml));
    }

    #[test]
    fn handle_document_opened_tracks_xml_without_semantic_analysis() {
        let state = ProjectState::new();
        let uri = Url::parse("file:///tmp/example.xml").unwrap();
        let content = r#"<Class>
<Method name="Test">
<Implementation><![CDATA[
set x = 1
if  {
]]></Implementation>
</Method>
</Class>"#;

        state.handle_document_opened(uri.clone(), content.to_string(), FileType::Xml, 1);

        let data = state.data.read();
        let document = data.documents.get(&uri).expect("missing xml document");

        assert_eq!(document.file_type, FileType::Xml);
        assert!(document.class_id.is_none());
        assert!(document.routine_id.is_none());
        assert!(document.local_semantic_model_id.is_none());
        assert!(document.class_name.is_none());
        assert!(document.routine_name.is_none());
    }

    #[test]
    fn xml_implementation_blocks_produce_objectscript_diagnostics() {
        let state = ProjectState::new();
        let uri = Url::parse("file:///tmp/example.xml").unwrap();
        let content = r#"<Class>
<Method name="Test">
<Implementation><![CDATA[
set = 1
]]></Implementation>
</Method>
</Class>"#;

        state.handle_document_opened(uri.clone(), content.to_string(), FileType::Xml, 1);
        let (_, stored_content, _, tree) = state
            .get_document_info(&uri)
            .expect("missing stored xml document");

        let mut diagnostics = Vec::new();
        push_xml_injected_objectscript_diagnostics(
            &mut diagnostics,
            stored_content.as_str(),
            &tree,
        );

        assert!(!diagnostics.is_empty());
    }

    #[test]
    fn xml_implementation_blocks_with_fake_cdata_markers_produce_diagnostics() {
        let state = ProjectState::new();
        let uri = Url::parse("file:///tmp/export.xml").unwrap();
        let content = r#"<?xml version="1.0" encoding="UTF-8"?>
<Export generator="IRIS" version="26">
<Class name="%SYS.Python">
<Method name="testing">
<Implementation> ![CDATA [
 s x = 2
 w !, x "2"
 if x = 2 {
    w !, "hello"
    q
 }
 else {
    w "goodbye"
    q
 }
]]
</Implementation>
</Method>
</Class>
</Export>"#;

        state.handle_document_opened(uri.clone(), content.to_string(), FileType::Xml, 1);
        let (_, stored_content, _, tree) = state
            .get_document_info(&uri)
            .expect("missing stored xml document");

        let ranges = super::xml_objectscript_implementation_ranges(tree.root_node(), &stored_content);
        assert!(
            !ranges.is_empty(),
            "expected injection ranges, xml tree was:\n{}",
            objectscript_core::common::pretty_print_tree(&tree, &stored_content)
        );

        let mut diagnostics = Vec::new();
        push_xml_injected_objectscript_diagnostics(
            &mut diagnostics,
            stored_content.as_str(),
            &tree,
        );

        assert!(
            !diagnostics.is_empty(),
            "expected injected diagnostics, ranges were: {:?}",
            ranges
        );
    }

    #[tokio::test]
    async fn diagnostic_request_returns_injected_objectscript_errors_for_xml_documents() {
        let (service, _socket) = LspService::build(|client| BackendWrapper::new(client))
            .custom_method(
                "objectscript/dependencies",
                BackendWrapper::objectscript_dependencies,
            )
            .finish();
        let backend = service.inner();

        let workspace_root = env::current_dir().unwrap();
        let workspace_uri = Url::from_file_path(&workspace_root).unwrap();
        let state = ProjectState::new();
        state
            .project_root_path
            .set(Some(workspace_root.clone()))
            .expect("failed to set workspace root");
        backend.0.add_project(workspace_uri.clone(), state);

        let uri = Url::from_file_path(workspace_root.join("objectscript-tests").join("export.xml"))
            .unwrap();
        let content = r#"<?xml version="1.0" encoding="UTF-8"?>
<Export generator="IRIS" version="26">
<Class name="%SYS.Python">
<Method name="testing">
<Implementation> ![CDATA [
 s x = 2
 w !, x "2"
 if x = 2 {
    w !, "hello"
    q
 }
 else {
    w "goodbye"
    q
 }
]]
</Implementation>
</Method>
</Class>
</Export>"#;

        let project = backend
            .0
            .get_project(&workspace_uri)
            .expect("missing project state");
        project.handle_document_opened(uri.clone(), content.to_string(), FileType::Xml, 1);

        let report = backend
            .diagnostic(DocumentDiagnosticParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                identifier: None,
                previous_result_id: None,
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            })
            .await
            .expect("diagnostic request failed");

        let items = match report {
            DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(report)) => {
                report.full_document_diagnostic_report.items
            }
            other => panic!("unexpected diagnostic report: {other:?}"),
        };

        assert!(
            !items.is_empty(),
            "expected diagnostic() to return injected ObjectScript errors for XML"
        );
    }

    #[tokio::test]
    async fn collect_workspace_refactor_changes_finds_routine_edits() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("routines");
        let test_mac_url = Url::from_file_path(project_root.join("test.mac")).unwrap();

        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project = backend.get_project(&uri).expect("missing project state");
        let changes =
            collect_workspace_refactor_changes(project.as_ref(), RefactorLevel::DoCommands);

        assert!(changes.contains_key(&test_mac_url));
    }

    #[tokio::test]
    async fn collect_workspace_refactor_changes_finds_conditional_edits() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("routines");
        let test_mac_url = Url::from_file_path(project_root.join("test.mac")).unwrap();

        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project = backend.get_project(&uri).expect("missing project state");
        let changes =
            collect_workspace_refactor_changes(project.as_ref(), RefactorLevel::Conditionals);

        assert!(changes.contains_key(&test_mac_url));
    }
}
