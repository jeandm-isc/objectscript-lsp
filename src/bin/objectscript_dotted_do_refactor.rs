use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use tree_sitter::{Node, Parser};
use tree_sitter_objectscript::{LANGUAGE_OBJECTSCRIPT_UDL};
use tree_sitter_objectscript_routine::LANGUAGE_OBJECTSCRIPT_ROUTINE;
use walkdir::WalkDir;

#[derive(Debug)]
struct Rewrite {
    start: usize,
    end: usize,
    replacement: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Check,
    Write,
}

fn main() {
    let (mode, inputs) = match parse_args(env::args().skip(1).collect()) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };

    let files = collect_files(&inputs);
    if files.is_empty() {
        eprintln!("No .cls/.mac/.inc files found in provided paths.");
        return;
    }

    let mut cls_parser = Parser::new();
    if cls_parser
        .set_language(&LANGUAGE_OBJECTSCRIPT_UDL.into())
        .is_err()
    {
        eprintln!("Failed to load ObjectScript class grammar.");
        std::process::exit(2);
    }

    let mut routine_parser = Parser::new();
    if routine_parser
        .set_language(&LANGUAGE_OBJECTSCRIPT_ROUTINE.into())
        .is_err()
    {
        eprintln!("Failed to load ObjectScript routine grammar.");
        std::process::exit(2);
    }

    let mut changed_paths = Vec::new();
    let mut parse_error_paths = Vec::new();

    for path in files {
        let parser = if is_routine_file(path.as_path()) {
            &mut routine_parser
        } else {
            &mut cls_parser
        };

        match process_file(path.as_path(), parser, mode) {
            Ok(changed) => {
                if changed {
                    changed_paths.push(path);
                }
            }
            Err(err) => {
                parse_error_paths.push((path, err));
            }
        }
    }

    if !parse_error_paths.is_empty() {
        eprintln!("Skipped files due to parse/read errors:");
        for (path, err) in &parse_error_paths {
            eprintln!("  {}: {}", path.display(), err);
        }
    }

    match mode {
        Mode::Write => {
            if changed_paths.is_empty() {
                println!("No conditional DO refactors were needed.");
            } else {
                println!("Updated files:");
                for path in &changed_paths {
                    println!("  {}", path.display());
                }
            }
            if !parse_error_paths.is_empty() {
                std::process::exit(1);
            }
        }
        Mode::Check => {
            if changed_paths.is_empty() {
                println!("No conditional DO refactors are needed.");
                if !parse_error_paths.is_empty() {
                    std::process::exit(1);
                }
            } else {
                println!("Files that need conditional DO refactors:");
                for path in &changed_paths {
                    println!("  {}", path.display());
                }
                std::process::exit(1);
            }
        }
    }
}

fn parse_args(args: Vec<String>) -> Result<(Mode, Vec<PathBuf>), String> {
    if args.is_empty() {
        return Err(usage());
    }

    let mut mode = Mode::Check;
    let mut paths = Vec::new();

    for arg in args {
        match arg.as_str() {
            "--write" => mode = Mode::Write,
            "--check" => mode = Mode::Check,
            "--help" | "-h" => return Err(usage()),
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    if paths.is_empty() {
        return Err(usage());
    }

    Ok((mode, paths))
}

fn usage() -> String {
    [
        "Usage:",
        "  cargo run --quiet --bin objectscript_dotted_do_refactor -- [--check|--write] <file-or-dir>...",
        "",
        "Modes:",
        "  --check (default): list files that need conversion and exit 1 if any changes are needed",
        "  --write: apply conversion in-place",
    ]
    .join("\n")
}

fn collect_files(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();

    for input in inputs {
        if input.is_file() {
            if is_supported_file(input.as_path()) {
                out.push(input.clone());
            }
            continue;
        }

        if input.is_dir() {
            for entry in WalkDir::new(input)
                .into_iter()
                .filter_map(|entry| entry.ok())
            {
                let path = entry.path();
                if path.is_file() && is_supported_file(path) {
                    out.push(path.to_path_buf());
                }
            }
        }
    }

    out.sort();
    out.dedup();
    out
}

fn is_supported_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("cls" | "mac" | "inc")
    )
}

fn is_routine_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("mac" | "inc")
    )
}

fn process_file(path: &Path, parser: &mut Parser, mode: Mode) -> Result<bool, String> {
    let source = fs::read_to_string(path).map_err(|err| format!("Failed to read file ({err})"))?;

    let tree = parser
        .parse(source.as_str(), None)
        .ok_or_else(|| "Tree-sitter parser returned no tree".to_string())?;
    let root = tree.root_node();
    if root.has_error() {
        return Err("Tree contains parse errors; conversion skipped".to_string());
    }

    let mut rewrites = collect_rewrites(root, source.as_str());
    if rewrites.is_empty() {
        return Ok(false);
    }

    let updated = apply_rewrites(source.as_str(), &mut rewrites);
    if updated == source {
        return Ok(false);
    }

    if mode == Mode::Write {
        fs::write(path, updated).map_err(|err| format!("Failed to write file ({err})"))?;
    }

    Ok(true)
}

fn collect_rewrites(root: Node<'_>, source: &str) -> Vec<Rewrite> {
    let mut rewrites = Vec::new();
    let mut stack = vec![root];

    while let Some(node) = stack.pop() {
        if matches!(
            node.kind(),
            "command_if" | "command_else" | "command_for" | "command_while"
        ) {
            if let Some(rewrite) = build_rewrite(node, source) {
                rewrites.push(rewrite);
            }
        }

        let mut cursor = node.walk();
        let mut children = node.named_children(&mut cursor).collect::<Vec<_>>();
        children.reverse();
        stack.extend(children);
    }

    rewrites
}

