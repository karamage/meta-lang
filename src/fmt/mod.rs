//! `meta fmt`: canonical, idempotent formatting for `.meta` files.
//!
//! Layout is normalized (two-space indentation, one declaration per line,
//! aligned `decision` and `cases` tables, canonical expressions) while string
//! and regex literals are copied verbatim from source spans so formatting can
//! never alter semantics. Comments and intentional single blank lines are
//! preserved.

mod arch;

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

/// Lines longer than this are broken where the layout allows it.
const MAX_WIDTH: usize = 100;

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

    fn leading(&mut self, start_line: usize, mut prev_end: Option<usize>) {
        while self.next < self.comments.len() && self.comments[self.next].line < start_line {
            let c = self.comments[self.next].clone();
            if let Some(l) = prev_end {
                if c.line > l + 1 {
                    p_newline(&mut self.out);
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
                p_newline(&mut self.out);
            }
        }
    }

    /// Emit, on their own lines, the comments that come before `line`.
    fn lead_line(&mut self, line: usize) {
        while self.next < self.comments.len() && self.comments[self.next].line < line {
            let text = self.comments[self.next].text.clone();
            self.pad();
            self.out.push_str(&text);
            self.out.push('\n');
            self.next += 1;
        }
    }

    fn lead(&mut self, span: Span) {
        let line = self.line(span.start);
        self.lead_line(line);
    }

    fn trailing(&mut self, line: usize) {
        while self.next < self.comments.len() && self.comments[self.next].line == line {
            let text = self.comments[self.next].text.clone();
            self.out.push(' ');
            self.out.push_str(&text);
            self.next += 1;
        }
    }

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

    fn close(&mut self, close_offset: usize, mut prev_end: Option<usize>) {
        let line = self.line(close_offset);
        while self.next < self.comments.len() && self.comments[self.next].line < line {
            let c = self.comments[self.next].clone();
            if let Some(l) = prev_end {
                if c.line > l + 1 {
                    p_newline(&mut self.out);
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
            Item::Include(path, _) => p.out.push_str(&format!("include {}", p.raw(path.span))),
            Item::Let(l) => p.let_(l),
            Item::Type(t) => p.type_decl(t),
            Item::Fn(f) => p.fn_decl(f),
            Item::Law(l) => p.law_decl(l),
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

    // ========================================================================
    // Formal Types, Expressions, Functions, Laws, Decisions & Machines
    // ========================================================================

    fn type_decl(&mut self, t: &TypeDecl) {
        match &t.def {
            TypeDef::Enum(variants) => {
                let joined = variants
                    .iter()
                    .map(|v| v.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ");
                let sym = if t.symmetric { "symmetric " } else { "" };
                self.out
                    .push_str(&format!("{sym}type {} = {joined}", t.name.name));
            }
            TypeDef::Alias(te) => {
                let s = self.type_expr(te);
                self.out.push_str(&format!("type {} = {s}", t.name.name));
            }
            TypeDef::Record(fields) => {
                self.out.push_str(&format!("type {} {{\n", t.name.name));
                self.indent += 1;
                let last = self.block(
                    fields,
                    |f| f.span,
                    |p, f| {
                        let ty = p.type_expr(&f.ty);
                        p.out.push_str(&format!("{}: {ty},", f.name.name));
                    },
                );
                self.close(t.span.end - 1, last);
                self.indent -= 1;
                self.pad();
                self.out.push('}');
            }
        }
    }

    fn type_expr(&self, te: &TypeExpr) -> String {
        match te {
            TypeExpr::Named(i) => i.name.clone(),
            TypeExpr::Generic { name, args, .. } => {
                let a = args
                    .iter()
                    .map(|x| self.type_expr(x))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{}<{a}>", name.name)
            }
            TypeExpr::Refined {
                base, binder, pred, ..
            } => {
                let b = self.type_expr(base);
                let p = self.expr(pred);
                if binder.name == "self" {
                    format!("{b} where {p}")
                } else {
                    format!("{b} where {}: {p}", binder.name)
                }
            }
        }
    }

    fn params(&self, params: &[Param]) -> String {
        params
            .iter()
            .map(|p| format!("{}: {}", p.name.name, self.type_expr(&p.ty)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn expr(&self, e: &Expr) -> String {
        self.expr_prec(e, 0)
    }

    fn expr_prec(&self, e: &Expr, parent_prec: u8) -> String {
        match e {
            Expr::Int(n, sp) => {
                let raw = self.raw(*sp);
                if raw.parse::<i64>().is_ok() || raw.contains('_') {
                    raw.to_string()
                } else {
                    n.to_string()
                }
            }
            Expr::Bool(b, _) => b.to_string(),
            Expr::Str(s) => self.raw(s.span).to_string(),
            Expr::Var(i) => i.name.clone(),
            Expr::List(xs, _) => {
                let inner = xs
                    .iter()
                    .map(|x| self.expr(x))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("[{inner}]")
            }
            Expr::Set(xs, _) => {
                let inner = xs
                    .iter()
                    .map(|x| self.expr(x))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{{{inner}}}")
            }
            Expr::Map(entries, _) => {
                if entries.is_empty() {
                    "{=>}".into()
                } else {
                    let inner = entries
                        .iter()
                        .map(|(k, v)| format!("{} => {}", self.expr(k), self.expr(v)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{{ {inner} }}")
                }
            }
            Expr::Record { ty, fields, .. } => {
                let inner = fields
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.name, self.expr(v)))
                    .collect::<Vec<_>>()
                    .join(", ");
                match ty {
                    Some(t) => format!("{} {{ {inner} }}", t.name),
                    None => format!("{{ {inner} }}"),
                }
            }
            Expr::With { base, updates, .. } => {
                let b = self.expr_prec(base, 95);
                let u = updates
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.name, self.expr(v)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let s = format!("{b} with {{ {u} }}");
                wrap_if(s, 95 < parent_prec)
            }
            Expr::Field { base, field, .. } => {
                format!("{}.{}", self.expr_prec(base, 100), field.name)
            }
            Expr::Index { base, index, .. } => {
                format!("{}[{}]", self.expr_prec(base, 100), self.expr(index))
            }
            Expr::Range {
                lo, hi, inclusive, ..
            } => {
                let op = if *inclusive { "..=" } else { ".." };
                let s = format!("{}{op}{}", self.expr_prec(lo, 61), self.expr_prec(hi, 61));
                wrap_if(s, 60 < parent_prec)
            }
            Expr::Unary { op, expr, .. } => {
                let inner = self.expr_prec(expr, 90);
                let s = match op {
                    UnaryOp::Neg => format!("-{inner}"),
                    UnaryOp::Not => format!("not {inner}"),
                };
                wrap_if(s, 90 < parent_prec)
            }
            Expr::Binary { op, lhs, rhs, .. } => {
                let prec = bin_prec(*op);
                let l = self.expr_prec(lhs, prec);
                let r_min = if *op == BinOp::Implies {
                    prec
                } else {
                    prec + 1
                };
                let r = self.expr_prec(rhs, r_min);
                let s = format!("{l} {} {r}", op.symbol());
                wrap_if(s, prec < parent_prec)
            }
            Expr::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                let s = format!(
                    "if {} then {} else {}",
                    self.expr(cond),
                    self.expr(then_branch),
                    self.expr(else_branch)
                );
                wrap_if(s, parent_prec > 0)
            }
            Expr::LetIn {
                name, value, body, ..
            } => {
                let s = format!(
                    "let {} = {} in {}",
                    name.name,
                    self.expr(value),
                    self.expr(body)
                );
                wrap_if(s, parent_prec > 0)
            }
            Expr::Call { func, args, .. } => {
                let a = args
                    .iter()
                    .map(|x| self.expr(x))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{}({a})", func.name)
            }
            Expr::Quantifier {
                kind,
                bindings,
                body,
                ..
            } => {
                let kw = match kind {
                    QuantKind::Forall => "forall",
                    QuantKind::Exists => "exists",
                };
                let bs = bindings
                    .iter()
                    .map(|b| {
                        let d = match &b.domain {
                            QuantDomain::Expr(e) => self.expr(e),
                            QuantDomain::Type(t) => self.type_expr(t),
                        };
                        format!("{} in {d}", b.name.name)
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let s = format!("{kw} {bs}: {}", self.expr(body));
                wrap_if(s, parent_prec > 0)
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let a = arms
                    .iter()
                    .map(|m| format!("{} => {}", self.decision_pat(&m.pat), self.expr(&m.body)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let s = format!("match {} {{ {a} }}", self.expr(scrutinee));
                wrap_if(s, parent_prec > 0)
            }
        }
    }

    fn fn_decl(&mut self, f: &FnDecl) {
        let params = self.params(&f.params);
        let ret = self.type_expr(&f.ret_ty);
        let head = format!("fn {}({params}) -> {ret} =", f.name.name);
        let body = self.expr(&f.body);
        if self.indent * 2 + head.len() + 1 + body.len() <= MAX_WIDTH {
            self.out.push_str(&format!("{head} {body}"));
            return;
        }
        // Too long for one line: the body goes on its own lines, and a
        // `match` gets one arm per line.
        let pad = "  ".repeat(self.indent + 1);
        let body = match &f.body {
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let arms: String = arms
                    .iter()
                    .map(|m| {
                        format!(
                            "{pad}  {} => {},\n",
                            self.decision_pat(&m.pat),
                            self.expr(&m.body)
                        )
                    })
                    .collect();
                format!("match {} {{\n{arms}{pad}}}", self.expr(scrutinee))
            }
            _ => body,
        };
        self.out.push_str(&format!("{head}\n{pad}{body}"));
    }

    fn law_decl(&mut self, l: &LawDecl) {
        self.out.push_str(&format!("law {}", l.name.name));
        if let Some(t) = &l.title {
            self.out.push(' ');
            self.out.push_str(self.raw(t.span));
        }
        self.out.push_str(" {\n");
        self.indent += 1;
        if let Some(d) = &l.doc {
            self.pad();
            self.out.push_str(&format!("doc {}\n", self.raw(d.span)));
        }
        self.pad();
        let body = self.expr(&l.body);
        self.out.push_str(&body);
        self.out.push('\n');
        self.close(l.span.end - 1, Some(self.line(l.body.span().end)));
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }

    fn decision_pat(&self, pat: &DecisionPat) -> String {
        match pat {
            DecisionPat::Wildcard(_) => "_".into(),
            DecisionPat::Bool(b, _) => b.to_string(),
            // Integer spellings (`1_000`) are kept as written.
            DecisionPat::Int(_, sp) | DecisionPat::Range { span: sp, .. } => {
                self.raw(*sp).split_whitespace().collect()
            }
            DecisionPat::Str(s) => self.raw(s.span).to_string(),
            DecisionPat::Ident(i) => i.name.clone(),
            DecisionPat::Some(inner, _) => format!("Some({})", self.decision_pat(inner)),
            DecisionPat::Compare { op, span, .. } => {
                let s = match op {
                    CmpPatOp::Lt => "<",
                    CmpPatOp::Le => "<=",
                    CmpPatOp::Gt => ">",
                    CmpPatOp::Ge => ">=",
                    CmpPatOp::Ne => "!=",
                };
                let raw = self.raw(*span).trim_start();
                format!("{s} {}", raw[s.len()..].trim())
            }
            DecisionPat::Or(alts, _) => alts
                .iter()
                .map(|a| self.decision_pat(a))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    fn decision_decl(&mut self, d: &DecisionDecl) {
        let params = self.params(&d.params);
        let ret = self.type_expr(&d.ret_ty);
        self.out
            .push_str(&format!("decision {}({params}) -> {ret} {{\n", d.name.name));
        self.indent += 1;
        if let Some(doc) = &d.doc {
            self.pad();
            self.out.push_str(&format!("doc {}\n", self.raw(doc.span)));
        }
        if d.policy == DecisionPolicy::FirstMatch {
            self.pad();
            self.out.push_str("policy first_match\n");
        }

        let mut table_rows: Vec<(Vec<String>, usize)> = Vec::new();
        let header_line = d
            .header
            .first()
            .map(|h| self.line(h.span.start))
            .unwrap_or_else(|| self.line(d.span.start));
        let mut h_cells: Vec<String> = d.header.iter().map(|h| h.name.clone()).collect();
        h_cells.push("->".into());
        h_cells.push(
            d.out_header
                .as_ref()
                .map(|h| h.name.clone())
                .unwrap_or_else(|| ret.clone()),
        );
        table_rows.push((h_cells, header_line));

        for r in &d.rows {
            let mut cells: Vec<String> = r.pats.iter().map(|p| self.decision_pat(p)).collect();
            cells.push("->".into());
            cells.push(self.expr(&r.output));
            table_rows.push((cells, self.line(r.span.start)));
        }

        let cols = table_rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
        let widths: Vec<usize> = (0..cols)
            .map(|i| {
                table_rows
                    .iter()
                    .filter_map(|r| r.0.get(i))
                    .map(|c| c.chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();

        let mut prev: Option<usize> = None;
        for (cells, line_no) in table_rows {
            self.leading(line_no, prev);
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
            self.trailing(line_no);
            self.out.push('\n');
            prev = Some(line_no);
        }

        if let Some(b) = &d.bind {
            let b_line = self.line(b.span.start);
            self.leading(b_line, prev);
            self.pad();
            self.bind_decl(b);
            let b_end = self.line(b.span.end.saturating_sub(1).max(b.span.start));
            self.trailing(b_end);
            self.out.push('\n');
            prev = Some(b_end);
        }

        self.close(d.span.end - 1, prev);
        self.indent -= 1;
        self.pad();
        self.out.push('}');
        self.modifiers(&d.mods);
    }

    fn bind_decl(&mut self, b: &BindDecl) {
        let proto = match b.protocol {
            BindProtocol::Cli => "cli",
            BindProtocol::Json => "json",
        };
        self.out
            .push_str(&format!("bind {proto} {}", self.raw(b.cmd.span)));
        self.run_opts(&b.opts);
        if b.traces.is_some() || b.steps.is_some() || b.seed.is_some() {
            self.out.push_str(" {\n");
            self.indent += 1;
            if let Some((n, _)) = b.traces {
                self.pad();
                self.out.push_str(&format!("traces {n}\n"));
            }
            if let Some((n, _)) = b.steps {
                self.pad();
                self.out.push_str(&format!("steps {n}\n"));
            }
            if let Some((n, _)) = b.seed {
                self.pad();
                self.out.push_str(&format!("seed {n}\n"));
            }
            self.indent -= 1;
            self.pad();
            self.out.push('}');
        }
    }

    fn machine_decl(&mut self, m: &MachineDecl) {
        self.out.push_str(&format!("machine {} {{\n", m.name.name));
        self.indent += 1;
        if let Some(doc) = &m.doc {
            self.pad();
            self.out
                .push_str(&format!("doc {}\n\n", self.raw(doc.span)));
        }

        if let Some(f) = m.state.first() {
            let line = self.line(f.span.start).saturating_sub(1);
            self.lead_line(line);
        }
        self.pad();
        self.out.push_str("state {\n");
        self.indent += 1;
        for f in &m.state {
            self.lead(f.span);
            self.pad();
            let ty = self.type_expr(&f.ty);
            let eph = if f.ephemeral { "ephemeral " } else { "" };
            self.out.push_str(&format!("{eph}{}: {ty},\n", f.name.name));
        }
        self.indent -= 1;
        self.pad();
        self.out.push_str("}\n\n");

        self.lead(m.init_span);
        self.pad();
        self.out.push_str("init {\n");
        self.indent += 1;
        for (k, v) in &m.init {
            self.lead(k.span);
            self.pad();
            let e = self.expr(v);
            self.out.push_str(&format!("{}: {e},\n", k.name));
        }
        self.indent -= 1;
        self.pad();
        self.out.push_str("}\n");

        if let Some(term) = &m.terminal {
            self.out.push('\n');
            let line = self.line(term.span().start).saturating_sub(1);
            self.lead_line(line);
            self.pad();
            let e = self.expr(term);
            self.out.push_str("terminal {\n");
            self.indent += 1;
            self.pad();
            self.out.push_str(&e);
            self.out.push('\n');
            self.indent -= 1;
            self.pad();
            self.out.push_str("}\n");
        }

        for inv in &m.invariants {
            self.out.push('\n');
            self.lead(inv.span);
            self.pad();
            self.out.push_str(&format!("invariant {}", inv.name.name));
            if let Some(t) = &inv.title {
                self.out.push(' ');
                self.out.push_str(self.raw(t.span));
            }
            self.out.push_str(" {\n");
            self.indent += 1;
            self.pad();
            let e = self.expr(&inv.expr);
            self.out.push_str(&e);
            self.out.push('\n');
            self.indent -= 1;
            self.pad();
            self.out.push_str("}\n");
        }

        for prop in &m.properties {
            self.out.push('\n');
            self.lead(prop.span);
            self.pad();
            self.out.push_str(&format!("property {}", prop.name.name));
            if let Some(t) = &prop.title {
                self.out.push(' ');
                self.out.push_str(self.raw(t.span));
            }
            if !prop.assumes.is_empty() {
                let items: Vec<String> = prop
                    .assumes
                    .iter()
                    .map(|ov| {
                        let kw = match ov.fairness {
                            Fairness::None => "unfair ",
                            f => f.keyword(),
                        };
                        format!("{kw}{}", ov.action.name)
                    })
                    .collect();
                self.out
                    .push_str(&format!(" assume {{ {} }}", items.join(", ")));
            }
            self.out.push_str(" {\n");
            self.indent += 1;
            self.pad();
            let body = crate::syntax::pretty::temporal(&prop.formula);
            self.out.push_str(&body);
            self.out.push('\n');
            self.indent -= 1;
            self.pad();
            self.out.push_str("}\n");
        }

        for (kw, preds) in [("transition", &m.transitions), ("reachable", &m.reachables)] {
            for inv in preds {
                self.out.push('\n');
                self.lead(inv.span);
                self.pad();
                self.out.push_str(&format!("{kw} {}", inv.name.name));
                if let Some(t) = &inv.title {
                    self.out.push(' ');
                    self.out.push_str(self.raw(t.span));
                }
                self.out.push_str(" {\n");
                self.indent += 1;
                self.pad();
                let e = self.expr(&inv.expr);
                self.out.push_str(&e);
                self.out.push('\n');
                self.indent -= 1;
                self.pad();
                self.out.push_str("}\n");
            }
        }

        for act in &m.actions {
            self.out.push('\n');
            self.lead(act.span);
            self.pad();
            let params = self.params(&act.params);
            self.out.push_str(&format!(
                "{}action {}({params})",
                act.fairness.keyword(),
                act.name.name
            ));
            if let Some((w, _)) = act.weight {
                self.out.push_str(&format!(" weight {w}"));
            }
            if !act.costs.is_empty() {
                let cs: Vec<String> = act
                    .costs
                    .iter()
                    .map(|(c, v, _)| format!("{} = {v}", c.name))
                    .collect();
                self.out.push_str(&format!(" cost {}", cs.join(", ")));
            }
            self.out.push_str(" {\n");
            self.indent += 1;
            for l in &act.locals {
                self.lead(l.span);
                self.pad();
                let ty = self.type_expr(&l.ty);
                let e = self.expr(&l.init);
                self.out
                    .push_str(&format!("var {}: {ty} = {e}\n", l.name.name));
            }
            if let Some(req) = &act.require {
                self.lead(req.span());
                self.pad();
                let e = self.expr(req);
                self.out.push_str(&format!("require {e}\n"));
            }
            for st in &act.steps {
                self.lead(st.span);
                self.pad();
                match &st.label {
                    Some(l) => self.out.push_str(&format!("step {} {{\n", l.name)),
                    None => self.out.push_str("step {\n"),
                }
                self.indent += 1;
                for (cvar, cexpr) in &st.choices {
                    self.pad();
                    let e = self.expr(cexpr);
                    self.out.push_str(&format!("choose {} in {e}\n", cvar.name));
                }
                if let Some(aw) = &st.await_ {
                    self.pad();
                    let e = self.expr(aw);
                    self.out.push_str(&format!("await {e}\n"));
                }
                for (k, v) in &st.assigns {
                    self.lead(k.span);
                    self.pad();
                    let e = self.expr(v);
                    self.out.push_str(&format!("{} = {e}\n", k.name));
                }
                self.indent -= 1;
                self.pad();
                self.out.push_str("}\n");
            }
            if let Some(ens) = &act.ensure {
                self.lead(ens.span());
                self.pad();
                let e = self.expr(ens);
                self.out.push_str(&format!("ensure {e}\n"));
            }
            self.indent -= 1;
            self.pad();
            self.out.push_str("}\n");
        }

        for ex in &m.expects {
            self.out.push('\n');
            self.lead(ex.span);
            self.pad();
            self.out.push_str(&format!(
                "expect {}\n",
                crate::syntax::pretty::quant_expect(ex)
            ));
        }

        if let Some(v) = &m.verify_cfg {
            self.out.push('\n');
            self.lead(v.span);
            self.pad();
            self.out.push_str("verify {\n");
            self.indent += 1;
            if let Some((n, _)) = v.depth {
                self.pad();
                self.out.push_str(&format!("depth {n}\n"));
            }
            if let Some((n, _)) = v.max_states {
                self.pad();
                self.out.push_str(&format!("max_states {n}\n"));
            }
            if let Some((b, _)) = v.deadlocks {
                self.pad();
                self.out.push_str(&format!("deadlocks {b}\n"));
            }
            if let Some((b, _)) = v.reachability {
                self.pad();
                self.out.push_str(&format!("reachability {b}\n"));
            }
            if let Some((n, _)) = v.threads {
                self.pad();
                self.out.push_str(&format!("threads {n}\n"));
            }
            if let Some((b, _)) = v.crashes {
                self.pad();
                self.out.push_str(&format!("crashes {b}\n"));
            }
            self.indent -= 1;
            self.pad();
            self.out.push_str("}\n");
        }

        if let Some(b) = &m.bind {
            self.out.push('\n');
            self.lead(b.span);
            self.pad();
            self.bind_decl(b);
            self.out.push('\n');
        }

        // Advance comment cursor past any comments inside machine body so they aren't duplicated at end
        let close_line = self.line(m.span.end.saturating_sub(1));
        while self.next < self.comments.len() && self.comments[self.next].line < close_line {
            self.next += 1;
        }
        self.indent -= 1;
        self.pad();
        self.out.push('}');
        self.modifiers(&m.mods);
    }

    // ========================================================================
    // Spec, Req & Gate Checks
    // ========================================================================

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
            SpecItem::Type(t) => self.type_decl(t),
            SpecItem::Fn(f) => self.fn_decl(f),
            SpecItem::Law(l) => self.law_decl(l),
            SpecItem::Decision(d) => self.decision_decl(d),
            SpecItem::Machine(m) => self.machine_decl(m),
            SpecItem::Adr(a) => self.adr_decl(a),
            SpecItem::Component(c) => self.component_decl(c),
            SpecItem::Waive(w) => self.waive_decl(w),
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
        if !r.per.is_empty() {
            let ids = r
                .per
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            self.out.push_str(&format!(" per {ids}"));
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
            ReqItem::Law(l) => p.law_decl(l),
            ReqItem::Decision(d) => p.decision_decl(d),
            ReqItem::Machine(m) => p.machine_decl(m),
            ReqItem::Check(c) => p.check(c),
        });
        self.close(r.span.end - 1, last);
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }

    fn cont(&mut self) {
        self.out.push('\n');
        self.indent += 1;
        self.pad();
        self.indent -= 1;
    }

    fn modifiers(&mut self, mods: &[Modifier]) {
        for m in mods {
            self.cont();
            match m {
                Modifier::Hint(h, _) => {
                    let raw = self.raw(h.span).to_string();
                    self.out.push_str(&format!("hint {raw}"));
                }
                Modifier::Advisory(_) => self.out.push_str("advisory"),
                Modifier::Per(ids, _) => {
                    let s = ids
                        .iter()
                        .map(|i| i.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.out.push_str(&format!("per {s}"));
                }
            }
        }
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
                    FilesAssert::AcyclicImports => "must have acyclic imports".to_string(),
                    FilesAssert::Indexed(None) => "must be indexed".to_string(),
                    FilesAssert::Indexed(Some(v)) => {
                        format!("must be indexed in {}", self.value(v))
                    }
                };
                self.out.push_str(&format!("files {s} {tail}"));
            }
            CheckKind::Layers { layers } => {
                let parts: Vec<String> = layers.iter().map(|v| self.value(v)).collect();
                let inline = format!("layers [{}]", parts.join(", "));
                if inline.len() + self.indent * 2 <= 90 {
                    self.out.push_str(&inline);
                } else {
                    self.out.push_str("layers [\n");
                    self.indent += 1;
                    for p in &parts {
                        self.pad();
                        self.out.push_str(&format!("{p},\n"));
                    }
                    self.indent -= 1;
                    self.pad();
                    self.out.push(']');
                }
            }
            CheckKind::Json { path, rules } => {
                let p = self.value(path);
                self.out.push_str(&format!("json {p} {{\n"));
                self.indent += 1;
                for r in rules {
                    self.pad();
                    let sel = self.raw(r.selector.span);
                    let op = match &r.op {
                        JsonRuleOp::Exists => "exists".to_string(),
                        JsonRuleOp::Absent => "absent".to_string(),
                        JsonRuleOp::Eq(v) => format!("== {}", fmt_json_expected(v)),
                        JsonRuleOp::Ne(v) => format!("!= {}", fmt_json_expected(v)),
                        JsonRuleOp::Lt(n) => format!("< {n}"),
                        JsonRuleOp::Le(n) => format!("<= {n}"),
                        JsonRuleOp::Gt(n) => format!("> {n}"),
                        JsonRuleOp::Ge(n) => format!(">= {n}"),
                        JsonRuleOp::Contains(s) => format!("contains {}", self.raw(s.span)),
                        JsonRuleOp::Matches(v) => format!("matches {}", self.value(v)),
                        JsonRuleOp::HasKey(s) => format!("has_key {}", self.raw(s.span)),
                        JsonRuleOp::NotHasKey(s) => format!("not has_key {}", self.raw(s.span)),
                    };
                    self.out.push_str(&format!("{sel} {op}\n"));
                }
                self.indent -= 1;
                self.pad();
                self.out.push('}');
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
            CheckKind::LockSymbol { symbol, file } => {
                let sym = self.raw(symbol.span).to_string();
                if let Some(f) = file {
                    let fp = self.value(f);
                    self.out.push_str(&format!("lock symbol {sym} in {fp}"));
                } else {
                    self.out.push_str(&format!("lock symbol {sym}"));
                }
            }
            CheckKind::LockLabel { tag } => {
                let t = self.raw(tag.span).to_string();
                self.out.push_str(&format!("lock label {t}"));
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
        self.modifiers(&c.mods);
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
            let line_no = self.line(r.span.start);
            let cells = r
                .cells
                .iter()
                .map(|c| self.raw(c.span()).to_string())
                .collect();
            rows.push((cells, line_no, line_no));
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

fn p_newline(out: &mut String) {
    if !out.ends_with("\n\n") && !out.is_empty() {
        out.push('\n');
    }
}

fn wrap_if(s: String, cond: bool) -> String {
    if cond {
        format!("({s})")
    } else {
        s
    }
}

fn bin_prec(op: BinOp) -> u8 {
    match op {
        BinOp::Iff => 10,
        BinOp::Implies => 20,
        BinOp::Or => 30,
        BinOp::And => 40,
        BinOp::Eq
        | BinOp::Ne
        | BinOp::Lt
        | BinOp::Le
        | BinOp::Gt
        | BinOp::Ge
        | BinOp::In
        | BinOp::NotIn => 50,
        BinOp::Add | BinOp::Sub => 70,
        BinOp::Mul | BinOp::Div | BinOp::Rem => 80,
    }
}

fn fmt_json_expected(v: &JsonExpected) -> String {
    match v {
        JsonExpected::Null => "null".to_string(),
        JsonExpected::Bool(b) => b.to_string(),
        JsonExpected::Int(n) => n.to_string(),
        JsonExpected::Str(s) => serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\"")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_match_bodies_get_one_arm_per_line() {
        let input = "type T = Alpha | Beta | Gamma\nfn f(t: T, n: Int) -> Int = match t { Alpha => n * 1000 + 1, Beta => n * 2000 + 2, Gamma => n * 3000 + 3 }\n";
        let out = format(input).expect("formats cleanly");
        assert!(
            out.contains("fn f(t: T, n: Int) -> Int =\n  match t {\n    Alpha => n * 1000 + 1,\n"),
            "{out}"
        );
        assert_eq!(
            format(&out).expect("re-formats"),
            out,
            "formatting must be idempotent"
        );
    }

    #[test]
    fn idempotent_on_formal_constructs() {
        let input = r#"// Top comment
type Status = Pending|Funded|Released
type Cents = Int where self >= 0 and self <= 1000

fn fee(x: Cents) -> Int = if x < 100 then 0 else x / 20

spec demo {
  tier standard

  decision allow(s: Status, x: Cents) -> Bool {
    |s|x|->|Bool|
    |Pending|0..=100|->|true|
    |Pending|101..=1000|->|false|
    |Funded, Released|_|->|false|
  }

  machine Wallet {
    state { status: Status, balance: Cents }
    init { status: Pending, balance: 0 }
    invariant NonNeg { balance >= 0 }
    action fund(a: Cents) {
      require status == Pending and a > 0
      step { status = Funded, balance = a }
      ensure balance == a
    }
  }
}
"#;
        let once = format(input).expect("formats cleanly");
        let twice = format(&once).expect("re-formats cleanly");
        assert_eq!(once, twice, "formatter must be idempotent:\n{once}");
        assert!(
            once.contains("| s                | x          | -> | Bool  |"),
            "{once}"
        );
    }

    #[test]
    fn machines_keep_comments_and_new_syntax() {
        let input = r#"spec s {
  machine M {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    // progress
    property P { n == 0 leads_to n == 2 }
    reachable Two { n == 2 }
    transition Up { n >= old.n }
    // the worker
    fair action work() {
      var t: Int = 0
      require n < 2
      step read { t = n }
      // write back
      step write { await n == t  n = t + 1 }
    }
    strong fair action noop() { require n == 2  step { n = n } }
    fault action glitch() { require false  step { n = 0 } }
    verify { threads 2  crashes true }
  }
}
"#;
        let out = format(input).expect("formats cleanly");
        for needle in [
            "    // progress\n    property P {\n      n == 0 leads_to n == 2\n    }",
            "    transition Up {",
            "    reachable Two {",
            "    // the worker\n    fair action work() {\n      var t: Int = 0\n      require n < 2\n      step read {",
            "      // write back\n      step write {\n        await n == t\n        n = t + 1\n      }",
            "    strong fair action noop() {",
            "    fault action glitch() {",
            "      threads 2\n      crashes true",
        ] {
            assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
        }
        assert_eq!(
            format(&out).expect("formats cleanly"),
            out,
            "not idempotent"
        );
    }
}
