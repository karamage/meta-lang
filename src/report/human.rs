//! Compact, colored terminal report.

use crate::engine::process::fmt_duration;
use crate::engine::{CheckReport, Report, Status};
use crate::report::{plural, RenderOptions};
use crate::style::{paint, Tone};

fn mark(status: Status, color: bool) -> String {
    match status {
        Status::Pass => paint("✓", Tone::Ok, color),
        Status::Fail => paint("✗", Tone::Error, color),
        Status::Warn => paint("!", Tone::Warn, color),
        Status::Skip => paint("-", Tone::Dim, color),
    }
}

fn ms(ms: u64) -> String {
    fmt_duration(std::time::Duration::from_millis(ms))
}

pub fn render(report: &Report, opts: &RenderOptions) -> String {
    let c = opts.color;
    let mut out = String::new();
    out.push_str(&format!(
        "{} {}  {}\n",
        paint("meta", Tone::Accent, c),
        paint(&report.gate, Tone::Strong, c),
        paint(
            &format!(
                "tier {} · base {} · {}",
                report.tier.name(),
                report.base,
                report.spec
            ),
            Tone::Dim,
            c
        ),
    ));
    if report.proof.has_formal_models() {
        out.push_str(&format!(
            "  {} {}\n",
            paint("⊢", Tone::Accent, c),
            paint(
                &format!("verified spec: {}", report.proof.summary_line()),
                Tone::Dim,
                c
            )
        ));
    }
    out.push('\n');

    for req in &report.requirements {
        let (id, title) = match (&req.id, &req.title) {
            (Some(id), Some(t)) => (id.clone(), t.clone()),
            (Some(id), None) => (id.clone(), String::new()),
            (None, Some(t)) => (String::new(), t.clone()),
            (None, None) => (String::new(), format!("requirement at line {}", req.line)),
        };
        let took: u64 = req.checks.iter().map(|c| c.duration_ms).sum();
        let name = match (id.is_empty(), title.is_empty()) {
            (false, false) => format!("{} {title}", paint(&id, Tone::Strong, c)),
            (false, true) => paint(&id, Tone::Strong, c),
            _ => title,
        };
        out.push_str(&format!(
            "  {} {name}  {}\n",
            mark(req.status, c),
            paint(&ms(took), Tone::Dim, c)
        ));
        for check in &req.checks {
            let show = opts.verbose || check.status != Status::Pass;
            if show {
                render_check(&mut out, check, opts);
            }
        }
    }

    if !report.expired_waivers.is_empty() {
        out.push_str(&format!(
            "\n  {}\n",
            paint(
                &format!("{} expired waiver(s):", report.expired_waivers.len()),
                Tone::Error,
                c
            )
        ));
        for w in &report.expired_waivers {
            out.push_str(&format!("    {} {w}\n", paint("✗", Tone::Error, c)));
        }
    }
    if !report.unused_waivers.is_empty() {
        out.push_str(&format!(
            "\n  {}\n",
            paint(
                &format!("{} unused waiver(s):", report.unused_waivers.len()),
                Tone::Warn,
                c
            )
        ));
        for w in &report.unused_waivers {
            out.push_str(&format!("    {} {w}\n", paint("!", Tone::Warn, c)));
        }
    }
    let k = &report.counts;
    out.push('\n');
    let mut parts = vec![paint(&format!("{} passed", k.pass), Tone::Ok, c)];
    if k.fail > 0 {
        parts.push(paint(&format!("{} failed", k.fail), Tone::Error, c));
    }
    if k.warn > 0 {
        parts.push(paint(
            &format!("{} warning{}", k.warn, plural(k.warn)),
            Tone::Warn,
            c,
        ));
    }
    if k.skip > 0 {
        parts.push(paint(&format!("{} skipped", k.skip), Tone::Dim, c));
    }
    out.push_str(&format!(
        "  {}  {}\n",
        parts.join(&paint(" · ", Tone::Dim, c)),
        paint(&ms(report.duration_ms), Tone::Dim, c)
    ));
    if report.passed {
        out.push_str(&format!("  {}\n", paint("GATE PASSED", Tone::Ok, c)));
    } else {
        out.push_str(&format!("  {}\n", paint("GATE FAILED", Tone::Error, c)));
        if report.ruler_failed() {
            out.push_str(&paint(
                "  note: protected gate files changed. If you are the human maintaining the gate, commit the change\n        (and `meta lock`), or pass --allow-ruler-changes while iterating on the spec.\n",
                Tone::Dim,
                c,
            ));
        }
    }
    out
}

