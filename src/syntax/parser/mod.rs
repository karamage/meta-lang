//! Recursive-descent + Pratt parser for `.meta` formal specification & Quality
//! Gate files.

use crate::diag::{suggest, Diagnostic, Span};
use crate::syntax::ast::*;
use crate::syntax::lexer::{lex, Token, TokenKind};

mod arch;
pub(crate) mod expr;
mod formal;
mod gate;

pub struct Parsed {
    pub file: File,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(src: &str) -> Parsed {
    let lexed = lex(src);
    let mut p = Parser {
        src,
        tokens: lexed.tokens,
        pos: 0,
        diags: lexed.diagnostics,
        no_in: false,
        no_fat_arrow: false,
    };
    let items = p.parse_file();
    Parsed {
        file: File {
            items,
            comments: lexed.comments,
        },
        diagnostics: p.diags,
    }
}

struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    diags: Vec<Diagnostic>,
    /// Set while parsing the value of `let x = value in body`, where `in`
    /// ends the value instead of being the membership operator.
    no_in: bool,
    no_fat_arrow: bool,
}

const TOP_ITEMS: &[&str] = &["include", "let", "type", "fn", "law", "spec"];
const SPEC_ITEMS: &[&str] = &[
    "tier",
    "proof",
    "base",
    "protect",
    "let",
    "type",
    "fn",
    "law",
    "decision",
    "machine",
    "adr",
    "component",
    "waive",
    "req",
    "layers",
    "json",
    "file",
    "files",
    "added",
    "each",
    "lock",
    "run",
    "cases",
    "forall",
];
const REQ_ITEMS: &[&str] = &[
    "doc", "trace", "law", "decision", "machine", "layers", "json", "file", "files", "added",
    "each", "lock", "run", "cases", "forall",
];
const MACHINE_ITEMS: &[&str] = &[
    "doc",
    "state",
    "init",
    "terminal",
    "invariant",
    "property",
    "reachable",
    "transition",
    "expect",
    "action",
    "fair",
    "strong",
    "fault",
    "scenario",
    "verify",
    "bind",
];

impl<'a> Parser<'a> {
    fn cur(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn nth(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            Span::new(0, 0)
        } else {
            self.tokens[self.pos - 1].span
        }
    }

    fn at_eof(&self) -> bool {
        matches!(self.cur().kind, TokenKind::Eof)
    }

    fn at_kw(&self, kw: &str) -> bool {
        matches!(&self.cur().kind, TokenKind::Ident(s) if s == kw)
    }

    fn eat_kw(&mut self, kw: &str) -> Option<Span> {
        if self.at_kw(kw) {
            Some(self.bump().span)
        } else {
            None
        }
    }

    fn bump(&mut self) -> Token {
        let tok = self.cur().clone();
        if !self.at_eof() {
            self.pos += 1;
        }
        tok
    }

