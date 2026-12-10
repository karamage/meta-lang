//! Recursive-descent parser with statement-level error recovery, so a single
//! run reports as many syntax errors as possible.

use crate::diag::{suggest, Diagnostic, Span};
use crate::syntax::ast::*;
use crate::syntax::lexer::{lex, Token, TokenKind};

pub struct Parsed {
    pub file: File,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(src: &str) -> Parsed {
    let lexed = lex(src);
    let mut p = Parser {
        tokens: lexed.tokens,
        pos: 0,
        diags: lexed.diagnostics,
    };
    let items = p.file();
    Parsed {
        file: File {
            items,
            comments: lexed.comments,
        },
        diagnostics: p.diags,
    }
}

/// Keywords that begin a check.
pub const CHECK_KEYWORDS: &[&str] = &["file", "files", "added", "each", "run", "cases", "forall"];
const SPEC_KEYWORDS: &[&str] = &["tier", "base", "protect", "let", "req"];
const REQ_KEYWORDS: &[&str] = &["doc", "trace"];

type PResult<T> = Result<T, ()>;

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    diags: Vec<Diagnostic>,
}

impl Parser {
    // ---- token helpers -------------------------------------------------

    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn bump(&mut self) -> Token {
        let t = self.tokens[self.pos].clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            Span::default()
        } else {
            self.tokens[self.pos - 1].span
        }
    }

    fn at_kw(&self, kw: &str) -> bool {
        matches!(self.peek_kind(), TokenKind::Ident(s) if s == kw)
    }

    fn at(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(self.peek_kind()) == std::mem::discriminant(kind)
    }

    fn eat_kw(&mut self, kw: &str) -> Option<Span> {
        if self.at_kw(kw) {
            Some(self.bump().span)
        } else {
            None
        }
    }

    fn eat(&mut self, kind: &TokenKind) -> Option<Span> {
        if self.at(kind) {
            Some(self.bump().span)
        } else {
            None
        }
    }

    fn error_here(&mut self, code: &'static str, expected: &str) -> Diagnostic {
        let t = self.peek().clone();
        Diagnostic::error(
            code,
            format!("expected {expected}, found {}", t.kind.describe()),
            t.span,
        )
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> PResult<Span> {
        if let Some(s) = self.eat(kind) {
            return Ok(s);
        }
        let d = self.error_here("E0010", what);
        self.diags.push(d);
        Err(())
    }

    fn expect_kw(&mut self, kw: &str, context: &str) -> PResult<Span> {
        if let Some(s) = self.eat_kw(kw) {
            return Ok(s);
        }
        let mut d = self.error_here("E0011", &format!("`{kw}` {context}"));
        if let TokenKind::Ident(found) = self.peek_kind() {
            if suggest(found, [kw]).is_some() {
                d = d.help(format!("did you mean `{kw}`?"));
            }
        }
        self.diags.push(d);
        Err(())
    }

    fn at_statement_keyword(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Ident(s)
            if CHECK_KEYWORDS.contains(&s.as_str())
                || SPEC_KEYWORDS.contains(&s.as_str())
                || REQ_KEYWORDS.contains(&s.as_str()))
    }

    fn ident(&mut self, what: &str) -> PResult<Ident> {
        if let TokenKind::Ident(name) = self.peek_kind().clone() {
            let span = self.bump().span;
            return Ok(Ident { name, span });
        }
        let d = self.error_here("E0012", what);
        self.diags.push(d);
        Err(())
    }

    fn string(&mut self, what: &str) -> PResult<StrLit> {
        if let TokenKind::Str(value) = self.peek_kind().clone() {
            let span = self.bump().span;
            return Ok(StrLit { value, span });
        }
        let d = self.error_here("E0013", what);
        self.diags.push(d);
        Err(())
    }

    fn int(&mut self, what: &str) -> PResult<(i64, Span)> {
        if let TokenKind::Int(v) = *self.peek_kind() {
            let span = self.bump().span;
            return Ok((v, span));
        }
        let d = self.error_here("E0014", what);
        self.diags.push(d);
        Err(())
    }

    /// Skip tokens until something that plausibly starts a new statement at
    /// the start of a line, or the `}` closing the enclosing block. Nested
    /// braces are skipped as a unit. Always makes progress past `stmt_start`.
    fn recover(&mut self, stmt_start: usize) {
        let mut depth = 0usize;
        loop {
            let t = self.peek();
            let at_line_start = self.pos == 0 || self.tokens[self.pos - 1].line < t.line;
            match &t.kind {
                TokenKind::Eof => return,
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                TokenKind::Ident(s)
                    if depth == 0
                        && at_line_start
                        && self.pos > stmt_start
                        && (CHECK_KEYWORDS.contains(&s.as_str())
                            || SPEC_KEYWORDS.contains(&s.as_str())
                            || REQ_KEYWORDS.contains(&s.as_str())
                            || s == "spec") =>
                {
                    return
                }
                _ => {}
            }
            self.bump();
        }
    }

    // ---- grammar -------------------------------------------------------

    fn file(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        while !self.at(&TokenKind::Eof) {
            let stmt_start = self.pos;
            let result = if self.at_kw("spec") {
                self.spec().map(Item::Spec)
            } else if self.at_kw("let") {
                self.let_().map(Item::Let)
            } else {
                let mut d = self.error_here("E0015", "`spec` or `let` at the top level");
                if let TokenKind::Ident(s) = self.peek_kind() {
                    if CHECK_KEYWORDS.contains(&s.as_str()) || SPEC_KEYWORDS.contains(&s.as_str()) {
                        d = d.help("checks and requirements must be written inside a `spec <name> { ... }` block");
                    }
                }
                self.diags.push(d);
                Err(())
            };
            match result {
                Ok(item) => items.push(item),
                Err(()) => {
                    self.recover(stmt_start);
                    if self.at(&TokenKind::RBrace) {
                        self.bump();
                    }
                }
            }
        }
        items
    }

    fn let_(&mut self) -> PResult<Let> {
        let start = self.expect_kw("let", "")?;
        let name = self.ident("a name after `let`")?;
        self.expect(&TokenKind::Eq, "`=`")?;
        let value = self.value("a string, regex or list")?;
        Ok(Let {
            span: start.to(value.span()),
            name,
            value,
        })
    }

    fn value(&mut self, what: &str) -> PResult<Value> {
        match self.peek_kind().clone() {
            TokenKind::Str(value) => {
                let span = self.bump().span;
                Ok(Value::Str(StrLit { value, span }))
            }
            TokenKind::Regex { pattern, flags } => {
                let span = self.bump().span;
                Ok(Value::Regex(RegexLit {
                    pattern,
                    flags,
                    span,
                }))
            }
            TokenKind::Ident(name) => {
                let span = self.bump().span;
                Ok(Value::Ref(Ident { name, span }))
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                let mut items = Vec::new();
                while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
                    items.push(self.value("a list element")?);
                    if self.eat(&TokenKind::Comma).is_none() {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RBracket, "`]` to close the list")?;
                Ok(Value::List(items, start.to(end)))
            }
            _ => {
                let d = self.error_here("E0016", what);
                self.diags.push(d);
                Err(())
            }
        }
    }

    /// One or more values separated by commas.
    fn value_list(&mut self, what: &str) -> PResult<Vec<Value>> {
        let mut values = vec![self.value(what)?];
        while self.eat(&TokenKind::Comma).is_some() {
            values.push(self.value(what)?);
        }
        Ok(values)
    }

    fn spec(&mut self) -> PResult<Spec> {
        let start = self.expect_kw("spec", "")?;
        let (name, name_span) = match self.peek_kind().clone() {
            TokenKind::Str(s) | TokenKind::Ident(s) => (s, self.bump().span),
            _ => {
                let d = self.error_here("E0017", "a spec name (identifier or string)");
                self.diags.push(d);
                return Err(());
            }
        };
        self.expect(&TokenKind::LBrace, "`{` to open the spec body")?;
        let mut items = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let stmt_start = self.pos;
            match self.spec_item() {
                Ok(item) => items.push(item),
                Err(()) => self.recover(stmt_start),
            }
        }
        let end = self.expect(&TokenKind::RBrace, "`}` to close the spec")?;
        Ok(Spec {
            name,
            name_span,
            items,
            span: start.to(end),
        })
    }

    fn spec_item(&mut self) -> PResult<SpecItem> {
        let TokenKind::Ident(kw) = self.peek_kind().clone() else {
            let d = self.error_here(
                "E0018",
                "a spec item (`tier`, `protect`, `req`, a check, ...)",
            );
            self.diags.push(d);
            return Err(());
        };
        match kw.as_str() {
            "tier" => {
                let start = self.bump().span;
                if self.at_statement_keyword() {
                    let d = self.error_here(
                        "E0012",
                        "a tier name (`prototype`, `standard` or `critical`)",
                    );
                    self.diags.push(d);
                    return Err(());
                }
                let tier = self.ident("a tier name (`prototype`, `standard` or `critical`)")?;
                Ok(SpecItem::Tier(tier.clone(), start.to(tier.span)))
            }
            "base" => {
                let start = self.bump().span;
                let r = self.string("a git ref string, e.g. \"origin/main\"")?;
                Ok(SpecItem::Base(r.clone(), start.to(r.span)))
            }
            "protect" => {
                let start = self.bump().span;
                let globs = self.value_list("a glob of files the agent must not change")?;
                let end = globs.last().map(Value::span).unwrap_or(start);
                Ok(SpecItem::Protect(globs, start.to(end)))
            }
            "let" => self.let_().map(SpecItem::Let),
            "req" => self.req().map(SpecItem::Req),
            k if CHECK_KEYWORDS.contains(&k) => self.check().map(SpecItem::Check),
            other => {
                let mut candidates: Vec<&str> = SPEC_KEYWORDS.to_vec();
                candidates.extend_from_slice(CHECK_KEYWORDS);
                let mut d = Diagnostic::error(
                    "E0018",
                    format!("unknown spec item `{other}`"),
                    self.peek().span,
                )
                .label("not a keyword");
                if let Some(s) = suggest(other, candidates.iter().copied()) {
                    d = d.help(format!("did you mean `{s}`?"));
                } else if REQ_KEYWORDS.contains(&other) {
                    d = d.help(format!("`{other}` is only allowed inside a `req` block"));
                }
                self.diags.push(d);
                Err(())
            }
        }
    }

    fn req(&mut self) -> PResult<Req> {
        let start = self.expect_kw("req", "")?;
        let id = match self.peek_kind() {
            TokenKind::Ident(_) => Some(self.ident("a requirement id")?),
            _ => None,
        };
        let title = match self.peek_kind() {
            TokenKind::Str(_) => Some(self.string("a title")?),
            _ => None,
        };
        self.expect(&TokenKind::LBrace, "`{` to open the requirement")?;
        let mut items = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let stmt_start = self.pos;
            match self.req_item() {
                Ok(item) => items.push(item),
                Err(()) => self.recover(stmt_start),
            }
        }
        let end = self.expect(&TokenKind::RBrace, "`}` to close the requirement")?;
        Ok(Req {
            id,
            title,
            items,
            span: start.to(end),
        })
    }

    fn req_item(&mut self) -> PResult<ReqItem> {
        let TokenKind::Ident(kw) = self.peek_kind().clone() else {
            let d = self.error_here("E0019", "a check, `trace` or `doc`");
            self.diags.push(d);
            return Err(());
        };
        match kw.as_str() {
            "doc" => {
                let start = self.bump().span;
                let s = self.string("a documentation string")?;
                Ok(ReqItem::Doc(s.clone(), start.to(s.span)))
            }
            "trace" => {
                let start = self.bump().span;
                let globs = self.value_list("a glob of test files")?;
                let end = globs.last().map(Value::span).unwrap_or(start);
                Ok(ReqItem::Trace(globs, start.to(end)))
            }
            k if CHECK_KEYWORDS.contains(&k) => self.check().map(ReqItem::Check),
            other => {
                let mut candidates: Vec<&str> = REQ_KEYWORDS.to_vec();
                candidates.extend_from_slice(CHECK_KEYWORDS);
                let mut d = Diagnostic::error(
                    "E0019",
                    format!("unknown requirement item `{other}`"),
                    self.peek().span,
                )
                .label("expected a check, `trace` or `doc`");
                if let Some(s) = suggest(other, candidates.iter().copied()) {
                    d = d.help(format!("did you mean `{s}`?"));
                } else if SPEC_KEYWORDS.contains(&other) {
                    d = d.help(format!(
                        "`{other}` belongs at the spec level, outside `req` blocks"
                    ));
                }
                self.diags.push(d);
                Err(())
            }
        }
    }

    fn check(&mut self) -> PResult<Check> {
        let start = self.peek().span;
        let TokenKind::Ident(kw) = self.peek_kind().clone() else {
            unreachable!("check() is only called at a check keyword")
        };
        let kind = match kw.as_str() {
            "file" => self.file_check()?,
            "files" => self.files_check()?,
            "added" => self.added_check()?,
            "each" => self.each_check()?,
            "run" => CheckKind::Run(self.run_spec()?),
            "cases" => self.cases_check()?,
            "forall" => self.forall_check()?,
            _ => unreachable!(),
        };
        let mut mods = Vec::new();
        loop {
            if let Some(s) = self.eat_kw("hint") {
                let h = self.string("a hint string explaining how to fix a failure")?;
                mods.push(Modifier::Hint(h.clone(), s.to(h.span)));
            } else if let Some(s) = self.eat_kw("advisory") {
                mods.push(Modifier::Advisory(s));
            } else if self.at_kw("expect") {
                let d = Diagnostic::error(
                    "E0020",
                    "`expect` is only valid after `run`, `cases` or inside `forall`",
                    self.peek().span,
                );
                self.diags.push(d);
                return Err(());
            } else {
                break;
            }
        }
        Ok(Check {
            kind,
            mods,
            span: start.to(self.prev_span()),
        })
    }

    fn file_check(&mut self) -> PResult<CheckKind> {
        self.bump(); // file
        let path = self.value("a file path")?;
        if self.eat_kw("exists").is_some() {
            Ok(CheckKind::FileExists { path })
        } else if self.eat_kw("absent").is_some() {
            Ok(CheckKind::FileAbsent { path })
        } else {
            let mut d = self.error_here("E0021", "`exists` or `absent` after the file path");
            if self.at_kw("must") {
                d = d.help("to assert on file contents use `files \"<glob>\" must contain /re/`");
            }
            self.diags.push(d);
            Err(())
        }
    }

    fn selection(&mut self) -> PResult<Selection> {
        let include = self.value_list("a file glob")?;
        let except = if self.eat_kw("except").is_some() {
            self.value_list("a file glob to exclude")?
        } else {
            Vec::new()
        };
        Ok(Selection { include, except })
    }

    fn files_check(&mut self) -> PResult<CheckKind> {
        self.bump(); // files
        let sel = self.selection()?;
        self.expect_kw("must", "after the file selection")?;
        let negate = self.eat_kw("not").is_some();
        let assert = if self.eat_kw("contain").is_some() {
            let pattern = self.value("a regex or string to search for")?;
            if negate {
                FilesAssert::NotContain(pattern)
            } else {
                FilesAssert::Contain(pattern)
            }
        } else if negate && self.eat_kw("import").is_some() {
            FilesAssert::NotImport(self.value_list("a module path or glob")?)
        } else if !negate && self.eat_kw("have").is_some() {
            self.expect_kw("at", "in `must have at most N lines`")?;
            self.expect_kw("most", "in `must have at most N lines`")?;
            let (n, span) = self.int("a line count")?;
            self.expect_kw("lines", "after the line count")?;
            FilesAssert::MaxLines(n, span)
        } else {
            let what = if negate {
                "`contain` or `import` after `must not`"
            } else {
                "`contain`, `not` or `have at most N lines` after `must`"
            };
            let d = self.error_here("E0022", what);
            self.diags.push(d);
            return Err(());
        };
        Ok(CheckKind::Files { sel, assert })
    }

    fn added_check(&mut self) -> PResult<CheckKind> {
        self.bump(); // added
        self.expect_kw("lines", "after `added`")?;
        self.expect_kw("in", "in `added lines in <glob>`")?;
        let sel = self.selection()?;
        self.expect_kw("must", "after the file selection")?;
        self.expect_kw(
            "not",
            "— added lines can only be forbidden: `must not contain`",
        )?;
        self.expect_kw("contain", "after `must not`")?;
        let pattern = self.value("a regex or string")?;
        Ok(CheckKind::AddedLines { sel, pattern })
    }

    fn each_check(&mut self) -> PResult<CheckKind> {
        self.bump(); // each
        let template = self.string("a path template such as \"src/{name}.rs\"")?;
        self.expect_kw("requires", "after the path template")?;
        let mut requires = vec![self.string("a required path template")?];
        while self.eat(&TokenKind::Comma).is_some() {
            requires.push(self.string("a required path template")?);
        }
        Ok(CheckKind::Each { template, requires })
    }

    fn run_opts(&mut self) -> PResult<Vec<RunOpt>> {
        let mut opts = Vec::new();
        loop {
            if let Some(s) = self.eat_kw("in") {
                let dir = self.string("a working directory")?;
                opts.push(RunOpt::Cwd(dir.clone(), s.to(dir.span)));
            } else if let Some(s) = self.eat_kw("timeout") {
                match *self.peek_kind() {
                    TokenKind::Duration(ms) => {
                        let e = self.bump().span;
                        opts.push(RunOpt::Timeout(ms, s.to(e)));
                    }
                    _ => {
                        let d = self
                            .error_here("E0023", "a duration such as `30s` or `5m`")
                            .help("write a unit: `timeout 30s`");
                        self.diags.push(d);
                        return Err(());
                    }
                }
            } else if let Some(s) = self.eat_kw("env") {
                let name = self.ident("an environment variable name")?;
                self.expect(&TokenKind::Eq, "`=` after the variable name")?;
                let v = self.string("a value string")?;
                opts.push(RunOpt::Env(name, v.clone(), s.to(v.span)));
            } else if let Some(s) = self.eat_kw("stdin") {
                let v = self.string("text to feed on stdin")?;
                opts.push(RunOpt::Stdin(v.clone(), s.to(v.span)));
            } else {
                return Ok(opts);
            }
        }
    }

    fn expect_clauses(&mut self) -> PResult<Vec<ExpectClause>> {
        let mut clauses = Vec::new();
        while let Some(start) = self.eat_kw("expect") {
            if self.eat(&TokenKind::LBrace).is_some() {
                let mut items = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    items.push(self.expectation()?);
                    self.eat(&TokenKind::Comma);
                }
                let end = self.expect(&TokenKind::RBrace, "`}` to close the expect block")?;
                clauses.push(ExpectClause {
                    items,
                    block: true,
                    span: start.to(end),
                });
            } else {
                let mut items = vec![self.expectation()?];
                while self.eat(&TokenKind::Comma).is_some() {
                    items.push(self.expectation()?);
                }
                clauses.push(ExpectClause {
                    span: start.to(self.prev_span()),
                    items,
                    block: false,
                });
            }
        }
        Ok(clauses)
    }

    fn expectation(&mut self) -> PResult<Expect> {
        let start = self.peek().span;
        if self.eat_kw("exit").is_some() {
            let code = if self.eat_kw("nonzero").is_some() {
                ExitCode::Nonzero
            } else {
                ExitCode::Code(self.int("an exit code or `nonzero`")?.0)
            };
            return Ok(Expect::Exit {
                code,
                span: start.to(self.prev_span()),
            });
        }
        let stream = if self.eat_kw("stdout").is_some() {
            Stream::Stdout
        } else if self.eat_kw("stderr").is_some() {
            Stream::Stderr
        } else {
            let d = self.error_here("E0024", "`exit`, `stdout` or `stderr` in an expectation");
            self.diags.push(d);
            return Err(());
        };
        let negate;
        let op = if self.eat_kw("is").is_some() {
            negate = self.eat_kw("not").is_some();
            self.expect_kw("empty", "after `is`")?;
            StreamOp::Empty
        } else {
            negate = self.eat_kw("not").is_some();
            if self.eat_kw("contains").is_some() {
                StreamOp::Contains(self.string("the expected substring")?)
            } else if self.eat_kw("matches").is_some() {
                StreamOp::Matches(self.value("a regex")?)
            } else if self.eat_kw("equals").is_some() {
                StreamOp::Equals(self.string("the expected output")?)
            } else {
                let d = self.error_here("E0025", "`contains`, `matches`, `equals` or `is empty`");
                self.diags.push(d);
                return Err(());
            }
        };
        Ok(Expect::Stream {
            stream,
            negate,
            op,
            span: start.to(self.prev_span()),
        })
    }

    fn run_spec(&mut self) -> PResult<RunSpec> {
        let start = self.expect_kw("run", "")?;
        let cmd = self.string("a shell command string")?;
        let opts = self.run_opts()?;
        let expects = self.expect_clauses()?;
        Ok(RunSpec {
            cmd,
            opts,
            expects,
            span: start.to(self.prev_span()),
        })
    }

    fn cases_check(&mut self) -> PResult<CheckKind> {
        self.bump(); // cases
        let cmd = self.string("a command template such as \"./app {input}\"")?;
        let opts = self.run_opts()?;
        let open = self.expect(&TokenKind::LBrace, "`{` to open the cases table")?;
        let table = self.table(open)?;
        let expects = self.expect_clauses()?;
        Ok(CheckKind::Cases {
            cmd,
            opts,
            table,
            expects,
        })
    }

    /// Parse `| a | b |` rows until the closing brace. Rows are line-delimited.
    fn table(&mut self, open: Span) -> PResult<Table> {
        let mut raw_rows: Vec<(Vec<Cell>, Span, usize)> = Vec::new();
        while self.at(&TokenKind::Pipe) {
            let line = self.peek().line;
            let row_start = self.bump().span;
            let mut cells = Vec::new();
            loop {
                if self.peek().line != line
                    || self.at(&TokenKind::Eof)
                    || self.at(&TokenKind::RBrace)
                {
                    break;
                }
                let cell = match self.peek_kind().clone() {
                    TokenKind::Str(value) => {
                        let span = self.bump().span;
                        Cell::Str(StrLit { value, span })
                    }
                    TokenKind::Int(v) => Cell::Int(v, self.bump().span),
                    TokenKind::Regex { pattern, flags } => {
                        let span = self.bump().span;
                        Cell::Regex(RegexLit {
                            pattern,
                            flags,
                            span,
                        })
                    }
                    TokenKind::Ident(name) => {
                        let span = self.bump().span;
                        Cell::Ident(Ident { name, span })
                    }
                    _ => {
                        let d = self
                            .error_here("E0026", "a table cell (string, number, regex or name)");
                        self.diags.push(d);
                        return Err(());
                    }
                };
                cells.push(cell);
                if self.peek().line != line || self.eat(&TokenKind::Pipe).is_none() {
                    let d = self.error_here("E0026", "`|` after a table cell");
                    self.diags.push(d);
                    return Err(());
                }
            }
            raw_rows.push((cells, row_start.to(self.prev_span()), line));
        }
        let close = self.expect(
            &TokenKind::RBrace,
            "`|` to start a table row, or `}` to close the table",
        )?;
        let mut iter = raw_rows.into_iter();
        let Some((header_cells, header_span, _)) = iter.next() else {
            self.diags.push(
                Diagnostic::error("E0027", "a cases table needs a header row", open.to(close))
                    .help("e.g. `| input | stdout |` followed by one row per example"),
            );
            return Err(());
        };
        let mut header = Vec::new();
        for cell in header_cells {
            match cell {
                Cell::Ident(i) => header.push(i),
                other => {
                    self.diags.push(
                        Diagnostic::error(
                            "E0027",
                            "table header cells must be plain names",
                            other.span(),
                        )
                        .help("e.g. `| input | exit | stdout |`"),
                    );
                    return Err(());
                }
            }
        }
        let rows = iter
            .map(|(cells, span, line)| Row { cells, span, line })
            .collect();
        Ok(Table {
            header,
            rows,
            span: header_span.to(close),
        })
    }

    fn forall_check(&mut self) -> PResult<CheckKind> {
        self.bump(); // forall
        let mut bindings = vec![self.binding()?];
        while self.eat(&TokenKind::Comma).is_some() {
            bindings.push(self.binding()?);
        }
        let open = self.expect(&TokenKind::LBrace, "`{` to open the property body")?;
        let mut runs = None;
        let mut seed = None;
        let mut run = None;
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if self.eat_kw("runs").is_some() {
                runs = Some(self.int("the number of generated cases")?);
            } else if self.eat_kw("seed").is_some() {
                seed = Some(self.int("a random seed")?);
            } else if self.at_kw("run") {
                if run.is_some() {
                    self.diags.push(Diagnostic::error(
                        "E0028",
                        "a property can only have one `run`",
                        self.peek().span,
                    ));
                    return Err(());
                }
                run = Some(self.run_spec()?);
            } else {
                let d = self.error_here("E0028", "`runs`, `seed` or `run` in the property body");
                self.diags.push(d);
                return Err(());
            }
        }
        let close = self.expect(&TokenKind::RBrace, "`}` to close the property")?;
        Ok(CheckKind::Forall(Forall {
            bindings,
            runs,
            seed,
            run,
            body_span: open.to(close),
        }))
    }

    fn binding(&mut self) -> PResult<Binding> {
        let name = self.ident("a variable name")?;
        self.expect_kw("in", "after the variable name")?;
        let gname = self.ident("a generator such as `int(0, 100)`")?;
        let mut args = Vec::new();
        let gen_end = if self.eat(&TokenKind::LParen).is_some() {
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                match self.peek_kind().clone() {
                    TokenKind::Int(v) => args.push(GenArg::Int(v, self.bump().span)),
                    TokenKind::Str(value) => {
                        let span = self.bump().span;
                        args.push(GenArg::Str(StrLit { value, span }));
                    }
                    _ => {
                        let d = self.error_here("E0029", "a number or string argument");
                        self.diags.push(d);
                        return Err(());
                    }
                }
                if self.eat(&TokenKind::Comma).is_none() {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`")?
        } else {
            gname.span
        };
        let generator = Generator {
            span: gname.span.to(gen_end),
            name: gname,
            args,
        };
        Ok(Binding {
            span: name.span.to(gen_end),
            name,
            generator,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> File {
        let p = parse(src);
        assert!(
            p.diagnostics.is_empty(),
            "unexpected diagnostics: {:#?}",
            p.diagnostics
        );
        p.file
    }

    fn spec(src: &str) -> Spec {
        match ok(src).items.into_iter().find_map(|i| match i {
            Item::Spec(s) => Some(s),
            _ => None,
        }) {
            Some(s) => s,
            None => panic!("no spec"),
        }
    }

    #[test]
    fn parses_a_full_spec() {
        let s = spec(
            r#"
            spec checkout {
              tier critical
              base "origin/main"
              protect "meta.lock", "tests/acceptance/**"
              let src = ["src/**/*.ts"]

              req PAY-001 "No floats for money" {
                doc "Money is integer minor units."
                trace "tests/**"
                files src except "**/*.test.ts" must not contain /parseFloat/
                  hint "use Money.fromMinor"
                files "src/**/*.rs" must have at most 400 lines advisory
                files "src/domain/**" must not import "src/infra/**", "axios"
                added lines in "src/**" must not contain ESCAPE_HATCHES
              }

              req CLI-1 {
                run "app --help" timeout 10s env LANG = "C" expect { exit 0  stdout contains "Usage" }
                each "migrations/{name}.up.sql" requires "migrations/{name}.down.sql"
                file "README.md" exists
                file "debug.log" absent
              }
            }
            "#,
        );
        assert_eq!(s.name, "checkout");
        assert_eq!(s.items.len(), 6);
        let SpecItem::Req(r) = &s.items[4] else {
            panic!()
        };
        assert_eq!(r.id.as_ref().unwrap().name, "PAY-001");
        assert_eq!(r.items.len(), 6);
    }

    #[test]
    fn parses_cases_tables() {
        let s = spec(
            r#"spec t {
              cases "./slug {input}" timeout 5s {
                | input         | stdout        | exit |
                | "Hello World" | "hello-world" | 0    |
                | ""            | /^$/          | 1    |
              }
            }"#,
        );
        let SpecItem::Check(Check {
            kind: CheckKind::Cases { table, .. },
            ..
        }) = &s.items[0]
        else {
            panic!()
        };
        assert_eq!(table.header.len(), 3);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1].cells.len(), 3);
    }

    #[test]
    fn parses_forall() {
        let s = spec(
            r#"spec t {
              forall n in int(0, 100), s in string(0, 8, "alnum") {
                runs 50
                seed 7
                run "app {n} {s}" expect exit 0
              }
            }"#,
        );
        let SpecItem::Check(Check {
            kind: CheckKind::Forall(f),
            ..
        }) = &s.items[0]
        else {
            panic!()
        };
        assert_eq!(f.bindings.len(), 2);
        assert_eq!(f.runs.unwrap().0, 50);
        assert!(f.run.is_some());
    }

    #[test]
    fn recovers_and_reports_multiple_errors() {
        let p = parse(
            r#"spec t {
              tier
              req A { flies "x" must contain /y/ }
              protec "x"
              file "a" exists
            }"#,
        );
        let codes: Vec<_> = p.diagnostics.iter().map(|d| d.code).collect();
        assert!(codes.len() >= 2, "{codes:?}");
        assert!(p
            .diagnostics
            .iter()
            .any(|d| d.help.as_deref() == Some("did you mean `files`?")));
        assert!(p
            .diagnostics
            .iter()
            .any(|d| d.help.as_deref() == Some("did you mean `protect`?")));
    }

    #[test]
    fn rejects_checks_outside_spec() {
        let p = parse(r#"file "x" exists"#);
        assert_eq!(p.diagnostics[0].code, "E0015");
    }
}
