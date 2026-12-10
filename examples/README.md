# Examples

| Example | Tier | Shows |
|---|---|---|
| [`escrow/`](escrow/escrow.meta) | standard | Formal models end to end: a decision table proved complete and disjoint, a law that calls it, and a state machine model-checked with `meta verify`, then a Python implementation held to both with `bind json`. `ESCROW_BUG=1 meta check examples/escrow/escrow.meta` plants a bug and shows the shrunk trace. |
| [`slugify/`](slugify/gate.meta) | standard | A complete, runnable gate: `cases` tables, a `forall` property over Unicode input, `trace`, protected acceptance tests. Run it with `meta check examples/slugify/gate.meta`. |
| [`typescript-payments/`](typescript-payments/gate.meta) | critical | What the strictest tier demands: ids and traces everywhere, timeouts, import boundaries, reversible migrations, property tests, no escape hatches. |
| [`rust-service/`](rust-service/gate.meta) | standard | Hexagonal layering with `crate::` imports, `env` options, advisory size limits. |
| [`prototype/`](prototype/gate.meta) | prototype | The lightest gate that still means something. |
| [`claude-code/`](claude-code/.claude/settings.json) | | The hooks `meta init --claude` installs. |

Every example is compiled and format-checked by the test suite, and the runnable ones (`slugify`, `escrow`) are run by this repository's own gate.
