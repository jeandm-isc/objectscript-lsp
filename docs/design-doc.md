# Design Document - ObjectScript LSP

## Status

**Status**: Active Development  
**Last Updated**: 2026-04-27  
**Authors**: Repository maintainers

---

## Problem Statement

Developers working with InterSystems ObjectScript lack modern IDE features when using editors other than InterSystems Studio. Existing solutions are often tightly coupled to VS Code or require proprietary server connections. There is a need for a standalone Language Server that:

1. Works with any LSP-compatible editor (VS Code, Zed, Neovim, Emacs, etc.)
2. Provides accurate semantic analysis for ObjectScript's unique features (ProcedureBlock scoping, class inheritance)
3. Supports real-time editing with incremental parsing
4. Runs locally without requiring an InterSystems server connection

---

## Goals and Non-Goals

### Goals

| ID | Goal | Rationale |
|----|------|-----------|
| G1 | Provide go-to-definition for variables | Core IDE navigation feature |
| G2 | Track method inheritance and overrides | Essential for understanding class hierarchies |
| G3 | Support incremental document updates | Necessary for responsive editing experience |
| G4 | Work with any LSP-compatible editor | Editor independence is a key differentiator |
| G5 | Handle ObjectScript scoping rules (ProcedureBlock) | Correctness requires language-specific semantics |
| G6 | Expose class-level dependency analysis through LSP | Enable tooling features beyond navigation (impact, graphing, audits) |
| G7 | Expose dotted-DO routine refactors through standard LSP code actions | Make routine modernization available without editor-specific logic |
| G8 | Publish syntax diagnostics for tracked host documents, including injected ObjectScript inside XML `Implementation` blocks | Mixed-language editing should still surface parse errors at the right document positions |

### Non-Goals

| ID | Non-Goal | Rationale |
|----|----------|-----------|
| NG1 | Connect to InterSystems server | Keep the server standalone and offline-capable |
| NG2 | Compile or execute ObjectScript | Focus on static analysis only |
| NG3 | Support all ObjectScript features immediately | Iterative approach; start with methods/variables |
| NG4 | Replace InterSystems Studio entirely | Complement, not compete |

---

## Proposal

### Overview

Build a Rust-based Language Server implementing LSP over stdio, using Tree-sitter for incremental parsing, maintaining semantic models that accurately represent ObjectScript's class/method/variable structure with proper scoping rules, and tracking XML host documents so injected ObjectScript ranges can participate in syntax diagnostics.

### Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                        Editor/IDE                                │
│                     (VS Code, Zed, etc.)                        │
└───────────────────────────┬─────────────────────────────────────┘
                            │ LSP (JSON-RPC over stdio)
