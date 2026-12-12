---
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
