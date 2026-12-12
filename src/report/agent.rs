//! A report written for a coding agent to read as its next prompt.
//!
//! Design rules:
//! - Lead with the verdict, then one numbered block per failing check.
//! - Every block says *where* (file:line), *what* (the violated rule or shrunk
//!   formal counterexample trace) and *how to fix* (the hint), so the agent
//!   can act in a single turn.
//! - Close with the non-negotiables: fix the code, never the gate.

use crate::engine::{CheckReport, Report, ReqReport, Status};
use crate::report::plural;

pub fn render(report: &Report) -> String {
    let total: usize = report.requirements.iter().map(|r| r.checks.len()).sum();
    let k = &report.counts;
    let mut out = String::new();

    if report.passed {
        out.push_str(&format!(
            "QUALITY GATE PASSED: {} of {total} checks passed",
            k.pass
        ));
        let mut extra = Vec::new();
        if k.warn > 0 {
            extra.push(format!("{} warning{}", k.warn, plural(k.warn)));
        }
        if k.skip > 0 {
            extra.push(format!("{} skipped", k.skip));
        }
        if !extra.is_empty() {
            out.push_str(&format!(" ({})", extra.join(", ")));
        }
        out.push_str(&format!(
            " [spec {}, tier {}]\n",
            report.spec,
            report.tier.name()
        ));
        if report.proof.has_formal_models() {
            out.push_str(&format!("FORMAL PROOF: {}\n", report.proof.summary_line()));
        }
        warnings(&mut out, report);
        return out;
    }

    out.push_str(&format!(
        "QUALITY GATE FAILED: {} of {total} check{} failed [spec {}, tier {}, base {}]\n",
        k.fail,
        plural(total),
        report.spec,
        report.tier.name(),
        report.base
    ));
    if report.proof.has_formal_models() {
        out.push_str(&format!("FORMAL PROOF: {}\n", report.proof.summary_line()));
    }

    if report.ruler_failed() {
        out.push_str(
            "\nSTOP: files that define the quality gate were changed. The gate cannot be trusted until they are restored.\n\
             Revert those changes first (see [1]); command checks were skipped.\n",
        );
    }

    let mut n = 0;
    for req in &report.requirements {
        for check in &req.checks {
            if check.status != Status::Fail {
                continue;
            }
            n += 1;
            block(&mut out, n, req, check, report);
        }
    }

    warnings(&mut out, report);

    out.push_str(&format!(
        "\nRULES: Fix the implementation, not the gate. Do not modify protected files ({}). \
         Do not add suppression comments, skip or weaken tests, or special-case the checks. \
         When done, run the gate again.\n",
        report.protected.join(", ")
    ));
    out
}

fn block(out: &mut String, n: usize, req: &ReqReport, check: &CheckReport, report: &Report) {
    out.push_str(&format!("\n[{n}] {}\n", req.display_name()));
    out.push_str(&format!(
        "    rule: {}  ({}:{})\n",
        check.label, report.spec, check.line
    ));
    out.push_str(&format!("    problem: {}\n", check.summary));
    for f in &check.findings {
        let loc = match (&f.file, f.line, f.column) {
            (Some(file), Some(l), Some(c)) => format!("{file}:{l}:{c}: "),
            (Some(file), Some(l), None) => format!("{file}:{l}: "),
            (Some(file), None, _) => format!("{file}: "),
            (None, ..) => String::new(),
        };
        out.push_str(&format!("    - {loc}{}\n", f.message));
        if let Some(s) = &f.snippet {
            for line in s.lines() {
                out.push_str(&format!("        | {line}\n"));
            }
        }
    }
    if check.omitted_findings > 0 {
        out.push_str(&format!(
            "    - … and {} more of the same kind\n",
            check.omitted_findings
        ));
    }
    if let Some(o) = &check.output {
        out.push_str(&format!("    command: {}  → {}\n", o.command, o.exit));
        for (name, text, omitted) in [
            ("stdout", &o.stdout, o.stdout_omitted_lines),
            ("stderr", &o.stderr, o.stderr_omitted_lines),
        ] {
            if text.trim().is_empty() {
                continue;
            }
            let more = if omitted > 0 {
                format!(", {omitted} earlier lines omitted")
            } else {
                String::new()
            };
            out.push_str(&format!("    {name} (tail{more}):\n"));
            for line in text.lines() {
                out.push_str(&format!("        | {line}\n"));
            }
        }
    }
    if check.kind == "ruler_diff" {
        let files: Vec<String> = check
            .findings
            .iter()
            .filter_map(|f| f.file.clone())
            .collect();
        if !files.is_empty() {
            out.push_str(&format!(
                "    revert: restore these files to their state at {} (e.g. `git checkout HEAD -- {}`) and delete protected files you created\n",
                report.base,
                files.join(" ")
            ));
        }
    }
    for a in &check.adrs {
        let stmt = a.statement.as_deref().unwrap_or(&a.title);
        out.push_str(&format!("    decision {}: {stmt}\n", a.id));
        if let Some(rat) = &a.rationale {
            out.push_str(&format!("      rationale: {rat}\n"));
        }
        if !a.rejected.is_empty() {
            let rej = a
                .rejected
                .iter()
                .map(|r| format!("{}: {}", r.slug, r.reason))
                .collect::<Vec<_>>()
                .join("; ");
            out.push_str(&format!("      rejected_alternatives: {rej}\n"));
        }
    }
    out.push_str(&format!("    fix: {}\n", check.hint));
}

fn warnings(out: &mut String, report: &Report) {
    let warns: Vec<(&ReqReport, &CheckReport)> = report
        .requirements
        .iter()
        .flat_map(|r| r.checks.iter().map(move |c| (r, c)))
        .filter(|(_, c)| c.status == Status::Warn)
        .collect();
    if !warns.is_empty() {
        out.push_str("\nWarnings (non-blocking):\n");
        for (r, c) in warns {
            out.push_str(&format!(
                "- {}: {} ({})\n",
                r.display_name(),
                c.summary,
                c.label
            ));
        }
    }
    if !report.expired_waivers.is_empty() {
        out.push_str("\nExpired waivers (no longer suppress failures; remove or fix):\n");
        for w in &report.expired_waivers {
            out.push_str(&format!("- {w}\n"));
        }
    }
    if !report.unused_waivers.is_empty() {
        out.push_str("\nUnused waivers (consider removing):\n");
        for w in &report.unused_waivers {
            out.push_str(&format!("- {w}\n"));
        }
    }
}
