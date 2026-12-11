//! `--emit scaffold-py|scaffold-ts|scaffold-go|scaffold-rust`: generate
//! ready-to-run Model-Based Testing (MBT) conformance adapters implementing
//! the `meta-machine/v1` and `meta-decision/v1` JSON protocols.
//!
//! Inspired by FizzBee's `mbt/generator`, adapted to `meta-lang`'s language-
//! agnostic JSON stdin/stdout conformance protocol.

use crate::ir::Gate;
use crate::sema::types::Ty;
use crate::sema::Val;
use crate::syntax::pretty;
use crate::verify::{VerifiedDecision, VerifiedMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaffoldLang {
    Python,
    TypeScript,
    Go,
    Rust,
}

pub(super) fn scaffold(gate: &Gate, spec_rel: &str, lang: ScaffoldLang) -> String {
    match lang {
        ScaffoldLang::Python => python(gate, spec_rel),
        ScaffoldLang::TypeScript => typescript(gate, spec_rel),
        ScaffoldLang::Go => go(gate, spec_rel),
        ScaffoldLang::Rust => rust(gate, spec_rel),
    }
}

// ============================================================================
// Python (`--emit scaffold-py`)
// ============================================================================

fn py_type(ty: &Ty) -> String {
    match ty.base() {
        Ty::Int => "int".into(),
        Ty::Bool => "bool".into(),
        Ty::Str | Ty::Enum(_) => "str".into(),
        Ty::List(t) | Ty::Set(t) => format!("list[{}]", py_type(t)),
        Ty::Map(k, v) => format!("dict[{}, {}]", py_type(k), py_type(v)),
        Ty::Option(t) => format!("{} | None", py_type(t)),
        Ty::Record(_) | Ty::AnonRecord(_) => "dict[str, Any]".into(),
        _ => "Any".into(),
    }
}

fn py_val(v: &Val) -> String {
    match v {
        Val::Int(n) => n.to_string(),
        Val::Bool(true) => "True".into(),
        Val::Bool(false) => "False".into(),
        Val::Str(s) | Val::Enum { variant: s, .. } => {
            serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
        }
        Val::Option(None) => "None".into(),
        Val::Option(Some(inner)) => py_val(inner),
        Val::List(xs) => format!("[{}]", xs.iter().map(py_val).collect::<Vec<_>>().join(", ")),
        Val::Set(xs) => format!("[{}]", xs.iter().map(py_val).collect::<Vec<_>>().join(", ")),
        Val::Map(entries) => {
            let inner = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", py_val(k), py_val(v)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{{inner}}}")
        }
        Val::Record(fs) => {
            let inner = fs
                .iter()
                .map(|(k, v)| format!("{k:?}: {}", py_val(v)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{{inner}}}")
        }
        Val::Range { lo, hi } => format!("{{\"lo\": {lo}, \"hi\": {hi}}}"),
    }
}

fn python(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!(
        "#!/usr/bin/env python3\n\
         \"\"\"Model-Based Testing adapter scaffold generated from `{spec_rel}` by meta-lang.\n\n\
         Wire each method below to your real implementation, then bind it in `{spec_rel}`:\n\
           bind json \"python3 adapter.py\"\n\
         \"\"\"\n\
         from __future__ import annotations\n\
         import json\n\
         import sys\n\
         from typing import Any\n\n"
    );

    for d in &gate.proof.decisions {
        out.push_str(&py_decision(d));
    }
    for m in &gate.proof.machines {
        out.push_str(&py_machine(m));
    }

    out.push_str("def main() -> None:\n");
    out.push_str("    req = json.load(sys.stdin)\n");
    out.push_str("    proto = req.get(\"protocol\")\n");
    if !gate.proof.decisions.is_empty() {
        out.push_str("    if proto == \"meta-decision/v1\":\n");
        out.push_str("        name = req[\"decision\"]\n");
        out.push_str("        args = req[\"args\"]\n");
        for (i, d) in gate.proof.decisions.iter().enumerate() {
            let kw = if i == 0 { "if" } else { "elif" };
            let call_args = d
                .params
                .iter()
                .map(|(p, _)| format!("{p}=args[\"{p}\"]"))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "        {kw} name == \"{}\":\n            json.dump({}({call_args}), sys.stdout)\n            return\n",
                d.name, d.name
            ));
        }
        out.push_str("        raise SystemExit(f\"unknown decision: {name}\")\n");
    }
    if !gate.proof.machines.is_empty() {
        out.push_str("    if proto == \"meta-machine/v1\":\n");
        out.push_str("        name = req[\"machine\"]\n");
        for (i, m) in gate.proof.machines.iter().enumerate() {
            let kw = if i == 0 { "if" } else { "elif" };
            out.push_str(&format!(
                "        {kw} name == \"{0}\":\n            json.dump({0}Adapter().replay(req[\"steps\"]), sys.stdout)\n            return\n",
                m.name
            ));
        }
        out.push_str("        raise SystemExit(f\"unknown machine: {name}\")\n");
    }
    out.push_str("    raise SystemExit(f\"unsupported protocol: {proto}\")\n\n");
    out.push_str("if __name__ == \"__main__\":\n    main()\n");
    out
}

