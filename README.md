<h1 align="center">meta-lang</h1>

<p align="center">
  <b>A specification language that checks the spec first, then holds your code to it.</b><br>
  Write rules as types, decision tables, and state machines. <code>meta verify</code> model-checks them in milliseconds —<br>
  races, deadlocks, crash recovery, full LTL + <code>possibly</code> under fairness, symmetry reduction, and exact Markov chain latency/SLA bounds —<br>
  then <code>meta check</code> runs your real implementation (in any language) against the same model as a Quality Gate for CI and AI coding agents.
</p>

<p align="center">
  <a href="https://github.com/karamage/meta-lang/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/karamage/meta-lang/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.88%2B-orange">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue">
  <a href="README.ja.md"><img alt="日本語" src="https://img.shields.io/badge/README-日本語-red"></a>
</p>

<p align="center">New to meta-lang? A step-by-step beginner's guide (in Japanese) is at <a href="https://karamage.github.io/meta-lang/">karamage.github.io/meta-lang</a>.</p>

<p align="center"><img src="docs/assets/demo.svg" alt="meta verify printing a five-step counterexample" width="760"></p>

---

## Two bugs, one file

Here is part of [`examples/escrow/escrow.meta`](examples/escrow/escrow.meta), an escrow service written as a state machine:

```meta
type Status = Open | Funded | Disputed | Released | Refunded
type Cents = Int where self >= 0 and self <= 10_000

machine Escrow {
  state {
    status: Status,
    held: Cents,
  }

  init {
    status: Open,
    held: 0,
  }

  terminal {
    status in [Released, Refunded]
  }

  invariant Conservation {
    status in [Funded, Disputed] iff held > 0
  }

  action deposit(amount: Int where self in [100, 2_500]) {
    require status == Open
    step {
      status = Funded
      held = amount
    }
  }

  action release() {
    require status == Funded
    step {
      status = Released
      held = 0
    }
  }

  // dispute() and refund() omitted
  bind json "python3 escrow.py machine"
}
```

**Bug 1 is in the spec.** Someone adds a `top_up(amount)` action. Each top-up is a legal amount, but nothing bounds the total. `meta verify` explores every reachable state, never runs a line of the implementation, and comes back in milliseconds with the shortest path to a balance outside `Cents`. That is the screenshot above: five steps, pointing at the assignment that overflows.

**Bug 2 is in the code.** The spec is fine, but `escrow.py` lets `release()` through while a dispute is open. `meta check` synthesizes traces from the verified model, replays them against the implementation over a small JSON protocol, and judges every step with the model. The failing trace had 6 steps; it is shrunk to the 3 that matter:

<p align="center"><img src="docs/assets/conformance.svg" alt="meta check shrinking a failing trace to three steps" width="860"></p>

The same file also holds the fee table, a law about it, and the rules that keep the gate honest. Run it yourself:

```sh
meta verify examples/escrow/escrow.meta
meta check  examples/escrow/escrow.meta
ESCROW_BUG=1 meta check examples/escrow/escrow.meta    # plants bug 2
```

## Races, deadlocks and "eventually"

Business rules break between the lines of code, too. [`examples/concurrency/inventory.meta`](examples/concurrency/inventory.meta) sells the last unit in stock. `checkout` is not atomic: it reserves the unit, calls the payment provider, and only then commits, and two shoppers run it at once:

```meta
fair action checkout() {
  require stock > 0
  step reserve {
    await stock > 0         // the bug: look now, take the unit later
  }
  step charge {
  }
  step commit {
    stock = stock - 1
    sold = sold + 1
  }
}

verify { threads 2  crashes true }
```

Every `step` is a point where other actions can run, so `meta verify` explores every interleaving of the two checkouts:

```text
error[E0532]: action `checkout` produced `stock = -1`, violating refinement type `Units`
   = note: counterexample trace (shortest path, 6 transition(s)):
             state 0 (init):   { held: 0, sold: 0, stock: 1 }
             step  1:          checkout().reserve
             state 1:          { held: 0, sold: 0, stock: 1 } ‖ checkout() at charge
             step  2:          checkout().reserve
             state 2:          { held: 0, sold: 0, stock: 1 } ‖ 2× checkout() at charge
             ...
             step  6:          checkout().commit
             state 6 (broken): { held: 0, sold: 2, stock: -1 }
```

