use tree_sitter::{Node};
pub fn diagnostic_message(node: Node, error_text: &str) -> Option<String> {

    if let Some(sibling_node) = node.prev_named_sibling() {
        match sibling_node.kind() {
            "keyword_set" => {
                let Some(_) = node.parent() else {
                    return Some(format!("Syntax Error: Invalid set command {}", error_text));
                };
                return Some(format!("Syntax Error: Expected a variable name, got {}", error_text));
            },
            "set_target" | "set_target_list" => {
                if let Some(next_sib) = sibling_node.next_sibling() {
                    if next_sib.kind() == "=" {
                        return Some(format!("Syntax Error: Expected an expression, {} is not a valid expression.", error_text));
                    }
                };
                return Some(format!("Syntax Error: Expected '=' or another variable name separated with by a comma and contained within parenthesis, got {}", error_text));
            },
            "expression" => {
                return error_based_on_parent_node(node, error_text);

            }
            _ => {
                return None;
            }
        }
    }
    None
}

fn error_based_on_parent_node(node: Node, error_text: &str) -> Option<String> {
    match node.kind() { 
        "set_argument" => {
            return Some(format!("Syntax Error: Unexpected, {} after an expression. Expected a binary operator or end of SET command", error_text));
        },
        _ => {
            return None;
        }
    }
}