# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [0.1.1] - 2026-12-11

Full temporal logic, concurrency, symmetry reduction, Markov chain SLAs, simulation, interactive exploration, and AI agent skills, after a study of [FizzBee](https://github.com/fizzbee-io/fizzbee).

### Formal models

- Full LTL temporal logic + branching `possibly`: `property` now accepts arbitrary nested formulas with `until`, `unless` (weak until), `implies`, `and`, `or`, `not`, `always`, `eventually`, `leads_to`, and CTL `possibly` (crash-free reachability), checked via a Vardi–Wolper generalized Büchi automaton with Emerson–Lei fair SCC refinement.
- Per-property fairness assumptions: `property Name assume { fault a, fair b, strong fair c, unfair d } { ... }` checks a property under different scheduler assumptions without duplicating the machine (E0527).
- `enabled(action)` state predicate for one-step lookahead (`ENABLED`-style safety and liveness properties, ignoring search bounds and excluding crashes).
- `Map<K, V>` first-class immutable map type with `{=>}` / `{ k => v }` literals, indexing (`m[k]`), `k in m`, `forall k in m`, and builtins `map`, `put`, `get`, `get_or`, `remove`, `keys`, `values`, `contains`, `len`, `is_empty`.
- Nominal symmetry reduction: `symmetric type Node = N1 | N2 | N3` canonicalizes states during exploration for up to `N!` state-space reduction, with an automatic soundness guard (`W0545`) when a literal variant is referenced.
- Durable vs volatile state: `ephemeral` fields in `machine state { ... }` reset to their `init` values on node crashes when `crashes true` is enabled.
- Nondeterministic `choose x in collection` inside `step` blocks for state-dependent branching (disables the step when empty).
- Probabilistic & performance modeling: `weight N` and `cost counter = N` on actions plus quantitative SLA assertions `expect prob(p) >= 99%`, `expect cost(latency) <= 60`, `expect cost(latency, p95) <= 200` (E0542), solved directly via exact Discrete-Time Markov Chain analysis (absorption / steady-state distribution, mean cost, and `p50`/`p90`/`p95`/`p99` absorption percentiles).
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
- `--emit html` (`explorer`): zero-dependency, offline interactive HTML State-Space & Trace Explorer with field diffs, keyboard navigation, SVG state graph, and Markov analytics.
- `--emit scaffold-py|scaffold-ts|scaffold-go|scaffold-rust`: typed Model-Based Testing adapter scaffolds implementing `meta-machine/v1` and `meta-decision/v1`.
- `meta sim`: randomized Monte Carlo state-machine simulator with coverage histograms and weighted sampling for large models.
- `meta trace`: guided trace replay with field diffs (`Δ`) and `--extend N` lookahead.
- `meta verify --depth N --max-states N --threads N --crashes true|false`: override search bounds from the CLI without editing the spec.
- `meta init --skills`: install standard AI Coding Assistant Agent Skills (`meta-spec`, `meta-verify`, `meta-debug`, `meta-bind`) into `.claude/skills/`.
- Showcase examples: `examples/concurrency/` (inventory race, lock-ordering deadlock, retries), `examples/distributed/` (WAL + ephemeral cache crash recovery with symmetry reduction, temporal ticket loophole), and `examples/performance/` (payment gateway Markov SLA).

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

[0.1.1]: https://github.com/karamage/meta-lang/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/karamage/meta-lang/releases/tag/v0.1.0
