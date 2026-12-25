//! `meta mutate`: does the spec notice when its behaviour is wrong?
//! `meta linearize`: is a recorded concurrent run one the spec allows?

use std::collections::BTreeSet;
use std::path::PathBuf;

use clap::Args;

use meta_lang::diag::{Source, Span};
use meta_lang::driver;
use meta_lang::engine::history;
use meta_lang::ir::Tier;
use meta_lang::report::{self, Format};
use meta_lang::style::{paint, plural, Tone};
use meta_lang::verify::linear::{self, Call, Linearized, Outcome};
use meta_lang::verify::mutate::{self, MutantReport, MutationReport, Verdict};
use meta_lang::verify::VerifyOverrides;

use crate::{fail, SpecArgs, EXIT_ERROR, EXIT_FAIL, EXIT_PASS};

#[derive(Args)]
pub struct MutateArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Only mutate this machine, decision table or function.
    #[arg(long, short)]
    pub target: Option<String>,
    /// Pass when at least this percentage of the planted bugs is caught.
    #[arg(long, default_value_t = 100.0, value_name = "PERCENT")]
    pub min_score: f64,
    /// Check at most N mutants, spread evenly over the spec.
    #[arg(long, default_value_t = 1000, value_name = "N")]
    pub max_mutants: usize,
    /// Show every mutant, not only the ones that were not caught.
    #[arg(long, short)]
    pub verbose: bool,
    /// Output format: human or json.
    #[arg(long, short, default_value = "human", value_parser = ["human", "json"])]
    pub format: String,
}