fn py_decision(d: &VerifiedDecision) -> String {
    let params = d
        .params
        .iter()
        .map(|(n, ty)| format!("{n}: {}", py_type(ty)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "def {}({params}) -> {}:\n\
         \x20   \"\"\"Decision `{}` — replace with your real implementation.\"\"\"\n\
         \x20   raise NotImplementedError(\"implement `{}`\")\n\n",
        d.name,
        py_type(&d.ret_ty),
        d.name,
        d.name
    )
}

fn py_machine(m: &VerifiedMachine) -> String {
    let mut out = format!("class {}Adapter:\n", m.name);
    out.push_str("    def __init__(self) -> None:\n");
    for (fname, fty) in &m.state_fields {
        let init_v = m
            .init_state
            .get(fname)
            .map(py_val)
            .unwrap_or_else(|| "None".into());
        out.push_str(&format!(
            "        self.{fname}: {} = {init_v}\n",
            py_type(fty)
        ));
    }
    out.push('\n');
    out.push_str("    def state(self) -> dict[str, Any]:\n        return {\n");
    for (fname, _) in &m.state_fields {
        out.push_str(&format!("            \"{fname}\": self.{fname},\n"));
    }
    out.push_str("        }\n\n");

    for act in &m.decl.actions {
        let params = act
            .params
            .iter()
            .map(|p| p.name.name.as_str())
            .collect::<Vec<_>>();
        let sig = if params.is_empty() {
            "self".to_string()
        } else {
            format!("self, {}", params.join(", "))
        };
        let req_comment = act
            .require
            .as_ref()
            .map(|r| format!("  # require: {}", pretty::expr_top(r)))
            .unwrap_or_default();
        out.push_str(&format!(
            "    def {}({sig}) -> tuple[bool, str | None]:{req_comment}\n\
             \x20       # Return (True, None) on success, or (False, reason) without mutating state when disabled.\n\
             \x20       raise NotImplementedError(\"implement `{}.{}`\")\n\n",
            act.name.name, m.name, act.name.name
        ));
    }

    out.push_str("    def replay(self, steps: list[dict[str, Any]]) -> dict[str, Any]:\n");
    out.push_str("        init = self.state()\n");
    out.push_str("        out = []\n");
    out.push_str("        for s in steps:\n");
    out.push_str("            fn = getattr(self, s[\"action\"])\n");
    out.push_str("            ok, err = fn(**s.get(\"args\", {}))\n");
    out.push_str("            entry: dict[str, Any] = {\"ok\": ok, \"state\": self.state()}\n");
    out.push_str("            if err:\n                entry[\"error\"] = err\n");
    out.push_str("            out.append(entry)\n");
    out.push_str("        return {\"init\": init, \"steps\": out}\n\n");
    out
}

// ============================================================================
// TypeScript (`--emit scaffold-ts`)
// ============================================================================

fn ts_type(ty: &Ty) -> String {
    match ty.base() {
        Ty::Int => "number".into(),
        Ty::Bool => "boolean".into(),
        Ty::Str | Ty::Enum(_) => "string".into(),
        Ty::List(t) | Ty::Set(t) => format!("{}[]", ts_type(t)),
        Ty::Map(_, v) => format!("Record<string, {}>", ts_type(v)),
        Ty::Option(t) => format!("{} | null", ts_type(t)),
        Ty::Record(_) | Ty::AnonRecord(_) => "Record<string, unknown>".into(),
        _ => "unknown".into(),
    }
}

fn typescript(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!(
        "// Model-Based Testing adapter scaffold generated from `{spec_rel}` by meta-lang.\n\
         // Run with: npx tsx adapter.ts  (or: bun run adapter.ts)\n\
         // Bind in `{spec_rel}`: bind json \"npx tsx adapter.ts\"\n\n\
         import * as fs from \"node:fs\";\n\n"
    );

    for d in &gate.proof.decisions {
        let params = d
            .params
            .iter()
            .map(|(n, ty)| format!("{n}: {}", ts_type(ty)))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "export function {}({params}): {} {{\n  throw new Error(\"implement `{}`\");\n}}\n\n",
            d.name,
            ts_type(&d.ret_ty),
            d.name
        ));
    }

    for m in &gate.proof.machines {
        out.push_str(&format!("export interface {}State {{\n", m.name));
        for (fname, fty) in &m.state_fields {
            out.push_str(&format!("  {fname}: {};\n", ts_type(fty)));
        }
        out.push_str("}\n\n");
        out.push_str(&format!("export class {}Adapter {{\n", m.name));
        out.push_str(&format!("  private s: {}State = {{\n", m.name));
        for (fname, _) in &m.state_fields {
            let init_v = m
                .init_state
                .get(fname)
                .map(|v| serde_json::to_string(&v.to_json()).unwrap_or_else(|_| "null".into()))
                .unwrap_or_else(|| "null".into());
            out.push_str(&format!("    {fname}: {init_v},\n"));
        }
        out.push_str("  };\n\n");
        out.push_str(&format!(
            "  state(): {}State {{ return {{ ...this.s }}; }}\n\n",
            m.name
        ));
        for act in &m.decl.actions {
            let params = act
                .params
                .iter()
                .map(|p| format!("{}: unknown", p.name.name))
                .collect::<Vec<_>>()
                .join(", ");
            let req = act
                .require
                .as_ref()
                .map(|r| format!(" // require: {}", pretty::expr_top(r)))
                .unwrap_or_default();
            out.push_str(&format!(
                "  {}({params}): {{ ok: boolean; error?: string }} {{{req}\n    throw new Error(\"implement `{}.{}`\");\n  }}\n\n",
                act.name.name, m.name, act.name.name
            ));
        }
        out.push_str(
            "  replay(steps: Array<{ action: string; args: Record<string, unknown> }>) {\n",
        );
        out.push_str("    const init = this.state();\n");
        out.push_str("    const out = steps.map((step) => {\n");
        out.push_str("      let res: { ok: boolean; error?: string };\n");
        out.push_str("      switch (step.action) {\n");
        for act in &m.decl.actions {
            let args = act
                .params
                .iter()
                .map(|p| format!("step.args[\"{}\"]", p.name.name))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "        case \"{0}\": res = this.{0}({args}); break;\n",
                act.name.name
            ));
        }
        out.push_str("        default: throw new Error(`unknown action: ${step.action}`);\n");
        out.push_str("      }\n");
        out.push_str("      return { ok: res.ok, ...(res.error ? { error: res.error } : {}), state: this.state() };\n");
        out.push_str("    });\n");
        out.push_str("    return { init, steps: out };\n  }\n}\n\n");
    }

    out.push_str("const req = JSON.parse(fs.readFileSync(0, \"utf8\"));\n");
    if !gate.proof.decisions.is_empty() {
        out.push_str("if (req.protocol === \"meta-decision/v1\") {\n");
        for d in &gate.proof.decisions {
            let args = d
                .params
                .iter()
                .map(|(p, _)| format!("req.args[\"{p}\"]"))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "  if (req.decision === \"{0}\") {{ process.stdout.write(JSON.stringify({0}({args}))); process.exit(0); }}\n",
                d.name
            ));
        }
        out.push_str("}\n");
    }
    if !gate.proof.machines.is_empty() {
        out.push_str("if (req.protocol === \"meta-machine/v1\") {\n");
        for m in &gate.proof.machines {
            out.push_str(&format!(
                "  if (req.machine === \"{0}\") {{ process.stdout.write(JSON.stringify(new {0}Adapter().replay(req.steps))); process.exit(0); }}\n",
                m.name
            ));
        }
        out.push_str("}\n");
    }
    out.push_str("throw new Error(`unsupported request: ${req.protocol}`);\n");
    out
}

