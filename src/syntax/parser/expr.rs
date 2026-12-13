//! Pratt parser for the expression language.

use super::*;

impl Parser<'_> {
    pub(crate) fn parse_expr(&mut self) -> Option<Expr> {
        let saved_in = std::mem::replace(&mut self.no_in, false);
        let saved_fa = std::mem::replace(&mut self.no_fat_arrow, false);
        let e = self.parse_expr_bp(0);
        self.no_in = saved_in;
        self.no_fat_arrow = saved_fa;
        e
    }

    pub(super) fn parse_expr_bp(&mut self, min_bp: u8) -> Option<Expr> {
        let mut lhs = self.parse_prefix_expr()?;

        loop {
            // Postfix operators: `.field`, `[index]`, `with { ... }`
            if self.cur().kind == TokenKind::Dot {
                if 100 < min_bp {
                    break;
                }
                self.bump();
                let field = self.parse_ident("a field name")?;
                let span = lhs.span().to(field.span);
                lhs = Expr::Field {
                    base: Box::new(lhs),
                    field,
                    span,
                };
                continue;
            }
            if self.cur().kind == TokenKind::LBracket
                && self.cur().line == self.tokens[self.pos - 1].line
            {
                if 100 < min_bp {
                    break;
                }
                self.bump();
                let idx = self.parse_expr()?;
                let end = self.expect_punct(TokenKind::RBracket)?;
                let span = lhs.span().to(end);
                lhs = Expr::Index {
                    base: Box::new(lhs),
                    index: Box::new(idx),
                    span,
                };
                continue;
            }
            if self.at_kw("with") && self.nth(1).kind == TokenKind::LBrace {
                if 95 < min_bp {
                    break;
                }
                self.bump(); // `with`
                self.bump(); // `{`
                let updates = self.parse_field_assignments()?;
                let end = self.expect_punct(TokenKind::RBrace)?;
                let span = lhs.span().to(end);
                lhs = Expr::With {
                    base: Box::new(lhs),
                    updates,
                    span,
                };
                continue;
            }

            // Range operators `..` and `..=` (bp 60)
            if matches!(self.cur().kind, TokenKind::DotDot | TokenKind::DotDotEq) {
                if 60 < min_bp {
                    break;
                }
                let inclusive = self.bump().kind == TokenKind::DotDotEq;
                let rhs = self.parse_expr_bp(61)?;
                let span = lhs.span().to(rhs.span());
                lhs = Expr::Range {
                    lo: Box::new(lhs),
                    hi: Box::new(rhs),
                    inclusive,
                    span,
                };
                continue;
            }

            // Binary infix operators
            let Some((op, l_bp, r_bp, tok_count)) = self.peek_infix_op() else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            for _ in 0..tok_count {
                self.bump();
            }
            let rhs = self.parse_expr_bp(r_bp)?;
            let span = lhs.span().to(rhs.span());
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span,
            };
        }

        Some(lhs)
    }

    pub(super) fn peek_infix_op(&self) -> Option<(BinOp, u8, u8, usize)> {
        match &self.cur().kind {
            TokenKind::IffArrow => Some((BinOp::Iff, 10, 11, 1)),
            TokenKind::Ident(s) if s == "iff" => Some((BinOp::Iff, 10, 11, 1)),
            // Right-associative logical implication: `A implies B implies C` == `A => (B => C)`
            TokenKind::FatArrow if !self.no_fat_arrow => Some((BinOp::Implies, 20, 20, 1)),
            TokenKind::Ident(s) if s == "implies" => Some((BinOp::Implies, 20, 20, 1)),
            TokenKind::PipePipe => Some((BinOp::Or, 30, 31, 1)),
            TokenKind::Ident(s) if s == "or" => Some((BinOp::Or, 30, 31, 1)),
            TokenKind::AndAnd => Some((BinOp::And, 40, 41, 1)),
            TokenKind::Ident(s) if s == "and" => Some((BinOp::And, 40, 41, 1)),
            TokenKind::EqEq => Some((BinOp::Eq, 50, 51, 1)),
            TokenKind::BangEq => Some((BinOp::Ne, 50, 51, 1)),
            TokenKind::Lt => Some((BinOp::Lt, 50, 51, 1)),
            TokenKind::Le => Some((BinOp::Le, 50, 51, 1)),
            TokenKind::Gt => Some((BinOp::Gt, 50, 51, 1)),
            TokenKind::Ge => Some((BinOp::Ge, 50, 51, 1)),
            TokenKind::Ident(s) if s == "in" && !self.no_in => Some((BinOp::In, 50, 51, 1)),
            TokenKind::Ident(s)
                if s == "not"
                    && !self.no_in
                    && matches!(&self.nth(1).kind, TokenKind::Ident(w) if w == "in") =>
            {
                Some((BinOp::NotIn, 50, 51, 2))
            }
            TokenKind::Plus => Some((BinOp::Add, 70, 71, 1)),
            TokenKind::Minus => Some((BinOp::Sub, 70, 71, 1)),
            TokenKind::Star => Some((BinOp::Mul, 80, 81, 1)),
            TokenKind::Slash => Some((BinOp::Div, 80, 81, 1)),
            TokenKind::Percent => Some((BinOp::Rem, 80, 81, 1)),
            _ => None,
        }
    }

    pub(super) fn parse_prefix_expr(&mut self) -> Option<Expr> {
        if self.cur().kind == TokenKind::Minus {
            let start = self.bump().span;
            let expr = self.parse_expr_bp(90)?;
            let span = start.to(expr.span());
            return Some(Expr::Unary {
                op: UnaryOp::Neg,
                expr: Box::new(expr),
                span,
            });
        }
        if self.cur().kind == TokenKind::Bang || self.at_kw("not") {
            let start = self.bump().span;
            let expr = self.parse_expr_bp(90)?;
            let span = start.to(expr.span());
            return Some(Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(expr),
                span,
            });
        }
        if self.at_kw("if") {
            let start = self.bump().span;
            let cond = self.parse_expr()?;
            self.expect_kw("then")?;
            let then_branch = self.parse_expr()?;
            self.expect_kw("else")?;
            let else_branch = self.parse_expr()?;
            let span = start.to(else_branch.span());
            return Some(Expr::If {
                cond: Box::new(cond),
                then_branch: Box::new(then_branch),
                else_branch: Box::new(else_branch),
                span,
            });
        }
        if self.at_kw("let") {
            let start = self.bump().span;
            let name = self.parse_ident("a local binding name")?;
            self.expect_punct(TokenKind::Eq)?;
            let saved = std::mem::replace(&mut self.no_in, true);
            let value = self.parse_expr_bp(0);
            self.no_in = saved;
            let value = value?;
            self.expect_kw("in")?;
            let body = self.parse_expr()?;
            let span = start.to(body.span());
            return Some(Expr::LetIn {
                name,
                value: Box::new(value),
                body: Box::new(body),
                span,
            });
        }
        if self.at_kw("forall") || self.at_kw("exists") {
            let kind = if self.at_kw("forall") {
                QuantKind::Forall
            } else {
                QuantKind::Exists
            };
            let start = self.bump().span;
            let mut bindings = Vec::new();
            loop {
                let b_name = self.parse_ident("a quantifier variable")?;
                self.expect_kw("in")?;
                let dom_expr = self.parse_expr_bp(55)?;
                let b_span = b_name.span.to(dom_expr.span());
                let domain = match dom_expr {
                    Expr::Var(ref id)
                        if id
                            .name
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_uppercase()) =>
                    {
                        QuantDomain::Type(TypeExpr::Named(id.clone()))
                    }
                    other => QuantDomain::Expr(other),
                };
                bindings.push(QuantBind {
                    name: b_name,
                    domain,
                    span: b_span,
                });
                if self.cur().kind == TokenKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct(TokenKind::Colon)?;
            let body = self.parse_expr()?;
            let span = start.to(body.span());
            return Some(Expr::Quantifier {
                kind,
                bindings,
                body: Box::new(body),
                span,
            });
        }
        if self.at_kw("match") {
            let start = self.bump().span;
            let scrutinee = self.parse_expr()?;
            self.expect_punct(TokenKind::LBrace)?;
            let mut arms = Vec::new();
            while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
                let pat = self.parse_decision_cell_pat()?;
                self.expect_punct(TokenKind::FatArrow)?;
                let body = self.parse_expr()?;
                let span = pat.span().to(body.span());
                arms.push(MatchArm { pat, body, span });
                if self.cur().kind == TokenKind::Comma {
                    self.bump();
                }
            }
            let end = self.expect_punct(TokenKind::RBrace)?;
            return Some(Expr::Match {
                scrutinee: Box::new(scrutinee),
                arms,
                span: start.to(end),
            });
        }

        match &self.cur().kind {
            TokenKind::Int(n) => {
                let n = *n;
                let sp = self.bump().span;
                Some(Expr::Int(n, sp))
            }
            TokenKind::Str(s) => {
                let s = s.clone();
                let sp = self.bump().span;
                Some(Expr::Str(StrLit { value: s, span: sp }))
            }
            TokenKind::LParen => {
                self.bump();
                let e = self.parse_expr()?;
                self.expect_punct(TokenKind::RParen)?;
                Some(e)
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                let mut items = Vec::new();
                while !self.at_eof() && self.cur().kind != TokenKind::RBracket {
                    items.push(self.parse_expr()?);
                    if self.cur().kind == TokenKind::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let end = self.expect_punct(TokenKind::RBracket)?;
                Some(Expr::List(items, start.to(end)))
            }
            TokenKind::LBrace => {
                // Distinguish empty map `{=>}`, anonymous record `{ field: expr }`,
                // map `{ k => v, ... }`, and set `{ e1, e2 }`.
                if self.nth(1).kind == TokenKind::FatArrow && self.nth(2).kind == TokenKind::RBrace
                {
                    let start = self.bump().span;
                    self.bump(); // `=>`
                    let end = self.bump().span; // `}`
                    Some(Expr::Map(Vec::new(), start.to(end)))
                } else if matches!(self.nth(1).kind, TokenKind::Ident(_))
                    && self.nth(2).kind == TokenKind::Colon
                {
                    let start = self.bump().span;
                    let fields = self.parse_field_assignments()?;
                    let end = self.expect_punct(TokenKind::RBrace)?;
                    Some(Expr::Record {
                        ty: None,
                        fields,
                        span: start.to(end),
                    })
                } else {
                    let start = self.bump().span;
                    if self.cur().kind == TokenKind::RBrace {
                        let end = self.bump().span;
                        return Some(Expr::Set(Vec::new(), start.to(end)));
                    }
                    let saved_fa = std::mem::replace(&mut self.no_fat_arrow, true);
                    let first = self.parse_expr_bp(0);
                    self.no_fat_arrow = saved_fa;
                    let first = first?;
                    if self.cur().kind == TokenKind::FatArrow {
                        self.bump();
                        let first_v = self.parse_expr()?;
                        let mut entries = vec![(first, first_v)];
                        while self.cur().kind == TokenKind::Comma {
                            self.bump();
                            if self.cur().kind == TokenKind::RBrace {
                                break;
                            }
                            let saved_fa = std::mem::replace(&mut self.no_fat_arrow, true);
                            let k = self.parse_expr_bp(0);
                            self.no_fat_arrow = saved_fa;
                            let k = k?;
                            self.expect_punct(TokenKind::FatArrow)?;
                            let v = self.parse_expr()?;
                            entries.push((k, v));
                        }
                        let end = self.expect_punct(TokenKind::RBrace)?;
                        Some(Expr::Map(entries, start.to(end)))
                    } else {
                        let mut items = vec![first];
                        while self.cur().kind == TokenKind::Comma {
                            self.bump();
                            if self.cur().kind == TokenKind::RBrace {
                                break;
                            }
                            items.push(self.parse_expr()?);
                        }
                        let end = self.expect_punct(TokenKind::RBrace)?;
                        Some(Expr::Set(items, start.to(end)))
                    }
                }
            }
            TokenKind::Ident(s) if s == "true" => Some(Expr::Bool(true, self.bump().span)),
            TokenKind::Ident(s) if s == "false" => Some(Expr::Bool(false, self.bump().span)),
            TokenKind::Ident(_) => {
                let id = self.parse_ident("an identifier")?;
                // Function / constructor call: `foo(a, b)`
                if self.cur().kind == TokenKind::LParen {
                    self.bump();
                    let mut args = Vec::new();
                    while !self.at_eof() && self.cur().kind != TokenKind::RParen {
                        args.push(self.parse_expr()?);
                        if self.cur().kind == TokenKind::Comma {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let end = self.expect_punct(TokenKind::RParen)?;
                    return Some(Expr::Call {
                        span: id.span.to(end),
                        func: id,
                        args,
                    });
                }
                // Named record literal: `TypeName { field: expr, ... }`
                if id
                    .name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase())
                    && self.cur().kind == TokenKind::LBrace
                    && matches!(self.nth(1).kind, TokenKind::Ident(_))
                    && self.nth(2).kind == TokenKind::Colon
                {
                    self.bump(); // `{`
                    let fields = self.parse_field_assignments()?;
                    let end = self.expect_punct(TokenKind::RBrace)?;
                    return Some(Expr::Record {
                        span: id.span.to(end),
                        ty: Some(id),
                        fields,
                    });
                }
                Some(Expr::Var(id))
            }
            _ => {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0039",
                    format!("expected an expression, found {}", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }

    // ========================================================================
    // Static, Architecture, JSON & Command Gate Checks
    // ========================================================================
}

/// Parsed explicit action invocation: `action(k1: expr1, ...)` with optional
/// `[c1=expr1, ...]` choice bindings.
#[derive(Clone, Debug)]
pub struct ParsedActionCall {
    pub action: String,
    pub args: Vec<(String, Expr)>,
    pub choices: Vec<(String, Expr)>,
}

/// Parse a standalone expression string using the full expression parser.
pub fn parse_expr_str(src: &str) -> Result<Expr, Vec<Diagnostic>> {
    let lexed = lex(src);
    let mut p = Parser {
        src,
        tokens: lexed.tokens,
        pos: 0,
        diags: lexed.diagnostics,
        no_in: false,
        no_fat_arrow: false,
    };
    let expr = p.parse_expr();
    if !p.at_eof() {
        let tok = p.cur().clone();
        p.diags.push(Diagnostic::error(
            "E0039",
            format!("unexpected trailing token {}", tok.kind.describe()),
            tok.span,
        ));
    }
    if p.diags.iter().any(Diagnostic::is_error) {
        return Err(p.diags);
    }
    expr.ok_or(p.diags)
}

/// Parse an explicit action call such as `pick(x: 8)` or `step_act(a: 1) [k=2]`.
/// Returns `Ok(None)` for bare names/prefixes without `(...)` (e.g. `deposit`)
/// or multi-step labels containing `.` or `crashes` so guided prefix matching
/// continues to work.
pub fn parse_action_call_str(src: &str) -> Result<Option<ParsedActionCall>, String> {
    let trimmed = src.trim();
    if !trimmed.contains('(') {
        return Ok(None);
    }
    let lexed = lex(trimmed);
    if let Some(err) = lexed.diagnostics.iter().find(|d| d.is_error()) {
        return Err(err.message.clone());
    }
    let mut p = Parser {
        src: trimmed,
        tokens: lexed.tokens,
        pos: 0,
        diags: lexed.diagnostics,
        no_in: false,
        no_fat_arrow: false,
    };
    let TokenKind::Ident(action) = p.cur().kind.clone() else {
        return Ok(None);
    };
    p.bump();
    if p.cur().kind != TokenKind::LParen {
        return Ok(None);
    }
    p.bump(); // `(`
    let mut args = Vec::new();
    while !p.at_eof() && p.cur().kind != TokenKind::RParen {
        let Some(k) = p.parse_ident("an argument name") else {
            let msg = p
                .diags
                .first()
                .map(|d| d.message.clone())
                .unwrap_or_else(|| "expected named argument `name: value`".into());
            return Err(msg);
        };
        if p.cur().kind != TokenKind::Colon {
            return Err(format!(
                "expected `:` after argument name `{}` in `{trimmed}`",
                k.name
            ));
        }
        p.bump();
        let Some(val_expr) = p.parse_expr() else {
            let msg = p
                .diags
                .first()
                .map(|d| d.message.clone())
                .unwrap_or_else(|| format!("expected expression for argument `{}`", k.name));
            return Err(msg);
        };
        args.push((k.name, val_expr));
        if p.cur().kind == TokenKind::Comma {
            p.bump();
        } else {
            break;
        }
    }
    if p.cur().kind != TokenKind::RParen {
        return Err(format!("expected `)` in action call `{trimmed}`"));
    }
    p.bump(); // `)`

    // Multi-step suffix like `.step_label` or `crashes before ...` falls back to label matching.
    if matches!(p.cur().kind, TokenKind::Dot)
        || matches!(&p.cur().kind, TokenKind::Ident(w) if w == "crashes")
    {
        return Ok(None);
    }

    let mut choices = Vec::new();
    if p.cur().kind == TokenKind::LBracket {
        p.bump(); // `[`
        while !p.at_eof() && p.cur().kind != TokenKind::RBracket {
            let Some(k) = p.parse_ident("a choice variable name") else {
                return Err(format!("expected choice binding in `{trimmed}`"));
            };
            if p.cur().kind != TokenKind::Eq {
                return Err(format!(
                    "expected `=` after choice variable `{}` in `{trimmed}`",
                    k.name
                ));
            }
            p.bump();
            let Some(val_expr) = p.parse_expr() else {
                return Err(format!("expected expression for choice `{}`", k.name));
            };
            choices.push((k.name, val_expr));
            if p.cur().kind == TokenKind::Comma {
                p.bump();
            } else {
                break;
            }
        }
        if p.cur().kind != TokenKind::RBracket {
            return Err(format!("expected `]` in action call `{trimmed}`"));
        }
        p.bump();
    }

    if !p.at_eof() {
        return Err(format!(
            "unexpected trailing token `{}` in action call `{trimmed}`",
            p.cur().kind.describe()
        ));
    }
    if let Some(err) = p.diags.iter().find(|d| d.is_error()) {
        return Err(err.message.clone());
    }
    Ok(Some(ParsedActionCall {
        action,
        args,
        choices,
    }))
}
