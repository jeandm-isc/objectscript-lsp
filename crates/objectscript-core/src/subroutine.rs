use crate::common::{
    generic_exit_statements, generic_skipping_statements, get_node_children,
    get_string_at_byte_range, routine_statement_item, start_of_function, successful_exit,
};
use crate::parse_structures::{Subroutine, Variable};
use crate::variable::build_variable_from_set_argument_rhs;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Range};

fn find_variable_like_name(node: Node, content: &str) -> Option<(String, Range)> {
    match node.kind() {
        "lvn"
        | "objectscript_identifier"
        | "objectscript_identifier_special"
        | "system_defined_variable"
        | "macro" => {
            let name = get_string_at_byte_range(content, node.byte_range())?;
            Some((name, node.range()))
        }
        _ => {
            for child in get_node_children(node) {
                if let Some(found) = find_variable_like_name(child, content) {
                    return Some(found);
                }
            }
            None
        }
    }
}

fn collect_tag_parameter_variables(node: Node, content: &str) -> Vec<(String, Range)> {
    let mut variables = Vec::new();
    for child in get_node_children(node) {
        if child.kind() != "tag_parameter" {
            continue;
        }
        if let Some((name, range)) = find_variable_like_name(child, content) {
            variables.push((name, range));
        }
    }
    variables
}

fn get_subroutine_name(node: Node, content: &str) -> Option<String> {
    match node.kind() {
        "tag" => get_string_at_byte_range(content, node.byte_range()),
        "tag_statement" => {
            let tag = get_node_children(node)
                .into_iter()
                .find(|child| child.kind() == "tag")?;
            get_string_at_byte_range(content, tag.byte_range())
        }
        "tag_with_params" => {
            let tag = get_node_children(node)
                .into_iter()
                .find(|child| child.kind() == "tag")?;
            get_string_at_byte_range(content, tag.byte_range())
        }
        _ => None,
    }
}

pub fn initial_build_subroutine(
    node: Node,
    subroutine_range: Range,
    content: &str,
) -> Option<(Subroutine, Range)> {
    start_of_function("Subroutine", "initial_build_subroutine");
    let Some(name) = get_subroutine_name(node, content) else {
        generic_exit_statements("Subroutine", "initial_build_subroutine");
        return None;
    };

    let is_public = match node.kind() {
        "tag_statement" | "tag_with_params" => !get_node_children(node)
            .iter()
            .any(|child| child.kind() == "keyword_private"),
        "tag" => true,
        _ => true,
    };

    successful_exit("Subroutine", "initial_build_subroutine");
    Some((Subroutine::new(name, is_public), subroutine_range))
}

impl Subroutine {
    pub fn new(name: String, is_public: bool) -> Self {
        Self {
            name,
            is_public,
            private_variables: HashMap::new(),
            public_variables: HashMap::new(),
        }
    }

    pub fn build_subroutine_variables_and_ref(
        &self,
        body_nodes: &[Node],
        content: &str,
    ) -> Vec<(Variable, Range, Vec<String>, Vec<(String, String)>)> {
        start_of_function("Subroutine", "build_subroutine_variables_and_ref");
        let mut variables = Vec::new();
        let mut newed_variables = HashSet::new();

        if let Some(header_statement) = body_nodes.first().copied() {
            if let Some(header) = routine_statement_item(header_statement) {
                if header.kind() == "tag_with_params" {
                    if let Some(parameter_list) = get_node_children(header)
                        .into_iter()
                        .find(|child| child.kind() == "parameter_list")
                    {
                        for (name, range) in
                            collect_tag_parameter_variables(parameter_list, content)
                        {
                            variables.push((
                                Variable::new(name, None, Vec::new(), self.is_public, false),
                                range,
                                Vec::new(),
                                Vec::new(),
                            ));
                        }
                    }
                }
            }
        }

        for statement in body_nodes.iter().copied() {
            if statement.kind() != "statement" {
                continue;
            }
            let Some(command) = statement.named_child(0) else {
                generic_skipping_statements(
                    "build_subroutine_variables_and_ref",
                    statement.kind(),
                    "node",
                );
                continue;
            };

            match command.kind() {
                "command_set" => {
                    let Some(set_argument) = command.named_child(1) else {
                        generic_skipping_statements(
                            "build_subroutine_variables_and_ref",
                            command.kind(),
                            "node",
                        );
                        continue;
                    };
                    let Some(variable_name_node) = set_argument.named_child(0) else {
                        generic_skipping_statements(
                            "build_subroutine_variables_and_ref",
                            set_argument.kind(),
                            "node",
                        );
                        continue;
                    };
                    let Some(rhs) = set_argument.named_child(1) else {
                        generic_skipping_statements(
                            "build_subroutine_variables_and_ref",
                            set_argument.kind(),
                            "node",
                        );
                        continue;
                    };
                    let Some(var_name) =
                        get_string_at_byte_range(content, variable_name_node.byte_range())
                    else {
                        generic_skipping_statements(
                            "build_subroutine_variables_and_ref",
                            variable_name_node.kind(),
                            "node",
                        );
                        continue;
                    };

                    let is_public = self.is_public && !newed_variables.contains(&var_name);
                    variables.push(build_variable_from_set_argument_rhs(
                        rhs,
                        var_name,
                        content,
                        is_public,
                        variable_name_node.range(),
                    ));
                }
                "command_new" => {
                    for new_argument in get_node_children(command) {
                        if new_argument.kind() != "command_new_argument" {
                            continue;
                        }
                        for new_item in get_node_children(new_argument) {
                            if new_item.kind() != "command_new_item" {
                                continue;
                            }
                            let Some((name, range)) = find_variable_like_name(new_item, content)
                            else {
                                continue;
                            };
                            newed_variables.insert(name.clone());
                            variables.push((
                                Variable::new(name, None, Vec::new(), false, false),
                                range,
                                Vec::new(),
                                Vec::new(),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        successful_exit("Subroutine", "build_subroutine_variables_and_ref");
        variables
    }
}
