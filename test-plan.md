# Test Plan

Execution Status: Verified with `cargo test` on 2026-04-27: 29 passed, 1 failed (`refactors_old_dotted_do_into_generated_subroutines`); dependency, navigation, refactor, and XML diagnostic scenarios are represented in source tests.

## 1. Scope and Objectives
- Scope mode: `repo`
- In scope:
  - Dependency tracking semantic pipeline (class/method/variable/oref/sql dependency extraction and rebuild)
  - LSP go-to-definition for variables (public/private behavior)
  - LSP go-to-implementation for inherited method overrides
  - LSP document lifecycle behavior that affects the above (`initialize`, `did_open`, `did_change`)
- Out of scope (for now):
  - Formatting behavior
  - Semantic/lint diagnostics and broader mixed-language support beyond XML `Implementation` coverage
  - Non-CLS semantic features (properties/parameters/index/query projection semantics beyond current parsing)
- Confidence target:
  - P0/P1 scenarios deterministic and covered before shipping navigation/dependency features broadly.
- Release context:
  - Current grammar baseline is `tree-sitter-objectscript = 1.7.13`.

## 2. System Under Test
- Core components:
  - `src/lsp.rs` (`goto_definition`, `goto_implementation`, `did_open`, `did_change`)
  - `src/workspace.rs` (semantic rebuild pipeline, dependency tracker build, variable/override lookups)
  - `src/common.rs` (call extraction, class/method parsing, expression walkers)
  - `src/global_semantic.rs` (keyword inheritance + override index build)
  - `src/scope_tree.rs` (private/public variable symbol resolution in scope)
- External interfaces:
  - LSP requests: definition, implementation, document open/change lifecycle, `objectscript/dependencies` custom request
- Stateful boundaries:
  - `ProjectData.documents`, `classes`, `class_defs`, `pub_method_defs`, `pub_var_defs`, `pub_oref_defs`, `override_index`, `dependency_trackers`

## 3. Risk Model
- Quality attributes:
  - Correctness: navigation/dependency results must point to the right symbols.
  - Reliability: edits and reindex should not leave stale state.
  - Compatibility: grammar-node changes must not silently drop semantics.
- Top failure modes:
  - False-negative dependency extraction due to node-kind changes.
  - Variable scope/public-private misclassification in go-to-definition.
  - Override index inconsistencies causing missing go-to-implementation targets.
  - Incremental edit drift causing stale symbols/dependencies.
- Risk ranking method:
  - Score = impact (1-5) x likelihood (1-5)
  - `P0` >= 16, `P1` 9-15, `P2` <= 8

## 4. Test Strategy
- Test levels:
  - `unit`: parser helpers/call extraction/type parsing.
  - `integration`: `ProjectState` + workspace indexing and semantic rebuild.
  - `e2e`: LSP handler behavior via backend wrapper/service-level tests.
- Fixture/mocking approach:
  - Reuse `objectscript-tests/*` fixtures and add targeted fixture files per scenario.
  - Use deterministic local fixtures only; no network/time dependencies.
- Deterministic handling:
  - Assert concrete symbol/dependency outputs and stable counts/content.

