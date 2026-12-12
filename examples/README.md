# Examples

| Example | Tier | Shows |
|---|---|---|
| [`release/`](release/gate.meta) | standard | Verify a release policy with `proof exhaustive` and apply its decision table to every deployment in a JSON report. Run `meta check examples/release/gate.meta`. |
| [`architecture/redis_reactor.meta`](architecture/redis_reactor.meta) | standard | Unified architecture + formal verification in one file: `adr` with `rationale` and `reject` (rejected alternatives), `component` ownership & `forbids ... per`, C `#include` boundary checking, `lock symbol`, `@meta-label`, and a formally verified `ReactorBarrier` state machine with LTL liveness. |
| [`escrow/`](escrow/escrow.meta) | standard | Formal models end to end: a decision table proved complete and disjoint, a law that calls it, and a state machine model-checked with `meta verify`, then a Python implementation held to both with `bind json`. `ESCROW_BUG=1 meta check examples/escrow/escrow.meta` plants a bug and shows the shrunk trace. |
| [`concurrency/inventory.meta`](concurrency/inventory.meta) | standard | Concurrency end to end: a non-atomic `checkout` (reserve, charge, commit) runs as two threads that can crash between steps. `meta verify` checks every interleaving, a liveness property proves crashed reservations come back, and `inventory.py` is held to the sequential view with `bind json`. The comments show two edits that break it: a check-then-act race and a missing `fair`. |
| [`concurrency/transfers.meta`](concurrency/transfers.meta) | standard | Two opposite transfers that lock both accounts. Locking in one global order verifies; locking the source first deadlocks, and `meta verify` names both blocked steps. Uses `at(transfer.move)`, `Set` builtins and a `leads_to` property. |
| [`concurrency/retries.meta`](concurrency/retries.meta) | standard | Liveness under faults: a job that may crash and be retried. `fault action` (finitely many crashes), weak versus `strong fair`, `eventually`, `eventually always`, a `transition` rule and a `reachable` goal. |
| [`distributed/cache_recovery.meta`](distributed/cache_recovery.meta) | standard | Distributed WAL + `ephemeral` cache crash recovery across 3 interchangeable nodes with `symmetric type Node` (exact 6× symmetry reduction), `Map<Node, Ver>`, `enabled(recover)`, `always possibly` and per-property `assume { fault commit }`. |
| [`distributed/ticket_loophole.meta`](distributed/ticket_loophole.meta) | standard | Temporal business-rule verification: full LTL `always (tier == Basic implies always not refunded)`, `(not refunded) unless booked` and `possibly refunded` catching multi-step loopholes that state invariants miss. |
| [`performance/payment_sla.meta`](performance/payment_sla.meta) | standard | Probabilistic & performance modeling with exact Discrete-Time Markov Chains: `weight`, `cost latency` / `cost retries`, and quantitative SLA assertions (`expect prob(...) >= 99%`, `expect cost(latency, p95) <= 200`). |
| [`slugify/`](slugify/gate.meta) | standard | A complete, runnable gate: `cases` tables, a `forall` property over Unicode input, `trace`, protected acceptance tests. Run it with `meta check examples/slugify/gate.meta`. |
| [`typescript-payments/`](typescript-payments/gate.meta) | critical | What the strictest tier demands: ids and traces everywhere, timeouts, import boundaries, reversible migrations, property tests, no escape hatches. |
| [`rust-service/`](rust-service/gate.meta) | standard | Hexagonal layering with `crate::` imports, `env` options, advisory size limits. |
| [`prototype/`](prototype/gate.meta) | prototype | The lightest gate that still means something. |
| [`claude-code/`](claude-code/.claude/settings.json) | | The hooks `meta init --claude` installs. |

Every example is compiled and format-checked by the test suite, and the runnable ones (`slugify`, `escrow`, `concurrency/inventory`) are run by this repository's own gate.
