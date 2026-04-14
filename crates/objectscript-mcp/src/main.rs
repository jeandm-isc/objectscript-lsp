use objectscript_core::common::get_class_name_from_root;
use objectscript_core::parse_structures::FileType;
use objectscript_core::workspace::ProjectState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower_lsp::lsp_types::Url;
use tree_sitter::{Node, Parser, Query, QueryCursor, StreamingIterator};
use tree_sitter_objectscript::{LANGUAGE_OBJECTSCRIPT_ROUTINE, LANGUAGE_OBJECTSCRIPT_UDL};
use walkdir::WalkDir;

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Default)]
struct McpState {
    project_cache: HashMap<PathBuf, Arc<ProjectState>>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeParams {
    protocol_version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Debug, Deserialize)]
struct DependenciesToolArgs {
    uri: String,
    #[serde(alias = "class_name", alias = "className")]
    class_name: Option<String>,
    #[serde(alias = "workspaceRoot", alias = "workspace_root")]
    workspace_root: Option<String>,
    #[serde(default)]
    refresh: bool,
}

#[derive(Debug, Deserialize)]
struct ParseSnippetToolArgs {
    code: String,
    #[serde(default, alias = "language")]
    grammar: Option<String>,
    #[serde(default, alias = "maxNodes", alias = "max_nodes")]
    max_nodes: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct QueryTreeToolArgs {
    query: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    uri: Option<String>,
    #[serde(default, alias = "language")]
    grammar: Option<String>,
    #[serde(default, alias = "maxMatches", alias = "max_matches")]
    max_matches: Option<usize>,
    #[serde(
        default,
        alias = "maxCapturesPerMatch",
        alias = "max_captures_per_match"
    )]
    max_captures_per_match: Option<usize>,
    #[serde(default, alias = "includeCaptureText", alias = "include_capture_text")]
    include_capture_text: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DependencyClassOutput {
    class_name: String,
    class_dependencies: Vec<String>,
    method_dependencies: Vec<DependencyMethodOutput>,
    variable_dependencies: Vec<String>,
    oref_dependencies: Vec<String>,
    sql_dependencies: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DependencyMethodOutput {
    caller_method: String,
    callee_class: String,
    callee_method: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct NamedNodeOutput {
    kind: String,
    start_byte: usize,
    end_byte: usize,
    start_point: [usize; 2],
    end_point: [usize; 2],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct QueryMatchOutput {
    pattern_index: usize,
    capture_count: usize,
    returned_capture_count: usize,
    captures: Vec<QueryCaptureOutput>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct QueryCaptureOutput {
    index: u32,
    name: String,
    kind: String,
    start_byte: usize,
    end_byte: usize,
    start_point: [usize; 2],
    end_point: [usize; 2],
    text: Option<String>,
}

#[derive(Clone, Copy, Debug)]
enum GrammarMode {
    Udl,
    Routine,
}

impl GrammarMode {
    fn parse(input: Option<&str>) -> Result<Self, String> {
        let normalized = input.unwrap_or("udl").trim().to_ascii_lowercase();
        match normalized.as_str() {
            "udl" | "cls" => Ok(Self::Udl),
            "routine" | "core" => Ok(Self::Routine),
            other => Err(format!(
                "Unsupported grammar '{}'. Expected 'udl' or 'routine' (aliases: 'cls', 'core').",
                other
            )),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Udl => "udl",
            Self::Routine => "routine",
        }
    }

    fn set_parser_language(self, parser: &mut Parser) -> Result<(), String> {
        match self {
            Self::Udl => parser
                .set_language(&LANGUAGE_OBJECTSCRIPT_UDL.into())
                .map_err(|_| "Failed to load ObjectScript UDL grammar".to_string()),
            Self::Routine => parser
                .set_language(&LANGUAGE_OBJECTSCRIPT_ROUTINE.into())
                .map_err(|_| "Failed to load ObjectScript routine grammar".to_string()),
        }
    }
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    let mut state = McpState::default();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            let _ = send_error(
                &mut stdout,
                Some(Value::Null),
                -32700,
                "Failed to read request line",
                None,
            );
            continue;
        };

        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let request: JsonRpcRequest = match serde_json::from_str(line) {
            Ok(request) => request,
            Err(err) => {
                let _ = send_error(
                    &mut stdout,
                    Some(Value::Null),
                    -32700,
                    "Parse error",
                    Some(json!({ "details": err.to_string() })),
                );
                continue;
            }
        };

        if let Err(err) = handle_request(&mut stdout, &mut state, request) {
            eprintln!("mcp error: {err}");
        }
    }
}

fn handle_request(
    stdout: &mut impl Write,
    state: &mut McpState,
    request: JsonRpcRequest,
) -> io::Result<()> {
    match request.method.as_str() {
        "initialize" => {
            let id = match request.id {
                Some(id) => id,
                None => return Ok(()),
            };
            let params: InitializeParams =
                serde_json::from_value(request.params).unwrap_or(InitializeParams {
                    protocol_version: None,
                });
            let protocol_version = params
                .protocol_version
                .unwrap_or_else(|| MCP_PROTOCOL_VERSION.to_string());
            send_result(
                stdout,
                id,
                json!({
                    "protocolVersion": protocol_version,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "objectscript-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
        }
        "ping" => match request.id {
            Some(id) => send_result(stdout, id, json!({})),
            None => Ok(()),
        },
        "notifications/initialized" | "notifications/cancelled" => Ok(()),
        "tools/list" => {
            let id = match request.id {
                Some(id) => id,
                None => return Ok(()),
            };
            send_result(stdout, id, json!({ "tools": tools_list() }))
        }
        "tools/call" => {
            let id = match request.id {
                Some(id) => id,
                None => return Ok(()),
            };
            let call: ToolCallParams = match serde_json::from_value(request.params) {
                Ok(call) => call,
                Err(err) => {
                    return send_error(
                        stdout,
                        Some(id),
                        -32602,
                        "Invalid params for tools/call",
                        Some(json!({ "details": err.to_string() })),
                    );
                }
            };

            let result = call_tool(state, call);
            send_result(stdout, id, result)
        }
        _ => match request.id {
            Some(id) => send_error(
                stdout,
                Some(id),
                -32601,
                "Method not found",
                Some(json!({ "method": request.method })),
            ),
            None => Ok(()),
        },
    }
}

fn tools_list() -> Vec<Value> {
    vec![
        json!({
            "name": "get_objectscript_dependencies",
            "title": "ObjectScript Dependencies",
            "description": "Return dependency tracker data for a class or document URI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "uri": {
                        "type": "string",
                        "description": "file:// URI to an ObjectScript class file."
                    },
                    "className": {
                        "type": "string",
                        "description": "Optional class filter. Alias: class_name."
                    },
                    "workspaceRoot": {
                        "type": "string",
                        "description": "Optional absolute workspace root path."
                    },
                    "refresh": {
                        "type": "boolean",
                        "description": "When true, rebuild workspace index before querying dependencies."
                    }
                },
                "required": ["uri"]
            }
        }),
        json!({
            "name": "parse_objectscript_snippet",
            "title": "Parse ObjectScript Snippet",
            "description": "Parse ObjectScript source using tree-sitter and return syntax summary for grounded analysis.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "description": "ObjectScript source code to parse."
                    },
                    "grammar": {
                        "type": "string",
                        "description": "Grammar mode: udl (default) or routine. Aliases: cls/core."
                    },
                    "maxNodes": {
                        "type": "integer",
                        "description": "Maximum number of named nodes to return (default 200)."
                    }
                },
                "required": ["code"]
            }
        }),
        json!({
            "name": "query_objectscript_tree",
            "title": "Query ObjectScript Syntax Tree",
            "description": "Run a tree-sitter query against ObjectScript source and return pattern matches/captures.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "tree-sitter query text to run."
                    },
                    "code": {
                        "type": "string",
                        "description": "ObjectScript source text to parse and query."
                    },
                    "uri": {
                        "type": "string",
                        "description": "Optional file:// URI. Used when code is omitted."
                    },
                    "grammar": {
                        "type": "string",
                        "description": "Grammar mode: udl (default) or routine. Aliases: cls/core."
                    },
                    "maxMatches": {
                        "type": "integer",
                        "description": "Maximum matches returned (default 100)."
                    },
                    "maxCapturesPerMatch": {
                        "type": "integer",
                        "description": "Maximum captures returned per match (default 50)."
                    },
                    "includeCaptureText": {
                        "type": "boolean",
                        "description": "When true, include capture text slices in output."
                    }
                },
                "required": ["query"]
            }
        }),
    ]
}