## 5. Scenario Matrix
| ID | Priority | Level | Area | Scenario | Expected Result | Status | Owner Test File |
|---|---|---|---|---|---|---|---|
| EC-DEP-001 | P0 | integration | Dependencies | Rebuild captures class dependencies from `Extends` + `Import` | `class_dependencies` contains direct parent/import class refs | existing | `src/test.rs` |
| EC-DEP-002 | P0 | integration | Dependencies | `##class(...).Method()` tracked as method dependency | Method call site captured with callee class+method | existing | `src/test.rs` |
| EC-DEP-003 | P1 | integration | Dependencies | `..LocalSelf()` captured in class method-call inventory but filtered from external method deps | Present in class `method_calls`, absent from tracker external method deps | existing | `src/test.rs` |
| EC-DEP-004 | P0 | integration | Dependencies | `$CLASSMETHOD()` dependencies extracted | Call site captured with normalized class/method names | existing | `src/test.rs` |
| EC-DEP-005 | P0 | integration | Dependencies | `$METHOD()` dependencies extracted | Call site captured with parsed method-like args | existing | `src/test.rs` |
| EC-DEP-006 | P1 | integration | Dependencies | Unresolved/dynamic callee keeps dependency record with no symbol resolution | `callee_symbol == None`, call still present | existing | `src/test.rs` |
| EC-DEP-007 | P0 | integration | Dependencies | External method dependency filter excludes same-class calls | tracker does not include same-class `callee_class` | existing | `src/test.rs` |
| EC-DEP-008 | P0 | integration | Dependencies | Public `%New()` assignment creates oref definition and class mapping | Oref appears in global oref store + pub_oref defs | existing | `src/test.rs` |
| EC-DEP-009 | P0 | integration | Dependencies | Private `%New()` assignment creates private oref definition | Oref appears in local semantic orefs + scope private oref defs | existing | `src/test.rs` |
| EC-DEP-010 | P0 | integration | Dependencies | Oref method call usage generates oref dependency edge | `oref_dependencies` contains used target class | existing | `src/test.rs` |
| EC-DEP-011 | P1 | integration | Dependencies | Oref definition without method usage does not generate oref dependency edge | Unused oref class absent in `oref_dependencies` | existing | `src/test.rs` |
| EC-DEP-012 | P0 | integration | Dependencies | SQL extraction from query body + embedded SQL | `sql_table_ref` and embedded SQL entries captured | new | `src/dependency_tracker_test.rs` |
| EC-DEP-013 | P0 | integration | Dependencies | SQL Gateway server/foreign table/table-ref extraction | `sql_gateway_server`, `sql_gateway_foreign_table`, `sql_gateway_table_ref` captured | existing | `src/test.rs` |
| EC-DEP-014 | P1 | unit | Dependencies | SQL dependency normalization/dedup stable | No duplicate sql deps after rebuild | new | `src/dependency_tracker_test.rs` |
| EC-DEP-015 | P1 | integration | Dependencies | Cross-class public var refs populate `variable_dependencies` | Only var names resolved outside current class are included | new | `src/dependency_tracker_test.rs` |
| EC-DEP-016 | P0 | integration | Dependencies | After edit, rebuild removes stale dependency edges | Old deps disappear, new deps appear | new | `src/lsp_incremental_test.rs` |
| EC-GDEF-001 | P0 | integration | Go-to Definition | ProcedureBlock private variable resolves to local definition | Single local location returned | existing | `src/test.rs` |
| EC-GDEF-002 | P0 | integration | Go-to Definition | Non-ProcedureBlock variable resolves as public | Public symbol location(s) returned | existing | `src/test.rs` |
| EC-GDEF-003 | P0 | e2e | Go-to Definition | `PublicList(...)` variable in ProcedureBlock treated as public | Public symbol location(s) returned | new | `src/lsp_navigation_test.rs` |
| EC-GDEF-004 | P1 | integration | Go-to Definition | Argument variables with type/default still resolve definition correctly | Arg variable range returned from scope/symbol index | new | `src/test.rs` |
| EC-GDEF-005 | P1 | integration | Go-to Definition | Same variable name across classes prefers in-scope public symbol when available | Current-scope symbol chosen over workspace-wide fanout | existing | `src/test.rs` |
| EC-GDEF-006 | P1 | e2e | Go-to Definition | Undefined symbol returns no result | `None` result, no panic | new | `src/lsp_navigation_test.rs` |
| EC-GDEF-007 | P2 | e2e | Go-to Definition | Request on unsupported node kind | `None` result and no crash | new | `src/lsp_navigation_test.rs` |
| EC-GDEF-008 | P0 | integration | Go-to Definition | Class rename/edit does not leave stale variable symbol mappings | lookups use updated class/docs maps only | new | `src/lsp_incremental_test.rs` |
| EC-GDEF-009 | P0 | integration | Go-to Definition | Regression: private var in `newVarChange` is indexed and retrievable | private variable count and location assertions pass | existing | `src/test.rs` |
| EC-GIMP-001 | P0 | e2e | Go-to Implementation | One subclass override of public superclass method | Scalar implementation location returned | new | `src/lsp_navigation_test.rs` |
| EC-GIMP-002 | P0 | integration | Go-to Implementation | Multiple subclasses override same method | Array of implementation locations returned | existing | `src/test.rs` |
| EC-GIMP-003 | P0 | integration | Go-to Implementation | Private subclass method overriding public parent method is returned | Private method symbol location included | existing | `src/test.rs` |
| EC-GIMP-004 | P1 | e2e | Go-to Implementation | No overrides exist | `None` result | new | `src/lsp_navigation_test.rs` |
| EC-GIMP-005 | P1 | e2e | Go-to Implementation | Cursor on non-method symbol | `None` result without panic | new | `src/lsp_navigation_test.rs` |
| EC-GIMP-006 | P1 | integration | Go-to Implementation | `Inheritance=right` affects effective method ownership/override linkage | override index reflects right-biased parent precedence | new | `src/override_index_test.rs` |
| EC-GIMP-007 | P1 | integration | Go-to Implementation | Inheritance cycle handled safely | No panic; deterministic empty/partial index behavior | new | `src/override_index_test.rs` |
| EC-GIMP-008 | P1 | e2e | Go-to Implementation | Behavior from call-site identifier (not definition header) | Expected behavior defined and tested (currently likely `None`) | new | `src/lsp_navigation_test.rs` |
| EC-LSP-001 | P1 | integration | LSP Lifecycle | Multiple workspace roots select deepest parent workspace | document routed to expected project | new | `src/workspace_routing_test.rs` |
| EC-LSP-002 | P1 | e2e | LSP Lifecycle | `did_open` for `.cls` indexes semantics | class and symbols available immediately | new | `src/lsp_incremental_test.rs` |
| EC-LSP-003 | P2 | e2e | LSP Lifecycle | `did_open` for `.mac`/`.inc` does not break server | no panic, graceful no-op for cls-only features | new | `src/lsp_incremental_test.rs` |
| EC-LSP-004 | P0 | e2e | LSP Lifecycle | `did_change` full replace path keeps model consistent | updated tree/content/version + semantic rebuild | new | `src/lsp_incremental_test.rs` |
| EC-LSP-005 | P0 | e2e | LSP Lifecycle | `did_change` ranged edits (UTF-16 positions) remain correct | correct symbol ranges and no corrupted edits | new | `src/lsp_incremental_test.rs` |
| EC-LSP-006 | P2 | e2e | LSP Lifecycle | Out-of-order version change | logs error but preserves coherent state | new | `src/lsp_incremental_test.rs` |
| EC-LSP-007 | P1 | e2e | LSP Lifecycle | Parse error on change | no update commit; prior semantic state remains valid | new | `src/lsp_incremental_test.rs` |
| EC-LSP-008 | P0 | integration | LSP Lifecycle | Class rename edit updates all class-index maps | `classes`, `class_defs`, `pub_method_defs`, `pub_var_defs`, `pub_oref_defs` clean | new | `src/lsp_incremental_test.rs` |
| EC-CAP-001 | P1 | integration | Capability Contract | Advertised capabilities match implemented handlers | no advertised feature silently unimplemented | new | `src/lsp_capabilities_test.rs` |
| EC-CAP-002 | P1 | e2e | Capability Contract | Dependency tracker exposed via LSP custom request | stable schema + correct dependency payload | deferred | `src/lsp_dependency_api_test.rs` |
| EC-RES-001 | P2 | integration | Stability | Repeated rebuilds are idempotent | dependency tracker + indexes unchanged across repeated builds | new | `src/rebuild_idempotency_test.rs` |
| EC-RES-002 | P2 | integration | Stability | Large fixture workspace indexing | completes without panic and with bounded runtime | deferred | `src/perf_smoke_test.rs` |

