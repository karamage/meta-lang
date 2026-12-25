# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [0.4.0] - 2026-12-25

Checks for the checks: `meta mutate` finds the rules a spec forgot, and `meta linearize` judges a recorded concurrent run. Ideas from [blood](https://github.com/anomalyco/blood), implemented independently (see [`docs/blood-integration-plan.md`](docs/blood-integration-plan.md)).

### Added
- **`meta mutate`** plants bugs in a spec's guards, steps, tables, functions and fairness, and lists those its claims do not catch, each with the shortest run that shows the difference. Equivalent mutants are recognised exactly and not counted. `--min-score`, `--target`, `--max-mutants`, `--format json` (`meta-mutation/v1`).
- **`meta linearize`** decides whether a recorded concurrent history (JSON Lines) is linearizable with a `machine` as the sequential specification, including calls with unknown outcomes. A failure names the first call that no order explains. `--format json` (`meta-linearizability/v1`).
- **`files … must contain <pattern> at most N times`**: a limit on the total number of matches, for debt that may shrink but not grow.
- **`files … must have live links`**: relative Markdown links, heading anchors and `#L10` line references must exist.
- **`files … must have at most N bytes`**.
- MCP tools `meta_mutate` and `meta_linearize` (19 in total), and matching sections in the `meta-verify` skill.
- `examples/linearizability`: a threaded shop with and without its lock.

### Changed
- `meta diff` pairs `at most N` rules whose number changed: a raised limit is `loosened` (breaking), a lowered one `tightened` (non-breaking). Lowering a line limit used to be reported as a removed check.

### Fixed
- `examples/escrow` now states the rule in its title. Nothing in it said that a dispute freezes the funds; `meta mutate` found the gap.
- Dead links in the README and the design notes, found by `live links`.

## [0.3.2] - 2026-12-24

`meta fmt` keeps every pair of parentheses that carries meaning, and `meta diff` sees when one moves.

### Fixed
- **`meta fmt` no longer changes what a spec means by dropping parentheses.** A failing property could verify after formatting. If you formatted a spec containing one of these shapes with 0.3.1 or earlier, check that it still says what you intended:
  - `(a implies b) implies c`, in any expression.
  - `let x = (a in s) in ...`, and `let` values that are themselves an `if`, `let` or quantifier.
  - In a `property`: `(eventually p) or q` and the like (`always`, `possibly`, `not eventually`; `and`, `implies`), `(p or q) and eventually r`, `(p iff q) leads_to r`, and a quantifier, `if` or `let` followed by another operator, as in `(forall x in s: p) and q`.
- `meta diff` reports a property that changed only in where its parentheses stand; `(eventually p) or q` and `eventually (p or q)` used to compare equal.
- Strings in properties and generated text keep characters such as the full-width space, which came out as an escape that `meta` could not read back.

## [0.3.1] - 2026-12-22

Import boundaries now catch a forbidden dependency however it is written, and say so when they cannot tell.

### Changed (behaviour)
- **Import boundaries catch dependencies they used to miss**, so a gate that passed may now fail. This affects `layers`, `acyclic imports`, component `forbids` and `internal`, `must not import`, `meta reconcile`, `meta scan` and the import evidence of `meta index`:
  - Rust paths written in place (`crate::infra::db::q()`), `super::`/`self::` paths, `use` inside a one-line body, and `crate::` in workspace members (`crates/*/src`).
  - TypeScript `paths` and `baseUrl` aliases from `tsconfig.json`/`jsconfig.json` (with `extends` and `references`), and `` import(`x`) ``.
  - Python `from pkg import submodule`, `importlib.import_module("x")`, `__import__("x")`, and source roots such as `src/`.
- **Unresolved imports are reported.** Computed module names and unexplained aliases turn a passing boundary check into a warning; `--strict` fails on it.
- An unresolved import or one inside the same component is no longer offered as an "allowed peer precedent".

### Fixed
- Rust character literals such as `'"'` no longer hide the imports after them, and import examples in Python docstrings are ignored.

## [0.3.0] - 2026-12-19

Verification results that say what was checked, how, and under which assumptions; ideas from Anthropic's Rattle research preview, implemented independently in Rust (see [`docs/rattle-integration-plan.md`](docs/rattle-integration-plan.md)).

### Changed (behaviour)
- **Markov `expect` on an incomplete graph is now indeterminate (`E0544`, exit 2)** instead of passing. A search cut by `depth`/`max_states` or with sampled inputs previously let a missing transition's probability land on the remaining states (a 2-step job reported mean cost 10 against a bound of 15 at `--depth 1`). Machines with weights or costs but no `expect` get `W0544`, no numbers, and `markov_withheld` in the JSON.
- **Exact cost tails**: the percentile solver no longer stops after 512 steps and renormalises the absorbed mass. `cost(c, pN) <= b` is decided as `P(cost <= b) >= N%` with certified lower and upper bounds; a geometric retry loop with success 1/200 now reports p99 = 919 (it was 490 and passed a bound of 512).
- **Chain classification by closed classes**: terminating, recurrent and mixed chains are told apart structurally. Mixed chains decide `prob(...)` but report cost metrics as indeterminate; recurrent chains report cost per step (`/step`).
- Every probability and mean is an interval from a residual-certified first-passage solve; an `expect` passes only when the whole interval satisfies it. All failed `expect`s are reported, not just the first.
- **TLA+ export is all or nothing per machine**: an untranslatable action (`choose` or `await` in a step, `var` locals) leaves the machine out instead of exporting a different `Next`, and the `\* TLC:` comment lists only emitted invariants and properties. `choose` no longer produces an unbound variable in TLA+ or SMT-LIB. SMT-LIB never encodes division by a value that may be zero.
- Evaluation errors from function contracts blame the right party: an argument outside a parameter's type points at the call and names the definition; a result outside the return type points at the definition and marks the call.

### Added
- `meta compile --emit tla|smt2 --coverage-out FILE` (JSON list of emitted, skipped and out-of-scope conditions with reasons) and `--require-complete` (exit 2 on any missing required condition, or when there is nothing to translate).
- `evidence` object in `meta verify --format json`: CLI version, input digest including recursive `include`s, overrides, and one result per condition (status, method, limits, reasons, effective fairness, threads, crashes, symmetry, quantitative bounds), plus warnings with target ids and positions. The agent format (and MCP `meta_verify`) lists every result not proved outright and every warning.
- `meta diff` compiles each revision with its own `include`s and reports same-named claims whose meaning changed, changed `assume`s and effective fairness, default fairness, bounds and crash settings (`review_required`), and dropped `proof exhaustive` or proofs that became bounded or sampled (`breaking`). Formatting-only edits produce no items.
- `scripts/smt-check.py` (z3 answers held to the coverage list) and a second TLC pass in `scripts/tlc-crosscheck.py`: every property `meta verify` proves is checked again as the export states it, with its own `\* TLC:` configuration, and a violated property must make `meta compile` refuse to export. Against TLC 2.x and z3 5.5: 144 cases, 0 mismatches; every SMT obligation of `examples/escrow` is `unsat`.
- Integration tests that run one spec's vectors and traces against several Escrow implementations, including two that share a bug, and replay saved failures offline.

## [0.2.2] - 2026-12-13

Quint-inspired verification semantics hardening, reproducible typed traces, simulation goal observation, ADR-015 ITF export, named `scenario` regression tests, offline conformance log validation, and LSP navigation upgrades.

### Verification Semantics & Input Completeness
- **Unified safety engine (`verify`, `sim`, `trace`)**: Extracted shared initial-state and single-step safety checks (`safety.rs`) distinguishing pass, violation, and evaluation errors across all three commands. `meta trace` now checks initial-state invariants and types at step 0, and `sim`/`trace` propagate evaluation errors (such as division by zero in invariants, `ensure`, `transition`, or `terminal`) with exit code 2 instead of silently passing.
- **Complete small finite input enumeration & explicit call evaluation (`inputs.rs`)**: Small finite cartesian products (`<= 64` combinations) are enumerated in full without per-parameter capping at 8. Explicit calls in `meta trace` (`action(k: val)`) are parsed and evaluated directly against parameter types and refinements independent of exploration sampling.
- **Honest indeterminate diagnostics (`E0539`)**: When action inputs are sampled and bounded probing cannot establish enabledness, `meta verify` reports `E0539` (unknown) instead of emitting false deadlocks (`E0535`), false dead actions (`E0536`), or unsound `enabled(...)`/fairness verdicts. `meta sim` explicitly notes when inputs are sampled.

### Reproducible Traces, Goal Observation & ITF Export
- **Lossless typed trace records (`meta-trace/v1`) & strict replay**: Added `meta verify --trace-out FILE [--machine M] [--goal G]` to extract shortest BFS `reachable` witnesses and safety counterexamples (including step-0 failures and machines exceeding 400 states), stamped with a length-prefixed SHA-256 `spec_digest` covering the spec and every recursively loaded `include`. Added `meta trace --replay FILE` to strictly re-evaluate from `init`, checking digest, duplicate keys, types, branch uniqueness, states, and outcome (reproduced violations exit 1 so CI never treats bugs as green).
- **Simulation goal observation**: Added `meta sim --observe NAME [--stop-on-hit] [--trace-out FILE]` to observe declared `reachable` goals at `init` and after every step without perturbing the PRNG stream; safety violations always take priority over observation hits.
- **Experimental ADR-015 ITF export**: Added `--trace-format itf` (`src/emit/itf.rs`) producing Apalache/Quint-compatible Informal Trace Format JSON (`#bigint`, `#set`, `#map`, unit/option variants, and `mbt::actionTaken`/`mbt::nondetPicks`).

### Regression Scenarios, Conformance Logs, LSP & MCP
- **Named `scenario` blocks**: Added `scenario Name { call ...; reject ...; expect ... }` inside `machine` blocks (parser, typechecker, verifier `E0543`, canonical `meta fmt`, VS Code grammar, `meta trace --scenario NAME`, and `meta trace --emit-scenario FILE`). Added [`examples/scenarios/escrow_scenarios.meta`](examples/scenarios/escrow_scenarios.meta).
- **Shrunk conformance failure logs & offline validation**: Refactored conformance checking (`log_validate.rs`) so shrinking only accepts candidates reproducing the same failure kind, added `meta check --save-failure FILE` (`meta-conformance-log/v1`), and added `meta trace --validate-log FILE` to validate recorded `meta-machine/v1` JSON logs offline with zero external processes.
- **LSP, MCP & Agent Skills**: Upgraded `meta lsp` with document version tracking (stale edit rejection), `textDocument/definition` (local & `include`d files), `textDocument/references`, and UTF-16 position handling for Unicode/Japanese specs. Added `meta_sim` and `meta_trace` to `meta mcp` (17 tools total, sharing the CLI kernel per `MCP_PARITY`) and updated built-in Agent Skills.

## [0.2.1] - 2026-12-12

- Added typed JSON contracts. Bind a single value with `as` or every item in a non-empty array with `each`, then evaluate `ensure` using the same types, functions and decisions as the model. See the [release example](examples/release/gate.meta).
- Added `proof exhaustive` and coverage metadata for decisions and laws. The compiler rejects incomplete searches that previously stopped silently at the law, decision and machine choice limits.
- Fixed dependent quantifier domains, duplicate proof names, integer overflow in `sum` and `abs`, outlying decision thresholds and missing string partitions. Nested quantifiers now require fully enumerable domains.
- JSON checks share one document per path per run. Duplicate object keys, invalid refinements at call boundaries and missing Boolean `ok` fields in machine responses now fail validation.

## [0.2.0] - 2026-12-12

Cognition Index (`meta.index`), a 15-tool MCP server (`meta mcp`), and deep AEL-parity hardening across static analysis, component governance, agent hooks, Workbench analytics, exporters, and LSP — after studies of [AOCI-CODE](https://github.com/aoci-spec/aoci-code) and [AEL](https://github.com/0xff-ai/ael).

### Static Analysis & Architecture Governance
- **Grouped Rust `use` expansion & comment/test masking:** `imports::extract` now expands nested brace-grouped Rust imports (`use crate::{a, b::{self, c}}`), strips comments/raw strings cleanly, excludes `#[cfg(test)]` blocks/items from boundary checks, and supports JVM external packages. `check_layers` shares the unified `import_hits_fileset` resolver across all languages.
- **Smarter symbol & `@meta-label` extraction:** Balanced delimiter signature headers (handling `where` clauses and TS destructured object params), qualified Rust `impl Type` methods (`Type::method`), TypeScript class methods & test blocks, Java/Kotlin symbol extraction, non-greedy `@meta-label` scopes, and edit-distance paste-ready anchor fix recipes.
- **Component `internal` visibility:** Declare `internal` (or `visibility internal`) on a child component so imports from outside its `parent` subtree fail the gate deterministically.
- **Bound verifier locking (`verified_by`):** Component `verified_by` test files are SHA-256 pinned in `meta.lock` (`verifier:<path>`) so weakening or tampering with a bound test fails the gate.
- **Enforced waiver expiration:** Real calendar-date validation (`YYYY-MM-DD`, leap-year accurate) plus runtime expiration enforcement — expired waivers never suppress failures and are surfaced in `meta check`, `meta doctor`, and the Workbench.
- **Check flags & NDJSON piping:** Added `meta check --strict`, `--only-new` (baseline diff via `git archive`), `--static-only`, and `--format ndjson`.

### Agentic CLI, Hooks, Workbench, Exporters & LSP
- **Real-time `PostToolUse` hook:** `meta hook claude-post-tool-use` runs fast `--only-new --static-only` checks after every file edit, blocking only on newly introduced violations and notifying on resolution. `meta hook install claude-code` and `meta init --claude` wire all 4 hooks (`SessionStart`, `PreToolUse`, `PostToolUse`, `Stop`) anchored on `$CLAUDE_PROJECT_DIR`.
- **Staged-index `git-pre-commit` hook:** Checks out the exact staged Git index into an isolated temp snapshot (with EOL filters disabled) so unstaged worktree edits cannot mask staged violations; refuses to modify external `core.hooksPath`; adds `meta hook status` and `--root` support.
- **Deep semantic `meta diff`:** Diffs individual requirement checks & `advisory` downgrades, component `owns`/`packages`/`internal`/`lock symbol`/`lock label`/`verified_by`, ADR `rejected` alternatives & `governs`, individual waivers & expiry extensions, and formal `machine`/`decision`/`law` proofs; adds `<!-- meta-pr-review -->` HTML-escaped PR comments.
- **`meta scan --anchors` & composable piping:** Paste-ready `lock symbol` / `lock label` / `verified_by` recipes; real symbol/label slices in `meta inspect --snippets`; `meta map --mermaid --with-check` live violation overlay; batch stdin (`- --stdin-format lines|json`) on `contract`, `inspect`, and `history`; `meta watch --static-only` with nanosecond + Git HEAD stamps.
- **Workbench upgrades (`meta serve`):** Shared `Workspace` snapshot building, HTTP socket timeouts, interactive **Boundary Matrix** (`uses` / `forbids` / live violations), live **Contract Diff** tab, **Waiver Audit** & **Symbol Coverage Meter**, 5s live auto-refresh toggle, and host-path redaction on static HTML exports.
- **Exporters & LSP:** `--emit markdown` & `--emit agent-prompt` include components, ADRs, rejected alternatives, and waivers; `--emit github-actions` uses fast prebuilt installation + `--strict` + `meta diff`; `meta lsp` adds hover for `adr`, `component`, `waive`, and `law`.
- **Packaging & security:** `install.sh` verifies `.sha256` digests, `action.yml` uses the pinned action checkout's `install.sh`, and added `SECURITY.md` + GitHub issue/PR templates.

### Cognition Index (`meta.index`)
- **Format:** one line per file, `name [LDIS] @sha256:12 F: ... | R: ... | A: ... | S: ...` (function, read-together relations, API, non-obvious constraints), grouped by `== dir/ ==` sections and rendered canonically. Tag dictionary and `S` budgets live in the index header; field limits belong to the binary.
- **Machine contract:** entries are bound to the CRLF-normalized SHA-256 of their source (**stale** on change), every `R` path must exist, every `A` identifier must be declared in or used by the file's code (hallucinated APIs are rejected), tags must come from the dictionary, the scale tag is computed from the line count, and `S` is budgeted by importance. Drift is reported as stale / missing / invalid / orphan.
- **Gate:** `files <glob> must be indexed [in "<path>"]` (new check kind `indexed`).
- **`meta index`:** `init`, `status`, `plan` (work queue with `source_sha`, public symbols, imports, importers, owning component and current entry; stale first, then by fan-in), `set`, `apply` (JSON batch), `confirm`, `rm`, `show` (token-budgeted chunks with cursors and `--json`), `impact` (reverse closure over `R`, importers, consumer components), `search`, `stats` (coverage and compression), `fmt`.
- **Safe writes:** all-or-nothing batches, compare-and-swap on the source hash the author read and on the index file, atomic temp-file rename.
- **Integration:** `meta contract` shows the file's entry, its state, and the files that list it in `R`; `meta map` reports index coverage; the Claude Code SessionStart hook injects the whole index when it fits in 8,000 tokens; `meta doctor` reports index drift; the Workbench (`meta serve`, `--emit workbench`) has a filterable Cognition Index view and `/api/index`.
- New Agent Skill `meta-index`, offline guide `meta doc index`, and the `indexed` keyword in the VS Code grammar.

### MCP server (`meta mcp`)
- stdio JSON-RPC server (protocol 2025-06-18, 2025-03-26, 2024-11-05) with 15 tools: `meta_map`, `meta_contract`, `meta_check` (`strict`/`only_new`/`static_only`), `meta_verify`, `meta_inspect` (`snippets`), `meta_reconcile`, `meta_scan` (`anchors`), `meta_diff`, `meta_history`, `meta_index_overview`, `meta_index_plan`, `meta_index_update`, `meta_index_search`, `meta_index_impact`, `meta_index_status`. Every tool runs the `meta` binary itself, so MCP, CLI, CI and hooks share one verdict.
- `meta mcp install <claude-code|cursor|vscode|codex|all>` merges a server entry into the project's MCP config using `meta` on PATH, so the file is portable and safe to commit (`--absolute` pins this binary instead). `meta mcp tools` lists the catalogue.

### Self-hosting
- `gate.meta` gains the `COGNITION_INDEX` and `MCP_PARITY` ADRs (with rejected alternatives) and `req COGNITION`; `meta.lock` pins `verifier:tests/formal.rs`; this repository ships a fully indexed [`meta.index`](meta.index) (84/84 fresh files).

## [0.1.2] - 2026-12-11

Source-bound architecture modeling, Architectural Decision Records (`adr`) with rejected alternatives, formatter-invariant signature & `@meta-label` locking, brownfield codebase intelligence, and a zero-dependency live local Workbench (`meta serve`), inspired by [AEL](https://github.com/0xff-ai/ael).

### Architecture, Decisions & Drift Protection
- **`adr` declarations:** Record `statement`, `rationale`, `reject <slug> "..."` (`rejected_alternatives`), `governs`, and `status` (`active | challenged`). Attach to `component.forbids`, `req`, or individual checks via `per <ADR>`. Failing checks surface the decision rationale and warn agents not to re-propose rejected alternatives.
- **`component` declarations:** Model internal and `external` components with `owns`, `packages`, `parent` hierarchy (inherited `forbids` and subtree expansion), `uses`, `forbids ... per <ADR>`, `lock symbol`, `lock label`, and `verified_by` (automatically pinned in `meta.lock`). Includes live allowed-peer import precedents on forbidden boundary violations.
- **Formatter-invariant symbol locking & `@meta-label` sections:** `lock symbol "<name>" [in "<file>"]` hashes normalized declarations across Rust, TS/JS, Python, Go, and C/C++ into `meta.lock`; `lock label "<tag>"` hashes comment-stripped code tokens inside `// @meta-label <tag>` or `# @meta-label <tag>` blocks. `meta lock` prints reviewable deltas.
- **Auditable waivers (`waive`):** Temporary exceptions with mandatory `reason`, optional `in "<glob>"` scope, optional ISO `expires`, and automatic unused-waiver reporting.
- **C/C++ `#include` import extraction** added alongside Rust, TypeScript/JS, Python, Go, Java, Kotlin, and Scala.

### Agentic Engineering Loop & Workbench
- **`meta serve` & `--emit workbench`:** Built-in zero-dependency pure-Rust HTTP server (DNS-rebinding Host guard, GET-only `/api/*` endpoints, path-traversal guard) serving an interactive dark/light Swiss-editorial Workbench UI (System Architecture Atlas, State Machine Stepper, Live Health Check, Per-File Edit Contract + Source Viewer, Reconcile & Hotspots, ADRs, `.meta` Source Browser, and `⌘K` Jump palette) — plus static offline HTML export for GitHub Pages.
- **`meta contract <file>`:** Per-file edit obligations (owning component & layer, protected status, forbidden imports, governing ADRs + rejected alternatives, locked symbol/label status, verifiers, and verify command) for existing and prospective files.
- **`meta map [--mermaid]`**, **`meta inspect <id> --max-tokens N`**, and **`meta history <id>`:** Zero-source-read system map, token-budgeted entity inspector with deterministic shedding & omitted ledger, and ADR + Git provenance history.
- **`meta scan` & `meta reconcile`:** Zero-config codebase topology, manifest discovery, Tarjan SCC cycle detection, one-way boundary candidates, Git churn hotspots (`commits × LOC`), hidden temporal coupling (co-change without imports), public symbol coverage, cohesion, and Robert Martin instability metrics.
- **`meta diff [--base REV] [HEAD]`:** Structured semantic diff classifying Breaking / Review Required / Non-Breaking changes across `gate.meta` and `meta.lock`, with `--fail-on-breaking` and collapsible `--pr-comment` Markdown.
- **`meta setup`**, **`meta watch [--ndjson]`**, **`meta doctor`**, **`meta doc [topic]`**, **`meta hook install/uninstall <claude-code|git-pre-commit|all>`**, `SessionStart` hook injecting `meta map`, and a 5th Agent Skill (`meta-arch`).
- New showcase example [`examples/architecture/redis_reactor.meta`](examples/architecture/redis_reactor.meta) and self-dogfooding in [`gate.meta`](gate.meta) (15 components, 2 ADRs, locked symbols, `@meta-label ruler-guard`).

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

[0.4.0]: https://github.com/karamage/meta-lang/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/karamage/meta-lang/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/karamage/meta-lang/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/karamage/meta-lang/compare/v0.2.2...v0.3.0
[0.2.2]: https://github.com/karamage/meta-lang/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/karamage/meta-lang/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/karamage/meta-lang/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/karamage/meta-lang/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/karamage/meta-lang/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/karamage/meta-lang/releases/tag/v0.1.0