fn call_tool(state: &mut McpState, call: ToolCallParams) -> Value {
    match call.name.as_str() {
        "get_objectscript_dependencies" => {
            let args: DependenciesToolArgs = match serde_json::from_value(call.arguments) {
                Ok(args) => args,
                Err(err) => {
                    return tool_error(format!(
                        "Invalid arguments for get_objectscript_dependencies: {}",
                        err
                    ));
                }
            };

            match handle_dependencies_tool(state, args) {
                Ok(payload) => tool_success(payload),
                Err(err) => tool_error(err),
            }
        }
        "parse_objectscript_snippet" => {
            let args: ParseSnippetToolArgs = match serde_json::from_value(call.arguments) {
                Ok(args) => args,
                Err(err) => {
                    return tool_error(format!(
                        "Invalid arguments for parse_objectscript_snippet: {}",
                        err
                    ));
                }
            };

            match handle_parse_tool(args) {
                Ok(payload) => tool_success(payload),
                Err(err) => tool_error(err),
            }
        }
        "query_objectscript_tree" => {
            let args: QueryTreeToolArgs = match serde_json::from_value(call.arguments) {
                Ok(args) => args,
                Err(err) => {
                    return tool_error(format!(
                        "Invalid arguments for query_objectscript_tree: {}",
                        err
                    ));
                }
            };

            match handle_query_tool(args) {
                Ok(payload) => tool_success(payload),
                Err(err) => tool_error(err),
            }
        }
        _ => tool_error(format!("Unknown tool: {}", call.name)),
    }
}