## 6. Existing Coverage Map
- `src/test.rs::test_keywords` -> partial coverage for method keyword parsing preconditions.
- `src/test.rs::test_variables` -> partial coverage for class graph and public variable indexes.
- `src/test.rs::test_class_keyword_inheritance` -> covers class keyword inheritance and private/public variable split in method metadata (maps to EC-GDEF-009 precondition).
- `src/test.rs::test_method_call_dependency_coverage` -> covers EC-DEP-002/003/004/005/007.
- `src/test.rs::test_sql_gateway_dependencies` -> covers EC-DEP-013.
- `src/test.rs::test_oref_dependencies_track_oref_method_usage` -> covers EC-DEP-010/011.
- `src/test.rs::test_dependency_tracker_extends_edges_and_oref_storage` -> covers EC-DEP-001/008/009.
- `src/test.rs::test_goto_definition_private_variable_procedure_block` -> covers EC-GDEF-001.
- `src/test.rs::test_goto_definition_public_variable_scope_and_workspace_resolution` -> covers EC-GDEF-002/005.
- `src/test.rs::test_goto_implementation_returns_all_subclass_overrides` -> covers EC-GIMP-002.
- `src/test.rs::test_goto_implementation_includes_private_override` -> covers EC-GIMP-003.
- `src/test.rs::refactors_nested_old_if_into_consistently_indented_blocks` -> covers conditional refactor indentation regression.
- `src/lsp.rs` XML diagnostic tests -> cover tracked XML documents, `Implementation` capture ranges, and injected ObjectScript diagnostic requests.
- Blind spots today:
  - No direct LSP request tests for `goto_definition` or `goto_implementation`.
  - No lifecycle regression tests for `did_change` incremental/full edit behavior.
  - No idempotency/stale-state tests across repeated rebuilds.
  - No dedicated API contract test yet for `objectscript/dependencies` response schema.

