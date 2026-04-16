use crate::common::{
    generic_exit_statements, generic_skipping_statements, get_node_children,
    get_string_at_byte_range, start_of_function, successful_exit,
};
use crate::parse_structures::{Procedure, Variable};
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

fn collect_public_variable_declarations(node: Node, content: &str) -> Vec<String> {
    let mut variables = Vec::new();
    for child in get_node_children(node) {
        if let Some(name) = get_string_at_byte_range(content, child.byte_range()) {
            variables.push(name);
        }
    }
    variables
}

fn get_procedure_name(node: Node, content: &str) -> Option<String> {
    let Some(tag_with_params) = get_node_children(node)
        .into_iter()
        .find(|child| child.kind() == "tag_with_params")
    else {
        return None;
    };

    let Some(tag) = get_node_children(tag_with_params)
        .into_iter()
        .find(|child| child.kind() == "tag")
    else {
        return None;
    };

    get_string_at_byte_range(content, tag.byte_range())
}

pub fn initial_build_procedure(node: Node, content: &str) -> Option<(Procedure, Range)> {
    start_of_function("Procedure", "initial_build_procedure");
    let Some(name) = get_procedure_name(node, content) else {
        generic_exit_statements("Procedure", "initial_build_procedure");
        return None;
    };

    let mut is_public = false;
    let mut public_variables_declared = Vec::new();
    for child in get_node_children(node) {
        match child.kind() {
            "keyword_public" => is_public = true,
            "tag_with_params" => {
                if get_node_children(child)
                    .iter()
                    .any(|grandchild| grandchild.kind() == "keyword_public")
                {
                    is_public = true;
                }
            }
            "procedure_pub_vars" => {
                public_variables_declared
                    .extend(collect_public_variable_declarations(child, content));
            }
            _ => {}
        }
    }

    successful_exit("Procedure", "initial_build_procedure");
    Some((
        Procedure::new(name, is_public, public_variables_declared),
        node.range(),
    ))
}

impl Procedure {
    pub fn new(name: String, is_public: bool, public_variables_declared: Vec<String>) -> Self {
        Self {
            name,
            is_public,
            public_variables_declared,
            private_variables: HashMap::new(),
            public_variables: HashMap::new(),
        }
    }

    pub fn build_procedure_variables_and_ref(
        &self,
        node: Node,
        content: &str,
    ) -> Vec<(Variable, Range, Vec<String>, Vec<(String, String)>)> {
        start_of_function("Procedure", "build_procedure_variables_and_ref");
        let mut variables = Vec::new();
        let mut newed_variables = HashSet::new();

        for child in get_node_children(node) {
            match child.kind() {
                "tag_with_params" => {
                    let Some(parameter_list) = get_node_children(child)
                        .into_iter()
                        .find(|grandchild| grandchild.kind() == "parameter_list")
                    else {
                        continue;
                    };

                    for (name, range) in collect_tag_parameter_variables(parameter_list, content) {
                        let is_public = self.public_variables_declared.contains(&name);
                        variables.push((
                            Variable::new(name, None, Vec::new(), is_public, false),
                            range,
                            Vec::new(),
                            Vec::new(),
                        ));
                    }
                }
                "statement" => {
                    let Some(command) = child.named_child(0) else {
                        generic_skipping_statements(
                            "build_procedure_variables_and_ref",
                            child.kind(),
                            "node",
                        );
                        continue;
                    };

                    match command.kind() {
                        "command_set" => {
                            let Some(set_argument) = command.named_child(1) else {
                                generic_skipping_statements(
                                    "build_procedure_variables_and_ref",
                                    command.kind(),
                                    "node",
                                );
                                continue;
                            };
                            let Some(variable_name_node) = set_argument.named_child(0) else {
                                generic_skipping_statements(
                                    "build_procedure_variables_and_ref",
                                    set_argument.kind(),
                                    "node",
                                );
                                continue;
                            };
                            let Some(rhs) = set_argument.named_child(1) else {
                                generic_skipping_statements(
                                    "build_procedure_variables_and_ref",
                                    set_argument.kind(),
                                    "node",
                                );
                                continue;
                            };
                            let Some(var_name) =
                                get_string_at_byte_range(content, variable_name_node.byte_range())
                            else {
                                generic_skipping_statements(
                                    "build_procedure_variables_and_ref",
                                    variable_name_node.kind(),
                                    "node",
                                );
                                continue;
                            };

                            let is_public = !newed_variables.contains(&var_name)
                                && self.public_variables_declared.contains(&var_name);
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
                                    let Some((name, range)) =
                                        find_variable_like_name(new_item, content)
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
                _ => {}
            }
        }

        successful_exit("Procedure", "build_procedure_variables_and_ref");
        variables
    }
}
