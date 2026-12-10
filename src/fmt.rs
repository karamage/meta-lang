//! `meta fmt`: canonical formatting for `.meta` files.
//!
//! Layout is normalized (two-space indentation, one statement per line,
//! continuation lines for `expect`/`hint`, aligned tables) while literals are
//! copied verbatim from the source, so formatting can never change meaning.
//! Comments are preserved; single blank lines between statements are kept.

use crate::diag::{Diagnostic, Source, Span};
use crate::syntax::ast::*;
use crate::syntax::lexer::Comment;
use crate::syntax::parse;

pub fn format(text: &str) -> Result<String, Vec<Diagnostic>> {
    let parsed = parse(text);
    if parsed.diagnostics.iter().any(Diagnostic::is_error) {
        return Err(parsed.diagnostics);
    }
    let src = Source::new("", text);
    let mut p = Printer {
        src: &src,
        comments: parsed.file.comments.clone(),
        next: 0,
        out: String::new(),
        indent: 0,
    };
    // Anything left after the last item: comments at the end of the file.
    let mut last = p.items(&parsed.file.items);
    while p.next < p.comments.len() {
        let c = p.comments[p.next].clone();
        if let Some(l) = last {
            if c.line > l + 1 {
                p.out.push('\n');
            }
        }
        p.out.push_str(&c.text);
        p.out.push('\n');
        last = Some(c.line);
        p.next += 1;
    }
    let mut out = p.out.trim_end().to_string();
    out.push('\n');
    Ok(out)
}

struct Printer<'a> {
    src: &'a Source,
    comments: Vec<Comment>,
    next: usize,
    out: String,
    indent: usize,
}

impl<'a> Printer<'a> {
    fn line(&self, offset: usize) -> usize {
        self.src.line_index(offset)
    }

