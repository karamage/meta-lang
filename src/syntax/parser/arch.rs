//! Architecture & reasoning constructs: `adr`, `component`, `waive`,
//! `lock symbol`, and `lock label`.

use super::*;

const ADR_ITEMS: &[&str] = &["statement", "rationale", "reject", "governs", "status"];
const COMPONENT_ITEMS: &[&str] = &[
    "doc",
    "statement",
    "parent",
    "external",
    "internal",
    "visibility",
    "owns",
    "packages",
    "uses",
    "forbids",
    "lock",
    "verified_by",
];
const WAIVE_ITEMS: &[&str] = &["reason", "expires", "until"];

impl Parser<'_> {
    pub(super) fn parse_id_list(&mut self, what: &str) -> Option<Vec<Ident>> {
        let mut out = vec![self.parse_hyphenated_ident(what)?];
        while self.cur().kind == TokenKind::Comma {
            self.bump();
            if self.cur().kind == TokenKind::RBrace {
                break;
            }
            out.push(self.parse_hyphenated_ident(what)?);
        }
        Some(out)
    }

    pub(super) fn parse_adr(&mut self) -> Option<AdrDecl> {
        let start = self.expect_kw("adr")?;
        let id = self.parse_hyphenated_ident("an ADR id (e.g. `LAYERED_COMPILER`)")?;
        let title = self.parse_str("an ADR title")?;
        self.expect_punct(TokenKind::LBrace)?;

        let mut statement = None;
        let mut rationale = None;
        let mut rejected = Vec::new();
        let mut governs = Vec::new();
        let mut status = None;

        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let before = self.pos;
            if self.eat_kw("statement").is_some() {
                statement = self.parse_str("a decision statement");
            } else if self.eat_kw("rationale").is_some() {
                rationale = self.parse_str("a decision rationale");
            } else if let Some(kw) = self.eat_kw("reject") {
                if let (Some(slug), Some(reason)) = (
                    self.parse_hyphenated_ident("a rejected alternative slug"),
                    self.parse_str("why this alternative was rejected"),
                ) {
                    let sp = kw.to(reason.span);
                    rejected.push((slug, reason, sp));
                }
            } else if self.eat_kw("governs").is_some() {
                if let Some(ids) = self.parse_id_list("a component or requirement id") {
                    governs.extend(ids);
                }
            } else if self.eat_kw("status").is_some() {
                status = self.parse_ident("an ADR status (`active` or `challenged`)");
            } else {
                let tok = self.bump();
                let mut d = Diagnostic::error(
                    "E0050",
                    format!("unexpected {} in `adr` block", tok.kind.describe()),
                    tok.span,
                );
                if let TokenKind::Ident(w) = &tok.kind {
                    if let Some(s) = suggest(w, ADR_ITEMS.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                }
                self.diags.push(d);
                self.recover_until_brace_or(ADR_ITEMS);
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
            }
        }
        let end = self
            .expect_punct(TokenKind::RBrace)
            .unwrap_or_else(|| self.prev_span());
        Some(AdrDecl {
            id,
            title,
            statement,
            rationale,
            rejected,
            governs,
            status,
            span: start.to(end),
        })
    }

    pub(super) fn parse_component(&mut self) -> Option<ComponentDecl> {
        let start = self.expect_kw("component")?;
        let id = self.parse_hyphenated_ident("a component id")?;
        let title = if matches!(self.cur().kind, TokenKind::Str(_)) {
            Some(self.parse_str("a component title")?)
        } else {
            None
        };
        self.expect_punct(TokenKind::LBrace)?;

        let mut doc = None;
        let mut parent = None;
        let mut external = false;
        let mut internal = false;
        let mut owns = Vec::new();
        let mut packages = Vec::new();
        let mut uses = Vec::new();
        let mut forbids = Vec::new();
        let mut lock_symbols = Vec::new();
        let mut lock_labels = Vec::new();
        let mut verified_by = Vec::new();

        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let before = self.pos;
            if self.eat_kw("doc").is_some() || self.eat_kw("statement").is_some() {
                doc = self.parse_str("component documentation");
            } else if self.eat_kw("parent").is_some() {
                parent = self.parse_hyphenated_ident("a parent component id");
            } else if self.eat_kw("external").is_some() {
                external = true;
            } else if self.eat_kw("internal").is_some() {
                internal = true;
            } else if self.eat_kw("visibility").is_some() {
                if let Some(vis) = self.parse_ident("a visibility (`public` or `internal`)") {
                    if vis.name == "internal" {
                        internal = true;
                    } else if vis.name == "public" {
                        internal = false;
                    } else {
                        self.diags.push(
                            Diagnostic::error(
                                "E0047",
                                format!("unknown component visibility `{}`", vis.name),
                                vis.span,
                            )
                            .help("expected `public` or `internal`"),
                        );
                    }
                }
            } else if self.eat_kw("owns").is_some() {
                if let Some(vs) = self.parse_value_list() {
                    owns.extend(vs);
                }
            } else if self.eat_kw("packages").is_some() {
                if let Some(vs) = self.parse_value_list() {
                    packages.extend(vs);
                }
            } else if self.eat_kw("uses").is_some() {
                if let Some(ids) = self.parse_id_list("a component id") {
                    uses.extend(ids);
                }
            } else if let Some(kw) = self.eat_kw("forbids") {
                if let Some(targets) = self.parse_id_list("a forbidden component id") {
                    let mut per = Vec::new();
                    let mut reason = None;
                    loop {
                        if self.eat_kw("per").is_some() {
                            if let Some(ids) = self.parse_id_list("an ADR id") {
                                per.extend(ids);
                            }
                        } else if self.eat_kw("reason").is_some() {
                            reason = self.parse_str("a forbid reason");
                        } else {
                            break;
                        }
                    }
                    let end = self.prev_span();
                    forbids.push(ForbidDecl {
                        targets,
                        per,
                        reason,
                        span: kw.to(end),
                    });
                }
            } else if let Some(kw) = self.eat_kw("lock") {
                if self.eat_kw("symbol").is_some() {
                    if let Some(symbol) = self.parse_str("a symbol name") {
                        let file = if self.eat_kw("in").is_some() {
                            self.parse_value()
                        } else {
                            None
                        };
                        let end = self.prev_span();
                        lock_symbols.push(LockSymbolDecl {
                            symbol,
                            file,
                            span: kw.to(end),
                        });
                    }
                } else if self.eat_kw("label").is_some() {
                    if let Some(tag) = self.parse_str("a `@meta-label` tag") {
                        lock_labels.push(tag);
                    }
                } else {
                    let tok = self.cur().clone();
                    self.diags.push(
                        Diagnostic::error(
                            "E0046",
                            format!(
                                "expected `symbol` or `label` after `lock`, found {}",
                                tok.kind.describe()
                            ),
                            tok.span,
                        )
                        .help("write `lock symbol \"fn_name\" in \"src/file.rs\"` or `lock label \"tag\"`"),
                    );
                }
            } else if self.eat_kw("verified_by").is_some() {
                if let Some(vs) = self.parse_value_list() {
                    verified_by.extend(vs);
                }
            } else {
                let tok = self.bump();
                let mut d = Diagnostic::error(
                    "E0047",
                    format!("unexpected {} in `component` block", tok.kind.describe()),
                    tok.span,
                );
                if let TokenKind::Ident(w) = &tok.kind {
                    if let Some(s) = suggest(w, COMPONENT_ITEMS.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                }
                self.diags.push(d);
                self.recover_until_brace_or(COMPONENT_ITEMS);
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
            }
        }
        let end = self
            .expect_punct(TokenKind::RBrace)
            .unwrap_or_else(|| self.prev_span());
        Some(ComponentDecl {
            id,
            title,
            doc,
            parent,
            external,
            internal,
            owns,
            packages,
            uses,
            forbids,
            lock_symbols,
            lock_labels,
            verified_by,
            span: start.to(end),
        })
    }

    pub(super) fn parse_waive(&mut self) -> Option<WaiveDecl> {
        let start = self.expect_kw("waive")?;
        let target = self.parse_str("a waived requirement or component id")?;
        let scope = if self.eat_kw("in").is_some() {
            self.parse_value()
        } else {
            None
        };
        self.expect_punct(TokenKind::LBrace)?;
        let mut reason = None;
        let mut expires = None;
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let before = self.pos;
            if self.eat_kw("reason").is_some() {
                reason = self.parse_str("a waiver justification");
            } else if self.eat_kw("expires").is_some() || self.eat_kw("until").is_some() {
                expires = self.parse_str("an expiration date (YYYY-MM-DD)");
            } else {
                let tok = self.bump();
                let mut d = Diagnostic::error(
                    "E0048",
                    format!("unexpected {} in `waive` block", tok.kind.describe()),
                    tok.span,
                );
                if let TokenKind::Ident(w) = &tok.kind {
                    if let Some(s) = suggest(w, WAIVE_ITEMS.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                }
                self.diags.push(d);
                self.recover_until_brace_or(WAIVE_ITEMS);
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
            }
        }
        let end = self
            .expect_punct(TokenKind::RBrace)
            .unwrap_or_else(|| self.prev_span());
        let reason = match reason {
            Some(r) => r,
            None => {
                self.diags.push(
                    Diagnostic::error(
                        "E0049",
                        "`waive` block requires a `reason \"...\"`",
                        start.to(end),
                    )
                    .help("explain why this temporary exception exists"),
                );
                StrLit {
                    value: String::new(),
                    span: start.to(end),
                }
            }
        };
        Some(WaiveDecl {
            target,
            scope,
            reason,
            expires,
            span: start.to(end),
        })
    }

    pub(super) fn parse_lock_check(&mut self) -> Option<CheckKind> {
        self.expect_kw("lock")?;
        if self.eat_kw("symbol").is_some() {
            let symbol = self.parse_str("a symbol name")?;
            let file = if self.eat_kw("in").is_some() {
                Some(self.parse_value()?)
            } else {
                None
            };
            Some(CheckKind::LockSymbol { symbol, file })
        } else if self.eat_kw("label").is_some() {
            let tag = self.parse_str("a `@meta-label` tag")?;
            Some(CheckKind::LockLabel { tag })
        } else {
            let tok = self.cur().clone();
            self.diags.push(
                Diagnostic::error(
                    "E0046",
                    format!(
                        "expected `symbol` or `label` after `lock`, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                )
                .help("write `lock symbol \"fn_name\" in \"src/file.rs\"` or `lock label \"tag\"`"),
            );
            None
        }
    }
}
