use crate::common::{
    get_node_children, get_string_at_byte_range, is_routine_boundary_node,
    is_routine_subroutine_header, routine_statement_item, successful_exit,
    top_level_routine_statements,
};
use crate::parse_structures::{
    PrivateProcedureId, PrivateSubroutineId, Procedure, PublicProcedureId, PublicSubroutineId,
    OldDottedDoMatch, Routine, Subroutine,
};
use crate::procedure::initial_build_procedure;
use crate::subroutine::initial_build_subroutine;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Language, Node, Parser, Point, Query, QueryCursor, Range, StreamingIterator};
use tree_sitter_objectscript_routine::LANGUAGE_OBJECTSCRIPT_ROUTINE;

fn make_range(start_point: Point, end_point: Point, start_byte: usize, end_byte: usize) -> Range {
    Range {
        start_byte,
        end_byte,
        start_point,
        end_point,
    }
}

fn subroutine_range(statements: &[Node], index: usize, root: Node) -> Range {
    let start_statement = statements[index];
    let Some(start_node) = routine_statement_item(start_statement) else {
        return make_range(
            start_statement.start_position(),
            start_statement.end_position(),
            start_statement.start_byte(),
            start_statement.end_byte(),
        );
    };
    let end_boundary = statements
        .iter()
        .skip(index + 1)
        .copied()
        .find(|statement| {
            routine_statement_item(*statement)
                .map(is_routine_boundary_node)
                .unwrap_or(false)
        });

    match end_boundary {
        Some(next_statement) => {
            let next_start = routine_statement_item(next_statement).unwrap_or(next_statement);
            make_range(
                start_node.start_position(),
                next_start.start_position(),
                start_node.start_byte(),
                next_start.start_byte(),
            )
        }
        None => make_range(
            start_node.start_position(),
            root.end_position(),
            start_node.start_byte(),
            root.end_byte(),
        ),
    }
}

impl Routine {
    pub fn new(name: String) -> Self {
        Self {
            name,
            macros: Vec::new(),
            private_procedures: HashMap::new(),
            public_procedures: HashMap::new(),
            private_subroutines: HashMap::new(),
            public_subroutines: HashMap::new(),
            method_calls: Vec::new(),
            active: true,
        }
    }

    pub fn clear(&mut self, routine_name: String, active: bool) {
        self.name = routine_name;
        self.macros.clear();
        self.private_procedures.clear();
        self.public_procedures.clear();
        self.private_subroutines.clear();
        self.public_subroutines.clear();
        self.method_calls.clear();
        self.active = active;
    }

    pub fn initial_build(
        &mut self,
        node: Node,
        content: &str,
    ) -> (Vec<(Procedure, Range)>, Vec<(Subroutine, Range)>) {
        let mut procedures = Vec::new();
        let mut subroutines = Vec::new();
        let statements = top_level_routine_statements(node);

        for (index, statement) in statements.iter().copied().enumerate() {
            let Some(item) = routine_statement_item(statement) else {
                continue;
            };

            match item.kind() {
                "procedure" => {
                    if let Some((procedure, range)) = initial_build_procedure(item, content) {
                        procedures.push((procedure, range));
                    }
                }
                "tag_statement" | "tag_with_params" => {
                    let range = subroutine_range(&statements, index, node);
                    if let Some((subroutine, range)) =
                        initial_build_subroutine(item, range, content)
                    {
                        subroutines.push((subroutine, range));
                    }
                }
                _ => {}
            }
        }

        successful_exit("Routine", "initial_build");
        (procedures, subroutines)
    }

    pub fn get_public_procedure_id(&self, procedure_name: &str) -> Option<&PublicProcedureId> {
        self.public_procedures.get(procedure_name)
    }

    pub fn get_private_procedure_id(&self, procedure_name: &str) -> Option<&PrivateProcedureId> {
        self.private_procedures.get(procedure_name)
    }

    pub fn get_public_subroutine_id(&self, subroutine_name: &str) -> Option<&PublicSubroutineId> {
        self.public_subroutines.get(subroutine_name)
    }

    pub fn get_private_subroutine_id(&self, subroutine_name: &str) -> Option<&PrivateSubroutineId> {
        self.private_subroutines.get(subroutine_name)
    }
}

