---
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