fn handle_dependencies_tool(
    state: &mut McpState,
    args: DependenciesToolArgs,
) -> Result<Value, String> {
    let uri = Url::parse(args.uri.as_str())
        .map_err(|err| format!("Invalid uri '{}': {}", args.uri, err))?;
    let file_path = uri
        .to_file_path()
        .map_err(|_| "URI must be a file:// URI".to_string())?;

    let workspace_root =
        resolve_workspace_root(args.workspace_root.as_deref(), file_path.as_path());
    let workspace_root = canonicalize_or_self(workspace_root);

    if args.refresh || !state.project_cache.contains_key(&workspace_root) {
        let project = build_project_state(workspace_root.clone())?;
        state.project_cache.insert(workspace_root.clone(), project);
    }

    let Some(project) = state.project_cache.get(&workspace_root).cloned() else {
        return Err("Workspace project cache lookup failed after build".to_string());
    };

    let class_filter = if let Some(class_name) = args.class_name {
        Some(class_name)
    } else {
        let data = project.data.read();
        data.documents.get(&uri).and_then(|document| {
            if document.file_type == FileType::Cls {
                Some(document.class_name.clone())
            } else {
                None
            }
        })
    };

    let classes = {
        let data = project.data.read();
        data.get_dependency_trackers(class_filter.as_deref())
            .into_iter()
            .map(|(class_name, tracker)| DependencyClassOutput {
                class_name,
                class_dependencies: tracker
                    .class_dependencies
                    .into_iter()
                    .map(|dep| dep.class_name)
                    .collect(),
                method_dependencies: tracker
                    .method_dependencies
                    .into_iter()
                    .map(|dep| DependencyMethodOutput {
                        caller_method: dep.caller_method,
                        callee_class: dep.callee_class,
                        callee_method: dep.callee_method,
                    })
                    .collect(),
                variable_dependencies: tracker.variable_dependencies,
                oref_dependencies: tracker
                    .oref_dependencies
                    .into_iter()
                    .map(|dep| dep.class_name)
                    .collect(),
                sql_dependencies: tracker.sql_dependencies,
            })
            .collect::<Vec<_>>()
    };

    Ok(json!({
        "workspaceRoot": workspace_root.display().to_string(),
        "requestedUri": args.uri,
        "classFilter": class_filter,
        "classes": classes
    }))
}

fn handle_parse_tool(args: ParseSnippetToolArgs) -> Result<Value, String> {
    let grammar = GrammarMode::parse(args.grammar.as_deref())?;
    let max_nodes = args.max_nodes.unwrap_or(200);

    let mut parser = Parser::new();
    grammar.set_parser_language(&mut parser)?;

    let Some(tree) = parser.parse(args.code.as_str(), None) else {
        return Err("Parser returned no syntax tree".to_string());
    };
    let root = tree.root_node();
    let named_nodes = collect_named_nodes(root, max_nodes);

    Ok(json!({
        "grammar": grammar.label(),
        "rootKind": root.kind(),
        "hasError": root.has_error(),
        "namedNodeCount": named_nodes.len(),
        "namedNodes": named_nodes
    }))
}