The fix takes the unit in `reserve`. Then a new question appears: with `crashes true` a checkout can die after reserving, and the unit is gone from the shelf. A janitor action returns it, and a liveness property says it always does:

```meta
property HeldUnitsComeBack { held > 0 leads_to held == 0 }

fair action expire() {
  require held > running(checkout)   // held, but by no running checkout
  step { held = held - 1  stock = stock + 1 }
}
```

Drop `fair` from `expire` and the property fails with an infinite counterexample, plus the reason:

```text
error[E0540]: liveness property `HeldUnitsComeBack` of machine `Shop` fails: in this behaviour the trigger holds but the response never follows
   = note: counterexample (an infinite behaviour: 2 step(s), then nothing happens forever):
             state 0 (init):    { held: 0, sold: 0, stock: 1 }
             step  1:           checkout().reserve
             state 1:           { held: 1, sold: 0, stock: 0 } ‖ checkout() at charge
             step  2:           checkout() crashes before `charge`
             state 2 (trigger): { held: 1, sold: 0, stock: 0 }
             ...then it stays in state 2 forever: no fair action is enabled there
   = help: `expire` could leave the loop but is not `fair`, so the scheduler may ignore it forever; write `fair action` if the system must eventually take it
```

Deadlocks name the steps that wait on each other ([`transfers.meta`](examples/concurrency/transfers.meta)):

```text
error[E0535]: deadlock in machine `Bank` after 2 step(s): 2 running threads can never continue
   = note: transfer(from: A) is blocked at `lock_second` on `await not contains(locked, other(from))`
   = note: transfer(from: B) is blocked at `lock_second` on `await not contains(locked, other(from))`
   = help: threads that wait for each other deadlock; acquire shared resources in one global order, or release before waiting
```

The same file still binds to [`inventory.py`](examples/concurrency/inventory.py), and `meta check` tests it in the sequential view of each action.

## Distributed crashes, symmetry, temporal loopholes, and SLAs

Real systems fail across nodes, across time, and probabilistically. `meta-lang` verifies all three in the same single binary:

**Durable vs `ephemeral` crash recovery + `N!` symmetry reduction** ([`examples/distributed/cache_recovery.meta`](examples/distributed/cache_recovery.meta)):

```meta
symmetric type Node = N1 | N2 | N3            // exact 3! = 6x symmetry reduction

machine ReplicatedCache {
  state {
    wal: Map<Node, Ver>,                      // survives node crashes
    ephemeral cache: Map<Node, Ver>,          // wiped to init on node crash
  }
  invariant RecoveryAlwaysAvailable {
    (exists n in Node: get_or(cache, n, 0) < get_or(wal, n, 0)) implies enabled(recover)
  }
  property AlwaysSyncable {
    always possibly (forall n in Node: get_or(cache, n, 0) == get_or(wal, n, 0))
  }
  property CacheCatchesUp assume { fault commit } {
    eventually always (forall n in Node: get_or(cache, n, 0) == get_or(wal, n, 0))
  }
  verify { threads 2  crashes true }
}
```

**Temporal loopholes that state invariants miss** ([`examples/distributed/ticket_loophole.meta`](examples/distributed/ticket_loophole.meta)):
A Basic ticket must never be refunded, even if upgraded to Flex later. A state invariant `not (tier == Basic and refunded)` misses `buy_basic() -> upgrade() -> refund()`. Full LTL catches it immediately:

```meta
property BasicNeverRefunded { always (tier == Basic implies always not refunded) }
property RefundOnlyAfterBooking { (not refunded) unless booked }
property FlexCanRefund { always (booked and not non_refundable and not refunded implies possibly refunded) }
```

**Exact Markov chain probabilistic & tail-latency SLA verification** ([`examples/performance/payment_sla.meta`](examples/performance/payment_sla.meta)):

