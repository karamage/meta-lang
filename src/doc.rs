//! `meta doc`: offline built-in reference guides for humans and coding agents.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DocTopic {
    pub slug: &'static str,
    pub title: &'static str,
    pub body: &'static str,
}

pub const TOPICS: &[DocTopic] = &[
    DocTopic {
        slug: "overview",
        title: "Overview: Formal Verification + Source-Bound Architecture Gate",
        body: DOC_OVERVIEW,
    },
    DocTopic {
        slug: "onboarding",
        title: "Brownfield Onboarding Reflexion Loop",
        body: DOC_ONBOARDING,
    },
    DocTopic {
        slug: "components",
        title: "Components, Boundaries, Symbol Locks & @meta-label",
        body: DOC_COMPONENTS,
    },
    DocTopic {
        slug: "decisions",
        title: "Architectural Decision Records (adr) & Rejected Alternatives",
        body: DOC_DECISIONS,
    },
    DocTopic {
        slug: "models",
        title: "Formal Models: Types, Tables, State Machines, LTL & Markov SLAs",
        body: DOC_MODELS,
    },
    DocTopic {
        slug: "index",
        title: "Cognition Index: Agent-Authored, Hash-Bound System Knowledge",
        body: DOC_INDEX,
    },
    DocTopic {
        slug: "workflow",
        title: "Day-to-Day Agent Loop, Trust Model & CI Gate",
        body: DOC_WORKFLOW,
    },
    DocTopic {
        slug: "rules",
        title: "All Static, Architecture, Drift & Execution Checks",
        body: DOC_RULES,
    },
];

pub fn find(slug: &str) -> Option<&'static DocTopic> {
    let key = slug.trim().to_ascii_lowercase();
    TOPICS.iter().find(|t| t.slug == key)
}

pub fn render_index() -> String {
    let mut out = String::from("meta doc — offline reference topics:\n\n");
    for t in TOPICS {
        out.push_str(&format!("  {:<14} {}\n", t.slug, t.title));
    }
    out.push_str("\nRun `meta doc <topic>` to read a guide (or `--json`).\n");
    out
}

const DOC_OVERVIEW: &str = r#"# meta-lang Overview

meta-lang unifies four layers of software correctness in a single static binary:

1. **Formal Model Checking (`meta verify`, `meta sim`, `meta trace`)**
   Model types, pure functions, algebraic laws, decision tables, and concurrent
   state machines with full LTL + CTL `possibly`, crash recovery (`ephemeral`),
   symmetry reduction, and exact Markov chain latency/probability SLAs.

2. **Source-Bound Architecture & Reasoning (`component`, `adr`, `layers`, `waive`)**
   Bind components to real files and external packages, enforce forbidden
   dependency boundaries backed by `adr` rationales and `rejected_alternatives`,
   and lock critical API signatures (`lock symbol`) and code blocks (`@meta-label`).

3. **Agentic Engineering Loop (`meta map`, `meta contract`, `meta reconcile`, `meta serve`)**
   Give coding agents exact per-file obligations before editing (`meta contract <file>`),
   reconcile declared architecture against live imports & Git co-change (`meta reconcile`),
   and inspect everything visually in a live local Workbench (`meta serve`).

4. **Tamper-Proof Quality Gate & Conformance (`meta check`, `meta lock`, `bind`)**
   Pin the spec, acceptance tests, locked symbols, and `@meta-label` sections in
   `meta.lock` (SHA-256). Test real implementations in any language against verified
   models with automatic delta-debugging trace shrinking.
"#;

const DOC_ONBOARDING: &str = r#"# Brownfield Onboarding Reflexion Loop

Follow this meet-in-the-middle loop to add meta-lang to an existing repository:

1. **Scan neutral facts (zero config needed):**
   `meta scan`
   Inspect module groups, circular dependencies, one-way edges, external deps,
   Git churn hotspots (`commits * loc`), and hidden temporal coupling (co-change
   without direct imports).

2. **Bootstrap the gate & Agent Skills:**
   `meta setup`
   Generates a starter `gate.meta` and installs Agent Skills for Claude Code,
   Cursor, Gemini CLI, and Codex.

3. **Declare components & ADRs:**
   Map your top module groups into `component` blocks (`owns`, `uses`, `forbids`)
   and record high-leverage `adr` blocks with `rationale` and `reject <slug> "..."`.

4. **Reconcile spec vs live code:**
   `meta reconcile`
   Eliminate unowned source files, inspect divergences (actual imports not in `uses`),
   and check cohesion/instability + hidden cross-component co-change.

5. **Add formal models where bugs are expensive:**
   Write a `decision` table for branching business rules and a `machine` for
   stateful lifecycles or concurrent protocols. Verify with `meta verify`.

