use crate::common::{
   is_routine_boundary_node, routine_statement_item, top_level_routine_statements,
   is_routine_subroutine_header
};
use crate::parse_structures::{
    PrivateProcedureId, PrivateSubroutineId, Procedure, PublicProcedureId,
    PublicSubroutineId, Routine, Subroutine,
};
use crate::procedure::initial_build_procedure;
use crate::subroutine::initial_build_subroutine;

use std::collections::{HashMap};
use tree_sitter::{ Node, Point, Range, };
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