fn handle_query_tool(args: QueryTreeToolArgs) -> Result<Value, String> {
    let grammar = GrammarMode::parse(args.grammar.as_deref())?;
    if args.query.trim().is_empty() {
        return Err("query must be a non-empty tree-sitter query string".to_string());
    }

    let max_matches = args.max_matches.unwrap_or(100);
    if max_matches == 0 {
        return Err("maxMatches must be greater than 0".to_string());
    }
    let max_captures_per_match = args.max_captures_per_match.unwrap_or(50);
    if max_captures_per_match == 0 {
        return Err("maxCapturesPerMatch must be greater than 0".to_string());
    }
    let include_capture_text = args.include_capture_text.unwrap_or(true);

    let (code, source_kind, source_uri) = resolve_query_source(&args)?;

    let mut parser = Parser::new();
    grammar.set_parser_language(&mut parser)?;

    let Some(tree) = parser.parse(code.as_str(), None) else {
        return Err("Parser returned no syntax tree".to_string());
    };
    let root = tree.root_node();
    let language = match grammar {
        GrammarMode::Udl => LANGUAGE_OBJECTSCRIPT_UDL.into(),
        GrammarMode::Routine => LANGUAGE_OBJECTSCRIPT_ROUTINE.into(),
    };
    let query = Query::new(&language, args.query.as_str()).map_err(|err| {
        format!(
            "Invalid tree-sitter query at row {}, column {} (offset {}): {}",
            err.row, err.column, err.offset, err.message
        )
    })?;

    let capture_names = query
        .capture_names()
        .iter()
        .map(|name| name.to_string())
        .collect::<Vec<_>>();

    let mut cursor = QueryCursor::new();
    let mut matches_stream = cursor.matches(&query, root, code.as_bytes());
    let mut matches = Vec::new();
    let mut matches_truncated = false;

    while let Some(query_match) = matches_stream.next() {
        if matches.len() >= max_matches {
            matches_truncated = true;
            break;
        }

        let capture_count = query_match.captures.len();
        let captures = query_match
            .captures
            .iter()
            .take(max_captures_per_match)
            .map(|capture| {
                let node = capture.node;
                let range = node.range();
                QueryCaptureOutput {
                    index: capture.index,
                    name: capture_names
                        .get(capture.index as usize)
                        .cloned()
                        .unwrap_or_else(|| format!("capture_{}", capture.index)),
                    kind: node.kind().to_string(),
                    start_byte: range.start_byte,
                    end_byte: range.end_byte,
                    start_point: [range.start_point.row, range.start_point.column],
                    end_point: [range.end_point.row, range.end_point.column],
                    text: if include_capture_text {
                        code.get(node.byte_range())
                            .map(|segment| segment.to_string())
                    } else {
                        None
                    },
                }
            })
            .collect::<Vec<_>>();

        matches.push(QueryMatchOutput {
            pattern_index: query_match.pattern_index,
            capture_count,
            returned_capture_count: captures.len(),
            captures,
        });
    }

    Ok(json!({
        "grammar": grammar.label(),
        "sourceKind": source_kind,
        "sourceUri": source_uri,
        "rootKind": root.kind(),
        "hasError": root.has_error(),
        "queryCaptureNames": capture_names,
        "queryPatternCount": query.pattern_count(),
        "matchCount": matches.len(),
        "matchesTruncated": matches_truncated,
        "cursorExceededMatchLimit": cursor.did_exceed_match_limit(),
        "matches": matches
    }))
}

fn resolve_query_source(
    args: &QueryTreeToolArgs,
) -> Result<(String, String, Option<String>), String> {
    if let Some(code) = args.code.clone() {
        if !code.is_empty() {
            return Ok((code, "inline".to_string(), None));
        }
    }

    let uri = args
        .uri
        .as_deref()
        .ok_or_else(|| "Either code or uri is required".to_string())?;
    let parsed = Url::parse(uri).map_err(|err| format!("Invalid uri '{}': {}", uri, err))?;
    let path = parsed
        .to_file_path()
        .map_err(|_| "URI must be a file:// URI".to_string())?;
    let code = std::fs::read_to_string(path.as_path()).map_err(|err| {
        format!(
            "Failed to read file '{}' from uri '{}': {}",
            path.display(),
            uri,
            err
        )
    })?;
    Ok((code, "uri".to_string(), Some(uri.to_string())))
}