```meta
fair action succeed() weight 80 cost latency = 20 { ... }
fault action retry()  weight 20 cost latency = 150, retries = 1 { ... }

expect prob(status == Succeeded) >= 99%
expect cost(latency) <= 60
expect cost(latency, p95) <= 200
expect cost(latency, p99) <= 350
```

```text
  ✓ machine PaymentRetry  7 states, 6 transitions, 1 invariant, 1 liveness property + deadlock freedom proved over the full state space; latency: mean 57.04 (p50 20, p95 170, p99 320); retries: mean 0.24 (p50 0, p95 1, p99 2); 6 quantitative bounds proved
```

## What it checks

**The model, before any code runs** (`meta verify`, `meta sim`, `meta trace`):

- **Decision tables** are proved *complete* (every input matches a row), *consistent* (overlapping rows agree), free of *dead rows*, and *well-typed*. A gap comes back as the exact missing input: `role: Admin, mfa: false`.
- **State machines** are explored breadth-first: invariants, postconditions (`ensure`, with `old.x` for the pre-state), `transition` rules, refinement types after every step, `enabled(action)` lookahead, deadlocks, unreachable actions and `reachable` goals. Every violation is a shortest trace from `init`.
- **Concurrency & crash recovery**: an action with several `step`s runs as a thread, so other actions interleave between its steps. `await` models locks and conditions, `choose x in xs` branches over dynamic state collections, `ephemeral` fields reset on node crashes when `crashes true` is set, and `running(a)` / `at(a.step)` inspect work in progress.
- **Full LTL + `possibly` + `assume`**: `property` supports arbitrary nested LTL (`always`, `eventually`, `until`, `unless`, `leads_to`) plus CTL `possibly` (crash-free reachability), checked by a Vardi–Wolper Büchi automaton with Emerson–Lei fair SCC refinement under `fair`, `strong fair`, `fault`, and per-property `assume { ... }` overrides.
- **Symmetry reduction**: `symmetric type Node = N1 | N2 | N3` canonicalizes states for exact `N!` reduction, with an automatic soundness check (`W0545`) when a literal variant breaks symmetry.
- **Probabilistic & performance modeling**: `weight` and `cost` on actions build an exact Discrete-Time Markov Chain, verifying `expect prob(...)` and `expect cost(..., p50|p90|p95|p99)` SLA bounds in milliseconds.
- **Laws & refinement types**: `forall p in Plan, a in Cents: fee(p, a) <= a`, first-class `Map<K, V>`, and inhabited refinement types (`Int where self >= 0`).
- **Simulation & guided traces**: `meta sim` runs seeded Monte Carlo walks with coverage histograms on models too large for exhaustive BFS; `meta trace --steps "..." --extend 1` replays concrete scenarios with live field diffs (`Δ`) and fans out to show every enabled continuation.

The output says how strong each result is: `proved over the full state space` when the search was exhaustive, `checked (bounded: depth 10)` when it hit a limit. Nothing is called a proof that isn't one. See [what `meta verify` proves](docs/language.md#what-meta-verify-proves).

**The implementation, against the model** (`meta check`):

- `bind json "cmd"` or `bind cli "cmd {arg}"` connects a table or machine to code in any language. A decision table yields boundary test vectors on both sides of every threshold. A machine yields traces covering every action and transition, with rejected actions probed at both ends, plus seeded random walks.
- A failure is shrunk to a minimal trace, replaying every candidate against the implementation so the result is a real failure, not a guess.

**The codebase** (also `meta check`):

- `protect` declares the ruler: acceptance tests and configs the implementing agent must not touch. Changes are caught by git diff *and* by SHA-256 pins in `meta.lock`, and command checks are skipped when the ruler was tampered with.
- `added lines in "src/**" must not contain ESCAPE_HATCHES` bans new `@ts-ignore`, `#[allow]`, `.skip`, leaked secrets and the like, without failing on the ones already there.
- Architecture: `files "src/domain/**" must not import "src/infra/**"`, `layers [...]`, `must have acyclic imports`, for TypeScript, JavaScript, Python, Rust, Go, Java and Kotlin.
- Behaviour: `run` with expectations, `cases` tables, and `forall` property tests with shrinking.
- Structured files: `json "package.json" { ".scripts.test" exists }`.

