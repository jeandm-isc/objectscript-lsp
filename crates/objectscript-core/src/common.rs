use crate::dependency_tracker::MethodCallSite;
use crate::override_index::OverrideIndex;
use crate::parse_structures::{
    ClassId, CodeMode, FileType, IfAndElse, Language, OldStatement, ReturnType, StatementType,
    UnresolvedCallSite, VarType,
};
use crate::scope_structures::{ClassGlobalSymbolId, RoutineGlobalSymbolId, ScopeId};
use crate::scope_tree::ScopeTree;
use serde_json::Value;
use std::collections::HashMap;
use std::ops::Range as CoreRange;
use std::path::Path;
use tower_lsp::lsp_types::{Position, Range as LspRange, Url};
use tree_sitter::{
    Node, Parser, Point, Query, QueryCursor, Range as TsRange, Range, StreamingIterator, Tree,
    TreeCursor,
};
use tree_sitter_objectscript::LANGUAGE_OBJECTSCRIPT_UDL;
use tree_sitter_objectscript_routine::LANGUAGE_OBJECTSCRIPT_ROUTINE;
use tree_sitter_xml::LANGUAGE_XML;

const XML_OBJECTSCRIPT_INJECTIONS_QUERY: &str = r#"
(
  element
    (STag (Name) @_start_tag)
    (content (CDSect (CData) @injection.content))
    (ETag (Name) @_end_tag)
  (#eq? @_start_tag "Implementation")
  (#eq? @_end_tag "Implementation")
  (#set! injection.language "objectscript")
)
(
  element
    (STag (Name) @_start_tag)
    (content (CharData) @injection.content)
    (ETag (Name) @_end_tag)
  (#eq? @_start_tag "Implementation")
  (#eq? @_end_tag "Implementation")
  (#set! injection.language "objectscript")
)
"#;

pub fn print_statements_exit_method_overrides_fn(
    method_name: &str,
    superclass_name: &str,
    locations: Vec<(Url, Range)>,
) {
    if locations.is_empty() {
        eprintln!("Leaving ProjectData function: get_variable_symbol_location.., there are no overrides of method {:?} from superclass {:?}", method_name, superclass_name);
        eprintln!("------------------------");
        eprintln!();
        return;
    }
    eprintln!("Leaving ProjectData function: get_variable_symbol_location.. the number of method implementations of the method named: {:?} in the superclass {:?} are:  \n {:?}", method_name, superclass_name, locations.len());
    eprintln!("------------------------");
    eprintln!();
}

pub fn point_to_lsp_position(text: &str, p: Point) -> Position {
    let starts = line_starts(text);
    let (line_start, _line_end_incl, line_end_excl) = line_bounds(text, &starts, p.row);

    // If point is on EOF row, map to UTF-16 character 0
    if line_start == text.len() && line_end_excl == text.len() {
        eprintln!("Info: Point is on EOF row, mapping to UTF-16 character 0");
        return Position {
            line: p.row as u32,
            character: 0,
        };
    }

    // Clamp column to visible line (exclude '\n')
    let max_col = line_end_excl.saturating_sub(line_start);
    let target_col = p.column.min(max_col);

    let line = &text[line_start..line_end_excl];

    let mut bytes = 0usize;
    let mut utf16_units = 0u32;

    for ch in line.chars() {
        let ch_bytes = ch.len_utf8();
        if bytes + ch_bytes > target_col {
            break;
        }
        bytes += ch_bytes;
        utf16_units += ch.len_utf16() as u32;
        if bytes == target_col {
            break;
        }
    }
    Position {
        line: p.row as u32,
        character: utf16_units,
    }
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    starts.push(0); // line 0 starts at byte 0

    for (i, b) in text.as_bytes().iter().enumerate() {
        if *b == b'\n' {
            starts.push(i + 1); // next line starts right after '\n'
        }
    }

    starts.push(text.len());

    starts
}

/// Returns byte bounds for a specific line in `text` using a precomputed line-start table.
///
/// `starts` is a slice of byte offsets where each element is the start index of a line.
/// It must include a final **sentinel** entry equal to `text.len()` (or the byte offset
/// immediately after the last line), so `starts.len() == number_of_lines + 1`.
///
/// For a valid `row` (0-based), this function returns:
/// - `start`: the byte offset where line `row` begins.
/// - `end_incl`: the byte offset of the start of the *next* line (i.e. one past the end of this line,
///   including the trailing `\n` if present).
/// - `end_excl`: the byte offset one past the end of the line content, excluding a trailing `\n` if present.
///
/// If `row` is out of range (`row >= starts.len() - 1`), returns `(len, len, len)` where `len = text.len()`.
///
/// - If `starts` is missing the sentinel, too short, or contains out-of-range offsets,
///   prints a warning and returns `(len, len, len)`.
fn line_bounds(text: &str, starts: &[usize], row: usize) -> (usize, usize, usize) {
    let len = text.len();

    // Need at least one line start + sentinel
    if starts.len() < 2 {
        eprintln!(
            "Warning: line_bounds: invalid starts table (len={}), expected at least 2 (including sentinel).",
            starts.len()
        );
        generic_exit_statements("COMMON (no struct)", "line_bounds");
        return (len, len, len);
    }

    // Sentinel should typically be == text.len()
    let sentinel = *starts.last().unwrap();
    if sentinel > len {
        eprintln!(
            "Warning: line_bounds: sentinel {} out of bounds for text len {}.",
            sentinel, len
        );
        generic_exit_statements("COMMON (no struct)", "line_bounds");
        return (len, len, len);
    }

    let eof_row = starts.len() - 1; // last entry is sentinel
    if row >= eof_row {
        // out of range row => "EOF bounds"
        eprintln!("Info: Out of range, EOF bounds");
        return (len, len, len);
    }

    let start = starts[row];
    let end_incl = starts[row + 1];

    // Validate monotonic + in-bounds
    if start > end_incl || end_incl > len {
        eprintln!(
            "Warning: line_bounds: invalid bounds for row {}: start={}, end_incl={}, text_len={}.",
            row, start, end_incl, len
        );
        generic_exit_statements("COMMON (no struct)", "line_bounds");
        return (len, len, len);
    }

    let end_excl = if end_incl > start && text.as_bytes().get(end_incl - 1) == Some(&b'\n') {
        end_incl - 1
    } else {
        end_incl
    };

    (start, end_incl, end_excl)
}

/// Converts an LSP `Position` (line + UTF-16 character offset) into a Tree-sitter `Point`
/// (row + UTF-8 byte column) for the given source `text`.
///
/// LSP positions encode `character` as a count of UTF-16 code units from the start of the line.
/// Tree-sitter points encode `column` as a byte offset (UTF-8) from the start of the line.
/// This function bridges those two coordinate systems by:
/// 1) locating the requested line bounds in `text`, and
/// 2) walking the line’s Unicode scalar values to convert a UTF-16 offset into a UTF-8 byte column.
///
/// If `position.line` is at or beyond EOF (as determined by `line_bounds`), this returns an
/// EOF-like point with `{ row, column: 0 }`.
///
/// If `position.character` lands in the middle of a surrogate pair boundary (i.e. between the
/// two UTF-16 code units used by a single non-BMP character), the conversion stops early and
/// returns the column at the start of that character (it does not split the pair).
///
/// # Notes
/// - `row` is zero-based, matching both LSP and Tree-sitter.
/// - The returned `column` is a byte offset within the line (0-based).
pub fn position_to_point(text: &str, position: Position) -> Point {
    let starts = line_starts(text);
    let row = position.line as usize;

    let (line_start, _line_end_incl, line_end_excl) = line_bounds(text, &starts, row);

    // If row is EOF (or beyond), return EOF point
    if line_start == text.len() && line_end_excl == text.len() {
        return Point { row, column: 0 };
    }

    let line = &text[line_start..line_end_excl];

    // Convert UTF-16 units to byte offset within this line
    let mut remaining = position.character as usize;
    let mut col_bytes = 0usize;

    for ch in line.chars() {
        if remaining == 0 {
            break;
        }
        let u16 = ch.len_utf16();
        if remaining < u16 {
            break; // don't split a surrogate pair
        }
        remaining -= u16;
        col_bytes += ch.len_utf8();
    }
    Point {
        row,
        column: col_bytes,
    }
}

/// Converts a Tree-sitter `Range` into an LSP `Range` for the given source `text`.
///
/// Tree-sitter ranges are expressed as start/end `Point`s where the `column` is a UTF-8 byte
/// offset within the line. LSP ranges are expressed as start/end `Position`s where the
/// `character` is a UTF-16 code-unit offset within the line.
///
/// This function performs the conversion by translating both `start_point` and `end_point`
/// via `point_to_lsp_position`.
pub fn ts_range_to_lsp_range(text: &str, r: TsRange) -> LspRange {
    let start = point_to_lsp_position(text, r.start_point);
    let end = point_to_lsp_position(text, r.end_point);
    LspRange { start, end }
}

/// Converts a Tree-sitter `Point` (row + UTF-8 byte column) into an absolute byte offset
/// into `text`.
///
/// This function uses a precomputed line-start table (`line_starts`) and `line_bounds` to:
/// - find the start of `point.row`,
/// - interpret `point.column` as a UTF-8 byte offset within that line, and
/// - return the absolute byte index `line_start + column`.
///
/// Behavior at boundaries:
/// - If `point.row` is at or beyond the EOF row (based on the sentinel in `line_starts`),
///   this returns `text.len()`.
/// - The column is clamped to the end of the line content (excluding a trailing `'\n'`),
///   so the returned offset will not point past the line’s non-newline characters.
///
/// # Notes
/// - `point.row` and `point.column` are both zero-based.
/// - The returned value is a byte index into `text` (suitable for slicing on UTF-8
///   boundaries, assuming `point.column` came from Tree-sitter / valid byte columns).
pub fn point_to_byte(text: &str, point: Point) -> usize {
    let starts = line_starts(text);

    // starts has a sentinel at text.len(), so EOF row is starts.len() - 1
    let eof_row = starts.len().saturating_sub(1);

    // If point is on EOF row (or beyond), it's EOF byte offset
    if point.row >= eof_row {
        eprintln!("Info: reached the EOF row");
        return text.len();
    }

    let (line_start, _line_end_incl, line_end_excl) = line_bounds(text, &starts, point.row);

    // Clamp column to the visible line (excluding '\n')
    let max_col = line_end_excl.saturating_sub(line_start);
    let col = point.column.min(max_col);
    line_start + col
}

/// Advances `(row, column)` by `changed_text`, returning the resulting `Point`.
///
/// Newlines increment `row` and reset `column`; other chars add their UTF-8 byte length.
pub fn advance_point(mut row: usize, mut column: usize, changed_text: &str) -> Point {
    for c in changed_text.chars() {
        if c == '\n' {
            row += 1;
            column = 0;
        } else {
            column += c.len_utf8();
        }
    }
    Point { row, column }
}

/// Returns a Vec of all named children nodes for a given Tree Sitter Node.
pub fn get_node_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let result = node.named_children(&mut cursor).collect::<Vec<Node>>();
    result
}

/// Build a readable, indented representation of a Tree-sitter tree.
///
/// Each line contains:
/// - node kind
/// - start/end points
/// - start/end bytes
/// - a short text preview for leaf nodes
pub fn pretty_print_tree(tree: &Tree, content: &str) -> String {
    fn push_node(output: &mut String, node: Node, content: &str, depth: usize) {
        let indent = "  ".repeat(depth);
        let start = node.start_position();
        let end = node.end_position();
        output.push_str(
            format!(
                "{}{} [{}:{} - {}:{}] bytes({}-{})",
                indent,
                node.kind(),
                start.row,
                start.column,
                end.row,
                end.column,
                node.start_byte(),
                node.end_byte()
            )
            .as_str(),
        );

        if node.named_child_count() == 0 {
            if let Some(text) = content.get(node.byte_range()) {
                let preview = text.replace('\n', "\\n");
                output.push_str(format!(" {:?}", preview).as_str());
            }
        }
        output.push('\n');

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            push_node(output, child, content, depth + 1);
        }
    }

    let mut output = String::new();
    push_node(&mut output, tree.root_node(), content, 0);
    output
}

pub fn find_routine_definition(root: Node) -> Option<Node> {
    let mut cursor = root.walk();
    let result = root
        .named_children(&mut cursor)
        .find(|n| n.kind() == "routine_definition");
    match result {
        None => {
            eprintln!(
                "Error: Could not find routine definition node from tree: {:?} \n\n\n",
                root.to_sexp()
            );
            generic_exit_statements("COMMON (no struct)", "routine_definition");
            result
        }
        Some(_) => result,
    }
}

/// Given a Node, finds if there is a class definition child node. If so, returns that.
pub fn find_class_definition(root: Node) -> Option<Node> {
    let mut cursor = root.walk();
    let result = root
        .named_children(&mut cursor)
        .find(|n| n.kind() == "class_definition");
    match result {
        None => {
            eprintln!(
                "Error: Could not find class definition node from tree: {:?} \n\n\n",
                root.to_sexp()
            );
            generic_exit_statements("COMMON (no struct)", "class_definition");
            result
        }
        Some(_) => result,
    }
}

fn name_from_path(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    Some(stem.replace('_', ""))
}

pub fn get_routine_name_from_root(content: &str, node: Node, path: &Path) -> Option<String> {
    let Some(routine_definition) = find_routine_definition(node) else {
        eprintln!("No routine header, checking for compiled header");
        let routine_name = name_from_path(path);
        return routine_name;
    };
    let Some(name_node) = get_node_children(routine_definition)
        .into_iter()
        .find(|child| child.kind() == "routine_name")
    else {
        eprintln!(
            "Warning: Expected routine_definition {:?} to contain a routine_name child",
            routine_definition
        );
        generic_exit_statements("COMMON (no struct)", "get_routine_name_from_root");
        return None;
    };
    let Some(routine_name) = content.get(name_node.byte_range()) else {
        eprintln!("Warning: Failed to get routine name from content: {:?} \n\n\n. Expected it to be at byte range {:?}", content, name_node);
        generic_exit_statements("COMMON (no struct)", "get_routine_name_from_root");
        return None;
    };
    Some(routine_name.to_string())
}

pub fn routine_statement_item(statement: Node) -> Option<Node> {
    if statement.kind() != "statement" {
        return None;
    }

    get_node_children(statement).into_iter().next()
}

pub fn is_routine_subroutine_header(node: Node) -> bool {
    matches!(node.kind(), "tag_statement" | "tag_with_params" | "tag")
}

pub fn is_routine_boundary_node(node: Node) -> bool {
    node.kind() == "procedure" || is_routine_subroutine_header(node)
}

pub fn top_level_routine_statements(root: Node) -> Vec<Node> {
    get_node_children(root)
        .into_iter()
        .filter(|child| child.kind() == "statement")
        .collect()
}

/// Extracts the class name from a parsed Tree-sitter root `node`.
///
/// Finds the `class_definition` node (via `find_class_definition`), then reads the class name
/// from its second named child (index `1`) and slices it from `content` using the node’s byte range.
///
/// Returns `None` if no class definition/name is found or if the byte range is invalid; prints a
/// warning on unexpected/mismatched structure.
pub fn get_class_name_from_root(content: &str, node: Node) -> Option<String> {
    let Some(class_def) = find_class_definition(node) else {
        generic_exit_statements("COMMON (no struct)", "get_class_name_from_root");
        return None;
    };

    // class_definition children are:
    // 0: keyword_class, 1: class_name identifier, 2: class_body ...
    let Some(name_node) = class_def.named_child(1) else {
        eprintln!("Warning: Expected Class name node to be at the class definition ({:?}) node's 1 index, but it was not", class_def);
        generic_exit_statements("COMMON (no struct)", "get_class_name_from_root");
        return None;
    };

    let Some(class_name) = content.get(name_node.byte_range()) else {
        eprintln!("Warning: Failed to get class name from content: {:?} \n\n\n. Expected it to be at byte range {:?}", content, name_node);
        generic_exit_statements("COMMON (no struct)", "get_class_name_from_root");
        return None;
    };
    Some(class_name.to_string())
}

/// Returns the substring for `range` (byte offsets) within `content`.
///
/// Logs a warning and returns `None` if the range is out of bounds.
pub fn get_string_at_byte_range(content: &str, range: CoreRange<usize>) -> Option<String> {
    let Some(s) = content.get(range) else {
        eprintln!("Couldn't get string from given byte range");
        generic_exit_statements("COMMON (no struct)", "get_string_at_byte_range");
        return None;
    };
    Some(s.to_string())
}

/// Removes the bytes in `content[start_byte..end_byte]`.
///
/// Returns an error when the range is reversed, out of bounds, or does not land on UTF-8
/// character boundaries.
pub fn clear_string_at_byte_range(
    content: &mut String,
    start_byte: usize,
    end_byte: usize,
) -> Result<(), String> {
    if start_byte > end_byte {
        return Err(format!(
            "start_byte ({start_byte}) cannot be greater than end_byte ({end_byte})"
        ));
    }
    if end_byte > content.len() {
        return Err(format!(
            "end_byte ({end_byte}) is out of bounds for content len {}",
            content.len()
        ));
    }
    if !content.is_char_boundary(start_byte) {
        return Err(format!(
            "start_byte ({start_byte}) does not align to a UTF-8 character boundary"
        ));
    }
    if !content.is_char_boundary(end_byte) {
        return Err(format!(
            "end_byte ({end_byte}) does not align to a UTF-8 character boundary"
        ));
    }

    content.replace_range(start_byte..end_byte, "");
    Ok(())
}

/// Infers a `VarType` from the first child of an `expr_atom`-like node.
///
/// Matches common literal/identifier forms and extracts names from `content` using the node’s
/// byte range when needed (e.g., `gvn`, `lvn`, instance variables). Returns `None` for unknown
/// or unsupported node kinds.
pub fn get_expr_atom_var_type(node: Node, content: &str) -> Option<VarType> {
    let Some(node) = node.named_child(0) else {
        generic_exit_statements("COMMON (no struct)", "get_expr_atom_var_type");
        return None;
    };
    match node.kind() {
        "json_object_literal" => Some(VarType::JsonObjectLiteral),
        "json_array_literal" => Some(VarType::JsonArrayLiteral),
        "string_literal" => Some(VarType::String),
        "numeric_literal" => Some(VarType::Number),
        "relative_dot_method" => Some(VarType::RelativeDotMethod),
        "relative_dot_property" => Some(VarType::RelativeDotProperty),
        "relative_dot_parameter" => Some(VarType::RelativeDotParameter),
        "oref_chain_expr" => {
            // either a method call or
            Some(VarType::OrefChainExpr)
        }
        "class_method_call" => Some(VarType::ClassMethodCall),
        "class_parameter_ref" => Some(VarType::ClassParameterRef),
        "superclass_method_call" => Some(VarType::SuperclassMethodCall),
        "system_defined_function" => {
            let has_dynamic_method_child = get_node_children(node)
                .into_iter()
                .any(|child| matches!(child.kind(), "dollar_method" | "dollar_classmethod"));
            if has_dynamic_method_child {
                Some(VarType::ClassMethodCall)
            } else {
                eprintln!("Unimplemented: {:?}", node.kind());
                generic_exit_statements("get_expr_atom_var_type", "get_expr_atom_var_type");
                None
            }
        }
        "gvn" => {
            let var_name = content[node.byte_range()].to_string();
            Some(VarType::VarRef(var_name))
        }
        "lvn" => {
            let var_name = content[node.byte_range()].to_string();
            Some(VarType::VarRef(var_name))
        }
        "instance_variable" => {
            let property_name = match node
                .named_child(0)
                .and_then(|n| content.get(n.byte_range()))
            {
                Some(name) => name.to_string(),
                None => {
                    generic_exit_statements("COMMON (no struct)", "get_expr_atom_var_type");
                    return None;
                }
            };
            Some(VarType::InstanceVariable(property_name))
        }
        _ => {
            // TODO: macro, ssvn, sql_field_reference
            eprintln!("Unimplemented: {:?}", node.kind());
            generic_exit_statements("get_expr_atom_var_type", "get_expr_atom_var_type");
            None
        }
    }
}

/// Maps a type name string (e.g. InterSystems % types) to a `ReturnType`.
///
/// Unrecognized names return `ReturnType::Other(typename)` and are logged as unimplemented.
pub fn find_return_type(typename: String) -> Option<ReturnType> {
    let result = match typename.as_str() {
        "%exactstring" | "%enumstring" | "%string" | "%char" => Some(ReturnType::String),
        "%bigint" | "%smallint" | "%integer" | "%posixtime" | "%counter" => {
            Some(ReturnType::Integer)
        }
        "%tinyint" => Some(ReturnType::TinyInteger),
        "%binary" => Some(ReturnType::Binary),
        "%date" => Some(ReturnType::Date),
        "%double" => Some(ReturnType::Double),
        "%numeric" | "%time" => Some(ReturnType::Number),
        "%status" => Some(ReturnType::Status),
        _ => {
            eprintln!("Unimplemented typename: {:?}", typename);
            Some(ReturnType::Other(typename))
        }
    };

    match result {
        Some(_) => result,
        None => {
            generic_exit_statements("get_return_type", "get_return_type");
            result
        }
    }
}

/// Walks an expression node and returns the `VarType`s found within it.
///
/// Handles parenthetical, nested, unary, and simple binary expressions by recursively descending
/// into expression tails. Unsupported operator/atom kinds are skipped with a warning.
pub fn find_var_type_from_expression(node: Node, content: &str) -> Vec<VarType> {
    let mut var_types = Vec::new();
    let children = get_node_children(node);
    let Some(&node_child) = children.get(0) else {
        eprintln!("Error: Failed to get child of node: {:?}", node);
        generic_exit_statements("COMMON (no struct)", "find_var_type_from_expression");
        return Vec::new();
    };
    if node_child.kind() == "parenthetical_expression" {
        let expression = match children.get(0).and_then(|c| c.named_child(0)) {
            Some(expr) => expr,
            None => {
                generic_exit_statements("COMMON (no struct)", "find_var_type_from_expression");
                return Vec::new();
            }
        };
        let result = find_var_type_from_expression(expression, content);
        for v in result {
            var_types.push(v);
        }
    } else if node_child.kind() == "expression" {
        let result = find_var_type_from_expression(node_child, content);
        for v in result {
            var_types.push(v);
        }
    } else if node_child.kind() == "unary_expression" {
        let unary_child = match children.get(0).and_then(|c| c.named_child(0)) {
            Some(expr) => expr,
            None => {
                generic_exit_statements("COMMON (no struct)", "find_var_type_from_expression");
                return Vec::new();
            }
        };
        if unary_child.kind() == "expression" {
            let result = find_var_type_from_expression(unary_child, content);
            for v in result {
                var_types.push(v);
            }
        } else if unary_child.kind() == "glvn" {
            let Some(var_name) = unary_child
                .named_child(0)
                .and_then(|n| content.get(n.byte_range()))
                .map(str::to_string)
            else {
                eprintln!(
                    "failed to get var name from unary child node: {:?}",
                    unary_child
                );
                generic_exit_statements("COMMON (no struct)", "find_var_type_from_expression");
                return var_types;
            };
            var_types.push(VarType::VarRef(var_name));
        }
    } else {
        let Some(expr_atom_type) = get_expr_atom_var_type(node_child, content) else {
            eprintln!(
                "Failed to get var type from expr atom node: {:?}",
                node_child
            );
            generic_exit_statements("COMMON (no struct)", "find_var_type_from_expression");
            return var_types;
        };
        var_types.push(expr_atom_type);
    }

    for node in children.iter().skip(1) {
        // each node is an expr tail
        let Some(op_node) = node.named_child(0) else {
            eprintln!("Error: Failed to get child at index 0 of node: {:?}", node);
            generic_skipping_statements("find_var_type_from_expression", node.kind(), "Node");
            continue;
        };

        if op_node.kind() == "binary_operator" {
            let Some(expr_node) = node.named_child(1) else {
                eprintln!("Error: Failed to get child at index 1 of node: {:?}", node);
                generic_skipping_statements("find_var_type_from_expression", node.kind(), "Node");
                continue;
            };

            let var_types_expr_tail = find_var_type_from_expression(expr_node, content);

            var_types.extend(var_types_expr_tail);
        } else {
            eprintln!("Unimplemented expr atom type: {:?}", node.kind());
            generic_skipping_statements("find_var_type_from_expression", node.kind(), "Node");
            continue;
        }
    }
    var_types
}

/// Looks up a Tree-sitter keyword child node type by searching the generated node-types JSON.
///
/// `keyword_type` selects the parent node type, and `filter` is matched as a substring against
/// child `"type"` values. Returns the matched type string or `""` if not found/parsable.
pub fn get_keyword(keyword_type: &str, filter: &str) -> String {
    let json = tree_sitter_objectscript::NODE_TYPES; // &'static str

    let v: Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => {
            eprintln!("Failed to parse JSON.");
            generic_exit_statements("COMMON (no struct)", "get_keyword");
            return "".to_string();
        }
    };

    // node-types.json is an array of objects
    let Some(arr) = v.as_array() else {
        eprintln!("Failed to get array of objects from node-types.json");
        generic_exit_statements("COMMON (no struct)", "get_keyword");
        return "".to_string();
    };

    // find the object with "type": keyword_type
    let keyword = arr
        .iter()
        .find(|obj| obj.get("type").and_then(Value::as_str) == Some(keyword_type));

    if let Some(obj) = keyword {
        if let Some(types) = obj
            .get("children")
            .and_then(|c| c.get("types"))
            .and_then(Value::as_array)
        {
            for t in types {
                if let Some(ty) = t.get("type").and_then(Value::as_str) {
                    if ty.contains(filter) {
                        return ty.to_string();
                    }
                }
            }
            eprintln!("Failed to find keyword");
            generic_exit_statements("COMMON (no struct)", "get_keyword");
        } else {
            eprintln!("Failed to get keyword children from node-types.json");
            generic_exit_statements("COMMON (no struct)", "get_keyword");
        }
    }
    generic_exit_statements("COMMON (no struct)", "get_keyword");
    "".to_string()
}

/// Builds an initial `ScopeTree` skeleton from a parsed `Tree`.
///
/// Creates a new `ScopeTree` rooted at `class_symbol_id`, then walks the syntax tree and adds
/// scopes for nodes considered "scope nodes" (see `cls_is_scope_node`).
pub fn initial_build_scope_tree(tree: Tree, class_symbol_id: ClassGlobalSymbolId) -> ScopeTree {
    let mut scope_tree = ScopeTree::new_for_class(class_symbol_id);
    let mut scope_stack = vec![scope_tree.root];

    let root = tree.root_node();
    build_scope_skeleton(root, &mut scope_tree, &mut scope_stack);

    scope_tree
}

pub fn initial_build_routine_scope_tree(
    tree: Tree,
    routine_symbol_id: RoutineGlobalSymbolId,
) -> ScopeTree {
    let mut scope_tree = ScopeTree::new_for_routine(routine_symbol_id);
    let root = tree.root_node();
    let statements = top_level_routine_statements(root);
    let mut index = 0usize;
    while index < statements.len() {
        let statement = statements[index];
        let Some(item) = routine_statement_item(statement) else {
            index += 1;
            continue;
        };

        match item.kind() {
            "procedure" => {
                let procedure_scope = scope_tree.add_scope(
                    item.start_position(),
                    item.end_position(),
                    scope_tree.root,
                    false,
                );
                build_routine_new_scopes(
                    item,
                    &mut scope_tree,
                    procedure_scope,
                    item.end_position(),
                );
                index += 1;
            }
            "tag_statement" | "tag_with_params" => {
                let next_boundary = statements
                    .iter()
                    .skip(index + 1)
                    .position(|next| {
                        routine_statement_item(*next)
                            .map(is_routine_boundary_node)
                            .unwrap_or(false)
                    })
                    .map(|offset| index + 1 + offset);
                let end_point = next_boundary
                    .and_then(|idx| routine_statement_item(statements[idx]))
                    .map(|next_item| next_item.start_position())
                    .unwrap_or_else(|| root.end_position());
                let subroutine_scope =
                    scope_tree.add_scope(item.start_position(), end_point, scope_tree.root, false);
                let body_end = next_boundary.unwrap_or(statements.len());
                for body_node in statements
                    .iter()
                    .skip(index)
                    .take(body_end - index)
                    .copied()
                {
                    build_routine_new_scopes(
                        body_node,
                        &mut scope_tree,
                        subroutine_scope,
                        end_point,
                    );
                }
                index = body_end;
            }
            _ => {
                index += 1;
            }
        }
    }

    scope_tree
}

fn build_routine_new_scopes(
    node: Node,
    scope_tree: &mut ScopeTree,
    parent: ScopeId,
    enclosing_end: Point,
) {
    let current_parent = if node.kind() == "command_new" {
        scope_tree.add_scope(node.start_position(), enclosing_end, parent, true)
    } else {
        parent
    };

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        build_routine_new_scopes(child, scope_tree, current_parent, enclosing_end);
    }
}

/// Recursively traverses `node` and adds scope entries to `scope_tree`, maintaining a stack of
/// active scope ids in `scope_stack`.
fn build_scope_skeleton(node: Node, scope_tree: &mut ScopeTree, scope_stack: &mut Vec<ScopeId>) {
    let is_scope = cls_is_scope_node(node);

    if is_scope {
        let Some(&parent) = scope_stack.last() else {
            eprintln!("Failed to get Scope Parent when building Scope Tree");
            generic_exit_statements("COMMON (no struct)", "build_scope_skeleton");
            return;
        };
        let scope_id =
            scope_tree.add_scope(node.start_position(), node.end_position(), parent, false);
        scope_stack.push(scope_id);
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        build_scope_skeleton(child, scope_tree, scope_stack);
    }

    if is_scope {
        scope_stack.pop();
    }
}

/// Returns `true` if `pos` lies in the half-open range `[start, end)`.
/// Returns `false` otherwise.
pub fn point_in_range(pos: Point, start: Point, end: Point) -> bool {
    if pos >= start && pos < end {
        return true;
    };
    false
}

/// Returns `true` if `node` is treated as a scope boundary in `.cls` parsing.
/// Returns `false` otherwise.
pub fn cls_is_scope_node(node: Node) -> bool {
    node.kind() == "classmethod" || node.kind() == "method"
}

/// Walks up the syntax tree from `node` to find the enclosing `method_definition` and returns
/// that method’s name (sliced from `content`).
///
/// Returns `None` if no method definition is found within a bounded parent walk.
pub fn method_name_from_identifier_node(
    node: Node,
    content: &str,
    mut iteration: usize,
) -> Option<String> {
    if iteration > 10 {
        eprintln!("Iteration MAX reached");
        generic_exit_statements("COMMON (no struct)", "method_name_from_identifier_node");
        return None;
    }
    match node.kind() {
        "class_statement" | "class_definition" | "class_body" => {
            eprintln!("Node parent is not method definition");
            None
        }
        "method_definition" => {
            let Some(method_name_node) = node.named_child(0) else {
                eprintln!("Failed to get method name node from method definition node");
                generic_exit_statements("COMMON (no struct)", "method_name_from_identifier_node");
                return None;
            };
            let Some(method_name) = content.get(method_name_node.byte_range()) else {
                eprintln!("Failed to get method name string from method name node");
                generic_exit_statements("COMMON (no struct)", "method_name_from_identifier_node");
                return None;
            };
            Some(method_name.to_string())
        }
        _ => {
            iteration += 1;
            let Some(new_node) = node.parent() else {
                eprintln!("Max depth reached, node does not have a parent");
                generic_exit_statements("COMMON (no struct)", "method_name_from_identifier_node");
                return None;
            };
            method_name_from_identifier_node(new_node, content, iteration)
        }
    }
}

/// Extracts `(class_name, method_name)` from a `class_method_call` node.
///
/// Expected shape is `##class(Some.Class).Method(args...)`. This uses kind-based child lookup so
/// it remains resilient if child indices shift across grammar versions.
pub fn get_class_and_method_name_from_class_method_call(
    node: Node,
    content: &str,
) -> Option<(String, String)> {
    if node.kind() != "class_method_call" {
        eprintln!(
            "Warning: expected class_method_call node, got kind {:?}",
            node.kind()
        );
        generic_exit_statements(
            "COMMON (no struct)",
            "get_class_and_method_name_from_class_method_call",
        );
        return None;
    }

    let children = get_node_children(node);
    let Some(class_ref) = children
        .iter()
        .find(|child| child.kind() == "class_ref")
        .copied()
    else {
        eprintln!(
            "Warning: class_method_call node is missing class_ref child. Node: {:?}",
            node
        );
        generic_exit_statements(
            "COMMON (no struct)",
            "get_class_and_method_name_from_class_method_call",
        );
        return None;
    };

    let Some(method_name_node) = children
        .iter()
        .find(|child| child.kind() == "method_name")
        .copied()
    else {
        eprintln!(
            "Warning: class_method_call node is missing method_name child. Node: {:?}",
            node
        );
        generic_exit_statements(
            "COMMON (no struct)",
            "get_class_and_method_name_from_class_method_call",
        );
        return None;
    };

    let class_ref_children = get_node_children(class_ref);
    let Some(class_name_node) = class_ref_children
        .iter()
        .find(|child| child.kind() == "class_name")
        .copied()
    else {
        eprintln!(
            "Warning: class_ref node is missing class_name child. Node: {:?}",
            class_ref
        );
        generic_exit_statements(
            "COMMON (no struct)",
            "get_class_and_method_name_from_class_method_call",
        );
        return None;
    };

    let Some(class_name) = get_string_at_byte_range(content, class_name_node.byte_range()) else {
        eprintln!(
            "Warning: failed to read class name from class_name node {:?}",
            class_name_node
        );
        generic_exit_statements(
            "COMMON (no struct)",
            "get_class_and_method_name_from_class_method_call",
        );
        return None;
    };

    let Some(method_name) = get_string_at_byte_range(content, method_name_node.byte_range()) else {
        eprintln!(
            "Warning: failed to read method name from method_name node {:?}",
            method_name_node
        );
        generic_exit_statements(
            "COMMON (no struct)",
            "get_class_and_method_name_from_class_method_call",
        );
        return None;
    };
    Some((class_name, method_name))
}

fn normalize_dynamic_call_atom(raw: String) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].replace("\"\"", "\"")
    } else {
        trimmed.to_string()
    }
}

