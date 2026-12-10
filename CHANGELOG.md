# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-10

Initial release.

### Formal models

- `meta verify`:
  - Types: enums, records, `Option`/`List`/`Set`, and refinement types (`Int where self >= 0`), proved inhabited.
  - Pure functions (`fn`), `law`s checked over their domains, and expressions with `if`, `let … in`, `match`, quantifiers and Euclidean `/` and `%`.
  - `decision` tables, proved complete, consistent (`policy disjoint` or `first_match`), free of dead rows and well-typed, with the exact missing or conflicting input as the counterexample. Tables can be called like functions.
  - `machine`s: breadth-first model checking of invariants, `ensure` postconditions (`old.x` is the pre-state), refinement types after every step, deadlocks and unreachable actions, with the shortest counterexample trace.
  - Every result states whether it is exhaustive or bounded.
- Conformance testing with `bind json` and `bind cli` (protocols `meta-decision/v1` and `meta-machine/v1`). Test vectors and traces are synthesized from the verified model, run in parallel, and failing traces are shrunk against the real implementation.
- `include` for sharing types, functions and laws between specs.
- `meta compile --emit tla|smt2|agent-prompt`. The TLA+ module states laws as `ASSUME`s and machines as `Init`/`Next`/`Spec`; the SMT-LIB file restates laws, tables and inductive invariant preservation. Both translate `match`, and leave out (with a comment) anything they cannot encode exactly, including everything that depends on it. Markdown output renders machines as Mermaid diagrams and decision tables as truth tables.
- The `examples/escrow` showcase.

### Quality gates

- The `.meta` specification language: `spec`, `tier`, `base`, `protect`, `let`, `req`, `doc`, `trace`, and the checks `file`, `files … must (not) contain`, `must have at most N lines`, `must not import`, `added lines in`, `each … requires`, `run`, `cases` tables and `forall` property tests with shrinking.
- A compiler with rustc-style diagnostics, stable error codes, "did you mean" suggestions and tier policies (`prototype`, `standard`, `critical`).
- Gate integrity: protected files are verified against the git diff base and SHA-256 pins in `meta.lock`; command checks are skipped when the ruler was tampered with.
- `layers`, `files … must have acyclic imports` (shortest cycle reported), and `json` assertions on structured files.
- Built-in patterns: `ESCAPE_HATCHES`, `TEST_SKIPS`, `DEBUG_LEFTOVERS`, `SECRETS`, `CONFLICT_MARKERS`, `TODO_MARKERS`.
- Reporters: `human`, `agent`, `json`, `github` (annotations and job summary), `sarif`.
- `meta compile --emit plan|json|markdown|github-actions`, `meta fmt`, `meta lock`, `meta init`, `meta lsp`.
- Claude Code integration: `meta hook claude-guard` (PreToolUse) and `meta hook claude-stop` (Stop).
- A reusable GitHub Action and an install script for prebuilt binaries.

[0.1.0]: https://github.com/karamage/meta-lang/releases/tag/v0.1.0
