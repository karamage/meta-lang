# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-10

Initial release.

- The `.meta` specification language: `spec`, `tier`, `base`, `protect`, `let`, `req`, `doc`, `trace`, and the checks `file`, `files … must (not) contain`, `must have at most N lines`, `must not import`, `added lines in`, `each … requires`, `run`, `cases` tables and `forall` property tests with shrinking.
- A compiler with rustc-style diagnostics, stable error codes, "did you mean" suggestions and tier policies (`prototype`, `standard`, `critical`).
- Gate integrity: protected files are verified against the git diff base and SHA-256 pins in `meta.lock`; command checks are skipped when the ruler was tampered with.
- Built-in patterns: `ESCAPE_HATCHES`, `TEST_SKIPS`, `DEBUG_LEFTOVERS`, `SECRETS`, `CONFLICT_MARKERS`, `TODO_MARKERS`.
- Reporters: `human`, `agent`, `json`, `github` (annotations and job summary).
- `meta compile --emit plan|json|markdown|github-actions`, `meta fmt`, `meta lock`, `meta init`.
- Claude Code integration: `meta hook claude-guard` (PreToolUse) and `meta hook claude-stop` (Stop).
- A reusable GitHub Action and an install script for prebuilt binaries.