fn method_arg_ranges(node: Node) -> Vec<Range> {
    get_node_children(node)
        .into_iter()
        .filter(|child| child.kind() == "method_arg")
        .map(|child| child.range())
        .collect()
}

/// Extracts `(class_or_receiver, method_name)` from `$METHOD(...)` / `$CLASSMETHOD(...)`.
///
/// In tree-sitter-objectscript UDL, dynamic method functions are surfaced as
/// `dollar_method` with `method_arg` children instead of the older `class_name` / `method_name`
/// child layout. We support that updated shape first, then fall back to older layouts to remain
/// compatible with earlier grammar versions.
fn get_class_and_method_name_from_dynamic_method_call(
    node: Node,
    content: &str,
) -> Option<(String, String)> {
    match node.kind() {
        "dollar_method" | "dollar_classmethod" => {}
        _ => return None,
    }

    let children = get_node_children(node);
    let method_args: Vec<Node> = children
        .iter()
        .copied()
        .filter(|child| child.kind() == "method_arg")
        .collect();
    if method_args.len() >= 2 {
        let class_or_receiver = get_string_at_byte_range(content, method_args[0].byte_range())
            .map(normalize_dynamic_call_atom)?;
        let method_name = get_string_at_byte_range(content, method_args[1].byte_range())
            .map(normalize_dynamic_call_atom)?;
        return Some((class_or_receiver, method_name));
    }

    if let (Some(class_name_node), Some(method_name_node)) = (
        children
            .iter()
            .find(|child| child.kind() == "class_name")
            .copied(),
        children
            .iter()
            .find(|child| child.kind() == "method_name")
            .copied(),
    ) {
        let class_name = get_string_at_byte_range(content, class_name_node.byte_range())
            .map(normalize_dynamic_call_atom)?;
        let method_name = get_string_at_byte_range(content, method_name_node.byte_range())
            .map(normalize_dynamic_call_atom)?;
        return Some((class_name, method_name));
    }

    let class_like_nodes: Vec<Node> = children
        .iter()
        .copied()
        .filter(|child| child.kind() == "class_name")
        .collect();
    if class_like_nodes.len() >= 2 {
        let class_name = get_string_at_byte_range(content, class_like_nodes[0].byte_range())
            .map(normalize_dynamic_call_atom)?;
        let method_name = get_string_at_byte_range(content, class_like_nodes[1].byte_range())
            .map(normalize_dynamic_call_atom)?;
        return Some((class_name, method_name));
    }

    None
}