fn collect_named_nodes(root: Node, max_nodes: usize) -> Vec<NamedNodeOutput> {
    let mut out = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if node.is_named() {
            let range = node.range();
            out.push(NamedNodeOutput {
                kind: node.kind().to_string(),
                start_byte: range.start_byte,
                end_byte: range.end_byte,
                start_point: [range.start_point.row, range.start_point.column],
                end_point: [range.end_point.row, range.end_point.column],
            });
            if out.len() >= max_nodes {
                break;
            }
        }

        let mut cursor = node.walk();
        let mut children = node.named_children(&mut cursor).collect::<Vec<_>>();
        children.reverse();
        stack.extend(children);
    }

    out
}

fn build_project_state(workspace_root: PathBuf) -> Result<Arc<ProjectState>, String> {
    let state = ProjectState::new();
    state
        .project_root_path
        .set(Some(workspace_root.clone()))
        .map_err(|_| "Project root path was already set unexpectedly".to_string())?;
    index_workspace(&state, workspace_root.as_path())?;
    Ok(Arc::new(state))
}

fn index_workspace(project: &ProjectState, root: &Path) -> Result<(), String> {
    let mut cls_parser = Parser::new();
    cls_parser
        .set_language(&LANGUAGE_OBJECTSCRIPT_UDL.into())
        .map_err(|_| "Failed to load ObjectScript UDL grammar".to_string())?;

    let mut routine_parser = Parser::new();
    routine_parser
        .set_language(&LANGUAGE_OBJECTSCRIPT_ROUTINE.into())
        .map_err(|_| "Failed to load ObjectScript routine grammar".to_string())?;

    let mut documents_already_existing = Vec::new();
    for entry in WalkDir::new(root)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|segment| segment.to_str()) else {
            continue;
        };

        let (file_type, use_routine_grammar) = match ext {
            "cls" => (FileType::Cls, false),
            "inc" => (FileType::Inc, true),
            "mac" => (FileType::Mac, true),
            _ => continue,
        };

        let code = match std::fs::read_to_string(path) {
            Ok(code) => code,
            Err(_) => continue,
        };

        let url = match Url::from_file_path(path) {
            Ok(url) => url,
            Err(_) => continue,
        };

        let tree = if use_routine_grammar {
            match routine_parser.parse(code.as_str(), None) {
                Some(tree) => tree,
                None => continue,
            }
        } else {
            match cls_parser.parse(code.as_str(), None) {
                Some(tree) => tree,
                None => continue,
            }
        };

        let class_name = if file_type == FileType::Cls {
            get_class_name_from_root(code.as_str(), tree.root_node())
        } else {
            Some("TODO".to_string())
        };

        let Some(class_name) = class_name else {
            continue;
        };

        let already_exists = {
            let mut data = project.data.write();
            data.add_document_if_absent(url.clone(), code, tree, file_type, class_name, None)
        };
        if already_exists {
            documents_already_existing.push(url);
        }
    }

    {
        let mut data = project.data.write();
        data.build_inheritance_and_variables(None, documents_already_existing);
    }

    Ok(())
}

fn resolve_workspace_root(explicit_root: Option<&str>, file_path: &Path) -> PathBuf {
    if let Some(root) = explicit_root {
        return PathBuf::from(root);
    }

    infer_workspace_root(file_path)
}

fn infer_workspace_root(file_path: &Path) -> PathBuf {
    let mut current = if file_path.is_dir() {
        file_path.to_path_buf()
    } else {
        file_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| file_path.to_path_buf())
    };

    loop {
        if current.join(".git").exists() {
            return current;
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent.to_path_buf();
    }

    if file_path.is_dir() {
        file_path.to_path_buf()
    } else {
        file_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

fn canonicalize_or_self(path: PathBuf) -> PathBuf {
    std::fs::canonicalize(path.as_path()).unwrap_or(path)
}

fn tool_success(payload: Value) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": payload,
        "isError": false
    })
}

fn tool_error(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}

fn send_result(stdout: &mut impl Write, id: Value, result: Value) -> io::Result<()> {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    });
    writeln!(stdout, "{payload}")?;
    stdout.flush()
}

fn send_error(
    stdout: &mut impl Write,
    id: Option<Value>,
    code: i32,
    message: &str,
    data: Option<Value>,
) -> io::Result<()> {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": {
            "code": code,
            "message": message,
            "data": data
        }
    });
    writeln!(stdout, "{payload}")?;
    stdout.flush()
}
