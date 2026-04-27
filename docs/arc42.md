# arc42 Architecture Documentation - ObjectScript LSP

## 1. Introduction and Goals

### 1.1 Requirements Overview

ObjectScript LSP is a Language Server Protocol implementation for InterSystems ObjectScript, designed to provide IDE features for any editor supporting LSP (VS Code, Zed, Neovim, etc.).

**Core Features:**
- **Go-to-Definition**: Navigate to variable and symbol definitions
- **Go-to-Implementation**: Find method overrides in subclasses
- **Inheritance Tracking**: Track which methods are overridden and by which subclasses
- **Dependency Tracking API**: Expose class dependency edges through `objectscript/dependencies`
- **Syntax Diagnostics**: Publish Tree-sitter parse errors for tracked ObjectScript documents and for ObjectScript captured from XML `Implementation` blocks
- **Routine Refactor Code Actions**: Rewrite dotted `DO` statements for a single routine or an entire workspace

**Planned Features:**
- Diagnostics: Add semantic diagnostics (undefined variables, unresolved symbols, broader mixed-language coverage)
- Formatting: Additional formatting support beyond the dotted-DO refactor
- Strict mode with explicit variable declarations
- Properties, parameters, relationships, queries, indexes, and other class members

### 1.2 Quality Goals

| Priority | Goal | Description |
|----------|------|-------------|
| 1 | Editor Independence | Work with any LSP-compatible editor, not just VS Code |
| 2 | Incremental Updates | Support real-time editing with incremental parsing |
| 3 | Correctness | Accurately model ObjectScript semantics (ProcedureBlock, inheritance) |
| 4 | Performance | Handle workspace indexing without blocking the editor |

### 1.3 Stakeholders

| Role | Expectations |
|------|--------------|
| ObjectScript Developers | IDE features comparable to InterSystems Studio |
| Editor Plugin Authors | Standard LSP compliance for integration |
| Maintainers | Clean architecture enabling feature additions |

---

## 2. Architecture Constraints

### 2.1 Technical Constraints

| Constraint | Description |
|------------|-------------|
| TC-1 | Must use LSP over stdio for editor communication |
| TC-2 | Must support incremental parsing (Tree-sitter) |
| TC-3 | Must handle concurrent document edits safely |
| TC-4 | Single binary deployment (Rust, no runtime dependencies) |
| TC-5 | Must track `tree-sitter-objectscript` grammar node-shape changes across versions |

### 2.2 Organizational Constraints

| Constraint | Description |
|------------|-------------|
| OC-1 | Uses existing `tree-sitter-objectscript` grammar |
| OC-2 | Must remain compatible with InterSystems ObjectScript semantics |

### 2.3 Conventions

| Convention | Description |
|------------|-------------|
| CV-1 | Rust 2021 edition |
| CV-2 | Async runtime: Tokio with multi-threaded executor |
| CV-3 | Locking: `parking_lot` RwLock/Mutex for performance |

---

## 3. System Scope and Context

### 3.1 Business Context

```
┌─────────────┐     ┌─────────────────────┐     ┌──────────────┐
│  Developer  │────▶│  Editor/IDE         │────▶│ ObjectScript │
│             │     │  (VS Code, Zed...)  │     │ LSP Server   │
└─────────────┘     └─────────────────────┘     └──────────────┘
                              │                        │
                              ▼                        ▼
                    ┌─────────────────┐     ┌─────────────────┐
                    │ Source Files    │     │ Tree-sitter     │
                    │ (.cls,.inc,     │     │ Parsing         │
                    │ .rtn,.mac,.int, │     │                 │
                    │ opened .xml)    │     │                 │
                    └─────────────────┘     └─────────────────┘
```

### 3.2 Technical Context

| Interface | Protocol | Description |
|-----------|----------|-------------|
| Editor ↔ LSP | LSP over stdio | JSON-RPC messages for requests/notifications |
| LSP → Tree-sitter | Library API | Parse ObjectScript source into syntax trees |
| LSP → File System | std::fs | Read workspace files during indexing |

---

## 4. Solution Strategy

### 4.1 Key Decisions

| Decision | Rationale |
|----------|-----------|
| Use `tower-lsp` | Mature Rust LSP framework with async support |
| Use Tree-sitter | Incremental parsing enables real-time updates |
| Separate Global/Local Semantic Models | Isolate public (workspace-wide) from private (document-local) symbols |
| Build Override Index | Enable efficient "find implementations" across inheritance hierarchy |
| Preview refactor edits before applying | Keep editor buffers and server cache synchronized during code actions |

### 4.2 Quality Approach