/// Walks an expression subtree and collects all `class_method_call` occurrences.
///
/// Returns:
/// - `bool`: `true` if any collected method name is `%New` (case-insensitive), indicating oref creation.
/// - `Vec<(String, String)>`: `(class_name, method_name)` for each class method call found.
pub fn find_class_method_calls_in_expression(
    node: Node,
    content: &str,
) -> (bool, Vec<(String, String)>) {
    fn walk(node: Node, content: &str, found_new: &mut bool, calls: &mut Vec<(String, String)>) {
        match node.kind() {
            "class_method_call" => {
                if let Some((class_name, method_name)) =
                    get_class_and_method_name_from_class_method_call(node, content)
                {
                    if method_name.eq_ignore_ascii_case("%new") {
                        *found_new = true;
                    }
                    calls.push((class_name, method_name));
                } else {
                    eprintln!(
                        "Warning: failed to parse class/method names from class_method_call node {:?}",
                        node
                    );
                }
            }
            "dollar_method" | "dollar_classmethod" => {
                if let Some((class_name, method_name)) =
                    get_class_and_method_name_from_dynamic_method_call(node, content)
                {
                    if method_name.eq_ignore_ascii_case("%new") {
                        *found_new = true;
                    }
                    calls.push((class_name, method_name));
                } else {
                    eprintln!(
                        "Warning: failed to parse class/method names from dynamic method call node {:?}",
                        node
                    );
                }
            }
            _ => {}
        }

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            walk(child, content, found_new, calls);
        }
    }

    let mut found_new = false;
    let mut calls = Vec::new();
    walk(node, content, &mut found_new, &mut calls);

    (found_new, calls)
}

