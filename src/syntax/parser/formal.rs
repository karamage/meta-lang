//! Types, functions, laws, decision tables and state machines.

use super::*;

impl Parser<'_> {
    pub(super) fn parse_type_decl(&mut self) -> Option<TypeDecl> {
        let start = self.expect_kw("type")?;
        let name = self.parse_ident("a type name")?;
        if self.cur().kind == TokenKind::LBrace {
            self.bump();
            let fields = self.parse_field_decls()?;
            let end = self.expect_punct(TokenKind::RBrace)?;
            return Some(TypeDecl {
                name,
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
                def: TypeDef::Enum(variants),
                span: start.to(end),
            });
        }
        let ty = self.parse_type_expr()?;
        let end = ty.span();
        Some(TypeDecl {
            name,
            def: TypeDef::Alias(ty),
            span: start.to(end),
        })
    }

    pub(super) fn parse_field_decls(&mut self) -> Option<Vec<FieldDecl>> {
        let mut fields = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let f_name = self.parse_ident("a field name")?;
            self.expect_punct(TokenKind::Colon)?;
            let ty = self.parse_type_expr()?;
            let span = f_name.span.to(ty.span());
            fields.push(FieldDecl {
                name: f_name,
                ty,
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
        let mut actions = Vec::new();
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
                state = self.parse_field_decls()?;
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
            } else if self.at_kw("action")
                || self.at_kw("fair")
                || self.at_kw("fault")
                || (self.at_kw("strong") && self.nth(1).kind == TokenKind::Ident("fair".into()))
            {
                actions.push(self.parse_action_decl()?);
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
            actions,
            verify_cfg,
            bind,
            mods,
            span: start.to(final_end),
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

    /// `property Name ["title"] { always eventually p }` and the other temporal forms.
    pub(super) fn parse_property_decl(&mut self) -> Option<PropertyDecl> {
        let start = self.expect_kw("property")?;
        let name = self.parse_ident("a property name")?;
        let title = if matches!(self.cur().kind, TokenKind::Str(_)) {
            Some(self.parse_str("a property title")?)
        } else {
            None
        };
        self.expect_punct(TokenKind::LBrace)?;
        let formula = if self.eat_kw("always").is_some() {
            if self.eat_kw("eventually").is_some() {
                Temporal::AlwaysEventually(self.parse_expr()?)
            } else {
                Temporal::Always(self.parse_expr()?)
            }
        } else if self.eat_kw("eventually").is_some() {
            if self.eat_kw("always").is_some() {
                Temporal::EventuallyAlways(self.parse_expr()?)
            } else {
                Temporal::Eventually(self.parse_expr()?)
            }
        } else {
            let lhs = self.parse_expr()?;
            if self.eat_kw("leads_to").is_some() {
                Temporal::LeadsTo(lhs, self.parse_expr()?)
            } else {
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
                    .help("write `always p`, `eventually p`, `always eventually p`, `eventually always p` or `p leads_to q`; a plain state predicate belongs in an `invariant`"),
                );
                return None;
            }
        };
        let end = self.expect_punct(TokenKind::RBrace)?;
        Some(PropertyDecl {
            name,
            title,
            formula,
            span: start.to(end),
        })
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
            locals,
            require,
            steps,
            ensure,
            span: start.to(end),
        })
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
