<h1 align="center">meta-lang</h1>

<p align="center">
  <b>Specs that compile into Quality Gates.</b><br>
  Write your definition of done once. Every agent loop, git hook and CI run enforces it the same way:<br>
  deterministically, in seconds, with instructions an AI agent can act on.
</p>

<p align="center">
  <a href="https://github.com/karamage/meta-lang/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/karamage/meta-lang/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.88%2B-orange">
  <img alt="License" src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue">
  <a href="README.ja.md"><img alt="日本語" src="https://img.shields.io/badge/README-日本語-red"></a>
</p>

<p align="center"><img src="docs/assets/demo.svg" alt="meta check output" width="860"></p>

---

## The problem

Coding agents now write code faster than anyone can review it. The bottleneck has moved from *writing* code to *verifying* it, and most teams verify against specs written in prose:

> "Amounts must never use floating point." "The domain layer must not depend on infrastructure." "Every migration must be reversible."

Prose cannot be checked mechanically. So the check becomes an LLM reviewer whose verdict changes from run to run, or a human skimming a diff. Worse, an agent told to "make the tests pass" will cheerfully rewrite the tests, sprinkle `@ts-ignore`, or mark the failing case `.skip`.

Wiring more agents into a "software factory" does not fix this. Constraining **how** the work is done (fixed pipelines, designer/implementer/reviewer roles) breaks on the first irregular task. What you actually need is to constrain **the exit**:

```text
  [entry]  pick only the context this task needs
     │
     ▼
  [work]   let the model work freely: no fixed procedure, adapts to surprises
     │
     ▼
  [exit]   Quality Gate: deterministic verification of the goal conditions
             ├── fail → the exact errors go straight back to the agent
             └── pass → only now does the loop end and the change ship
```

**meta-lang is a specification language for that exit.** A `.meta` file is a spec, and the compiler turns it into a Quality Gate. If it compiles, it runs. If it fails, it says where, why, and how to fix it.

## A 30-second tour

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

Run `meta check --format agent` and an agent gets this back as its next prompt:

```text
QUALITY GATE FAILED: 4 of 8 checks failed [spec gate.meta, tier standard, base HEAD]

[1] PAY-001 Money is integer cents, never floating point
    rule: files "src/payments/**/*.ts" must not contain /parseFloat|toFixed/  (gate.meta:7)
    problem: 1 forbidden match in 1 file
    - src/payments/cart.ts:2:32: matches /parseFloat|toFixed/
        | amounts.reduce((a, b) => a + parseFloat(b), 0)
    fix: Use Money.fromCents(); never convert amounts to floats.

[2] ARCH-001 The domain never imports infrastructure
    rule: files "src/domain/**" must not import "src/infra/**"  (gate.meta:12)
    problem: 1 forbidden import
    - src/domain/order.ts:2: imports "../infra/db" (resolves to src/infra/db), crossing the forbidden boundary "src/infra/**"
        | import { db } from '../infra/db'
    fix: Remove the import and depend on an abstraction that lives on the allowed side of the boundary.

[3] CLI-001 Quotes are computed correctly
    rule: cases "node quote.js {cart}" (3 rows)  (gate.meta:16)
    problem: 2 of 3 cases failed
    - gate.meta:18: case cart="[]": expected stdout to equal "0", got "0.00"
    - gate.meta:19: case cart="[1999, 1]": expected stdout to equal "2000", got "2000.00"
    command: node quote.js '[]'  → exit code 0
    stdout (tail):
        | 0.00
    fix: Fix the implementation until the command meets its expectations. Read the output above.

[4] HYGIENE The change does not cheat
    rule: added lines in "src/**" must not contain ESCAPE_HATCHES  (gate.meta:25)
    problem: 1 forbidden line added (vs HEAD)
    - src/domain/order.ts:1:4: added line matches ESCAPE_HATCHES
        | // @ts-ignore
    fix: Take these lines out of your change and fix the underlying problem instead.

RULES: Fix the implementation, not the gate. Do not modify protected files (gate.meta, meta.lock,
tests/acceptance/**). Do not add suppression comments, skip or weaken tests, or special-case the checks.
When done, run the gate again.
```

Every finding has a location, the violated rule, and a fix. No second model, no flaky scoring: the same input always gives the same verdict.

## Why it is different