/// Scans a method definition and returns all *unresolved* method call sites.
///
/// Currently collects:
/// - `class_method_call` nodes (e.g. `##class(Pkg.Class).Method(...)`)
/// - simple relative-dot method calls (`..Method(...)`) as calls on `current_class`
/// - `$CLASSMETHOD(...)`
/// - `$METHOD(...)` (best-effort; receiver/method are dynamic expressions)
///
/// Each result includes the callee class/method name plus the source range of the call node and
/// ranges for each argument expression. Resolution to symbols happens later.
pub fn build_method_calls(
    current_class: &str,
    method_definition_node: Node,
    content: &str,
) -> Vec<UnresolvedCallSite> {
    fn walk(node: Node, current_class: &str, content: &str, out: &mut Vec<UnresolvedCallSite>) {
        match node.kind() {
            "class_method_call" => {
                let call_range = node.range();
                let Some((class_ref_name, callee_method)) =
                    get_class_and_method_name_from_class_method_call(node, content)
                else {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        walk(child, current_class, content, out);
                    }
                    return;
                };
                let arg_ranges: Vec<Range> = get_node_children(node)
                    .into_iter()
                    .find(|n| n.kind() == "method_args")
                    .map(method_arg_ranges)
                    .unwrap_or_else(Vec::new);

                out.push(UnresolvedCallSite {
                    callee_class: class_ref_name,
                    callee_method,
                    call_range,
                    arg_ranges,
                });
            }
            "relative_dot_method" => {
                // Keep the prior behavior: only record simple `..Method(...)` calls.
                let Some(parent) = node.parent() else {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        walk(child, current_class, content, out);
                    }
                    return;
                };
                if parent.kind() != "instance_method_call" {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        walk(child, current_class, content, out);
                    }
                    return;
                }
                if get_node_children(parent).len() != 1 {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        walk(child, current_class, content, out);
                    }
                    return;
                }

                let call_range = node.range();
                let Some(oref_method) = node.named_child(0) else {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        walk(child, current_class, content, out);
                    }
                    return;
                };
                let Some(method_name_node) = oref_method.named_child(0) else {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        walk(child, current_class, content, out);
                    }
                    return;
                };
                let Some(callee_method) =
                    get_string_at_byte_range(content, method_name_node.byte_range())
                else {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        walk(child, current_class, content, out);
                    }
                    return;
                };
                let arg_ranges: Vec<Range> = oref_method
                    .named_child(1)
                    .map(method_arg_ranges)
                    .unwrap_or_else(Vec::new);

                out.push(UnresolvedCallSite {
                    callee_class: current_class.to_string(),
                    callee_method,
                    call_range,
                    arg_ranges,
                });
            }
            "dollar_classmethod" | "dollar_method" => {
                if let Some((callee_class, callee_method)) =
                    get_class_and_method_name_from_dynamic_method_call(node, content)
                {
                    out.push(UnresolvedCallSite {
                        callee_class,
                        callee_method,
                        call_range: node.range(),
                        arg_ranges: method_arg_ranges(node),
                    });
                }
            }
            _ => {}
        }

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            walk(child, current_class, content, out);
        }
    }

    let mut out = Vec::new();
    walk(method_definition_node, current_class, content, &mut out);
    out
}