pub fn subroutine_body_nodes(node: Node, subroutine_range: Range) -> Vec<Node> {
    let statements = top_level_routine_statements(node);
    let Some(start_index) = statements.iter().position(|statement| {
        routine_statement_item(*statement)
            .map(|item| {
                is_routine_subroutine_header(item)
                    && item.start_byte() == subroutine_range.start_byte
            })
            .unwrap_or(false)
    }) else {
        return Vec::new();
    };

    let mut body_nodes = Vec::new();
    for statement in statements.iter().skip(start_index).copied() {
        if !body_nodes.is_empty()
            && routine_statement_item(statement)
                .map(is_routine_boundary_node)
                .unwrap_or(false)
        {
            break;
        }
        body_nodes.push(statement);
    }
    body_nodes
}

/// Extracts the inner statement text from a `dotted_statement`.
///
/// This intentionally ignores the leading dot prefix because lifted subroutine
/// bodies should be built from the statement contents themselves. We slice from
/// the first statement start to the end of the physical line so same-line
/// commands like `w ... d target` stay intact without swallowing following
/// top-level members.
pub fn lifted_statement_text_from_dotted_statement(
    dotted_statement: Node,
    content: &str,
) -> Option<String> {
    if dotted_statement.kind() != "dotted_statement" {
        return None;
    }

    let first_statement = get_node_children(dotted_statement)
        .into_iter()
        .find(|child| child.kind() == "statement")?;
    let start = first_statement.start_byte();
    let tail = content.get(start..)?;
    let end = tail
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(content.len());
    let statement_text = get_string_at_byte_range(content, start..end)?;
    Some(statement_text.trim_end_matches('\r').to_string())
}

fn dotted_statement_depth(dotted_statement: Node) -> usize {
    get_node_children(dotted_statement)
        .into_iter()
        .filter(|child| child.kind() == "dot")
        .count()
}

fn containing_dotted_statement_depth(node: Node) -> usize {
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "dotted_statement" {
            return dotted_statement_depth(parent);
        }
        current = parent.parent();
    }
    0
}

