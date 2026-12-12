---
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
