# Contributing to meta-lang

Thanks for your interest! Bug reports, language design discussions and pull requests are all welcome.

## Development

```sh
cargo build
cargo test
cargo run -- check          # meta-lang's own quality gate (see gate.meta)
```

Every change must pass `meta check`. That runs `cargo fmt --check`, `cargo clippy -D warnings`, the full test suite and the runnable example, and enforces the layering rules and hygiene checks in [`gate.meta`](gate.meta). CI runs the same gate against `origin/main`.

`tests/**` and `gate.meta` are protected. If your change needs to modify them (for example to add an end-to-end test for a new feature), say so in the PR. That is expected for features, and a maintainer re-runs `meta lock` when merging.

## Layout

| Path | What |
|---|---|
| `src/syntax/` | Lexer, AST and parser (with error recovery) |
| `src/compile/` | Name resolution, validation, tier policies, lowering to the IR |
| `src/ir.rs` | The compiled gate plan |
| `src/engine/` | Execution: file index, git, processes, imports, property testing |
| `src/report/` | `human`, `agent`, `json` and `github` output |
| `src/fmt.rs`, `src/emit.rs` | `meta fmt` and `meta compile --emit` |
| `src/hook.rs`, `src/init.rs` | Agent hooks and project scaffolding |
| `tests/cli.rs` | End-to-end tests against real git repositories |

Layers only depend downwards: `syntax → compile → engine → report`. The gate enforces it.

## Adding a check kind

1. Parse it in `src/syntax/parser.rs` and add it to the AST.
2. Validate and lower it in `src/compile/` to a new `ir::CheckKind`. Report every mistake as a diagnostic with a code; never let a malformed spec reach the engine.
3. Execute it in `src/engine/mod.rs`, returning findings with locations.
4. Teach `src/fmt.rs` to print it, then add a default hint in `ir::Check::effective_hint`.
5. Document it in `docs/language.md` and, for new codes, `docs/diagnostics.md`.

## Diagnostics

Error messages are part of the product. A good diagnostic points at the exact span, says what was expected, and offers a `help:` line with the fix.
