# Using meta-lang as a Coding Agent Harness (`AGENTS.md` / `CLAUDE.md`)

meta-lang is built for **harness engineering** — turning prose `AGENTS.md` / `CLAUDE.md` rules into one deterministic, tamper-proof loop:

```text
orient (meta map / meta contract) ──▶ agent works ──▶ meta check ──▶ pass ──▶ done
                                            ▲              │
                                            └── agent report (where, what, ADR rationale, how to fix)
```

Its job is to make that loop **safe to leave running**: the verdict is deterministic, the feedback is precise enough to act on in one turn, and the agent cannot win by moving the goalposts.

## Pairing with `AGENTS.md` / `CLAUDE.md`

Keep your repository's `AGENTS.md` (or `CLAUDE.md`) short and point the coding agent directly to the machine-checked harness:

```markdown
## Verification Harness (`meta-lang`)
- Orient with `meta map` before starting a task.
- Before editing any file, run `meta contract <file>` and obey its forbidden imports, locked signatures, `@meta-label` sections, and governing ADRs (never re-propose rejected alternatives).
- Run `meta check --format agent` after editing and fix every reported failure in code.
- Never edit protected files (`gate.meta`, `meta.lock`, or `protect` globs) or run `meta lock` yourself.
```

## The agent report

`meta check --format agent` prints a compact plain-text report designed to be pasted into an agent's context verbatim:

- the verdict and counts on the first line, so it can be grepped;
- one numbered block per failing check, with `file:line:col`, the rule as written in the spec, the problem, the offending lines, the tail of command output, and a `fix:` line;
- a `STOP` preamble and `revert:` instructions when protected files were touched;
- a closing `RULES:` line listing the protected paths and the non-negotiables.

Passing runs print a single line, so loops stay cheap.

## AI Coding Assistant Skills (`meta init --skills`)