## 7. Implementation Plan
1. Add `src/lsp_dependency_api_test.rs` to exercise `objectscript/dependencies` payload/filters end-to-end (EC-CAP-002).
2. Add service-level navigation tests that invoke actual LSP request handlers (not just workspace helpers).
3. Add `did_change` lifecycle regression tests for full and ranged edits.
4. Add dependency-focused normalization/idempotency tests (`sql` dedup, stale-edge removal after edits).
5. Add capability contract tests to ensure advertised capabilities and handlers remain aligned.

## 8. Execution Plan
- Local commands (when approved):
  - `cargo test`
  - `cargo test test_goto_definition_private_variable_procedure_block -- --nocapture`
  - `cargo test test_goto_implementation_includes_private_override -- --nocapture`
  - `cargo test test_dependency_tracker_extends_edges_and_oref_storage -- --nocapture`
  - `cargo test lsp_dependency_api_test` (once added)
- Pass criteria:
  - All `P0` scenarios pass.
  - No regressions in existing tests.
  - No flaky tests across two consecutive runs.
- Failure triage:
  - First classify by area (DEP/GDEF/GIMP/LSP/CAP).
  - Check whether failure is parser-node-shape drift vs semantic logic regression.
  - Add targeted fixture minimizing unrelated syntax.

## 9. Exit Criteria
- Required for sign-off:
  - All `P0` scenarios green.
  - At least 80% of `P1` scenarios green.
  - No known stale-state bug after edit/reindex flows.
- Not allowed unresolved:
  - Incorrect go-to-definition for private/public variables.
  - Missing expected override targets in go-to-implementation.
  - Dependency tracker silently missing class/method/sql/oref edges from supported syntax.

## 10. Deferred Scenarios
- EC-CAP-002 deferred until a dedicated `objectscript/dependencies` API test is added and stabilized.
- EC-RES-002 deferred until a stable large fixture corpus and runtime threshold are defined.

## 11. Execution Results
- Implemented scenarios:
  - EC-DEP-001/002/003/004/005/006/007/008/009/010/011/013
  - EC-GDEF-001/002/005/009
  - EC-GIMP-002, EC-GIMP-003
- Implemented endpoint:
  - `objectscript/dependencies` custom request added in `src/main.rs` and handled in `src/server.rs`.
