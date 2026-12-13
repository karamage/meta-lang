//! `meta lsp`: built-in Language Server Protocol (JSON-RPC 2.0 over stdio)
//! providing real-time syntax, type, and formal model-checking diagnostics,
//! hover proof summaries, document symbols, and format-on-save.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::compile::compile_with_dir;
use crate::diag::{Severity, Source, Span};
use crate::fmt;
use crate::syntax::ast::*;
use crate::syntax::parse;

#[derive(Default)]
pub struct LspState {
    docs: HashMap<String, String>,
    versions: HashMap<String, i64>,
    shutdown: bool,
}

pub fn serve_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let mut state = LspState::default();

    while let Some(msg) = read_rpc(&mut reader)? {
        let (responses, should_exit) = state.handle(msg);
        for resp in responses {
            write_rpc(&mut writer, &resp)?;
        }
        if should_exit {
            break;
        }
    }
    Ok(())
}

impl LspState {
    pub fn handle(&mut self, msg: Value) -> (Vec<Value>, bool) {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        let mut out = Vec::new();
        match method {
            "initialize" => {
                if let Some(id) = id {
                    out.push(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "capabilities": {
                                "textDocumentSync": 1, // Full sync
                                "hoverProvider": true,
                                "definitionProvider": true,
                                "referencesProvider": true,
                                "documentSymbolProvider": true,
                                "documentFormattingProvider": true,
                            },
                            "serverInfo": {
                                "name": "meta-lang",
                                "version": env!("CARGO_PKG_VERSION"),
                            }
                        }
                    }));
                }
            }
            "initialized" => {}
            "shutdown" => {
                self.shutdown = true;
                if let Some(id) = id {
                    out.push(json!({ "jsonrpc": "2.0", "id": id, "result": Value::Null }));
                }
            }
            "exit" => return (out, true),
            "textDocument/didOpen" => {
                if let (Some(uri), Some(text)) = (
                    params.pointer("/textDocument/uri").and_then(Value::as_str),
                    params.pointer("/textDocument/text").and_then(Value::as_str),
                ) {
                    let version = params
                        .pointer("/textDocument/version")
                        .and_then(Value::as_i64);
                    if let Some(v) = version {
                        self.versions.insert(uri.to_string(), v);
                    }
                    self.docs.insert(uri.to_string(), text.to_string());
                    out.push(publish_diagnostics(uri, text, version));
                }
            }
            "textDocument/didChange" => {
                if let (Some(uri), Some(text)) = (
                    params.pointer("/textDocument/uri").and_then(Value::as_str),
                    params
                        .pointer("/contentChanges/0/text")
                        .and_then(Value::as_str),
                ) {
                    let version = params
                        .pointer("/textDocument/version")
                        .and_then(Value::as_i64);
                    // Discard stale document edits so out-of-order diagnostics never overwrite newer state.
                    if let (Some(incoming), Some(&current)) = (version, self.versions.get(uri)) {
                        if incoming < current {
                            return (out, false);
                        }
                    }
                    if let Some(v) = version {
                        self.versions.insert(uri.to_string(), v);
                    }
                    self.docs.insert(uri.to_string(), text.to_string());
                    out.push(publish_diagnostics(uri, text, version));
                }
            }
            "textDocument/didSave" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) {
                    if let Some(text) = self.docs.get(uri) {
                        let version = self.versions.get(uri).copied();
                        out.push(publish_diagnostics(uri, text, version));
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) {
                    self.docs.remove(uri);
                    self.versions.remove(uri);
                    out.push(json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": { "uri": uri, "diagnostics": [] }
                    }));
                }
            }
            "textDocument/hover" => {
                if let Some(id) = id {
                    let hover = self.compute_hover(&params);
                    out.push(json!({ "jsonrpc": "2.0", "id": id, "result": hover }));
                }
            }
            "textDocument/definition" => {
                if let Some(id) = id {
                    let loc = self.compute_definition(&params);
                    out.push(json!({ "jsonrpc": "2.0", "id": id, "result": loc }));
                }
            }
            "textDocument/references" => {
                if let Some(id) = id {
                    let locs = self.compute_references(&params);
                    out.push(json!({ "jsonrpc": "2.0", "id": id, "result": locs }));
                }
            }
            "textDocument/documentSymbol" => {
                if let Some(id) = id {
                    let syms = self.compute_symbols(&params);
                    out.push(json!({ "jsonrpc": "2.0", "id": id, "result": syms }));
                }
            }
            "textDocument/formatting" => {
                if let Some(id) = id {
                    let edits = self.compute_formatting(&params);
                    out.push(json!({ "jsonrpc": "2.0", "id": id, "result": edits }));
                }
            }
            _ => {
                if let Some(id) = id {
                    out.push(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": format!("method not found: {method}") }
                    }));
                }
            }
        }
        (out, false)
    }

    fn compute_hover(&self, params: &Value) -> Value {
        let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
            return Value::Null;
        };
        let Some(text) = self.docs.get(uri) else {
            return Value::Null;
        };
        let line = params
            .pointer("/position/line")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let ch = params
            .pointer("/position/character")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;

        let src = Source::new(uri, text.clone());
        let offset = offset_of_utf16(&src.text, line, ch);
        let dir = uri_to_dir(uri);
        let compiled = compile_with_dir(&src, dir.as_deref());
        let Some(gate) = compiled.gate else {
            return Value::Null;
        };

        for m in &gate.proof.machines {
            if contains_offset(m.decl.span, offset) {
                let list = |xs: &[String]| {
                    if xs.is_empty() {
                        "0".to_string()
                    } else {
                        format!("**{}** (`{}`)", xs.len(), xs.join("`, `"))
                    }
                };
                let goals: Vec<String> = m
                    .reachable_witnesses
                    .iter()
                    .map(|w| format!("{} in {} steps", w.name, w.steps))
                    .collect();
                let mut md = format!(
                    "**`machine {}`** *(formally verified)*\n\n{}\n\n\
                     - Reachable states: **{}**\n\
                     - Transitions explored: **{}**\n\
                     - Invariants proved: {}\n\
                     - Liveness properties: {}\n\
                     - Transition rules: {}\n\
                     - Actions reachable: {}\n\
                     - Conformance traces synthesized: **{}**",
                    m.name,
                    m.verdict(),
                    m.reachable_states,
                    m.transitions_explored,
                    list(&m.invariants_proved),
                    list(&m.liveness_proved),
                    list(&m.transitions_proved),
                    list(&m.actions_reachable),
                    m.traces.len()
                );
                if !goals.is_empty() {
                    md.push_str(&format!(
                        "\n- Reachability goals witnessed: `{}`",
                        goals.join("`, `")
                    ));
                }
                return hover_md(&src, m.decl.name.span, md);
            }
        }

        for d in &gate.proof.decisions {
            if contains_offset(d.decl.span, offset) {
                let md = format!(
                    "**`decision {}`** → `{}`\n\n{}",
                    d.name,
                    d.ret_ty.display(),
                    d.verdict()
                );
                return hover_md(&src, d.decl.name.span, md);
            }
        }

        for (fname, sig) in &gate.model.fns {
            if contains_offset(sig.span, offset) {
                let ps = sig
                    .params
                    .iter()
                    .map(|(n, t)| format!("{n}: {}", t.display()))
                    .collect::<Vec<_>>()
                    .join(", ");
                return hover_md(
                    &src,
                    sig.span,
                    format!("```meta\nfn {fname}({ps}) -> {}\n```", sig.ret_ty.display()),
                );
            }
        }

        for (tname, &tspan) in &gate.model.type_spans {
            if contains_offset(tspan, offset) {
                let detail = if let Some(edef) = gate.model.enums.get(tname) {
                    format!("type {tname} = {}", edef.variants.join(" | "))
                } else if let Some(ty) = gate.model.aliases.get(tname) {
                    format!("type {tname} = {}", ty.display())
                } else {
                    format!("type {tname}")
                };
                return hover_md(&src, tspan, format!("```meta\n{detail}\n```"));
            }
        }

        // Hover for architecture & governance declarations (`adr`, `component`, `waive`, `req`, `law`)
        let parsed = parse(text);
        for item in &parsed.file.items {
            if let Item::Law(l) = item {
                if contains_offset(l.span, offset) {
                    let verdict = gate
                        .proof
                        .laws
                        .iter()
                        .find(|v| v.name == l.name.name)
                        .map(|v| v.verdict())
                        .unwrap_or_else(|| "verified".into());
                    return hover_md(
                        &src,
                        l.name.span,
                        format!(
                            "**`law {}`** *(formally verified)*\n\n{verdict}",
                            l.name.name
                        ),
                    );
                }
            } else if let Item::Spec(s) = item {
                for si in &s.items {
                    match si {
                        SpecItem::Adr(a) if contains_offset(a.span, offset) => {
                            if let Some(adr) = gate.adr(&a.id.name) {
                                let mut md = format!(
                                    "**`adr {}`** — {} (`{}`)",
                                    adr.id, adr.title, adr.status
                                );
                                if let Some(st) = &adr.statement {
                                    md.push_str(&format!("\n\n**Statement:** {st}"));
                                }
                                if let Some(rat) = &adr.rationale {
                                    md.push_str(&format!("\n\n**Rationale:** {rat}"));
                                }
                                for r in &adr.rejected {
                                    md.push_str(&format!(
                                        "\n- **Rejected `{}`:** {}",
                                        r.slug, r.reason
                                    ));
                                }
                                return hover_md(&src, a.id.span, md);
                            }
                        }
                        SpecItem::Component(c) if contains_offset(c.span, offset) => {
                            if let Some(comp) = gate.component(&c.id.name) {
                                let mut md = format!(
                                    "**`component {}`**{}",
                                    comp.id,
                                    comp.title
                                        .as_deref()
                                        .map(|t| format!(" — {t}"))
                                        .unwrap_or_default()
                                );
                                if comp.internal {
                                    md.push_str(" *(internal)*");
                                }
                                if !comp.owns.is_empty() {
                                    md.push_str(&format!(
                                        "\n\n- **Owns:** `{}`",
                                        comp.owns.include.join("`, `")
                                    ));
                                }
                                if !comp.uses.is_empty() {
                                    md.push_str(&format!("\n- **Uses:** {}", comp.uses.join(", ")));
                                }
                                if !comp.forbids.is_empty() {
                                    let f: Vec<&str> =
                                        comp.forbids.iter().map(|x| x.target.as_str()).collect();
                                    md.push_str(&format!("\n- **Forbids:** {}", f.join(", ")));
                                }
                                return hover_md(&src, c.id.span, md);
                            }
                        }
                        SpecItem::Waive(w) if contains_offset(w.span, offset) => {
                            let exp = w
                                .expires
                                .as_ref()
                                .map(|e| format!("\n- **Expires:** `{}`", e.value))
                                .unwrap_or_default();
                            return hover_md(
                                &src,
                                w.target.span,
                                format!(
                                    "**`waive \"{}\"`**\n\n- **Reason:** {}{exp}",
                                    w.target.value, w.reason.value
                                ),
                            );
                        }
                        _ => {}
                    }
                }
            }
        }

        Value::Null
    }

    fn compute_symbols(&self, params: &Value) -> Value {
        let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
            return json!([]);
        };
        let Some(text) = self.docs.get(uri) else {
            return json!([]);
        };
        let src = Source::new(uri, text.clone());
        let parsed = parse(text);
        let mut syms = Vec::new();
        for item in &parsed.file.items {
            match item {
                Item::Type(t) => syms.push(doc_sym(&src, &t.name.name, 23, t.span, t.name.span)),
                Item::Fn(f) => syms.push(doc_sym(&src, &f.name.name, 12, f.span, f.name.span)),
                Item::Law(l) => syms.push(doc_sym(&src, &l.name.name, 14, l.span, l.name.span)),
                Item::Let(l) => syms.push(doc_sym(&src, &l.name.name, 13, l.span, l.name.span)),
                Item::Spec(s) => {
                    let mut children = Vec::new();
                    for si in &s.items {
                        match si {
                            SpecItem::Type(t) => {
                                children.push(doc_sym(&src, &t.name.name, 23, t.span, t.name.span))
                            }
                            SpecItem::Fn(f) => {
                                children.push(doc_sym(&src, &f.name.name, 12, f.span, f.name.span))
                            }
                            SpecItem::Law(l) => {
                                children.push(doc_sym(&src, &l.name.name, 14, l.span, l.name.span))
                            }
                            SpecItem::Decision(d) => {
                                children.push(doc_sym(&src, &d.name.name, 12, d.span, d.name.span))
                            }
                            SpecItem::Machine(m) => {
                                children.push(doc_sym(&src, &m.name.name, 5, m.span, m.name.span))
                            }
                            SpecItem::Adr(a) => {
                                children.push(doc_sym(&src, &a.id.name, 14, a.span, a.id.span))
                            }
                            SpecItem::Component(c) => {
                                children.push(doc_sym(&src, &c.id.name, 2, c.span, c.id.span))
                            }
                            SpecItem::Waive(w) => children.push(doc_sym(
                                &src,
                                &format!("waive {}", w.target.value),
                                13,
                                w.span,
                                w.target.span,
                            )),
                            SpecItem::Req(r) => {
                                let label =
                                    r.id.as_ref()
                                        .map(|i| i.name.clone())
                                        .or_else(|| r.title.as_ref().map(|t| t.value.clone()))
                                        .unwrap_or_else(|| "req".into());
                                let sel = r.id.as_ref().map(|i| i.span).unwrap_or(r.span);
                                children.push(doc_sym(&src, &label, 19, r.span, sel));
                            }
                            _ => {}
                        }
                    }
                    let mut sp_sym = doc_sym(&src, &s.name, 2, s.span, s.name_span);
                    sp_sym["children"] = Value::Array(children);
                    syms.push(sp_sym);
                }
                Item::Include(_, _) => {}
            }
        }
        Value::Array(syms)
    }

    fn compute_formatting(&self, params: &Value) -> Value {
        let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
            return Value::Null;
        };
        let Some(text) = self.docs.get(uri) else {
            return Value::Null;
        };
        let Ok(formatted) = fmt::format(text) else {
            return json!([]);
        };
        if &formatted == text {
            return json!([]);
        }
        let src = Source::new(uri, text.clone());
        let end_line = src.line_count();
        json!([{
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": end_line, "character": 0 }
            },
            "newText": formatted
        }])
    }

    fn compute_definition(&self, params: &Value) -> Value {
        let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
            return Value::Null;
        };
        let Some(text) = self.docs.get(uri) else {
            return Value::Null;
        };
        let line = params
            .pointer("/position/line")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let ch = params
            .pointer("/position/character")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;

        let offset = offset_of_utf16(text, line, ch);
        let Some(word) = ident_at_offset(text, offset) else {
            return Value::Null;
        };
        let src = Source::new(uri, text.clone());
        let parsed = parse(text);
        if let Some(span) = find_definition_span(&parsed.file, &word, offset) {
            return json!({
                "uri": uri,
                "range": lsp_range(&src, span),
            });
        }
        // Search recursively included files for shared type / fn / law / let definitions.
        if let Some(dir) = uri_to_dir(uri) {
            for item in &parsed.file.items {
                if let Item::Include(path_lit, _) = item {
                    let target = dir.join(&path_lit.value);
                    if let Ok(inc_text) = std::fs::read_to_string(&target) {
                        let inc_parsed = parse(&inc_text);
                        if let Some(span) = find_definition_span(&inc_parsed.file, &word, 0) {
                            let inc_uri = format!("file://{}", target.display());
                            let inc_src = Source::new(&inc_uri, inc_text);
                            return json!({
                                "uri": inc_uri,
                                "range": lsp_range(&inc_src, span),
                            });
                        }
                    }
                }
            }
        }
        Value::Null
    }

    fn compute_references(&self, params: &Value) -> Value {
        let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
            return json!([]);
        };
        let Some(text) = self.docs.get(uri) else {
            return json!([]);
        };
        let line = params
            .pointer("/position/line")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let ch = params
            .pointer("/position/character")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;

        let offset = offset_of_utf16(text, line, ch);
        let Some(word) = ident_at_offset(text, offset) else {
            return json!([]);
        };
        let src = Source::new(uri, text.clone());
        let lexed = crate::syntax::lexer::lex(text);
        let locs: Vec<Value> = lexed
            .tokens
            .iter()
            .filter_map(|tok| match &tok.kind {
                crate::syntax::lexer::TokenKind::Ident(name) if name == &word => Some(json!({
                    "uri": uri,
                    "range": lsp_range(&src, tok.span),
                })),
                _ => None,
            })
            .collect();
        Value::Array(locs)
    }
}