- **Incremental Parsing**: Tree-sitter's edit/reparse for sub-millisecond updates
- **Concurrent Safety**: RwLock on ProjectData allows parallel reads, exclusive writes
- **Workspace Indexing**: Background task (spawn_blocking) to avoid blocking LSP responses
- **Mixed-Language Diagnostics**: XML host trees and injected ObjectScript ranges are parsed separately so diagnostics can be published in the original XML document coordinates
- **Grammar Compatibility**: Parser walks are written against current node kinds (`statement`, `return_type`, `class_name`) with filtering by kind instead of fixed child positions where possible

---

## 5. Building Block View

### 5.1 Level 1: System Components

```
┌────────────────────────────────────────────────────────────────┐
│                    ObjectScript LSP Server                      │
├─────────────────┬─────────────────┬─────────────────────────────┤
│  LSP Layer      │  Backend        │  Project State              │
│  (lsp.rs)       │  (server.rs)    │  (workspace.rs)             │
│                 │                 │                             │
│  - initialize   │  - BackendWrapper│  - ProjectData             │
│  - didOpen      │  - Backend      │  - GlobalSemanticModel      │
│  - didChange    │  - projects map │  - LocalSemanticModel       │
│  - codeAction   │                 │  - OverrideIndex            │
│  - executeCommand│                │  - ScopeTree                │
│  - gotoDefinition│               │  - dependency_trackers      │
│  - gotoImplementation│            │  - refactor planning        │
│  - objectscript/dependencies│     │                             │
└─────────────────┴─────────────────┴─────────────────────────────┘
```

### 5.2 Level 2: Semantic Model

```
GlobalSemanticModel
├── classes: Vec<Class>              # All class definitions
├── methods: HashMap<ClassId, Vec<Method>>    # Public methods per class
├── variables: HashMap<ClassId, Vec<Variable>> # Public variables per class
├── private: Vec<LocalSemanticModel>  # Per-class local models
├── class_defs: Vec<ClassGlobalSymbol>        # Class symbol locations
├── method_defs: HashMap<ClassGlobalSymbolId, Vec<MethodGlobalSymbol>>
└── variable_defs: HashMap<ClassGlobalSymbolId, Vec<VariableGlobalSymbol>>
```

### 5.3 Level 2: Data Structures

| Structure | Purpose | Location |
|-----------|---------|----------|
| `Class` | Semantic representation of ObjectScript class | `parse_structures.rs:68-98` |
| `Method` | Semantic representation of method with visibility, return type, variables | `parse_structures.rs:128-153` |
| `Variable` | Variable with type info and public/private visibility | `parse_structures.rs:185-196` |
| `ScopeTree` | Lexical scope hierarchy for a document | `scope_tree.rs:50-67` |
| `OverrideIndex` | Method override relationships across inheritance | `override_index.rs:6-15` |
| `ClassDependencyTracker` | Per-class dependency edges (class/method/variable/oref/sql) | `dependency_tracker.rs` |

---

## 6. Runtime View

### 6.1 Initialization Sequence

1. Editor sends `initialize` with workspace folders
2. LSP creates `ProjectState` for each workspace
3. Editor sends `initialized`
4. LSP spawns background task to index each workspace
5. For each `.cls`/`.inc`/`.rtn`/`.mac`/`.int` file:
   - Parse with Tree-sitter
   - Extract class or routine definitions
   - Add to ProjectData
6. Build inheritance relationships and override index
7. Rebuild dependency trackers for each active class

### 6.2 Document Edit Flow

1. Editor sends `textDocument/didChange` with incremental edits
2. LSP applies edits to cached content
3. LSP performs incremental Tree-sitter reparse
4. LSP updates document in ProjectData
5. If the document is a class or routine file and has no parse errors: rebuild semantics for the affected document
6. Recompute dependency trackers from refreshed semantic state for class/routine documents
7. If the document is XML: keep the tracked document updated, but skip semantic rebuilds and refactor planning

### 6.3 Diagnostic Flow

1. Editor sends `textDocument/diagnostic`
2. LSP reads the tracked document snapshot from ProjectData
3. LSP collects host-language Tree-sitter error nodes
4. If the document is XML:
   - parse the XML host tree
   - run the XML injection query for `Implementation` blocks
   - capture `@injection.content` ranges
   - parse those ranges with the ObjectScript playground grammar using included ranges
5. LSP converts all captured error nodes to document diagnostics in host-document coordinates

### 6.4 Go-to-Definition Flow

