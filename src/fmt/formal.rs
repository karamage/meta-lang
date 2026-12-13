//! Formatting helpers for newer formal blocks (`scenario`) to keep `fmt/mod.rs` concise.

use crate::syntax::ast::{ScenarioDecl, ScenarioStep};

use super::Printer;

impl Printer<'_> {
    pub(super) fn scenario_decl(&mut self, sc: &ScenarioDecl) {
        self.out.push('\n');
        self.lead(sc.span);
        self.pad();
        self.out
            .push_str(&format!("scenario {} {{\n", sc.name.name));
        self.indent += 1;
        for step in &sc.steps {
            match step {
                ScenarioStep::Call { action, args, span }
                | ScenarioStep::Reject { action, args, span } => {
                    self.lead(*span);
                    self.pad();
                    let kw = if matches!(step, ScenarioStep::Reject { .. }) {
                        "reject"
                    } else {
                        "call"
                    };
                    let arg_str: Vec<String> = args
                        .iter()
                        .map(|(k, e)| format!("{}: {}", k.name, self.expr(e)))
                        .collect();
                    self.out
                        .push_str(&format!("{kw} {}({})\n", action.name, arg_str.join(", ")));
                }
                ScenarioStep::Expect { expr, span } => {
                    self.lead(*span);
                    self.pad();
                    let e = self.expr(expr);
                    self.out.push_str(&format!("expect {e}\n"));
                }
            }
        }
        self.indent -= 1;
        self.pad();
        self.out.push_str("}\n");
    }
}