┌───────────────────────────▼─────────────────────────────────────┐
│                    ObjectScript LSP Server                       │
│  ┌─────────────┐  ┌─────────────┐  ┌─────────────────────────┐  │
│  │  LSP Layer  │──│   Backend   │──│     Project State       │  │
│  │  (tower-lsp)│  │             │  │  ┌──────────────────┐   │  │
│  └─────────────┘  └─────────────┘  │  │GlobalSemanticModel│   │  │
│                                     │  │LocalSemanticModel │   │  │
│  ┌─────────────────────────────┐   │  │  OverrideIndex    │   │  │
│  │  Tree-sitter Parsers        │   │  │  ScopeTree        │   │  │
│  │ (.cls, .inc, .rtn, .mac,    │   │  └──────────────────┘   │  │
│  │        .int, opened .xml)   │   │                         │  │
│  └─────────────────────────────┘   └─────────────────────────┘  │
└─────────────────────────────────────────────────────────────────┘
```

### Key Design Decisions

#### 1. Two-Phase Document Processing

**Phase 1 - Initial Build** (`initial_build`):
- Parse class definition node
- Extract class keywords (ProcedureBlock, Language, Inheritance)
- Build method stubs with visibility, return type, code mode
- Create symbols for class and methods

**Phase 2 - Inheritance and Variables** (`build_inheritance_and_variables`):
- Resolve imports and extends relationships
- Compute effective class keywords via DFS inheritance traversal
- Build override index
- Build variable definitions with type analysis
- Rebuild per-class dependency trackers (`class/method/variable/oref/sql`)

**Rationale**: This separation allows the first phase to complete quickly during indexing, while the more expensive inheritance resolution happens once all classes are known.

**Evidence**: `src/workspace.rs:349-500` implements `build_inheritance_and_variables`

#### 2. Global vs Local Semantic Models

| Model | Contents | Scope |
|-------|----------|-------|
| `GlobalSemanticModel` | Classes, public methods, public variables | Workspace-wide |
| `LocalSemanticModel` | Private methods, private variables | Per-class |

**Rationale**: ObjectScript's ProcedureBlock semantics mean that variable visibility depends on method-level settings. Separating models reflects this reality and enables efficient lookups.

**Evidence**: `src/global_semantic.rs:14-27`, `src/local_semantic.rs`

#### 3. Index-Based Symbol References

Symbols are stored in Vecs and referenced by typed index wrappers:

```rust
pub struct ClassId(pub usize);
pub struct PublicMethodId(pub usize);
pub struct PrivateMethodId(pub usize);
```

**Rationale**: 
- O(1) lookup performance
- Type safety prevents mixing different ID types
- Stable references across tree-sitter reparses

**Evidence**: `src/parse_structures.rs:6-29`

#### 4. ScopeTree for Lexical Scoping

Each document maintains a `ScopeTree` with nested `Scope` nodes tracking:
- Variable symbol definitions
- Public vs private variable mappings
- Parent-child scope relationships

**Rationale**: ObjectScript methods can have nested blocks creating lexical scopes. The tree structure enables correct shadowing resolution.

**Evidence**: `src/scope_tree.rs:50-67`

#### 5. Override Index for Inheritance

The `OverrideIndex` tracks:

```rust
pub struct OverrideIndex {
    pub effective_public_methods: HashMap<ClassId, HashMap<String, PublicMethodRef>>,
    pub overrides: HashMap<MethodRef, PublicMethodRef>,
    pub overridden_by: HashMap<PublicMethodRef, Vec<MethodRef>>,
}
```

**Rationale**: Enables efficient "find implementations" by pre-computing inheritance relationships during indexing rather than traversing on each query.

**Evidence**: `src/override_index.rs:6-15`, `src/global_semantic.rs:260-350`

#### 6. Tree-sitter Node Shape Compatibility (v1.7.13)

The parser integration was updated to match current `tree-sitter-objectscript` node shapes:

- Method body traversal now processes `statement` nodes directly from `method_definition` (instead of relying on `core_method_body_content`).
- Argument type parsing accepts `return_type` for method arguments and extracts the type node (so `as String` is parsed as `String`).
- Inheritance parsing reads `class_extends` children by node kind (`class_name` / `identifier`) and ignores bracket nodes.
- Expression parsing handles `parenthetical_expression` node names used by newer grammar output.

**Rationale**:
- Keep semantic extraction stable across grammar updates.
- Avoid brittle positional child indexing where node layouts changed.

**Evidence**: `src/method.rs`, `src/common.rs`, `src/variable.rs`, `src/workspace.rs`

#### 7. Preview-First Refactor Planning for Code Actions

Routine dotted-DO refactors are planned in the workspace layer and applied through LSP edits:

- `ProjectData::refactor_document(&Url) -> Option<String>` computes a refactored routine text for one tracked document.
- `ProjectData::refactor() -> Vec<(String, Url)>` computes refactored text for all changed routine documents in the workspace.
- `textDocument/codeAction` converts those planned changes into:
  - a document-scoped `WorkspaceEdit` for the current routine file
  - a workspace-scoped command that calls `workspace/applyEdit`
- The server's in-memory document state is refreshed afterward by normal `didChange` notifications for open files and `didChangeWatchedFiles` refreshes for tracked files updated on disk.

**Rationale**:
- Avoid pre-mutating server-side document state before the editor has accepted the edit.
- Keep one source of truth for the dotted-DO transformation in the workspace layer.
- Support both "this document" and "entire workspace" refactor entry points without editor-specific logic.

**Evidence**: `crates/objectscript-core/src/workspace.rs`, `src/lsp.rs`

#### 8. Custom LSP Request for Dependency Data

Dependency data is exposed through a custom request, `objectscript/dependencies`, registered with `tower-lsp` custom method support.

Request behavior:
- If `class_name` is provided, returns dependency data for that class.
- If `class_name` is omitted, resolves from `uri` when possible (CLS document), otherwise returns all class dependency trackers in the workspace.

Response shape:
- `class_dependencies`
- `method_dependencies`
- `variable_dependencies`
- `oref_dependencies`
- `sql_dependencies`

**Rationale**:
- Keep dependency extraction in core semantic rebuild logic.
- Expose a stable API for editor extensions without coupling to internal model layout.

**Evidence**: `src/main.rs`, `src/server.rs`, `src/workspace.rs`, `src/dependency_tracker.rs`

#### 9. Query-Driven XML Injection Diagnostics

Mixed-language diagnostics use the same XML injection query shape as the editor highlighting rules:

- Parse the host document with the XML parser.
- Run the XML injection query and capture only `@injection.content`.
- Parse those included ranges with the ObjectScript playground grammar.
- Report resulting error nodes in the original XML document coordinates.

Tracked XML documents keep a `Document` entry in project state, but they do not enter the class/routine semantic rebuild or refactor pipeline.

**Rationale**:
- Keep diagnostic capture boundaries aligned with the injection rules users already see in the editor.
- Avoid treating XML host documents as if they were native ObjectScript classes or routines.
- Reuse existing ObjectScript error-node collection without range-remapping glue code.

**Evidence**: `crates/objectscript-core/src/common.rs`, `crates/objectscript-core/src/workspace.rs`, `src/lsp.rs`

### Data Flow

#### Workspace Indexing

```
1. Walk directory for `.cls`, `.inc`, `.rtn`, `.mac`, and `.int` files
2. For each file:
   a. Parse with Tree-sitter
   b. Extract class name or routine name
   c. Call add_document():
      - For classes: create a `Class` via `initial_build()`, add a `ClassGlobalSymbol`, and register methods
      - For routines: create a `Routine`, build procedures/subroutines, and register routine symbols
