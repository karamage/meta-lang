<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.svg">
    <img alt="meta-lang — Formal Verification, Source-Bound Architecture, Decisions (ADRs), and Quality Gate" src="docs/assets/hero-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <b>Write the policy once. Verify it, then run it against real data.</b>
</p>

<p align="center">
  <a href="https://karamage.github.io/meta-lang-ide/"><b>Try it in the browser IDE ↗</b></a>
</p>

<p align="center">
  <a href="https://github.com/karamage/meta-lang/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/karamage/meta-lang/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.88%2B-orange">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue">
  <a href="README.ja.md"><img alt="日本語" src="https://img.shields.io/badge/README-日本語-red"></a>
</p>

<p align="center">
  <a href="#live-workbenches">Live Workbenches</a> ·
  <a href="#beyond-agentsmd--claudemd-deterministic-harness-engineering">Beyond AGENTS.md (Harness)</a> ·
  <a href="#architecture--formal-proof-one-file">Architecture + Proof</a> ·
  <a href="#two-bugs-one-file">Model Checking &amp; Conformance</a> ·
  <a href="#who-checks-the-spec">Mutation Testing for Specs</a> ·
  <a href="#cognition-index-the-system-knowledge-your-agent-forgets-kept-true-by-the-gate">Cognition Index &amp; MCP</a> ·
  <a href="#agentic-engineering-loop">Agent Loop</a> ·
  <a href="#meta-lang-ide-write-specs-in-your-browser">IDE</a> ·
  <a href="#spec-studio-a-live-editor-for-meta-specs">Spec Studio</a> ·
  <a href="#how-it-compares">Comparison</a> ·
  <a href="https://karamage.github.io/meta-lang/">Beginner's Guide</a>
</p>

## Compile a specification into a Quality Gate

A production deployment needs two approvals. A hotfix needs one. What happens if someone changes the hotfix rule to zero?

The [release gate](examples/release/gate.meta) defines the thresholds in a decision table. A law checks every combination of stage and hotfix status relevant to production. The same table checks the [release report](examples/release/report.json) directly. No adapter or test script is needed.

```meta
law NoBypass {
  forall h in Bool: required(Production, h) >= 1
}

json "report.json" at "/deployments" each d: Deployment {
  ensure d.testsPassed
  ensure d.approvals >= required(d.stage, d.hotfix)
}
```

Run from a checkout with Rust 1.88 or later.

```sh
cargo run -- verify examples/release/gate.meta
cargo run -- compile examples/release/gate.meta --emit plan
cargo run -- check examples/release/gate.meta --format agent
```