pub fn cmd_mutate(a: MutateArgs, color_out: bool, color_err: bool) -> u8 {
    if !(0.0..=100.0).contains(&a.min_score) {
        return fail("`--min-score` must be between 0 and 100", color_err);
    }
    if a.max_mutants == 0 {
        return fail("`--max-mutants` must be at least 1", color_err);
    }
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let compiled = loaded.compile();
    let errors = |diags: &[meta_lang::diag::Diagnostic]| {
        eprint!(
            "{}",
            report::render_diagnostics(diags, &loaded.src, Format::Human, color_err)
        );
        eprintln!(
            "{} fix the spec first: mutants are only meaningful once `meta verify` passes",
            paint("note:", Tone::Warn, color_err)
        );
        EXIT_ERROR
    };
    if compiled.has_errors() {
        return errors(&compiled.diagnostics);
    }
    let gate = compiled.gate.expect("compiled without errors");
    if let Some(t) = &a.target {
        let model = &gate.model;
        let known = model.fns.contains_key(t)
            || model.machines.iter().any(|(_, m)| m.name.name == *t)
            || model.decisions.iter().any(|(_, d)| d.name.name == *t);
        if !known {
            return fail(
                &format!("no machine, decision or function named `{t}` in the spec"),
                color_err,
            );
        }
    }
    let rep = match mutate::run(
        &gate.model,
        &mutate::Options {
            target: a.target.clone(),
            max_mutants: a.max_mutants,
            strict_reachability: gate.tier != Tier::Prototype,
            overrides: VerifyOverrides::default(),
        },
    ) {
        Ok(r) => r,
        Err(diags) => return errors(&diags),
    };
    // Nothing to catch is not a pass: a gate that tests nothing must say so.
    let passed = rep.score().is_some_and(|s| s + 1e-9 >= a.min_score);
    if a.format == "json" {
        println!("{}", mutation_json(&rep, &loaded.src, passed, a.min_score));
    } else {
        print!(
            "{}",
            render_mutation(&rep, &loaded.src, passed, &a, color_out)
        );
    }
    if passed {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

fn line_of(src: &Source, span: Span) -> usize {
    src.line_col(span.start).0
}

fn mutation_json(rep: &MutationReport, src: &Source, passed: bool, min_score: f64) -> String {
    let mut v = serde_json::to_value(rep).expect("report serializes");
    for (item, m) in v["mutants"]
        .as_array_mut()
        .expect("array")
        .iter_mut()
        .zip(&rep.mutants)
    {
        if !m.included {
            item["line"] = line_of(src, m.span).into();
        }
    }
    for (item, c) in v["idle_claims"]
        .as_array_mut()
        .expect("array")
        .iter_mut()
        .zip(&rep.idle_claims)
    {
        item["line"] = line_of(src, c.span).into();
    }
    v["schema"] = "meta-mutation/v1".into();
    v["spec"] = src.name.clone().into();
    v["passed"] = passed.into();
    v["score"] = rep.score().into();
    v["min_score"] = min_score.into();
    serde_json::to_string_pretty(&v).expect("report serializes")
}

fn location(src: &Source, m: &MutantReport) -> String {
    if m.included {
        format!("{} (included file)", m.target)
    } else {
        format!("{}:{}", src.name, line_of(src, m.span))
    }
}

fn render_mutation(
    rep: &MutationReport,
    src: &Source,
    passed: bool,
    a: &MutateArgs,
    color: bool,
) -> String {
    let mut out = String::new();
    for m in &rep.mutants {
        let (word, tone, detail) = match &m.verdict {
            Verdict::Survived { difference } => ("SURVIVED", Tone::Error, difference.clone()),
            Verdict::Undecided { reason } => ("UNDECIDED", Tone::Warn, reason.clone()),
            Verdict::Unneeded => (
                "UNNEEDED",
                Tone::Warn,
                "every property still holds: this assumption is stronger than the proof needs"
                    .into(),
            ),
            Verdict::Killed { code, by } if a.verbose => {
                ("caught", Tone::Ok, format!("{code}: {by}"))
            }
            Verdict::Equivalent if a.verbose => {
                ("equivalent", Tone::Dim, "same behaviour as the spec".into())
            }
            _ => continue,
        };
        out.push_str(&format!(
            "{} {} {}  {}\n  {} {}\n  {} {}\n    {detail}\n\n",
            paint(word, tone, color),
            paint(&m.target, Tone::Strong, color),
            m.place,
            paint(
                &format!("[{}] {}", m.operator, location(src, m)),
                Tone::Dim,
                color
            ),
            paint("-", Tone::Error, color),
            m.from,
            paint("+", Tone::Ok, color),
            m.to,
        ));
    }
    for c in &rep.idle_claims {
        out.push_str(&format!(
            "{} {} `{}` of {} caught none of these bugs, even on its own: redundant, or no planted bug gets as far as it ({}:{})\n",
            paint("idle", Tone::Warn, color),
            c.kind,
            c.name,
            c.machine,
            src.name,
            line_of(src, c.span)
        ));
    }
    if !rep.unclaimed.is_empty() {
        out.push_str(&format!(
            "{} no law or machine uses {}; not mutated\n",
            paint("unclaimed", Tone::Warn, color),
            rep.unclaimed.join(", ")
        ));
    }
    if !rep.idle_claims.is_empty() || !rep.unclaimed.is_empty() {
        out.push('\n');
    }
    let Some(score) = rep.score() else {
        out.push_str(&format!(
            "{} no behaviour to mutate, so nothing was tested\n",
            paint("FAIL", Tone::Error, color)
        ));
        return out;
    };
    let mut parts = vec![format!("{} caught", rep.killed)];
    if rep.survived > 0 {
        parts.push(format!("{} survived", rep.survived));
    }
    if rep.undecided > 0 {
        parts.push(format!("{} undecided", rep.undecided));
    }
    if rep.equivalent > 0 {
        parts.push(format!("{} equivalent (not counted)", rep.equivalent));
    }
    if rep.unneeded > 0 {
        parts.push(format!(
            "{} unneeded assumption{} (not counted)",
            rep.unneeded,
            plural(rep.unneeded)
        ));
    }
    // Never round an incomplete score up to 100.
    let shown = (score * 10.0).floor() / 10.0;
    out.push_str(&format!(
        "{} mutation score {shown}% · {} in {}ms\n",
        if passed {
            paint("PASS", Tone::Ok, color)
        } else {
            paint("FAIL", Tone::Error, color)
        },
        parts.join(" · "),
        rep.duration_ms
    ));
    if rep.checked() < rep.generated {
        out.push_str(&format!(
            "  checked {} of {} mutants (`--max-mutants`)\n",
            rep.checked(),
            rep.generated
        ));
    }
    if rep.survived > 0 {
        out.push_str(&format!(
            "  Each survivor is a wrong spec that `meta verify` accepts. Add an `invariant`, `transition`,\n  `law` or `scenario` that forbids the behaviour shown, or accept {} with `--min-score`.\n",
            if rep.survived == 1 { "it" } else { "them" }
        ));
    } else if passed && rep.undecided == 0 {
        out.push_str(&format!(
            "  Your claims catch every behaviour change among {} planted bug{}.\n",
            rep.killed,
            plural(rep.killed)
        ));
    }
    out
}

#[derive(Args)]
pub struct LinearizeArgs {
    /// Path to the spec.
    pub spec: PathBuf,
    /// Recorded history: one JSON object per call and line (`-` reads stdin).
    pub history: PathBuf,
    /// Machine that describes the system (required when the spec has several).
    #[arg(long, short)]
    pub machine: Option<String>,
    /// Give up, undecided, after this many search configurations.
    #[arg(long, default_value_t = 1_000_000, value_name = "N")]
    pub max_configs: usize,
    /// Output format: human or json.
    #[arg(long, short, default_value = "human", value_parser = ["human", "json"])]
    pub format: String,
}

pub fn cmd_linearize(a: LinearizeArgs, color_out: bool, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec, None) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    // Compiling verifies the spec: agreeing with a broken reference means nothing.
    let compiled = loaded.compile();
    if compiled.has_errors() {
        eprint!(
            "{}",
            report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                color_err
            )
        );
        return EXIT_ERROR;
    }
    let model = compiled.gate.expect("compiled without errors").model;
    let names: Vec<&str> = model
        .machines
        .iter()
        .map(|(_, m)| m.name.name.as_str())
        .collect();
    let mac = match (&a.machine, model.machines.as_slice()) {
        (None, []) => return fail("the spec has no `machine`", color_err),
        (None, [(_, only)]) => only,
        (None, _) => {
            let msg = format!(
                "the spec has several machines; pick one with `--machine`: {}",
                names.join(", ")
            );
            return fail(&msg, color_err);
        }
        (Some(want), all) => match all.iter().find(|(_, m)| m.name.name == *want) {
            Some((_, m)) => m,
            None => {
                return fail(
                    &format!("no `machine` named `{want}` in the spec"),
                    color_err,
                )
            }
        },
    };
    let shown = a.history.display();
    let text = if a.history.as_os_str() == "-" {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(&a.history)
    };
    let text = match text {
        Ok(t) => t,
        Err(e) => return fail(&format!("cannot read history `{shown}`: {e}"), color_err),
    };
    let calls = match history::parse(&text, mac, &model) {
        Ok(c) => c,
        Err(e) => return fail(&format!("history `{shown}`: {e}"), color_err),
    };
    let result = match linear::check(mac, &model, &calls, a.max_configs) {
        Ok(r) => r,
        Err(e) => return fail(&e, color_err),
    };
    if a.format == "json" {
        println!("{}", linear_json(&mac.name.name, &calls, &result));
    } else {
        print!(
            "{}",
            render_linear(&mac.name.name, &calls, &result, color_out)
        );
    }
    match result {
        Linearized::Yes { .. } => EXIT_PASS,
        Linearized::No { .. } => EXIT_FAIL,
        Linearized::Undecided { .. } => EXIT_ERROR,
    }
}

