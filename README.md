# ObjectScript LSP

Language Server Protocol implementation for InterSystems ObjectScript using `tower-lsp` + `tree-sitter`.

Goal: provide editor-independent ObjectScript semantics (VS Code, Zed, Neovim, etc.) without requiring a server connection.

## Current Features

- Workspace indexing for `.cls` (with `.mac` / `.inc` parsing scaffolded)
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
- `tree-sitter-objectscript = 1.3.6`

## Roadmap

- Diagnostics / references publication
- LSP contract tests for `objectscript/dependencies`
- More lifecycle/incremental edit coverage
- Expanded semantic support (properties/parameters/queries/triggers/storage)
- Formatting support
