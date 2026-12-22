//! Executes a compiled [`Gate`] against a working tree and produces a
//! [`Report`]. Checks run in three phases:
//!
//! 1. **Ruler**: protected files and `meta.lock` integrity. If the ruler has
//!    been tampered with, nothing else can be trusted, so command checks are
//!    skipped.
//! 2. **Static**: file and diff checks, in parallel. Milliseconds.
//! 3. **Exec**: `run`, `cases` and `forall`, sequentially in spec order.
//!
//! Results are always reported in spec order, so output is deterministic.

pub mod arch;
pub mod cognition;
mod cognition_check;
pub mod conform;
pub mod fs;
pub mod git;
pub mod imports;
pub mod json_check;
pub mod log_validate;
pub mod process;
pub mod prop;
pub mod resolve;
pub mod symbols;
pub mod workspace;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rayon::prelude::*;
use regex::Regex;
use serde::Serialize;

use crate::ir::*;
use crate::lock::{self, LOCK_FILE};
use process::{fmt_duration, strip_ansi, Invocation};
use workspace::{line_starts, position, shorten, snippet, Workspace};

const MAX_FINDINGS: usize = 50;
const TAIL_LINES: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Fail,
    Warn,
    Skip,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

impl Finding {
    pub(super) fn msg(message: impl Into<String>) -> Self {
        Finding {
            file: None,
            line: None,
            column: None,
            message: message.into(),
            snippet: None,
        }
    }

    pub(super) fn at(
        file: &str,
        line: Option<usize>,
        column: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Finding {
            file: Some(file.to_string()),
            line,
            column,
            message: message.into(),
            snippet: None,
        }
    }