    fn expect_kw(&mut self, kw: &str) -> Option<Span> {
        if let Some(s) = self.eat_kw(kw) {
            Some(s)
        } else {
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0010",
                format!("expected `{kw}`, found {}", tok.kind.describe()),
                tok.span,
            ));
            None
        }
    }

    fn expect_punct(&mut self, want: TokenKind) -> Option<Span> {
        if self.cur().kind == want {
            Some(self.bump().span)
        } else {
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0010",
                format!(
                    "expected {}, found {}",
                    want.describe(),
                    tok.kind.describe()
                ),
                tok.span,
            ));
            None
        }
    }

    fn parse_ident(&mut self, what: &str) -> Option<Ident> {
        match &self.cur().kind {
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = self.bump().span;
                Some(Ident { name, span })
            }
            _ => {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0012",
                    format!("expected {what}, found {}", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }

    /// Parses an identifier that may contain contiguous `-` segments (used for
    /// `spec meta-lang` and `req PAY-001` without breaking `a - b` in math).
    fn parse_hyphenated_ident(&mut self, what: &str) -> Option<Ident> {
        let first = self.parse_ident(what)?;
        let start = first.span.start;
        let mut end = first.span.end;
        while self.cur().span.start == end
            && matches!(
                self.cur().kind,
                TokenKind::Minus | TokenKind::Ident(_) | TokenKind::Int(_)
            )
        {
            end = self.bump().span.end;
        }
        Some(Ident {
            name: self.src[start..end].to_string(),
            span: Span::new(start, end),
        })
    }

    fn parse_str(&mut self, what: &str) -> Option<StrLit> {
        match &self.cur().kind {
            TokenKind::Str(value) => {
                let value = value.clone();
                let span = self.bump().span;
                Some(StrLit { value, span })
            }
            _ => {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0013",
                    format!("expected {what} (a string), found {}", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }

    fn parse_signed_int(&mut self, what: &str) -> Option<(i64, Span)> {
        if self.cur().kind == TokenKind::Minus {
            let m = self.bump().span;
            if let TokenKind::Int(n) = self.cur().kind {
                let s = self.bump().span;
                return Some((-n, m.to(s)));
            }
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0014",
                format!("expected {what}, found {}", tok.kind.describe()),
                m.to(tok.span),
            ));
            return None;
        }
        if let TokenKind::Int(n) = self.cur().kind {
            let s = self.bump().span;
            Some((n, s))
        } else {
            let tok = self.cur().clone();
            self.diags.push(Diagnostic::error(
                "E0014",
                format!("expected {what}, found {}", tok.kind.describe()),
                tok.span,
            ));
            None
        }
    }

    fn recover_until_brace_or(&mut self, keywords: &[&str]) {
        let mut depth = 0usize;
        while !self.at_eof() {
            match &self.cur().kind {
                TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    self.bump();
                    if depth == 0 {
                        break;
                    }
                }
                TokenKind::Ident(s) if depth == 0 && keywords.contains(&s.as_str()) => break,
                _ => {
                    self.bump();
                }
            }
        }
    }

    // ========================================================================
    // Top-level file & Spec items
    // ========================================================================

    fn parse_file(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        while !self.at_eof() {
            let before = self.pos;
            if self.at_kw("include") {
                if let Some(it) = self.parse_include() {
                    items.push(it);
                }
            } else if self.at_kw("let") {
                if let Some(l) = self.parse_let() {
                    items.push(Item::Let(l));
                }
            } else if self.at_kw("type")
                || (self.at_kw("symmetric") && self.nth(1).kind == TokenKind::Ident("type".into()))
            {
                if let Some(t) = self.parse_type_decl() {
                    items.push(Item::Type(t));
                }
            } else if self.at_kw("fn") {
                if let Some(f) = self.parse_fn_decl() {
                    items.push(Item::Fn(f));
                }
            } else if self.at_kw("law") {
                if let Some(l) = self.parse_law_decl() {
                    items.push(Item::Law(l));
                }
            } else if self.at_kw("spec") {
                if let Some(s) = self.parse_spec() {
                    items.push(Item::Spec(s));
                }
            } else {
                let tok = self.bump();
                let mut d = Diagnostic::error(
                    "E0015",
                    format!(
                        "expected `spec`, `type`, `fn`, `law`, `let` or `include`, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                if let TokenKind::Ident(w) = &tok.kind {
                    if let Some(s) = suggest(w, TOP_ITEMS.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                }
                self.diags.push(d);
                self.recover_until_brace_or(TOP_ITEMS);
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
            }
        }
        items
    }

    fn parse_include(&mut self) -> Option<Item> {
        let start = self.expect_kw("include")?;
        let path = self.parse_str("an included `.meta` file path")?;
        let span = start.to(path.span);
        Some(Item::Include(path, span))
    }

    fn parse_let(&mut self) -> Option<Let> {
        let start = self.expect_kw("let")?;
        let name = self.parse_ident("a binding name")?;
        self.expect_punct(TokenKind::Eq)?;
        let value = self.parse_value()?;
        let span = start.to(value.span());
        Some(Let { name, value, span })
    }

    fn parse_value(&mut self) -> Option<Value> {
        match &self.cur().kind {
            TokenKind::Str(v) => {
                let v = v.clone();
                let span = self.bump().span;
                Some(Value::Str(StrLit { value: v, span }))
            }
            TokenKind::Regex { pattern, flags } => {
                let pattern = pattern.clone();
                let flags = flags.clone();
                let span = self.bump().span;
                Some(Value::Regex(RegexLit {
                    pattern,
                    flags,
                    span,
                }))
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = self.bump().span;
                Some(Value::Ref(Ident { name, span }))
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                let mut list = Vec::new();
                while !self.at_eof() && self.cur().kind != TokenKind::RBracket {
                    let v = self.parse_value()?;
                    list.push(v);
                    if self.cur().kind == TokenKind::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let end = self.expect_punct(TokenKind::RBracket)?;
                Some(Value::List(list, start.to(end)))
            }
            _ => {
                let tok = self.cur().clone();
                self.diags.push(Diagnostic::error(
                    "E0016",
                    format!(
                        "expected a string, regex, list or name, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                ));
                None
            }
        }
    }

    fn parse_value_list(&mut self) -> Option<Vec<Value>> {
        let mut out = vec![self.parse_value()?];
        while self.cur().kind == TokenKind::Comma {
            self.bump();
            out.push(self.parse_value()?);
        }
        Some(out)
    }

    fn parse_spec(&mut self) -> Option<Spec> {
        let start = self.expect_kw("spec")?;
        let (name, name_span) = match &self.cur().kind {
            TokenKind::Str(s) => {
                let s = s.clone();
                let sp = self.bump().span;
                (s, sp)
            }
            _ => {
                let id = self.parse_hyphenated_ident("a spec name")?;
                (id.name, id.span)
            }
        };
        self.expect_punct(TokenKind::LBrace)?;
        let mut items = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let before = self.pos;
            if self.at_kw("tier") {
                let kw = self.bump().span;
                if let Some(id) = self.parse_ident("a tier (`prototype`, `standard` or `critical`)")
                {
                    let sp = kw.to(id.span);
                    items.push(SpecItem::Tier(id, sp));
                }
            } else if self.at_kw("proof") {
                let kw = self.bump().span;
                if let Some(end) = self.expect_kw("exhaustive") {
                    items.push(SpecItem::ProofExhaustive(kw.to(end)));
                }
            } else if self.at_kw("base") {
                let kw = self.bump().span;
                if let Some(s) = self.parse_str("a git ref (such as `\"origin/main\"`)") {
                    let sp = kw.to(s.span);
                    items.push(SpecItem::Base(s, sp));
                }
            } else if self.at_kw("protect") {
                let kw = self.bump().span;
                if let Some(vs) = self.parse_value_list() {
                    let end = vs.last().expect("non-empty").span();
                    items.push(SpecItem::Protect(vs, kw.to(end)));
                }
            } else if self.at_kw("let") {
                if let Some(l) = self.parse_let() {
                    items.push(SpecItem::Let(l));
                }
            } else if self.at_kw("type")
                || (self.at_kw("symmetric") && self.nth(1).kind == TokenKind::Ident("type".into()))
            {
                if let Some(t) = self.parse_type_decl() {
                    items.push(SpecItem::Type(t));
                }
            } else if self.at_kw("fn") {
                if let Some(f) = self.parse_fn_decl() {
                    items.push(SpecItem::Fn(f));
                }
            } else if self.at_kw("law") {
                if let Some(l) = self.parse_law_decl() {
                    items.push(SpecItem::Law(l));
                }
            } else if self.at_kw("decision") {
                if let Some(d) = self.parse_decision_decl() {
                    items.push(SpecItem::Decision(d));
                }
            } else if self.at_kw("machine") {
                if let Some(m) = self.parse_machine_decl() {
                    items.push(SpecItem::Machine(m));
                }
            } else if self.at_kw("adr") {
                if let Some(a) = self.parse_adr() {
                    items.push(SpecItem::Adr(a));
                }
            } else if self.at_kw("component") {
                if let Some(c) = self.parse_component() {
                    items.push(SpecItem::Component(c));
                }
            } else if self.at_kw("waive") {
                if let Some(w) = self.parse_waive() {
                    items.push(SpecItem::Waive(w));
                }
            } else if self.at_kw("req") {
                if let Some(r) = self.parse_req() {
                    items.push(SpecItem::Req(r));
                }
            } else if self.is_check_start() {
                if let Some(c) = self.parse_check() {
                    items.push(SpecItem::Check(c));
                }
            } else {
                let tok = self.bump();
                let mut d = Diagnostic::error(
                    "E0018",
                    format!("unexpected {} in `spec` block", tok.kind.describe()),
                    tok.span,
                );
                if let TokenKind::Ident(w) = &tok.kind {
                    if let Some(s) = suggest(w, SPEC_ITEMS.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                }
                self.diags.push(d);
                self.recover_until_brace_or(SPEC_ITEMS);
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
            }
        }
        let end = self
            .expect_punct(TokenKind::RBrace)
            .unwrap_or_else(|| self.prev_span());
        Some(Spec {
            name,
            name_span,
            items,
            span: start.to(end),
        })
    }

    fn parse_req(&mut self) -> Option<Req> {
        let start = self.expect_kw("req")?;
        let id = if matches!(self.cur().kind, TokenKind::Ident(_)) {
            Some(self.parse_hyphenated_ident("a requirement id")?)
        } else {
            None
        };
        let title = if matches!(self.cur().kind, TokenKind::Str(_)) {
            Some(self.parse_str("a requirement title")?)
        } else {
            None
        };
        let per = if self.eat_kw("per").is_some() {
            self.parse_id_list("an ADR id")?
        } else {
            Vec::new()
        };
        self.expect_punct(TokenKind::LBrace)?;
        let mut items = Vec::new();
        while !self.at_eof() && self.cur().kind != TokenKind::RBrace {
            let before = self.pos;
            if self.at_kw("doc") {
                let kw = self.bump().span;
                if let Some(s) = self.parse_str("documentation text") {
                    let sp = kw.to(s.span);
                    items.push(ReqItem::Doc(s, sp));
                }
            } else if self.at_kw("trace") {
                let kw = self.bump().span;
                if let Some(vs) = self.parse_value_list() {
                    let end = vs.last().expect("non-empty").span();
                    items.push(ReqItem::Trace(vs, kw.to(end)));
                }
            } else if self.at_kw("law") {
                if let Some(l) = self.parse_law_decl() {
                    items.push(ReqItem::Law(l));
                }
            } else if self.at_kw("decision") {
                if let Some(d) = self.parse_decision_decl() {
                    items.push(ReqItem::Decision(d));
                }
            } else if self.at_kw("machine") {
                if let Some(m) = self.parse_machine_decl() {
                    items.push(ReqItem::Machine(m));
                }
            } else if self.is_check_start() {
                if let Some(c) = self.parse_check() {
                    items.push(ReqItem::Check(c));
                }
            } else {
                let tok = self.bump();
                let mut d = Diagnostic::error(
                    "E0019",
                    format!("unexpected {} in `req` block", tok.kind.describe()),
                    tok.span,
                );
                if let TokenKind::Ident(w) = &tok.kind {
                    if let Some(s) = suggest(w, REQ_ITEMS.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                }
                self.diags.push(d);
                self.recover_until_brace_or(REQ_ITEMS);
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
            }
        }
        let end = self
            .expect_punct(TokenKind::RBrace)
            .unwrap_or_else(|| self.prev_span());
        Some(Req {
            id,
            title,
            per,
            items,
            span: start.to(end),
        })
    }

    // ========================================================================
    // Formal Types (`type`) & Type Expressions
    // ========================================================================
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn let_value_ends_at_in_but_membership_still_works_elsewhere() {
        let src =
            "spec s {\n  law L { let x = 2 in x in [1, 2] and (let y = 3 in y not in [1]) }\n}\n";
        let parsed = parse(src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }

    #[test]
    fn parses_types_functions_laws_decisions_and_machines() {
        let src = r#"
include "common.meta"

type Status = Pending | Funded | Released | Refunded
type Cents = Int where self >= 0 and self <= 1_000_000

fn fee(x: Cents) -> Int = if x < 100 then 0 else x / 20

law FeeNonNegative "Fees are never negative" {
  forall x in 0..=500: fee(x) >= 0
}

spec meta-lang {
  tier critical
  protect "tests/**"

  decision access(status: Status, amount: Cents, vip: Bool) -> Bool {
    | status            | amount        | vip   | -> | Bool  |
    | Pending, Funded   | 0..=10000     | _     | -> | true  |
    | Pending, Funded   | 10001..=1000000 | true | -> | true |
    | Pending, Funded   | 10001..=1000000 | false | -> | false |
    | Released, Refunded| _             | _     | -> | false |
  }

  req ESC-001 "Escrow state machine" {
    trace "tests/**"
    machine Escrow {
      state {
        status: Status,
        balance: Cents,
      }
      init {
        status: Pending,
        balance: 0,
      }
      terminal {
        status in [Released, Refunded]
      }
      invariant NoMoneyInTerminal {
        status in [Released, Refunded] implies balance == 0
      }
      action deposit(amount: Cents) {
        require status == Pending and amount > 0
        step {
          status = Funded
          balance = balance + amount
        }
        ensure balance == amount
      }
      verify {
        depth 8
        deadlocks true
      }
      bind json "python3 driver.py" timeout 5s {
        traces 20
        steps 6
      }
    }
  }

  layers ["src/syntax/**", "src/sema/**", "src/verify/**"]
  files "src/**/*.rs" must have acyclic imports
  json "package.json" {
    ".private" == true
    ".scripts.test" exists
  }
}
"#;
        let parsed = parse(src);
        assert!(
            parsed.diagnostics.is_empty(),
            "unexpected parse errors: {:?}",
            parsed.diagnostics
        );
        assert_eq!(parsed.file.items.len(), 6);
    }
}
