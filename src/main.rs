use crate::server::BackendWrapper;
use tower_lsp::{LspService, Server};
mod backend_testing;
mod class;
mod common;
mod config;
mod document;
mod global_semantic;
mod local_semantic;
mod lsp;
mod method;
mod override_index;
mod parse_structures;
mod scope_structures;
mod scope_tree;
mod server;
mod test;
mod variable;
mod workspace;
mod dependency_tracker;

#[tokio::main]
async fn main() {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let (service, socket) = LspService::build(|client| BackendWrapper::new(client))
        .custom_method(
            "objectscript/dependencies",
            BackendWrapper::objectscript_dependencies,
        )
        .finish();
    Server::new(stdin, stdout, socket).serve(service).await;
}