/// Parses a `method_keywords` node and extracts semantic flags for a method.
///
/// Returns a tuple of:
/// - optional ProcedureBlock override (`Option<bool>`)
/// - optional Language override (`Option<Language>`)
/// - optional CodeMode (defaults to `Code`)
/// - `is_public` (defaults to `true` unless `Private` is present)
/// - list of declared public variables (from PublicList)
pub fn handle_method_keywords(
    node: Node,
    content: &str,
) -> Option<(
    Option<bool>,
    Option<Language>,
    Option<CodeMode>,
    bool,
    Vec<String>,
)> {
    let mut is_procedure_block: Option<bool> = None;
    let mut is_public = true;
    let mut public_variables = Vec::new();
    let method_keywords_children = get_node_children(node.clone());
    let procedure_block = get_keyword("method_keyword", "procedure");
    let private_keyword = get_keyword("method_keyword", "private");
    let public_var_list = get_keyword("method_keyword", "public_list");
    let objectscript_language_keyword = get_keyword("method_keyword", "language");
    let external_language_keyword = "method_keyword_language".to_string();
    // regular codemode (core)
    let codemode_keyword = get_keyword("method_keyword", "codemode");
    // expression code mode (expression method)
    let expression_codemode_keyword = "method_keyword_codemode_expression".to_string();
    let call_codemode_keyword = "call_method_keyword".to_string();
    let mut codemode: Option<CodeMode> = None;
    let mut language: Option<Language> = None;
    // each node here is a class_keyword
    for node in method_keywords_children.iter() {
        let Some(keyword) = node.named_child(0) else {
            eprintln!(
                "Warning: Expected method_keyword: {:?} to have a child at index 0, got None",
                node
            );
            generic_skipping_statements("handle_method_keywords", "Node", "Node");
            continue;
        };
        if keyword.kind() == procedure_block {
            if is_procedure_block.is_some() {
                eprintln!("Error: procedure block has already been set, cannot specify the same keyword twice.");
                generic_skipping_statements("handle_method_keywords", "Node", "Node");
                continue;
            }
            if keyword.named_child_count() == 0 {
                is_procedure_block = Some(true);
            } else {
                let Some(rhs) = keyword.named_child(0) else {
                    eprintln!(
                        "Warning: failed to get rhs (index 0) of keyword node {:?}",
                        keyword
                    );
                    generic_skipping_statements("handle_method_keywords", "Node", "Node");
                    continue;
                };
                let Some(keyword_rhs) = get_string_at_byte_range(content, rhs.byte_range()) else {
                    eprintln!(
                        "Warning: failed to string content from content: {:?} of rhs of keyword",
                        content
                    );
                    generic_skipping_statements("handle_method_keywords", "Node", "Node");
                    continue;
                };
                match keyword_rhs.as_str() {
                    "0" => {
                        is_procedure_block = Some(false);
                    }
                    "1" => {
                        is_procedure_block = Some(true);
                    }
                    _ => {
                        eprintln!(
                            "Error: Can only set ProcedureBlock keyword to 0 or 1, not {:?}",
                            keyword_rhs.as_str()
                        );
                        continue;
                    }
                }
            }
        } else if keyword.kind() == call_codemode_keyword {
            if codemode.is_some() {
                eprintln!("Error: CodeMode is already set, cannot specify the same keyword twice.");
                generic_skipping_statements("handle_method_keywords", "Node", "Node");
                continue;
            }
            codemode = Some(CodeMode::Call);
        } else if keyword.kind() == expression_codemode_keyword {
            if codemode.is_some() {
                eprintln!("Error: CodeMode is already set, cannot specify the same keyword twice.");
                generic_skipping_statements("handle_method_keywords", "Node", "Node");
                continue;
            }
            codemode = Some(CodeMode::Expression);
        } else if keyword.kind() == codemode_keyword {
            if codemode.is_some() {
                eprintln!("Error: CodeMode is already set, cannot specify the same keyword twice.");
                generic_skipping_statements("handle_method_keywords", "Node", "Node");
                continue;
            }
            if let Some(rhs) = keyword.named_child(0) {
                if let Some(text) = content.get(rhs.byte_range()) {
                    if text.eq_ignore_ascii_case("code") {
                        codemode = Some(CodeMode::Code);
                    } else if text.eq_ignore_ascii_case("objectgenerator") {
                        codemode = Some(CodeMode::ObjectGenerator);
                    } else {
                        eprintln!("Warning: For a method, the only acceptable keyword values are code and objectgenerator, not {:?}", text);
                        generic_skipping_statements("handle_method_keywords", "Node", "Node");
                        continue;
                    }
                } else {
                    eprintln!(
                        "Warning: failed to get string text from keyword value node.. {:?}",
                        rhs
                    );
                    generic_skipping_statements("handle_method_keywords", "Node", "Node");
                    continue;
                }
            } else {
                eprintln!(
                    "Warning: failed to get named child at index 0 for codemode keyword {:?}",
                    keyword
                );
                generic_skipping_statements("handle_method_keywords", "Node", "Node");
                continue;
            }
        } else if keyword.kind() == external_language_keyword {
            if language.is_some() {
                eprintln!("Error: Language is already set, cannot specify the same keyword twice.");
                generic_skipping_statements("handle_method_keywords", "Node", "Node");
                continue;
            }
            if let Some(value_node) = keyword.named_child(0) {
                if let Some(text) = content.get(value_node.byte_range()) {
                    if text.eq_ignore_ascii_case("tsql") {
                        language = Some(Language::TSql);
                    } else if text.eq_ignore_ascii_case("python") {
                        language = Some(Language::Python);
                    } else if text.eq_ignore_ascii_case("ispl") {
                        language = Some(Language::ISpl);
                    } else {
                        eprintln!("For a method, the only acceptable keyword values for the Language keyword are tsql, python, objectscript, or ispl, not {:?}", text);
                        generic_skipping_statements("handle_method_keywords", "Node", "Node");
                        continue;
                    }
                }
            }
        } else if keyword.kind() == objectscript_language_keyword {
            if language.is_some() {
                eprintln!("Error: Language is already set, cannot specify the same keyword twice.");
                generic_skipping_statements("handle_method_keywords", "Node", "Node");
                continue;
            }
            language = Some(Language::Objectscript);
        } else if keyword.kind() == private_keyword {
            is_public = false;
        } else if keyword.kind() == public_var_list {
            let children = get_node_children(keyword.clone());
            for node in children {
                if let Some(text) = content.get(node.byte_range()) {
                    public_variables.push(text.to_string());
                } else {
                    eprintln!("Error: failed to get string text from content {:?} for keyword child: {:?}", content, node);
                    generic_skipping_statements("handle_method_keywords", "Node", "Node");
                    continue;
                }
            }
        }
    }
    if codemode.is_none() {
        codemode = Some(CodeMode::Code);
    }
    Some((
        is_procedure_block,
        language,
        codemode,
        is_public,
        public_variables,
    ))
}

pub fn generic_exit_statements(struct_name: &str, function_name: &str) {
    eprintln!(
        "Aborting function early. Leaving {:?} function: {:?}",
        struct_name, function_name
    );
    eprintln!("------------------------");
    eprintln!();
}

pub fn generic_skipping_statements(function_name: &str, struct_name: &str, struct_type: &str) {
    eprintln!(
        "Skipping applying the logic from {function_name} to {struct_type} named {struct_name}"
    );
    eprintln!("------------------------");
    eprintln!();
}

/// Resolve a list of `UnresolvedCallSite`s into concrete `MethodCallSite`s.
///
/// Uses `classes_map` to map callee class names to `ClassId`, then uses `idx.effective_public_methods`
/// to resolve the callee method to a `PublicMethodRef` (if known and public).
///
/// Any call that cannot be resolved remains with `callee_symbol = None`. The returned call sites
/// retain the original `call_range` and `arg_ranges` for later navigation/highlighting.
pub fn build_method_calls_from_unresolved(
    classes_map: HashMap<String, ClassId>,
    idx: OverrideIndex,
    unresolved_call_site: Vec<UnresolvedCallSite>,
    method_name: String,
) -> Vec<MethodCallSite> {
    let new_sites: Vec<MethodCallSite> = unresolved_call_site
        .into_iter()
        .map(|call| {
            let callee_symbol = classes_map
                .get(&call.callee_class)
                .copied()
                .and_then(|callee_class_id| idx.effective_public_methods.get(&callee_class_id))
                .and_then(|tbl| tbl.get(&call.callee_method).copied());

            MethodCallSite {
                caller_method: method_name.clone(),
                callee_class: call.callee_class,
                callee_method: call.callee_method,
                callee_symbol,
                call_range: call.call_range,
                arg_ranges: call.arg_ranges,
            }
        })
        .collect();
    new_sites
}