    pub(super) fn snippet(mut self, s: String) -> Self {
        self.snippet = Some(s);
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandOutput {
    pub command: String,
    pub exit: String,
    pub stdout: String,
    pub stderr: String,
    pub stdout_omitted_lines: usize,
    pub stderr_omitted_lines: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct GoverningAdr {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<RejectedAlternative>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    pub kind: &'static str,
    pub label: String,
    pub line: usize,
    pub status: Status,
    pub advisory: bool,
    pub summary: String,
    pub hint: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adrs: Vec<GoverningAdr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waived_by: Option<String>,
    pub findings: Vec<Finding>,
    pub omitted_findings: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<CommandOutput>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReqReport {
    pub id: Option<String>,
    pub title: Option<String>,
    pub line: usize,
    pub synthetic: bool,
    pub status: Status,
    pub checks: Vec<CheckReport>,
}

impl ReqReport {
    pub fn display_name(&self) -> String {
        match (&self.id, &self.title) {
            (Some(id), Some(t)) => format!("{id} {t}"),
            (Some(id), None) => id.clone(),
            (None, Some(t)) => t.clone(),
            (None, None) => format!("requirement at line {}", self.line),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Counts {
    pub pass: usize,
    pub fail: usize,
    pub warn: usize,
    pub skip: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema: u32,
    pub spec: String,
    pub gate: String,
    pub tier: Tier,
    pub base: String,
    /// Paths and globs the implementing agent must not change.
    pub protected: Vec<String>,
    pub passed: bool,
    pub counts: Counts,
    pub duration_ms: u64,
    pub proof: crate::verify::ProofCertificate,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unused_waivers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expired_waivers: Vec<String>,
    pub requirements: Vec<ReqReport>,
}

impl Report {
    pub fn ruler_failed(&self) -> bool {
        self.requirements
            .iter()
            .any(|r| r.id.as_deref() == Some("RULER") && r.synthetic && r.status == Status::Fail)
    }
}

pub struct Options {
    pub root: PathBuf,
    /// Path of the spec relative to `root`.
    pub spec_rel: String,
    /// Overrides the spec's `base`.
    pub base: Option<String>,
    /// Only run requirements with these ids (the ruler always runs).
    pub only: Vec<String>,
    pub fail_fast: bool,
    /// Downgrade ruler failures to warnings, for humans editing the gate.
    pub allow_ruler_changes: bool,
    /// Fail the gate when any warning or unused/expired waiver is present.
    pub strict: bool,
    /// Filter out static findings already present on `base`, reporting only newly introduced failures.
    pub only_new: bool,
    /// Skip `is_exec()` checks (commands, property/conformance runners) for instant inner-loop checks.
    pub skip_exec: bool,
    /// Optional explicit path to save a shrunk `bind json` conformance failure log.
    pub save_failure: Option<PathBuf>,
}

#[derive(Clone)]
pub(super) struct Outcome {
    status: Status,
    summary: String,
    findings: Vec<Finding>,
    output: Option<CommandOutput>,
}

impl Outcome {
    pub(super) fn pass(summary: impl Into<String>) -> Self {
        Outcome {
            status: Status::Pass,
            summary: summary.into(),
            findings: Vec::new(),
            output: None,
        }
    }

    pub(super) fn fail(summary: impl Into<String>, findings: Vec<Finding>) -> Self {
        Outcome {
            status: Status::Fail,
            summary: summary.into(),
            findings,
            output: None,
        }
    }

    pub(super) fn warn(summary: impl Into<String>) -> Self {
        Outcome {
            status: Status::Warn,
            summary: summary.into(),
            findings: Vec::new(),
            output: None,
        }
    }

    pub(super) fn skip(summary: impl Into<String>) -> Self {
        Outcome {
            status: Status::Skip,
            summary: summary.into(),
            findings: Vec::new(),
            output: None,
        }
    }

    pub(super) fn with_output(mut self, output: CommandOutput) -> Self {
        self.output = Some(output);
        self
    }
}

struct Ctx<'a> {
    gate: &'a Gate,
    ws: &'a Workspace,
    opts: &'a Options,
    locked: Option<lock::Entries>,
    json: json_check::Documents<'a>,
}

pub fn run(gate: &Gate, opts: &Options) -> Report {
    let base = opts
        .base
        .clone()
        .or_else(|| gate.base.clone())
        .unwrap_or_else(|| "HEAD".into());
    let ws = Workspace::scan(&opts.root, &base);
    run_with_workspace(gate, &ws, opts)
}

pub fn run_with_workspace(gate: &Gate, ws: &Workspace, opts: &Options) -> Report {
    let started = Instant::now();
    let base = opts
        .base
        .clone()
        .or_else(|| gate.base.clone())
        .unwrap_or_else(|| "HEAD".into());
    let locked = std::fs::read_to_string(ws.abs(LOCK_FILE))
        .ok()
        .and_then(|t| lock::parse(&t).ok());
    let cx = Ctx {
        gate,
        ws,
        opts,
        locked,
        json: json_check::Documents::new(gate, &ws.root),
    };

    let selected: Vec<&Requirement> = gate
        .requirements
        .iter()
        .filter(|r| {
            opts.only.is_empty()
                || (r.synthetic && r.id.as_deref() == Some("RULER"))
                || r.id.as_ref().is_some_and(|id| opts.only.contains(id))
        })
        .collect();

    let mut slots: Vec<Vec<Option<CheckReport>>> = selected
        .iter()
        .map(|r| vec![None; r.checks.len()])
        .collect();
    let mut failed = false;

    // Phase 1: ruler.
    let mut ruler_failed = false;
    for (ri, req) in selected.iter().enumerate() {
        for (ci, check) in req.checks.iter().enumerate() {
            if check.is_ruler() {
                let rep = cx.execute(check);
                if rep.status == Status::Fail {
                    ruler_failed = true;
                    failed = true;
                }
                slots[ri][ci] = Some(rep);
            }
        }
    }

    // Phase 2: static checks in parallel.
    let statics: Vec<(usize, usize, &Check)> = selected
        .iter()
        .enumerate()
        .flat_map(|(ri, r)| r.checks.iter().enumerate().map(move |(ci, c)| (ri, ci, c)))
        .filter(|(_, _, c)| !c.is_ruler() && !c.is_exec())
        .collect();
    if opts.fail_fast && failed {
        for (ri, ci, c) in &statics {
            slots[*ri][*ci] = Some(cx.skipped(c, "skipped: --fail-fast after an earlier failure"));
        }
    } else {
        let done: Vec<(usize, usize, CheckReport)> = statics
            .par_iter()
            .map(|(ri, ci, c)| (*ri, *ci, cx.execute(c)))
            .collect();
        for (ri, ci, rep) in done {
            failed |= rep.status == Status::Fail;
            slots[ri][ci] = Some(rep);
        }
    }

    // Phase 3: commands, in order.
    for (ri, req) in selected.iter().enumerate() {
        for (ci, check) in req.checks.iter().enumerate() {
            if !check.is_exec() {
                continue;
            }
            let rep = if opts.skip_exec {
                cx.skipped(check, "skipped: static-only mode")
            } else if ruler_failed && !opts.allow_ruler_changes {
                cx.skipped(check, "skipped: the gate's integrity check (RULER) failed, so results could not be trusted")
            } else if opts.fail_fast && failed {
                cx.skipped(check, "skipped: --fail-fast after an earlier failure")
            } else {
                cx.execute(check)
            };
            failed |= rep.status == Status::Fail;
            slots[ri][ci] = Some(rep);
        }
    }

    let today = arch::today_iso();
    let mut used_waivers = vec![false; gate.waivers.len()];
    let mut expired_waivers: Vec<String> = Vec::new();
    for w in &gate.waivers {
        if let Some(exp) = &w.expires {
            if exp.as_str() < today.as_str() {
                expired_waivers.push(format!(
                    "waive {:?} (line {}): expired on {exp} ({})",
                    w.target, w.line, w.reason
                ));
            }
        }
    }

    let baseline_keys = if opts.only_new {
        arch::compute_base_finding_keys(gate, &opts.root, &base, &opts.spec_rel)
    } else {
        None
    };

    let mut counts = Counts::default();
    let requirements: Vec<ReqReport> = selected
        .iter()
        .zip(slots)
        .map(|(req, checks)| {
            let mut checks: Vec<CheckReport> = checks
                .into_iter()
                .map(|c| c.expect("every check ran"))
                .collect();
            for (ci, c) in checks.iter_mut().enumerate() {
                if c.status == Status::Fail && !req.checks[ci].is_ruler() {
                    if let Some((wi, w, is_expired)) =
                        match_waiver(&gate.waivers, req.id.as_deref(), &req.checks[ci], c, &today)
                    {
                        if is_expired {
                            let exp = w.expires.as_deref().unwrap_or("");
                            c.summary = format!(
                                "{} (waiver expired on {exp}; remove waiver or fix violation)",
                                c.summary
                            );
                        } else {
                            used_waivers[wi] = true;
                            c.status = Status::Warn;
                            c.waived_by = Some(w.reason.clone());
                            c.summary = format!("{} (waived: {})", c.summary, w.reason);
                        }
                    }
                }
                if let Some(base_set) = &baseline_keys {
                    if c.status == Status::Fail && !req.checks[ci].is_ruler() && !c.findings.is_empty() {
                        let req_key = req.id.as_deref().unwrap_or("");
                        let before = c.findings.len();
                        c.findings.retain(|f| {
                            !base_set.contains(&arch::finding_fingerprint(req_key, c.kind, f))
                        });
                        if c.findings.is_empty() && before > 0 {
                            c.status = Status::Pass;
                            c.summary = format!(
                                "no new violations ({before} pre-existing on {base})"
                            );
                        } else if c.findings.len() < before {
                            let pre = before - c.findings.len();
                            c.summary = format!(
                                "{} new violation(s) ({pre} pre-existing on {base} hidden by --only-new)",
                                c.findings.len()
                            );
                        }
                    }
                }
            }
            for c in &checks {
                match c.status {
                    Status::Pass => counts.pass += 1,
                    Status::Fail => counts.fail += 1,
                    Status::Warn => counts.warn += 1,
                    Status::Skip => counts.skip += 1,
                }
            }
            ReqReport {
                id: req.id.clone(),
                title: req.title.clone(),
                line: req.line,
                synthetic: req.synthetic,
                status: req_status(&checks),
                checks,
            }
        })
        .collect();

    let unused_waivers: Vec<String> = gate
        .waivers
        .iter()
        .enumerate()
        .filter(|(i, w)| {
            !used_waivers[*i] && !w.expires.as_deref().is_some_and(|exp| exp < today.as_str())
        })
        .map(|(_, w)| format!("waive {:?} (line {}): {}", w.target, w.line, w.reason))
        .collect();

    let base_desc = match ws.git() {
        Ok(state) => state.base_desc.clone(),
        Err(_) => base,
    };
    let passed =
        counts.fail == 0 && (!opts.strict || (counts.warn == 0 && expired_waivers.is_empty()));
    Report {
        schema: 1,
        spec: opts.spec_rel.clone(),
        gate: gate.name.clone(),
        tier: gate.tier,
        base: base_desc,
        protected: {
            let mut p = vec![opts.spec_rel.clone(), LOCK_FILE.to_string()];
            p.extend(gate.protect.include.iter().cloned());
            p
        },
        passed,
        counts,
        duration_ms: started.elapsed().as_millis() as u64,
        proof: gate.proof.clone(),
        unused_waivers,
        expired_waivers,
        requirements,
    }
}

fn match_waiver<'a>(
    waivers: &'a [Waiver],
    req_id: Option<&str>,
    check: &Check,
    rep: &CheckReport,
    today: &str,
) -> Option<(usize, &'a Waiver, bool)> {
    let comp_id = match &check.kind {
        CheckKind::ComponentForbid { component, .. }
        | CheckKind::ComponentVisibility { component, .. }
        | CheckKind::LockVerifier { component, .. } => Some(component.as_str()),
        _ => None,
    };
    let mut expired_match: Option<(usize, &'a Waiver)> = None;
    for (idx, w) in waivers.iter().enumerate() {
        let target_matches = req_id == Some(w.target.as_str())
            || comp_id == Some(w.target.as_str())
            || check.kind.name() == w.target;
        if !target_matches {
            continue;
        }
        if let Some(scope) = &w.scope {
            if rep.findings.is_empty() {
                continue;
            }
            let all_in_scope = rep
                .findings
                .iter()
                .all(|f| f.file.as_deref().is_some_and(|p| scope.matches(p)));
            if !all_in_scope {
                continue;
            }
        }
        if w.expires.as_deref().is_some_and(|exp| exp < today) {
            if expired_match.is_none() {
                expired_match = Some((idx, w));
            }
            continue;
        }
        return Some((idx, w, false));
    }
    expired_match.map(|(idx, w)| (idx, w, true))
}

/// A requirement passes only if something it asks of the code ran. Compile-time
/// proofs alone do not make it pass when its runtime checks were skipped.
fn req_status(checks: &[CheckReport]) -> Status {
    let runtime = || checks.iter().filter(|c| c.kind != "formal_proof");
    if runtime().next().is_none() {
        return aggregate(checks.iter().map(|c| c.status));
    }
    let status = aggregate(runtime().map(|c| c.status));
    if checks.iter().any(|c| c.status == Status::Fail) {
        Status::Fail
    } else {
        status
    }
}

fn aggregate(statuses: impl Iterator<Item = Status>) -> Status {
    let mut any_pass = false;
    let mut any_warn = false;
    for s in statuses {
        match s {
            Status::Fail => return Status::Fail,
            Status::Warn => any_warn = true,
            Status::Pass => any_pass = true,
            Status::Skip => {}
        }
    }
    if any_warn {
        Status::Warn
    } else if any_pass {
        Status::Pass
    } else {
        Status::Skip
    }
}

impl<'a> Ctx<'a> {
    fn skipped(&self, check: &Check, why: &str) -> CheckReport {
        self.report(check, Outcome::skip(why), Duration::ZERO)
    }

    fn report(&self, check: &Check, mut o: Outcome, took: Duration) -> CheckReport {
        if check.advisory && o.status == Status::Fail {
            o.status = Status::Warn;
            o.summary = format!("{} (advisory)", o.summary);
        }
        let omitted = o.findings.len().saturating_sub(MAX_FINDINGS);
        o.findings.truncate(MAX_FINDINGS);
        let adrs: Vec<GoverningAdr> = self
            .gate
            .governing_adrs(&check.adrs, None)
            .into_iter()
            .map(|a| GoverningAdr {
                id: a.id.clone(),
                title: a.title.clone(),
                statement: a.statement.clone(),
                rationale: a.rationale.clone(),
                rejected: a.rejected.clone(),
            })
            .collect();
        let mut hint = check.effective_hint();
        let rejected_slugs: Vec<&str> = adrs
            .iter()
            .flat_map(|a| a.rejected.iter().map(|r| r.slug.as_str()))
            .collect();
        if !rejected_slugs.is_empty() {
            hint.push_str(&format!(
                " Do not re-propose already-rejected alternatives: {}.",
                rejected_slugs.join(", ")
            ));
        }
        CheckReport {
            kind: check.kind.name(),
            label: check.label.clone(),
            line: check.line,
            status: o.status,
            advisory: check.advisory,
            summary: o.summary,
            hint,
            adrs,
            waived_by: None,
            findings: o.findings,
            omitted_findings: omitted,
            output: o.output,
            duration_ms: took.as_millis() as u64,
        }
    }

    fn execute(&self, check: &Check) -> CheckReport {
        let start = Instant::now();
        let outcome = match &check.kind {
            CheckKind::FileExists(p) => self.file_exists(p),
            CheckKind::FileAbsent(p) => self.file_absent(p),
            CheckKind::Contains { files, pattern } => self.contains(files, pattern),
            CheckKind::NotContains { files, pattern } => self.not_contains(files, pattern),
            CheckKind::MaxLines { files, max } => self.max_lines(files, *max),
            CheckKind::NoImport { files, targets } => self.no_import(files, targets),
            CheckKind::AcyclicImports { files } => {
                arch::check_acyclic_imports(self.ws, self.gate.tier, files)
            }
            CheckKind::Indexed { files, index } => {
                cognition_check::check_indexed(self.ws, self.gate.tier, files, index)
            }
            CheckKind::Layers { layers } => arch::check_layers(self.ws, self.gate.tier, layers),
            CheckKind::ComponentForbid {
                component,
                files,
                target,
                target_files,
                target_packages,
                reason,
            } => arch::check_component_forbid(
                self.ws,
                self.gate.tier,
                &arch::ForbidCheck {
                    component,
                    files,
                    target,
                    target_files,
                    target_packages,
                    reason: reason.as_deref(),
                },
            ),
            CheckKind::ComponentVisibility {
                component,
                parent,
                allowed_files,
                target_files,
            } => arch::check_component_visibility(
                self.ws,
                component,
                parent,
                allowed_files,
                target_files,
            ),
            CheckKind::LockSymbol { symbol, file } => {
                arch::check_lock_symbol(self.ws, symbol, file.as_deref(), self.locked.as_ref())
            }
            CheckKind::LockLabel { tag } => {
                arch::check_lock_label(self.ws, tag, self.locked.as_ref())
            }
            CheckKind::LockVerifier { component, path } => {
                arch::check_lock_verifier(self.ws, component, path, self.locked.as_ref())
            }
            CheckKind::JsonContract(plan) => {
                json_check::check_contract(&self.json, &self.opts.spec_rel, plan, &self.gate.model)
            }
            CheckKind::Json { path, rules } => {
                json_check::check_json(&self.json, &self.opts.spec_rel, path, rules)
            }
            CheckKind::AddedLines { files, pattern } => self.added_lines(files, pattern),
            CheckKind::Each { template, requires } => self.each(template, requires),
            CheckKind::Trace { id, files } => self.trace(id, files),
            CheckKind::FormalProof { summary, .. } => Outcome::pass(summary.clone()),
            CheckKind::DecisionConform(plan) => conform::check_decision_conform(
                &self.ws.root,
                &self.opts.spec_rel,
                plan,
                &self.gate.model,
            ),
            CheckKind::MachineConform(plan) => conform::check_machine_conform(
                &self.ws.root,
                &self.opts.spec_rel,
                check.line,
                plan,
                &self.gate.model,
                self.opts.save_failure.as_deref(),
            ),
            CheckKind::Run(plan) => self.run_check(plan),
            CheckKind::Cases(plan) => self.cases(plan),
            CheckKind::Forall(plan) => self.forall(plan),
            CheckKind::RulerDiff => self.ruler_diff(),
            CheckKind::RulerLock => self.ruler_lock(),
        };
        self.report(check, outcome, start.elapsed())
    }

    fn select(&self, set: &FileSet) -> Vec<&'a str> {
        self.ws
            .files
            .iter()
            .filter(|f| set.matches(f))
            .map(String::as_str)
            .collect()
    }

    /// A selection that matched nothing proves nothing. In critical gates
    /// that is a failure; elsewhere a warning.
    fn vacuous(&self, set: &FileSet) -> Outcome {
        let msg = format!("no files match {}", set.display());
        if self.gate.tier == Tier::Critical {
            Outcome::fail(
                format!("{msg}: a check that inspects nothing cannot pass in a critical gate"),
                vec![Finding::msg(
                    "fix the glob, or remove the check if the files are gone for good",
                )],
            )
        } else {
            Outcome::warn(format!("{msg}; the check is vacuous"))
        }
    }

    // ---- static checks ----------------------------------------------------

    fn file_exists(&self, p: &str) -> Outcome {
        if self.ws.abs(p).exists() {
            Outcome::pass(format!("{p} exists"))
        } else {
            Outcome::fail(
                format!("{p} does not exist"),
                vec![Finding::at(p, None, None, "file is missing")],
            )
        }
    }

    fn file_absent(&self, p: &str) -> Outcome {
        if self.ws.abs(p).exists() {
            Outcome::fail(
                format!("{p} must not exist"),
                vec![Finding::at(p, None, None, "file must not exist")],
            )
        } else {
            Outcome::pass(format!("{p} is absent"))
        }
    }

    fn contains(&self, set: &FileSet, pattern: &Pattern) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let mut findings = Vec::new();
        for f in &files {
            if let Some(text) = self.ws.read_text(f) {
                if !pattern.regex.is_match(&text) {
                    findings.push(Finding::at(
                        f,
                        None,
                        None,
                        format!("does not contain {}", pattern.source),
                    ));
                }
            }
        }
        if findings.is_empty() {
            Outcome::pass(format!(
                "all {} contain {}",
                count(files.len(), "file"),
                pattern.source
            ))
        } else {
            Outcome::fail(
                format!(
                    "{} of {} do not contain {}",
                    findings.len(),
                    count(files.len(), "file"),
                    pattern.source
                ),
                findings,
            )
        }
    }

    fn not_contains(&self, set: &FileSet, pattern: &Pattern) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let mut findings = Vec::new();
        let mut hit_files = 0;
        for f in &files {
            let Some(text) = self.ws.read_text(f) else {
                continue;
            };
            let mut starts: Option<Vec<usize>> = None;
            let mut hit = false;
            for m in pattern.regex.find_iter(&text) {
                hit = true;
                let starts = starts.get_or_insert_with(|| line_starts(&text));
                let (line, col) = position(&text, starts, m.start());
                findings.push(
                    Finding::at(
                        f,
                        Some(line),
                        Some(col),
                        format!("matches {}", pattern.source),
                    )
                    .snippet(snippet(&text, starts, line)),
                );
            }
            hit_files += usize::from(hit);
        }
        if findings.is_empty() {
            Outcome::pass(format!("no matches in {}", count(files.len(), "file")))
        } else {
            Outcome::fail(
                format!(
                    "{} in {}",
                    count(findings.len(), "forbidden match"),
                    count(hit_files, "file")
                ),
                findings,
            )
        }
    }

    fn max_lines(&self, set: &FileSet, max: usize) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let mut findings = Vec::new();
        for f in &files {
            if let Some(text) = self.ws.read_text(f) {
                let n = text.lines().count();
                if n > max {
                    findings.push(Finding::at(
                        f,
                        None,
                        None,
                        format!("has {n} lines (limit {max})"),
                    ));
                }
            }
        }
        if findings.is_empty() {
            Outcome::pass(format!(
                "all {} are within {max} lines",
                count(files.len(), "file")
            ))
        } else {
            Outcome::fail(
                format!("{} over {max} lines", count(findings.len(), "file")),
                findings,
            )
        }
    }

    fn no_import(&self, set: &FileSet, targets: &[ImportTarget]) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let mut findings = Vec::new();
        let mut unresolved = Vec::new();
        for f in &files {
            let Some(text) = self.ws.read_text(f) else {
                continue;
            };
            let imports = self.ws.imports(f, &text);
            if imports.is_empty() {
                continue;
            }
            let starts = line_starts(&text);
            for imp in imports {
                let mut hit = false;
                for t in targets {
                    if imp.candidates.iter().any(|c| t.set.is_match(c)) {
                        let resolved = imp
                            .candidates
                            .first()
                            .filter(|c| **c != imp.raw)
                            .map(|c| format!(" (resolves to {c})"))
                            .unwrap_or_default();
                        findings.push(
                            Finding::at(
                                f,
                                Some(imp.line),
                                None,
                                format!("imports \"{}\"{resolved}, crossing the forbidden boundary \"{}\"", imp.raw, t.pattern),
                            )
                            .snippet(snippet(&text, &starts, imp.line)),
                        );
                        hit = true;
                        break;
                    }
                }
                if imp.unresolved && !hit {
                    unresolved.push(arch::unresolved_finding(f, &imp));
                }
            }
        }
        let outcome = if findings.is_empty() {
            Outcome::pass(format!(
                "no forbidden imports in {}",
                count(files.len(), "file")
            ))
        } else {
            Outcome::fail(count(findings.len(), "forbidden import"), findings)
        };
        arch::with_unresolved(outcome, unresolved)
    }

    fn added_lines(&self, set: &FileSet, pattern: &Pattern) -> Outcome {
        let state = match self.ws.git() {
            Ok(s) => s,
            Err(e) => {
                return if self.gate.tier == Tier::Critical {
                    Outcome::fail(
                        format!("cannot inspect added lines: {e}"),
                        vec![Finding::msg(e.clone())],
                    )
                } else {
                    Outcome::skip(format!("skipped: {e}"))
                }
            }
        };
        let mut findings = Vec::new();
        let mut files = 0;
        for (file, lines) in &state.added {
            if !set.matches(file) {
                continue;
            }
            files += 1;
            for (line, text) in lines {
                if let Some(m) = pattern.regex.find(text) {
                    let col = text[..m.start()].chars().count() + 1;
                    findings.push(
                        Finding::at(
                            file,
                            Some(*line),
                            Some(col),
                            format!("added line matches {}", pattern.source),
                        )
                        .snippet(shorten(text.trim(), 160)),
                    );
                }
            }
        }
        if findings.is_empty() {
            Outcome::pass(format!(
                "no forbidden additions in {} (vs {})",
                count(files, "changed file"),
                state.base_desc
            ))
        } else {
            Outcome::fail(
                format!(
                    "{} added (vs {})",
                    count(findings.len(), "forbidden line"),
                    state.base_desc
                ),
                findings,
            )
        }
    }

    fn each(&self, template: &Template, requires: &[Template]) -> Outcome {
        let names: Vec<&str> = template.regex.capture_names().flatten().collect();
        let mut matched = 0;
        let mut findings = Vec::new();
        for f in &self.ws.files {
            let Some(caps) = template.regex.captures(f) else {
                continue;
            };
            matched += 1;
            let values: Vec<(String, String)> = names
                .iter()
                .filter_map(|n| {
                    caps.name(n)
                        .map(|m| (n.to_string(), m.as_str().to_string()))
                })
                .collect();
            for r in requires {
                let need = r.expand(&values);
                if !self.ws.abs(&need).exists() {
                    findings.push(Finding::at(
                        f,
                        None,
                        None,
                        format!("missing counterpart `{need}`"),
                    ));
                }
            }
        }
        if matched == 0 {
            let msg = format!("no files match \"{}\"", template.source);
            return if self.gate.tier == Tier::Critical {
                Outcome::fail(
                    format!("{msg}: vacuous in a critical gate"),
                    vec![Finding::msg(msg.clone())],
                )
            } else {
                Outcome::warn(format!("{msg}; the check is vacuous"))
            };
        }
        if findings.is_empty() {
            Outcome::pass(format!(
                "all {} have their counterparts",
                count(matched, "matching file")
            ))
        } else {
            Outcome::fail(
                format!("{} missing", count(findings.len(), "counterpart")),
                findings,
            )
        }
    }

    fn trace(&self, id: &str, set: &FileSet) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return Outcome::fail(
                format!(
                    "no files match {}, so nothing can reference {id}",
                    set.display()
                ),
                vec![Finding::msg(format!(
                    "write a test under {} that mentions {id}",
                    set.display()
                ))],
            );
        }
        let re = Regex::new(&format!(
            r"(?:^|[^A-Za-z0-9_-]){}(?:$|[^A-Za-z0-9_-])",
            regex::escape(id)
        ))
        .expect("escaped id is a valid regex");
        for f in &files {
            if let Some(text) = self.ws.read_text(f) {
                if let Some(m) = re.find(&text) {
                    let starts = line_starts(&text);
                    let (line, _) = position(&text, &starts, m.start());
                    return Outcome::pass(format!("referenced in {f}:{line}"));
                }
            }
        }
        Outcome::fail(
            format!("no file in {} mentions {id}", set.display()),
            vec![Finding::msg(format!(
                "searched {} for `{id}`",
                count(files.len(), "file")
            ))],
        )
    }

    fn is_protected(&self, path: &str) -> bool {
        path == self.opts.spec_rel || path == LOCK_FILE || self.gate.protect.matches(path)
    }

    fn ruler_diff(&self) -> Outcome {
        let state = match self.ws.git() {
            Ok(s) => s,
            Err(e) => {
                return Outcome::skip(format!(
                    "skipped: {e}; protected files are only checked against meta.lock"
                ))
            }
        };
        let findings: Vec<Finding> = state
            .changed
            .iter()
            .filter(|(p, _)| self.is_protected(p))
            .map(|(p, kind)| {
                Finding::at(p, None, None, format!("protected file was {}", kind.verb()))
            })
            .collect();
        if findings.is_empty() {
            return Outcome::pass(format!(
                "no protected file changed (vs {})",
                state.base_desc
            ));
        }
        let summary = format!(
            "{} changed (vs {})",
            count(findings.len(), "protected file"),
            state.base_desc
        );
        if self.opts.allow_ruler_changes {
            let mut o = Outcome::warn(format!("{summary}; allowed by --allow-ruler-changes"));
            o.findings = findings;
            o
        } else {
            Outcome::fail(summary, findings)
        }
    }

    fn ruler_lock(&self) -> Outcome {
        let path = self.ws.abs(LOCK_FILE);
        if !path.exists() {
            return if self.gate.tier == Tier::Critical {
                Outcome::fail(
                    "meta.lock is missing; critical gates must pin the spec and protected files",
                    vec![Finding::msg(
                        "a human maintainer must run `meta lock` and commit meta.lock",
                    )],
                )
            } else {
                Outcome::skip("no meta.lock; run `meta lock` to pin the spec and protected files")
            };
        }
        let locked = match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| lock::parse(&t))
        {
            Ok(l) => l,
            Err(e) => {
                return Outcome::fail(
                    format!("meta.lock is unreadable: {e}"),
                    vec![Finding::at(LOCK_FILE, None, None, e)],
                )
            }
        };
        let pinned = lock::pinned_files(self.gate, &self.opts.spec_rel, &self.ws.files);
        let mut current = match lock::compute(&self.ws.root, &pinned) {
            Ok(c) => c,
            Err(e) => return Outcome::fail(format!("could not hash protected files: {e}"), vec![]),
        };
        current.extend(arch::compute_anchor_locks(self.gate, self.ws));
        let drift = lock::diff(&locked, &current);
        if drift.is_empty() {
            return Outcome::pass(format!(
                "{} match meta.lock",
                count(current.len(), "pinned item")
            ));
        }
        let findings: Vec<Finding> = drift
            .iter()
            .map(|d| Finding::at(d.path(), None, None, d.describe()))
            .collect();
        let summary = format!("{} drifted from meta.lock", count(findings.len(), "file"));
        if self.opts.allow_ruler_changes {
            let mut o = Outcome::warn(format!("{summary}; allowed by --allow-ruler-changes"));
            o.findings = findings;
            o
        } else {
            Outcome::fail(summary, findings)
        }
    }

    // ---- command checks -----------------------------------------------------

    fn invoke(&self, plan: &RunPlan, cmd: &str, stdin: Option<&str>) -> process::Output {
        let cwd = match &plan.cwd {
            Some(d) => self.ws.root.join(d),
            None => self.ws.root.clone(),
        };
        process::run(&Invocation {
            cmd,
            cwd: &cwd,
            env: &plan.env,
            stdin: stdin.or(plan.stdin.as_deref()),
            timeout: Duration::from_millis(plan.timeout_ms),
        })
    }

    fn run_check(&self, plan: &RunPlan) -> Outcome {
        let out = self.invoke(plan, &plan.cmd, None);
        let refs: Vec<&Expectation> = plan.expects.iter().collect();
        let failures = evaluate(&refs, &out);
        if failures.is_empty() {
            return Outcome::pass(format!(
                "{} in {}",
                out.describe_exit(),
                fmt_duration(out.duration)
            ));
        }
        let summary = if failures.len() == 1 {
            failures[0].clone()
        } else {
            format!(
                "{} unmet ({} after {})",
                count(failures.len(), "expectation"),
                out.describe_exit(),
                fmt_duration(out.duration)
            )
        };
        let findings = if failures.len() == 1 {
            Vec::new()
        } else {
            failures.iter().map(Finding::msg).collect()
        };
        Outcome::fail(summary, findings).with_output(command_output(&plan.cmd, &out))
    }

    fn cases(&self, plan: &CasesPlan) -> Outcome {
        let mut findings = Vec::new();
        let mut first_output = None;
        let mut failed = 0;
        for row in &plan.rows {
            let cmd = fill_placeholders(&plan.run.cmd, &row.vars, true);
            let out = self.invoke(&plan.run, &cmd, row.stdin.as_deref());
            let expects: Vec<&Expectation> =
                plan.run.expects.iter().chain(row.expects.iter()).collect();
            let failures = evaluate(&expects, &out);
            if failures.is_empty() {
                continue;
            }
            failed += 1;
            let vars = row
                .vars
                .iter()
                .map(|(k, v)| format!("{k}={v:?}"))
                .collect::<Vec<_>>()
                .join(" ");
            for f in failures {
                findings.push(Finding::at(
                    &self.opts.spec_rel,
                    Some(row.line),
                    None,
                    if vars.is_empty() {
                        f
                    } else {
                        format!("case {vars}: {f}")
                    },
                ));
            }
            first_output.get_or_insert_with(|| command_output(&cmd, &out));
        }
        if failed == 0 {
            return Outcome::pass(format!("all {} passed", count(plan.rows.len(), "case")));
        }
        let mut o = Outcome::fail(
            format!("{failed} of {} cases failed", plan.rows.len()),
            findings,
        );
        o.output = first_output;
        o
    }

    fn forall(&self, plan: &ForallPlan) -> Outcome {
        let mut rng = prop::Rng::new(plan.seed);
        let expects: Vec<&Expectation> = plan.run.expects.iter().collect();
        let names: Vec<String> = plan.bindings.iter().map(|(n, _)| n.clone()).collect();
        let try_values = |values: &[String]| {
            let vars: Vec<(String, String)> =
                names.iter().cloned().zip(values.iter().cloned()).collect();
            let cmd = fill_placeholders(&plan.run.cmd, &vars, true);
            let out = self.invoke(&plan.run, &cmd, None);
            let failures = evaluate(&expects, &out);
            (cmd, out, failures)
        };

        for i in 0..plan.runs {
            let values: Vec<String> = plan
                .bindings
                .iter()
                .map(|(_, g)| prop::generate(g, &mut rng, i))
                .collect();
            let (cmd, out, failures) = try_values(&values);
            if failures.is_empty() {
                continue;
            }

            // Shrink to a minimal counterexample.
            let original = values.clone();
            let mut best = (values, cmd, out, failures);
            let mut budget: u32 = if best.2.timed_out { 0 } else { 300 };
            let deadline = Instant::now() + Duration::from_secs(30);
            'outer: loop {
                for (bi, (_, g)) in plan.bindings.iter().enumerate() {
                    for cand in prop::shrink(g, &best.0[bi]) {
                        if budget == 0 || Instant::now() > deadline {
                            break 'outer;
                        }
                        budget -= 1;
                        let mut trial = best.0.clone();
                        trial[bi] = cand;
                        let (cmd, out, failures) = try_values(&trial);
                        if !failures.is_empty() {
                            best = (trial, cmd, out, failures);
                            continue 'outer;
                        }
                    }
                }
                break;
            }

            let show = |vals: &[String]| {
                names
                    .iter()
                    .zip(vals)
                    .map(|(n, v)| format!("{n}={v:?}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let mut message = format!("counterexample: {} → {}", show(&best.0), best.3.join("; "));
            if best.0 != original {
                message.push_str(&format!(" (shrunk from {})", show(&original)));
            }
            return Outcome::fail(
                format!(
                    "property failed on run {} of {} (seed {})",
                    i + 1,
                    plan.runs,
                    plan.seed
                ),
                vec![Finding::msg(message)],
            )
            .with_output(command_output(&best.1, &best.2));
        }
        Outcome::pass(format!(
            "{} generated cases passed (seed {})",
            plan.runs, plan.seed
        ))
    }
}

/// `1 file`, `2 files`, `3 forbidden matches`.
pub fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else if noun.ends_with("ch") || noun.ends_with('s') || noun.ends_with('x') {
        format!("{n} {noun}es")
    } else {
        format!("{n} {noun}s")
    }
}