6. **Lock the ruler & commit:**
   `meta check --allow-ruler-changes`
   `meta lock`
   `git add gate.meta meta.lock && git commit -m "Add meta-lang gate"`
"#;

const DOC_COMPONENTS: &str = r#"# Components, Boundaries, Symbol Locks & @meta-label

## Declaring Components

```meta
component domain "Core Domain" {
  doc "Pure business rules with zero infrastructure dependencies."
  owns "src/domain/**"
  forbids infra, external_http per PURE_DOMAIN reason "Domain logic must remain pure."
  lock symbol "calculate_fee" in "src/domain/fee.rs"
  lock label "conservation-check"
  verified_by "tests/domain.rs"
}

component infra "Infrastructure" {
  owns "src/infra/**"
  uses domain
}

component secret {
  parent domain
  internal
  owns "src/domain/internal/**"
}

component external_http {
  external
  packages "reqwest", "hyper"
}
```

## Internal Visibility & Bound Verifiers
- Add `internal` (or `visibility internal`) on a child component with `parent <p>`
  so imports from outside `<p>`'s subtree fail `meta check`.
- Every `verified_by "<path>"` file is SHA-256 pinned in `meta.lock`
  (`verifier:<path>`), catching silent edits or weakened assertions in bound tests.
- Run `meta scan --anchors --path src/domain` to print paste-ready `lock symbol`,
  `lock label`, and candidate `verified_by` snippets.

## Symbol Signature Locking (`lock symbol`)
Hashes the formatter-normalized signature (ignoring line wraps and trailing
commas) into `meta.lock`. Body edits pass; signature changes fail `meta check`
until reviewed and re-locked via `meta lock`.

## Protected Code Sections (`@meta-label`)
Annotate any critical guard in source code:

```rust
// @meta-label conservation-check
assert!(total_in == total_out);
```

Declare `lock label "conservation-check"` in a `component` or `req`. `meta lock`
hashes the comment-stripped tokens of the enclosing block (or span until
`// @meta-label end`). Any edit to the guarded logic fails `meta check`.
"#;

const DOC_DECISIONS: &str = r#"# Architectural Decision Records (`adr`)

Record WHY a rule or boundary exists and WHICH alternatives were already rejected:

```meta
adr NO_RUNTIME "Single static Rust binary" {
  statement "Ship meta-lang as a single static binary with zero external runtimes."
  rationale "Developers and CI pipelines can run `meta verify` in milliseconds without installing JVM, Python, or Node."
  reject jvm_solver "Wrapping TLC requires a JVM and breaks zero-setup adoption."
  reject node_workbench "Requiring npm/Vite to build from source slows builds and breaks offline airgapped use."
  governs engine, emit, LAYERS
}
```

When any check governed by `NO_RUNTIME` (via `governs` or `per NO_RUNTIME`) fails:
- `meta check` prints the `statement`, `rationale`, and `rejected_alternatives` (`reject` entries).
- `meta check --format agent` explicitly instructs the coding agent:
  `Do not re-propose already-rejected alternatives: jvm_solver, node_workbench.`
- `meta contract <file>` surfaces the decision *before* the agent edits the file.
- `meta history <id>` displays full decision rationale alongside Git commits.
"#;

const DOC_MODELS: &str = r#"# Formal Models in meta-lang

- **Refinement types & maps:**
  `type Cents = Int where self >= 0 and self <= 10_000`
  `symmetric type Node = N1 | N2 | N3`
  `Map<Node, Int>` with `{=>}`, `put`, `get_or`, `remove`, `keys`, `values`.
- **Decision tables (`decision`):** proved complete (no missing combinations),
  consistent (no conflicting overlaps), and dead-row-free.
- **State machines (`machine`):** BFS state-space exploration checking
  `invariant`, `ensure` (`old.x`), `transition`, `reachable`, deadlocks,
  multi-step concurrent threads (`step`, `await`, `choose`), crash recovery
  (`ephemeral`, `crashes true`), full LTL + CTL `possibly` (`property`), and
  exact Markov chain probabilities & latency percentiles (`weight`, `cost`, `expect`).
- **Strength of the spec:** `meta mutate` plants bugs in guards, steps, tables and
  functions and lists the ones no claim catches.
- **Recorded concurrent runs:** `meta linearize <spec> <history.jsonl>` checks whether
  overlapping calls have a one-at-a-time order that the `machine` allows.
- **Simulation & traces:** `meta sim` (Monte Carlo) and `meta trace --steps "..." --extend 1`.
- **Exporters:** `meta compile --emit tla|smt2|dot|html|workbench|markdown|scaffold-py|ts|go|rust`.
"#;

const DOC_WORKFLOW: &str = r#"# Day-to-Day Agent Loop & Trust Model

