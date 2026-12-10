# Examples

| Example | Tier | Shows |
|---|---|---|
| [`slugify/`](slugify/gate.meta) | standard | A complete, runnable gate: `cases` tables, a `forall` property over Unicode input, `trace`, protected acceptance tests. Run it with `meta check examples/slugify/gate.meta`. |
| [`typescript-payments/`](typescript-payments/gate.meta) | critical | What the strictest tier demands: ids and traces everywhere, timeouts, import boundaries, reversible migrations, property tests, no escape hatches. |
| [`rust-service/`](rust-service/gate.meta) | standard | Hexagonal layering with `crate::` imports, `env` options, advisory size limits. |
| [`prototype/`](prototype/gate.meta) | prototype | The lightest gate that still means something. |
| [`claude-code/`](claude-code/.claude/settings.json) | | The hooks `meta init --claude` installs. |

Every example is compiled and format-checked by the test suite.