// ============================================================================
// Go (`--emit scaffold-go`)
// ============================================================================

fn go_type(ty: &Ty) -> String {
    match ty.base() {
        Ty::Int => "int64".into(),
        Ty::Bool => "bool".into(),
        Ty::Str | Ty::Enum(_) => "string".into(),
        Ty::List(t) | Ty::Set(t) => format!("[]{}", go_type(t)),
        Ty::Map(k, v) => format!("map[{}]{}", go_type(k), go_type(v)),
        Ty::Option(t) => format!("*{}", go_type(t)),
        _ => "any".into(),
    }
}

fn go_pascal(s: &str) -> String {
    s.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut cs = p.chars();
            match cs.next() {
                Some(c) => format!("{}{}", c.to_ascii_uppercase(), cs.as_str()),
                None => String::new(),
            }
        })
        .collect()
}

fn go(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!(
        "// Model-Based Testing adapter scaffold generated from `{spec_rel}` by meta-lang.\n\
         // Bind in `{spec_rel}`: bind json \"go run adapter.go\"\n\n\
         package main\n\n\
         import (\n\
         \t\"encoding/json\"\n\
         \t\"fmt\"\n\
         \t\"os\"\n\
         )\n\n"
    );

    for d in &gate.proof.decisions {
        let params: Vec<String> = d
            .params
            .iter()
            .map(|(p, t)| format!("{p} {}", go_type(t)))
            .collect();
        out.push_str(&format!(
            "func {}({}) {} {{\n\tpanic(\"implement decision `{}`\")\n}}\n\n",
            go_pascal(&d.name),
            params.join(", "),
            go_type(&d.ret_ty),
            d.name
        ));
    }

    for m in &gate.proof.machines {
        out.push_str(&format!("type {}State struct {{\n", m.name));
        for (fname, fty) in &m.state_fields {
            out.push_str(&format!(
                "\t{} {} `json:\"{}\"`\n",
                go_pascal(fname),
                go_type(fty),
                fname
            ));
        }
        out.push_str("}\n\n");
        out.push_str(&format!(
            "type {}Adapter struct {{ State {}State }}\n\n",
            m.name, m.name
        ));
        out.push_str(&format!(
            "func New{}Adapter() *{}Adapter {{\n\treturn &{}Adapter{{}}\n}}\n\n",
            m.name, m.name, m.name
        ));
        for act in &m.decl.actions {
            let req = act
                .require
                .as_ref()
                .map(|r| format!(" // require: {}", pretty::expr_top(r)))
                .unwrap_or_default();
            out.push_str(&format!(
                "func (a *{}Adapter) {}(args map[string]any) (bool, string) {{{req}\n\tpanic(\"implement {}.{}\")\n}}\n\n",
                m.name,
                go_pascal(&act.name.name),
                m.name,
                act.name.name
            ));
        }
    }

    out.push_str(
        "type metaReq struct {\n\
         \tProtocol string         `json:\"protocol\"`\n\
         \tMachine  string         `json:\"machine\"`\n\
         \tDecision string         `json:\"decision\"`\n\
         \tArgs     map[string]any `json:\"args\"`\n\
         \tSteps    []struct {\n\
         \t\tAction string         `json:\"action\"`\n\
         \t\tArgs   map[string]any `json:\"args\"`\n\
         \t} `json:\"steps\"`\n\
         }\n\n\
         func main() {\n\
         \tvar req metaReq\n\
         \tif err := json.NewDecoder(os.Stdin).Decode(&req); err != nil {\n\
         \t\tfmt.Fprintln(os.Stderr, err)\n\
         \t\tos.Exit(1)\n\
         \t}\n",
    );
    if !gate.proof.decisions.is_empty() {
        out.push_str("\tif req.Protocol == \"meta-decision/v1\" {\n\t\tswitch req.Decision {\n");
        for d in &gate.proof.decisions {
            out.push_str(&format!(
                "\t\tcase \"{0}\":\n\t\t\t// Extract typed fields from req.Args and call {1}(...)\n\t\t\tpanic(\"wire up decision `{0}`\")\n",
                d.name,
                go_pascal(&d.name)
            ));
        }
        out.push_str("\t\t}\n\t}\n");
    }
    for m in &gate.proof.machines {
        out.push_str(&format!(
            "\tif req.Protocol == \"meta-machine/v1\" && req.Machine == \"{0}\" {{\n\
             \t\ta := New{0}Adapter()\n\
             \t\tinitState := a.State\n\
             \t\tresults := make([]map[string]any, 0, len(req.Steps))\n\
             \t\tfor _, s := range req.Steps {{\n\
             \t\t\tvar ok bool\n\
             \t\t\tvar msg string\n\
             \t\t\tswitch s.Action {{\n",
            m.name
        ));
        for act in &m.decl.actions {
            out.push_str(&format!(
                "\t\t\tcase \"{}\": ok, msg = a.{}(s.Args)\n",
                act.name.name,
                go_pascal(&act.name.name)
            ));
        }
        out.push_str(
            "\t\t\tdefault: panic(\"unknown action: \" + s.Action)\n\
             \t\t\t}\n\
             \t\t\tentry := map[string]any{\"ok\": ok, \"state\": a.State}\n\
             \t\t\tif msg != \"\" { entry[\"error\"] = msg }\n\
             \t\t\tresults = append(results, entry)\n\
             \t\t}\n\
             \t\t_ = json.NewEncoder(os.Stdout).Encode(map[string]any{\"init\": initState, \"steps\": results})\n\
             \t\treturn\n\t}\n",
        );
    }
    out.push_str("\tfmt.Fprintf(os.Stderr, \"unsupported protocol/machine: %s/%s\\n\", req.Protocol, req.Machine)\n\tos.Exit(1)\n}\n");
    out
}

