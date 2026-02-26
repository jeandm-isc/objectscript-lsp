use crate::common::{
    find_return_type, find_var_type_from_expression, generic_skipping_statements,
    get_node_children, get_string_at_byte_range, start_of_function, successful_exit,
    find_class_method_calls_in_expression
};
use crate::parse_structures::{ReturnType, VarType, Variable};
use tree_sitter::{Node, Range};

/// Build a `Variable` from the RHS expression of a `set` argument.
///
/// This inspects the expression to infer `VarType`s (via `find_var_type_from_expression`) and also
/// returns dependency lists:
/// - `var_refs`: referenced variable names
/// - `class_reference`: the class that this variable is an instance of (only applicable for Orefs)
///
/// Returns a tuple of:
/// `(variable, rhs_range, var_refs, class_reference)`.
pub fn build_variable_from_set_argument_rhs(
    node: Node,
    var_name: String,
    content: &str,
    is_public: bool,
    var_range: Range,
) -> (Variable, Range, Vec<String>, Vec<(String, String)>) {
    start_of_function(
        "Building Variable (No Struct)",
        "build_variable_from_set_argument_rhs",
    );
    let mut var_refs = Vec::new();
    // (class name, method name)  
    let mut method_refs = Vec::new();
    let mut is_oref = false;
    let argument_value = find_var_type_from_expression(node.clone(), content);
    for val in argument_value.clone() {
        if let VarType::VarRef(var_name) = val {
            var_refs.push(var_name);
        }  
        else if let VarType::ClassMethodCall = val { 
            let (is_oref_created, calls) = find_class_method_calls_in_expression(node, content);

            for (class_name, method_name) in calls {
                method_refs.push((class_name, method_name));
            } 

            is_oref = is_oref_created;           
        }
        // else if let VarType::InstanceVariable(property_name) = val {
        //     property_refs.push(property_name);
        // }
    }
    successful_exit(
        "Building Variable (No Struct)",
        "build_variable_from_set_argument_rhs",
    );

    (
        Variable::new(var_name, None, argument_value, is_public, is_oref),
        var_range,
        var_refs,
        method_refs,
    )
}

/// Parse a method argument node into a `Variable`.
///
/// Extracts an optional declared argument type and an optional default value. If the default value
/// is an `expression`, this function also infers `VarType`s and collects dependency lists:
/// - `var_refs`: referenced variable names (GVN/LVN/GLVN)
///
/// Returns a tuple of:
/// `(variable, arg_range, var_refs, property_refs)`.
pub fn build_variable_from_argument(
    node: Node,
    var_name: String,
    content: &str,
    is_public: bool,
    var_name_range: Range,
) -> (Variable, Range, Vec<String>, Vec<(String, String)>) {
    start_of_function(
        "Building Variable (No Struct)",
        "build_variable_from_argument",
    );
    let children = get_node_children(node.clone());
    let mut argument_type = None;
    let mut argument_values = Vec::new();
    // (class name, method name)  
    let mut method_refs = Vec::new();
    let mut is_oref = false;
    let mut var_refs = Vec::new();
    // each node is an argument
    for node in children[1..].iter() {
        if node.kind() == "return_type" {
            // In newer grammar versions, argument type is represented as `return_type` and the
            // typename is the last named child (without the `as` keyword text).
            let type_name_node = node
                .named_child(node.named_child_count().saturating_sub(1))
                .or_else(|| node.named_child(0));
            if let Some(type_name_node) = type_name_node {
                if let Some(typename) =
                    get_string_at_byte_range(content, type_name_node.byte_range())
                {
                    argument_type = find_return_type(typename);
                } else {
                    eprintln!(
                        "Warning: failed to get string for type name node. Node is {:?}",
                        type_name_node
                    );
                    generic_skipping_statements(
                        "build_variable_from_argument",
                        type_name_node.kind(),
                        "Node",
                    );
                    continue;
                }
            } else {
                eprintln!(
                    "Warning: failed to get type name node from argument type node {:?}",
                    node
                );
                generic_skipping_statements("build_variable_from_argument", node.kind(), "Node");
                continue;
            }
        } else if node.kind() == "default_argument_value" {
            let Some(default_value_node_type) = node.named_child(0) else {
                eprintln!("Warning: failed to get default_argument_value child's node");
                continue;
            };

            if default_value_node_type.kind() == "expression" {
                let (is_oref_created, calls) = find_class_method_calls_in_expression(default_value_node_type, content);
                for (class_name, method_name) in calls {
                    method_refs.push((class_name, method_name));
                } 
                argument_values = find_var_type_from_expression(node.clone(), content);
                for val in argument_values.clone() {
                    if let VarType::VarRef(var_name) = val {
                        var_refs.push(var_name);
                    } 
                    
                }
                is_oref = is_oref_created;
            }

            else if default_value_node_type.kind() == "identifier" {
                let Some(default_value_str) = get_string_at_byte_range(content, default_value_node_type.byte_range()) else {
                    continue;
                };
                var_refs.push(default_value_str.clone());
                argument_values.push(VarType::VarRef(default_value_str));
            }

            else if default_value_node_type.kind() == "string_literal" { 
                argument_values.push(VarType::String);
            }

            else if default_value_node_type.kind() == "numeric_literal" { 
                argument_values.push(VarType::Number);
            }
        }
    }
    successful_exit(
        "Building Variable (No Struct)",
        "build_variable_from_argument",
    );
    (
        Variable::new(var_name, argument_type, argument_values, is_public, is_oref),
        var_name_range,
        var_refs,
        method_refs
    )
}

impl Variable {
    /// Construct a `Variable` with an optional declared argument type and inferred expression types.
    ///
    /// `arg_type` is typically set for method arguments, while `var_type` represents the inferred
    /// types/atoms observed in the RHS/default expression.
    pub fn new(
        var_name: String,
        arg_type: Option<ReturnType>,
        var_type: Vec<VarType>,
        is_public: bool,
        is_oref: bool,
    ) -> Self {
        Self {
            name: var_name,
            arg_type,
            var_type,
            is_public,
            is_oref
        }
    }
}
