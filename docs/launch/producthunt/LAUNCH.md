# Product Hunt launch kit — meta-lang v0.2.0

## Submission form

| Field | Value |
|---|---|
| Link | https://github.com/karamage/meta-lang |
| Name | meta-lang |
| Tagline (≤60) | Turn AGENTS.md into a gate your coding agent can't skip |
| Topics | Developer Tools, Artificial Intelligence, Open Source, GitHub |
| Pricing | Free (open source, MIT / Apache-2.0) |
| Thumbnail | `thumbnail.png` (240×240) |
| Gallery (1270×760) | `01-workbench-self.png`, `05-workbench-overview.png`, `03-model-check.png`, `04-conformance.png` |
| Interactive demo / extra link | https://karamage.github.io/meta-lang/workbench.html |

Tagline alternatives:
- Machine-checked guardrails for Claude Code, Cursor and Codex
- Your CLAUDE.md, but it fails the build

### Description (≤260)

Prose rules in AGENTS.md / CLAUDE.md can't fail a build. meta-lang is a single Rust binary that model-checks your spec, binds ADRs, boundaries and locked signatures to real code, and blocks Claude Code, Cursor or Codex until the gate is green.

## Maker's first comment

Hi Product Hunt 👋

I built meta-lang because my coding agents kept doing three things my CLAUDE.md told them not to: importing across layers I'd forbidden, re-proposing designs we'd already rejected, and "fixing" CI by weakening the tests.

Prose instructions can't stop any of that — they can't fail a build. So meta-lang turns them into a deterministic gate:

- **`gate.meta`** declares components, forbidden imports, ADRs (with rejected alternatives), locked function signatures and protected files.
- **`meta check`** enforces it in CI and in Claude Code's Stop hook — the agent literally cannot end its turn on red. Tests and the gate itself are SHA-256 pinned, so the agent can't move the goalposts.
- **`meta contract <file>`** gives the agent only the rules that apply to the file it's about to edit, instead of a 2,000-line AGENTS.md.
- **`meta verify`** model-checks the spec itself (state machines, decision tables, LTL liveness, Markov SLAs) and gives a shortest counterexample before any code exists.
- New in 0.2.0: the **Cognition Index** — one agent-written line per file, bound to the source hash, so the agent stops re-reading your repo every session — plus an **MCP server** with 15 tools.

It's one static binary, no runtime deps, MIT/Apache-2.0. The repo dogfoods itself: 15 components, 4 ADRs, 84/84 files indexed.

Try the zero-install Workbench in your browser: https://karamage.github.io/meta-lang/workbench.html

I'd love feedback on what rules you wish your agent actually followed. Happy to answer anything here!

## Social posts (launch day)

**X / Bluesky (EN)**
meta-lang is live on Product Hunt 🚀
Your AGENTS.md / CLAUDE.md, but it fails the build: model-checked specs, ADRs with rejected alternatives, locked signatures and a Stop hook that won't let Claude Code quit on red.
<PH link>

**X（日本語）**
Product Hunt に meta-lang を出しました。
AGENTS.md / CLAUDE.md の「お願い」を、CI と Stop フックで落ちる「ゲート」に変える Rust 製の単一バイナリです。形式検証・ADR・シグネチャロック・Cognition Index・MCP サーバー入り。
<PH link>

Notes:
- Launch at 00:01 PT (17:01 JST) for the full 24h window. Weekdays Tue–Thu are most competitive; a weekend launch is easier to place.
- Product Hunt prohibits asking for upvotes directly; ask for feedback/comments instead.