// ============================================================================
// Rust (`--emit scaffold-rust`)
// ============================================================================

fn rust_type(ty: &Ty) -> String {
    match ty.base() {
        Ty::Int => "i64".into(),
        Ty::Bool => "bool".into(),
        Ty::Str | Ty::Enum(_) => "String".into(),
        Ty::List(t) | Ty::Set(t) => format!("Vec<{}>", rust_type(t)),
        Ty::Map(k, v) => format!(
            "std::collections::BTreeMap<{}, {}>",
            rust_type(k),
            rust_type(v)
        ),
        Ty::Option(t) => format!("Option<{}>", rust_type(t)),
        _ => "serde_json::Value".into(),
    }
}

fn rust(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!(
        "//! Model-Based Testing adapter scaffold generated from `{spec_rel}` by meta-lang.\n\
         //! Requires `serde` and `serde_json`.\n\
         //! Bind in `{spec_rel}`: bind json \"cargo run --quiet --bin adapter\"\n\n\
         use serde::Serialize;\n\
         use serde_json::{{json, Value}};\n\
         use std::io::Read;\n\n"
    );

    for d in &gate.proof.decisions {
        let params: Vec<String> = d
            .params
            .iter()
            .map(|(p, t)| format!("_{p}: {}", rust_type(t)))
            .collect();
        out.push_str(&format!(
            "pub fn {}({}) -> {} {{\n    unimplemented!(\"implement decision `{}`\")\n}}\n\n",
            d.name,
            params.join(", "),
            rust_type(&d.ret_ty),
            d.name
        ));
    }

    for m in &gate.proof.machines {
        out.push_str(&format!(
            "#[derive(Clone, Debug, Serialize)]\npub struct {}State {{\n",
            m.name
        ));
        for (fname, fty) in &m.state_fields {
            out.push_str(&format!("    pub {fname}: {},\n", rust_type(fty)));
        }
        out.push_str("}\n\n");
        out.push_str(&format!(
            "pub struct {}Adapter {{\n    pub state: {}State,\n}}\n\n",
            m.name, m.name
        ));
        out.push_str(&format!("impl {}Adapter {{\n", m.name));
        for act in &m.decl.actions {
            let req = act
                .require
                .as_ref()
                .map(|r| format!(" // require: {}", pretty::expr_top(r)))
                .unwrap_or_default();
            out.push_str(&format!(
                "    pub fn {}(&mut self, _args: &Value) -> Result<(), String> {{{req}\n        unimplemented!(\"implement `{}.{}`\")\n    }}\n\n",
                act.name.name, m.name, act.name.name
            ));
        }
        out.push_str("    pub fn replay(&mut self, steps: &[Value]) -> Value {\n");
        out.push_str("        let init = serde_json::to_value(&self.state).unwrap();\n");
        out.push_str("        let mut results = Vec::with_capacity(steps.len());\n");
        out.push_str("        for s in steps {\n");
        out.push_str("            let action = s[\"action\"].as_str().unwrap_or(\"\");\n");
        out.push_str("            let args = &s[\"args\"];\n");
        out.push_str("            let res = match action {\n");
        for act in &m.decl.actions {
            out.push_str(&format!(
                "                \"{0}\" => self.{0}(args),\n",
                act.name.name
            ));
        }
        out.push_str("                other => Err(format!(\"unknown action: {other}\")),\n");
        out.push_str("            };\n");
        out.push_str("            let st = serde_json::to_value(&self.state).unwrap();\n");
        out.push_str("            match res {\n");
        out.push_str(
            "                Ok(()) => results.push(json!({ \"ok\": true, \"state\": st })),\n",
        );
        out.push_str("                Err(e) => results.push(json!({ \"ok\": false, \"error\": e, \"state\": st })),\n");
        out.push_str("            }\n");
        out.push_str("        }\n");
        out.push_str("        json!({ \"init\": init, \"steps\": results })\n");
        out.push_str("    }\n}\n\n");
    }

    out.push_str(
        "fn main() {\n\
         \x20   let mut input = String::new();\n\
         \x20   std::io::stdin().read_to_string(&mut input).unwrap();\n\
         \x20   let req: Value = serde_json::from_str(&input).unwrap();\n\
         \x20   // Dispatch `req[\"protocol\"]` (`meta-machine/v1` / `meta-decision/v1`) to your adapter above.\n\
         \x20   eprintln!(\"wire up your adapter constructor for {}\", req[\"machine\"]);\n\
         }\n",
    );
    out
}
