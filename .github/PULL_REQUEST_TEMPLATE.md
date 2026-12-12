## Summary

<!-- Describe what changed and why. -->

## Verification Checklist

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test`
- [ ] `meta index plan` is clean (all modified `src/**/*.rs` entries refreshed in `meta.index`)
- [ ] `meta check` passes (if `gate.meta` or `tests/**` changed intentionally, note it for maintainer review + `meta lock`)
