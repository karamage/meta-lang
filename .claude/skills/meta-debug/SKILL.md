---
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

## Quantitative & Symmetry Diagnostics
- **E0542 (Markov expectation failed)**: Inspect the exact computed probability or cost percentile; adjust retry budget, weights, or SLA target.
- **W0545 (Symmetry broken)**: A literal variant of a `symmetric type` appeared inside the machine or a helper `fn`. Replace it with a parameter or `forall` quantifier to restore `N!` reduction.