fn trim_nl(s: &str) -> &str {
    s.trim_end_matches(['\n', '\r'])
}

/// Compare a command's output against its expectations. An empty result
/// means every expectation holds. Without an explicit `exit` expectation,
/// `exit 0` is implied.
pub fn evaluate(expects: &[&Expectation], out: &process::Output) -> Vec<String> {
    if let Some(e) = &out.spawn_error {
        return vec![format!("command failed to start: {e}")];
    }
    if out.timed_out {
        return vec![format!("timed out after {}", fmt_duration(out.duration))];
    }
    let mut failures = Vec::new();
    let has_exit = expects
        .iter()
        .any(|e| matches!(e, Expectation::Exit { .. }));
    if !has_exit && out.code != Some(0) {
        failures.push(format!("expected exit code 0, got {}", out.describe_exit()));
    }
    for e in expects {
        match e {
            Expectation::Exit { code } => match code {
                ExitCode::Code(c) => {
                    if out.code != Some(*c as i32) {
                        failures.push(format!(
                            "expected exit code {c}, got {}",
                            out.describe_exit()
                        ));
                    }
                }
                ExitCode::Nonzero => {
                    if out.code == Some(0) {
                        failures.push("expected a non-zero exit code, got 0".into());
                    }
                }
                ExitCode::Any => {}
            },
            Expectation::Stream {
                stream,
                negate,
                matcher,
            } => {
                let raw = match stream {
                    StreamName::Stdout => &out.stdout,
                    StreamName::Stderr => &out.stderr,
                };
                let text = strip_ansi(raw);
                let (ok, wanted) = match matcher {
                    StreamMatch::Contains(s) => {
                        (text.contains(s.as_str()), format!("contain {s:?}"))
                    }
                    StreamMatch::Matches(p) => {
                        (p.regex.is_match(&text), format!("match {}", p.source))
                    }
                    StreamMatch::Equals(s) => (
                        trim_nl(&text) == trim_nl(s),
                        format!("equal {:?}", trim_nl(s)),
                    ),
                    StreamMatch::Empty => (text.trim().is_empty(), "be empty".into()),
                };
                if ok == *negate {
                    let not = if *negate { "not " } else { "" };
                    let got = match matcher {
                        StreamMatch::Equals(_) | StreamMatch::Empty if !*negate => {
                            format!(", got {:?}", shorten(trim_nl(&text), 200))
                        }
                        _ => String::new(),
                    };
                    failures.push(format!("expected {} to {not}{wanted}{got}", stream.name()));
                }
            }
        }
    }
    failures
}

fn command_output(cmd: &str, out: &process::Output) -> CommandOutput {
    let (stdout, so) = process::tail(&out.stdout, TAIL_LINES);
    let (stderr, se) = process::tail(&out.stderr, TAIL_LINES);
    CommandOutput {
        command: cmd.to_string(),
        exit: out.describe_exit(),
        stdout,
        stderr,
        stdout_omitted_lines: so,
        stderr_omitted_lines: se,
    }
}
