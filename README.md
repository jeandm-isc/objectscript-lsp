# ObjectScript LSP

Language Server Protocol implementation for InterSystems ObjectScript using `tower-lsp` + `tree-sitter`.

Goal: provide editor-independent ObjectScript semantics (VS Code, Zed, Neovim, etc.) without requiring a server connection.

## Current Features

- Workspace indexing for `.cls` and `.inc` (`.mac` currently disabled)
- Go-to-definition for ObjectScript variables with ProcedureBlock-aware private/public resolution
- Go-to-implementation for inherited/overridden methods
- Inheritance modeling and override index build
- Class dependency tracking:
  - class dependencies (`Extends`, `Import`)
  - method-call dependencies (`##class`, `$CLASSMETHOD`, `$METHOD`, dot/self call filtering)
  - variable dependencies (cross-class public variable refs)
  - oref dependencies (method calls through `%New()`-derived object refs)
  - SQL dependencies (query/embedded SQL + SQL Gateway references)
- Custom LSP request: `objectscript/dependencies`

## Architecture Summary

- Two-phase semantic build:
  - initial class/method parse and symbol creation
  - inheritance, variables, method-call/oref extraction, dependency tracker rebuild
- Public symbols are stored in `GlobalSemanticModel`
- Private symbols are tracked per class via `LocalSemanticModel` + `ScopeTree`
- Dependency data is stored per class in `ClassDependencyTracker`

## Workspace Layout

- `objectscript-lsp` (root crate): LSP transport layer (`src/main.rs`, `src/lsp.rs`, `src/server.rs`) and current integration tests.
- `crates/objectscript-core`: shared ObjectScript parsing + semantic engine (workspace model, scope tree, dependency tracker, inheritance/override logic).
- `crates/objectscript-mcp`: MCP server exposing core functionality as MCP tools.

## MCP Tools

Run the MCP server:

```bash
cargo run -p objectscript-mcp
```

Currently implemented tools:
- `get_objectscript_dependencies`
  - Inputs: `uri` (required), `className` / `class_name` (optional), `workspaceRoot` / `workspace_root` (optional), `refresh` (optional)
  - Returns dependency tracker data (`class/method/variable/oref/sql`) for one class or all classes.
- `parse_objectscript_snippet`
  - Inputs: `code` (required), `grammar` (`cls` or `core`, optional), `maxNodes` (optional)
  - Returns grammar-grounded parse summary from `tree-sitter-objectscript`.
- `query_objectscript_tree`
  - Inputs: `query` (required), `code` or `uri` (one required), `grammar` (`cls` or `core`, optional), `maxMatches` (optional), `maxCapturesPerMatch` (optional), `includeCaptureText` (optional)
  - Compiles and runs a tree-sitter query against parsed ObjectScript code and returns structured matches/captures (with byte/point ranges).

For full architecture docs, see:
- [docs/arc42.md](docs/arc42.md)
- [docs/c4.md](docs/c4.md)
- [docs/design-doc.md](docs/design-doc.md)
- [test-plan.md](test-plan.md)

## Custom Request: `objectscript/dependencies`

Registered in `src/main.rs` and handled in `src/server.rs`.

Request params:
- `uri: Url` (required)
- `className: string` (optional)

Behavior:
- If `className` is provided, returns dependencies for that class.
- If omitted, the server tries to infer class from the `uri` document.
- If no class can be inferred, returns all class dependency trackers in the workspace.

Response per class includes:
- `classDependencies`
- `methodDependencies`
- `variableDependencies`
- `orefDependencies`
- `sqlDependencies`

## Build and Test

```bash
cargo build
cargo test
```

Current grammar baseline:
- `tree-sitter-objectscript = 1.7.12`
- - `tree-sitter-objectscript-routine = 1.7.12`

## Roadmap

- Diagnostics / references publication
- LSP contract tests for `objectscript/dependencies`
- More lifecycle/incremental edit coverage
- Expanded semantic support (properties/parameters/queries/triggers/storage)
- Formatting support