fn detect_newline(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn line_start(content: &str, byte_index: usize) -> usize {
    content
        .get(..byte_index)
        .and_then(|head| head.rfind('\n').map(|idx| idx + 1))
        .unwrap_or(0)
}

fn line_end_inclusive(content: &str, byte_index: usize) -> usize {
    let tail = content.get(byte_index..).unwrap_or("");
    tail.find('\n')
        .map(|offset| byte_index + offset + 1)
        .unwrap_or(content.len())
}

fn extend_past_blank_lines(content: &str, mut byte_index: usize) -> usize {
    loop {
        if byte_index >= content.len() {
            return content.len();
        }

        let next_end = line_end_inclusive(content, byte_index);
        let line = content
            .get(byte_index..next_end)
            .unwrap_or("")
            .trim_end_matches('\n')
            .trim_end_matches('\r');
        if line.trim().is_empty() {
            byte_index = next_end;
            continue;
        }
        return byte_index;
    }
}

fn dotted_line_parts(line: &str) -> Option<(&str, usize, &str)> {
    if line.trim().is_empty() {
        return None;
    }

    let mut indent_end = 0usize;
    for (idx, ch) in line.char_indices() {
        if ch == ' ' || ch == '\t' {
            indent_end = idx + ch.len_utf8();
            continue;
        }
        break;
    }

    let indent = &line[..indent_end];
    let mut cursor = indent_end;
    let mut dot_count = 0usize;

    loop {
        let tail = line.get(cursor..)?;
        if tail.is_empty() {
            break;
        }
        let Some(ch) = tail.chars().next() else {
            break;
        };
        match ch {
            '.' => {
                dot_count += 1;
                cursor += ch.len_utf8();
            }
            ' ' | '\t' => {
                cursor += ch.len_utf8();
            }
            _ => break,
        }
    }

    if dot_count == 0 {
        return None;
    }

    Some((indent, dot_count, line.get(cursor..)?.trim_start()))
}

fn normalized_lifted_line(line: &str, body_depth: usize) -> Option<String> {
    let (indent, dot_count, rest) = dotted_line_parts(line)?;
    if dot_count < body_depth {
        return None;
    }

    let mut normalized = String::new();
    normalized.push_str(indent);
    for _ in 0..(dot_count - body_depth) {
        normalized.push_str(". ");
    }
    if !rest.is_empty() {
        normalized.push_str(rest);
    }
    Some(normalized)
}

fn collect_dotted_block_lines(
    content: &str,
    start_byte: usize,
    body_depth: usize,
) -> Option<(Vec<std::ops::Range<usize>>, Vec<String>)> {
    let mut cursor = line_end_inclusive(content, start_byte);
    let mut line_ranges = Vec::new();
    let mut lifted_lines = Vec::new();

    while cursor < content.len() {
        let next_end = line_end_inclusive(content, cursor);
        let line = content
            .get(cursor..next_end)
            .unwrap_or("")
            .trim_end_matches('\n')
            .trim_end_matches('\r');

        if line.trim().is_empty() {
            if line_ranges.is_empty() {
                break;
            }
            cursor = next_end;
            continue;
        }

        let Some((_indent, dot_count, _rest)) = dotted_line_parts(line) else {
            break;
        };
        if dot_count < body_depth {
            break;
        }

        let Some(normalized) = normalized_lifted_line(line, body_depth) else {
            break;
        };
        line_ranges.push(cursor..next_end);
        lifted_lines.push(normalized);
        cursor = next_end;
    }

    if line_ranges.is_empty() {
        return None;
    }

    if let Some(last_range) = line_ranges.last_mut() {
        last_range.end = extend_past_blank_lines(content, last_range.end);
    }

    Some((line_ranges, lifted_lines))
}

fn leading_indent_at_byte(content: &str, byte_index: usize) -> String {
    let start = line_start(content, byte_index);
    let line_segment = content.get(start..byte_index).unwrap_or("");
    let mut end = 0usize;
    for (idx, ch) in line_segment.char_indices() {
        if ch != ' ' && ch != '\t' {
            break;
        }
        end = idx + ch.len_utf8();
    }
    line_segment[..end].to_string()
}

fn split_statement_prefix(command_do: Node, content: &str) -> String {
    let mut current = Some(command_do);
    while let Some(node) = current {
        if node.kind() == "dotted_statement" {
            let Some(statement) = get_node_children(node)
                .into_iter()
                .find(|child| child.kind() == "statement")
            else {
                break;
            };
            if let Some(prefix) = get_string_at_byte_range(
                content,
                std::ops::Range {
                    start: node.start_byte(),
                    end: statement.start_byte(),
                },
            ) {
                return prefix;
            }
            break;
        }
        current = node.parent();
    }
    leading_indent_at_byte(content, command_do.start_byte())
}

fn is_command_keyword(token: &str) -> bool {
    matches!(
        token,
        "b"
            | "break"
            | "c"
            | "close"
            | "d"
            | "do"
            | "e"
            | "else"
            | "f"
            | "for"
            | "g"
            | "goto"
            | "h"
            | "halt"
            | "hang"
            | "i"
            | "if"
            | "j"
            | "job"
            | "k"
            | "kill"
            | "l"
            | "lock"
            | "m"
            | "merge"
            | "n"
            | "new"
            | "o"
            | "open"
            | "q"
            | "quit"
            | "r"
            | "read"
            | "s"
            | "set"
            | "tcommit"
            | "throw"
            | "trollback"
            | "tstart"
            | "u"
            | "use"
            | "v"
            | "view"
            | "w"
            | "while"
            | "write"
            | "x"
            | "xecute"
            | "zbreak"
            | "zhelp"
            | "zkill"
            | "zprint"
            | "zsync"
            | "zwrite"
    )
}

fn routine_member_name_from_line(line: &str) -> Option<String> {
    if line.is_empty() || line.starts_with(' ') || line.starts_with('\t') {
        return None;
    }

    let token = line.split_whitespace().next()?;
    if token.eq_ignore_ascii_case("ROUTINE") {
        return None;
    }

    let name_end = token
        .find(|c: char| c == '(' || c == '[' || c == '{')
        .unwrap_or(token.len());
    let name = &token[..name_end];
    let first = name.chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '%' || first == '$') {
        return None;
    }
    if is_command_keyword(&name.to_ascii_lowercase()) {
        return None;
    }

    Some(name.to_string())
}

