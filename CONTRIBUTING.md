# Contributing to meta-lang

Thanks for your interest! Bug reports, language design discussions and pull requests are all welcome.

## Development

```sh
cargo build
cargo test
cargo run -- check          # meta-lang's own quality gate (see gate.meta)
```

Every change must pass `meta check`. That runs `cargo fmt --check`, `cargo clippy -D warnings`, the full test suite and the runnable examples, checks the binary's exit-code contract, and enforces the layering rules and hygiene checks in [`gate.meta`](gate.meta). CI runs the same gate against `origin/main`.

`tests/**` and `gate.meta` are protected. If your change needs to modify them (for example to add an end-to-end test for a new feature), say so in the PR. That is expected for features, and a maintainer re-runs `meta lock` when merging.

## Layout

| Path | What |
|---|---|
| `src/syntax/` | Lexer, AST, parser (with error recovery) and the expression printer |
| `src/sema/` | Types, refinement types, type checking and the expression evaluator |
| `src/verify/` | `meta verify`: laws, decision-table proofs, state-machine model checking, test-vector and trace synthesis |
| `src/compile/` | Name resolution, validation, tier policies, lowering to the IR |
| `src/ir.rs`, `src/lock.rs` | The compiled gate plan; `meta.lock` |
| `src/engine/` | Execution: file index, git, processes, imports/symbols/architecture, Cognition Index, JSON rules, property testing, conformance and shrinking |
| `src/report/` | `human`, `agent`, `json`, `github`, `sarif`, and `ndjson` output |
| `src/emit/` | `meta compile --emit` (plan, json, markdown, TLA+, SMT-LIB, DOT, HTML explorer, offline Workbench, scaffolds, agent-prompt, github-actions) |
| `src/intel/` | `scan` (with `--anchors`), `reconcile`, `map`, `contract`, `inspect`, `history`, `diff`, and Cognition Index planning |
| `src/serve/` | Zero-dependency local HTTP Workbench server (`meta serve`) and embedded SPA |
| `src/fmt/`, `src/lsp.rs`, `src/mcp.rs` | `meta fmt`, built-in LSP (`meta lsp`), and 15-tool MCP server (`meta mcp`) |
| `src/hook.rs`, `src/init.rs`, `src/ops.rs` | Agent hooks (`SessionStart`, `PreToolUse`, `PostToolUse`, `Stop`), staged-index Git pre-commit, `setup`, `watch`, `doctor` |
| `tests/{cli,formal,arch_intel,cognition}.rs` | End-to-end tests against real git repositories |

Every Rust source file under `src/` also has a hash-bound line in [`meta.index`](meta.index). After editing a file, refresh it with `meta index plan` and `meta index set`.

Layers only depend downwards, in the order listed under `layers` in [`gate.meta`](gate.meta), and the module graph has no cycles. The gate enforces both.

## Validating the exporters

`--emit tla` and `--emit smt2` are not exercised by the gate, because TLC and z3 are not dependencies. When you change `src/emit/`, run them by hand:

```sh
meta compile examples/escrow/escrow.meta --emit tla > escrow.tla
printf 'SPECIFICATION Spec\nINVARIANTS TypeOK Conservation\nPROPERTIES Settles\n' > escrow.cfg
java -cp tla2tools.jar tlc2.TLC escrow           # expect: No error has been found, 7 distinct states

meta compile examples/escrow/escrow.meta --emit smt2 | z3 -in   # expect: unsat on every line
```

The header comment of every exported module lists the `INVARIANTS` and `PROPERTIES` to put in the `.cfg`. When you change liveness or fairness, also check that TLC and `meta verify` disagree in the same way on a broken variant: remove `fair` from `refund` in the spec (`meta verify` reports E0540) and delete `WF_vars(refund)` from the exported module (TLC reports `Temporal property Settles was violated`). `scripts/tlc-crosscheck.py target/release/meta tla2tools.jar` runs 144 fairness and property combinations through both and fails on any disagreement.

## Adding a check kind

1. Parse it in `src/syntax/parser/` and add it to the AST.
2. Validate and lower it in `src/compile/` to a new `ir::CheckKind`. Report every mistake as a diagnostic with a code; never let a malformed spec reach the engine.
3. Execute it in `src/engine/mod.rs`, returning findings with locations.
4. Teach `src/fmt.rs` to print it, then add a default hint in `ir::Check::effective_hint`.
5. Document it in `docs/language.md` and, for new codes, `docs/diagnostics.md`.

## Diagnostics

Error messages are part of the product. A good diagnostic points at the exact span, says what was expected, and offers a `help:` line with the fix.
