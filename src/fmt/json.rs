//! Rendering JSON pointer rules and typed contracts.
use super::*;

impl Printer<'_> {
    pub(super) fn json_contract(&mut self, c: &JsonContract) {
        let path = self.value(&c.path);
        let at = c
            .pointer
            .as_ref()
            .map(|p| format!(" at {}", self.raw(p.span)))
            .unwrap_or_default();
        let mode = if c.each { "each" } else { "as" };
        let ty = self.type_expr(&c.ty);
        self.out.push_str(&format!(
            "json {path}{at} {mode} {}: {ty} {{\n",
            c.binding.name
        ));
        self.indent += 1;
        let end = self.block(&c.ensures, Expr::span, |p, expr| {
            p.out.push_str(&format!("ensure {}", p.expr(expr)));
        });
        self.close(c.span.end.saturating_sub(1), end);
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }

    pub(super) fn json_rules(&mut self, path: &Value, rules: &[JsonRule]) {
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
}

fn fmt_json_expected(v: &JsonExpected) -> String {
    match v {
        JsonExpected::Null => "null".to_string(),
        JsonExpected::Bool(b) => b.to_string(),
        JsonExpected::Int(n) => n.to_string(),
        JsonExpected::Str(s) => serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\"")),
    }
}