fn render_check(out: &mut String, check: &CheckReport, opts: &RenderOptions) {
    let c = opts.color;
    let adv = if check.advisory {
        paint(" (advisory)", Tone::Dim, c)
    } else {
        String::new()
    };
    out.push_str(&format!(
        "      {} {}{adv}  {}\n",
        mark(check.status, c),
        check.label,
        paint(
            &format!("line {} · {}", check.line, ms(check.duration_ms)),
            Tone::Dim,
            c
        )
    ));
    let tone = match check.status {
        Status::Fail => Tone::Error,
        Status::Warn => Tone::Warn,
        _ => Tone::Dim,
    };
    out.push_str(&format!("        {}\n", paint(&check.summary, tone, c)));
    if check.status == Status::Pass || check.status == Status::Skip {
        return;
    }
    for f in &check.findings {
        let loc = match (&f.file, f.line, f.column) {
            (Some(file), Some(l), Some(col)) => format!("{file}:{l}:{col}"),
            (Some(file), Some(l), None) => format!("{file}:{l}"),
            (Some(file), None, _) => file.clone(),
            (None, ..) => String::new(),
        };
        if loc.is_empty() {
            out.push_str(&format!("        {}\n", f.message));
        } else {
            out.push_str(&format!(
                "        {}  {}\n",
                paint(&loc, Tone::Accent, c),
                f.message
            ));
        }
        if let Some(s) = &f.snippet {
            for line in s.lines() {
                out.push_str(&format!(
                    "          {}\n",
                    paint(&format!("│ {line}"), Tone::Dim, c)
                ));
            }
        }
    }
    for a in &check.adrs {
        let stmt = a.statement.as_deref().unwrap_or(&a.title);
        out.push_str(&format!(
            "        {} {}: {stmt}\n",
            paint("decision", Tone::Accent, c),
            paint(&a.id, Tone::Strong, c)
        ));
        if let Some(rat) = &a.rationale {
            out.push_str(&format!(
                "          {}\n",
                paint(&format!("rationale: {rat}"), Tone::Dim, c)
            ));
        }
        for r in &a.rejected {
            out.push_str(&format!(
                "          {}\n",
                paint(
                    &format!("rejected `{}`: {}", r.slug, r.reason),
                    Tone::Dim,
                    c
                )
            ));
        }
    }
    if check.omitted_findings > 0 {
        out.push_str(&format!(
            "        {}\n",
            paint(
                &format!("… and {} more", check.omitted_findings),
                Tone::Dim,
                c
            )
        ));
    }
    if let Some(o) = &check.output {
        out.push_str(&format!(
            "        {} {}  {}\n",
            paint("$", Tone::Dim, c),
            o.command,
            paint(&format!("({})", o.exit), Tone::Dim, c)
        ));
        for (name, text, omitted) in [
            ("stdout", &o.stdout, o.stdout_omitted_lines),
            ("stderr", &o.stderr, o.stderr_omitted_lines),
        ] {
            if text.trim().is_empty() {
                continue;
            }
            let more = if omitted > 0 {
                format!(" (last lines; {omitted} earlier omitted)")
            } else {
                String::new()
            };
            out.push_str(&format!(
                "        {}\n",
                paint(&format!("{name}{more}:"), Tone::Dim, c)
            ));
            for line in text.lines() {
                // Humans get a readable excerpt; `--format agent`/`json` keep the full line.
                let line = clip(line, 120);
                out.push_str(&format!(
                    "          {}\n",
                    paint(&format!("│ {line}"), Tone::Dim, c)
                ));
            }
        }
    }
    out.push_str(&format!(
        "        {} {}\n",
        paint("→", Tone::Accent, c),
        check.hint
    ));
}

/// Shorten `line` to at most `max` characters, saying how much was cut.
fn clip(line: &str, max: usize) -> String {
    let n = line.chars().count();
    if n <= max {
        return line.to_string();
    }
    let head: String = line.chars().take(max).collect();
    format!("{head}… ({} more chars)", n - max)
}