fn routine_members(_root: Node, content: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut member_starts = Vec::new();
    let mut line_start = 0usize;

    for segment in content.split_inclusive('\n') {
        let line = segment.trim_end_matches('\n').trim_end_matches('\r');
        if let Some(name) = routine_member_name_from_line(line) {
            member_starts.push((line_start, name));
        }
        line_start += segment.len();
    }

    let mut members = Vec::new();
    for (index, (start, name)) in member_starts.iter().enumerate() {
        let end = member_starts
            .get(index + 1)
            .map(|(next_start, _)| *next_start)
            .unwrap_or(content.len());
        members.push((*start..end, name.clone()));
    }

    members
}

fn enclosing_member_for_command_do(
    root: Node,
    command_start: usize,
    _command_end: usize,
    content: &str,
) -> Option<(std::ops::Range<usize>, String)> {
    routine_members(root, content)
        .into_iter()
        .take_while(|(range, _)| range.start <= command_start)
        .last()
}

fn next_generated_subroutine_name(root: Node, content: &str, base_name: &str) -> String {
    let existing = routine_members(root, content)
        .into_iter()
        .map(|(_, name)| name)
        .collect::<HashSet<_>>();
    let base = format!("{base_name}Subroutine");
    if !existing.contains(&base) {
        return base;
    }
    let mut suffix = 1usize;
    loop {
        let candidate = format!("{base_name}Subroutine{suffix}");
        if !existing.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn find_generated_insert_at(
    root: Node,
    content: &str,
    enclosing_member_range: &std::ops::Range<usize>,
    enclosing_member_name: &str,
) -> (usize, bool) {
    let base_prefix = format!("{enclosing_member_name}Subroutine");
    let mut insert_at = enclosing_member_range.end;
    let mut after_generated_sibling = false;
    for (range, name) in routine_members(root, content) {
        if range.start >= enclosing_member_range.end && name.starts_with(base_prefix.as_str()) {
            insert_at = range.end;
            after_generated_sibling = true;
        }
    }
    (insert_at, after_generated_sibling)
}

fn build_generated_subroutine_text(
    content: &str,
    insert_at: usize,
    after_generated_sibling: bool,
    generated_name: &str,
    lifted_statement_lines: &[String],
    newline: &str,
) -> String {
    let mut generated = String::new();
    let before_insert = content.get(..insert_at).unwrap_or("");
    let after_insert = content.get(insert_at..).unwrap_or("");
    let double_newline = format!("{newline}{newline}");
    if insert_at > 0 {
        if after_generated_sibling && before_insert.ends_with(double_newline.as_str()) {
            generated.push_str(newline);
        } else if !before_insert.ends_with(double_newline.as_str()) {
            if before_insert.ends_with(newline) {
                generated.push_str(newline);
            } else {
                generated.push_str(newline);
                generated.push_str(newline);
            }
        }
    }

    generated.push_str(generated_name);
    generated.push_str(newline);
    for line in lifted_statement_lines {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        generated.push(' ');
        generated.push_str(trimmed);
        generated.push_str(newline);
    }
    if after_insert.is_empty() || !after_insert.starts_with(newline) {
        generated.push_str(newline);
    }
    generated
}

fn build_command_do_replacement(
    old_do_match: &OldDottedDoMatch,
    generated_name: &str,
    content: &str,
    newline: &str,
) -> Option<String> {
    let mut replacement = format!(" {}", generated_name);
    replacement.push_str(newline);

    if let Some(do_statement_after_range) = old_do_match.do_statement_after_range.clone() {
        let do_statement_after = get_string_at_byte_range(content, do_statement_after_range)?;
        replacement.push_str(old_do_match.split_statement_prefix.as_str());
        replacement.push_str(do_statement_after.trim_start());
        replacement.push_str(newline);
    }

    Some(replacement)
}

fn parse_routine_tree(content: &str) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&LANGUAGE_OBJECTSCRIPT_ROUTINE.into())
        .ok()?;
    parser.parse(content, None)
}