Without a checkout, [open the policy in the browser IDE](https://karamage.github.io/meta-lang-ide/?gh=karamage/meta-lang/examples/release/gate.meta) and set the production hotfix threshold to 0.

| Change | Outcome | Exit |
|---|---|---|
| Use the report as shipped | Gate passes | `0` |
| Lower the second deployment's approvals to 1 in the report | Points to `report.json#/deployments/1` and the failed condition | `1` |
| Set the production hotfix threshold to 0 in the table | The compiler rejects the policy with `h = true` | `2` |

The example uses [`proof exhaustive`](docs/language.md#proof-policy). A sampled proof cannot turn this gate green. See [typed JSON contracts](docs/language.md#typed-json-contracts) for the data rules.

<a id="live-workbenches"></a>

---

<p align="center"><b>Live Interactive Workbenches (Zero Install · In-Browser)</b></p>

<div align="center">
<table>
  <tr>
    <td align="center" width="33%">
      <h3><a href="https://karamage.github.io/meta-lang/workbench.html">meta-lang (self) ↗</a></h3>
      <a href="gate.meta">gate.meta</a> · 15 components · 4 ADRs · 99% symbol coverage
    </td>
    <td align="center" width="33%">
      <h3><a href="https://karamage.github.io/meta-lang/workbench-redis.html">Redis Reactor ↗</a></h3>
      <a href="examples/architecture/redis_reactor.meta">spec</a> · C boundaries + ADR + barrier LTL proof
    </td>
    <td align="center" width="33%">
      <h3><a href="https://karamage.github.io/meta-lang/workbench-escrow.html">Escrow Service ↗</a></h3>
      <a href="examples/escrow/escrow.meta">spec</a> · state machine stepper + fee table + MBT
    </td>
  </tr>
</table>
</div>

<p align="center">
  <a href="https://karamage.github.io/meta-lang/workbench.html">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/workbench-dark.svg">
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/workbench-light.svg">
      <img alt="meta-lang Workbench showing System Architecture Atlas, forbidden boundaries, ADR inspector with rejected alternatives, and formal state machine proof" src="docs/assets/workbench-light.svg" width="100%">
    </picture>
  </a>
</p>

---

## Beyond `AGENTS.md` & `CLAUDE.md`: Deterministic Harness Engineering

Prose instruction files like **`AGENTS.md`**, **`CLAUDE.md`**, and `.cursorrules` are a great starting point, but prose alone fails as a **coding agent harness**:

| Failure mode of prose `AGENTS.md` / `CLAUDE.md` | How the `meta-lang` Verification Harness fixes it |
|---|---|
| **Prose cannot fail a build** — agents ignore rules under long context | `meta check` compiles `gate.meta` into a deterministic CI & `Stop`-hook exit gate (`0` / `1` / `2`). |
| **Docs drift silently** as code changes | `meta reconcile` diffs declared `component` boundaries against live imports & Git co-change; `lock symbol` / `@meta-label` pin code to `meta.lock`. |
| **Verbose context bloat** — dumping a huge `AGENTS.md` wastes tokens | `meta contract <file>` projects only the boundaries, locked symbols, and `adr` rules relevant to the file being edited. |
| **Agents re-propose rejected ideas** across sessions | `adr` records `rationale` and `reject <slug> "..."`; failures explicitly warn *"Do not re-propose already-rejected alternatives."* |
| **Agents weaken tests** to make CI green | `protect` + SHA-256 `meta.lock` + `PreToolUse` `claude-guard` make the test ruler tamper-proof. |
| **Spec contradictions go unnoticed** | `meta verify` formally model-checks decision tables, concurrency races, deadlocks, LTL liveness, and Markov SLAs before any code runs. |
| **Agents re-learn the codebase every session** | The **Cognition Index** (`meta.index`) keeps one agent-written line per file, bound to the source hash: edit a file and its line goes stale until the agent re-reads it and rewrites it, or the gate fails. Served over **MCP** (`meta mcp`). |

Keep a short **`AGENTS.md`** pointing your coding agent to **`meta map`**, **`meta contract <file>`**, and **`meta check --format agent`** — and let `meta-lang` enforce the actual **verification harness** mechanically.

---

## Cognition Index: the system knowledge your agent forgets, kept true by the gate

Every new session, a coding agent re-reads the same files to rediscover what each one is for. `meta.index` writes that understanding down once: **one dense line per file**, authored by the agent from the actual source, versioned in Git, and read at the start of every session. This is meta-lang's own index (84 files, 44,143 lines of Rust in ~6,200 tokens, **63× compression**):

```text
== src/engine/ ==
cognition.rs [DA9L] @a9a6e1f7d9b5 F: Cognition Index format and machine contract: parse, canonical render, hash binding, grounding of A and R, audit and atomic batch apply | R: src/engine/cognition_check.rs, src/intel/index.rs, src/engine/symbols.rs | A: parse, audit, apply, validate_entry, content_hash, Entry, Index, SourceFacts, write_atomic | S: Field limits are owned by the binary and cannot be widened from the file; hashes normalize CRLF; apply is all-or-nothing with CAS on both the source hash and the index bytes; the index never indexes itself
mod.rs [AQ9L] @a7e7debd9cd5 F: Executes a Gate in ruler, static and exec phases and assembles the Report with governing ADRs and hints | R: src/ir.rs, src/lock.rs, src/engine/arch.rs, src/report/mod.rs | A: run, Report, CheckReport, Options, Status, Finding | S: A tampered ruler skips exec checks; results are reported in spec order even though static checks run in parallel; findings are capped at 50 per check; run is a locked symbol
```

**F** is the file's responsibility, **R** what must be read with it to change it safely, **A** what callers depend on, and **S** what you cannot infer from the code but must not break. `[AQ9L]` is Layer · Domain · Importance · Scale. `@a7e7debd9cd5` is the SHA-256 of the source the line describes.

A prose summary rots silently. This one cannot, because meta-lang checks it like code:

| Drift | Caught when | What the agent is told |
|---|---|---|
| **stale** | the file changed after its line was written | re-read it and rewrite the line (`meta index plan` gives the evidence) |
| **missing** | a file in scope has no line | write one |
| **invalid** | an `A` name the file neither declares nor uses, an `R` path that does not exist, a tag outside the dictionary, `S` over budget | fix the entry; **hallucinated APIs never enter the index** |
| **orphan** | the file was deleted | `meta index rm` |

Turn it on with one line in `gate.meta`; the Claude Code Stop hook then keeps the agent working until its knowledge of the code is current:

```meta
req COGNITION "Every Rust source file has a fresh, grounded Cognition Index entry" {
  files "src/**/*.rs" must be indexed
}
```

```console
$ meta check --format agent          # after the agent edited src/store.rs
    rule: files "src/**/*.rs" must be indexed
    problem: cognition index drift: 1 stale
    - src/store.rs: stale entry: source changed since it was described (@923db4bb2dd4 -> @72f80334d3de)
$ meta index plan                    # evidence: source_sha, public symbols, imports, importers, current line
$ meta index set src/store.rs --sha 72f80334d3de --tags PM8 \
    --f "Owns the on-disk key store handle" --a Store,open,MAX_KEYS \
    --s "Paths are stored verbatim; never canonicalize them"
$ meta index impact src/store.rs     # who lists it in R, who imports it, which components consume it
```

Writes are all-or-nothing, compare-and-swap on the source hash you read and on the index file, and atomic. `meta contract <file>` now shows the file's line and the files that depend on it; `meta map` and the SessionStart hook deliver the whole index (chunked with cursors when it is large); the Workbench has a filterable **Cognition Index** view.

### MCP server

```sh
meta mcp install claude-code   # or cursor, vscode, codex, all — writes `meta` on PATH, so the config is safe to commit
```

`meta mcp` exposes 19 tools over stdio: `meta_map`, `meta_contract`, `meta_check` (`strict`/`only_new`/`static_only`), `meta_verify`, `meta_mutate`, `meta_linearize`, `meta_sim`, `meta_trace`, `meta_inspect` (`snippets`), `meta_reconcile`, `meta_scan` (`anchors`), `meta_diff`, `meta_history`, and `meta_index_overview` / `_plan` / `_update` / `_search` / `_impact` / `_status`. Every tool runs the same `meta` binary, so an agent calling `meta_check` gets exactly the verdict CI and the Stop hook get.

The Cognition Index adapts the per-file FRAS idea of [AOCI-CODE](https://github.com/aoci-spec/aoci-code) to meta-lang's deterministic gate: AOCI governs a model-written map through MCP workflows (and also indexes database schemas); meta-lang adds symbol and path grounding, a one-line gate, and ties each line to the components, ADRs, and contracts already in your spec.

---

## Why `meta-lang`?

Most tools solve only one half of the problem:
- **Formal model checkers** (TLA+, Alloy, FizzBee) prove protocols in isolation, but don't enforce module boundaries, record architectural decisions, lock API signatures, or block coding agents from tampering with tests.
- **Architecture & doc overlays** (AEL, ArchUnit, linters) check static boundaries, but explicitly **cannot formally prove state machines, concurrency races, liveness, or run conformance tests against real code**.

**`meta-lang` unifies both in a single, zero-runtime Rust binary:**

- **Formal proofs in milliseconds (`meta verify`):** Decision tables proved complete & conflict-free; concurrent state machines checked for races, deadlocks, crash recovery (`ephemeral`), full LTL + CTL `possibly`, `N!` symmetry reduction, and exact Markov chain probability & tail-latency SLAs (`p50`/`p95`/`p99`).
- **Source-bound architecture & ADRs (`component`, `internal`, `adr`, `layers`, `waive`):** Bind components to files and external packages across Rust (including grouped `use crate::{a, b}` & `#[cfg(test)]` exclusion), TypeScript/JS, Python, Go, C/C++, Java, and Kotlin. Enforce `internal` parent-subtree visibility, calendar-enforced `waive ... expires`, and `verified_by` test integrity in `meta.lock`. When a boundary breaks, `meta check` names the governing **`adr`**, its **`rationale`**, a live peer precedent, and explicitly warns the agent: *"Do not re-propose already-rejected alternatives."*
- **Per-file contracts, anchor recipes & reflexion reconciliation (`meta contract`, `meta reconcile`, `meta scan --anchors`):** Before editing any file, an agent runs `meta contract <file>` (or pipes `meta check --format ndjson | meta contract - --stdin-format json`) to get its exact boundaries, locked signatures, `@meta-label` sections, governing ADRs, and verify command. `meta scan --anchors` prints paste-ready `lock symbol` / `lock label` / `verified_by` snippets; `meta scan` and `meta reconcile` expose hidden temporal coupling (Git co-change without imports), dependency cycles, and cohesion/instability metrics.
- **Tamper-proof ruler, bound verifiers & signature locks (`meta.lock`):** Pin `gate.meta`, acceptance tests, component `verified_by` verifiers, formatter-invariant API signatures (`lock symbol`), and critical code blocks (`// @meta-label <tag>`) with SHA-256.
- **Zero-dependency live Workbench (`meta serve`):** Inspect the interactive architecture atlas + **Boundary Matrix**, step through verified state machines, filter live gate checks & waiver audits, inspect live Git **Contract Diffs**, read per-file edit contracts, and browse ADRs — built right into the Rust binary with zero Node/npm build required.

---

## Architecture + Formal Proof, One File

In [`examples/architecture/redis_reactor.meta`](examples/architecture/redis_reactor.meta), one readable `.meta` file simultaneously locks down a C codebase's architecture boundaries, records the ADR + rejected alternatives, pins a C function signature & `@meta-label`, **and** formally proves the I/O-thread barrier protocol:

```meta
type Phase = Idle | ReadingIO | ExecutingCmd | WritingIO

spec redis-reactor {
  tier standard

  adr THREADED_IO "Threaded I/O without parallel command execution" {
    statement "Use optional I/O threads only for socket reads and reply writes behind main-loop barriers."
    rationale "Socket syscalls dominate CPU at high connection counts; keeping command execution on the main loop preserves lock-free atomicity."
    reject per_thread_event_loops "Separate loops per thread would require cross-thread command handoff and locks on the client list."
    governs event_loop, networking, BARRIER
  }

  component event_loop "AE Event Loop" {
    owns "src/ae*"
    forbids networking per THREADED_IO reason "The reactor sits strictly below the networking layer."
    lock symbol "aeProcessEvents" in "src/ae.c"
    lock label "reactor-dispatch"
  }

  component networking "Networking & I/O Threads" {
    owns "src/networking.c", "src/connection.*"
    uses event_loop
  }

  req BARRIER "Main loop executes commands atomically while I/O threads are idle" per THREADED_IO {
    machine ReactorBarrier {
      state { phase: Phase, io_threads_busy: Int where self in 0..=2, cmd_running: Bool }
      init  { phase: Idle, io_threads_busy: 0, cmd_running: false }

      invariant LockFreeCommandExecution { cmd_running implies io_threads_busy == 0 }
      property  AlwaysReturnsToIdle      { phase != Idle leads_to phase == Idle }
      // fair actions dispatch_reads, finish_reads_and_exec, dispatch_writes, finish_writes ...
    }
  }
}
```

Before editing `src/ae.c`, a coding agent runs **`meta contract`**:

```console
$ meta contract --spec examples/architecture/redis_reactor.meta src/ae.c
# Edit contract: src/ae.c

owner `component.event_loop`
> Portable epoll/kqueue/select reactor driving all file and timer events.

## Must not import
- `networking` — via component `event_loop` (per THREADED_IO) — The reactor sits strictly below the networking layer.

## Locked signatures & sections
- [MATCHED] symbol `aeProcessEvents` (line 3)
- [MATCHED] label `reactor-dispatch` (line 4)

## Governing decisions (do not re-propose rejected alternatives)
- **THREADED_IO**: Use optional I/O threads only for socket reads and reply writes behind main-loop barriers.
  - *Rationale:* Socket syscalls dominate CPU at high connection counts; keeping command execution on the main loop preserves lock-free atomicity.
  - *Rejected `per_thread_event_loops`:* Separate loops per thread would require cross-thread command handoff and locks on the client list.

## Verify after editing
- Run `meta check redis_reactor.meta`
```

If an edit in `src/ae.c` adds `#include "connection.h"`, `meta check --format agent` fails immediately with the violated boundary, the ADR rationale, and *"Do not re-propose already-rejected alternatives: per_thread_event_loops."*

---

## Two bugs, one file

Here is part of [`examples/escrow/escrow.meta`](examples/escrow/escrow.meta), an escrow service written as a state machine:

```meta
type Status = Open | Funded | Disputed | Released | Refunded
type Cents = Int where self >= 0 and self <= 10_000

machine Escrow {
  state { status: Status, held: Cents }
  init  { status: Open, held: 0 }
  terminal { status in [Released, Refunded] }

  invariant Conservation { status in [Funded, Disputed] iff held > 0 }

  action deposit(amount: Int where self in [100, 2_500]) {
    require status == Open
    step { status = Funded  held = amount }
  }

  action release() {
    require status == Funded
    step { status = Released  held = 0 }
  }

  bind json "python3 escrow.py machine"
}
```

**Bug 1 is in the spec.** Someone adds a `top_up(amount)` action. Each top-up is a legal amount, but nothing bounds the total. `meta verify` explores every reachable state, never runs a line of the implementation, and comes back in milliseconds with the shortest path to an overflow:

<p align="center"><img src="docs/assets/demo.svg" alt="meta verify printing a five-step counterexample" width="760"></p>

**Bug 2 is in the code.** The spec is fine, but `escrow.py` lets `release()` through while a dispute is open. `meta check` synthesizes traces from the verified model, replays them against the implementation over JSON, and shrinks the failing 6-step trace to the 3 steps that matter:

<p align="center"><img src="docs/assets/conformance.svg" alt="meta check shrinking a failing trace to three steps" width="860"></p>

```sh
meta verify examples/escrow/escrow.meta
meta check  examples/escrow/escrow.meta
ESCROW_BUG=1 meta check examples/escrow/escrow.meta --save-failure fail.log.json
meta trace  examples/escrow/escrow.meta --validate-log fail.log.json   # offline replay, no Python needed
```

### Reproducible Traces, Goal Observation & Named Scenarios

Extract shortest BFS witnesses or counterexamples into lossless typed `meta-trace/v1` files (or experimental ADR-015 ITF JSON), hunt for `reachable` goals during simulation without altering the PRNG stream, replay traces strictly in CI, and lock regressions directly into the spec with `scenario` blocks:

```sh
# Extract the 4-step shortest BFS witness for Worker::RetriedTwice and strictly replay it
meta verify examples/concurrency/retries.meta --machine Worker --goal RetriedTwice --trace-out worker.trace.json
meta trace  examples/concurrency/retries.meta --replay worker.trace.json

# Observe the same goal in Monte Carlo simulation and stop on first hit
meta sim    examples/concurrency/retries.meta --machine Worker --runs 100 --steps 8 --seed 7 \
  --observe RetriedTwice --stop-on-hit --trace-out worker-sim.trace.json
meta trace  examples/concurrency/retries.meta --replay worker-sim.trace.json

# Export experimental ADR-015 ITF JSON, or run a named `scenario` regression test
meta verify examples/concurrency/retries.meta --machine Worker --goal RetriedTwice --trace-out worker.itf.json --trace-format itf
meta trace  examples/scenarios/escrow_scenarios.meta --scenario DisputeFreezesFunds
```

---

## Who checks the spec?

A green proof only covers the claims somebody thought to write. `meta mutate` plants bugs in the spec's own guards, updates, tables and functions, and lists the ones that `meta verify` still accepts.

It found one in our own showcase. The escrow requirement is titled *"Money is conserved and a dispute freezes the funds"*, the spec verified since the first release, and nothing in it froze anything:

```console
$ meta mutate examples/escrow/escrow.meta          # before the fix
SURVIVED Escrow release require  [enum value] examples/escrow/escrow.meta:67
  - Funded
  + Disputed
    after deposit(amount: 100), dispute(), release() reaches { held: 0, status: Released }; the spec does not allow this step
```

One `transition DisputeFreezesFunds { ... }` later, that bug is caught. Mutants that behave exactly like the original are recognised by comparing complete state graphs and are not counted. `--min-score 90` turns the score into a gate.

### Did the real, concurrent run obey the spec?

`bind` replays one call at a time. Real clients overlap. Log what they saw, one JSON object per call, and `meta linearize` decides whether *any* one-at-a-time order explains it, with your `machine` as the reference:

```console
$ meta linearize examples/linearizability/shop.meta examples/linearizability/oversold.jsonl
FAIL 7 calls by 5 processes on `Shop`: not linearizable
  no order of the calls explains line 7 (process dan):
    buy() → ok

  with every other returned call explained:
    in { sold: 3, stock: 0 } `require stock > 0` is false, but `buy` was accepted

  ann  buy() → ok, saw { stock: 2 }  ├───┤
  bob  buy() → ok, saw { stock: 1 }    ├───┤
  ann  buy() → ok                            ├───────┤
  bob  buy() → ok                              ├───┤
  eve  refund() → ?                              ├───────────╌
  cat  read { stock: 0 }                               ├─┤
  dan  buy() → ok                                          ├─┤  ◀
```

Timeouts count as "may have happened, any time later, or never", as in Jepsen. [`shop.py`](examples/linearizability/shop.py) runs real threads, with a lock and without (`--broken`). The search is Wing and Gong's with Lowe's memoisation, and the test suite holds it to a brute-force oracle on 4,000 random histories.

---

## Races, deadlocks, distributed crashes, LTL & Markov SLAs

Real systems break between lines of code, across crashes, across time, and probabilistically. `meta-lang` verifies all four in the same single binary:

- **Multi-step races & deadlocks** ([`inventory.meta`](examples/concurrency/inventory.meta), [`transfers.meta`](examples/concurrency/transfers.meta)): multi-`step` actions interleave with `verify { threads 2  crashes true }`, `await`, `running(a)`, and `at(a.step)`. Deadlocks name every blocked thread and its `await`.
- **Durable vs `ephemeral` crash recovery + `N!` symmetry reduction** ([`cache_recovery.meta`](examples/distributed/cache_recovery.meta)): `symmetric type Node = N1 | N2 | N3` (exact 6× reduction), `Map<Node, Ver>`, `ephemeral` volatile state, `enabled(recover)`, `always possibly`, and per-property `assume { fault commit }`.
- **Full LTL temporal loopholes** ([`ticket_loophole.meta`](examples/distributed/ticket_loophole.meta)): arbitrary nested `always`, `eventually`, `until`, `unless`, `leads_to`, and CTL `possibly` checked via a Vardi–Wolper Büchi automaton with Emerson–Lei fair SCC refinement.
- **Exact Markov chain probabilistic & tail-latency SLAs** ([`payment_sla.meta`](examples/performance/payment_sla.meta)): `weight` and `cost` on actions verify `expect prob(...) >= 99%` and `expect cost(latency, p95) <= 200` analytically in milliseconds. Every value is a certified interval, the unabsorbed tail is never renormalised away, and a truncated or sampled graph makes a bound indeterminate (`E0544`, exit 2) rather than a pass.

---

## Agentic Engineering Loop

Coding agents work best when orientation is fast, boundaries are machine-checked, and the exit gate cannot be gamed:

| Phase | Command | What it does |
|---|---|---|
| **1. Discover (brownfield)** | `meta scan [--anchors]` | Zero-config repo scan: manifests, module groups, Tarjan cycles, one-way edges, external deps, Git churn hotspots (`commits × LOC`), **hidden temporal coupling** (co-change without imports), and paste-ready `--anchors` recipes. |
| **2. Onboard** | `meta setup` | Scans the repo, generates a component-aware `gate.meta`, installs 6 Agent Skills (`meta-spec`, `meta-verify`, `meta-debug`, `meta-bind`, `meta-arch`, `meta-index`), and prints a ready-to-paste reflexion-loop prompt. |
| **3. Orient** | `meta map [--mermaid --with-check]`<br>`meta index show` | Zero-source-read system map of components, boundaries (with live violation overlays), layers, ADRs, verified formal models, and protected ruler files, plus the whole Cognition Index. |
| **4. Before editing** | `meta contract <file>` | Per-file edit contract (supports `- --stdin-format json` piping from `--format ndjson`): owning component & layer, forbidden imports, governing ADRs + `rejected_alternatives`, locked symbols/`@meta-label` states, and verify command. |
| **5. Deep dive** | `meta inspect <id> --snippets`<br>`meta history <id>` | Token-budgeted entity neighborhood inspector (with bounded symbol/label source snippets & omitted ledger) and ADR + Git provenance history. |
| **6. Reconcile** | `meta reconcile` | Compares declared `component`s against live source imports & Git co-change: file & public symbol coverage, agreements, divergences, absences, cohesion, and Robert Martin instability. |
| **6½. Remember** | `meta index plan` → `meta index set` | Refresh the Cognition Index lines of the files you changed; `must be indexed` makes it part of the gate. |
| **7. Verify & Gate** | `meta check --format agent [--only-new --strict]`<br>`meta watch [--static-only --ndjson]` | Deterministic verification & execution gate (with ADR rationales, rejected alternatives, enforced waiver expiry, and tamper-proof `meta.lock`) or live continuous watcher. |
| **8. Review & Explore** | `meta diff --base origin/main --pr-comment`<br>`meta serve` | Deep semantic contract diff (components, ADRs, checks, waivers, formal models, `meta.lock`) with breaking-change classification + collapsible GitHub PR comments, and the zero-dependency live local Workbench UI. |

### Hooks & CI

```sh
meta hook install claude-code     # SessionStart (injects `meta map`), PreToolUse (ruler guard), PostToolUse (`--only-new`), Stop (quality gate)
meta hook install git-pre-commit  # Staged-index snapshot Git pre-commit gate (unstaged edits cannot mask staged violations)
meta hook status                  # Inspect installed Claude Code & Git hooks
meta mcp install claude-code      # Register the 17-tool MCP server (.mcp.json; also cursor, vscode, codex, all)
meta doctor                       # Read-only check of Git, spec, meta.lock, waivers, hooks, skills, index, MCP & PATH
meta doc                          # Built-in offline reference guides for humans and agents
```

In CI, compare against the target branch so even committed ruler tampering is caught:

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- uses: karamage/meta-lang@v0.3.2
  with:
    spec: gate.meta
    args: --strict
```

And post a structured contract diff on pull requests with `meta diff --base origin/main --pr-comment --fail-on-breaking`.

---

## meta-lang IDE: write specs in your browser

[**meta-lang IDE**](https://karamage.github.io/meta-lang-ide/) runs this compiler as WebAssembly, so there is nothing to install and your files stay in the browser. It opens with a tour of six small specs, each with a bug to find.

<p align="center">
  <a href="https://karamage.github.io/meta-lang-ide/"><img src="https://raw.githubusercontent.com/karamage/meta-lang-ide/main/docs/images/demo.gif" alt="meta-lang IDE: a decision table with a missing row is completed, then a counterexample is replayed and the bug is fixed" width="880"></a>
</p>

- **Edit structures or text**: tables, state machines, ADRs and components are fields and grids that stay in step with the source, comments included.
- **Replay counterexamples**: step through a failed property on the state graph, or branch off with your own move.
- **Specs as JSON**: every construct converts to [`meta-spec/v1`](https://github.com/karamage/meta-lang-ide/blob/main/docs/meta-spec.md) and back, with a JSON Schema for structured LLM output.
- **Link to any spec on GitHub**: `https://karamage.github.io/meta-lang-ide/?gh=owner/repo/path/to/spec.meta`.

It never runs the commands in a spec (`run`, `bind`); use `meta check` for those. Source: [karamage/meta-lang-ide](https://github.com/karamage/meta-lang-ide).

---

## Spec Studio: a live editor for `.meta` specs

[**cc-harness-studio**](https://github.com/karamage/cc-harness-studio#7-spec-studio--a-live-editor-for-meta-lang-specifications) ships **Spec Studio**, a GUI editor that embeds the real meta-lang compiler and proves your spec while you type (~1–5 ms for typical specs).

- **Proof on every keystroke**: decision tables are proved exhaustive & disjoint, state machines are model-checked, and `always` / `leads_to` / `reachable` properties are verified, with counterexamples inline.
- **Decision tables as a spreadsheet**: edit cells in a grid that writes back canonical `meta fmt` source. A missing case becomes a one-click fix widened to the smallest closing range, and test vectors are synthesized from the proof.
- **State-space explorer**: step through actions, random-walk, and replay synthesized conformance traces on the checked state graph.
- **Architecture & ADR view, Quality Gate, agent contracts**: `component` boundaries, `forbids … per ADR` edges, rejected alternatives, and the exact edit contract a coding agent receives for any file.
- **Export**: Markdown, TLA+, SMT-LIB2, agent prompt, GitHub Actions, Graphviz, scaffolds (TS/Python/Rust/Go), Gate IR JSON, and a self-contained HTML explorer.

<p align="center">
  <img src="https://raw.githubusercontent.com/karamage/cc-harness-studio/main/docs/images/spec-tables.png" alt="Spec Studio: a meta-lang decision table edited as a grid, proved complete and consistent, with synthesized test vectors" width="880">
</p>

Every save goes through a reviewable multi-file diff and an automatic snapshot. Spec Studio runs as a native macOS app or a local Web Studio; see the [cc-harness-studio README](https://github.com/karamage/cc-harness-studio) for installation.

---

## How it compares

| | TLA+ / Quint / Alloy | FizzBee | AEL | Linters & scripts | **meta-lang** |
|---|:-:|:-:|:-:|:-:|:-:|
| Single static binary, zero runtime (no JVM / Python / Node) | | | partly (Node for UI) | ✓ | ✓ |
| Decision tables proved complete & conflict-free | | | | | ✓ |
| Races, deadlocks, crashes, full LTL + `possibly` + `assume` | ✓ | ✓ | | | ✓ |
| Symmetry reduction & exact Markov probability / latency SLAs | partly | ✓ | | | ✓ |
| Typed trace replay (`meta-trace/v1`), ITF export, `sim --observe`, `scenario` tests & offline log validation | partly (Quint) | partly | | | ✓ |
| Source-bound `component`s, `adr`s + `rejected_alternatives`, `waive` | | | ✓ | | ✓ |
| Per-file `contract`, `scan`, `reconcile`, Git co-change, `diff --pr-comment` | | | ✓ | | ✓ |
| Formatter-invariant `lock symbol` & `@meta-label` pins + tamper-proof `meta.lock` | | | ✓ | | ✓ |
| Tests real code against verified models (`bind` + trace shrinking + scaffolds) | | ✓ | | | ✓ |
| Built-in live local Workbench (`serve`) + offline HTML export | | | ✓ (needs Node) | | ✓ (pure Rust) |
| Agent Skills, Claude Code & Git hooks, LSP, offline `doc` | | ✓ | ✓ | partly | ✓ |
| Agent-authored per-file index, hash-bound & grounded against real symbols (`meta.index`) | | | | | ✓ |
| MCP server sharing the CLI's gate (`meta mcp`) | | | | | ✓ |

When you need unbounded proofs or external solvers, `meta compile --emit tla` and `--emit smt2` export your models for TLC, Apalache, z3, or cvc5 (verified against TLC on all 144 fairness/temporal combinations in [`scripts/tlc-crosscheck.py`](scripts/tlc-crosscheck.py)). Add `--coverage-out coverage.json` to list what was translated, skipped (with the reason) or outside the format, and `--require-complete` to fail when a required condition was left out.

---

## Install & Quick Start

```sh
# Prebuilt binary (Linux and macOS, x86_64 and arm64)
curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh

# Or from source (Rust 1.88+)
cargo install --locked --git https://github.com/karamage/meta-lang meta-lang
```

Inside any repository:

```sh
meta setup                           # scan repo, scaffold gate.meta, install 6 Agent Skills & handoff prompt
meta verify                          # model-check formal types, laws, decision tables & state machines
meta mutate                          # plant bugs in the spec: do its claims notice?
meta reconcile                       # check component coverage, divergences, cohesion & hidden co-change
meta index plan                      # what the agent should describe in meta.index (then `meta index set`)
meta mcp install claude-code         # expose map, contract, check & the index to your agent over MCP
meta check --allow-ruler-changes     # run the gate while iterating on the spec
meta lock                            # pin spec, protected files, locked symbols & @meta-label sections
meta serve                           # open the live local Workbench at http://127.0.0.1:5273
```

Exit codes for `meta check`: `0` (passed), `1` (failed), `2` (spec or usage error). This repository holds its own `meta` binary to that contract — plus 15 components, 4 ADRs, locked symbols, a `@meta-label ruler-guard`, and a fully indexed [`meta.index`](meta.index) — in [`gate.meta`](gate.meta).

---

## The language at a glance

| Construct | Meaning |
|---|---|
| `type T = A \| B`, `symmetric type N`, `Map<K, V>`, `Int where self >= 0` | Enums, nominal `N!` symmetry reduction, maps, records, refinement types |
| `fn f(x: Int) -> Int = ...`, `law Name { forall x in T: p }` | Pure total functions & algebraic laws |
| `decision d(a: A, b: B) -> R { ... }` | Decision tables proved complete, consistent & dead-row-free |
| `machine M { state { [ephemeral] f: T }, invariant, property, action }` | Concurrent state machines, full LTL + CTL `possibly`, Markov `weight`/`cost`/`expect` |
| `adr ID "title" { statement; rationale; reject slug "..."; governs ... }` | Architectural Decision Records attached to failures & edit contracts |
| `component id "title" { owns; packages; uses; forbids ... per ADR; lock symbol; lock label; verified_by }` | Source-bound components, boundary enforcement, signature & section locks |
| `waive "target" [in "glob"] { reason "..."; expires "YYYY-MM-DD" }` | Auditable temporary exceptions with unused-waiver reporting |
| `bind json "cmd"` / `bind cli "cmd {arg}"` | Model-based conformance testing with automatic trace shrinking |
| `protect "..."`, `layers [...]`, `must not import`, `must have acyclic imports` | Tamper-proof ruler, topological DAGs & cycle detection |
| `added lines in G must not contain ESCAPE_HATCHES \| SECRETS` | Diff-aware bans without failing on legacy code |
| `files G must contain /p/ at most N times` | A ratchet: today's debt passes, more of it fails, and `meta diff` calls a raised limit breaking |
| `files "**/*.md" must have live links`, `must have at most N bytes` | Docs that point at real files, headings and lines, and an `AGENTS.md` that stays short |
| `run`, `cases`, `forall`, `json`, `each ... requires`, `trace` | Commands, example tables, property tests, JSON contracts, pairing |

Reference: [docs/language.md](docs/language.md) · [docs/agents.md](docs/agents.md) · [docs/diagnostics.md](docs/diagnostics.md) · [examples/](examples/) · or run `meta doc` offline.

---

## Contributing & License

Issues and PRs are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Every change must pass `meta check`, which gates this repository using [`gate.meta`](gate.meta).

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