Install all six [Agent Skills](https://agentskills.io) (`SKILL.md` format, compatible with Claude Code, Cursor, Gemini CLI, and Codex) directly into `.claude/skills/`:

```sh
meta init --skills
```

| Skill | Used when... |
|---|---|
| `meta-spec` | Writing or reviewing `.meta` models, temporal properties, Markov SLAs, and gates |
| `meta-verify` | Running `meta verify`, `meta sim`, `meta trace`, or `--emit html` |
| `meta-debug` | Interpreting E05xx counterexamples, lassos, deadlocks, and SLA failures |
| `meta-bind` | Scaffolding adapters (`--emit scaffold-py\|ts\|go\|rust`) and wiring `bind json` |
| `meta-arch` | Navigating `meta map`, `meta contract <file>`, `meta scan --anchors`, `meta reconcile`, ADRs & `meta serve` |
| `meta-index` | Authoring and refreshing grounded Cognition Index (`meta.index`) lines via `meta index plan` / `set` |

## Agentic Engineering Loop (Orient → Contract → Edit → Verify)

1. **Orient without reading source:** `meta map` (or install `meta hook install claude-code` so `SessionStart` injects `meta map` automatically).
2. **Inspect per-file rules before editing:** `meta contract <file>` prints the owning component/layer, read-only `protect` status, forbidden imports, governing ADRs + `rejected_alternatives`, locked symbol/`@meta-label` status, and exact verify command.
3. **Need deeper context?** Run `meta inspect <id> --max-tokens 2500` (deterministic token-budget shedding with an explicit omitted ledger) or `meta history <id>` (decision rationale + Git provenance).
4. **Brownfield onboarding:** Run `meta setup` (scans the repo with `meta scan`, scaffolds `gate.meta`, installs all 6 Agent Skills, and prints a ready-to-paste reflexion-loop prompt), then iterate with `meta reconcile` until component coverage and boundaries match reality.
5. **Keep the Cognition Index true:** after editing, `meta index plan` lists the stale and missing entries with their evidence (`source_sha`, public symbols, imports, importers); re-read each file and write its line with `meta index set` (or `meta index confirm` when it still holds). With `files <glob> must be indexed` in the gate, the Stop hook will not let the agent finish until it does.
6. **PR review & live exploration:** Run `meta diff --base origin/main --pr-comment --fail-on-breaking` in CI and `meta serve` locally to inspect the live Workbench UI. Each revision is compiled with its own `include`s (a missing one makes the diff report the revisions as incomparable). Besides removals, `meta diff` flags a same-named invariant, property, transition, goal, law, decision or function whose meaning changed, an added or changed `assume`, a changed default fairness (with every property whose effective fairness moved), and changed `verify` bounds, crash or deadlock settings as `review_required`, showing old and new text; dropping `proof exhaustive` or a condition falling from `proved` to bounded or sampled is `breaking`. It never judges whether a new formula is weaker or stronger, and reformatting alone yields no items.
7. **Read verification results by condition:** `meta verify --format json` carries an `evidence` list with one entry per condition (status, method, limits, reasons, assumptions). With `--format agent` (and the MCP `meta_verify` tool), everything not proved outright is listed under `NOT PROVED OUTRIGHT` with its reason, e.g. a `reachable` goal `not_found_within_bounds (depth)`. A Markov `expect` on a truncated or sampled graph is `E0544` (indeterminate), not a pass: raise the bounds until the search is exhaustive.

8. **Test the spec before trusting it:** after writing or changing a model, run `meta mutate <spec>`. Each `SURVIVED` entry is a wrong system the spec would accept, with the shortest run that shows it. Add the claim that forbids it; do not lower `--min-score` or copy the behaviour into a claim word for word.

## Hooks (`claude-code` & `git-pre-commit`)

```sh
meta hook install claude-code     # SessionStart (`meta map`), PreToolUse (`claude-guard`), PostToolUse (`--only-new`), Stop (`claude-stop`)
meta hook install git-pre-commit  # Staged-index snapshot Git pre-commit hook (unstaged edits cannot mask staged violations)
meta hook status                  # Inspect installed Claude Code and Git hooks
meta mcp install claude-code      # Register `meta mcp` in .mcp.json (also cursor, vscode, codex, all)
meta doctor                       # Read-only health check of Git, spec, lock, waivers, hooks, skills, index, MCP & PATH
```

### MCP

`meta mcp` is a stdio MCP server with 19 tools: `meta_map`, `meta_contract`, `meta_check` (supports `strict`, `only_new`, `static_only`), `meta_verify`, `meta_mutate` (supports `target`, `min_score`, `max_mutants`), `meta_linearize` (`history`, supports `machine`, `max_configs`), `meta_sim` (supports `observe`, `stop_on_hit`, `runs`, `steps`, `seed`), `meta_trace` (supports `steps`, `replay`, `scenario`, `validate_log`, `extend`), `meta_inspect` (supports `snippets`), `meta_reconcile`, `meta_scan` (supports `anchors`), `meta_diff`, `meta_history`, `meta_index_overview` (chunked whole-index delivery: follow `next_cursor` with the same `index_sha`; a change mid-delivery restarts at chunk 0), `meta_index_plan`, `meta_index_update` (all-or-nothing batch), `meta_index_search`, `meta_index_impact` and `meta_index_status`. Each tool runs the `meta` binary itself, so results match the CLI, CI and the Stop hook exactly. The SessionStart hook also injects the whole index when it fits in 8,000 tokens.

## Claude Code

```sh
meta init --claude
```

This merges the following into `.claude/settings.json` without touching your other settings (see [`examples/claude-code`](../examples/claude-code/.claude/settings.json)):

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|MultiEdit|Write|NotebookEdit|Bash",
        "hooks": [{ "type": "command", "command": "meta hook claude-guard --spec \"$CLAUDE_PROJECT_DIR/gate.meta\"" }]
      }
    ],
    "Stop": [
      {
        "hooks": [{ "type": "command", "command": "meta hook claude-stop --spec \"$CLAUDE_PROJECT_DIR/gate.meta\"", "timeout": 1800 }]
      }
    ]
  }
}
```

### `claude-guard` (PreToolUse)

Reads the tool call from stdin. If an `Edit`, `MultiEdit`, `Write` or `NotebookEdit` targets the spec, `meta.lock` or a `protect`ed file, it exits with code 2 and explains why; Claude Code blocks the call and shows the reason to the model. For `Bash`, it blocks commands that both look like writes (`>`, `sed -i`, `rm`, `mv`, `git checkout`, `git restore`, ...) and mention a protected path, as well as `meta lock` and `--allow-ruler-changes`.

The Bash check is a heuristic, a speed bump rather than a wall. The wall is the ruler check inside `meta check`, which no shell trick gets past: the git diff against the base and the SHA-256 pins in `meta.lock`.

### `claude-stop` (Stop)

Runs the full gate when Claude tries to end its turn. If the gate fails, it exits with code 2 and writes the agent report to stderr, which Claude Code feeds back to the model as its next instruction. The agent can only stop on green.

`--max-blocks N` lets the agent stop after N consecutive failed attempts, so a gate that cannot pass hands control back to a human instead of looping forever. The counter resets when the gate passes.

If the spec does not compile, the hook blocks with a `SPEC ERROR` report that tells the agent to stop and ask a human, because the spec is protected and the agent must not "fix" it.

## Other agents and plain loops

Anything that can run a command can use the gate:

```sh
#!/usr/bin/env bash
set -u
for attempt in $(seq 1 10); do
  if meta check --format agent > .meta-feedback.txt; then
    echo "gate passed after $attempt attempt(s)"; exit 0
  fi
  your-agent --prompt "The quality gate failed. Fix the code.

$(cat .meta-feedback.txt)"
done
echo "gate still failing; needs a human" >&2; exit 1
```

Exit codes are stable: `0` passed, `1` failed, `2` spec or usage error. For structured consumers use `--format json` (schema version 1): every check has `kind`, `label`, `line`, `status`, `summary`, `hint`, `findings[]` (with `file`, `line`, `column`, `message`, `snippet`) and optional `output`.

## CI: the last line of defense

Locally the base is `HEAD`, which an agent could move by committing. In CI, compare against the branch you merge into:

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- run: cargo install --locked --git https://github.com/karamage/meta-lang meta-lang
- run: meta check --format github --base origin/${{ github.base_ref || 'main' }}
```

`--format github` turns findings into inline annotations on the pull request and writes the agent report to the job summary. `meta compile --emit github-actions` generates a complete workflow.

Combine this with a `CODEOWNERS` entry for `gate.meta`, `meta.lock` and your protected paths, so changes to the ruler always need a human review.

## Writing gates that agents respond well to

- **Write hints as instructions.** `hint "Use Money.fromCents(); never convert amounts to floats."` beats `hint "no floats"`.
- **Prefer `added lines in` for hygiene rules** on legacy code: you stop the bleeding without demanding a rewrite.
- **Put behaviour in `cases` tables.** A failing row names the exact input and the expected versus actual output; agents fix those in one turn.
- **Use `forall` for invariants.** Shrunk counterexamples are small, so the fix is obvious.
- **Keep the fast checks fast.** Static checks run first and in parallel; put slow end-to-end commands in their own requirement so `--only` can skip them while iterating.
- **Protect what judges.** Acceptance tests, linter and compiler configs, snapshot files, CI configuration.
