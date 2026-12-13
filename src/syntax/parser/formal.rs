//! Types, functions, laws, decision tables and state machines.

use super::*;

impl Parser<'_> {
    pub(super) fn parse_type_decl(&mut self) -> Option<TypeDecl> {
        let sym_span = self.eat_kw("symmetric");
        let symmetric = sym_span.is_some();
        let kw_span = self.expect_kw("type")?;
        let start = sym_span.unwrap_or(kw_span);
        let name = self.parse_ident("a type name")?;
        if self.cur().kind == TokenKind::LBrace {
            if symmetric {
                self.diags.push(Diagnostic::error(
                    "E0044",
                    format!(
                        "`symmetric` applies only to enum types, not record `{}`",
                        name.name
                    ),
                    start.to(name.span),
                ));
            }
            self.bump();
            let fields = self.parse_field_decls(false)?;
            let end = self.expect_punct(TokenKind::RBrace)?;
            return Some(TypeDecl {
                name,
                symmetric: false,
                def: TypeDef::Record(fields),
                span: start.to(end),
            });
        }
        self.expect_punct(TokenKind::Eq)?;
        // Optional leading `|` on multi-line sum types: `type Status = | A | B`
        let leading_pipe = if self.cur().kind == TokenKind::Pipe {
            self.bump();
            true
        } else {
            false
        };
        // Check if this is an Enum (`Variant1 | Variant2 ...`) vs TypeExpr alias/refinement.
        if leading_pipe
            || (matches!(self.cur().kind, TokenKind::Ident(_))
                && self.nth(1).kind == TokenKind::Pipe)
        {
            let mut variants = vec![self.parse_ident("an enum variant")?];
            while self.cur().kind == TokenKind::Pipe {
                self.bump();
                variants.push(self.parse_ident("an enum variant")?);
            }
            let end = variants.last().expect("non-empty").span;
            return Some(TypeDecl {
                name,
                symmetric,
                def: TypeDef::Enum(variants),
                span: start.to(end),
            });
        }
        if symmetric {
            self.diags.push(Diagnostic::error(
                "E0044",
                format!(
                    "`symmetric` applies only to enum types, not alias `{}`",
                    name.name
                ),
                start.to(name.span),
            ));
        }
        let ty = self.parse_type_expr()?;
        let end = ty.span();
        Some(TypeDecl {
            name,
            symmetric: false,
            def: TypeDef::Alias(ty),
            span: start.to(end),
        })
    }

    pub(super) fn parse_field_decls(&mut self, allow_ephemeral: bool) -> Option<Vec<FieldDecl>> {
        let mut fields = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let eph_span = if allow_ephemeral
                && self.at_kw("ephemeral")
                && matches!(self.nth(1).kind, TokenKind::Ident(_))
                && self.nth(2).kind == TokenKind::Colon
            {
                self.eat_kw("ephemeral")
            } else {
                None
            };
            let f_name = self.parse_ident("a field name")?;
            self.expect_punct(TokenKind::Colon)?;
            let ty = self.parse_type_expr()?;
            let span = eph_span.unwrap_or(f_name.span).to(ty.span());
            fields.push(FieldDecl {
                name: f_name,
                ty,
                ephemeral: eph_span.is_some(),
                span,
            });
            if self.cur().kind == TokenKind::Comma {
                self.bump();
            }
        }
        Some(fields)
    }

    pub(super) fn parse_type_expr(&mut self) -> Option<TypeExpr> {
        let head = self.parse_ident("a type")?;
        let base = if self.cur().kind == TokenKind::Lt {
            self.bump();
            let mut args = vec![self.parse_type_expr()?];
            while self.cur().kind == TokenKind::Comma {
                self.bump();
                args.push(self.parse_type_expr()?);
            }
            let end = self.expect_punct(TokenKind::Gt)?;
            TypeExpr::Generic {
                span: head.span.to(end),
                name: head,
                args,
            }
        } else {
            TypeExpr::Named(head)
        };

        if let Some(where_sp) = self.eat_kw("where") {
            let (binder, pred) = if matches!(self.cur().kind, TokenKind::Ident(_))
                && self.nth(1).kind == TokenKind::Colon
            {
                let b = self.parse_ident("a refinement variable")?;
                self.bump(); // `:`
                (b, self.parse_expr()?)
            } else {
                let b = Ident {
                    name: "self".to_string(),
                    span: where_sp,
                };
                (b, self.parse_expr()?)
            };
            let span = base.span().to(pred.span());
            Some(TypeExpr::Refined {
                base: Box::new(base),
                binder,
                pred: Box::new(pred),
                span,
            })
        } else {
            Some(base)
        }
    }

    pub(super) fn parse_params(&mut self) -> Option<Vec<Param>> {
        self.expect_punct(TokenKind::LParen)?;
        let mut params = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RParen {
            let name = self.parse_ident("a parameter name")?;
            self.expect_punct(TokenKind::Colon)?;
            let ty = self.parse_type_expr()?;
            let span = name.span.to(ty.span());
            params.push(Param { name, ty, span });
            if self.cur().kind == TokenKind::Comma {
                self.bump();
            } else {
                break;
            }
        }
        self.expect_punct(TokenKind::RParen)?;
        Some(params)
    }

    // ========================================================================
    // Pure Functions (`fn`), Algebraic Laws (`law`), Decisions & Machines
    // ========================================================================

    pub(super) fn parse_fn_decl(&mut self) -> Option<FnDecl> {
        let start = self.expect_kw("fn")?;
        let name = self.parse_ident("a function name")?;
        let params = self.parse_params()?;
        self.expect_punct(TokenKind::Arrow)?;
        let ret_ty = self.parse_type_expr()?;
        let (body, end) = if self.cur().kind == TokenKind::LBrace {
            self.bump();
            let e = self.parse_expr()?;
            let r = self.expect_punct(TokenKind::RBrace)?;
            (e, r)
        } else {
            self.expect_punct(TokenKind::Eq)?;
            let e = self.parse_expr()?;
            let s = e.span();
            (e, s)
        };
        Some(FnDecl {
            name,
            params,
            ret_ty,
            body,
            span: start.to(end),
        })
    }

    pub(super) fn parse_law_decl(&mut self) -> Option<LawDecl> {
        let start = self.expect_kw("law")?;
        let name = self.parse_ident("a law name")?;
        let title = if matches!(self.cur().kind, TokenKind::Str(_)) {
            Some(self.parse_str("a law title")?)
        } else {
            None
        };
        self.expect_punct(TokenKind::LBrace)?;
        let doc = if self.at_kw("doc") {
            self.bump();
            Some(self.parse_str("law documentation")?)
        } else {
            None
        };
        let body = self.parse_expr()?;
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(LawDecl {
            name,
            title,
            doc,
            body,
            span: start.to(end),
        })
    }

    pub(super) fn parse_decision_decl(&mut self) -> Option<DecisionDecl> {
        let start = self.expect_kw("decision")?;
        let name = self.parse_ident("a decision table name")?;
        let params = self.parse_params()?;
        self.expect_punct(TokenKind::Arrow)?;
        let ret_ty = self.parse_type_expr()?;
        self.expect_punct(TokenKind::LBrace)?;

        let mut doc = None;
        let mut policy = DecisionPolicy::Disjoint;
        let mut policy_span = None;
        let mut bind = None;

        while self.at_kw("doc") || self.at_kw("policy") {
            if self.at_kw("doc") {
                self.bump();
                doc = Some(self.parse_str("decision documentation")?);
            } else if self.at_kw("policy") {
                let kw = self.bump().span;
                let p = self.parse_ident("`disjoint` or `first_match`")?;
                policy = match p.name.as_str() {
                    "disjoint" => DecisionPolicy::Disjoint,
                    "first_match" => DecisionPolicy::FirstMatch,
                    other => {
                        self.diags.push(
                            Diagnostic::error(
                                "E0030",
                                format!("unknown decision policy `{other}`"),
                                p.span,
                            )
                            .help("valid policies are `disjoint` (default) and `first_match`"),
                        );
                        DecisionPolicy::Disjoint
                    }
                };
                policy_span = Some(kw.to(p.span));
            }
        }

        // Parse header row: `| col1 | col2 | -> | Out |` (or `| col1 | col2 | Out |`)
        let (header, out_header, has_arrow_col) = self.parse_decision_header(params.len())?;
        let mut rows = Vec::new();
        while self.cur().kind == TokenKind::Pipe {
            rows.push(self.parse_decision_row(params.len(), has_arrow_col)?);
        }

        if self.at_kw("bind") {
            bind = Some(self.parse_bind_decl()?);
        }

        let end = self.expect_punct(TokenKind::RBrace)?;
        let mods = self.parse_modifiers();
        let final_end = mods.last().map(|m| m.span()).unwrap_or(end);
        Some(DecisionDecl {
            name,
            params,
            ret_ty,
            doc,
            policy,
            policy_span,
            header,
            out_header,
            rows,
            bind,
            mods,
            span: start.to(final_end),
        })
    }

    pub(super) fn parse_decision_header(
        &mut self,
        arity: usize,
    ) -> Option<(Vec<Ident>, Option<Ident>, bool)> {
        let row_line = self.cur().line;
        self.expect_punct(TokenKind::Pipe)?;
        let mut cols = Vec::new();
        let mut has_arrow_col = false;
        let mut out_header = None;

        while !self.at_eof() && self.cur().line == row_line {
            if self.cur().kind == TokenKind::Arrow {
                self.bump();
                has_arrow_col = true;
                self.expect_punct(TokenKind::Pipe)?;
                let out_id = self.parse_ident("an output column header")?;
                out_header = Some(out_id);
                self.expect_punct(TokenKind::Pipe)?;
                break;
            }
            let id = self.parse_ident("a column header")?;
            cols.push(id);
            self.expect_punct(TokenKind::Pipe)?;
        }

        if !has_arrow_col && cols.len() == arity + 1 {
            out_header = cols.pop();
        }
        Some((cols, out_header, has_arrow_col))
    }

    pub(super) fn parse_decision_row(
        &mut self,
        arity: usize,
        has_arrow_col: bool,
    ) -> Option<DecisionRow> {
        let row_line = self.cur().line;
        let start = self.expect_punct(TokenKind::Pipe)?;
        let mut pats = Vec::new();
        for i in 0..arity {
            if self.cur().line != row_line {
                self.diags.push(Diagnostic::error(
                    "E0031",
                    format!(
                        "decision row ended early: expected {} input columns, found {}",
                        arity, i
                    ),
                    self.prev_span(),
                ));
                return None;
            }
            let pat = self.parse_decision_cell_pat()?;
            pats.push(pat);
            self.expect_punct(TokenKind::Pipe)?;
        }
        if has_arrow_col {
            self.expect_punct(TokenKind::Arrow)?;
            self.expect_punct(TokenKind::Pipe)?;
        }
        let output = self.parse_expr()?;
        let end = self.expect_punct(TokenKind::Pipe)?;
        Some(DecisionRow {
            pats,
            output,
            span: start.to(end),
            line: row_line + 1,
        })
    }

    /// Parses a pattern inside a `decision` cell (or `match` arm).
    /// Supports `_`, booleans, signed ints, strings, enum variants, `Some(p)`,
    /// ranges `0..=5000` / `0..100`, comparisons `>= 100`, and comma-separated
    /// alternatives `Admin, Member` (or parenthesized `(Admin | Member)`).
    pub(super) fn parse_decision_cell_pat(&mut self) -> Option<DecisionPat> {
        let first = self.parse_single_pat()?;
        if self.cur().kind == TokenKind::Comma {
            let start = first.span();
            let mut alts = vec![first];
            while self.cur().kind == TokenKind::Comma {
                self.bump();
                alts.push(self.parse_single_pat()?);
            }
            let end = alts.last().expect("non-empty").span();
            Some(DecisionPat::Or(alts, start.to(end)))
        } else {
            Some(first)
        }
    }

    pub(super) fn parse_single_pat(&mut self) -> Option<DecisionPat> {
        if self.cur().kind == TokenKind::LParen {
            let start = self.bump().span;
            let first = self.parse_single_pat()?;
            let mut alts = vec![first];
            while self.cur().kind == TokenKind::Pipe || self.cur().kind == TokenKind::Comma {
                self.bump();
                alts.push(self.parse_single_pat()?);
            }
            let end = self.expect_punct(TokenKind::RParen)?;
            return if alts.len() == 1 {
                Some(alts.into_iter().next().expect("1"))
            } else {
                Some(DecisionPat::Or(alts, start.to(end)))
            };
        }

        // Comparison pattern: `< 10`, `<= 10`, `> 10`, `>= 10`, `!= 0`
        let cmp_op = match self.cur().kind {
            TokenKind::Lt => Some(CmpPatOp::Lt),
            TokenKind::Le => Some(CmpPatOp::Le),
            TokenKind::Gt => Some(CmpPatOp::Gt),
            TokenKind::Ge => Some(CmpPatOp::Ge),
            TokenKind::BangEq => Some(CmpPatOp::Ne),
            _ => None,
        };
        if let Some(op) = cmp_op {
            let start = self.bump().span;
            let (val, end) = self.parse_signed_int("an integer bound")?;
            return Some(DecisionPat::Compare {
                op,
                val,
                span: start.to(end),
            });
        }

        // Signed integer or integer range `lo..=hi` / `lo..hi`
        if matches!(self.cur().kind, TokenKind::Int(_) | TokenKind::Minus) {
            let (lo, lo_sp) = self.parse_signed_int("an integer pattern")?;
            if matches!(self.cur().kind, TokenKind::DotDotEq | TokenKind::DotDot) {
                let inclusive = self.bump().kind == TokenKind::DotDotEq;
                let (hi, hi_sp) = self.parse_signed_int("a range upper bound")?;
                return Some(DecisionPat::Range {
                    lo,
                    hi,
                    inclusive,
                    span: lo_sp.to(hi_sp),
                });
            }
            return Some(DecisionPat::Int(lo, lo_sp));
        }

        match &self.cur().kind {
            TokenKind::Str(s) => {
                let s = s.clone();
                let sp = self.bump().span;
                Some(DecisionPat::Str(StrLit { value: s, span: sp }))
            }
            TokenKind::Ident(s) if s == "_" => Some(DecisionPat::Wildcard(self.bump().span)),
            TokenKind::Ident(s) if s == "true" => Some(DecisionPat::Bool(true, self.bump().span)),
            TokenKind::Ident(s) if s == "false" => Some(DecisionPat::Bool(false, self.bump().span)),
            TokenKind::Ident(s) if s == "Some" && self.nth(1).kind == TokenKind::LParen => {
                let start = self.bump().span;
                self.bump(); // `(`
                let inner = self.parse_single_pat()?;
                let end = self.expect_punct(TokenKind::RParen)?;
                Some(DecisionPat::Some(Box::new(inner), start.to(end)))
            }
            TokenKind::Ident(_) => {
                let id = self.parse_ident("a pattern")?;
                Some(DecisionPat::Ident(id))
            }
            _ => {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0032",
                    format!(
                        "expected a pattern in table cell, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                ));
                None
            }
        }
    }

    pub(super) fn parse_bind_decl(&mut self) -> Option<BindDecl> {
        let start = self.expect_kw("bind")?;
        let proto_id = self.parse_ident("`cli` or `json`")?;
        let protocol = match proto_id.name.as_str() {
            "cli" => BindProtocol::Cli,
            "json" => BindProtocol::Json,
            other => {
                self.diags.push(
                    Diagnostic::error(
                        "E0033",
                        format!("unknown bind protocol `{other}`"),
                        proto_id.span,
                    )
                    .help("supported protocols are `bind cli \"...\"` and `bind json \"...\"`"),
                );
                BindProtocol::Cli
            }
        };
        let cmd = self.parse_str("a command to drive")?;
        let opts = self.parse_run_opts()?;
        let mut traces = None;
        let mut steps = None;
        let mut seed = None;
        let mut end = opts.last().map(|o| o.span()).unwrap_or(cmd.span);

        if self.cur().kind == TokenKind::LBrace {
            self.bump();
            while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
                if self.at_kw("traces") {
                    let kw = self.bump().span;
                    let (n, sp) = self.parse_signed_int("a trace count")?;
                    traces = Some((n.max(1) as usize, kw.to(sp)));
                } else if self.at_kw("steps") {
                    let kw = self.bump().span;
                    let (n, sp) = self.parse_signed_int("a max step count")?;
                    steps = Some((n.max(1) as usize, kw.to(sp)));
                } else if self.at_kw("seed") {
                    let kw = self.bump().span;
                    let (n, sp) = self.parse_signed_int("a PRNG seed")?;
                    seed = Some((n as u64, kw.to(sp)));
                } else {
                    let tok = self.bump();
                    self.diags.push(
                        Diagnostic::error(
                            "E0034",
                            format!("unexpected {} in `bind` block", tok.kind.describe()),
                            tok.span,
                        )
                        .help("valid options are `traces N`, `steps N` and `seed N`"),
                    );
                }
                if self.cur().kind == TokenKind::Comma {
                    self.bump();
                }
            }
            end = self.expect_punct(TokenKind::RBrace)?;
        }

        Some(BindDecl {
            protocol,
            cmd,
            opts,
            traces,
            steps,
            seed,
            span: start.to(end),
        })
    }

    pub(super) fn parse_machine_decl(&mut self) -> Option<MachineDecl> {
        let start = self.expect_kw("machine")?;
        let name = self.parse_ident("a state machine name")?;
        self.expect_punct(TokenKind::LBrace)?;

        let mut doc = None;
        let mut state = Vec::new();
        let mut init = Vec::new();
        let mut init_span = name.span;
        let mut terminal = None;
        let mut invariants = Vec::new();
        let mut properties = Vec::new();
        let mut reachables = Vec::new();
        let mut transitions = Vec::new();
        let mut expects = Vec::new();
        let mut actions = Vec::new();
        let mut scenarios = Vec::new();
        let mut verify_cfg = None;
        let mut bind = None;

        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let before = self.pos;
            if self.at_kw("doc") {
                self.bump();
                doc = Some(self.parse_str("machine documentation")?);
            } else if self.at_kw("state") {
                self.bump();
                // Optional type name after `state` (e.g. `state Account { ... }` or `state { ... }`)
                if matches!(self.cur().kind, TokenKind::Ident(_))
                    && self.nth(1).kind == TokenKind::LBrace
                {
                    self.bump();
                }
                self.expect_punct(TokenKind::LBrace)?;
                state = self.parse_field_decls(true)?;
                self.expect_punct(TokenKind::RBrace)?;
            } else if self.at_kw("init") {
                let kw = self.bump().span;
                self.expect_punct(TokenKind::LBrace)?;
                init = self.parse_field_assignments()?;
                let r = self.expect_punct(TokenKind::RBrace)?;
                init_span = kw.to(r);
            } else if self.at_kw("terminal") {
                self.bump();
                self.expect_punct(TokenKind::LBrace)?;
                terminal = Some(self.parse_expr()?);
                self.expect_punct(TokenKind::RBrace)?;
            } else if self.at_kw("invariant") {
                invariants.push(self.parse_invariant_decl()?);
            } else if self.at_kw("reachable") {
                reachables.push(self.parse_named_pred("reachable")?);
            } else if self.at_kw("transition") {
                transitions.push(self.parse_named_pred("transition")?);
            } else if self.at_kw("property") {
                properties.push(self.parse_property_decl()?);
            } else if self.at_kw("expect") {
                expects.push(self.parse_quant_expect()?);
            } else if self.at_kw("action")
                || self.at_kw("fair")
                || self.at_kw("fault")
                || (self.at_kw("strong") && self.nth(1).kind == TokenKind::Ident("fair".into()))
            {
                actions.push(self.parse_action_decl()?);
            } else if self.at_kw("scenario") {
                scenarios.push(self.parse_scenario_decl()?);
            } else if self.at_kw("verify") {
                verify_cfg = Some(Box::new(self.parse_verify_cfg()?));
            } else if self.at_kw("bind") {
                bind = Some(self.parse_bind_decl()?);
            } else {
                let tok = self.bump();
                let mut d = Diagnostic::error(
                    "E0035",
                    format!("unexpected {} in `machine` block", tok.kind.describe()),
                    tok.span,
                );
                if let TokenKind::Ident(w) = &tok.kind {
                    if let Some(s) = suggest(w, MACHINE_ITEMS.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                }
                self.diags.push(d);
                self.recover_until_brace_or(MACHINE_ITEMS);
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
            }
        }

        let end = self.expect_punct(TokenKind::RBrace)?;
        let mods = self.parse_modifiers();
        let final_end = mods.last().map(|m| m.span()).unwrap_or(end);
        Some(MachineDecl {
            name,
            doc,
            state,
            init,
            init_span,
            terminal,
            invariants,
            properties,
            reachables,
            transitions,
            expects,
            actions,
            scenarios,
            verify_cfg,
            bind,
            mods,
            span: start.to(final_end),
        })
    }

    fn parse_scenario_decl(&mut self) -> Option<ScenarioDecl> {
        let start = self.expect_kw("scenario")?;
        let name = self.parse_ident("a scenario name")?;
        self.expect_punct(TokenKind::LBrace)?;
        let mut steps = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            if self.at_kw("call") || self.at_kw("reject") {
                let is_reject = self.at_kw("reject");
                let kw = self.bump().span;
                let action = self.parse_ident("an action name")?;
                self.expect_punct(TokenKind::LParen)?;
                let mut args = Vec::new();
                while !self.at_eof() && self.cur().kind != TokenKind::RParen {
                    let arg_name = self.parse_ident("an argument name")?;
                    self.expect_punct(TokenKind::Colon)?;
                    let val = self.parse_expr()?;
                    args.push((arg_name, val));
                    if self.cur().kind == TokenKind::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let end = self.expect_punct(TokenKind::RParen)?;
                let span = kw.to(end);
                steps.push(if is_reject {
                    ScenarioStep::Reject { action, args, span }
                } else {
                    ScenarioStep::Call { action, args, span }
                });
            } else if self.at_kw("expect") {
                let kw = self.bump().span;
                let expr = self.parse_expr()?;
                let span = kw.to(expr.span());
                steps.push(ScenarioStep::Expect { expr, span });
            } else {
                let tok = self.bump();
                self.diags.push(
                    Diagnostic::error(
                        "E0035",
                        format!("unexpected {} in `scenario` block", tok.kind.describe()),
                        tok.span,
                    )
                    .help("valid scenario steps are `call action(...)`, `reject action(...)`, and `expect <expr>`"),
                );
            }
            if self.cur().kind == TokenKind::Comma {
                self.bump();
            }
        }
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(ScenarioDecl {
            name,
            steps,
            span: start.to(end),
        })
    }

    /// Parses `{ field = expr, ... }` or `{ field: expr, ... }` assignments.
    pub(super) fn parse_field_assignments(&mut self) -> Option<Vec<(Ident, Expr)>> {
        let mut out = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let field = self.parse_ident("a state field name")?;
            if matches!(self.cur().kind, TokenKind::Colon | TokenKind::Eq) {
                self.bump();
            } else {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0010",
                    format!(
                        "expected `:` or `=` after field `{}`, found {}",
                        field.name,
                        tok.kind.describe()
                    ),
                    tok.span,
                ));
                return None;
            }
            let expr = self.parse_expr()?;
            out.push((field, expr));
            if self.cur().kind == TokenKind::Comma {
                self.bump();
            }
        }
        Some(out)
    }

    pub(super) fn parse_invariant_decl(&mut self) -> Option<InvariantDecl> {
        self.parse_named_pred("invariant")
    }

    /// `<kw> Name ["title"] { expr }`, shared by `invariant`, `reachable` and `transition`.
    pub(super) fn parse_named_pred(&mut self, kw: &str) -> Option<InvariantDecl> {
        let start = self.expect_kw(kw)?;
        let name = self.parse_ident(&format!("a `{kw}` name"))?;
        let title = if matches!(self.cur().kind, TokenKind::Str(_)) {
            Some(self.parse_str("an invariant title")?)
        } else {
            None
        };
        self.expect_punct(TokenKind::LBrace)?;
        let expr = self.parse_expr()?;
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(InvariantDecl {
            name,
            title,
            expr,
            span: start.to(end),
        })
    }

    /// `property Name ["title"] [assume { ... }] { <temporal formula> }`.
    pub(super) fn parse_property_decl(&mut self) -> Option<PropertyDecl> {
        let start = self.expect_kw("property")?;
        let name = self.parse_ident("a property name")?;
        let title = if matches!(self.cur().kind, TokenKind::Str(_)) {
            Some(self.parse_str("a property title")?)
        } else {
            None
        };
        let assumes = if self.eat_kw("assume").is_some() {
            self.parse_assume_block()?
        } else {
            Vec::new()
        };
        self.expect_punct(TokenKind::LBrace)?;
        let formula = self.parse_temporal()?;
        if !formula.has_temporal_op() {
            let tok = self.cur().clone();
            self.diags.push(
                Diagnostic::error(
                    "E0042",
                    format!(
                        "expected a temporal formula in `property {}`, found {}",
                        name.name,
                        tok.kind.describe()
                    ),
                    tok.span,
                )
                .help("write `always p`, `eventually p`, `always eventually p`, `eventually always p`, `p leads_to q`, `p until q`, `p unless q` or `possibly p`; a plain state predicate belongs in an `invariant`"),
            );
            return None;
        }
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(PropertyDecl {
            name,
            title,
            assumes,
            formula,
            span: start.to(end),
        })
    }

    fn parse_assume_block(&mut self) -> Option<Vec<FairnessOverride>> {
        self.expect_punct(TokenKind::LBrace)?;
        let mut out = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let first = self.cur().span;
            let fairness = if self.eat_kw("fair").is_some() {
                Fairness::Weak
            } else if self.eat_kw("strong").is_some() {
                self.expect_kw("fair")?;
                Fairness::Strong
            } else if self.eat_kw("fault").is_some() {
                Fairness::Fault
            } else if self.eat_kw("unfair").is_some() {
                Fairness::None
            } else {
                let tok = self.cur().clone();
                self.diags.push(
                    Diagnostic::error(
                        "E0043",
                        format!(
                            "expected `fair`, `strong fair`, `fault` or `unfair` in `assume` block, found {}",
                            tok.kind.describe()
                        ),
                        tok.span,
                    )
                    .help("example: `assume { fault crash, fair recover }`"),
                );
                return None;
            };
            let action = self.parse_ident("an action name")?;
            let span = first.to(action.span);
            out.push(FairnessOverride {
                action,
                fairness,
                span,
            });
            if self.cur().kind == TokenKind::Comma {
                self.bump();
            }
        }
        self.expect_punct(TokenKind::RBrace)?;
        Some(out)
    }

    fn at_temporal_prefix(&self) -> bool {
        self.at_kw("always") || self.at_kw("eventually") || self.at_kw("possibly")
    }

    /// True when the current `(` opens a group containing any temporal keyword.
    fn paren_has_temporal_kw(&self) -> bool {
        if self.cur().kind != TokenKind::LParen {
            return false;
        }
        let mut depth = 0usize;
        let mut i = self.pos;
        while i < self.tokens.len() {
            match &self.tokens[i].kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return false;
                    }
                }
                TokenKind::Ident(w)
                    if matches!(
                        w.as_str(),
                        "always" | "eventually" | "possibly" | "until" | "unless" | "leads_to"
                    ) =>
                {
                    return true;
                }
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_temporal(&mut self) -> Option<Temporal> {
        self.parse_temporal_imp()
    }

    fn parse_temporal_imp(&mut self) -> Option<Temporal> {
        let lhs = self.parse_temporal_or()?;
        if self.eat_kw("leads_to").is_some() {
            let rhs = self.parse_temporal_imp()?;
            return Some(Temporal::LeadsTo(Box::new(lhs), Box::new(rhs)));
        }
        if self.eat_kw("until").is_some() {
            let rhs = self.parse_temporal_imp()?;
            return Some(Temporal::Until(Box::new(lhs), Box::new(rhs)));
        }
        if self.eat_kw("unless").is_some() {
            let rhs = self.parse_temporal_imp()?;
            return Some(Temporal::Unless(Box::new(lhs), Box::new(rhs)));
        }
        if self.eat_kw("implies").is_some() || self.cur().kind == TokenKind::FatArrow {
            if self.cur().kind == TokenKind::FatArrow {
                self.bump();
            }
            let rhs = self.parse_temporal_imp()?;
            return Some(collapse_temporal_bin(BinOp::Implies, lhs, rhs));
        }
        Some(lhs)
    }

    fn parse_temporal_or(&mut self) -> Option<Temporal> {
        let mut lhs = self.parse_temporal_and()?;
        while self.at_kw("or") || self.cur().kind == TokenKind::PipePipe {
            self.bump();
            let rhs = self.parse_temporal_and()?;
            lhs = collapse_temporal_bin(BinOp::Or, lhs, rhs);
        }
        Some(lhs)
    }

    fn parse_temporal_and(&mut self) -> Option<Temporal> {
        let mut lhs = self.parse_temporal_unary()?;
        while self.at_kw("and") || self.cur().kind == TokenKind::AndAnd {
            self.bump();
            let rhs = self.parse_temporal_unary()?;
            lhs = collapse_temporal_bin(BinOp::And, lhs, rhs);
        }
        Some(lhs)
    }

    fn parse_temporal_unary(&mut self) -> Option<Temporal> {
        if self.eat_kw("always").is_some() {
            return Some(Temporal::Always(Box::new(
                self.parse_temporal_prefix_arg()?,
            )));
        }
        if self.eat_kw("eventually").is_some() {
            return Some(Temporal::Eventually(Box::new(
                self.parse_temporal_prefix_arg()?,
            )));
        }
        if self.eat_kw("possibly").is_some() {
            return Some(Temporal::Possibly(Box::new(
                self.parse_temporal_prefix_arg()?,
            )));
        }
        if (self.at_kw("not") || self.cur().kind == TokenKind::Bang)
            && (matches!(
                &self.nth(1).kind,
                TokenKind::Ident(w) if matches!(w.as_str(), "always" | "eventually" | "possibly")
            ) || (self.nth(1).kind == TokenKind::LParen && {
                let saved = self.pos;
                self.pos += 1;
                let has = self.paren_has_temporal_kw();
                self.pos = saved;
                has
            }))
        {
            self.bump();
            return Some(Temporal::Not(Box::new(self.parse_temporal_unary()?)));
        }
        if self.cur().kind == TokenKind::LParen && self.paren_has_temporal_kw() {
            self.bump();
            let inner = self.parse_temporal()?;
            self.expect_punct(TokenKind::RParen)?;
            return Some(inner);
        }
        // State-predicate atom: parse comparisons and tighter (bp >= 50) so
        // boolean connectives that combine with temporal subformulas are
        // handled at the temporal level, and pure boolean combinations fold
        // back into a single `Atom(Expr)`.
        let saved = std::mem::replace(&mut self.no_in, false);
        let e = self.parse_expr_bp(50);
        self.no_in = saved;
        Some(Temporal::Atom(e?))
    }

    fn parse_temporal_prefix_arg(&mut self) -> Option<Temporal> {
        if self.at_temporal_prefix() {
            return self.parse_temporal_unary();
        }
        if (self.at_kw("not") || self.cur().kind == TokenKind::Bang)
            && (matches!(
                &self.nth(1).kind,
                TokenKind::Ident(w) if matches!(w.as_str(), "always" | "eventually" | "possibly")
            ) || (self.nth(1).kind == TokenKind::LParen && {
                let saved = self.pos;
                self.pos += 1;
                let has = self.paren_has_temporal_kw();
                self.pos = saved;
                has
            }))
        {
            self.bump();
            return Some(Temporal::Not(Box::new(self.parse_temporal_unary()?)));
        }
        if self.cur().kind == TokenKind::LParen && self.paren_has_temporal_kw() {
            self.bump();
            let inner = self.parse_temporal()?;
            self.expect_punct(TokenKind::RParen)?;
            return Some(inner);
        }
        // Ordinary state predicate (including `and`, `or`, `implies`, `not`, `if`, `forall`),
        // which preserves `always x >= 0 and y >= 0` and `eventually a and b` as a single atom.
        Some(Temporal::Atom(self.parse_expr()?))
    }

    pub(super) fn parse_action_decl(&mut self) -> Option<ActionDecl> {
        let first = self.cur().span;
        let fairness = if self.eat_kw("fair").is_some() {
            Fairness::Weak
        } else if self.eat_kw("strong").is_some() {
            self.expect_kw("fair")?;
            Fairness::Strong
        } else if self.eat_kw("fault").is_some() {
            Fairness::Fault
        } else {
            Fairness::None
        };
        let kw = self.expect_kw("action")?;
        let start = if fairness == Fairness::None {
            kw
        } else {
            first
        };
        let name = self.parse_ident("an action name")?;
        let params = if self.cur().kind == TokenKind::LParen {
            self.parse_params()?
        } else {
            Vec::new()
        };
        let mut weight: Option<(u64, Span)> = None;
        let mut costs: Vec<(Ident, i64, Span)> = Vec::new();
        while self.at_kw("weight") || self.at_kw("cost") {
            if self.at_kw("weight") {
                let wkw = self.bump().span;
                let (n, nsp) = self.parse_signed_int("a positive transition weight")?;
                if n <= 0 {
                    self.diags.push(Diagnostic::error(
                        "E0045",
                        format!("action `weight` must be positive, found {n}"),
                        nsp,
                    ));
                }
                weight = Some((n.max(1) as u64, wkw.to(nsp)));
            } else if self.at_kw("cost") {
                let ckw = self.bump().span;
                loop {
                    let cname = self.parse_ident("a cost counter name")?;
                    self.expect_punct(TokenKind::Eq)?;
                    let (n, nsp) = self.parse_signed_int("a non-negative cost value")?;
                    if n < 0 {
                        self.diags.push(Diagnostic::error(
                            "E0045",
                            format!("cost `{}` must be non-negative, found {n}", cname.name),
                            nsp,
                        ));
                    }
                    costs.push((cname, n.max(0), ckw.to(nsp)));
                    if self.cur().kind == TokenKind::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
            }
        }
        self.expect_punct(TokenKind::LBrace)?;
        let mut require: Option<Expr> = None;
        let mut steps: Vec<StepBlock> = Vec::new();
        let mut locals: Vec<LocalDecl> = Vec::new();
        let mut ensure: Option<Expr> = None;

        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            if self.at_kw("require") {
                self.bump();
                let e = self.parse_expr()?;
                require = Some(match require {
                    None => e,
                    Some(prev) => {
                        let sp = prev.span().to(e.span());
                        Expr::Binary {
                            op: BinOp::And,
                            lhs: Box::new(prev),
                            rhs: Box::new(e),
                            span: sp,
                        }
                    }
                });
            } else if self.at_kw("step") {
                let kw = self.bump().span;
                let label = if matches!(self.cur().kind, TokenKind::Ident(_)) {
                    Some(self.parse_ident("a step label")?)
                } else {
                    None
                };
                self.expect_punct(TokenKind::LBrace)?;
                let mut choices = Vec::new();
                while self.at_kw("choose")
                    && !matches!(self.nth(1).kind, TokenKind::Eq | TokenKind::Colon)
                {
                    self.bump();
                    let var = self.parse_ident("a choice variable name")?;
                    self.expect_kw("in")?;
                    let coll = self.parse_expr()?;
                    choices.push((var, coll));
                    if self.cur().kind == TokenKind::Comma {
                        self.bump();
                    }
                }
                let await_ = if self.at_kw("await")
                    && !matches!(self.nth(1).kind, TokenKind::Eq | TokenKind::Colon)
                {
                    self.bump();
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                let assigns = self.parse_field_assignments()?;
                let end = self.expect_punct(TokenKind::RBrace)?;
                steps.push(StepBlock {
                    label,
                    choices,
                    await_,
                    assigns,
                    span: kw.to(end),
                });
            } else if self.at_kw("var") {
                let kw = self.bump().span;
                let name = self.parse_ident("a local variable name")?;
                self.expect_punct(TokenKind::Colon)?;
                let ty = self.parse_type_expr()?;
                self.expect_punct(TokenKind::Eq)?;
                let init = self.parse_expr()?;
                let span = kw.to(init.span());
                locals.push(LocalDecl {
                    name,
                    ty,
                    init,
                    span,
                });
            } else if self.at_kw("ensure") {
                self.bump();
                let e = self.parse_expr()?;
                ensure = Some(match ensure {
                    None => e,
                    Some(prev) => {
                        let sp = prev.span().to(e.span());
                        Expr::Binary {
                            op: BinOp::And,
                            lhs: Box::new(prev),
                            rhs: Box::new(e),
                            span: sp,
                        }
                    }
                });
            } else {
                let tok = self.bump();
                self.diags.push(
                    Diagnostic::error(
                        "E0036",
                        format!("unexpected {} in `action` block", tok.kind.describe()),
                        tok.span,
                    )
                    .help("actions contain `var x: T = e`, `require <expr>`, `step [label] { ... }` and `ensure <expr>`"),
                );
                self.recover_until_brace_or(&["require", "step", "ensure", "var"]);
            }
        }
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(ActionDecl {
            name,
            fairness,
            params,
            weight,
            costs,
            locals,
            require,
            steps,
            ensure,
            span: start.to(end),
        })
    }

    fn parse_quant_expect(&mut self) -> Option<QuantExpectDecl> {
        let start = self.expect_kw("expect")?;
        let metric = if self.eat_kw("prob").is_some() {
            self.expect_punct(TokenKind::LParen)?;
            let pred = self.parse_expr()?;
            self.expect_punct(TokenKind::RParen)?;
            QuantMetric::Prob(pred)
        } else if self.eat_kw("cost").is_some() {
            self.expect_punct(TokenKind::LParen)?;
            let counter = self.parse_ident("a cost counter name")?;
            let percentile = if self.cur().kind == TokenKind::Comma {
                self.bump();
                let p = self.parse_ident("a percentile such as `p50`, `p90`, `p95`, `p99`")?;
                let parsed = p
                    .name
                    .strip_prefix('p')
                    .and_then(|d| d.parse::<u8>().ok())
                    .filter(|&v| (1..=99).contains(&v));
                match parsed {
                    Some(v) => Some(v),
                    None => {
                        self.diags.push(Diagnostic::error(
                            "E0045",
                            format!(
                                "invalid percentile `{}`; expected `p50`, `p90`, `p95` or `p99`",
                                p.name
                            ),
                            p.span,
                        ));
                        return None;
                    }
                }
            } else {
                None
            };
            self.expect_punct(TokenKind::RParen)?;
            QuantMetric::Cost {
                counter,
                percentile,
            }
        } else {
            let tok = self.cur().clone();
            self.diags.push(
                Diagnostic::error(
                    "E0045",
                    format!(
                        "expected `prob(...)` or `cost(...)` after `expect`, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                )
                .help("examples: `expect prob(status == Done) >= 0.99`, `expect cost(latency, p95) <= 200`"),
            );
            return None;
        };

        let cmp = match self.cur().kind {
            TokenKind::Lt => {
                self.bump();
                QuantCmp::Lt
            }
            TokenKind::Le => {
                self.bump();
                QuantCmp::Le
            }
            TokenKind::Gt => {
                self.bump();
                QuantCmp::Gt
            }
            TokenKind::Ge => {
                self.bump();
                QuantCmp::Ge
            }
            TokenKind::EqEq => {
                self.bump();
                QuantCmp::Eq
            }
            _ => {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0045",
                    format!(
                        "expected `<`, `<=`, `>`, `>=` or `==`, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                ));
                return None;
            }
        };

        let (bound, bound_text, end) = self.parse_quant_number()?;
        Some(QuantExpectDecl {
            metric,
            cmp,
            bound,
            bound_text,
            span: start.to(end),
        })
    }

    /// Parses a numeric bound: `0.99`, `99%`, `99 / 100`, or `60`.
    fn parse_quant_number(&mut self) -> Option<(f64, String, Span)> {
        let (whole, sp) = self.parse_signed_int("a number")?;
        if self.cur().kind == TokenKind::Dot {
            let dot = self.bump().span;
            if let TokenKind::Int(frac) = self.cur().kind {
                let fsp = self.bump().span;
                let frac_str = &self.src[fsp.start..fsp.end];
                let text = format!("{whole}.{frac_str}");
                let val = text.parse::<f64>().unwrap_or(whole as f64);
                let _ = (dot, frac);
                if self.cur().kind == TokenKind::Percent {
                    let psp = self.bump().span;
                    return Some((val / 100.0, format!("{text}%"), sp.to(psp)));
                }
                return Some((val, text, sp.to(fsp)));
            }
            self.diags.push(Diagnostic::error(
                "E0045",
                "expected digits after decimal point",
                dot,
            ));
            return None;
        }
        if self.cur().kind == TokenKind::Percent {
            let psp = self.bump().span;
            return Some((whole as f64 / 100.0, format!("{whole}%"), sp.to(psp)));
        }
        if self.cur().kind == TokenKind::Slash {
            self.bump();
            let (den, dsp) = self.parse_signed_int("a positive denominator")?;
            if den <= 0 {
                self.diags.push(Diagnostic::error(
                    "E0045",
                    format!("denominator must be positive, found {den}"),
                    dsp,
                ));
                return None;
            }
            return Some((
                whole as f64 / den as f64,
                format!("{whole} / {den}"),
                sp.to(dsp),
            ));
        }
        Some((whole as f64, whole.to_string(), sp))
    }

    pub(super) fn parse_verify_cfg(&mut self) -> Option<VerifyCfg> {
        let start = self.expect_kw("verify")?;
        self.expect_punct(TokenKind::LBrace)?;
        let mut depth = None;
        let mut max_states = None;
        let mut deadlocks = None;
        let mut reachability = None;
        let mut threads = None;
        let mut crashes = None;

        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            if self.at_kw("depth") {
                let kw = self.bump().span;
                let (n, sp) = self.parse_signed_int("a search depth")?;
                depth = Some((n.max(1) as usize, kw.to(sp)));
            } else if self.at_kw("max_states") {
                let kw = self.bump().span;
                let (n, sp) = self.parse_signed_int("a max state count")?;
                max_states = Some((n.max(1) as usize, kw.to(sp)));
            } else if self.at_kw("deadlocks") || self.at_kw("check_deadlocks") {
                let kw = self.bump().span;
                let (b, sp) = self.parse_bool_lit()?;
                deadlocks = Some((b, kw.to(sp)));
            } else if self.at_kw("reachability") || self.at_kw("check_reachability") {
                let kw = self.bump().span;
                let (b, sp) = self.parse_bool_lit()?;
                reachability = Some((b, kw.to(sp)));
            } else if self.at_kw("threads") {
                let kw = self.bump().span;
                let (n, sp) = self.parse_signed_int("a thread count")?;
                threads = Some((n.max(1) as usize, kw.to(sp)));
            } else if self.at_kw("crashes") {
                let kw = self.bump().span;
                let (b, sp) = self.parse_bool_lit()?;
                crashes = Some((b, kw.to(sp)));
            } else {
                let tok = self.bump();
                self.diags.push(
                    Diagnostic::error(
                        "E0037",
                        format!("unexpected {} in `verify` block", tok.kind.describe()),
                        tok.span,
                    )
                    .help("valid options: `depth N`, `max_states N`, `deadlocks true|false`, `reachability true|false`, `threads N`, `crashes true|false`"),
                );
            }
            if self.cur().kind == TokenKind::Comma {
                self.bump();
            }
        }
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(VerifyCfg {
            depth,
            max_states,
            deadlocks,
            reachability,
            threads,
            crashes,
            span: start.to(end),
        })
    }

    pub(super) fn parse_bool_lit(&mut self) -> Option<(bool, Span)> {
        if let Some(sp) = self.eat_kw("true") {
            Some((true, sp))
        } else if let Some(sp) = self.eat_kw("false") {
            Some((false, sp))
        } else {
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0038",
                format!("expected `true` or `false`, found {}", tok.kind.describe()),
                tok.span,
            ));
            None
        }
    }

    // ========================================================================
    // Pratt Expression Parser (First-Order Logic + Pure Functional Specs)
    // ========================================================================
}

/// Fold pure-boolean temporal connectives of two plain state predicates back
/// into one `Temporal::Atom(Expr)`, keeping safety invariants and existing
/// specs compact.
fn collapse_temporal_bin(op: BinOp, lhs: Temporal, rhs: Temporal) -> Temporal {
    match (lhs, rhs) {
        (Temporal::Atom(a), Temporal::Atom(b)) => {
            let span = a.span().to(b.span());
            Temporal::Atom(Expr::Binary {
                op,
                lhs: Box::new(a),
                rhs: Box::new(b),
                span,
            })
        }
        (a, b) => match op {
            BinOp::And => Temporal::And(Box::new(a), Box::new(b)),
            BinOp::Or => Temporal::Or(Box::new(a), Box::new(b)),
            BinOp::Implies => Temporal::Implies(Box::new(a), Box::new(b)),
            _ => unreachable!(),
        },
    }
}