fn build_rewrite(node: Node<'_>, source: &str) -> Option<Rewrite> {
    let node_text = source.get(node.byte_range())?;
    if node_text.contains('{') {
        return None;
    }

    let mut cursor = node.walk();
    let statement_children = node
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "statement")
        .collect::<Vec<_>>();
    if statement_children.len() != 1 {
        return None;
    }

    let wrapped_statement = statement_children[0];
    let command = wrapped_statement.named_child(0)?;
    if command.kind() != "command_do" {
        return None;
    }

    let prefix = build_prefix(node, wrapped_statement, source)?;
    let body_lines = extract_do_body_lines(command, source);
    if body_lines.is_empty() {
        return None;
    }

    let outer_indent = leading_indent(source, node.start_byte());
    let indent_unit = if outer_indent.contains('\t') {
        "\t"
    } else {
        "    "
    };
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    let mut replacement = String::new();
    replacement.push_str(prefix.as_str());
    replacement.push_str(" {");
    replacement.push_str(newline);

    for body_line in body_lines {
        for segment in body_line.lines() {
            let trimmed = segment.trim();
            if trimmed.is_empty() {
                continue;
            }
            replacement.push_str(outer_indent.as_str());
            replacement.push_str(indent_unit);
            replacement.push_str(trimmed);
            replacement.push_str(newline);
        }
    }

    replacement.push_str(outer_indent.as_str());
    replacement.push('}');

    Some(Rewrite {
        start: node.start_byte(),
        end: node.end_byte(),
        replacement,
    })
}

fn build_prefix(node: Node<'_>, wrapped_statement: Node<'_>, source: &str) -> Option<String> {
    if node.kind() == "command_else" {
        return Some("Else".to_string());
    }

    let prefix = source.get(node.start_byte()..wrapped_statement.start_byte())?;
    let trimmed = prefix.trim_end_matches(|ch| ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

fn extract_do_body_lines(command_do: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = command_do.walk();
    for child in command_do.named_children(&mut cursor) {
        if child.kind() != "dotted_statement" {
            continue;
        }
        let mut dotted_cursor = child.walk();
        let statement = child
            .named_children(&mut dotted_cursor)
            .find(|node| node.kind() == "statement");
        if let Some(statement) = statement {
            if let Some(text) = source.get(statement.byte_range()) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
            }
        }
    }

    if out.is_empty() {
        if let Some(text) = source.get(command_do.byte_range()) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }

    out
}

fn leading_indent(source: &str, at_byte: usize) -> String {
    let line_start = source
        .get(..at_byte)
        .and_then(|head| head.rfind('\n').map(|idx| idx + 1))
        .unwrap_or(0);
    let line_segment = source.get(line_start..at_byte).unwrap_or("");
    let mut end = 0;
    for (idx, ch) in line_segment.char_indices() {
        if ch != ' ' && ch != '\t' {
            break;
        }
        end = idx + ch.len_utf8();
    }
    line_segment[..end].to_string()
}

fn apply_rewrites(source: &str, rewrites: &mut [Rewrite]) -> String {
    rewrites.sort_by(|a, b| b.start.cmp(&a.start));

    let mut out = source.to_string();
    let mut last_start = usize::MAX;
    for rewrite in rewrites {
        if rewrite.end > last_start || rewrite.start > rewrite.end || rewrite.end > out.len() {
            continue;
        }
        out.replace_range(rewrite.start..rewrite.end, rewrite.replacement.as_str());
        last_start = rewrite.start;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_and_rewrite(input: &str) -> String {
        let mut parser = Parser::new();
        parser
            .set_language(&LANGUAGE_OBJECTSCRIPT_UDL.into())
            .expect("failed to load cls grammar");
        let tree = parser.parse(input, None).expect("parse failed");
        assert!(!tree.root_node().has_error(), "input parse tree has errors");
        let mut rewrites = collect_rewrites(tree.root_node(), input);
        apply_rewrites(input, rewrites.as_mut_slice())
    }

    #[test]
    fn rewrites_if_dotted_do_to_block() {
        let input = r#"Class Demo.Test
{
    Method M() {
        If x Do
        . Set a=1
    }
}
"#;
        let expected = r#"Class Demo.Test
{
    Method M() {
        If x {
            Set a=1
        }
    }
}
"#;
        assert_eq!(parse_and_rewrite(input), expected);
    }

    #[test]
    fn rewrites_else_and_for_dotted_do_to_blocks() {
        let input = r#"Class Demo.Test
{
    Method M() {
        Else  Do
        . Set b=2
        For i=1:1:10 Do
        . Set s=s+i
    }
}
"#;
        let expected = r#"Class Demo.Test
{
    Method M() {
        Else {
            Set b=2
        }
        For i=1:1:10 {
            Set s=s+i
        }
    }
}
"#;
        assert_eq!(parse_and_rewrite(input), expected);
    }

    #[test]
    fn rewrites_inline_do_to_block() {
        let input = r#"Class Demo.Test
{
    Method M() {
        If x Do ..Foo()
    }
}
"#;
        let expected = r#"Class Demo.Test
{
    Method M() {
        If x {
            Do ..Foo()
        }
    }
}
"#;
        assert_eq!(parse_and_rewrite(input), expected);
    }
}