1. Editor sends `textDocument/definition(uri, position)`
2. LSP finds syntax node at position
3. If identifier: determine enclosing method
4. Check if variable is private (ProcedureBlock) or public
5. Lookup in ScopeTree (private) or GlobalSemanticModel (public)
6. Return location(s) to editor

### 6.5 Dotted-DO Refactor Flow

1. Editor requests `textDocument/codeAction`
2. LSP asks `ProjectState` for a preview refactor for the current routine document
3. For document refactors, LSP returns a `WorkspaceEdit`
4. For workspace refactors, LSP returns a command and later calls `workspace/applyEdit`
5. Editor applies the edit
6. LSP refreshes cached documents from `didChange` or `didChangeWatchedFiles`

### 6.6 Dependency Request Flow

1. Editor sends custom request `objectscript/dependencies(uri, className?)`
2. Backend resolves workspace from `uri`
3. Backend resolves class filter:
   - `className` when provided
   - document class when `uri` is a CLS document
   - all classes when no class can be inferred
4. Backend reads `ProjectData.dependency_trackers`
5. Backend maps tracker model to response payload and returns to editor

---

## 7. Deployment View

### 7.1 Infrastructure

```
┌─────────────────────────────────────┐
│           Developer Machine          │
│                                     │
│  ┌─────────────┐    ┌─────────────┐ │
│  │   Editor    │◀──▶│ objectscript│ │
│  │  (VS Code)  │    │ -lsp binary │ │
│  └─────────────┘    └─────────────┘ │
│                            │        │
│                            ▼        │
│                    ┌─────────────┐  │
│                    │ Workspace   │  │
│                    │ (.cls/.inc/ │  │
│                    │ .rtn/.mac/  │  │
│                    │ .int files, │  │
│                    │ opened .xml)│  │
│                    └─────────────┘  │
└─────────────────────────────────────┘
```

### 7.2 Build and Distribution

- **Build**: `cargo build --release`
- **Output**: Single binary `target/release/objectscript-lsp`
- **Dependencies**: None at runtime (statically linked)

---

## 8. Cross-cutting Concepts

### 8.1 Symbol Identification

Symbols are identified using typed index wrappers:
- `ClassId(usize)` - Index into `GlobalSemanticModel::classes`
- `PublicMethodId(usize)` - Index into per-class method vec
- `PrivateMethodId(usize)` - Index into `LocalSemanticModel::methods`
- `ClassGlobalSymbolId(usize)` - Index into `class_defs` for location info

### 8.2 Public vs Private Scoping

ObjectScript's `ProcedureBlock` keyword determines variable scoping:
- **ProcedureBlock (default)**: Variables are private to the method unless explicitly declared with `Public`
- **Not ProcedureBlock**: Variables are public/global by default

The LSP tracks this at both class and method levels, with method keywords overriding class defaults.

### 8.3 Inheritance Resolution

The `OverrideIndex` tracks:
- `effective_public_methods`: For each class, which method implementation is visible
- `overrides`: Which superclass method a subclass method overrides
- `overridden_by`: Which subclass methods override a given superclass method

Inheritance direction (`left` vs `right`) determines conflict resolution.

### 8.4 Preview-Based Refactor Synchronization

Routine refactors are computed as proposed text changes in `ProjectState` and only applied after the editor accepts a code action. This avoids mutating the server's cached document state ahead of the client buffer, which would otherwise make subsequent incremental `didChange` edits unsafe to apply.

### 8.5 Logging and Debugging

All major functions use structured logging via helper functions:
- `generic_exit_statements(module, fn_name)`: Early return logging
- `generic_skipping_statements(fn_name, value, context)`: Skip item logging

### 8.6 Dependency Tracker Model

Dependency edges are recomputed from current semantic state and syntax trees after each build pass:
- `class_dependencies`: inherited and imported classes
- `method_dependencies`: external class method calls
- `variable_dependencies`: cross-class public variable references
- `oref_dependencies`: object-reference method usage targets
- `sql_dependencies`: SQL table/view/gateway/embedded SQL references

---

## 9. Architecture Decisions

### ADR-1: Tree-sitter for Parsing

**Context**: Need incremental parsing for real-time editor updates.

**Decision**: Use Tree-sitter with `tree-sitter-objectscript` grammar.

**Consequences**: 
- (+) Sub-millisecond incremental parses
- (+) Robust error recovery during editing
- (-) Grammar maintenance required for language changes

### ADR-2: Separate Global and Local Semantic Models

**Context**: ObjectScript has both public (workspace-visible) and private (method-local) symbols.

**Decision**: Split semantic storage into `GlobalSemanticModel` (public) and `LocalSemanticModel` (private per class).

