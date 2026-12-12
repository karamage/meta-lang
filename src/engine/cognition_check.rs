//! `files <glob> must be indexed [in "<path>"]`: the Cognition Index gate.

use crate::engine::cognition;
use crate::engine::workspace::Workspace;
use crate::engine::{Finding, Outcome};
use crate::ir::{FileSet, Tier};
use crate::style::plural;

pub(super) fn check_indexed(ws: &Workspace, tier: Tier, files: &FileSet, index: &str) -> Outcome {
    let audit = cognition::audit(ws, index, &|f| files.matches(f));
    if audit.in_scope == 0 {
        let msg = format!("no files match {}", files.display());
        return if tier == Tier::Critical {
            Outcome::fail(msg, vec![Finding::msg("check the file glob")])
        } else {
            Outcome::warn(format!("{msg}; check is vacuous"))
        };
    }
    if !audit.exists {
        return Outcome::fail(
            format!("`{index}` does not exist"),
            vec![Finding::msg(format!(
                "run `meta index init`, then `meta index plan` to author the {} entr{}",
                audit.in_scope,
                if audit.in_scope == 1 { "y" } else { "ies" }
            ))],
        );
    }

    let mut findings = Vec::new();
    for p in &audit.parse_issues {
        findings.push(Finding::at(index, Some(p.line), None, p.message.clone()));
    }
    for s in &audit.stale {
        findings.push(Finding::at(
            &s.path,
            None,
            None,
            format!(
                "stale entry: source changed since it was described (@{} -> @{})",
                s.recorded, s.current
            ),
        ));
    }
    for m in &audit.missing {
        findings.push(Finding::at(m, None, None, "no index entry"));
    }
    for inv in &audit.invalid {
        for e in &inv.errors {
            findings.push(Finding::at(
                index,
                Some(inv.line),
                None,
                format!("{}: {e}", inv.path),
            ));
        }
    }
    for o in &audit.orphan {
        findings.push(Finding::at(
            index,
            Some(o.line),
            None,
            format!("orphan entry: `{}` no longer exists; remove it", o.path),
        ));
    }

    if findings.is_empty() {
        let c = &audit.coverage;
        return Outcome::pass(format!(
            "{} file{} indexed and fresh ({} lines in ~{} index tokens, {:.1}x compression)",
            c.files,
            plural(c.files),
            c.lines,
            c.index_tokens,
            c.compression()
        ));
    }
    let mut parts = Vec::new();
    for (n, what) in [
        (audit.stale.len(), "stale"),
        (audit.missing.len(), "missing"),
        (audit.invalid.len(), "invalid"),
        (audit.orphan.len(), "orphan"),
        (audit.parse_issues.len(), "malformed"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {what}"));
        }
    }
    Outcome::fail(
        format!("cognition index drift: {}", parts.join(", ")),
        findings,
    )
}