pub fn collect_error_nodes<'tree>(root: Node<'tree>) -> Vec<Node<'tree>> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    visit_errors(root, &mut cursor, &mut out);
    out
}

pub fn xml_objectscript_implementation_ranges(root: Node, content: &str) -> Vec<Range> {
    let language = LANGUAGE_XML.into();
    let Some(query) = Query::new(&language, XML_OBJECTSCRIPT_INJECTIONS_QUERY).ok() else {
        return Vec::new();
    };
    let capture_names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut ranges = Vec::new();
    let mut matches = cursor.matches(&query, root, content.as_bytes());

    while let Some(query_match) = matches.next() {
        for capture in query_match.captures {
            let Some(name) = capture_names.get(capture.index as usize) else {
                continue;
            };
            if *name != "injection.content" {
                continue;
            }
            push_non_empty_xml_content_range(capture.node, content, &mut ranges);
        }
    }

    ranges.sort_by_key(|range| (range.start_byte, range.end_byte));
    ranges.dedup_by_key(|range| (range.start_byte, range.end_byte));
    ranges
}

fn push_non_empty_xml_content_range(node: Node, content: &str, out: &mut Vec<Range>) {
    let Some(text) = get_string_at_byte_range(content, node.byte_range()) else {
        return;
    };
    if !text.trim().is_empty() {
        out.push(node.range());
    }
}

fn visit_errors<'tree>(
    node: Node<'tree>,
    cursor: &mut TreeCursor<'tree>,
    out: &mut Vec<Node<'tree>>,
) {
    if !node.has_error() && !node.is_error() && !node.is_missing() {
        return;
    }

    if node.is_error() || node.is_missing() {
        out.push(node);
    }

    if cursor.goto_first_child() {
        loop {
            let child = cursor.node();
            visit_errors(child, cursor, out);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
    }
}

// // TODO
// fn refactor_routine_spacing() {

// }

// // TODO
// fn refactor_class_spacing() {

// }

// // TODO
// pub fn refactor_spacing(content, root:Node, language: tree_sitter::Language, query_str: &str) -> Option<String> {

// }

fn refactor_old_if_else_statement_argumentless(
    content: &str,
    root: Node,
    language: tree_sitter::Language,
    query_str: &str,
) -> Option<String> {
    let old_match = get_if_else_statements(root, language, content, query_str)?;
    let open_brace_at = old_match.if_statement.keyword_old_range.end;
    // this has to have at least one statement, otherwise it wouldn't have matched as argumentless
    let last_statement_end = old_match.else_statement.statement_ranges.last()?.end;
    let newline = detect_newline(content);
    let base_indent = line_indent_before(content, open_brace_at);
    let statement_indent = format!("{base_indent}   ");
    let if_statements =
        normalized_statement_lines(content, old_match.if_statement.statement_ranges.as_slice())?;
    let else_statements = normalized_statement_lines(
        content,
        old_match.else_statement.statement_ranges.as_slice(),
    )?;
    let if_indent = line_indent_before(content, old_match.if_statement.keyword_old_range.start);
    let mut replacement = String::from(" $TEST {");
    replacement.push_str(newline);
    replacement.push_str(
        indent_statement_lines(if_statements.as_slice(), statement_indent.as_str(), newline)
            .as_str(),
    );
    replacement.push_str(newline);
    replacement.push_str(base_indent.as_str());
    replacement.push('}');
    replacement.push_str(newline);
    replacement.push_str(if_indent.as_str());
    replacement.push_str(" else");
    replacement.push_str(" {");
    replacement.push_str(newline);
    replacement.push_str(
        indent_statement_lines(
            else_statements.as_slice(),
            statement_indent.as_str(),
            newline,
        )
        .as_str(),
    );
    replacement.push_str(newline);
    replacement.push_str(base_indent.as_str());
    replacement.push('}');

    let mut updated = content.to_string();
    updated.replace_range(open_brace_at..last_statement_end, replacement.as_str());
    Some(updated)
}

fn remove_useless_if(content: &str, old_match: OldStatement) -> Option<String> {
    let end = old_match.command_end_byte;
    let start = old_match.keyword_old_range.start;
    let mut updated = content.to_string();
    updated.replace_range(start..end, "");
    Some(updated)
}
fn refactor_old_statement_argumentless(
    content: &str,
    file_type: FileType,
    query_str: &str,
    statement_type: StatementType,
) -> Option<String> {
    let tree;
    let language: tree_sitter::Language;
    if file_type == FileType::Routine {
        tree = parse_routine_tree(content)?;
        language = LANGUAGE_OBJECTSCRIPT_ROUTINE.into();
    } else {
        language = LANGUAGE_OBJECTSCRIPT_UDL.into();
        tree = parse_cls_tree(content)?;
    }
    let root = tree.root_node();
    let old_match;
    if statement_type == StatementType::For {
        old_match = get_for_statement(root, language, content, query_str)?;
    } else if statement_type == StatementType::If {
        old_match = get_conditional_statement(root, language, content, query_str)?;
    } else if statement_type == StatementType::Conditionals {
        return refactor_old_if_else_statement_argumentless(content, root, language, query_str);
    } else if statement_type == StatementType::Else {
        return else_refactor(content, root, language, query_str);
    } else {
        return None;
    }

    let open_brace_at;
    if statement_type == StatementType::If {
        open_brace_at = old_match.keyword_old_range.end + " $TEST {".as_bytes().len();
    } else {
        open_brace_at = old_match.keyword_old_range.end;
    }
    // this has to have at least one statement, otherwise it wouldn't have matched as argumentless
    let last_statement_end = old_match.statement_ranges.last()?.end;
    let newline = detect_newline(content);
    let base_indent = line_indent_before(content, open_brace_at);
    let statement_indent = format!("{base_indent}   ");
    let statements = normalized_statement_lines(content, old_match.statement_ranges.as_slice())?;
    let mut replacement;
    if statement_type == StatementType::If {
        replacement = String::from(" $TEST {");
    } else {
        replacement = String::from(" {");
    }
    replacement.push_str(newline);
    replacement.push_str(
        indent_statement_lines(statements.as_slice(), statement_indent.as_str(), newline).as_str(),
    );
    replacement.push_str(newline);
    replacement.push_str(base_indent.as_str());
    replacement.push('}');

    let mut updated = content.to_string();
    updated.replace_range(
        old_match.keyword_old_range.end..last_statement_end,
        replacement.as_str(),
    );
    Some(updated)
}

/// NOTE: This should only ever be called after if/else pairs are refactored.
fn else_refactor(
    content: &str,
    root: Node,
    language: tree_sitter::Language,
    query_str: &str,
) -> Option<String> {
    let old_match = get_else_statement(root, language, content, query_str)?;
    let keyword_start_at = old_match.keyword_old_range.start;
    let open_brace_at = keyword_start_at + "if $TEST = 0".as_bytes().len();
    // this has to have at least one statement, otherwise it wouldn't have matched as argumentless
    let last_statement_end = old_match.statement_ranges.last()?.end;
    let newline = detect_newline(content);
    let base_indent = line_indent_before(content, open_brace_at);
    let statement_indent = format!("{base_indent}   ");
    let statements = normalized_statement_lines(content, old_match.statement_ranges.as_slice())?;

    let mut replacement = String::from("if $TEST = 0 {");
    replacement.push_str(newline);
    replacement.push_str(
        indent_statement_lines(statements.as_slice(), statement_indent.as_str(), newline).as_str(),
    );
    replacement.push_str(newline);
    replacement.push_str(base_indent.as_str());
    replacement.push('}');

    let mut updated = content.to_string();
    updated.replace_range(keyword_start_at..last_statement_end, replacement.as_str());
    Some(updated)
}

fn refactor_old_if_else_statement_argumentful(
    content: &str,
    root: Node,
    language: tree_sitter::Language,
    query_str: &str,
) -> Option<String> {
    let old_match = get_if_else_statements(root, language, content, query_str)?;
    let open_brace_at = old_match
        .if_statement
        .last_expression_end_byte
        .unwrap_or(old_match.if_statement.keyword_old_range.end);
    let last_statement_end;
    if old_match.else_statement.statement_ranges.is_empty() {
        last_statement_end = open_brace_at;
    } else {
        last_statement_end = old_match.else_statement.statement_ranges.last()?.end;
    }
    let newline = detect_newline(content);
    let base_indent = line_indent_before(content, open_brace_at);
    let statement_indent = format!("{base_indent}   ");
    let if_statements =
        normalized_statement_lines(content, old_match.if_statement.statement_ranges.as_slice())?;
    let else_statements = normalized_statement_lines(
        content,
        old_match.else_statement.statement_ranges.as_slice(),
    )?;
    let if_indent = line_indent_before(content, old_match.if_statement.keyword_old_range.start);

    let mut replacement = String::from(" {");
    replacement.push_str(newline);
    replacement.push_str(
        indent_statement_lines(if_statements.as_slice(), statement_indent.as_str(), newline)
            .as_str(),
    );
    replacement.push_str(newline);
    replacement.push_str(base_indent.as_str());
    replacement.push('}');
    replacement.push_str(newline);
    replacement.push_str(if_indent.as_str());
    replacement.push_str(" else");
    replacement.push_str(" {");
    replacement.push_str(newline);
    replacement.push_str(
        indent_statement_lines(
            else_statements.as_slice(),
            statement_indent.as_str(),
            newline,
        )
        .as_str(),
    );
    replacement.push_str(newline);
    replacement.push_str(base_indent.as_str());
    replacement.push('}');

    let mut updated = content.to_string();
    updated.replace_range(open_brace_at..last_statement_end, replacement.as_str());
    Some(updated)
}

fn refactor_old_statement_argumentful(
    content: &str,
    file_type: FileType,
    query_str: &str,
    statement_type: StatementType,
) -> Option<String> {
    let tree;
    let language: tree_sitter::Language;
    if file_type == FileType::Routine {
        tree = parse_routine_tree(content)?;
        language = LANGUAGE_OBJECTSCRIPT_ROUTINE.into();
    } else {
        language = LANGUAGE_OBJECTSCRIPT_UDL.into();
        tree = parse_cls_tree(content)?;
    }
    let root = tree.root_node();
    let old_match;
    if statement_type == StatementType::For {
        old_match = get_for_statement(root, language, content, query_str)?;
    } else if statement_type == StatementType::If {
        old_match = get_conditional_statement(root, language, content, query_str)?;
        if old_match.statement_ranges.len() == 0 {
            // this is a useless if statement, we can remove it
            return remove_useless_if(content, old_match);
        }
    } else if statement_type == StatementType::Conditionals {
        return refactor_old_if_else_statement_argumentful(content, root, language, query_str);
    } else {
        return None;
    }
    let last_statement_end;
    let open_brace_at = old_match
        .last_expression_end_byte
        .unwrap_or(old_match.keyword_old_range.end);
    if old_match.statement_ranges.is_empty() {
        last_statement_end = open_brace_at;
    } else {
        last_statement_end = old_match.statement_ranges.last()?.end;
    }

    let newline = detect_newline(content);
    let base_indent = line_indent_before(content, open_brace_at);
    let statement_indent = format!("{base_indent}   ");
    let statements = normalized_statement_lines(content, old_match.statement_ranges.as_slice())?;

    let mut replacement = String::from(" {");
    replacement.push_str(newline);
    replacement.push_str(
        indent_statement_lines(statements.as_slice(), statement_indent.as_str(), newline).as_str(),
    );
    replacement.push_str(newline);
    replacement.push_str(base_indent.as_str());
    replacement.push('}');

    let mut updated = content.to_string();
    updated.replace_range(open_brace_at..last_statement_end, replacement.as_str());
    Some(updated)
}

fn refactor_old_if_statements(content: &str, file_type: FileType) -> String {
    let mut current = content.to_string();
    // first refactor if-else argumentful (if has a condition) pairs
    let query_str = r#"(source_file
  (statement (command_if (keyword_old_if_refactor)) @command_if)
  .
  (statement (command_else))
)"#;
    while let Some(next) = refactor_old_statement_argumentful(
        current.as_str(),
        file_type.clone(),
        query_str,
        StatementType::Conditionals,
    ) {
        if next == current {
            break;
        }
        current = next;
    }
    let query_str = "(command_if (keyword_old_if_refactor)) @command_if";
    while let Some(next) = refactor_old_statement_argumentful(
        current.as_str(),
        file_type.clone(),
        query_str,
        StatementType::If,
    ) {
        if next == current {
            break;
        }
        current = next;
    }
    // refactor if-else argumentless (if has no condition) pairs
    let query_str = r#"(source_file
  (statement (command_if (keyword_old_if)) @command_if)
  .
  (statement (command_else))
)"#;
    while let Some(next) = refactor_old_statement_argumentless(
        current.as_str(),
        file_type.clone(),
        query_str,
        StatementType::Conditionals,
    ) {
        if next == current {
            break;
        }
        current = next;
    }
    let query_str = "(command_if (keyword_old_if)) @command_if";
    while let Some(next) = refactor_old_statement_argumentless(
        current.as_str(),
        file_type.clone(),
        query_str,
        StatementType::If,
    ) {
        if next == current {
            break;
        }
        current = next;
    }

    let query_str = "(command_else (keyword_oldelse)) @command_else";
    while let Some(next) = refactor_old_statement_argumentless(
        current.as_str(),
        file_type.clone(),
        query_str,
        StatementType::Else,
    ) {
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn refactor_old_for_statements(content: &str, file_type: FileType) -> String {
    let mut current = content.to_string();
    let query_str = "(command_for (keyword_old_for_params)) @command_for";
    while let Some(next) = refactor_old_statement_argumentful(
        current.as_str(),
        file_type.clone(),
        query_str,
        StatementType::For,
    ) {
        if next == current {
            break;
        }
        current = next;
    }
    let query_str = "(command_for (keyword_old_for_no_params)) @command_for";
    while let Some(next) = refactor_old_statement_argumentless(
        current.as_str(),
        file_type.clone(),
        query_str,
        StatementType::For,
    ) {
        if next == current {
            break;
        }
        current = next;
    }
    current
}

pub fn refactor_for_statements(content: &str, file_type: FileType) -> String {
    let updated_content_blocks = refactor_old_for_statements(content, file_type.clone());
    let updated_content_clean = remove_unreached_code(
        updated_content_blocks.as_str(),
        file_type,
        "(command_for (keyword_for_infinite) @keyword)",
    );
    updated_content_clean
}

pub fn refactor_conditionals(content: &str, file_type: FileType) -> String {
    let updated_content_if_refactored = remove_unreached_code(
        content,
        file_type.clone(),
        "(command_if (old_if_remove) @keyword)",
    );
    let updated_content_else_refactored = remove_unreached_code(
        updated_content_if_refactored.as_str(),
        file_type.clone(),
        "(command_else (old_else_remove) @keyword)",
    );
    let updated_final =
        refactor_old_if_statements(updated_content_else_refactored.as_str(), file_type.clone());
    updated_final
}

pub fn detect_newline(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

pub fn parse_routine_tree(content: &str) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&LANGUAGE_OBJECTSCRIPT_ROUTINE.into())
        .ok()?;
    parser.parse(content, None)
}