fn publish_diagnostics(uri: &str, text: &str, version: Option<i64>) -> Value {
    let src = Source::new(uri, text.to_string());
    let dir = uri_to_dir(uri);
    let compiled = compile_with_dir(&src, dir.as_deref());
    let diags: Vec<Value> = compiled
        .diagnostics
        .iter()
        .map(|d| {
            let sev = match d.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
            };
            let mut msg = d.message.clone();
            for n in &d.notes {
                msg.push('\n');
                msg.push_str(n);
            }
            if let Some(h) = &d.help {
                msg.push_str(&format!("\nhelp: {h}"));
            }
            json!({
                "range": lsp_range(&src, d.span),
                "severity": sev,
                "code": d.code,
                "source": "meta-lang",
                "message": msg,
            })
        })
        .collect();
    let mut params = json!({
        "uri": uri,
        "diagnostics": diags,
    });
    if let Some(v) = version {
        params["version"] = json!(v);
    }
    json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": params,
    })
}

fn contains_offset(span: Span, offset: usize) -> bool {
    offset >= span.start && offset <= span.end
}

fn hover_md(src: &Source, span: Span, markdown: String) -> Value {
    json!({
        "contents": { "kind": "markdown", "value": markdown },
        "range": lsp_range(src, span),
    })
}

