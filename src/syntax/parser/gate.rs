//! Codebase and command checks: files, imports, layers, json, run, cases, forall.

use super::*;

impl Parser<'_> {
    pub(super) fn is_check_start(&self) -> bool {
        matches!(
            &self.cur().kind,
            TokenKind::Ident(s)
                if matches!(
                    s.as_str(),
                    "file"
                        | "files"
                        | "layers"
                        | "json"
                        | "added"
                        | "each"
                        | "lock"
                        | "run"
                        | "cases"
                        | "forall"
                )
        )
    }

    pub(super) fn parse_check(&mut self) -> Option<Check> {
        let start = self.cur().span;
        let kind = if self.at_kw("file") {
            self.bump();
            let path = self.parse_value()?;
            if self.eat_kw("exists").is_some() {
                CheckKind::FileExists { path }
            } else if self.eat_kw("absent").is_some() {
                CheckKind::FileAbsent { path }
            } else {
                let tok = self.cur().clone();
                self.diags.push(
                    Diagnostic::error(
                        "E0021",
                        format!(
                            "expected `exists` or `absent` after `file`, found {}",
                            tok.kind.describe()
                        ),
                        tok.span,
                    )
                    .help("write `file \"path\" exists` or `file \"path\" absent`"),
                );
                return None;
            }
        } else if self.at_kw("files") {
            self.bump();
            let sel = self.parse_selection()?;
            self.expect_kw("must")?;
            let assert = self.parse_files_assert()?;
            CheckKind::Files { sel, assert }
        } else if self.at_kw("layers") {
            self.bump();
            let layers = self.parse_layers_list()?;
            CheckKind::Layers { layers }
        } else if self.at_kw("json") {
            self.bump();
            let path = self.parse_value()?;
            if self.at_kw("as") || self.at_kw("each") || self.at_kw("at") {
                self.parse_json_contract(path, start)?
            } else {
                let rules = self.parse_json_rules()?;
                CheckKind::Json { path, rules }
            }
        } else if self.at_kw("added") {
            self.bump();
            self.expect_kw("lines")?;
            self.expect_kw("in")?;
            let sel = self.parse_selection()?;
            self.expect_kw("must")?;
            self.expect_kw("not")?;
            self.expect_kw("contain")?;
            let pattern = self.parse_value()?;
            CheckKind::AddedLines { sel, pattern }
        } else if self.at_kw("each") {
            self.bump();
            let template = self.parse_str("a source path template")?;
            self.expect_kw("requires")?;
            let mut requires = vec![self.parse_str("a required counterpart template")?];
            while self.cur().kind == TokenKind::Comma {
                self.bump();
                requires.push(self.parse_str("a required counterpart template")?);
            }
            CheckKind::Each { template, requires }
        } else if self.at_kw("lock") {
            self.parse_lock_check()?
        } else if self.at_kw("run") {
            CheckKind::Run(self.parse_run()?)
        } else if self.at_kw("cases") {
            self.parse_cases()?
        } else if self.at_kw("forall") {
            CheckKind::Forall(self.parse_forall()?)
        } else {
            return None;
        };

        let body_end = self.prev_span();
        let mods = self.parse_modifiers();
        let end = mods.last().map(|m| m.span()).unwrap_or(body_end);
        Some(Check {
            kind,
            mods,
            span: start.to(end),
        })
    }

    fn parse_json_contract(&mut self, path: Value, start: Span) -> Option<CheckKind> {
        let pointer = if self.eat_kw("at").is_some() {
            Some(self.parse_str("a JSON Pointer")?)
        } else {
            None
        };
        let each = self.eat_kw("each").is_some();
        if !each {
            self.expect_kw("as")?;
        }
        let binding = self.parse_ident("a name for the JSON value")?;
        self.expect_punct(TokenKind::Colon)?;
        let ty = self.parse_type_expr()?;
        self.expect_punct(TokenKind::LBrace)?;
        let mut ensures = Vec::new();
        while self.eat_kw("ensure").is_some() {
            ensures.push(self.parse_expr()?);
        }
        self.expect_punct(TokenKind::RBrace)?;
        Some(CheckKind::JsonContract(Box::new(JsonContract {
            path,
            pointer,
            each,
            binding,
            ty,
            ensures,
            span: start.to(self.prev_span()),
        })))
    }

    pub(super) fn parse_layers_list(&mut self) -> Option<Vec<Value>> {
        if self.cur().kind == TokenKind::LBracket {
            self.bump();
            let mut out = Vec::new();
            while !self.at_eof() && self.cur().kind != TokenKind::RBracket {
                out.push(self.parse_value()?);
                if self.cur().kind == TokenKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct(TokenKind::RBracket)?;
            Some(out)
        } else {
            self.parse_value_list()
        }
    }

    pub(super) fn parse_json_rules(&mut self) -> Option<Vec<JsonRule>> {
        self.expect_punct(TokenKind::LBrace)?;
        let mut rules = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let selector = self.parse_str("a JSON path selector (e.g. `\".scripts.test\"`)")?;
            let op = if self.eat_kw("exists").is_some() {
                JsonRuleOp::Exists
            } else if self.eat_kw("absent").is_some() {
                JsonRuleOp::Absent
            } else if self.cur().kind == TokenKind::EqEq {
                self.bump();
                JsonRuleOp::Eq(self.parse_json_expected()?)
            } else if self.cur().kind == TokenKind::BangEq {
                self.bump();
                JsonRuleOp::Ne(self.parse_json_expected()?)
            } else if self.cur().kind == TokenKind::Lt {
                self.bump();
                let (n, _) = self.parse_signed_int("a number")?;
                JsonRuleOp::Lt(n)
            } else if self.cur().kind == TokenKind::Le {
                self.bump();
                let (n, _) = self.parse_signed_int("a number")?;
                JsonRuleOp::Le(n)
            } else if self.cur().kind == TokenKind::Gt {
                self.bump();
                let (n, _) = self.parse_signed_int("a number")?;
                JsonRuleOp::Gt(n)
            } else if self.cur().kind == TokenKind::Ge {
                self.bump();
                let (n, _) = self.parse_signed_int("a number")?;
                JsonRuleOp::Ge(n)
            } else if self.eat_kw("contains").is_some() {
                JsonRuleOp::Contains(self.parse_str("a substring")?)
            } else if self.eat_kw("matches").is_some() {
                JsonRuleOp::Matches(self.parse_value()?)
            } else if self.eat_kw("has_key").is_some() {
                JsonRuleOp::HasKey(self.parse_str("an object key")?)
            } else if self.eat_kw("not").is_some() {
                self.expect_kw("has_key")?;
                JsonRuleOp::NotHasKey(self.parse_str("an object key")?)
            } else {
                let tok = self.cur().clone();
                self.diags.push(
                    Diagnostic::error(
                        "E0040",
                        format!("unexpected {} after JSON selector", tok.kind.describe()),
                        tok.span,
                    )
                    .help("use `exists`, `absent`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `contains`, `matches`, `has_key` or `not has_key`"),
                );
                return None;
            };
            let end = self.prev_span();
            rules.push(JsonRule {
                span: selector.span.to(end),
                selector,
                op,
            });
            if self.cur().kind == TokenKind::Comma {
                self.bump();
            }
        }
        self.expect_punct(TokenKind::RBrace)?;
        Some(rules)
    }

    pub(super) fn parse_json_expected(&mut self) -> Option<JsonExpected> {
        if self.eat_kw("null").is_some() {
            Some(JsonExpected::Null)
        } else if self.eat_kw("true").is_some() {
            Some(JsonExpected::Bool(true))
        } else if self.eat_kw("false").is_some() {
            Some(JsonExpected::Bool(false))
        } else if matches!(self.cur().kind, TokenKind::Str(_)) {
            let s = self.parse_str("a JSON string")?;
            Some(JsonExpected::Str(s.value))
        } else if matches!(self.cur().kind, TokenKind::Int(_) | TokenKind::Minus) {
            let (n, _) = self.parse_signed_int("a JSON integer")?;
            Some(JsonExpected::Int(n))
        } else {
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0041",
                format!(
                    "expected a JSON literal (`true`, `false`, `null`, number or string), found {}",
                    tok.kind.describe()
                ),
                tok.span,
            ));
            None
        }
    }

    pub(super) fn parse_modifiers(&mut self) -> Vec<Modifier> {
        let mut mods = Vec::new();
        loop {
            if self.at_kw("hint") {
                let kw = self.bump().span;
                if let Some(s) = self.parse_str("hint text") {
                    let sp = kw.to(s.span);
                    mods.push(Modifier::Hint(s, sp));
                } else {
                    break;
                }
            } else if let Some(sp) = self.eat_kw("advisory") {
                mods.push(Modifier::Advisory(sp));
            } else if let Some(kw) = self.eat_kw("per") {
                if let Some(ids) = self.parse_id_list("an ADR id") {
                    let end = ids.last().map(|i| i.span).unwrap_or(kw);
                    mods.push(Modifier::Per(ids, kw.to(end)));
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        mods
    }

    pub(super) fn parse_selection(&mut self) -> Option<Selection> {
        let include = self.parse_value_list()?;
        let except = if self.eat_kw("except").is_some() {
            self.parse_value_list()?
        } else {
            Vec::new()
        };
        Some(Selection { include, except })
    }

    pub(super) fn parse_files_assert(&mut self) -> Option<FilesAssert> {
        if self.eat_kw("contain").is_some() {
            let pattern = self.parse_value()?;
            if self.eat_kw("at").is_none() {
                return Some(FilesAssert::Contain(pattern));
            }
            self.expect_kw("most")?;
            let (n, sp) = self.parse_signed_int("a maximum number of matches")?;
            self.expect_kw("times")?;
            Some(FilesAssert::MaxMatches(pattern, n, sp))
        } else if self.eat_kw("not").is_some() {
            if self.eat_kw("contain").is_some() {
                Some(FilesAssert::NotContain(self.parse_value()?))
            } else if self.eat_kw("import").is_some() {
                Some(FilesAssert::NotImport(self.parse_value_list()?))
            } else if self.eat_kw("have").is_some() {
                self.expect_kw("circular")?;
                self.expect_kw("imports")?;
                Some(FilesAssert::AcyclicImports)
            } else {
                let tok = self.cur().clone();
                self.diags.push(
                    Diagnostic::error(
                        "E0022",
                        format!(
                            "expected `contain`, `import` or `have circular imports` after `must not`, found {}",
                            tok.kind.describe()
                        ),
                        tok.span,
                    )
                    .help("write `must not contain ...`, `must not import ...` or `must have acyclic imports`"),
                );
                None
            }
        } else if self.eat_kw("be").is_some() {
            self.expect_kw("indexed")?;
            let target = if self.eat_kw("in").is_some() {
                Some(self.parse_value()?)
            } else {
                None
            };
            Some(FilesAssert::Indexed(target))
        } else if self.eat_kw("have").is_some() {
            if self.eat_kw("acyclic").is_some() {
                self.expect_kw("imports")?;
                return Some(FilesAssert::AcyclicImports);
            }
            if self.eat_kw("no").is_some() {
                self.expect_kw("circular")?;
                self.expect_kw("imports")?;
                return Some(FilesAssert::AcyclicImports);
            }
            if self.eat_kw("live").is_some() {
                self.expect_kw("links")?;
                return Some(FilesAssert::LiveLinks);
            }
            self.expect_kw("at")?;
            self.expect_kw("most")?;
            let (n, sp) = self.parse_signed_int("a maximum size")?;
            if self.eat_kw("bytes").is_some() {
                return Some(FilesAssert::MaxBytes(n, sp));
            }
            self.expect_kw("lines")?;
            Some(FilesAssert::MaxLines(n, sp))
        } else {
            let tok = self.cur().clone();
            self.diags.push(
                Diagnostic::error(
                    "E0022",
                    format!(
                        "expected `contain`, `not contain`, `not import`, `have acyclic imports`, `have at most N lines`, `have at most N bytes`, `have live links` or `be indexed` after `must`, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                ),
            );
            None
        }
    }

    pub(super) fn parse_run(&mut self) -> Option<RunSpec> {
        let start = self.expect_kw("run")?;
        let cmd = self.parse_str("a command")?;
        let opts = self.parse_run_opts()?;
        let expects = self.parse_expect_clauses()?;
        let end = expects
            .last()
            .map(|e| e.span)
            .or_else(|| opts.last().map(|o| o.span()))
            .unwrap_or(cmd.span);
        Some(RunSpec {
            cmd,
            opts,
            expects,
            span: start.to(end),
        })
    }

    pub(super) fn parse_run_opts(&mut self) -> Option<Vec<RunOpt>> {
        let mut opts = Vec::new();
        loop {
            if self.at_kw("in") {
                let kw = self.bump().span;
                let dir = self.parse_str("a directory")?;
                let sp = kw.to(dir.span);
                opts.push(RunOpt::Cwd(dir, sp));
            } else if self.at_kw("timeout") {
                let kw = self.bump().span;
                if self.cur().kind == TokenKind::Minus {
                    let m = self.bump().span;
                    if matches!(self.cur().kind, TokenKind::Duration(_) | TokenKind::Int(_)) {
                        let d = self.bump().span;
                        self.diags.push(Diagnostic::error(
                            "E0002",
                            "durations cannot be negative",
                            m.to(d),
                        ));
                    }
                    return None;
                }
                match self.cur().kind {
                    TokenKind::Duration(ms) => {
                        let sp = self.bump().span;
                        opts.push(RunOpt::Timeout(ms, kw.to(sp)));
                    }
                    _ => {
                        let tok = self.cur().clone();
                        self.diags.push(
                            Diagnostic::error(
                                "E0023",
                                format!(
                                    "expected a duration after `timeout`, found {}",
                                    tok.kind.describe()
                                ),
                                tok.span,
                            )
                            .help("write a number with a unit: `500ms`, `30s`, `5m` or `1h`"),
                        );
                        return None;
                    }
                }
            } else if self.at_kw("env") {
                let kw = self.bump().span;
                let key = self.parse_ident("an environment variable name")?;
                self.expect_punct(TokenKind::Eq)?;
                let val = self.parse_str("an environment variable value")?;
                let sp = kw.to(val.span);
                opts.push(RunOpt::Env(key, val, sp));
            } else if self.at_kw("stdin") {
                let kw = self.bump().span;
                let text = self.parse_str("stdin text")?;
                let sp = kw.to(text.span);
                opts.push(RunOpt::Stdin(text, sp));
            } else {
                break;
            }
        }
        Some(opts)
    }

    pub(super) fn parse_expect_clauses(&mut self) -> Option<Vec<ExpectClause>> {
        let mut clauses = Vec::new();
        while self.at_kw("expect") {
            let start = self.bump().span;
            if self.cur().kind == TokenKind::LBrace {
                self.bump();
                let mut items = Vec::new();
                while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
                    items.push(self.parse_expect_item()?);
                    if self.cur().kind == TokenKind::Comma {
                        self.bump();
                    }
                }
                let end = self.expect_punct(TokenKind::RBrace)?;
                clauses.push(ExpectClause {
                    items,
                    block: true,
                    span: start.to(end),
                });
            } else {
                let mut items = vec![self.parse_expect_item()?];
                while self.cur().kind == TokenKind::Comma {
                    self.bump();
                    items.push(self.parse_expect_item()?);
                }
                let end = items.last().expect("non-empty").span();
                clauses.push(ExpectClause {
                    items,
                    block: false,
                    span: start.to(end),
                });
            }
        }
        Some(clauses)
    }

    pub(super) fn parse_expect_item(&mut self) -> Option<Expect> {
        if self.at_kw("exit") {
            let start = self.bump().span;
            if let Some(sp) = self.eat_kw("nonzero") {
                return Some(Expect::Exit {
                    code: ExitCode::Nonzero,
                    span: start.to(sp),
                });
            }
            let (n, sp) = self.parse_signed_int("an exit code or `nonzero`")?;
            return Some(Expect::Exit {
                code: ExitCode::Code(n),
                span: start.to(sp),
            });
        }
        let (stream, start) = if let Some(sp) = self.eat_kw("stdout") {
            (Stream::Stdout, sp)
        } else if let Some(sp) = self.eat_kw("stderr") {
            (Stream::Stderr, sp)
        } else {
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0024",
                format!(
                    "expected `exit`, `stdout` or `stderr`, found {}",
                    tok.kind.describe()
                ),
                tok.span,
            ));
            return None;
        };

        if self.eat_kw("is").is_some() {
            let negate = self.eat_kw("not").is_some();
            let end = self.expect_kw("empty")?;
            return Some(Expect::Stream {
                stream,
                negate,
                op: StreamOp::Empty,
                span: start.to(end),
            });
        }

        let negate = self.eat_kw("not").is_some();
        let (op, end) = if self.eat_kw("contains").is_some() {
            let s = self.parse_str("a substring")?;
            let sp = s.span;
            (StreamOp::Contains(s), sp)
        } else if self.eat_kw("matches").is_some() {
            let v = self.parse_value()?;
            let sp = v.span();
            (StreamOp::Matches(v), sp)
        } else if self.eat_kw("equals").is_some() {
            let s = self.parse_str("expected text")?;
            let sp = s.span;
            (StreamOp::Equals(s), sp)
        } else {
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0024",
                format!(
                    "expected `contains`, `matches`, `equals` or `is empty`, found {}",
                    tok.kind.describe()
                ),
                tok.span,
            ));
            return None;
        };

        Some(Expect::Stream {
            stream,
            negate,
            op,
            span: start.to(end),
        })
    }

    pub(super) fn parse_cases(&mut self) -> Option<CheckKind> {
        self.expect_kw("cases")?;
        let cmd = self.parse_str("a command template")?;
        let opts = self.parse_run_opts()?;
        let table = self.parse_table()?;
        let expects = self.parse_expect_clauses()?;
        Some(CheckKind::Cases {
            cmd,
            opts,
            table,
            expects,
        })
    }

    pub(super) fn parse_table(&mut self) -> Option<Table> {
        let start = self.expect_punct(TokenKind::LBrace)?;
        if self.cur().kind != TokenKind::Pipe {
            let tok = self.cur().clone();
            self.diags.push(
                Diagnostic::error(
                    "E0026",
                    format!(
                        "expected a table header row starting with `|`, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                )
                .help("write `| col1 | stdout |` on its own line"),
            );
            return None;
        }
        let header_line = self.cur().line;
        self.bump(); // leading `|`
        let mut header = Vec::new();
        while !self.at_eof() && self.cur().line == header_line {
            let col = self.parse_ident("a column name")?;
            header.push(col);
            self.expect_punct(TokenKind::Pipe)?;
        }
        let mut rows = Vec::new();
        while self.cur().kind == TokenKind::Pipe {
            let row_line = self.cur().line;
            let row_start = self.bump().span;
            let mut cells = Vec::new();
            while !self.at_eof() && self.cur().line == row_line {
                let cell = self.parse_cell()?;
                cells.push(cell);
                self.expect_punct(TokenKind::Pipe)?;
            }
            let row_end = self.prev_span();
            rows.push(Row {
                cells,
                span: row_start.to(row_end),
                line: row_line + 1,
            });
        }
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(Table {
            header,
            rows,
            span: start.to(end),
        })
    }

    pub(super) fn parse_cell(&mut self) -> Option<Cell> {
        if matches!(self.cur().kind, TokenKind::Minus | TokenKind::Int(_)) {
            let (n, sp) = self.parse_signed_int("a number")?;
            return Some(Cell::Int(n, sp));
        }
        match &self.cur().kind {
            TokenKind::Str(s) => {
                let s = s.clone();
                let sp = self.bump().span;
                Some(Cell::Str(StrLit { value: s, span: sp }))
            }
            TokenKind::Regex { pattern, flags } => {
                let pattern = pattern.clone();
                let flags = flags.clone();
                let sp = self.bump().span;
                Some(Cell::Regex(RegexLit {
                    pattern,
                    flags,
                    span: sp,
                }))
            }
            TokenKind::Ident(_) => {
                let id = self.parse_ident("a table cell")?;
                Some(Cell::Ident(id))
            }
            _ => {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0026",
                    format!("unexpected {} in table cell", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }

    pub(super) fn parse_forall(&mut self) -> Option<Forall> {
        self.expect_kw("forall")?;
        let mut bindings = vec![self.parse_binding()?];
        while self.cur().kind == TokenKind::Comma {
            self.bump();
            bindings.push(self.parse_binding()?);
        }
        let body_start = self.expect_punct(TokenKind::LBrace)?;
        let mut runs = None;
        let mut seed = None;
        let mut run = None;
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            if self.at_kw("runs") {
                let kw = self.bump().span;
                let (n, sp) = self.parse_signed_int("a run count")?;
                runs = Some((n, kw.to(sp)));
            } else if self.at_kw("seed") {
                let kw = self.bump().span;
                let (n, sp) = self.parse_signed_int("a seed")?;
                seed = Some((n, kw.to(sp)));
            } else if self.at_kw("run") {
                if run.is_some() {
                    let sp = self.cur().span;
                    self.diags.push(Diagnostic::error(
                        "E0028",
                        "`forall` takes a single `run` check",
                        sp,
                    ));
                }
                run = Some(self.parse_run()?);
            } else {
                let tok = self.bump();
                self.diags.push(
                    Diagnostic::error(
                        "E0028",
                        format!("unexpected {} in `forall` block", tok.kind.describe()),
                        tok.span,
                    )
                    .help("inside `forall { ... }` use `runs N`, `seed N` and `run \"...\"`"),
                );
                self.recover_until_brace_or(&["runs", "seed", "run"]);
            }
        }
        let body_end = self.expect_punct(TokenKind::RBrace)?;
        Some(Forall {
            bindings,
            runs,
            seed,
            run,
            body_span: body_start.to(body_end),
        })
    }

    pub(super) fn parse_binding(&mut self) -> Option<Binding> {
        let name = self.parse_ident("a variable name")?;
        self.expect_kw("in")?;
        let gen_name = self.parse_ident("a generator (`int`, `string`, `one_of` or `bool`)")?;
        let (args, gen_end) = if self.cur().kind == TokenKind::LParen {
            self.bump();
            let mut args = Vec::new();
            while !self.at_eof() && self.cur().kind != TokenKind::RParen {
                if matches!(self.cur().kind, TokenKind::Minus | TokenKind::Int(_)) {
                    let (n, sp) = self.parse_signed_int("a generator argument")?;
                    args.push(GenArg::Int(n, sp));
                } else if matches!(self.cur().kind, TokenKind::Str(_)) {
                    args.push(GenArg::Str(self.parse_str("a generator argument")?));
                } else {
                    let tok = self.cur().clone();
                    self.diags.push(Diagnostic::error(
                        "E0028",
                        format!(
                            "generator arguments must be integers or strings, found {}",
                            tok.kind.describe()
                        ),
                        tok.span,
                    ));
                    return None;
                }
                if self.cur().kind == TokenKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            let end = self.expect_punct(TokenKind::RParen)?;
            (args, end)
        } else {
            (Vec::new(), gen_name.span)
        };
        let gen_span = gen_name.span.to(gen_end);
        let span = name.span.to(gen_end);
        Some(Binding {
            name,
            generator: Generator {
                name: gen_name,
                args,
                span: gen_span,
            },
            span,
        })
    }
}