**Consequences**:
- (+) Clear separation matches language semantics
- (+) Efficient lookup for different visibility levels
- (-) Requires coordination during document updates

### ADR-3: Index-Based Symbol References

**Context**: Need stable references to classes/methods/variables across updates.

**Decision**: Use typed index wrappers (`ClassId`, `PublicMethodId`, etc.) pointing into Vec storage.

**Consequences**:
- (+) Fast O(1) lookup
- (+) Type safety prevents mixing IDs
- (-) Document deletion leaves holes (handled via `active` flag)

---

## 10. Quality Requirements

### 10.1 Quality Tree

```
Quality
├── Functionality
│   ├── Go-to-Definition accuracy
│   └── Override tracking correctness
├── Performance
│   ├── Incremental parse time < 10ms
│   └── Workspace indexing in background
├── Usability
│   └── Standard LSP compliance
└── Maintainability
    └── Modular semantic model design
```

### 10.2 Quality Scenarios

| ID | Scenario | Response |
|----|----------|----------|
| QS-1 | Developer types in a 1000-line file | Incremental parse completes < 10ms |
| QS-2 | Developer requests go-to-definition on variable | Returns correct location(s) within 50ms |
| QS-3 | Workspace with 100 classes opens | Indexing completes in background < 5s |
| QS-4 | Developer requests dependency graph for a class | Returns dependency payload consistent with semantic model state |
| QS-5 | Developer edits invalid ObjectScript inside XML `Implementation` block | Diagnostic is published at the correct XML document range |

---

## 11. Risks and Technical Debt

### 11.1 Identified Risks

| Risk | Probability | Impact | Mitigation |
|------|-------------|--------|------------|
| Grammar drift from InterSystems updates | Medium | High | Monitor ObjectScript releases |
| Memory usage for large workspaces | Low | Medium | Consider lazy loading |
| Complex inheritance cycles | Low | Medium | Cycle detection in DFS |

### 11.2 Technical Debt

| Item | Description | Priority |
|------|-------------|----------|
| TD-1 | Routine semantic coverage is narrower than class coverage, especially outside procedures/subroutines/variable analysis | High |
| TD-2 | Properties, parameters not implemented | Medium |
| TD-3 | Diagnostics currently cover syntax/tree errors and XML-hosted `Implementation` injections, but not semantic/lint-style analysis | Medium |
| TD-4 | Limited error recovery in semantic building | Low |

---

## 12. Glossary

| Term | Definition |
|------|------------|
| **ObjectScript** | InterSystems proprietary language for database/application development |
| **ProcedureBlock** | Method keyword determining variable scoping (default: private) |
| **LSP** | Language Server Protocol - standardized IDE feature protocol |
| **Tree-sitter** | Incremental parsing library with error recovery |
| **Override Index** | Data structure tracking method inheritance relationships |
| **GlobalSemanticModel** | Workspace-wide storage for public symbols |
| **LocalSemanticModel** | Per-class storage for private methods/variables |
| **ScopeTree** | Per-document lexical scope hierarchy |

---

## Assumptions

1. Class support is currently broader than routine support, but `.inc`, `.rtn`, `.mac`, and `.int` files are indexed and can participate in dotted-DO refactor actions
2. Editor may provide multiple workspace folders; documents route to the deepest containing workspace
3. All files are UTF-8 encoded
4. Editor sends incremental text changes (not full file on each edit)
5. XML files are tracked when opened or changed, but they are not part of the background filesystem indexing pass yet

## Open Questions

1. How to handle generated code (e.g., from XData blocks)?
2. Should cross-workspace symbol lookup be supported?
3. How broad should mixed-language support become beyond XML `Implementation` blocks?

## Evidence

| Section | Source Files | Lines |
|---------|--------------|-------|
| 2.1 Constraints | `Cargo.toml`, `src/main.rs` | All |
| 5.1 Components | `src/server.rs`, `src/lsp.rs`, `src/main.rs` | All |
| 5.2 Semantic Model | `src/global_semantic.rs` | 14-27 |
| 5.3 Dependency Data Structure | `src/dependency_tracker.rs` | All |
| 6.1 Initialization | `src/server.rs:102-195`, `src/lsp.rs:141-161` | - |
| 6.4 Dependency Request | `src/server.rs`, `src/workspace.rs`, `src/main.rs` | All |
| 8.2 Scoping | `src/workspace.rs:802-880` | - |
| 8.3 Inheritance | `src/global_semantic.rs:260-350`, `src/override_index.rs` | - |
| 8.5 Dependency Tracking | `src/workspace.rs`, `src/dependency_tracker.rs` | All |