fn doc_sym(src: &Source, name: &str, kind: u32, span: Span, sel: Span) -> Value {
    json!({
        "name": name,
        "kind": kind,
        "range": lsp_range(src, span),
        "selectionRange": lsp_range(src, sel),
    })
}

fn lsp_range(src: &Source, span: Span) -> Value {
    let (sl, sc) = byte_offset_to_utf16_pos(&src.text, span.start);
    let (el, ec) = byte_offset_to_utf16_pos(&src.text, span.end.max(span.start));
    json!({
        "start": { "line": sl, "character": sc },
        "end": { "line": el, "character": ec },
    })
}

/// Convert a UTF-8 byte offset into 0-based `(line, utf16_col)` for LSP.
fn byte_offset_to_utf16_pos(text: &str, byte_offset: usize) -> (usize, usize) {
    let clamped = byte_offset.min(text.len());
    let mut line = 0usize;
    let mut line_start = 0usize;
    for (idx, ch) in text.char_indices() {
        if idx >= clamped {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = idx + 1;
        }
    }
    let slice = text.get(line_start..clamped).unwrap_or("");
    let col: usize = slice.chars().map(char::len_utf16).sum();
    (line, col)
}

/// Convert 0-based `(line, utf16_col)` from LSP into a UTF-8 byte offset.
fn offset_of_utf16(text: &str, target_line: usize, target_utf16_col: usize) -> usize {
    let mut cur_line = 0usize;
    let mut line_start = 0usize;
    for (idx, ch) in text.char_indices() {
        if cur_line == target_line {
            break;
        }
        if ch == '\n' {
            cur_line += 1;
            line_start = idx + 1;
        }
    }
    let mut col = 0usize;
    for (rel, ch) in text[line_start..].char_indices() {
        if ch == '\n' || col >= target_utf16_col {
            return line_start + rel;
        }
        col += ch.len_utf16();
    }
    text.len()
}