fn linear_json(machine: &str, calls: &[Call], result: &Linearized) -> String {
    let call = |i: usize| {
        serde_json::json!({
            "line": calls[i].line,
            "process": calls[i].process,
            "call": calls[i].describe(),
        })
    };
    let mut v = serde_json::json!({
        "schema": "meta-linearizability/v1",
        "machine": machine,
        "calls": calls.len(),
        "unknown_outcomes": calls.iter().filter(|c| c.outcome == Outcome::Unknown).count(),
    });
    match result {
        Linearized::Yes { order } => {
            v["linearizable"] = true.into();
            v["order"] = order
                .iter()
                .map(|(i, state)| {
                    let mut c = call(*i);
                    c["state"] = state.as_str().into();
                    c
                })
                .collect();
        }
        Linearized::No {
            culprit,
            prefix,
            reasons,
        } => {
            v["linearizable"] = false.into();
            v["culprit"] = call(*culprit);
            v["reasons"] = reasons.iter().map(String::as_str).collect();
            v["prefix"] = prefix.iter().map(|&i| call(i)).collect();
        }
        Linearized::Undecided { configs } => {
            v["linearizable"] = serde_json::Value::Null;
            v["configurations"] = (*configs).into();
        }
    }
    serde_json::to_string_pretty(&v).expect("report serializes")
}

