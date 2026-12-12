# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability in `meta-lang` (for example: path traversal in `meta serve`, hook bypass in `claude-guard` / `git-pre-commit`, or command-injection / integrity bypass in `meta.lock` or `meta check`), please report it privately via GitHub Security Advisories:

https://github.com/karamage/meta-lang/security/advisories/new

Please include:
- `meta --version` and OS/architecture
- Minimal `.meta` spec or repository reproduction steps
- Expected vs actual behavior

## Trust Model Summary

- **Local hooks (`PreToolUse`, `PostToolUse`, `Stop`, `git-pre-commit`)** are fast local guardrails against accidental drift and agent shortcuts. Because an agent with unrestricted shell access can invoke flags manually, **final enforcement belongs in CI** (`meta check --strict --base origin/$GITHUB_BASE_REF` + `meta diff --fail-on-breaking`) backed by `CODEOWNERS` on `gate.meta`, `meta.lock`, and `.github/`.
- **`meta serve`** binds `127.0.0.1` by default, accepts only `GET`/`HEAD` requests, enforces a DNS-rebinding `Host` header allowlist, canonicalizes paths to prevent symlink traversal outside the workspace root, and enforces request timeouts.
- **Release binaries** ship with `.sha256` digests verified automatically by `install.sh`.