    fn raw(&self, span: Span) -> &'a str {
        self.src.slice(span)
    }

    fn pad(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("  ");
        }
    }

    /// Emit comments that precede `start_line`, keeping single blank lines.
    fn leading(&mut self, start_line: usize, mut prev_end: Option<usize>) {
        while self.next < self.comments.len() && self.comments[self.next].line < start_line {
            let c = self.comments[self.next].clone();
            if let Some(l) = prev_end {
                if c.line > l + 1 {
                    self.out.push('\n');
                }
            }
            self.pad();
            self.out.push_str(&c.text);
            self.out.push('\n');
            prev_end = Some(c.line);
            self.next += 1;
        }
        if let Some(l) = prev_end {
            if start_line > l + 1 {
                self.out.push('\n');
            }
        }
    }

    /// Append comments that sit on `line` (after the code) to the current line.
    fn trailing(&mut self, line: usize) {
        while self.next < self.comments.len() && self.comments[self.next].line == line {
            let text = self.comments[self.next].text.clone();
            self.out.push(' ');
            self.out.push_str(&text);
            self.next += 1;
        }
    }

    /// Print a sequence of statements, each on its own line(s).
    fn block<T>(
        &mut self,
        items: &[T],
        span_of: impl Fn(&T) -> Span,
        mut print: impl FnMut(&mut Self, &T),
    ) -> Option<usize> {
        let mut prev_end: Option<usize> = None;
        for item in items {
            let span = span_of(item);
            let start = self.line(span.start);
            let end = self.line(span.end.saturating_sub(1).max(span.start));
            self.leading(start, prev_end);
            self.pad();
            print(self, item);
            self.trailing(end);
            self.out.push('\n');
            prev_end = Some(end);
        }
        prev_end
    }

    /// Flush comments inside a block before its closing brace, keeping a
    /// single blank line where the source had one.
    fn close(&mut self, close_offset: usize, mut prev_end: Option<usize>) {
        let line = self.line(close_offset);
        while self.next < self.comments.len() && self.comments[self.next].line < line {
            let c = self.comments[self.next].clone();
            if let Some(l) = prev_end {
                if c.line > l + 1 {
                    self.out.push('\n');
                }
            }
            prev_end = Some(c.line);
            self.pad();
            self.out.push_str(&c.text);
            self.out.push('\n');
            self.next += 1;
        }
    }

    fn items(&mut self, items: &[Item]) -> Option<usize> {
        self.block(items, Item::span, |p, item| match item {
            Item::Let(l) => p.let_(l),
            Item::Spec(s) => p.spec(s),
        })
    }

    fn let_(&mut self, l: &Let) {
        let v = self.value(&l.value);
        self.out.push_str(&format!("let {} = {v}", l.name.name));
    }

    fn value(&self, v: &Value) -> String {
        match v {
            Value::Str(s) => self.raw(s.span).to_string(),
            Value::Regex(r) => self.raw(r.span).to_string(),
            Value::Ref(i) => i.name.clone(),
            Value::List(items, span) => {
                let has_comment = self
                    .comments
                    .iter()
                    .any(|c| c.span.start > span.start && c.span.end < span.end);
                if has_comment {
                    return self.raw(*span).to_string();
                }
                let parts: Vec<String> = items.iter().map(|i| self.value(i)).collect();
                let inline = format!("[{}]", parts.join(", "));
                if inline.len() + self.indent * 2 <= 90 {
                    inline
                } else {
                    let pad = "  ".repeat(self.indent + 1);
                    let close = "  ".repeat(self.indent);
                    format!(
                        "[\n{}\n{close}]",
                        parts
                            .iter()
                            .map(|p| format!("{pad}{p},"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                }
            }
        }
    }

    fn values(&self, vs: &[Value]) -> String {
        vs.iter()
            .map(|v| self.value(v))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn spec(&mut self, s: &Spec) {
        self.out
            .push_str(&format!("spec {} {{\n", self.raw(s.name_span)));
        self.indent += 1;
        let last = self.block(&s.items, SpecItem::span, |p, item| p.spec_item(item));
        self.close(s.span.end - 1, last);
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }

    fn spec_item(&mut self, item: &SpecItem) {
        match item {
            SpecItem::Tier(t, _) => self.out.push_str(&format!("tier {}", t.name)),
            SpecItem::Base(b, _) => self.out.push_str(&format!("base {}", self.raw(b.span))),
            SpecItem::Protect(vs, _) => {
                let v = self.values(vs);
                self.out.push_str(&format!("protect {v}"));
            }
            SpecItem::Let(l) => self.let_(l),
            SpecItem::Req(r) => self.req(r),
            SpecItem::Check(c) => self.check(c),
        }
    }

    fn req(&mut self, r: &Req) {
        self.out.push_str("req");
        if let Some(id) = &r.id {
            self.out.push(' ');
            self.out.push_str(&id.name);
        }
        if let Some(t) = &r.title {
            self.out.push(' ');
            self.out.push_str(self.raw(t.span));
        }
        self.out.push_str(" {\n");
        self.indent += 1;
        let last = self.block(&r.items, ReqItem::span, |p, item| match item {
            ReqItem::Doc(s, _) => {
                let raw = p.raw(s.span).to_string();
                p.out.push_str(&format!("doc {raw}"));
            }
            ReqItem::Trace(vs, _) => {
                let v = p.values(vs);
                p.out.push_str(&format!("trace {v}"));
            }
            ReqItem::Check(c) => p.check(c),
        });
        self.close(r.span.end - 1, last);
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }

    /// Start a continuation line, one level deeper than the statement.
    fn cont(&mut self) {
        self.out.push('\n');
        self.indent += 1;
        self.pad();
        self.indent -= 1;
    }

    fn selection(&self, sel: &Selection) -> String {
        if sel.except.is_empty() {
            self.values(&sel.include)
        } else {
            format!(
                "{} except {}",
                self.values(&sel.include),
                self.values(&sel.except)
            )
        }
    }

    fn check(&mut self, c: &Check) {
        match &c.kind {
            CheckKind::FileExists { path } => {
                let v = self.value(path);
                self.out.push_str(&format!("file {v} exists"));
            }
            CheckKind::FileAbsent { path } => {
                let v = self.value(path);
                self.out.push_str(&format!("file {v} absent"));
            }
            CheckKind::Files { sel, assert } => {
                let s = self.selection(sel);
                let tail = match assert {
                    FilesAssert::Contain(v) => format!("must contain {}", self.value(v)),
                    FilesAssert::NotContain(v) => format!("must not contain {}", self.value(v)),
                    FilesAssert::MaxLines(n, _) => format!("must have at most {n} lines"),
                    FilesAssert::NotImport(vs) => format!("must not import {}", self.values(vs)),
                };
                self.out.push_str(&format!("files {s} {tail}"));
            }
            CheckKind::AddedLines { sel, pattern } => {
                let s = self.selection(sel);
                let v = self.value(pattern);
                self.out
                    .push_str(&format!("added lines in {s} must not contain {v}"));
            }
            CheckKind::Each { template, requires } => {
                let reqs = requires
                    .iter()
                    .map(|r| self.raw(r.span).to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.out
                    .push_str(&format!("each {} requires {reqs}", self.raw(template.span)));
            }
            CheckKind::Run(run) => self.run(run),
            CheckKind::Cases {
                cmd,
                opts,
                table,
                expects,
            } => {
                self.out.push_str(&format!("cases {}", self.raw(cmd.span)));
                self.run_opts(opts);
                self.out.push_str(" {\n");
                self.indent += 1;
                self.table(table);
                self.indent -= 1;
                self.pad();
                self.out.push('}');
                self.expects(expects);
            }
            CheckKind::Forall(f) => self.forall(f),
        }
        for m in &c.mods {
            self.cont();
            match m {
                Modifier::Hint(h, _) => {
                    let raw = self.raw(h.span).to_string();
                    self.out.push_str(&format!("hint {raw}"));
                }
                Modifier::Advisory(_) => self.out.push_str("advisory"),
            }
        }
    }

    fn run(&mut self, run: &RunSpec) {
        self.out
            .push_str(&format!("run {}", self.raw(run.cmd.span)));
        self.run_opts(&run.opts);
        self.expects(&run.expects);
    }

    fn run_opts(&mut self, opts: &[RunOpt]) {
        for o in opts {
            self.out.push(' ');
            let text = match o {
                RunOpt::Cwd(d, _) => format!("in {}", self.raw(d.span)),
                RunOpt::Timeout(_, s) => self
                    .raw(*s)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                RunOpt::Env(n, v, _) => format!("env {} = {}", n.name, self.raw(v.span)),
                RunOpt::Stdin(v, _) => format!("stdin {}", self.raw(v.span)),
            };
            self.out.push_str(&text);
        }
    }

    fn expects(&mut self, clauses: &[ExpectClause]) {
        for clause in clauses {
            self.cont();
            if clause.block {
                self.out.push_str("expect {\n");
                self.indent += 2;
                let last = self.block(&clause.items, Expect::span, |p, e| {
                    let t = p.expectation(e);
                    p.out.push_str(&t);
                });
                self.close(clause.span.end - 1, last);
                self.indent -= 1;
                self.pad();
                self.out.push('}');
                self.indent -= 1;
            } else {
                let parts: Vec<String> = clause.items.iter().map(|e| self.expectation(e)).collect();
                self.out.push_str(&format!("expect {}", parts.join(", ")));
            }
        }
    }

    fn expectation(&self, e: &Expect) -> String {
        match e {
            Expect::Exit {
                code: ExitCode::Code(c),
                ..
            } => format!("exit {c}"),
            Expect::Exit {
                code: ExitCode::Nonzero,
                ..
            } => "exit nonzero".into(),
            Expect::Stream {
                stream, negate, op, ..
            } => {
                let s = stream.name();
                let not = if *negate { "not " } else { "" };
                match op {
                    StreamOp::Empty => format!("{s} is {not}empty"),
                    StreamOp::Contains(v) => format!("{s} {not}contains {}", self.raw(v.span)),
                    StreamOp::Equals(v) => format!("{s} {not}equals {}", self.raw(v.span)),
                    StreamOp::Matches(v) => format!("{s} {not}matches {}", self.value(v)),
                }
            }
        }
    }

    fn table(&mut self, t: &Table) {
        let mut rows: Vec<(Vec<String>, usize, usize)> = Vec::new();
        let header_line = self.line(
            t.header
                .first()
                .map(|h| h.span.start)
                .unwrap_or(t.span.start),
        );
        rows.push((
            t.header.iter().map(|h| h.name.clone()).collect(),
            header_line,
            header_line,
        ));
        for r in &t.rows {
            let cells = r
                .cells
                .iter()
                .map(|c| self.raw(c.span()).to_string())
                .collect();
            rows.push((cells, r.line, r.line));
        }
        let cols = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
        let widths: Vec<usize> = (0..cols)
            .map(|i| {
                rows.iter()
                    .filter_map(|r| r.0.get(i))
                    .map(|c| c.chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let mut prev: Option<usize> = None;
        for (cells, start, end) in rows {
            self.leading(start, prev);
            self.pad();
            let mut line = String::from("|");
            for (i, c) in cells.iter().enumerate() {
                let w = widths[i];
                line.push(' ');
                line.push_str(c);
                line.push_str(&" ".repeat(w - c.chars().count()));
                line.push_str(" |");
            }
            self.out.push_str(&line);
            self.trailing(end);
            self.out.push('\n');
            prev = Some(end);
        }
        self.close(t.span.end - 1, prev);
    }

    fn forall(&mut self, f: &Forall) {
        let bindings: Vec<String> = f
            .bindings
            .iter()
            .map(|b| {
                let args: Vec<String> = b
                    .generator
                    .args
                    .iter()
                    .map(|a| self.raw(a.span()).to_string())
                    .collect();
                let has_parens = self.raw(b.generator.span).contains('(');
                if has_parens {
                    format!(
                        "{} in {}({})",
                        b.name.name,
                        b.generator.name.name,
                        args.join(", ")
                    )
                } else {
                    format!("{} in {}", b.name.name, b.generator.name.name)
                }
            })
            .collect();
        self.out
            .push_str(&format!("forall {} {{\n", bindings.join(", ")));
        self.indent += 1;
        enum Body<'r> {
            Runs(i64, Span),
            Seed(i64, Span),
            Run(&'r RunSpec),
        }
        let mut body: Vec<Body> = Vec::new();
        if let Some((n, s)) = f.runs {
            body.push(Body::Runs(n, s));
        }
        if let Some((n, s)) = f.seed {
            body.push(Body::Seed(n, s));
        }
        if let Some(r) = &f.run {
            body.push(Body::Run(r));
        }
        body.sort_by_key(|b| match b {
            Body::Runs(_, s) | Body::Seed(_, s) => s.start,
            Body::Run(r) => r.span.start,
        });
        let last = self.block(
            &body,
            |b| match b {
                Body::Runs(_, s) | Body::Seed(_, s) => *s,
                Body::Run(r) => r.span,
            },
            |p, b| match b {
                Body::Runs(n, _) => p.out.push_str(&format!("runs {n}")),
                Body::Seed(n, _) => p.out.push_str(&format!("seed {n}")),
                Body::Run(r) => p.run(r),
            },
        );
        self.close(f.body_span.end - 1, last);
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(input: &str) -> String {
        let once = format(input).unwrap_or_else(|e| panic!("{e:#?}"));
        let twice = format(&once).unwrap();
        assert_eq!(once, twice, "formatting is not idempotent");
        once
    }

    #[test]
    fn normalizes_layout() {
        let out = roundtrip(
            r#"let   src="src/**"
spec   demo{tier critical
protect "a","b"
req A   "title"{ trace "tests/**"
files src except "x" must  not contain /y/ hint "fix it"
run "make" timeout   5m expect exit 0
}}"#,
        );
        assert_eq!(
            out,
            r#"let src = "src/**"
spec demo {
  tier critical
  protect "a", "b"
  req A "title" {
    trace "tests/**"
    files src except "x" must not contain /y/
      hint "fix it"
    run "make" timeout 5m
      expect exit 0
  }
}
"#
        );
    }

    #[test]
    fn preserves_comments_and_blank_lines() {
        let input = r#"// header

spec demo {
  // the tier
  tier standard // inline

  req A {
    file "x" exists
  }
  // trailing in spec
}
// eof
"#;
        assert_eq!(roundtrip(input), input);
    }

    #[test]
    fn aligns_tables() {
        let out = roundtrip(
            r#"spec t {
  cases "./slug {input}" {
    | input | stdout |
    | "Hello World" | "hello-world" |
    | "" | _ |
  }
}"#,
        );
        assert!(out.contains("| input         | stdout        |"), "{out}");
        assert!(out.contains("| \"\"            | _             |"), "{out}");
    }

    #[test]
    fn formats_forall_and_expect_blocks() {
        let out = roundtrip(
            r#"spec t { forall n in int(0,9) , b in bool { seed 3 run "a {n} {b}" expect { exit 0 stdout is not empty } } }"#,
        );
        assert_eq!(
            out,
            r#"spec t {
  forall n in int(0, 9), b in bool {
    seed 3
    run "a {n} {b}"
      expect {
        exit 0
        stdout is not empty
      }
  }
}
"#
        );
    }

    #[test]
    fn refuses_to_format_invalid_input() {
        assert!(format("spec {").is_err());
    }
}