3. Call build_inheritance_and_variables():
   a. Recompute imports/extends for each document
   b. Run class_keyword_inheritance() (DFS)
   c. Build override_index
   d. For each class/method: build variables
   e. Rebuild dependency trackers (class/method/variable/oref/sql)
```

XML documents are not part of this background indexing pass. They are tracked when the editor opens or changes them.

#### XML + Injected ObjectScript Diagnostics

```
1. Receive `didOpen` / `didChange` for an `.xml` document
2. Parse and store the XML host tree in ProjectData
3. On `textDocument/diagnostic`:
   a. Collect XML host parse errors
   b. Run the XML injection query for `Implementation` blocks
   c. Capture `@injection.content` ranges
   d. Parse those ranges with the ObjectScript playground grammar via included ranges
   e. Collect ObjectScript error nodes in host-document coordinates
4. Publish combined diagnostics back to the editor
```

#### Go-to-Definition (Variable)

```
1. Receive textDocument/definition request
2. Find syntax node at position
3. If identifier:
   a. Find enclosing method name
   b. Get method from GlobalSemanticModel or LocalSemanticModel
   c. Check ProcedureBlock setting
   d. If procedure block & not declared public:
      - Look up in ScopeTree (private)
   e. Else:
      - Look up in pub_var_defs (public)
4. Return Location(s)
```

#### Dependency Request (`objectscript/dependencies`)

```
1. Receive custom request with uri + optional className
2. Resolve owning workspace from uri
3. Resolve class filter:
   a. use className when provided
   b. otherwise infer class from document when possible
4. Read dependency trackers from ProjectData
5. Map internal tracker model to LSP response schema
6. Return class dependency payload
```

#### Dotted-DO Refactor

```
1. Editor requests `textDocument/codeAction`
2. LSP resolves the owning workspace and current document snapshot
3. For a routine document:
   a. `ProjectState::refactor_document(&uri)` computes refactored text
   b. LSP returns a preferred `refactor.rewrite` code action with a whole-document edit
4. For a workspace refactor:
   a. LSP returns a code action backed by `workspace/executeCommand`
   b. `executeCommand` calls `ProjectState::refactor()` to collect changed routine texts
   c. LSP sends a multi-file `workspace/applyEdit`