const MAX_ORDER: usize = 12;
const MAX_ROWS: usize = 12;

fn render_linear(machine: &str, calls: &[Call], result: &Linearized, color: bool) -> String {
    let processes: BTreeSet<&str> = calls.iter().map(|c| c.process.as_str()).collect();
    let size = format!(
        "{} call{} by {} process{}",
        calls.len(),
        plural(calls.len()),
        processes.len(),
        if processes.len() == 1 { "" } else { "es" }
    );
    match result {
        Linearized::Yes { order } => {
            let mut out = format!(
                "{} {size} on `{machine}`: linearizable\n  one order that explains every result:\n",
                paint("PASS", Tone::Ok, color)
            );
            for (n, (i, state)) in order.iter().take(MAX_ORDER).enumerate() {
                out.push_str(&format!(
                    "  {:>3}. {}: {}  {}\n",
                    n + 1,
                    calls[*i].process,
                    calls[*i].describe(),
                    paint(state, Tone::Dim, color)
                ));
            }
            if order.len() > MAX_ORDER {
                out.push_str(&format!("       … {} more\n", order.len() - MAX_ORDER));
            }
            let never = calls.len() - order.len();
            if never > 0 {
                out.push_str(&format!(
                    "  {never} call{} with an unknown outcome never took effect in this order\n",
                    plural(never)
                ));
            }
            out
        }
        Linearized::Undecided { configs } => format!(
            "{} {size} on `{machine}`: no answer after {configs} configurations\n  raise `--max-configs`, or record shorter histories with fewer overlapping calls\n",
            paint("UNDECIDED", Tone::Warn, color)
        ),
        Linearized::No {
            culprit,
            prefix,
            reasons,
        } => {
            let c = &calls[*culprit];
            let mut out = format!(
                "{} {size} on `{machine}`: not linearizable\n  no order of the calls explains line {} (process {}):\n    {}\n\n",
                paint("FAIL", Tone::Error, color),
                c.line,
                c.process,
                paint(&c.describe(), Tone::Strong, color)
            );
            if reasons.is_empty() {
                out.push_str(
                    "  the calls that returned before it are only explained if it had a different result\n",
                );
            } else {
                out.push_str("  with every other returned call explained:\n");
                for r in reasons {
                    out.push_str(&format!("    {r}\n"));
                }
            }
            out.push('\n');
            out.push_str(&timeline(calls, prefix, *culprit, color));
            out
        }
    }
}

/// One row per call, its bar spanning the start and return in event order.
fn timeline(calls: &[Call], prefix: &[usize], culprit: usize, color: bool) -> String {
    let cut = calls[culprit].end;
    // The latest calls matter most; the culprit always stays.
    let skipped = prefix.len().saturating_sub(MAX_ROWS);
    let mut rows: Vec<usize> = prefix[skipped..].to_vec();
    if !rows.contains(&culprit) {
        rows[0] = culprit;
    }
    let ends = |i: usize| calls[i].end.min(cut);
    let times: Vec<u64> = rows
        .iter()
        .flat_map(|&i| [calls[i].start, ends(i)])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let at = |t: u64| 2 * times.binary_search(&t).expect("collected above");
    let who = rows.iter().map(|&i| calls[i].process.chars().count()).max();
    let who = who.unwrap_or(0);
    let what = rows.iter().map(|&i| calls[i].describe().chars().count());
    let what = what.max().unwrap_or(0);
    let mut out = String::new();
    if skipped > 0 {
        out.push_str(&format!("  … {skipped} earlier call{}\n", plural(skipped)));
    }
    for i in rows {
        let c = &calls[i];
        let (from, to) = (at(c.start), at(ends(i)));
        let mut bar: String = " ".repeat(from);
        if from == to {
            bar.push('│');
        } else {
            bar.push('├');
            bar.push_str(&"─".repeat(to - from - 1));
            bar.push(if c.end > cut { '╌' } else { '┤' });
        }
        let row = format!(
            "  {:<who$}  {:<what$}  {bar}{}",
            c.process,
            c.describe(),
            if i == culprit { "  ◀" } else { "" }
        );
        let tone = (i == culprit).then_some(Tone::Error);
        out.push_str(&tone.map_or(row.clone(), |t| paint(&row, t, color)));
        out.push('\n');
    }
    out
}
