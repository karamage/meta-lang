//! Lowering command checks: `run`, `cases` and `forall`.

use std::collections::HashSet;

use super::{fnv1a, Cx, RESERVED_COLUMNS};
use crate::diag::{suggest, Diagnostic, Span};
use crate::ir::{self, *};
use crate::syntax::ast::{self, Cell};

impl Cx<'_> {
    pub(super) fn run_plan(
        &mut self,
        run: &ast::RunSpec,
        vars: &[String],
        span: Span,
    ) -> Option<RunPlan> {
        let mut plan = self.run_base(&run.cmd, &run.opts, span)?;
        plan.expects = self.expectations(&run.expects)?;
        self.check_placeholders(&run.cmd, vars);
        Some(plan)
    }

    pub(super) fn run_base(
        &mut self,
        cmd: &ast::StrLit,
        opts: &[ast::RunOpt],
        span: Span,
    ) -> Option<RunPlan> {
        if cmd.value.trim().is_empty() {
            self.err(Diagnostic::error("E0310", "empty command", cmd.span));
            return None;
        }
        let mut plan = RunPlan {
            cmd: cmd.value.clone(),
            cwd: None,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            explicit_timeout: false,
            env: Vec::new(),
            stdin: None,
            expects: Vec::new(),
        };
        for opt in opts {
            match opt {
                ast::RunOpt::Cwd(dir, s) => {
                    if plan.cwd.is_some() {
                        self.err(Diagnostic::error(
                            "E0311",
                            "`in` is given more than once",
                            *s,
                        ));
                    }
                    let d = dir
                        .value
                        .strip_prefix("./")
                        .unwrap_or(&dir.value)
                        .to_string();
                    if d.starts_with('/') || d.split('/').any(|seg| seg == "..") {
                        self.err(Diagnostic::error(
                            "E0203",
                            "working directory escapes the gate root",
                            dir.span,
                        ));
                        return None;
                    }
                    plan.cwd = Some(d);
                }
                ast::RunOpt::Timeout(ms, s) => {
                    if plan.explicit_timeout {
                        self.err(Diagnostic::error(
                            "E0311",
                            "`timeout` is given more than once",
                            *s,
                        ));
                    }
                    if *ms == 0 {
                        self.err(Diagnostic::error(
                            "E0311",
                            "timeout must be greater than zero",
                            *s,
                        ));
                    }
                    plan.timeout_ms = *ms;
                    plan.explicit_timeout = true;
                }
                ast::RunOpt::Env(name, value, _) => {
                    plan.env.push((name.name.clone(), value.value.clone()));
                }
                ast::RunOpt::Stdin(value, s) => {
                    if plan.stdin.is_some() {
                        self.err(Diagnostic::error(
                            "E0311",
                            "`stdin` is given more than once",
                            *s,
                        ));
                    }
                    plan.stdin = Some(value.value.clone());
                }
            }
        }
        if self.tier == Tier::Critical && !plan.explicit_timeout {
            self.err(
                Diagnostic::error(
                    "E0413",
                    "critical tier: commands need an explicit `timeout`",
                    cmd.span,
                )
                .help(format!(
                    "e.g. `{} timeout 2m`",
                    self.src
                        .slice(span)
                        .lines()
                        .next()
                        .unwrap_or("run \"...\"")
                        .trim()
                )),
            );
        }
        Some(plan)
    }

    pub(super) fn check_placeholders(&mut self, cmd: &ast::StrLit, vars: &[String]) {
        if vars.is_empty() {
            return;
        }
        for (_, _, name) in ir::scan_placeholders(&cmd.value) {
            if !vars.contains(&name) {
                let mut d = Diagnostic::warning(
                    "W0312",
                    format!("`{{{name}}}` does not name a column or variable and will be passed through literally"),
                    cmd.span,
                );
                if let Some(s) = suggest(&name, vars.iter().map(String::as_str)) {
                    d = d.help(format!("did you mean `{{{s}}}`?"));
                }
                self.err(d);
            }
        }
    }

    pub(super) fn expectations(
        &mut self,
        clauses: &[ast::ExpectClause],
    ) -> Option<Vec<Expectation>> {
        let mut out = Vec::new();
        for clause in clauses {
            for e in &clause.items {
                out.push(self.expectation(e)?);
            }
        }
        Some(out)
    }

    pub(super) fn expectation(&mut self, e: &ast::Expect) -> Option<Expectation> {
        Some(match e {
            ast::Expect::Exit { code, span } => {
                let code = match code {
                    ast::ExitCode::Code(c) => {
                        if !(0..=255).contains(c) {
                            self.err(Diagnostic::error(
                                "E0313",
                                "exit codes are between 0 and 255",
                                *span,
                            ));
                            return None;
                        }
                        ExitCode::Code(*c)
                    }
                    ast::ExitCode::Nonzero => ExitCode::Nonzero,
                };
                Expectation::Exit { code }
            }
            ast::Expect::Stream {
                stream, negate, op, ..
            } => {
                let matcher = match op {
                    ast::StreamOp::Contains(s) => StreamMatch::Contains(s.value.clone()),
                    ast::StreamOp::Equals(s) => StreamMatch::Equals(s.value.clone()),
                    ast::StreamOp::Empty => StreamMatch::Empty,
                    ast::StreamOp::Matches(v) => StreamMatch::Matches(self.pattern(v)?),
                };
                Expectation::Stream {
                    stream: match stream {
                        ast::Stream::Stdout => StreamName::Stdout,
                        ast::Stream::Stderr => StreamName::Stderr,
                    },
                    negate: *negate,
                    matcher,
                }
            }
        })
    }

    pub(super) fn cases(
        &mut self,
        cmd: &ast::StrLit,
        opts: &[ast::RunOpt],
        table: &ast::Table,
        expects: &[ast::ExpectClause],
        span: Span,
    ) -> Option<CasesPlan> {
        let mut run = self.run_base(cmd, opts, span)?;
        run.expects = self.expectations(expects)?;

        let mut seen = HashSet::new();
        for h in &table.header {
            if !seen.insert(h.name.as_str()) {
                self.err(Diagnostic::error(
                    "E0320",
                    format!("duplicate column `{}`", h.name),
                    h.span,
                ));
                return None;
            }
        }
        let vars: Vec<String> = table
            .header
            .iter()
            .filter(|h| !RESERVED_COLUMNS.contains(&h.name.as_str()))
            .map(|h| h.name.clone())
            .collect();
        self.check_placeholders(cmd, &vars);
        let used: HashSet<String> = ir::scan_placeholders(&cmd.value)
            .into_iter()
            .map(|p| p.2)
            .collect();
        for h in &table.header {
            if !RESERVED_COLUMNS.contains(&h.name.as_str()) && !used.contains(&h.name) {
                self.err(
                    Diagnostic::warning("W0321", format!("column `{}` is never used in the command", h.name), h.span)
                        .help(format!(
                            "reference it as `{{{}}}` in the command, or use a reserved column: exit, stdout, stderr, stdin",
                            h.name
                        )),
                );
            }
        }

        if table.rows.is_empty() {
            self.err(Diagnostic::error(
                "E0322",
                "cases table has no rows",
                table.span,
            ));
            return None;
        }

        let mut rows = Vec::new();
        for row in &table.rows {
            if row.cells.len() != table.header.len() {
                self.err(
                    Diagnostic::error(
                        "E0323",
                        format!("row has {} cells but the header has {}", row.cells.len(), table.header.len()),
                        row.span,
                    )
                    .help("every row needs one cell per column; use `_` for \"don't care\" in exit/stdout/stderr"),
                );
                return None;
            }
            let mut out = CaseRow {
                line: row.line + 1,
                vars: Vec::new(),
                stdin: None,
                expects: Vec::new(),
            };
            for (h, cell) in table.header.iter().zip(&row.cells) {
                let dont_care = matches!(cell, Cell::Ident(i) if i.name == "_");
                match h.name.as_str() {
                    "exit" => {
                        if dont_care {
                            out.expects.push(Expectation::Exit {
                                code: ExitCode::Any,
                            });
                            continue;
                        }
                        let code = match cell {
                            Cell::Int(c, _) if (0..=255).contains(c) => ExitCode::Code(*c),
                            Cell::Ident(i) if i.name == "nonzero" => ExitCode::Nonzero,
                            other => {
                                self.err(Diagnostic::error(
                                    "E0324",
                                    "`exit` cells must be 0-255, `nonzero` or `_`",
                                    other.span(),
                                ));
                                return None;
                            }
                        };
                        out.expects.push(Expectation::Exit { code });
                    }
                    "stdout" | "stderr" => {
                        if dont_care {
                            continue;
                        }
                        let stream = if h.name == "stdout" {
                            StreamName::Stdout
                        } else {
                            StreamName::Stderr
                        };
                        let matcher = match cell {
                            Cell::Str(s) => StreamMatch::Equals(s.value.clone()),
                            Cell::Regex(r) => {
                                let regex = self.build_regex(&r.pattern, &r.flags, r.span)?;
                                StreamMatch::Matches(Pattern {
                                    source: self.slice(r.span),
                                    regex,
                                })
                            }
                            other => {
                                self.err(
                                    Diagnostic::error(
                                        "E0324",
                                        format!("`{}` cells must be a string (exact match), a /regex/ or `_`", h.name),
                                        other.span(),
                                    ),
                                );
                                return None;
                            }
                        };
                        out.expects.push(Expectation::Stream {
                            stream,
                            negate: false,
                            matcher,
                        });
                    }
                    "stdin" => match cell {
                        Cell::Ident(i) if i.name == "_" => {}
                        Cell::Str(s) => out.stdin = Some(s.value.clone()),
                        other => {
                            self.err(Diagnostic::error(
                                "E0324",
                                "`stdin` cells must be strings or `_`",
                                other.span(),
                            ));
                            return None;
                        }
                    },
                    name => {
                        let value = match cell {
                            Cell::Str(s) => s.value.clone(),
                            Cell::Int(v, _) => v.to_string(),
                            Cell::Ident(i) if i.name != "_" => i.name.clone(),
                            other => {
                                self.err(
                                    Diagnostic::error(
                                        "E0324",
                                        format!("column `{name}` needs a value (string, number or bare word)"),
                                        other.span(),
                                    ),
                                );
                                return None;
                            }
                        };
                        out.vars.push((name.to_string(), value));
                    }
                }
            }
            rows.push(out);
        }
        Some(CasesPlan { run, rows })
    }

    pub(super) fn forall(&mut self, f: &ast::Forall, span: Span) -> Option<ForallPlan> {
        let Some(run) = &f.run else {
            self.err(
                Diagnostic::error("E0330", "property has no `run`", f.body_span)
                    .help("e.g. `run \"./app {n}\" expect exit 0`"),
            );
            return None;
        };
        let mut names = HashSet::new();
        let mut bindings = Vec::new();
        for b in &f.bindings {
            if !names.insert(b.name.name.clone()) {
                self.err(Diagnostic::error(
                    "E0331",
                    format!("`{}` is bound twice", b.name.name),
                    b.name.span,
                ));
                return None;
            }
            bindings.push((b.name.name.clone(), self.generator(&b.generator)?));
        }
        let vars: Vec<String> = bindings.iter().map(|(n, _)| n.clone()).collect();
        let plan = self.run_plan(run, &vars, span)?;
        let used: HashSet<String> = ir::scan_placeholders(&run.cmd.value)
            .into_iter()
            .map(|p| p.2)
            .collect();
        for b in &f.bindings {
            if !used.contains(&b.name.name) {
                self.err(Diagnostic::warning(
                    "W0332",
                    format!(
                        "`{}` is generated but never used in the command",
                        b.name.name
                    ),
                    b.name.span,
                ));
            }
        }
        let runs = match f.runs {
            Some((n, s)) => {
                if !(1..=100_000).contains(&n) {
                    self.err(Diagnostic::error(
                        "E0333",
                        "`runs` must be between 1 and 100000",
                        s,
                    ));
                    return None;
                }
                n as u32
            }
            None => 100,
        };
        let seed = match f.seed {
            Some((n, _)) => n as u64,
            None => fnv1a(run.cmd.value.as_bytes()),
        };
        Some(ForallPlan {
            run: plan,
            bindings,
            runs,
            seed,
        })
    }

    pub(super) fn generator(&mut self, g: &ast::Generator) -> Option<Generator> {
        let ints: Vec<i64> = g
            .args
            .iter()
            .filter_map(|a| match a {
                ast::GenArg::Int(v, _) => Some(*v),
                _ => None,
            })
            .collect();
        let strs: Vec<String> = g
            .args
            .iter()
            .filter_map(|a| match a {
                ast::GenArg::Str(s) => Some(s.value.clone()),
                _ => None,
            })
            .collect();
        let bad = |cx: &mut Self, msg: &str| {
            cx.err(Diagnostic::error(
                "E0334",
                format!("invalid generator: {msg}"),
                g.span,
            ));
            None
        };
        match g.name.name.as_str() {
            "int" => {
                if ints.len() != 2 || !strs.is_empty() {
                    return bad(self, "`int(lo, hi)` takes two numbers");
                }
                if ints[0] > ints[1] {
                    return bad(self, "`int(lo, hi)` needs lo <= hi");
                }
                Some(Generator::Int {
                    lo: ints[0],
                    hi: ints[1],
                })
            }
            "string" => {
                if ints.len() != 2 || strs.len() > 1 {
                    return bad(
                        self,
                        "`string(min, max)` or `string(min, max, \"charset\")`",
                    );
                }
                if ints[0] < 0 || ints[0] > ints[1] || ints[1] > 4096 {
                    return bad(self, "`string(min, max)` needs 0 <= min <= max <= 4096");
                }
                let charset = match strs.first() {
                    None => Charset::Ascii,
                    Some(name) => match Charset::parse(name) {
                        Some(c) => c,
                        None => {
                            let msg = format!(
                                "unknown charset `{name}` (expected one of: {})",
                                Charset::NAMES.join(", ")
                            );
                            return bad(self, &msg);
                        }
                    },
                };
                Some(Generator::Str {
                    min: ints[0] as usize,
                    max: ints[1] as usize,
                    charset,
                })
            }
            "one_of" => {
                let values: Vec<String> = g
                    .args
                    .iter()
                    .map(|a| match a {
                        ast::GenArg::Int(v, _) => v.to_string(),
                        ast::GenArg::Str(s) => s.value.clone(),
                    })
                    .collect();
                if values.is_empty() {
                    return bad(self, "`one_of(...)` needs at least one value");
                }
                Some(Generator::OneOf { values })
            }
            "bool" => {
                if !g.args.is_empty() {
                    return bad(self, "`bool` takes no arguments");
                }
                Some(Generator::Bool)
            }
            other => {
                let mut d =
                    Diagnostic::error("E0334", format!("unknown generator `{other}`"), g.name.span)
                        .label("expected int, string, one_of or bool");
                if let Some(s) = suggest(other, ["int", "string", "one_of", "bool"]) {
                    d = d.help(format!("did you mean `{s}`?"));
                }
                self.err(d);
                None
            }
        }
    }
}
