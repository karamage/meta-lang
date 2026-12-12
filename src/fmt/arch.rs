//! Canonical formatting for `adr`, `component`, and `waive` declarations.

use super::*;

impl Printer<'_> {
    pub(super) fn adr_decl(&mut self, a: &AdrDecl) {
        let title = self.raw(a.title.span).to_string();
        self.out
            .push_str(&format!("adr {} {title} {{\n", a.id.name));
        self.indent += 1;
        if let Some(st) = &a.statement {
            self.pad();
            let raw = self.raw(st.span).to_string();
            self.out.push_str(&format!("statement {raw}\n"));
        }
        if let Some(rat) = &a.rationale {
            self.pad();
            let raw = self.raw(rat.span).to_string();
            self.out.push_str(&format!("rationale {raw}\n"));
        }
        for (slug, reason, _) in &a.rejected {
            self.pad();
            let raw = self.raw(reason.span).to_string();
            self.out.push_str(&format!("reject {} {raw}\n", slug.name));
        }
        if !a.governs.is_empty() {
            self.pad();
            let ids = a
                .governs
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            self.out.push_str(&format!("governs {ids}\n"));
        }
        if let Some(st) = &a.status {
            self.pad();
            self.out.push_str(&format!("status {}\n", st.name));
        }
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }

    pub(super) fn component_decl(&mut self, c: &ComponentDecl) {
        self.out.push_str(&format!("component {}", c.id.name));
        if let Some(t) = &c.title {
            let raw = self.raw(t.span).to_string();
            self.out.push_str(&format!(" {raw}"));
        }
        self.out.push_str(" {\n");
        self.indent += 1;
        if let Some(d) = &c.doc {
            self.pad();
            let raw = self.raw(d.span).to_string();
            self.out.push_str(&format!("doc {raw}\n"));
        }
        if let Some(p) = &c.parent {
            self.pad();
            self.out.push_str(&format!("parent {}\n", p.name));
        }
        if c.external {
            self.pad();
            self.out.push_str("external\n");
        }
        if c.internal {
            self.pad();
            self.out.push_str("internal\n");
        }
        if !c.owns.is_empty() {
            self.pad();
            let v = self.values(&c.owns);
            self.out.push_str(&format!("owns {v}\n"));
        }
        if !c.packages.is_empty() {
            self.pad();
            let v = self.values(&c.packages);
            self.out.push_str(&format!("packages {v}\n"));
        }
        if !c.uses.is_empty() {
            self.pad();
            let ids = c
                .uses
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            self.out.push_str(&format!("uses {ids}\n"));
        }
        for f in &c.forbids {
            self.pad();
            let targets = f
                .targets
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            self.out.push_str(&format!("forbids {targets}"));
            if !f.per.is_empty() {
                let ids = f
                    .per
                    .iter()
                    .map(|i| i.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.out.push_str(&format!(" per {ids}"));
            }
            if let Some(r) = &f.reason {
                let raw = self.raw(r.span).to_string();
                self.out.push_str(&format!(" reason {raw}"));
            }
            self.out.push('\n');
        }
        for ls in &c.lock_symbols {
            self.pad();
            let sym = self.raw(ls.symbol.span).to_string();
            if let Some(file) = &ls.file {
                let fp = self.value(file);
                self.out.push_str(&format!("lock symbol {sym} in {fp}\n"));
            } else {
                self.out.push_str(&format!("lock symbol {sym}\n"));
            }
        }
        for tag in &c.lock_labels {
            self.pad();
            let raw = self.raw(tag.span).to_string();
            self.out.push_str(&format!("lock label {raw}\n"));
        }
        if !c.verified_by.is_empty() {
            self.pad();
            let v = self.values(&c.verified_by);
            self.out.push_str(&format!("verified_by {v}\n"));
        }
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }

    pub(super) fn waive_decl(&mut self, w: &WaiveDecl) {
        let target = self.raw(w.target.span).to_string();
        self.out.push_str(&format!("waive {target}"));
        if let Some(sc) = &w.scope {
            let v = self.value(sc);
            self.out.push_str(&format!(" in {v}"));
        }
        self.out.push_str(" {\n");
        self.indent += 1;
        self.pad();
        let reason = self.raw(w.reason.span).to_string();
        self.out.push_str(&format!("reason {reason}\n"));
        if let Some(exp) = &w.expires {
            self.pad();
            let raw = self.raw(exp.span).to_string();
            self.out.push_str(&format!("expires {raw}\n"));
        }
        self.indent -= 1;
        self.pad();
        self.out.push('}');
    }
}