| | LLM reviewer | Hand-written gate script | **meta-lang** |
|---|---|---|---|
| Same input, same verdict | ✗ | ✓ | ✓ |
| Spec errors caught before running | — | ✗ (fails at runtime, or silently passes) | ✓ every regex, glob and template is compiled |
| Agent can't rewrite the ruler | ✗ | only if you remember to write it | ✓ `protect` + `meta.lock` + git diff, built in |
| Output an agent can act on | sometimes | rarely | ✓ `file:line`, rule, fix |
| Behavioural specs | ✗ | ad hoc | ✓ example tables and property tests with shrinking |
| Architecture rules | ✗ | regex soup | ✓ `must not import`, language-aware |
| Strictness matched to risk | ✗ | ✗ | ✓ tiers change what the compiler accepts |

## Features

- **A compiler, not a config file.** Typos, invalid regexes, bad globs, unknown placeholders and missing ids are compile errors with rustc-style diagnostics and "did you mean" suggestions. A broken gate never silently passes.
- **The ruler is protected.** `protect` declares files the implementing agent must not touch (acceptance tests, linter configs). The spec and `meta.lock` are always protected. Changes are caught by git diff *and* by SHA-256 pins, and when the ruler is tampered with, command checks are skipped because their results can't be trusted.
- **Diff-aware anti-cheating.** `added lines in "src/**" must not contain ESCAPE_HATCHES` judges only what this change adds. Built-in patterns: `ESCAPE_HATCHES`, `TEST_SKIPS`, `DEBUG_LEFTOVERS`, `SECRETS`, `CONFLICT_MARKERS`, `TODO_MARKERS`.
- **Behaviour as data.** `cases` tables are executable examples. `forall` runs seeded property tests over generated inputs (`int`, `string`, `one_of`, `bool`) and shrinks failures to a minimal counterexample. Same seed, same inputs, on every machine.
- **Architecture boundaries.** `files "src/domain/**" must not import "src/infra/**"` understands TypeScript/JavaScript, Python, Rust, Go, Java and Kotlin imports, and resolves relative paths.
- **Traceability.** `trace "tests/**"` proves that at least one test mentions the requirement id.
- **Pairing rules.** `each "migrations/{v}.up.sql" requires "migrations/{v}.down.sql"`.
- **Tiers.** `prototype`, `standard`, `critical`. In `critical`, the compiler requires `protect`, ids and `trace` on every requirement, explicit timeouts, no `advisory` checks, and treats globs that match nothing as failures.
- **Agent-native.** `--format agent` for loops, `meta hook claude-guard` blocks edits to protected files *before* they happen, and `meta hook claude-stop` keeps Claude Code working until the gate is green.
- **CI-native.** `--format github` produces inline PR annotations and a job summary; `--format json` gives a stable schema.
- **One source of truth.** `meta compile --emit markdown` generates human-readable spec docs; `--emit github-actions` generates the CI workflow.
- **Fast and boring.** A single static binary. Static checks run in parallel and take milliseconds. `meta fmt` keeps specs canonical.

## Install

```sh
# prebuilt binary (Linux and macOS, x86_64 and arm64)
curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh

# or from source (Rust 1.88+)
cargo install --locked --git https://github.com/karamage/meta-lang meta-lang
```

This installs the `meta` binary. `git` must be on `PATH`; commands in specs run through `sh`.

## Quick start

```sh
cd your-repo
meta init                            # detects Rust / Node / Python / Go and writes gate.meta
meta check --allow-ruler-changes     # iterate on the spec while it is still uncommitted
meta lock                            # pin the spec and protected files (you, the human)
git add gate.meta meta.lock && git commit -m "Add quality gate"
meta check                           # from now on, this is what agents and CI run
meta init --claude                   # optional: wire the gate into Claude Code hooks
```

The spec is part of "the ruler", so `meta check` treats uncommitted edits to it as tampering. Commit gate changes (with a fresh `meta lock`) and the gate is green again.

## Using it with coding agents

**Claude Code.** `meta init --claude` merges two hooks into `.claude/settings.json`:

- `PreToolUse` → `meta hook claude-guard` refuses `Edit`/`Write` calls on protected files, and `Bash` commands that would rewrite them, *before* they run.
- `Stop` → `meta hook claude-stop` runs the gate when the agent tries to finish. If the gate fails, the agent report is fed back and the agent keeps working. It can only stop on green. `--max-blocks N` hands control back to a human after N failed attempts.