pub fn parse_cls_tree(content: &str) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&LANGUAGE_OBJECTSCRIPT_UDL.into())
        .ok()?;
    parser.parse(content, None)
}

fn remove_unreached_code(content: &str, file_type: FileType, query_str: &str) -> String {
    let mut updated_string = content.to_string();
    let tree;
    let language: tree_sitter::Language;
    if file_type == FileType::Routine {
        tree = parse_routine_tree(content);
        language = LANGUAGE_OBJECTSCRIPT_ROUTINE.into();
    } else {
        language = LANGUAGE_OBJECTSCRIPT_UDL.into();
        tree = parse_cls_tree(content);
    }
    let Some(tree) = tree else {
        eprintln!("Error: Failed to parse tree");
        return updated_string;
    };
    let root = tree.root_node();

    let Some(query) = Query::new(&language, query_str).ok() else {
        eprintln!("Error: failed to create query for {:?}", query_str);
        return updated_string;
    };
    let mut cursor = QueryCursor::new();

    let mut iter = cursor.matches(&query, root, content.as_bytes());
    let mut nodes = Vec::new();
    while let Some(m) = iter.next() {
        nodes.push(m.captures[0].node);
    }
    nodes.sort_by_key(|node| std::cmp::Reverse(node.start_byte()));

    for node in nodes {
        if node.kind() != "old_if_remove"
            && node.kind() != "keyword_for_infinite"
            && node.kind() != "old_else_remove"
        {
            eprintln!(
                "Expected node to be marked for removal, but instead it was {:?}",
                node.kind()
            );
            continue;
        }
        updated_string.replace_range(node.byte_range(), "");
    }
    updated_string
}

fn get_for_statement(
    root: Node,
    language: tree_sitter::Language,
    content: &str,
    query_str: &str,
) -> Option<OldStatement> {
    let query = Query::new(&language, query_str).ok()?;
    let mut cursor = QueryCursor::new();

    let mut iter = cursor.matches(&query, root, content.as_bytes());
    let mut nodes = Vec::new();
    while let Some(m) = iter.next() {
        nodes.push(m.captures[0].node);
    }

    nodes.sort_by_key(|node| {
        let start = node.start_byte();
        let end = node.end_byte();
        (end - start, start)
    });

    for node in nodes {
        let command_if_end_byte = node.end_byte();
        let if_statement_children = get_node_children(node);
        let mut expression_end_byte = None;
        let mut keyword_range = None;
        let mut statement_ranges = Vec::new();
        for child in if_statement_children {
            match child.kind() {
                "for_parameter" => {
                    expression_end_byte = Some(child.end_byte());
                }
                "statement" => {
                    let range = std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    };
                    statement_ranges.push(range);
                }
                "keyword_old_for_params" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                "keyword_old_for_no_params" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                _ => {
                    continue;
                }
            }
        }
        let Some(keyword_range) = keyword_range else {
            eprintln!("Error: failed to find range for if statement keyword");
            continue;
        };

        return Some(OldStatement {
            last_expression_end_byte: expression_end_byte,
            statement_ranges,
            keyword_old_range: keyword_range,
            command_end_byte: command_if_end_byte,
        });
    }

    None
}