## How it compares

| | TLA+ / Alloy | FizzBee | Property-based tests | Linters & scripts | **meta-lang** |
|---|:-:|:-:|:-:|:-:|:-:|
| Single static binary, zero runtime (no JVM / Python / Bazel) | | | | ✓ | ✓ |
| Decision tables proved complete & conflict-free | | | | | ✓ |
| Races, deadlocks, crashes, full LTL + `possibly` + `assume` | ✓ | ✓ | | | ✓ |
| Symmetry reduction & Markov probabilistic / latency SLAs | partly | ✓ | | | ✓ |
| Tests real code against the model (with auto-shrinking + scaffolds) | | ✓ (MBT) | ✓ (manual model) | | ✓ (`bind` + scaffolds) |
| Tamper-proof ruler (`protect` + `meta.lock`) & codebase gate rules | | | | partly | ✓ |
| Agent-ready output, hooks & Agent Skills | | ✓ (skills) | | partly | ✓ |

meta-lang combines the accessibility and model-checking power pioneered by [FizzBee](https://github.com/fizzbee-io/fizzbee) and TLA+ with a statically-typed single Rust binary that also compiles to an executable Quality Gate. When you need unbounded proofs or external solvers, `meta compile --emit tla` (fairness and temporal properties included) and `--emit smt2` export the models for TLC, Apalache, z3 or cvc5; the liveness checker agrees with TLC on all 144 fairness and property combinations in [`scripts/tlc-crosscheck.py`](scripts/tlc-crosscheck.py).

## Install

```sh
# prebuilt binary (Linux and macOS, x86_64 and arm64)
curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh

# or from source (Rust 1.88+)
cargo install --locked --git https://github.com/karamage/meta-lang meta-lang
```

This installs a single static binary, `meta`, with no solver or runtime to set up. `git` must be on `PATH`; commands in specs run through `sh`.

## Quick start

```sh
cd your-repo
meta init                            # detects Rust / Node / Python / Go and writes gate.meta
meta verify                          # check the formal models (types, laws, tables, machines)
meta check --allow-ruler-changes     # run the gate while the spec is still uncommitted
meta lock                            # pin the spec and protected files (a human step)
git add gate.meta meta.lock && git commit -m "Add quality gate"
meta check                           # from now on, this is what agents and CI run
meta init --claude                   # optional: wire the gate into Claude Code hooks
meta init --skills                   # optional: install Agent Skills (Claude Code, Cursor, Gemini CLI)
meta sim examples/escrow/escrow.meta # Monte Carlo simulation with coverage histogram
meta trace examples/escrow/escrow.meta --steps "deposit(amount: 100), dispute()" --extend 1
meta compile examples/escrow/escrow.meta --emit html -o explorer.html  # offline interactive explorer
meta compile examples/escrow/escrow.meta --emit scaffold-py -o adapter.py  # MBT adapter scaffold
```

The spec belongs to the ruler, so `meta check` treats uncommitted edits to it as tampering. Commit gate changes with a fresh `meta lock` and the gate is green again.

Exit codes are `0` (passed), `1` (failed) and `2` (the spec does not compile or verify). This repository holds its own `meta` binary to that contract with a decision table: see [`gate.meta`](gate.meta).

## A codebase gate in 30 seconds

Formal models are optional. A gate can be just rules about the code:

```meta
spec checkout {
  tier standard

  // The ruler: agents may read these files but never change them.
  protect "tests/acceptance/**"

  req PAY-001 "Money is integer cents, never floating point" {
    trace "tests/**"                       // some test must mention PAY-001
    files "src/payments/**/*.ts" must not contain /parseFloat|toFixed/
      hint "Use Money.fromCents(); never convert amounts to floats."
  }

  req ARCH-001 "The domain never imports infrastructure" {
    files "src/domain/**" must not import "src/infra/**"
  }

  req CLI-001 "Quotes are computed correctly" {
    cases "node quote.js {cart}" timeout 10s {
      | cart        | stdout | exit |
      | "[]"        | "0"    | 0    |
      | "[1999, 1]" | "2000" | 0    |
      | "[-1]"      | _      | 1    |
    }
  }

  req HYGIENE "The change does not cheat" {
    added lines in "src/**" must not contain ESCAPE_HATCHES   // @ts-ignore, eslint-disable, #[allow(..)], noqa, ...
    added lines in "**" must not contain SECRETS
  }
}
```

`meta check --format agent` turns every failure into instructions an agent can act on:

```text
[1] ARCH-001 The domain never imports infrastructure
    rule: files "src/domain/**" must not import "src/infra/**"  (gate.meta:14)
    problem: 1 forbidden import
    - src/domain/order.ts:2: imports "../infra/db" (resolves to src/infra/db), crossing the forbidden boundary "src/infra/**"
        | import { db } from '../infra/db'
    fix: Remove this import. Depend on an interface defined on the allowed side of the boundary instead.
```

and ends with the rules of the game: fix the implementation, not the gate; do not touch protected files; do not add suppressions or skip tests.

## Using it with coding agents

Coding agents write code faster than anyone can review it, and an agent told to "make the tests pass" will rewrite the tests when that is easier. meta-lang does not try to constrain *how* the agent works. It fixes the **exit**: a deterministic check of the goal that the agent cannot edit and must pass before the loop ends.

**AI Coding Assistant Skills.** `meta init --skills` installs four [Agent Skills](https://agentskills.io) (`meta-spec`, `meta-verify`, `meta-debug`, `meta-bind`) into `.claude/skills/`, compatible with Claude Code, Cursor, Gemini CLI, and Codex, so your AI assistant can write, verify, simulate, debug, and bind `.meta` specs out of the box.

**Claude Code hooks.** `meta init --claude` installs two hooks:

- `PreToolUse` → `meta hook claude-guard` refuses edits to protected files, and shell commands that would rewrite them, before they run.
- `Stop` → `meta hook claude-stop` runs the gate when the agent tries to finish. If it fails, the agent report goes back to the agent and it keeps working. `--max-blocks N` hands control back to a human after N failed attempts.

**Any agent or loop:**

```sh
until meta check --format agent > feedback.txt; do
  your-agent --prompt "$(cat feedback.txt)"
done
```

`meta compile --emit agent-prompt` renders the verified models as an implementation contract an agent can read before it starts.

**CI.** Check every pull request against the base branch, so even committed tampering is caught:

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- uses: karamage/meta-lang@v0.1.1
  with:
    spec: gate.meta
```

or run `meta check --format github --base origin/main` anywhere (`--format sarif` for code scanning, `--format json` for a stable schema). See [docs/agents.md](docs/agents.md).

## The language at a glance

| Construct | Meaning |
|---|---|
| `type T = A \| B`, `symmetric type N = N1 \| N2`, `Map<K, V>`, `Int where self >= 0` | Enums, nominal symmetry reduction, maps, records, refinement types |
| `fn f(x: Int) -> Int = ...` | Pure, total function |
| `law Name { forall x in T: p }` | Property that must hold |
| `decision d(a: A, b: B) -> R { \| a \| b \| -> \| r \| ... }` | Decision table, proved complete and consistent |
| `machine M { state { [ephemeral] f: T }, init, terminal, invariant, action }` | State machine, model-checked (with crash-reset `ephemeral` fields) |
| `property P [assume { ... }] { always, eventually, until, unless, leads_to, possibly }` | Full LTL + CTL `possibly`, checked under global or per-property fairness |
| `fair action`, `strong fair action`, `fault action`, `enabled(a)` | Scheduler fairness and one-step enabledness lookahead |
| `action a() [weight N] [cost c = N] { ... }`, `expect prob(p) >= 99%`, `expect cost(c, p95) <= 200` | Exact Discrete-Time Markov Chain probabilities & latency/cost SLAs |
| `action a() { var x: T = e  step s1 { choose v in xs  await p ... } }` | Multi-step threads, dynamic nondeterminism, interleavings and crashes |
| `transition R { x >= old.x }`, `reachable G { p }` | Rules on every step; states that must be reachable |
| `bind json "cmd"` / `bind cli "cmd {arg}"` | Hold an implementation to a table or machine |
| `include "shared.meta"` | Share types, functions and laws |
| `spec name { tier ...; base ...; protect ... }` | One gate per file; strictness; diff base; the ruler |
| `req ID "title" { ... }` | A requirement: models and checks under one id |
| `file`, `files ... must (not) contain`, `must not import`, `layers`, `must have acyclic imports` | Static checks |
| `added lines in G must not contain P` | Diff-aware bans |
| `each "a/{x}.up" requires "a/{x}.down"` | Pairing rules |
| `json "file" { ".path" == v }` | Structured-file assertions |
| `run`, `cases`, `forall` | Commands, example tables, property tests |
| `hint "..."`, `advisory` | Fix-it text, warn instead of fail |

Reference: [docs/language.md](docs/language.md). Diagnostics: [docs/diagnostics.md](docs/diagnostics.md). Examples: [examples/](examples/).

## Tooling

- `meta sim` runs randomized Monte Carlo simulations with coverage histograms on large state spaces; `meta trace --steps "..." --extend N` replays concrete scenarios with field diffs (`Δ`) and fans out `N` steps ahead.
- `meta fmt` formats specs canonically (tables aligned, comments kept).
- `meta lsp` is a built-in language server: diagnostics with counterexamples as you type, hover, document symbols, formatting.
- `meta compile --emit` produces `html` (zero-dependency offline interactive State-Space & Trace Explorer), `scaffold-py|ts|go|rust` (typed MBT conformance adapters), `markdown` (living docs with Mermaid state diagrams and truth tables), `tla`, `smt2`, `dot` (Graphviz state graph), `agent-prompt`, `json`, `plan` and `github-actions`.
- `meta init --skills` installs standard AI Agent Skills (`meta-spec`, `meta-verify`, `meta-debug`, `meta-bind`).
- [editors/vscode](editors/vscode) has syntax highlighting.

## Match the gate to the stakes

| What you are building | Cost of breakage | Tier | Typical gate |
|---|---|---|---|
| Throwaway prototype, internal script | Fix it in a minute | `prototype` | build passes, smoke test, no secrets |
| UI and everyday product work | Users get confused | `standard` | tests, lint, boundaries, no escape hatches |
| Auth, payments, migrations | Money and trust | `critical` | everything above, every rule traced to a test, locked ruler, verified models |

Tiers change what the compiler accepts. In `critical`, every requirement needs an id and a `trace`, every command a timeout, `protect` and `meta.lock` are mandatory, and checks may not be `advisory`.

## FAQ

**Is this formal verification?** For the models, yes, within stated bounds: decision tables are proved exactly, and state machines are model-checked exhaustively when their state space is finite and small enough, with the output saying when it was bounded instead. For the implementation, no: `bind` is conformance testing driven by the model. It is much stronger than hand-written examples, and it is still testing.

**Do I have to write formal models?** No. Many gates are only codebase rules. Add a decision table where the rules are subtle, and a machine where the states are.

**Why not a shell script?** You would end up rebuilding ruler protection, diff parsing, timeouts, readable failures and a test runner, and you would find its typos only when it passes silently. The meta-lang compiler rejects typos, unknown names, invalid regexes and contradictory types before anything runs.

**Can the agent just run `meta lock`?** `claude-guard` blocks it, and a re-lock shows up as a change to a protected file in the git diff. In CI, diffing against `origin/main` catches even committed tampering.

**Windows?** Commands run through `sh` (set `META_SHELL` to override). Git Bash and WSL work; native Windows support is on the roadmap.

## Roadmap

- Shareable gate packages (versioned `include`s)
- A VS Code extension that starts `meta lsp`
- `yaml` and `toml` assertions next to `json`
- Native Windows shell support

## Contributing

Issues and PRs are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Every change must pass `meta check`, which runs this repository's own [`gate.meta`](gate.meta).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