**Any agent or loop.** The contract is just an exit code and text:

```sh
until meta check --format agent > feedback.txt; do
  your-agent --prompt "$(cat feedback.txt)"
done
```

**CI.** Gate every pull request against the base branch so even committed tampering is caught. With the bundled GitHub Action:

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- uses: karamage/meta-lang@v0.1.0
  with:
    spec: gate.meta
```

or anywhere else with `meta check --format github --base origin/main`, or generate a workflow with `meta compile --emit github-actions`.

See [docs/agents.md](docs/agents.md) for details.

## The language at a glance

| Construct | Meaning |
|---|---|
| `spec name { ... }` | One gate per file |
| `tier prototype \| standard \| critical` | How strict the compiler is |
| `base "origin/main"` | What "added lines" and "changed files" are measured against (default `HEAD`) |
| `protect "glob", ...` | Files the agent must not change |
| `let name = "glob" \| /regex/ \| [..]` | Named values |
| `req ID "title" { ... }` | A requirement: a group of checks with an id |
| `doc "..."` / `trace "glob"` | Rationale / some file in `glob` must mention the id |
| `file "path" exists` / `absent` | Presence |
| `files G [except G] must contain P` | Every selected file matches |
| `files G must not contain P` | No selected file matches; reports every hit |
| `files G must have at most N lines` | Size limit |
| `files G must not import "module", ...` | Architecture boundary |
| `added lines in G must not contain P` | Diff-aware ban |
| `each "a/{x}.up" requires "a/{x}.down"` | Pairing rule with captures |
| `run "cmd" [in, timeout, env, stdin] expect ...` | Command with expectations |
| `cases "cmd {col}" { \| col \| stdout \| exit \| ... }` | Example table |
| `forall x in int(0, 9), s in string(1, 8) { run ... }` | Property test with shrinking |
| `hint "..."` / `advisory` | Fix-it text / warn instead of fail |

Full reference: [docs/language.md](docs/language.md). Diagnostics: [docs/diagnostics.md](docs/diagnostics.md). Examples: [examples/](examples/).

## Match the gate to the stakes

| What you are building | Cost of breakage | Tier | Typical gate |
|---|---|---|---|
| Throwaway prototype, internal script | Fix it in a minute | `prototype` | build passes, smoke test, no secrets |
| UI and everyday product work | Users get confused | `standard` | tests, lint, boundaries, no escape hatches |
| Auth, payments, migrations | Money and trust | `critical` | everything above, traced to tests, locked ruler, property tests, round-trip checks |

The model can be the same in every row. Only the exit changes, which keeps prototypes fast and critical code safe.

## Design principles

1. **Constrain the exit, not the process.** Procedures break on irregular tasks. Goal conditions do not.
2. **The one being measured cannot touch the ruler.** Protection is part of the language, not an afterthought in a shell script.
3. **Fail fast and deterministically, with a fix.** Static checks return in milliseconds. Every failure says where, what and how, because a precise error is the best prompt.

meta-lang gates itself: see [`gate.meta`](gate.meta).

## FAQ

**Is this formal verification?** No. meta-lang checks observable properties of a codebase and its behaviour, not proofs about all executions. It sits between a linter and TLA+/Dafny: much cheaper to write than proofs, and much more precise than prose.

**Why not just a shell script?** You can write one, and you'll eventually reimplement ruler protection, diff parsing, timeouts, readable failures and a test runner. You'll also find typos in it only when it silently passes. meta-lang does all of that, and its compiler rejects the typos.

**Can the agent just run `meta lock`?** `claude-guard` blocks it, and `meta.lock` is itself protected by the git diff check: a re-lock shows up as a change to a protected file. In CI, diffing against `origin/main` catches even committed tampering.

**Windows?** Commands run through `sh` (set `META_SHELL` to override). Git Bash or WSL work; native Windows support is on the roadmap.

## Roadmap

- `json`/`yaml` assertions (`json "package.json" at ".scripts.test" exists`)
- Includes and shareable gate packages
- LSP and editor integrations beyond syntax highlighting ([editors/vscode](editors/vscode))
- Native Windows shell support

## Contributing

Issues and PRs are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Every change must pass `meta check`.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