fn get_if_else_statements(
    root: Node,
    language: tree_sitter::Language,
    content: &str,
    query_str: &str,
) -> Option<IfAndElse> {
    let query = Query::new(&language, query_str).ok()?;
    let mut cursor = QueryCursor::new();

    let mut iter = cursor.matches(&query, root, content.as_bytes());
    let mut nodes = Vec::new();
    while let Some(m) = iter.next() {
        nodes.push(m.captures[0].node);
    }

    nodes.sort_by_key(|node| {
        let start = node.start_byte();
        let end = node.end_byte();
        (end - start, start)
    });

    for node in nodes {
        let Some(statement_node) = node.parent() else {
            eprintln!(
                "Error: Expected statement node, Failed to find parent node for command_if node"
            );
            continue;
        };
        let Some(else_statement_node) = statement_node.next_named_sibling() else {
            eprintln!("Error: Expected else statement node, Failed to find next named sibling for if statement node");
            continue;
        };
        let Some(else_node) = else_statement_node.named_child(0) else {
            eprintln!(
                "Error: Expected else node, Failed to find named child for else statement node"
            );
            continue;
        };
        if else_node.kind() != "command_else" {
            eprintln!(
                "Expected node to be command_else, but found {:?}",
                else_node.kind()
            );
            continue;
        }
        let command_else_end_byte = else_node.end_byte();
        let else_statement_children = get_node_children(else_node);
        let command_if_end_byte = node.end_byte();
        let if_statement_children = get_node_children(node);
        let mut expression_end_byte = None;
        let mut keyword_range = None;
        let mut statement_ranges = Vec::new();
        for child in if_statement_children {
            match child.kind() {
                "expression" => {
                    expression_end_byte = Some(child.end_byte());
                }
                "statement" => {
                    let range = std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    };
                    statement_ranges.push(range);
                }
                "keyword_old_if_refactor" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                "keyword_old_if" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                _ => {
                    continue;
                }
            }
        }

        let Some(keyword_range) = keyword_range else {
            eprintln!("Error: failed to find range for if statement keyword");
            continue;
        };

        let if_statement = OldStatement {
            last_expression_end_byte: expression_end_byte,
            statement_ranges,
            keyword_old_range: keyword_range,
            command_end_byte: command_if_end_byte,
        };

        let mut else_statement_ranges = Vec::new();
        let mut else_keyword_range = None;

        for child in else_statement_children {
            match child.kind() {
                "statement" => {
                    let range = std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    };
                    else_statement_ranges.push(range);
                }
                "keyword_oldelse" => {
                    else_keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                _ => {
                    continue;
                }
            }
        }
        let Some(else_keyword_range) = else_keyword_range else {
            eprintln!("Error: failed to find range for else statement keyword");
            continue;
        };

        let else_statement = OldStatement {
            last_expression_end_byte: None,
            statement_ranges: else_statement_ranges,
            keyword_old_range: else_keyword_range,
            command_end_byte: command_else_end_byte,
        };

        return Some(IfAndElse {
            if_statement,
            else_statement,
        });
    }

    None
}

fn get_else_statement(
    root: Node,
    language: tree_sitter::Language,
    content: &str,
    query_str: &str,
) -> Option<OldStatement> {
    let query = Query::new(&language, query_str).ok()?;
    let mut cursor = QueryCursor::new();

    let mut iter = cursor.matches(&query, root, content.as_bytes());
    let mut nodes = Vec::new();
    while let Some(m) = iter.next() {
        nodes.push(m.captures[0].node);
    }

    nodes.sort_by_key(|node| {
        let start = node.start_byte();
        let end = node.end_byte();
        (end - start, start)
    });

    for node in nodes {
        let mut else_statement_ranges = Vec::new();
        let mut else_keyword_range = None;
        let command_else_end_byte = node.end_byte();
        let children = get_node_children(node);

        for child in children {
            match child.kind() {
                "statement" => {
                    let range = std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    };
                    else_statement_ranges.push(range);
                }
                "keyword_oldelse" => {
                    else_keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                _ => {
                    continue;
                }
            }
        }
        let Some(else_keyword_range) = else_keyword_range else {
            eprintln!("Error: failed to find range for else statement keyword");
            continue;
        };
        return Some(OldStatement {
            last_expression_end_byte: None,
            statement_ranges: else_statement_ranges,
            keyword_old_range: else_keyword_range,
            command_end_byte: command_else_end_byte,
        });
    }
    None
}

fn get_conditional_statement(
    root: Node,
    language: tree_sitter::Language,
    content: &str,
    query_str: &str,
) -> Option<OldStatement> {
    eprintln!(
        "Content {:?}, root {:?}, query_str {:?}",
        content, root, query_str
    );
    let query = Query::new(&language, query_str).ok()?;
    let mut cursor = QueryCursor::new();

    let mut iter = cursor.matches(&query, root, content.as_bytes());
    let mut nodes = Vec::new();
    while let Some(m) = iter.next() {
        nodes.push(m.captures[0].node);
    }

    nodes.sort_by_key(|node| {
        let start = node.start_byte();
        let end = node.end_byte();
        (end - start, start)
    });

    eprintln!("NODES: {:?}", nodes);

    for node in nodes {
        let command_if_end_byte = node.end_byte();
        let if_statement_children = get_node_children(node);
        let mut expression_end_byte = None;
        let mut keyword_range = None;
        let mut statement_ranges = Vec::new();
        for child in if_statement_children {
            eprintln!("Child: {:?}", child.kind());
            match child.kind() {
                "expression" => {
                    expression_end_byte = Some(child.end_byte());
                }
                "bracket" => {
                    expression_end_byte = Some(child.end_byte());
                }
                "statement" => {
                    let range = std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    };
                    statement_ranges.push(range);
                }
                "keyword_old_if_refactor" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                "keyword_old_if" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                "keyword_if" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                "keyword_while" => {
                    keyword_range = Some(std::ops::Range {
                        start: child.start_byte(),
                        end: child.end_byte(),
                    });
                }
                _ => {
                    continue;
                }
            }
        }
        let Some(keyword_range) = keyword_range else {
            eprintln!("Error: failed to find end byte for if statement keyword");
            continue;
        };

        return Some(OldStatement {
            last_expression_end_byte: expression_end_byte,
            statement_ranges,
            keyword_old_range: keyword_range,
            command_end_byte: command_if_end_byte,
        });
    }

    None
}

pub fn normalized_statement_lines(
    content: &str,
    statement_ranges: &[std::ops::Range<usize>],
) -> Option<Vec<String>> {
    let mut statements = Vec::new();
    for range in statement_ranges {
        let statement = get_string_at_byte_range(content, range.clone())?;
        let trimmed = statement.trim();
        if !trimmed.is_empty() {
            statements.push(trimmed.to_string());
        }
    }
    Some(statements)
}

fn indent_statement_lines(statements: &[String], indent: &str, newline: &str) -> String {
    statements
        .iter()
        .map(|statement| indent_statement(statement.as_str(), indent, newline))
        .collect::<Vec<_>>()
        .join(newline)
}

fn indent_statement(statement: &str, indent: &str, newline: &str) -> String {
    let lines = statement.split(newline).collect::<Vec<_>>();
    let nested_base_indent = lines
        .iter()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_whitespace_len(line))
        .min()
        .unwrap_or(0);

    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let normalized = if index == 0 || nested_base_indent == 0 {
                *line
            } else {
                line.get(nested_base_indent..).unwrap_or("")
            };
            format!("{indent}{normalized}")
        })
        .collect::<Vec<_>>()
        .join(newline)
}

fn leading_whitespace_len(line: &str) -> usize {
    line.char_indices()
        .find(|(_, ch)| !ch.is_whitespace())
        .map(|(index, _)| index)
        .unwrap_or(line.len())
}

pub fn line_indent_before(content: &str, byte_index: usize) -> String {
    let line_start = content
        .get(..byte_index)
        .and_then(|prefix| prefix.rfind('\n').map(|index| index + 1))
        .unwrap_or(0);
    let line_prefix = content.get(line_start..byte_index).unwrap_or("");
    let indent_end = line_prefix
        .char_indices()
        .find(|(_, ch)| !ch.is_whitespace())
        .map(|(index, _)| index)
        .unwrap_or(line_prefix.len());
    line_prefix[..indent_end].to_string()
}

pub fn line_end_inclusive(content: &str, byte_index: usize) -> usize {
    let tail = content.get(byte_index..).unwrap_or("");
    tail.find('\n')
        .map(|offset| byte_index + offset + 1)
        .unwrap_or(content.len())
}

#[cfg(test)]
mod tests {
    use super::{clear_string_at_byte_range, xml_objectscript_implementation_ranges};
    use tree_sitter::Parser;
    use tree_sitter_xml::LANGUAGE_XML;

    #[test]
    fn clear_singular_dot() {
        let mut text = String::from(". . w hi");
        clear_string_at_byte_range(&mut text, 0, 1).expect("range should be valid");
        assert_eq!(text, " . w hi");
    }

    #[test]
    fn clear_string_at_byte_range_removes_requested_bytes() {
        let mut text = String::from("abcdef");
        clear_string_at_byte_range(&mut text, 1, 4).expect("range should be valid");
        assert_eq!(text, "aef");
    }

    #[test]
    fn clear_string_at_byte_range_allows_empty_ranges() {
        let mut text = String::from("abcdef");
        clear_string_at_byte_range(&mut text, 3, 3).expect("empty range should be valid");
        assert_eq!(text, "abcdef");
    }

    #[test]
    fn clear_string_at_byte_range_rejects_non_boundary_bytes() {
        let mut text = String::from("aéz");
        let err = clear_string_at_byte_range(&mut text, 1, 2)
            .expect_err("range should fail on UTF-8 boundary check");
        assert!(err.contains("UTF-8 character boundary"));
        assert_eq!(text, "aéz");
    }

    #[test]
    fn xml_objectscript_implementation_ranges_extracts_cdata_body() {
        let content = r#"<Class>
<Method name="Test">
<Implementation><![CDATA[
set x = 1
if  {
]]></Implementation>
</Method>
</Class>"#;

        let mut parser = Parser::new();
        parser
            .set_language(&LANGUAGE_XML.into())
            .expect("failed to load xml grammar");
        let tree = parser.parse(content, None).expect("expected xml tree");

        let ranges = xml_objectscript_implementation_ranges(tree.root_node(), content);
        assert_eq!(ranges.len(), 1);

        let extracted = content
            .get(ranges[0].start_byte..ranges[0].end_byte)
            .expect("range should map into source");
        assert!(extracted.contains("set x = 1"));
        assert!(extracted.contains("if  {"));
        assert!(!extracted.contains("<Implementation>"));
        assert!(!extracted.contains("<![CDATA["));
    }

    #[test]
    fn xml_objectscript_implementation_ranges_extracts_chardata_body() {
        let content = r#"<Class>
<Method name="Test">
<Implementation>
set x = 1
</Implementation>
</Method>
</Class>"#;

        let mut parser = Parser::new();
        parser
            .set_language(&LANGUAGE_XML.into())
            .expect("failed to load xml grammar");
        let tree = parser.parse(content, None).expect("expected xml tree");

        let ranges = xml_objectscript_implementation_ranges(tree.root_node(), content);
        assert_eq!(ranges.len(), 1);

        let extracted = content
            .get(ranges[0].start_byte..ranges[0].end_byte)
            .expect("range should map into source");
        assert!(extracted.contains("set x = 1"));
        assert!(!extracted.contains("<Implementation>"));
    }
}
