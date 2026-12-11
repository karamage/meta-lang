# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

Concurrency and liveness, after a study of [FizzBee](https://github.com/fizzbee-io/fizzbee).

### Formal models

- Liveness: `property` with `eventually p`, `always eventually p`, `eventually always p`, `p leads_to q` (and `always p`). Checked on the explored graph by searching for fair strongly connected components (Emerson–Lei); a violation (E0540) is reported as a lasso, a trace followed by the loop that repeats forever, with a hint that names the action whose fairness would rule it out.
- Fairness, with TLA+ semantics: `fair action` (weak), `strong fair action` and `fault action` (may happen only finitely often, so it never closes a counterexample loop).
- Multi-step actions: several `step label { ... }` blocks make an action non-atomic. It runs as a thread, other actions interleave between its steps, `var` declares thread-local variables, and `await p` blocks a step until `p` holds. `verify { threads N }` bounds the running threads (default 2) and `verify { crashes true }` lets a thread crash between any two steps.
- `running(action)` and `at(action.step)` count running threads in invariants, guards and properties.
- Deadlocks between threads (E0535) name every blocked step and its `await`.
- `transition Name { p }`: a rule on every step, with `old.f` for the pre-state (E0538). `reachable Name { p }`: a state that must be reachable (E0541, W0541).
- Collection builtins: `insert`, `remove`, `append`, `set_at`.
- `bind` tests multi-step actions in their sequential view.
- `--emit tla` adds `WF_vars`/`SF_vars` for fair actions, temporal properties as operators (guarded by `FaultsStop` when the machine has `fault` actions), `transition` rules as `[][...]_vars` and `reachable` goals as invariants to falsify. TLC agrees with `meta verify` on all 144 combinations of fairness, faults and temporal operators in `scripts/tlc-crosscheck.py`. Machines with multi-step actions are left out.
- `--emit dot`: the explored state graph of every machine for Graphviz.
- `examples/concurrency/`: an inventory race with crashes and a bound Python implementation, a lock-ordering deadlock, and retries under faults. The escrow example gains a `Settles` liveness property.

### Fixes

- `meta fmt` no longer drops comments inside `machine` blocks.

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
