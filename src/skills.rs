//! Standard AI Coding Assistant Agent Skills (`agentskills.io` / `SKILL.md` format)
//! installed by `meta init --skills`.
//!
//! Compatible with Claude Code, Cursor, Gemini CLI, Codex and other tools that
//! discover `.claude/skills/<name>/SKILL.md`.

use std::path::{Path, PathBuf};

pub struct Skill {
    pub name: &'static str,
    pub content: &'static str,
}

pub const SKILLS: &[Skill] = &[
    Skill {
        name: "meta-spec",
        content: SKILL_META_SPEC,
    },
    Skill {
        name: "meta-verify",
        content: SKILL_META_VERIFY,
    },
    Skill {
        name: "meta-debug",
        content: SKILL_META_DEBUG,
    },
    Skill {
        name: "meta-bind",
        content: SKILL_META_BIND,
    },
    Skill {
        name: "meta-arch",
        content: SKILL_META_ARCH,
    },
    Skill {
        name: "meta-index",
        content: SKILL_META_INDEX,
    },
];

/// Write all built-in Agent Skills into `skills_root` (e.g. `.claude/skills`),
/// returning the paths created or updated.
pub fn install_skills(skills_root: &Path, force: bool) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for s in SKILLS {
        let dir = skills_root.join(s.name);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let path = dir.join("SKILL.md");
        if path.exists() && !force {
            let existing = std::fs::read_to_string(&path).unwrap_or_default();
            if existing == s.content {
                continue;
            }
        }
        std::fs::write(&path, s.content)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

const SKILL_META_SPEC: &str = r#"---
name: meta-spec
description: >
  Write, edit, or review meta-lang (.meta) formal specifications and Quality
  Gates. Use when modeling state machines, decision tables, refinement types,
  concurrency, liveness, Markov SLA bounds, or codebase quality gates.
---

# Writing meta-lang Specifications (`.meta`)

`meta-lang` verifies your formal model in milliseconds (`meta verify`), tests
your real implementation against the same model (`meta check` + `bind`), and
turns the file into a deterministic Quality Gate for CI and coding agents.

## Core Constructs

### Types, Maps, and Symmetry
```meta
type Status = Open | Funded | Released | Refunded
symmetric type Node = N1 | N2 | N3            // exact N! symmetry reduction
type Cents = Int where self in 0..=10_000     // refinement type (proved inhabited)
type StateMap = Map<Node, Status>             // immutable map: {=>}, { k => v }, put, get, get_or, remove, keys, values
```

### Decision Tables (Proved Complete & Consistent)
```meta
decision fee(plan: Plan, amount: Cents) -> Cents {
  | plan | amount         | -> | fee |
  | Free | 0..=999        | -> | 0   |
  | Free | 1_000..=10_000 | -> | 50  |
  | Pro  | _              | -> | 0   |
}
```

### State Machines, Concurrency, Crashes, and Ephemeral State
```meta
machine Cache {
  state {
    wal: Int where self in 0..=2,
    ephemeral mem: Int where self in 0..=2,   // resets to init on node crash
  }
  init { wal: 0, mem: 0 }
  invariant DurableMatch { mem >= wal or mem == 0 }
  invariant CanRecover { mem < wal implies enabled(recover) }

  fair action write() {
    require wal < 2
    step journal { wal = wal + 1 }
    step cache   { mem = wal }
  }
  fair action recover() {
    require mem < wal
    step { mem = wal }
  }
  verify { threads 2  crashes true }
}
```

### Full LTL Temporal Logic, `possibly`, and Per-Property `assume`
- `always p`, `eventually p`, `always eventually p`, `eventually always p`, `p leads_to q`
- `p until q` (strong until), `p unless q` (weak until)
- `possibly p` (CTL `EF`: some crash-free path reaches `p`)
- Nested formulas: `always (tier == Basic implies always not refunded)`
- Per-property fairness assumptions:
  ```meta
  property Empties assume { fault delete, fair restore } {
    eventually always trash == 0
  }
  ```

### Nondeterministic `choose` Inside Steps
```meta
step deliver {
  choose msg in inbox
  inbox = remove(inbox, msg)
  delivered = insert(delivered, msg)
}
```

### Markov Chain Probabilistic & Cost/Latency Modeling
```meta
action succeed() weight 80 cost latency = 20 { ... }
fault action retry() weight 20 cost latency = 150, retries = 1 { ... }

expect prob(status == Succeeded) >= 99%
expect cost(latency) <= 60
expect cost(latency, p95) <= 350
```

## Style Rules
- Always bound integer state fields and action parameters (`Int where self in 0..=N`) so BFS exploration finishes exhaustively.
- Use `symmetric type` only when the machine never hardcodes literal variants of that enum (use parameters or `forall`/`exists`).
- Format with `meta fmt <spec>`.
"#;

const SKILL_META_VERIFY: &str = r#"---
name: meta-verify
description: >
  Verify, simulate, replay guided traces, and visualize meta-lang (.meta)
  specifications. Use when checking a spec, hunting bugs on large models,
  exploring scenarios, or generating an interactive state-space explorer.
---

# Verifying, Simulating, and Exploring `.meta` Models

## 1. Exhaustive Model Checking & Witness Extraction (`meta verify`)
```sh
meta verify path/to/spec.meta
# Override search bounds without editing the spec:
meta verify path/to/spec.meta --depth 20 --max-states 20000 --threads 2 --crashes true
# Save a shortest `reachable` witness (or first safety counterexample) as a typed `meta-trace/v1` file:
meta verify path/to/spec.meta --machine Worker --goal RetriedTwice --trace-out worker.trace.json
# Export experimental ADR-015 ITF JSON for external trace viewers:
meta verify path/to/spec.meta --machine Worker --goal RetriedTwice --trace-out worker.itf.json --trace-format itf
```
Check the verdict line carefully:
- `proved over the full state space` → exact proof.
- `checked (bounded: ...)` → hit a depth, state, or input-sampling bound; tighten domains or raise limits.
- `[symmetry reduced]` → exact `N!` canonicalization was active.

### Are the claims strong enough? (`meta mutate`)
A verified spec can still miss the rule that matters. Plant bugs in it and see which ones survive:
```sh
meta mutate path/to/spec.meta                  # exit 1 while a planted bug survives
meta mutate path/to/spec.meta --target Worker --verbose
```
For every `SURVIVED` entry, read the run it prints and decide: if the behaviour is wrong, add an `invariant`, `transition`, `law`, `ensure` or `scenario` that forbids it. If it is harmless business data, leave it and gate with `--min-score`. Never delete behaviour to raise the score.

### Did a real concurrent run obey the model? (`meta linearize`)
Log one JSON object per call (`process`, `action`, `args`, `start`, `end`, `ok`, optional `state`) and check the log:
```sh
meta linearize path/to/spec.meta history.jsonl --machine Shop
```
Use `"ok": null` for timeouts, never `false`: a timed-out call may still have happened.

## 2. Monte Carlo Simulation & Goal Observation (`meta sim`)
Use `meta sim` when the state space is too large for exhaustive BFS, to check action coverage & empirical costs, or to hunt for a `reachable` goal without altering the PRNG stream:
```sh
meta sim path/to/spec.meta --runs 500 --steps 80 --seed 42
meta sim path/to/spec.meta --machine Worker --runs 100 --steps 8 --seed 7 \
  --observe RetriedTwice --stop-on-hit --trace-out worker-sim.trace.json
```
Look for actions with `0` hits in the `coverage:` line — they often indicate overly tight `require` guards.

## 3. Guided Trace, Strict Replay, Named Scenarios & Offline Log Validation (`meta trace`)
- Guided step-by-step trace with live field diffs (`Δ`) and continuation fan-out (`--extend N`):
```sh
meta trace path/to/spec.meta --steps "deposit(amount: 100), dispute()" --extend 1
meta trace path/to/spec.meta --file scenario.txt --extend 2
```
- Strictly replay a saved `meta-trace/v1` trace in CI (checks spec SHA-256 digest, types, exact states, and outcome):
```sh
meta trace path/to/spec.meta --replay worker.trace.json
```
- Convert a passing trace into a permanent `scenario` block draft, or run a named `scenario`:
```sh
meta trace path/to/spec.meta --emit-scenario worker.trace.json
meta trace path/to/spec.meta --scenario DisputeFreezesFunds
```
- Validate a recorded `meta-machine/v1` JSON conformance log offline without launching the SUT:
```sh
meta check path/to/spec.meta --save-failure failure.log.json
meta trace path/to/spec.meta --validate-log failure.log.json
```

## 4. Interactive Visual Exploration (`--emit html`)
Generate a zero-dependency, offline interactive HTML state-space & trace explorer:
```sh
meta compile path/to/spec.meta --emit html -o explorer.html
```
Also available: `--emit markdown` (Mermaid diagrams + truth tables), `--emit dot` (Graphviz), `--emit tla` (TLA+/TLC), `--emit smt2` (Z3/cvc5).
"#;

const SKILL_META_DEBUG: &str = r#"---
name: meta-debug
description: >
  Diagnose and fix failing meta-lang diagnostics, counterexample traces,
  liveness lassos, deadlocks, symmetry warnings, and Markov SLA failures.
---

# Debugging meta-lang Counterexamples

## Safety & Concurrency Failures
- **E0532 (Refinement type violated)**: Read the shortest trace; strengthen the action's `require` or `await` guard, or fix the `step` arithmetic.
- **E0534 (Invariant violated)**:
  - Single-step action → strengthen `require` or fix `step`.
  - Multi-step interleaving → two threads interleaved between `step` blocks; add `await` synchronization or merge the check and update into one atomic `step`.
  - Crash / node crash → either make intermediate states safe, persist state in a durable field instead of `ephemeral`, or add a recovery action.
- **E0535 (Deadlock)**:
  - Blocked threads list every `await` condition they wait on. Acquire shared locks in one global order, or release before waiting.
  - Non-terminal deadlock: add `terminal { ... }` for legitimate end states or relax a `require` guard.

## Liveness Lassos (E0540)
- A lasso has a finite stem plus either a repeating loop or a state where the system stutters forever.
- Read the `= help:` line first — it names the exact action that could leave the loop:
  - Missing fairness → mark the action `fair action` (weak) or `strong fair action` (if repeatedly disabled and re-enabled).
  - Infinite fault loop → mark the fault `fault action` or scope it per property via `property P assume { fault drop } { ... }`.

## Quantitative, Indeterminate, Scenario & Symmetry Diagnostics
- **E0539 (Indeterminate under sampled inputs)**: Action parameter domains exceeded the enumeration budget (64 combinations), so deadlock freedom, action reachability, `enabled(...)`, or fairness cannot be decided honestly. Narrow the parameter domain so all inputs can be enumerated.
- **E0542 (Markov expectation failed)**: Inspect the exact computed probability or cost percentile; adjust retry budget, weights, or SLA target.
- **E0543 (Scenario failed)**: A named `scenario` block's `call`, `reject`, or `expect` step failed. Run `meta trace <spec> --scenario <Name>` to inspect the exact step and state.
- **W0545 (Symmetry broken)**: A literal variant of a `symmetric type` appeared inside the machine or a helper `fn`. Replace it with a parameter or `forall` quantifier to restore `N!` reduction.
"#;

const SKILL_META_BIND: &str = r#"---
name: meta-bind
description: >
  Scaffold and implement Model-Based Testing (MBT) conformance adapters that
  connect real Python, TypeScript, Go, or Rust code to a meta-lang model via
  `bind json` or `bind cli`.
---

# Model-Based Conformance Testing (`bind`)

## 1. Generate a Typed Adapter Scaffold
```sh
meta compile spec.meta --emit scaffold-py   -o adapter.py
meta compile spec.meta --emit scaffold-ts   -o adapter.ts
meta compile spec.meta --emit scaffold-go   -o adapter.go
meta compile spec.meta --emit scaffold-rust -o adapter.rs
```

## 2. Implement the Methods
- For each `decision`, return the JSON value matching the return type.
- For each `machine` action:
  - When the action's `require` holds, apply the operation and return `ok: true` with the new state.
  - When `require` does NOT hold, return `ok: false` (with an optional `error` message) and **leave the state unchanged**.

## 3. Bind and Run Conformance Testing
Add inside the `machine` or `decision` block:
```meta
bind json "python3 adapter.py" {
  traces 24
  steps 8
  seed 2026
}
```
Then run:
```sh
meta check spec.meta --format agent
```
On any divergence, `meta check` automatically **shrinks** the failing trace against your live implementation to the minimal reproducing sequence.
"#;

const SKILL_META_ARCH: &str = r#"---
name: meta-arch
description: >
  Navigate, enforce, and reconcile source-bound architecture, ADRs, component
  boundaries, locked signatures, and `@meta-label` sections in a meta-lang
  repository. Use before editing files or when onboarding an existing codebase.
---

# Agentic Engineering Loop with `meta-lang`

## Steady State (`gate.meta` is committed)
1. **Orient first (zero source reads):** `meta map`
2. **Before editing ANY file:** `meta contract <file>`
   (or pipe `meta check --format ndjson | meta contract - --stdin-format json`).
   Obey every forbidden import, `internal` visibility boundary, locked symbol
   signature, `@meta-label` section, bound `verified_by` test, and governing ADR.
   **Never re-propose already-rejected alternatives.**
3. **Need deeper context?** `meta inspect <id> --snippets --max-tokens 2500` or `meta history <id>`.
4. **After editing:** refresh the Cognition Index entries of the files you
   changed (`meta index plan` -> `meta index set`; see the `meta-index` skill).
5. **Verify:** `meta check --format agent` (or `--only-new --static-only` while iterating).
6. **Never edit protected files or run `meta lock` yourself** unless a human
   explicitly asks you to update the spec and review the lockfile delta.

## Brownfield Onboarding (meet-in-the-middle reflexion loop)
1. `meta scan` — inspect module groups, cycles, one-way edges, external deps,
   Git churn hotspots, and hidden temporal coupling (co-change without imports).
   Use `meta scan --anchors --path <dir>` for paste-ready `lock symbol` / `lock label` / `verified_by` snippets.
2. `meta setup` — scaffold `gate.meta` and install Agent Skills.
3. Author `component` blocks (`owns`, `internal`, `uses`, `forbids ... per <ADR>`) and
   `adr` blocks (`statement`, `rationale`, `reject <slug> "..."`, `governs`).
4. `meta reconcile` — verify component coverage, resolve divergences, and
   inspect cohesion/instability metrics.
5. `meta serve` — inspect the system map, Boundary Matrix, formal models, contracts,
   live Contract Diff, and health checks live in the local Workbench.
"#;

const SKILL_META_INDEX: &str = r#"---
name: meta-index
description: >
  Read, write, and maintain the meta-lang Cognition Index (`meta.index`): one
  agent-authored line per file with its function (F), read-together relations
  (R), API (A), and non-obvious constraints (S), bound to the source hash. Use
  at session start, after editing files, and when `meta check` reports index
  drift (stale, missing, invalid, orphan).
---

# The Cognition Index

`meta.index` is the repository's persistent system knowledge, written by you
from the actual source and verified by meta-lang. Read it before searching the
code; keep it true after every change.

## Session start (or after context compaction)
- Read the whole index: `meta index show --max-tokens 12000 --cursor 0`, then
  every printed cursor (MCP: `meta_index_overview`, follow `next_cursor` with
  the same `index_sha`). A partial read is not a picture of the system.
- Find where a responsibility lives: `meta index search <terms>`.
- Before changing a file: `meta contract <file>` shows its entry and the files
  that list it in R; `meta index impact <file>` gives the full re-check set.

## After editing (the gate enforces this)
1. `meta index plan` (or `meta index plan <file>`): the work queue with the
   evidence for each file: `source_sha`, line count, public symbols, imports,
   importers, owning component, the current entry, and validation errors.
2. Re-read the file. Then write its entry:
   `meta index set <file> --sha <source_sha> --tags KG7 --f "..." --r a.rs,b.rs --a sym1,sym2 --s "..."`
   or batch many with `meta index apply batch.json` / MCP `meta_index_update`.
3. If you re-read a file and its entry is still accurate (formatting, comments,
   internal refactor), `meta index confirm <file>` re-binds it.
4. Deleted a file? `meta index rm <file>`.
5. `meta check --format agent` must pass.

## Writing a good entry
- **F**: the file's responsibility in one clause. Not a summary of its code.
- **R**: only strong relations: files that must be read together to change
  this one safely (shared invariants, protocol peers, the test that pins it).
  Paths must exist.
- **A**: identifiers callers depend on. Each must occur in the file; meta
  rejects names it cannot find, so never guess.
- **S**: what cannot be inferred from the code but must not be broken:
  ordering, compatibility, failure semantics, security boundaries, "this looks
  dead but is load-bearing". Write `-` when nothing qualifies. Never restate F.
- **Tags** `<Layer><Domain><Importance 1-9>` from the dictionary in the index
  header. meta computes the scale (T/S/M/L) from the line count.

## Never
- Never edit hashes or entries by hand to make the gate green.
- Never `confirm` an entry you have not re-read against the current code.
- Never copy code or long summaries into the index; it must stay dense enough
  to read in one pass.
"#;