5. Editor applies the edit(s)
6. LSP updates in-memory state through `didChange` / `didChangeWatchedFiles`
```

---

## Tradeoffs and Alternatives

### Tradeoff 1: Vec + Index vs HashMap with Keys

**Chosen**: Vec storage with typed index wrappers

**Alternative**: HashMap with composite keys (class_name, method_name)

| Aspect | Vec + Index | HashMap |
|--------|-------------|---------|
| Lookup | O(1) | O(1) amortized |
| Memory | Lower (no key storage) | Higher |
| Deletion | Requires active flag | Clean removal |
| Type Safety | Strong (typed IDs) | Weaker |

**Decision Rationale**: Deletion is rare (only on document close), and the type safety benefit outweighs the complexity of the active flag pattern.

### Tradeoff 2: Incremental vs Full Semantic Rebuild

**Chosen**: Targeted rebuild of affected document + full override index rebuild

**Alternative A**: Always full workspace rebuild
**Alternative B**: Incremental override index updates

| Approach | Correctness | Performance | Complexity |
|----------|-------------|-------------|------------|
| Full rebuild | High | Poor | Low |
| Targeted + full override | High | Good | Medium |
| Fully incremental | Risk of drift | Best | High |

**Decision Rationale**: Override relationships can cascade, making incremental updates error-prone. The full override rebuild is fast enough for typical workspace sizes.

### Tradeoff 3: Sync vs Async Workspace Indexing

**Chosen**: Async with spawn_blocking for file I/O

**Alternative**: Fully synchronous indexing

**Rationale**: Indexing large workspaces can take seconds. Blocking the LSP event loop would prevent the editor from receiving responses during this time. The spawn_blocking approach keeps the async runtime responsive.

**Evidence**: `src/server.rs:120-195` uses `tokio::task::spawn_blocking`

---

## Validation

### Test Strategy

1. **Unit Tests**: Test individual parsing and semantic building functions
2. **Integration Tests**: Test files in `objectscript-tests/` directory
3. **Manual Testing**: VS Code and Zed editor integration

### Test Cases in Repository

| Directory | Purpose |
|-----------|---------|
| `objectscript-tests/inheritance/` | Class keyword inheritance scenarios |
| `objectscript-tests/variables/` | Variable scoping and definition tests |
| `objectscript-tests/dependencies/` | Method/oref/sql dependency extraction scenarios |
| `objectscript-tests/navigation/implementation/` | Override navigation scenarios |

**Evidence**: `objectscript-tests/inheritance/class-keyword-inheritance.cls`, `objectscript-tests/variables/testing-variable-building.cls`, `objectscript-tests/dependencies/queries.cls`, `objectscript-tests/navigation/implementation/super.cls`

### Validation Criteria

| Feature | Validation |
|---------|------------|
| Go-to-definition | Returns correct location for variables at cursor |
| Go-to-implementation | Returns all overriding methods for a given method |
| Dependency tracker extraction | Returns expected class/method/variable/oref/sql edges |
| Incremental parse | Editing doesn't corrupt semantic model |
| Inheritance | Class keyword inheritance computed correctly |
| Dotted-DO refactor | Returns correct document/workspace edits without mutating cached text first |
| XML injected diagnostics | Invalid ObjectScript inside XML `Implementation` blocks is reported at the correct XML range |

---

## Implementation Plan

### Phase 1: Core Infrastructure (Completed)

- [x] LSP server setup with tower-lsp
- [x] Tree-sitter integration for .cls files
- [x] Basic workspace indexing
- [x] Class and method parsing

### Phase 2: Semantic Model (Completed)

- [x] GlobalSemanticModel for public symbols
- [x] LocalSemanticModel for private symbols
- [x] ScopeTree for lexical scoping
- [x] Override index for inheritance

### Phase 3: LSP Features (In Progress)

- [x] Go-to-definition for variables
- [x] Go-to-implementation for methods
- [x] Custom dependency endpoint (`objectscript/dependencies`)
- [x] Document-scoped dotted-DO refactor code action
- [x] Workspace-scoped dotted-DO refactor command/code action
- [x] Syntax diagnostics for tracked ObjectScript documents
- [x] Query-driven ObjectScript diagnostics for XML `Implementation` blocks
- [ ] Find references
- [ ] Document symbols
- [ ] Workspace symbols

### Phase 4: Extended Support (Planned)

- [ ] Properties and parameters
- [ ] Semantic diagnostics (undefined variables, unresolved symbols)
- [ ] Broader mixed-language support beyond XML `Implementation` blocks
- [ ] Improve routine semantic coverage beyond procedures/subroutines/variables
- [ ] Formatting

---

## Open Questions

1. **Cross-file references**: How should references to classes in other files be resolved when the class doesn't exist in the workspace?

2. **Generated code**: How to handle XData blocks that generate code at compile time?

3. **Partial workspaces**: If only some files from a project are present, how to handle missing superclasses?

4. **Performance at scale**: What is the memory/CPU profile for workspaces with 1000+ classes?

---

## Assumptions

1. Source files are UTF-8 encoded
2. Editor provides incremental text changes (not full file on each keystroke)
3. Editor provides one or more workspace folders, and document routing uses the deepest containing workspace
4. Class names are unique within a workspace
5. Inheritance depth is bounded (no deep recursion concerns)
6. XML files are tracked when opened or changed, but they are not background-indexed from the filesystem walk
7. Mixed-language diagnostics are currently limited to XML `Implementation` blocks captured by the injection query

---

## Evidence

| Section | Source | Lines |
|---------|--------|-------|
| Two-Phase Processing | `src/workspace.rs` | 130-200, 349-500 |
| Global/Local Models | `src/global_semantic.rs`, `src/local_semantic.rs` | 14-27, all |
| Dependency Tracker Model | `src/dependency_tracker.rs` | all |
| Dependency API | `src/main.rs`, `src/server.rs`, `src/workspace.rs` | all |
| Index-Based References | `src/parse_structures.rs` | 6-29 |
| ScopeTree | `src/scope_tree.rs` | 50-67 |
| Override Index | `src/override_index.rs`, `src/global_semantic.rs` | 6-15, 260-350 |
| XML Injection Diagnostics | `crates/objectscript-core/src/common.rs`, `crates/objectscript-core/src/workspace.rs`, `src/lsp.rs` | all |
| Async Indexing | `src/server.rs` | 120-195 |
| Test Files | `objectscript-tests/`, `src/test.rs` | all |
