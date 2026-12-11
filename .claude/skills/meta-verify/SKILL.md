---
name: meta-verify
description: >
  Verify, simulate, replay guided traces, and visualize meta-lang (.meta)
  specifications. Use when checking a spec, hunting bugs on large models,
  exploring scenarios, or generating an interactive state-space explorer.
---

# Verifying, Simulating, and Exploring `.meta` Models

## 1. Exhaustive Model Checking (`meta verify`)
```sh
meta verify path/to/spec.meta
# Override search bounds without editing the spec:
meta verify path/to/spec.meta --depth 20 --max-states 20000 --threads 2 --crashes true
```
Check the verdict line carefully:
- `proved over the full state space` → exact proof.
- `checked (bounded: ...)` → hit a depth, state, or input-sampling bound; tighten domains or raise limits.
- `[symmetry reduced]` → exact `N!` canonicalization was active.

## 2. Monte Carlo Simulation (`meta sim`)
Use `meta sim` when the state space is too large for exhaustive BFS or to check action coverage & empirical costs at scale:
```sh
meta sim path/to/spec.meta --runs 500 --steps 80 --seed 42
```
Look for actions with `0` hits in the `coverage:` line — they often indicate overly tight `require` guards.

## 3. Guided Trace Execution (`meta trace`)
Replay a specific scenario step by step with live field diffs (`Δ`) and fan out `N` steps ahead (`--extend N`) to inspect every enabled continuation:
```sh
meta trace path/to/spec.meta --steps "deposit(amount: 100), dispute()" --extend 1
meta trace path/to/spec.meta --file scenario.txt --extend 2
```

## 4. Interactive Visual Exploration (`--emit html`)
Generate a zero-dependency, offline interactive HTML state-space & trace explorer:
```sh
meta compile path/to/spec.meta --emit html -o explorer.html
```
Also available: `--emit markdown` (Mermaid diagrams + truth tables), `--emit dot` (Graphviz), `--emit tla` (TLA+/TLC), `--emit smt2` (Z3/cvc5).
