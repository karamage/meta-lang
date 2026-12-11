---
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