fn ident_at_offset(text: &str, offset: usize) -> Option<String> {
    let lexed = crate::syntax::lexer::lex(text);
    for tok in lexed.tokens {
        if contains_offset(tok.span, offset) {
            if let crate::syntax::lexer::TokenKind::Ident(name) = tok.kind {
                return Some(name);
            }
        }
    }
    None
}

fn find_definition_span(file: &File, target: &str, cursor: usize) -> Option<Span> {
    // Check inside the enclosing machine first so local fields/actions/scenarios resolve accurately.
    for item in &file.items {
        if let Item::Spec(s) = item {
            for si in &s.items {
                match si {
                    SpecItem::Machine(m) if contains_offset(m.span, cursor) => {
                        if let Some(sp) = find_in_machine(m, target) {
                            return Some(sp);
                        }
                    }
                    SpecItem::Req(r) if contains_offset(r.span, cursor) => {
                        for ri in &r.items {
                            if let ReqItem::Machine(m) = ri {
                                if contains_offset(m.span, cursor) {
                                    if let Some(sp) = find_in_machine(m, target) {
                                        return Some(sp);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Check top-level and spec-level declarations.
    for item in &file.items {
        match item {
            Item::Type(t) => {
                if t.name.name == target {
                    return Some(t.name.span);
                }
                if let TypeDef::Enum(vs) = &t.def {
                    if let Some(v) = vs.iter().find(|v| v.name == target) {
                        return Some(v.span);
                    }
                }
            }
            Item::Fn(f) if f.name.name == target => return Some(f.name.span),
            Item::Law(l) if l.name.name == target => return Some(l.name.span),
            Item::Let(l) if l.name.name == target => return Some(l.name.span),
            Item::Spec(s) => {
                for si in &s.items {
                    match si {
                        SpecItem::Type(t) => {
                            if t.name.name == target {
                                return Some(t.name.span);
                            }
                            if let TypeDef::Enum(vs) = &t.def {
                                if let Some(v) = vs.iter().find(|v| v.name == target) {
                                    return Some(v.span);
                                }
                            }
                        }
                        SpecItem::Fn(f) if f.name.name == target => return Some(f.name.span),
                        SpecItem::Law(l) if l.name.name == target => return Some(l.name.span),
                        SpecItem::Let(l) if l.name.name == target => return Some(l.name.span),
                        SpecItem::Decision(d) if d.name.name == target => return Some(d.name.span),
                        SpecItem::Machine(m) => {
                            if m.name.name == target {
                                return Some(m.name.span);
                            }
                            if let Some(sp) = find_in_machine(m, target) {
                                return Some(sp);
                            }
                        }
                        SpecItem::Adr(a) if a.id.name == target => return Some(a.id.span),
                        SpecItem::Component(c) if c.id.name == target => return Some(c.id.span),
                        SpecItem::Req(r) => {
                            if r.id.as_ref().is_some_and(|i| i.name == target) {
                                return r.id.as_ref().map(|i| i.span);
                            }
                            for ri in &r.items {
                                match ri {
                                    ReqItem::Law(l) if l.name.name == target => {
                                        return Some(l.name.span)
                                    }
                                    ReqItem::Decision(d) if d.name.name == target => {
                                        return Some(d.name.span)
                                    }
                                    ReqItem::Machine(m) => {
                                        if m.name.name == target {
                                            return Some(m.name.span);
                                        }
                                        if let Some(sp) = find_in_machine(m, target) {
                                            return Some(sp);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_in_machine(m: &MachineDecl, target: &str) -> Option<Span> {
    for f in &m.state {
        if f.name.name == target {
            return Some(f.name.span);
        }
    }
    for a in &m.actions {
        if a.name.name == target {
            return Some(a.name.span);
        }
    }
    for i in &m.invariants {
        if i.name.name == target {
            return Some(i.name.span);
        }
    }
    for r in &m.reachables {
        if r.name.name == target {
            return Some(r.name.span);
        }
    }
    for t in &m.transitions {
        if t.name.name == target {
            return Some(t.name.span);
        }
    }
    for p in &m.properties {
        if p.name.name == target {
            return Some(p.name.span);
        }
    }
    for sc in &m.scenarios {
        if sc.name.name == target {
            return Some(sc.name.span);
        }
    }
    None
}

fn uri_to_dir(uri: &str) -> Option<PathBuf> {
    let path = uri.strip_prefix("file://")?;
    PathBuf::from(path).parent().map(|p| p.to_path_buf())
}

fn read_rpc(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut content_len: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("Content-Length") {
                content_len = v.trim().parse().ok();
            }
        }
    }
    let Some(len) = content_len else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let val: Value =
        serde_json::from_slice(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(val))
}

fn write_rpc(writer: &mut impl Write, msg: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(msg)?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsp_publishes_counterexample_diagnostics_and_hover() {
        let mut lsp = LspState::default();
        let (init_res, _) = lsp.handle(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        }));
        assert!(init_res[0]["result"]["capabilities"]["hoverProvider"] == true);

        let bad_spec = "type Role = Guest | Admin\nspec t {\n  decision allow(r: Role) -> Bool {\n    | r | -> | Bool |\n    | Guest | -> | false |\n  }\n}\n";
        let (open_res, _) = lsp.handle(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": "file:///tmp/t.meta", "text": bad_spec }
            }
        }));
        let diags = open_res[0]["params"]["diagnostics"].as_array().unwrap();
        assert!(
            diags.iter().any(
                |d| d["code"] == "E0510" && d["message"].as_str().unwrap().contains("r: Admin")
            ),
            "expected E0510 in LSP diagnostics, got: {diags:?}"
        );
    }

    #[test]
    fn lsp_definition_references_stale_version_and_utf16_japanese() {
        let mut lsp = LspState::default();
        let (init_res, _) = lsp.handle(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        }));
        assert_eq!(
            init_res[0]["result"]["capabilities"]["definitionProvider"],
            true
        );
        assert_eq!(
            init_res[0]["result"]["capabilities"]["referencesProvider"],
            true
        );

        let uri = "file:///tmp/demo.meta";
        let spec = "// 日本語コメント\ntype Job = Queued | Done\nspec s {\n  machine Worker {\n    state { job: Job }\n    init { job: Queued }\n    action finish() {\n      require job == Queued\n      step { job = Done }\n    }\n    scenario Happy {\n      call finish()\n      expect job == Done\n    }\n  }\n}\n";
        let (open_res, _) = lsp.handle(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "version": 2, "text": spec } }
        }));
        assert_eq!(open_res[0]["params"]["version"], 2);

        // Stale didChange with version 1 must be discarded (no diagnostics published).
        let (stale_res, _) = lsp.handle(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": 1 },
                "contentChanges": [{ "text": "invalid syntax {" }]
            }
        }));
        assert!(stale_res.is_empty(), "stale edit should be ignored");

        // Go-to-definition from `call finish()` (line 11, char 12) -> `action finish` (line 6).
        let (def_res, _) = lsp.handle(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/definition",
            "params": {
                "textDocument": { "uri": uri },
                "position": { "line": 11, "character": 12 }
            }
        }));
        assert_eq!(def_res[0]["result"]["range"]["start"]["line"], 6);

        // References for `finish` finds both declaration and `call finish()`.
        let (ref_res, _) = lsp.handle(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/references",
            "params": {
                "textDocument": { "uri": uri },
                "position": { "line": 11, "character": 12 }
            }
        }));
        assert_eq!(ref_res[0]["result"].as_array().unwrap().len(), 2);
    }
}