## Agent Loop
1. **Orient:** `meta map` (or `meta map --mermaid --with-check`)
2. **Before editing a file:** `meta contract <file>` (or pipe `meta check --format ndjson | meta contract - --stdin-format json`)
3. **Edit code** obeying boundaries, locked signatures, and rejected alternatives.
4. **Verify:** `meta check --format agent [--only-new --strict]`
5. **Inspect drift / PR review:** `meta diff --base origin/main --pr-comment --fail-on-breaking`

## Trust Model
- `protect` globs, `gate.meta`, `component.verified_by` files, locked symbol
  signatures, and `@meta-label` sections are pinned in `meta.lock`.
- `waive ... expires "YYYY-MM-DD"` enforces real calendar dates at compile time
  and expires automatically at runtime (expired waivers never suppress failures).
- Local Claude Code hooks (`meta hook install claude-code`) inject `meta map`
  at `SessionStart`, block edits to protected files in `PreToolUse`, run fast
  `--only-new --static-only` checks in `PostToolUse`, and gate completion in `Stop`.
- `meta hook install git-pre-commit` evaluates an isolated staged-index snapshot
  (`git checkout-index`) so unstaged edits cannot mask staged violations.
- CI runs `meta check --strict --base origin/main` and `meta diff --base origin/main --fail-on-breaking`
  against the protected branch so even committed tampering is caught in review.
"#;

const DOC_RULES: &str = r#"# Checks & Rules Reference

## Static & Architecture
- `file "<path>" exists | absent`
- `files <glob> [except <glob>] must [not] contain <pattern>`
- `files <glob> must contain <pattern> at most <N> times` (total over all files: a ratchet for debt you cannot remove today)
- `files <glob> must have at most <N> lines` | `<N> bytes`
- `files <glob> must have live links` (relative Markdown links, `#headings`, `#L10` lines)
- `files <glob> must not import <target>, ...`
- `files <glob> must have acyclic imports`
- `files <glob> must be indexed [in "meta.index"]` (Cognition Index: fresh, grounded entry per file)
- `layers ["low/**", "mid/**", "high/**"]`
- `component <id> { owns ...; uses ...; forbids ... per <ADR>; lock symbol ...; lock label ...; verified_by ... }`
- `added lines in <glob> must not contain <pattern>` (built-ins: `ESCAPE_HATCHES`, `TEST_SKIPS`, `DEBUG_LEFTOVERS`, `SECRETS`)
- `each "a/{x}.up" requires "a/{x}.down"`
- `json "<file>" { ".path" exists | == v | ... }`
- `waive "<target>" [in "<glob>"] { reason "..."; expires "YYYY-MM-DD" }`

## Formal & Conformance
- `law`, `decision` (+ `bind cli|json`), `machine` (+ `bind json`)

## Execution
- `run "<cmd>" [timeout 2m] [expect ...]`
- `cases "<cmd> {arg}" { | arg | stdout | exit | ... }`
- `forall x in int(0, 100) runs 50 { run "..." }`
"#;

const DOC_INDEX: &str = r#"# Cognition Index (`meta.index`)

One dense line per file, written by the coding agent from the actual source,
so any agent in any later session knows the system before it starts searching:

```text
== src/engine/ ==
mod.rs [KQ9L] @3fa9c1d2e4b5 F: Runs compiled gate checks in ruler, static, exec phases | R: src/ir.rs, src/lock.rs | A: run, Report | S: A tampered ruler skips exec checks
```

`[KQ9L]` = Layer, Domain, Importance (1-9), Scale (computed from the line
count). `@3fa9c1d2e4b5` is the SHA-256 of the source the entry describes.

## What meta checks (the machine contract)
- **stale**: the source changed since the entry was written
- **missing**: a file in scope has no entry
- **invalid**: tags outside the dictionary, an `R` path that does not exist,
  an `A` identifier the file neither declares nor uses, `S` over budget
- **orphan**: the file no longer exists

Gate it: `files "src/**" except "src/generated/**" must be indexed`.
A Claude Code Stop hook then keeps the agent working until the index is true.

## Commands
- `meta index init` / `status` / `plan [files]` / `stats`
- `meta index set <file> --sha <h> --tags KG7 --f .. --r .. --a .. --s ..`
- `meta index apply batch.json` (all-or-nothing), `confirm`, `rm`
- `meta index show [--max-tokens N --cursor K]` (chunked whole-index delivery)
- `meta index search <terms>`, `meta index impact <file>`, `meta index fmt`
- MCP: `meta mcp` exposes `meta_index_overview`, `meta_index_plan`,
  `meta_index_update`, `meta_index_search`, `meta_index_impact`,
  `meta_index_status` next to `meta_map`, `meta_contract`, `meta_check`.

## Authority
The model owns meaning; meta owns structure, grounding, freshness, and atomic
writes. A green index means every entry is fresh and grounded, not that every
sentence is true: review index diffs like code.
"#;