- Additional implemented behavior since the initial draft:
  - document/workspace refactor command coverage for routine rewrites
  - XML host tracking plus injected ObjectScript diagnostic coverage for `Implementation` blocks
- Added fixtures:
  - `objectscript-tests/navigation/implementation/super.cls`
  - `objectscript-tests/navigation/implementation/sub_public.cls`
  - `objectscript-tests/navigation/implementation/sub_private.cls`
- Latest verification command:
  - `cargo test`
- Latest outcome:
  - `29 passed; 1 failed`
  - Failing test: `test::tests::refactors_old_dotted_do_into_generated_subroutines`
  - Failure summary: expected dotted-DO refactor indentation no longer matches the formatter's current output
  - Build warnings: unused imports in `src/test.rs`, and unused helper functions in `src/lsp.rs`

## Assumptions
- Dependency tracking is validated at semantic/workspace level now, and LSP exposure exists via `objectscript/dependencies`; dedicated API contract tests are pending.
- `goto_definition` scope in this phase is variable identifiers only.
- `goto_implementation` is currently expected to trigger from method-definition identifiers, not arbitrary call sites.
- Fixture classes in `objectscript-tests/` are authoritative for intended parsing behavior under grammar `1.7.13`.
- Deterministic single-process test execution is acceptable; no concurrency stress tests yet.

## Open Questions
- Should `goto_implementation` also resolve when invoked from a method call site token, not just definition tokens?
- For public variable names defined in multiple classes, should go-to-definition return all definitions or prefer inheritance-visible owner(s)?
- Should unresolved dynamic `$METHOD(...)` calls be retained as weaker dependencies (e.g., tagged unresolved) when class/method names are not literals?
- Do you want LSP capability advertisement reduced to implemented handlers now, or should we implement the missing handlers to match current advertisement?

## Evidence
- `src/main.rs:27` (custom method registration for `objectscript/dependencies`)
- `src/server.rs:27` (`objectscript_dependencies` request handler)
- `src/workspace.rs:2396` (`get_dependency_trackers` query helper)
- `src/lsp.rs` (`build_caps` advertises definition, implementation, diagnostics, refactor code actions/commands, and the experimental dependency provider flag)
- `src/lsp.rs:170` (`goto_definition` entry)
- `src/lsp.rs:230` (`goto_definition` handles `objectscript_identifier` path)
- `src/lsp.rs:291` (`goto_implementation` entry)
- `src/lsp.rs:350` (implementation path gated by `identifier` parent chain)
- `src/lsp.rs:503` (`did_change` incremental/full logic)
- `src/workspace.rs:535` (semantic rebuild pipeline entry)
- `src/workspace.rs:599` (`class_keyword_inheritance` + override index rebuild call)
- `src/workspace.rs:814` (method-call extraction during rebuild)
- `src/workspace.rs:843` (variable build/ref extraction during rebuild)
- `src/workspace.rs:848` / `src/workspace.rs:1147` (oref creation decision from `%New`)
- `src/workspace.rs:1348` (dependency tracker rebuild entry)
- `src/workspace.rs:1608` (oref usage extraction from syntax tree)
- `src/workspace.rs:1735` (external method dependency filter)
- `src/workspace.rs:1828` (sql dependencies attached to tracker)
- `src/workspace.rs:2118` (variable definition location resolution)
- `src/workspace.rs:2234` (method override lookup)
- `src/common.rs:758` (class/method extraction resilient to node-shape)
- `src/common.rs:864` (`%New` detection helper for oref creation)
- `src/common.rs:911` (method-call extraction including `class_method_call`, `relative_dot_method`, `$CLASSMETHOD`, `$METHOD`)
- `src/common.rs:1022` (`$CLASSMETHOD` extraction)
- `src/common.rs:1050` (`$METHOD` extraction)
- `src/global_semantic.rs:499` (class keyword inheritance)
- `src/global_semantic.rs:588` (override index builder)
- `src/test.rs:243` (existing sql dependency test)
- `src/test.rs:283` (existing method-call dependency test)
- `src/test.rs:344` (existing oref dependency test)