/*
#[derive(Clone, Debug)]
pub struct OldDottedDoMatch {
    pub command_do_range: std::ops::Range<usize>,
    pub keyword_do_old_range: std::ops::Range<usize>,
    pub do_statement_after_range: Option<std::ops::Range<usize>>,
    pub dotted_statement_ranges: Vec<std::ops::Range<usize>>,
    pub enclosing_member_range: std::ops::Range<usize>,
    pub enclosing_member_name: String,
}

#[derive(Clone, Debug)]
pub struct GeneratedRoutineBlock {
    pub name: String,
    pub text: String,
    pub insert_at: usize,
}

#[derive(Clone, Debug)]
pub struct RefactorStep {
    pub replace_range: std::ops::Range<usize>,
    pub replacement: String,
    pub generated_block: GeneratedRoutineBlock,
}
    */

/// Given a Node, finds the smallest old-style dotted `Do` command within it.
pub fn get_command_do(
    root: Node,
    language: Language,
    content: &str,
) -> Option<OldDottedDoMatch> {
    let query = Query::new(
        &language,
        "(command_do (keyword_do_old) (do_statement_after)?) @do_command",
    )
    .ok()?;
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
    for first_node in nodes {
        let command_do_range = first_node.byte_range();
        let Some(keyword_node) = first_node.named_child(0) else {
            continue;
        };
        let mut keyword_do_old_range = Some(keyword_node.byte_range());
        let mut do_statement_after_range = None;
        let children = get_node_children(first_node);
        let body_depth = containing_dotted_statement_depth(first_node) + 1;
        for node in children {
            match node.kind() {
                "keyword_do_old" => {
                    keyword_do_old_range = Some(node.byte_range());
                }
                "do_statement_after" => {
                    do_statement_after_range = Some(node.byte_range());
                }
                _ => {}
            }
        }
        let Some((dotted_statement_ranges, lifted_statement_lines)) =
            collect_dotted_block_lines(content, first_node.start_byte(), body_depth)
        else {
            continue;
        };
        if dotted_statement_ranges.is_empty() {
            continue;
        }
        let Some(body_end) = dotted_statement_ranges.last().map(|range| range.end) else {
            continue;
        };
        let Some((enclosing_member_range, enclosing_member_name)) =
            enclosing_member_for_command_do(root, first_node.start_byte(), body_end, content)
        else {
            continue;
        };
        return Some(OldDottedDoMatch {
            command_do_range,
            keyword_do_old_range: keyword_do_old_range?,
            do_statement_after_range,
            dotted_statement_ranges,
            lifted_statement_lines,
            split_statement_prefix: split_statement_prefix(first_node, content),
            enclosing_member_range,
            enclosing_member_name,
        });
    }
    None
}

fn refactor_old_dotted_do_once(content: &str) -> Option<String> {
    let tree = parse_routine_tree(content)?;
    let root = tree.root_node();
    let language = LANGUAGE_OBJECTSCRIPT_ROUTINE.into();
    let old_do_match = get_command_do(root, language, content)?;
    let generated_name =
        next_generated_subroutine_name(root, content, old_do_match.enclosing_member_name.as_str());
    let (insert_at, after_generated_sibling) = find_generated_insert_at(
        root,
        content,
        &old_do_match.enclosing_member_range,
        old_do_match.enclosing_member_name.as_str(),
    );
    let newline = detect_newline(content);
    let generated_text = build_generated_subroutine_text(
        content,
        insert_at,
        after_generated_sibling,
        generated_name.as_str(),
        old_do_match.lifted_statement_lines.as_slice(),
        newline,
    );
    let replacement =
        build_command_do_replacement(&old_do_match, generated_name.as_str(), content, newline)?;
    let replacement_range =
        old_do_match.keyword_do_old_range.end..old_do_match.dotted_statement_ranges.last()?.end;
    let replaced_len = replacement_range.end - replacement_range.start;
    let replacement_delta = replacement.len() as isize - replaced_len as isize;

    let mut updated = content.to_string();
    updated.replace_range(replacement_range, replacement.as_str());

    let adjusted_insert_at = (insert_at as isize + replacement_delta) as usize;
    updated.insert_str(adjusted_insert_at, generated_text.as_str());
    Some(updated)
}

pub fn refactor_old_dotted_do_commands(content: &str) -> String {
    let mut current = content.to_string();
    while let Some(next) = refactor_old_dotted_do_once(current.as_str()) {
        if next == current {
            break;
        }
        current = next;
    }
    current
}
