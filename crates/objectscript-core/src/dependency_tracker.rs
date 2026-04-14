use crate::parse_structures::{ClassId, PublicMethodRef};
use tree_sitter::Range;

// stores all the external dependencies for a given ObjectScript class.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassDependencyTracker {
    /// Stores method calls to methods defined outside of given class
    pub method_dependencies: Vec<MethodCallSite>,
    /// Keeps track of external variable dependencies (i.e. public variables not defined in a given scope but still being referenced in that scope)
    pub variable_dependencies: Vec<String>,
    /// Stores classes that are inherited by given class.
    pub class_dependencies: Vec<ClassDependencyRef>,
    /// Stores classes reached by method calls on oref variables (e.g. `obj.Run()`).
    pub oref_dependencies: Vec<ClassDependencyRef>,
    /// Stores SQL-related dependencies extracted from class/method/query/property SQL metadata and embedded SQL.
    pub sql_dependencies: Vec<String>,
}

impl ClassDependencyTracker {
    pub fn new() -> Self {
        Self {
            method_dependencies: Vec::new(),
            variable_dependencies: Vec::new(),
            class_dependencies: Vec::new(),
            oref_dependencies: Vec::new(),
            sql_dependencies: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct ClassDependencyRef {
    pub class_name: String,
    pub class_id: Option<ClassId>,
}

/// Semantic Representation of a Method Call to an External Method (any method defined outside of the given Class)
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MethodCallSite {
    /// Name of the method containing the method call.
    pub caller_method: String,
    /// Name of Class being called (e.g. `"Foo.Bar"`).
    pub callee_class: String,
    /// Name of method being called (e.g. `"Baz"`).
    pub callee_method: String,
    /// Resolved public method reference if known; otherwise `None`.
    pub callee_symbol: Option<PublicMethodRef>,
    /// Range covering the method call.
    pub call_range: Range,
    /// Ranges for each argument expression.
    pub arg_ranges: Vec<Range>,
}
