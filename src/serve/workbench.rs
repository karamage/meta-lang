//! Embedded zero-dependency interactive Workbench SPA for `meta serve` and
//! `meta compile --emit workbench`.
//!
//! Editorial-architectural design: warm stone light theme + obsidian dark
//! theme, sharp hairlines, tabular numerals, four semantic facet accents
//! (Formal Models / Architecture / Decisions / Gate Health), coral reserved
//! exclusively for forbidden boundaries, and a ⌘K Jump command palette.

pub fn render_html(embedded_snapshot_json: Option<&str>) -> String {
    let bootstrap = match embedded_snapshot_json {
        Some(json) => {
            let safe = json.replace("</", "<\\/");
            format!("window.__META_SNAPSHOT__ = {safe};")
        }
        None => "window.__META_SNAPSHOT__ = null;".to_string(),
    };
    TEMPLATE.replace("__META_BOOTSTRAP__", &bootstrap)
}

const TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>meta-lang Workbench — Agent Harness, Architecture Map &amp; Formal Verification</title>
<meta name="description" content="Interactive Workbench for meta-lang: deterministic AI coding agent harness and machine-checked companion to AGENTS.md/CLAUDE.md with formal verification, component boundaries, ADRs, and edit contracts.">
<style>
:root {
  --ground: #ede9e4;
  --surface: #f8f6f3;
  --surface-alt: #f2eee9;
  --ink: #141210;
  --ink-muted: #5a544d;
  --hairline: #d6cfc7;
  --topbar: #120f0d;
  --topbar-ink: #f3efe9;
  --facet-model: #6d4aff;
  --facet-arch: #1d5fd6;
  --facet-adr: #b4690e;
  --facet-gate: #16794b;
  --forbid: #d9483b;
  --warn: #b4690e;
  --spot: #edff00;
  --mono: ui-monospace, "SF Mono", Menlo, Consolas, monospace;
  --sans: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", sans-serif;
}
[data-theme="dark"] {
  --ground: #171513;
  --surface: #1f1c19;
  --surface-alt: #26221e;
  --ink: #f0ece6;
  --ink-muted: #9e968c;
  --hairline: #332e29;
  --topbar: #0e0c0a;
  --topbar-ink: #f3efe9;
  --facet-model: #a78bfa;
  --facet-arch: #60a5fa;
  --facet-adr: #f5b942;
  --facet-gate: #34d399;
  --forbid: #f06558;
  --warn: #f5b942;
}
* { box-sizing: border-box; margin: 0; padding: 0; }
html, body { height: 100%; background: var(--ground); color: var(--ink); font: 13px/1.5 var(--sans); overflow: hidden; }
a { color: var(--facet-arch); text-decoration: none; }
code, pre { font-family: var(--mono); }

.shell { display: grid; grid-template-rows: 42px 1fr; height: 100vh; }
.topbar {
  background: var(--topbar); color: var(--topbar-ink);
  display: flex; align-items: center; justify-content: space-between;
  padding: 0 14px; border-bottom: 1px solid #2b2621; gap: 12px;
}
.brand { display: flex; align-items: center; gap: 10px; font-family: var(--mono); font-size: 12px; }
.brand-mark { display: inline-flex; gap: 2px; }
.brand-mark i { width: 4px; height: 14px; display: block; }
.brand-name { font-weight: 700; letter-spacing: 0.04em; }
.pill {
  font-family: var(--mono); font-size: 11px; padding: 2px 7px;
  border: 1px solid #3c3630; color: #cfc9c0; display: inline-flex; align-items: center; gap: 5px;
}
.pill.pass { border-color: #16794b; color: #5eead4; background: rgba(22,121,75,0.18); }
.pill.fail { border-color: #d9483b; color: #fca5a5; background: rgba(217,72,59,0.22); }
.top-actions { display: flex; align-items: center; gap: 8px; }
.btn {
  background: transparent; color: var(--topbar-ink); border: 1px solid #3c3630;
  padding: 4px 9px; font: 11px var(--mono); cursor: pointer;
}
.btn:hover { background: #26221e; }
.btn-light {
  background: var(--surface); color: var(--ink); border: 1px solid var(--hairline);
  padding: 4px 10px; font: 11px var(--mono); cursor: pointer;
}
.btn-light:hover { background: var(--surface-alt); }
.btn-light.active { background: var(--ink); color: var(--surface); border-color: var(--ink); }

.workspace { display: grid; grid-template-columns: 230px 1fr; height: 100%; overflow: hidden; }
.sidebar {
  background: var(--surface); border-right: 1px solid var(--hairline);
  display: flex; flex-direction: column; overflow: hidden;
}
.nav { display: flex; flex-direction: column; border-bottom: 1px solid var(--hairline); padding: 8px; gap: 2px; }
.nav-item {
  display: flex; align-items: center; justify-content: space-between;
  padding: 6px 9px; cursor: pointer; font: 12px var(--mono); color: var(--ink-muted);
  border-left: 3px solid transparent;
}
.nav-item:hover { background: var(--surface-alt); color: var(--ink); }
.nav-item.active { background: var(--surface-alt); color: var(--ink); font-weight: 600; border-left-color: var(--ink); }
.nav-item[data-facet="arch"].active { border-left-color: var(--facet-arch); }
.nav-item[data-facet="model"].active { border-left-color: var(--facet-model); }
.nav-item[data-facet="gate"].active { border-left-color: var(--facet-gate); }
.nav-item[data-facet="adr"].active { border-left-color: var(--facet-adr); }
.badge { font: 10px var(--mono); padding: 1px 5px; border: 1px solid var(--hairline); color: var(--ink-muted); }
.badge.bad { border-color: var(--forbid); color: var(--forbid); }

.explorer { flex: 1; overflow-y: auto; padding: 10px; }
.ex-head { font: 600 10px var(--mono); text-transform: uppercase; letter-spacing: 0.08em; color: var(--ink-muted); margin: 10px 0 4px; }
.ex-row {
  padding: 4px 6px; font: 12px var(--mono); cursor: pointer; display: flex;
  justify-content: space-between; gap: 6px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.ex-row:hover { background: var(--surface-alt); }
.ex-row.selected { background: var(--ink); color: var(--surface); }

.main { overflow-y: auto; padding: 20px 24px; display: flex; flex-direction: column; gap: 18px; }
.h1 { font: 700 18px/1.2 var(--sans); letter-spacing: -0.01em; display: flex; align-items: center; gap: 10px; }
.sub { color: var(--ink-muted); font: 12px var(--mono); }
.kpi-row { display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 10px; }
.kpi {
  background: var(--surface); border: 1px solid var(--hairline); padding: 12px 14px;
  border-top: 3px solid var(--hairline);
}
.kpi.arch { border-top-color: var(--facet-arch); }
.kpi.model { border-top-color: var(--facet-model); }
.kpi.adr { border-top-color: var(--facet-adr); }
.kpi.gate { border-top-color: var(--facet-gate); }
.kpi.forbid { border-top-color: var(--forbid); }
.kpi-label { font: 10px var(--mono); text-transform: uppercase; letter-spacing: 0.06em; color: var(--ink-muted); }
.kpi-val { font: 700 22px var(--mono); margin-top: 3px; font-variant-numeric: tabular-nums; }

.card { background: var(--surface); border: 1px solid var(--hairline); }
.card-head {
  padding: 9px 14px; border-bottom: 1px solid var(--hairline);
  display: flex; align-items: center; justify-content: space-between;
  font: 600 11px var(--mono); text-transform: uppercase; letter-spacing: 0.05em;
}
.card-body { padding: 14px; }
.split { display: grid; grid-template-columns: 1.4fr 1fr; gap: 14px; align-items: start; }
@media (max-width: 960px) {
  .workspace { grid-template-columns: 1fr; }
  .sidebar { display: none; }
  .split { grid-template-columns: 1fr; }
}

.svg-wrap { width: 100%; overflow: auto; background: var(--surface-alt); border: 1px solid var(--hairline); min-height: 300px; }
.tbl { width: 100%; border-collapse: collapse; font: 12px var(--mono); }
.tbl th, .tbl td { text-align: left; padding: 7px 10px; border-bottom: 1px solid var(--hairline); vertical-align: top; }
.tbl th { font-size: 10px; text-transform: uppercase; color: var(--ink-muted); background: var(--surface-alt); }
.tag { display: inline-block; font: 10px var(--mono); padding: 1px 6px; border: 1px solid var(--hairline); margin: 1px 4px 1px 0; }
.tag.forbid { border-color: var(--forbid); color: var(--forbid); }
.tag.ok { border-color: var(--facet-gate); color: var(--facet-gate); }
.tag.adr { border-color: var(--facet-adr); color: var(--facet-adr); }
.tag.model { border-color: var(--facet-model); color: var(--facet-model); }
.tag.warn { border-color: var(--warn); color: var(--warn); }

.adr-box {
  border-left: 3px solid var(--facet-adr); background: var(--surface-alt);
  padding: 10px 12px; margin-top: 8px; font-size: 12px;
}
.rej-item { margin-top: 4px; font-family: var(--mono); font-size: 11px; color: var(--ink-muted); }
.rej-item b { color: var(--forbid); }

.src-code {
  font: 12px/1.55 var(--mono); overflow: auto; max-height: 620px; background: var(--surface-alt);
  border: 1px solid var(--hairline);
}
.src-line { display: grid; grid-template-columns: 48px 1fr; padding: 0 10px; }
.src-line:hover { background: rgba(128,128,128,0.08); }
.src-line.hl { background: rgba(237, 255, 0, 0.25); }
.ln { color: var(--ink-muted); user-select: none; text-align: right; padding-right: 12px; }
.kw { color: var(--facet-model); font-weight: 600; }
.str { color: var(--facet-gate); }
.cm { color: var(--ink-muted); font-style: italic; }

.meter { height: 8px; background: var(--surface-alt); border: 1px solid var(--hairline); width: 100%; }
.meter > i { display: block; height: 100%; background: var(--facet-gate); }

.modal-bg {
  position: fixed; inset: 0; background: rgba(0,0,0,0.55); display: none;
  align-items: flex-start; justify-content: center; padding-top: 10vh; z-index: 50;
}
.modal-bg.open { display: flex; }
.modal {
  width: 560px; max-width: 92vw; background: var(--surface); border: 1px solid var(--ink);
  box-shadow: 0 24px 60px rgba(0,0,0,0.35);
}
.modal input {
  width: 100%; padding: 12px 14px; border: 0; border-bottom: 1px solid var(--hairline);
  background: var(--surface); color: var(--ink); font: 13px var(--mono); outline: none;
}
.modal-list { max-height: 360px; overflow-y: auto; }
.modal-row {
  padding: 8px 14px; cursor: pointer; display: flex; justify-content: space-between;
  font: 12px var(--mono); border-bottom: 1px solid var(--hairline);
}
.modal-row:hover { background: var(--surface-alt); }
.bar-row { display: flex; align-items: center; gap: 10px; margin: 4px 0; font: 12px var(--mono); }
.bar-track { flex: 1; height: 10px; background: var(--surface-alt); border: 1px solid var(--hairline); }
.bar-fill { height: 100%; background: var(--facet-model); }
.state-field { display: flex; justify-content: space-between; padding: 5px 8px; border-bottom: 1px solid var(--hairline); font: 12px var(--mono); }
.state-field.changed { background: rgba(237, 255, 0, 0.22); }
</style>
</head>
<body>
<div class="shell">
  <header class="topbar">
    <div class="brand">
      <span class="brand-mark">
        <i style="background:#6d4aff"></i>
        <i style="background:#1d5fd6"></i>
        <i style="background:#b4690e"></i>
        <i style="background:#16794b"></i>
      </span>
      <span class="brand-name">META-LANG WORKBENCH</span>
      <span id="top-spec" class="pill">loading…</span>
      <span id="top-git" class="pill"></span>
      <span id="top-verdict" class="pill"></span>
    </div>
    <div class="top-actions">
      <button class="btn" id="btn-jump">Jump… ⌘K</button>
      <button class="btn" id="btn-live" title="Toggle 5-second live polling">Auto: off</button>
      <button class="btn" id="btn-refresh">Refresh</button>
      <button class="btn" id="btn-theme">Theme</button>
    </div>
  </header>

  <div class="workspace">
    <aside class="sidebar">
      <nav class="nav" id="nav">
        <div class="nav-item active" data-view="map" data-facet="arch"><span>System Map</span><span class="badge" id="cnt-comp">0</span></div>
        <div class="nav-item" data-view="models" data-facet="model"><span>Formal Models</span><span class="badge" id="cnt-models">0</span></div>
        <div class="nav-item" data-view="check" data-facet="gate"><span>Health Check</span><span class="badge" id="cnt-check">0</span></div>
        <div class="nav-item" data-view="contract" data-facet="arch"><span>Edit Contract</span><span class="badge" id="cnt-files">0</span></div>
        <div class="nav-item" data-view="index" data-facet="gate"><span>Cognition Index</span><span class="badge" id="cnt-index">—</span></div>
        <div class="nav-item" data-view="reconcile" data-facet="arch"><span>Reconcile &amp; Scan</span><span class="badge" id="cnt-cov">—</span></div>
        <div class="nav-item" data-view="diff" data-facet="adr"><span>Contract Diff</span><span class="badge" id="cnt-diff">git</span></div>
        <div class="nav-item" data-view="adrs" data-facet="adr"><span>Decisions (ADRs)</span><span class="badge" id="cnt-adrs">0</span></div>
        <div class="nav-item" data-view="spec" data-facet="gate"><span>Spec (.meta)</span><span class="badge">src</span></div>
      </nav>
      <div class="explorer" id="explorer"></div>
    </aside>

    <main class="main" id="main">
      <div class="sub">Loading specification &amp; architecture snapshot…</div>
    </main>
  </div>
</div>

<div class="modal-bg" id="jump-modal">
  <div class="modal">
    <input id="jump-input" placeholder="Jump to component, ADR, formal model, requirement, or file… (Esc to close)" autocomplete="off">
    <div class="modal-list" id="jump-list"></div>
  </div>
</div>

<script>
__META_BOOTSTRAP__

const S = {
  data: null,
  view: 'map',
  selectedComp: null,
  selectedFile: null,
  selectedMachine: 0,
  machineTrace: [0],
  checkFilter: 'all',
  specHighlightLine: null,
  liveContract: null,
  liveSource: null,
  diffBase: 'HEAD',
  autoTimer: null,
};

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
}

async function loadSnapshot() {
  if (window.__META_SNAPSHOT__) {
    S.data = window.__META_SNAPSHOT__;
    document.getElementById('btn-refresh').style.display = 'none';
    document.getElementById('btn-live').style.display = 'none';
  } else {
    const res = await fetch('/api/snapshot');
    S.data = await res.json();
  }
  if (!S.selectedComp && S.data.map.components.length) S.selectedComp = S.data.map.components[0].id;
  if (!S.selectedFile && S.data.files.length) S.selectedFile = S.data.files.find(f => /\.(rs|ts|py|go|c)$/.test(f)) || S.data.files[0];
  renderChrome();
  renderExplorer();
  renderView();
}

function renderChrome() {
  const d = S.data;
  document.getElementById('top-spec').textContent = `${d.map.gate} · ${d.map.tier} · ${d.spec}`;
  document.getElementById('top-git').textContent = `${d.git.branch} @ ${d.git.head}${d.git.dirty ? ' *' : ''}`;
  const v = document.getElementById('top-verdict');
  v.textContent = d.check.passed ? `PASS (${d.check.counts.pass})` : `FAIL (${d.check.counts.fail})`;
  v.className = 'pill ' + (d.check.passed ? 'pass' : 'fail');

  document.getElementById('cnt-comp').textContent = d.map.components.length || d.map.layers.reduce((a,l)=>a+l.length,0);
  document.getElementById('cnt-models').textContent = d.map.formal_models.length;
  const cc = document.getElementById('cnt-check');
  cc.textContent = d.check.counts.fail > 0 ? `${d.check.counts.fail} fail` : `${d.check.counts.pass} ok`;
  cc.className = 'badge' + (d.check.counts.fail > 0 ? ' bad' : '');
  document.getElementById('cnt-files').textContent = d.files.length;
  const pct = d.reconcile.total_source_files ? Math.round((d.reconcile.modeled_files / d.reconcile.total_source_files) * 100) + '%' : '—';
  document.getElementById('cnt-cov').textContent = pct;
  document.getElementById('cnt-adrs').textContent = d.adrs.length;
  const ci = document.getElementById('cnt-index');
  if (d.cognition) {
    const st = d.cognition.stats;
    const drift = st.stale + st.missing + st.invalid + st.orphan;
    ci.textContent = drift ? `${drift} drift` : `${st.fresh} ok`;
    ci.className = 'badge' + (drift ? ' bad' : '');
  } else { ci.textContent = 'off'; }
}

function renderExplorer() {
  const d = S.data;
  let html = '';
  if (d.map.components.length) {
    html += `<div class="ex-head">Components</div>`;
    for (const c of d.map.components) {
      const sel = S.view === 'map' && S.selectedComp === c.id ? ' selected' : '';
      html += `<div class="ex-row${sel}" onclick="pickComp('${esc(c.id)}')"><span>${esc(c.id)}</span><span class="sub">${c.external ? 'ext' : (c.forbids.length ? c.forbids.length+'✕' : '')}</span></div>`;
    }
  }
  if (d.adrs.length) {
    html += `<div class="ex-head">Decisions (ADRs)</div>`;
    for (const a of d.adrs) {
      html += `<div class="ex-row" onclick="go('adrs')"><span>${esc(a.id)}</span><span class="sub">${a.rejected.length ? a.rejected.length+' rej' : ''}</span></div>`;
    }
  }
  if (d.map.formal_models.length) {
    html += `<div class="ex-head">Formal Models</div>`;
    for (const m of d.map.formal_models) {
      html += `<div class="ex-row" onclick="go('models')"><span>${esc(m.name)}</span><span class="sub">${esc(m.kind)}</span></div>`;
    }
  }
  html += `<div class="ex-head">Requirements</div>`;
  for (const r of d.map.requirements) {
    html += `<div class="ex-row" onclick="go('check')"><span>${esc(r.id || 'req')}</span><span class="sub">${r.checks}</span></div>`;
  }
  document.getElementById('explorer').innerHTML = html;
}

function go(view) {
  S.view = view;
  document.querySelectorAll('.nav-item').forEach(el => el.classList.toggle('active', el.dataset.view === view));
  renderExplorer();
  renderView();
}

function pickComp(id) {
  S.selectedComp = id;
  go('map');
}

function jumpSpecLine(line) {
  S.specHighlightLine = line;
  go('spec');
  setTimeout(() => {
    const el = document.getElementById('spec-line-' + line);
    if (el) el.scrollIntoView({ behavior: 'smooth', block: 'center' });
  }, 40);
}

function renderView() {
  const m = document.getElementById('main');
  if (S.view === 'map') m.innerHTML = viewMap();
  else if (S.view === 'models') m.innerHTML = viewModels();
  else if (S.view === 'check') m.innerHTML = viewCheck();
  else if (S.view === 'contract') { m.innerHTML = viewContract(); loadLiveContract(); }
  else if (S.view === 'index') m.innerHTML = viewIndex();
  else if (S.view === 'reconcile') m.innerHTML = viewReconcile();
  else if (S.view === 'diff') { m.innerHTML = viewDiff(); loadLiveDiff(); }
  else if (S.view === 'adrs') m.innerHTML = viewAdrs();
  else if (S.view === 'spec') m.innerHTML = viewSpec();
}

function viewMap() {
  const d = S.data;
  const comps = d.map.components;
  const layers = d.map.layers;
  const forbidCount = comps.reduce((a, c) => a + c.forbids.length, 0);
  let html = `
    <div class="h1">System Architecture Map <span class="sub">${esc(d.map.gate)}</span></div>
    <div class="kpi-row">
      <div class="kpi arch"><div class="kpi-label">Components</div><div class="kpi-val">${comps.length}</div></div>
      <div class="kpi forbid"><div class="kpi-label">Forbidden Boundaries</div><div class="kpi-val">${forbidCount}</div></div>
      <div class="kpi adr"><div class="kpi-label">Governing ADRs</div><div class="kpi-val">${d.adrs.length}</div></div>
      <div class="kpi model"><div class="kpi-label">Verified Formal Models</div><div class="kpi-val">${d.map.formal_models.length}</div></div>
      <div class="kpi gate"><div class="kpi-label">Gate Checks</div><div class="kpi-val">${d.check.counts.pass}/${d.check.counts.pass + d.check.counts.fail + d.check.counts.warn}</div></div>
    </div>
    <div class="split">
      <div class="card">
        <div class="card-head"><span>Interactive Architecture Atlas</span><span class="sub">blue: uses · coral dashed: forbids</span></div>
        <div class="card-body svg-wrap">${renderArchSvg(comps, layers)}</div>
      </div>
      <div class="card">
        <div class="card-head"><span>Inspector</span><span class="sub">${esc(S.selectedComp || 'layers')}</span></div>
        <div class="card-body">${renderCompInspector()}</div>
      </div>
    </div>
    ${comps.length >= 2 ? renderBoundaryMatrix(comps, d.reconcile?.failing_forbids || []) : ''}`;
  return html;
}

function renderBoundaryMatrix(comps, failingForbids) {
  const shown = comps.slice(0, 16);
  const violSet = new Set(failingForbids.map(e => `${e.from}->${e.to}`));
  let head = '<th>From \\ To</th>' + shown.map(c => `<th title="${esc(c.id)}">${esc(c.id.slice(0,8))}</th>`).join('');
  let body = '';
  for (const r of shown) {
    const useSet = new Set(r.uses || []);
    const forbSet = new Set((r.forbids || []).map(f => f[0]));
    body += `<tr><td><a href="javascript:void(0)" onclick="pickComp('${esc(r.id)}')"><b>${esc(r.id)}</b></a></td>`;
    for (const c of shown) {
      if (r.id === c.id) {
        body += `<td style="text-align:center;color:var(--ink-muted)">·</td>`;
      } else if (violSet.has(`${r.id}->${c.id}`)) {
        body += `<td style="text-align:center;background:rgba(217,72,59,0.22);color:var(--forbid);font-weight:700" title="VIOLATION: ${esc(r.id)} imports forbidden ${esc(c.id)}">!!</td>`;
      } else if (forbSet.has(c.id)) {
        body += `<td style="text-align:center;color:var(--forbid)" title="${esc(r.id)} forbids ${esc(c.id)}">✕</td>`;
      } else if (useSet.has(c.id)) {
        body += `<td style="text-align:center;color:var(--facet-arch)" title="${esc(r.id)} uses ${esc(c.id)}">→</td>`;
      } else {
        body += `<td style="text-align:center;color:var(--hairline)"> </td>`;
      }
    }
    body += '</tr>';
  }
  return `<div class="card">
    <div class="card-head"><span>Boundary Matrix (${shown.length}×${shown.length})</span><span class="sub">→ uses · ✕ forbids · !! live violation</span></div>
    <div class="card-body" style="overflow-x:auto;padding:0"><table class="tbl"><thead><tr>${head}</tr></thead><tbody>${body}</tbody></table></div>
  </div>`;
}

function renderArchSvg(comps, layers) {
  if (!comps.length && layers.length) {
    const ls = layers[0];
    const w = 640, h = Math.max(260, ls.length * 54 + 40);
    let s = `<svg viewBox="0 0 ${w} ${h}" width="100%" height="${h}" xmlns="http://www.w3.org/2000/svg">`;
    ls.forEach((lbl, i) => {
      const y = 20 + i * 50;
      s += `<rect x="40" y="${y}" width="560" height="36" fill="var(--surface)" stroke="var(--facet-arch)" stroke-width="1.5"/>`;
      s += `<text x="56" y="${y+22}" fill="var(--ink)" font-family="var(--mono)" font-size="12">L${i}  ${esc(lbl)}</text>`;
      if (i > 0) s += `<line x1="320" y1="${y-14}" x2="320" y2="${y}" stroke="var(--ink-muted)" stroke-width="1.2"/>`;
    });
    return s + '</svg>';
  }
  if (!comps.length) return `<div class="sub">No \`component\` or \`layers\` declarations in this spec yet. Run \`meta scan\` to discover module groups.</div>`;

  const cols = Math.min(3, Math.max(1, Math.ceil(Math.sqrt(comps.length))));
  const bw = 185, bh = 74, gx = 54, gy = 48;
  const pos = {};
  comps.forEach((c, i) => {
    const col = i % cols, row = Math.floor(i / cols);
    pos[c.id] = { x: 26 + col * (bw + gx), y: 26 + row * (bh + gy), cx: 26 + col * (bw + gx) + bw/2, cy: 26 + row * (bh + gy) + bh/2 };
  });
  const rows = Math.ceil(comps.length / cols);
  const w = 52 + cols * bw + (cols - 1) * gx;
  const h = 52 + rows * bh + (rows - 1) * gy;

  let svg = `<svg viewBox="0 0 ${w} ${h}" width="100%" height="${Math.max(300, h)}" xmlns="http://www.w3.org/2000/svg">
    <defs>
      <marker id="arr-use" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0,1 L9,5 L0,9 z" fill="var(--facet-arch)"/></marker>
      <marker id="arr-forbid" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0,1 L9,5 L0,9 z" fill="var(--forbid)"/></marker>
    </defs>`;

  for (const c of comps) {
    const p1 = pos[c.id];
    for (const u of c.uses) {
      const p2 = pos[u]; if (!p2) continue;
      svg += `<line x1="${p1.cx}" y1="${p1.cy}" x2="${p2.cx}" y2="${p2.cy}" stroke="var(--facet-arch)" stroke-width="1.3" opacity="0.55" marker-end="url(#arr-use)"/>`;
    }
    for (const [f] of c.forbids) {
      const p2 = pos[f]; if (!p2) continue;
      svg += `<line x1="${p1.cx}" y1="${p1.cy+8}" x2="${p2.cx}" y2="${p2.cy+8}" stroke="var(--forbid)" stroke-width="1.8" stroke-dasharray="6 4" marker-end="url(#arr-forbid)"/>`;
    }
  }
  for (const c of comps) {
    const p = pos[c.id];
    const sel = S.selectedComp === c.id;
    const stroke = sel ? 'var(--ink)' : (c.external ? 'var(--ink-muted)' : 'var(--facet-arch)');
    const sw = sel ? 2.5 : 1.3;
    const dash = c.external ? '4 3' : 'none';
    svg += `<g style="cursor:pointer" onclick="pickComp('${esc(c.id)}')">
      <rect x="${p.x}" y="${p.y}" width="${bw}" height="${bh}" fill="var(--surface)" stroke="${stroke}" stroke-width="${sw}" stroke-dasharray="${dash}"/>
      <rect x="${p.x}" y="${p.y}" width="${bw}" height="4" fill="${c.external ? 'var(--ink-muted)' : 'var(--facet-arch)'}"/>
      <text x="${p.x+10}" y="${p.y+24}" fill="var(--ink)" font-family="var(--mono)" font-weight="700" font-size="12">${esc(c.id)}</text>
      <text x="${p.x+10}" y="${p.y+42}" fill="var(--ink-muted)" font-family="var(--mono)" font-size="10">${esc((c.owns[0] || c.packages[0] || '').slice(0,24))}</text>
      <text x="${p.x+10}" y="${p.y+60}" fill="${c.forbids.length ? 'var(--forbid)' : 'var(--ink-muted)'}" font-family="var(--mono)" font-size="10">${c.external ? 'external pkg' : `uses:${c.uses.length}  forbids:${c.forbids.length}`}</text>
    </g>`;
  }
  return svg + '</svg>';
}

function renderCompInspector() {
  const d = S.data;
  const c = d.map.components.find(x => x.id === S.selectedComp);
  if (!c) {
    if (d.map.layers.length) {
      return `<div><b>Declared Layers</b><br><br>${d.map.layers[0].map((l,i)=>`<div class="tag">L${i}: ${esc(l)}</div>`).join('<br>')}</div>`;
    }
    return `<div class="sub">Select a component to inspect its boundaries, locked symbols, and governing ADRs.</div>`;
  }
  const gov = d.adrs.filter(a => a.governs.includes(c.id) || c.forbids.some(f => f[1].includes(a.id)));
  let html = `<div style="font:700 15px var(--mono)">${esc(c.id)}</div>`;
  if (c.title) html += `<div style="margin-top:2px;font-weight:600">${esc(c.title)}</div>`;
  if (c.doc) html += `<div class="sub" style="margin-top:6px">${esc(c.doc)}</div>`;
  if (c.owns.length) html += `<div style="margin-top:10px"><div class="ex-head">Owns</div>${c.owns.map(o=>`<span class="tag">${esc(o)}</span>`).join('')}</div>`;
  if (c.packages.length) html += `<div style="margin-top:10px"><div class="ex-head">External Packages</div>${c.packages.map(o=>`<span class="tag">${esc(o)}</span>`).join('')}</div>`;
  if (c.uses.length) html += `<div style="margin-top:10px"><div class="ex-head">Uses</div>${c.uses.map(u=>`<span class="tag ok" style="cursor:pointer" onclick="pickComp('${esc(u)}')">${esc(u)}</span>`).join('')}</div>`;
  if (c.forbids.length) {
    html += `<div style="margin-top:10px"><div class="ex-head">Forbidden Boundaries</div>`;
    for (const [t, per] of c.forbids) {
      html += `<div><span class="tag forbid">✕ ${esc(t)}</span>${per.map(p=>`<span class="tag adr">per ${esc(p)}</span>`).join('')}</div>`;
    }
    html += `</div>`;
  }
  if (c.lock_symbols.length || c.lock_labels.length) {
    html += `<div style="margin-top:10px"><div class="ex-head">Locked Anchors</div>`;
    for (const s of c.lock_symbols) html += `<span class="tag model">sym:${esc(s)}</span>`;
    for (const l of c.lock_labels) html += `<span class="tag model">@meta-label:${esc(l)}</span>`;
    html += `</div>`;
  }
  for (const a of gov) {
    html += `<div class="adr-box"><b>ADR ${esc(a.id)}</b> — ${esc(a.title)}<br><span class="sub">${esc(a.rationale || a.statement || '')}</span>`;
    for (const r of a.rejected) {
      html += `<div class="rej-item"><b>rejected ${esc(r.slug)}:</b> ${esc(r.reason)}</div>`;
    }
    html += `</div>`;
  }
  return html;
}

function viewModels() {
  const d = S.data;
  const models = d.map.formal_models;
  const machines = d.machines || [];
  let html = `<div class="h1">Verified Formal Models <span class="sub">${models.length} model(s)</span></div>`;
  if (!models.length) {
    return html + `<div class="card"><div class="card-body sub">No formal \`machine\`, \`decision\`, or \`law\` blocks in this spec. Add one to verify invariants, concurrency races, LTL liveness, and Markov SLAs.</div></div>`;
  }
  html += `<div class="card"><div class="card-head"><span>Proof Certificate</span></div><div class="card-body"><table class="tbl"><thead><tr><th>Kind</th><th>Name</th><th>Verdict</th></tr></thead><tbody>`;
  for (const m of models) {
    html += `<tr><td><span class="tag model">${esc(m.kind)}</span></td><td><b>${esc(m.name)}</b></td><td>${esc(m.verdict)}</td></tr>`;
  }
  html += `</tbody></table></div></div>`;

  if (machines.length) {
    const m = machines[S.selectedMachine] || machines[0];
    html += `<div style="display:flex;gap:6px;flex-wrap:wrap">${machines.map((mc,i)=>`<button class="btn-light ${i===S.selectedMachine?'active':''}" onclick="selectMachine(${i})">machine ${esc(mc.name)}</button>`).join('')}</div>`;
    if (m.graph && m.graph.states.length) {
      const curId = S.machineTrace[S.machineTrace.length - 1] ?? m.graph.init;
      const prevId = S.machineTrace.length > 1 ? S.machineTrace[S.machineTrace.length - 2] : null;
      const cur = m.graph.states.find(s => s.id === curId) || m.graph.states[0];
      const prev = prevId != null ? m.graph.states.find(s => s.id === prevId) : null;
      const outgoing = m.graph.edges.filter(e => e.from === cur.id);
      html += `<div class="split">
        <div class="card">
          <div class="card-head"><span>Interactive State Stepper — ${esc(m.name)}</span>
            <span><button class="btn-light" onclick="stepBack()">← Undo</button> <button class="btn-light" onclick="resetTrace()">Reset</button></span>
          </div>
          <div class="card-body">
            <div class="sub" style="margin-bottom:8px">State #${cur.id} (depth ${cur.depth})${cur.terminal ? ' · TERMINAL' : ''} · trace length ${S.machineTrace.length - 1}</div>
            ${Object.entries(cur.fields || {}).map(([k,v])=>{
              const ch = prev && JSON.stringify(prev.fields[k]) !== JSON.stringify(v);
              return `<div class="state-field${ch?' changed':''}"><span>${esc(k)}</span><b>${esc(typeof v==='object'?JSON.stringify(v):v)}</b></div>`;
            }).join('')}
            <div class="ex-head" style="margin-top:14px">Enabled Transitions (${outgoing.length})</div>
            <div style="display:flex;flex-direction:column;gap:5px;margin-top:6px">
              ${outgoing.map(e=>`<button class="btn-light" style="text-align:left" onclick="stepTo(${e.to})">→ ${esc(e.label)} <span class="sub">(state #${e.to})</span></button>`).join('') || '<div class="sub">No outgoing transitions (terminal state).</div>'}
            </div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><span>Proved Properties &amp; Markov Analytics</span></div>
          <div class="card-body">
            <div class="ex-head">Invariants</div>
            ${(m.invariants||[]).map(i=>`<div class="tag ok">✓ ${esc(i)}</div>`).join('') || '<div class="sub">None</div>'}
            <div class="ex-head" style="margin-top:10px">Temporal / Liveness</div>
            ${(m.liveness||[]).map(l=>`<div class="tag model">✓ ${esc(l)}</div>`).join('') || '<div class="sub">None</div>'}
            ${m.markov ? renderMarkov(m.markov) : ''}
          </div>
        </div>
      </div>`;
    }
  }
  return html;
}

function renderMarkov(mk) {
  let out = `<div class="ex-head" style="margin-top:12px">Exact Markov Chain Analytics</div>`;
  if (mk.costs) {
    for (const c of mk.costs) {
      out += `<div style="margin-top:6px;font:12px var(--mono)"><b>${esc(c.name)}</b>: mean ${Number(c.mean).toFixed(2)} · p50 ${c.p50} · p95 ${c.p95} · p99 ${c.p99}</div>`;
    }
  }
  return out;
}

function selectMachine(i) { S.selectedMachine = i; S.machineTrace = [S.data.machines[i]?.graph?.init ?? 0]; renderView(); }
function stepTo(id) { S.machineTrace.push(id); renderView(); }
function stepBack() { if (S.machineTrace.length > 1) S.machineTrace.pop(); renderView(); }
function resetTrace() { S.machineTrace = [S.data.machines[S.selectedMachine]?.graph?.init ?? 0]; renderView(); }

function viewCheck() {
  const c = S.data.check;
  const r = S.data.reconcile;
  const spct = r && r.total_public_symbols ? Math.round((r.modeled_public_symbols / r.total_public_symbols) * 100) : 100;
  let html = `<div class="h1">Gate Health Check <span class="pill ${c.passed?'pass':'fail'}">${c.passed?'PASSED':'FAILED'}</span></div>
    <div class="kpi-row">
      <div class="kpi gate"><div class="kpi-label">Passed</div><div class="kpi-val">${c.counts.pass}</div></div>
      <div class="kpi forbid"><div class="kpi-label">Failed</div><div class="kpi-val">${c.counts.fail}</div></div>
      <div class="kpi adr"><div class="kpi-label">Warnings</div><div class="kpi-val">${c.counts.warn}</div></div>
      <div class="kpi arch"><div class="kpi-label">Symbol Coverage</div><div class="kpi-val">${spct}%</div><div class="meter"><i style="width:${spct}%"></i></div></div>
    </div>
    <div style="display:flex;gap:6px">
      ${['all','fail','warn','pass'].map(f=>`<button class="btn-light ${S.checkFilter===f?'active':''}" onclick="S.checkFilter='${f}';renderView()">${f.toUpperCase()}</button>`).join('')}
    </div>`;
  if ((c.expired_waivers && c.expired_waivers.length) || (c.unused_waivers && c.unused_waivers.length)) {
    html += `<div class="card"><div class="card-head"><span>Waiver Audit</span></div><div class="card-body">`;
    for (const w of c.expired_waivers || []) html += `<div style="color:var(--forbid);font:12px var(--mono)">✗ EXPIRED: ${esc(w)}</div>`;
    for (const w of c.unused_waivers || []) html += `<div style="color:var(--warn);font:12px var(--mono)">! UNUSED: ${esc(w)}</div>`;
    html += `</div></div>`;
  }
  for (const r of c.requirements) {
    const checks = r.checks.filter(ch => S.checkFilter === 'all' || ch.status === S.checkFilter);
    if (!checks.length) continue;
    html += `<div class="card"><div class="card-head"><span>${esc(r.id || '')} ${esc(r.title || '')}</span><span class="tag ${r.status==='pass'?'ok':(r.status==='fail'?'forbid':'warn')}">${esc(r.status.toUpperCase())}</span></div><div class="card-body">`;
    for (const ch of checks) {
      html += `<div style="padding:8px 0;border-bottom:1px solid var(--hairline)">
        <div style="display:flex;justify-content:space-between;gap:8px;font:12px var(--mono)">
          <span><span class="tag ${ch.status==='pass'?'ok':(ch.status==='fail'?'forbid':'warn')}">${esc(ch.status)}</span> <b>${esc(ch.label)}</b></span>
          <a href="javascript:void(0)" onclick="jumpSpecLine(${ch.line})">line ${ch.line}</a>
        </div>
        <div class="sub" style="margin-top:4px">${esc(ch.summary)}</div>`;
      for (const f of ch.findings || []) {
        html += `<div style="margin-top:4px;font:12px var(--mono);color:var(--forbid)">• ${f.file ? esc(f.file)+(f.line?':'+f.line:'')+': ' : ''}${esc(f.message)}</div>`;
      }
      for (const a of ch.adrs || []) {
        html += `<div class="adr-box"><b>decision ${esc(a.id)}</b>: ${esc(a.statement || a.title)}<br><span class="sub">${esc(a.rationale || '')}</span>`;
        for (const rej of a.rejected || []) html += `<div class="rej-item"><b>rejected ${esc(rej.slug)}:</b> ${esc(rej.reason)}</div>`;
        html += `</div>`;
      }
      html += `</div>`;
    }
    html += `</div></div>`;
  }
  return html;
}

function viewContract() {
  const files = S.data.files;
  return `<div class="h1">Per-File Edit Contract &amp; Source</div>
    <div style="display:flex;gap:8px;align-items:center">
      <select id="file-picker" class="btn-light" style="min-width:340px" onchange="S.selectedFile=this.value;loadLiveContract()">
        ${files.map(f=>`<option value="${esc(f)}" ${f===S.selectedFile?'selected':''}>${esc(f)}</option>`).join('')}
      </select>
      <span class="sub">What a coding agent sees via \`meta contract &lt;file&gt;\`</span>
    </div>
    <div class="split">
      <div class="card"><div class="card-head"><span>Edit Contract</span><span class="sub">${esc(S.selectedFile||'')}</span></div><div class="card-body" id="contract-pane">Loading…</div></div>
      <div class="card"><div class="card-head"><span>Source Preview</span></div><div class="card-body" id="source-pane" style="padding:0">Loading…</div></div>
    </div>`;
}

async function loadLiveContract() {
  const f = S.selectedFile;
  const cp = document.getElementById('contract-pane');
  const sp = document.getElementById('source-pane');
  if (!f || !cp) return;
  let c = S.data.contracts?.[f] || null;
  if (!c && S.data.live) {
    const res = await fetch('/api/contract?file=' + encodeURIComponent(f));
    const j = await res.json();
    c = j.contract;
  }
  if (c) {
    let h = `<div style="margin-bottom:8px">
      <span class="tag">${c.owner ? 'owner: component.' + esc(c.owner) : 'unowned'}</span>
      ${c.layer ? `<span class="tag">layer ${c.layer[0]}: ${esc(c.layer[1])}</span>` : ''}
      ${c.protected ? `<span class="tag forbid">PROTECTED RULER</span>` : ''}
    </div>`;
    if (c.must_not_import.length) {
      h += `<div class="ex-head">Must Not Import</div>`;
      for (const m of c.must_not_import) h += `<div><span class="tag forbid">✕ ${esc(m.target)}</span> <span class="sub">${esc(m.source)}</span></div>`;
    }
    if (c.rules.length) {
      h += `<div class="ex-head">File Rules</div>` + c.rules.map(r=>`<div style="font:12px var(--mono)">• ${esc(r)}</div>`).join('');
    }
    if (c.locked_anchors.length) {
      h += `<div class="ex-head">Locked Signatures &amp; Labels</div>` + c.locked_anchors.map(a=>`<span class="tag model">[${esc(a.status)}] ${esc(a.kind)} ${esc(a.name)}</span>`).join('');
    }
    for (const a of c.adrs || []) {
      h += `<div class="adr-box"><b>${esc(a.id)}</b>: ${esc(a.statement||a.title)}<div class="sub">${esc(a.rationale||'')}</div>${(a.rejected||[]).map(r=>`<div class="rej-item"><b>rejected ${esc(r.slug)}:</b> ${esc(r.reason)}</div>`).join('')}</div>`;
    }
    h += `<div class="ex-head">Verify Command</div><code>${esc(c.verify_command)}</code>`;
    cp.innerHTML = h;
  } else {
    cp.innerHTML = `<div class="sub">Run \`meta serve\` locally for live contracts on every file, or run \`meta contract ${esc(f)}\`.</div>`;
  }
  if (S.data.live && sp) {
    const sr = await fetch('/api/source?file=' + encodeURIComponent(f));
    const sj = await sr.json();
    if (sj.lines) {
      sp.innerHTML = `<div class="src-code">${sj.lines.map((l,i)=>`<div class="src-line"><span class="ln">${i+1}</span><span>${esc(l)}</span></div>`).join('')}</div>`;
    } else {
      sp.innerHTML = `<div class="card-body sub">${esc(sj.error||'Unavailable')}</div>`;
    }
  } else if (sp) {
    sp.innerHTML = `<div class="card-body sub">Live source viewer available in \`meta serve\` local mode.</div>`;
  }
}

function viewIndex() {
  const c = S.data.cognition;
  let html = `<div class="h1">Cognition Index <span class="sub">one agent-authored line per file · hash-bound · grounded</span></div>`;
  if (!c) return html + `<div class="card"><div class="card-body sub">No Cognition Index yet. Add <code>files "src/**" must be indexed</code> to the spec, then run <code>meta index plan</code> and let your agent write the entries (<code>meta index set</code> or the MCP tool <code>meta_index_update</code>).</div></div>`;
  const st = c.stats;
  const pct = st.in_scope ? Math.round((st.fresh / Math.max(st.in_scope, st.entries)) * 100) : 0;
  const q = (S.indexQuery || '').toLowerCase();
  const only = S.indexState || 'all';
  const rows = c.entries.filter(e => (only === 'all' || e.state === only) &&
    (!q || (e.path + ' ' + e.f + ' ' + e.a.join(' ') + ' ' + (e.s || '') + ' ' + e.r.join(' ')).toLowerCase().includes(q)));
  html += `<div class="kpi-row">
    <div class="kpi gate"><div class="kpi-label">Fresh</div><div class="kpi-val">${st.fresh}/${Math.max(st.in_scope, st.entries)}</div><div class="meter"><i style="width:${pct}%"></i></div></div>
    <div class="kpi forbid"><div class="kpi-label">Stale · Missing</div><div class="kpi-val">${st.stale} · ${st.missing}</div></div>
    <div class="kpi adr"><div class="kpi-label">Invalid · Orphan</div><div class="kpi-val">${st.invalid} · ${st.orphan}</div></div>
    <div class="kpi arch"><div class="kpi-label">Covered Source</div><div class="kpi-val">${st.covered_lines.toLocaleString()} <span class="sub">lines</span></div></div>
    <div class="kpi model"><div class="kpi-label">Index Size</div><div class="kpi-val">~${st.index_tokens.toLocaleString()} <span class="sub">tok</span></div></div>
    <div class="kpi"><div class="kpi-label">Compression</div><div class="kpi-val">${st.compression.toFixed(1)}×</div></div>
  </div>`;
  const chip = (k, label) => `<button class="btn-light${only===k?' active':''}" onclick="S.indexState='${k}';renderView()">${label}</button>`;
  html += `<div style="display:flex;gap:6px;align-items:center;flex-wrap:wrap">
    ${chip('all','All')}${chip('fresh','Fresh')}${chip('stale','Stale')}${chip('invalid','Invalid')}
    <input id="index-q" class="btn-light" style="flex:1;min-width:220px;text-align:left" placeholder="Filter by path, responsibility, API, constraint…" value="${esc(S.indexQuery||'')}" oninput="S.indexQuery=this.value;renderView();setTimeout(()=>{const i=document.getElementById('index-q');if(i){i.focus();i.setSelectionRange(i.value.length,i.value.length);}},0)">
    <span class="sub">${rows.length} shown · ${esc(st.index)}</span></div>`;
  if (c.missing.length && (only === 'all')) {
    html += `<div class="card"><div class="card-head"><span>Missing entries (${c.missing.length})</span><span class="sub">meta index plan</span></div><div class="card-body">${c.missing.slice(0,60).map(m=>`<span class="tag forbid">${esc(m)}</span>`).join('')}${c.missing.length>60?` <span class="sub">+${c.missing.length-60} more</span>`:''}</div></div>`;
  }
  const stateTag = e => e.state === 'fresh' ? '<span class="tag ok">fresh</span>' : e.state === 'stale' ? '<span class="tag forbid">stale</span>' : '<span class="tag warn">invalid</span>';
  const groups = {};
  for (const e of rows) { const d = e.path.includes('/') ? e.path.slice(0, e.path.lastIndexOf('/') + 1) : './'; (groups[d] = groups[d] || []).push(e); }
  for (const dir of Object.keys(groups).sort()) {
    html += `<div class="card"><div class="card-head"><span>${esc(dir)}</span><span class="sub">${groups[dir].length}</span></div><div class="card-body" style="padding:0">
      <table class="tbl"><thead><tr><th style="width:22%">File</th><th style="width:7%">Tags</th><th>F · R · A · S</th><th style="width:7%">State</th></tr></thead><tbody>
      ${groups[dir].map(e => `<tr>
        <td><a href="javascript:void(0)" onclick="S.selectedFile='${esc(e.path)}';go('contract')"><b>${esc(e.path.slice(dir === './' ? 0 : dir.length))}</b></a><div class="sub">@${esc(e.hash)}</div></td>
        <td><span class="tag model" title="${esc(e.layer)} · ${esc(e.domain)} · importance ${e.importance}">${esc(e.tags)}</span></td>
        <td><div>${esc(e.f)}</div>
          ${e.r.length ? `<div class="sub" style="margin-top:3px">R ${e.r.map(r=>`<a href="javascript:void(0)" onclick="S.indexQuery='${esc(r)}';renderView()">${esc(r)}</a>`).join(', ')}</div>` : ''}
          ${e.a.length ? `<div style="margin-top:3px">${e.a.map(a=>`<span class="tag">${esc(a)}</span>`).join('')}</div>` : ''}
          ${e.s ? `<div style="margin-top:4px;border-left:3px solid var(--facet-adr);padding-left:7px"><b>S</b> ${esc(e.s)}</div>` : ''}
          ${e.errors.map(x=>`<div class="sub" style="color:var(--forbid)">✕ ${esc(x)}</div>`).join('')}
        </td>
        <td>${stateTag(e)}</td></tr>`).join('')}
      </tbody></table></div></div>`;
  }
  return html;
}

function viewReconcile() {
  const r = S.data.reconcile;
  const sc = S.data.scan;
  const fpct = r.total_source_files ? Math.round((r.modeled_files / r.total_source_files) * 100) : 100;
  const spct = r.total_public_symbols ? Math.round((r.modeled_public_symbols / r.total_public_symbols) * 100) : 100;
  return `<div class="h1">Reflexion Reconciliation &amp; Codebase Scan</div>
    <div class="kpi-row">
      <div class="kpi gate"><div class="kpi-label">File Coverage</div><div class="kpi-val">${fpct}%</div><div class="meter"><i style="width:${fpct}%"></i></div></div>
      <div class="kpi arch"><div class="kpi-label">Public Symbol Coverage</div><div class="kpi-val">${spct}%</div><div class="meter"><i style="width:${spct}%"></i></div></div>
      <div class="kpi forbid"><div class="kpi-label">Failing Forbids</div><div class="kpi-val">${r.failing_forbids.length}</div></div>
      <div class="kpi adr"><div class="kpi-label">Divergences</div><div class="kpi-val">${r.divergences.length}</div></div>
      <div class="kpi"><div class="kpi-label">Dependency Cycles</div><div class="kpi-val">${sc.cycles.length}</div></div>
    </div>
    <div class="split">
      <div class="card"><div class="card-head"><span>Component Cohesion &amp; Instability</span></div><div class="card-body">
        <table class="tbl"><thead><tr><th>Component</th><th>Files</th><th>Pub Syms</th><th>In/Out</th><th>Cohesion</th><th>Instability</th></tr></thead><tbody>
        ${r.metrics.map(m=>`<tr><td><b>${esc(m.id)}</b></td><td>${m.files}</td><td>${m.public_symbols}</td><td>${m.fan_in}/${m.fan_out}</td><td>${m.cohesion.toFixed(2)}</td><td>${m.instability.toFixed(2)}</td></tr>`).join('') || '<tr><td colspan="6" class="sub">No components declared</td></tr>'}
        </tbody></table>
      </div></div>
      <div class="card"><div class="card-head"><span>Git Churn Hotspots (${sc.commits_scanned} commits)</span></div><div class="card-body">
        <table class="tbl"><thead><tr><th>File</th><th>Commits</th><th>LOC</th><th>Score</th></tr></thead><tbody>
        ${sc.hotspots.slice(0,10).map(h=>`<tr><td>${esc(h.file)}</td><td>${h.commits}</td><td>${h.loc}</td><td><b>${h.score}</b></td></tr>`).join('') || '<tr><td colspan="4" class="sub">No git history</td></tr>'}
        </tbody></table>
      </div></div>
    </div>
    <div class="card"><div class="card-head"><span>Git Co-Change (Hidden Temporal Coupling First)</span></div><div class="card-body">
      <table class="tbl"><thead><tr><th>File A</th><th>File B</th><th>Shared</th><th>Jaccard</th><th>Import?</th></tr></thead><tbody>
      ${sc.cochange.slice(0,12).map(c=>`<tr><td>${esc(c.a)}</td><td>${esc(c.b)}</td><td>${c.shared_commits}</td><td>${c.jaccard.toFixed(2)}</td><td><span class="tag ${c.has_import?'ok':'warn'}">${c.has_import?'linked':'HIDDEN'}</span></td></tr>`).join('') || '<tr><td colspan="5" class="sub">No recurring co-change pairs found</td></tr>'}
      </tbody></table>
    </div></div>`;
}

function viewDiff() {
  return `<div class="h1">Semantic Contract Diff <span class="sub">vs Git base revision</span></div>
    <div style="display:flex;gap:8px;align-items:center">
      <input id="diff-base" class="btn-light" style="width:180px;text-align:left" value="${esc(S.diffBase)}" onchange="S.diffBase=this.value;loadLiveDiff()">
      <button class="btn-light" onclick="S.diffBase=document.getElementById('diff-base').value||'HEAD';loadLiveDiff()">Compare</button>
      <span class="sub">Try <code>HEAD</code>, <code>HEAD~1</code>, or <code>origin/main</code></span>
    </div>
    <div id="diff-pane"><div class="card"><div class="card-body sub">Loading contract diff…</div></div></div>`;
}

async function loadLiveDiff() {
  const el = document.getElementById('diff-pane');
  if (!el) return;
  if (!S.data.live) {
    el.innerHTML = `<div class="card"><div class="card-body sub">Live Git revision diff is available when running <code>meta serve</code> locally, or via <code>meta diff --base origin/main --pr-comment</code> in CI.</div></div>`;
    return;
  }
  const res = await fetch('/api/diff?base=' + encodeURIComponent(S.diffBase || 'HEAD'));
  const d = await res.json();
  if (d.error) {
    el.innerHTML = `<div class="card"><div class="card-body" style="color:var(--forbid);font:12px var(--mono)">${esc(d.error)}</div></div>`;
    return;
  }
  let h = `<div class="kpi-row">
    <div class="kpi forbid"><div class="kpi-label">Breaking</div><div class="kpi-val">${d.breaking_count}</div></div>
    <div class="kpi adr"><div class="kpi-label">Review Required</div><div class="kpi-val">${d.review_count}</div></div>
    <div class="kpi gate"><div class="kpi-label">Non-Breaking</div><div class="kpi-val">${d.non_breaking_count}</div></div>
  </div>`;
  if (!d.items.length) {
    h += `<div class="card"><div class="card-body sub">No spec or lockfile differences between <code>${esc(d.base)}</code> and <code>${esc(d.head)}</code>.</div></div>`;
  } else {
    h += `<div class="card"><div class="card-head"><span>Changes (${d.base} → ${d.head})</span></div><div class="card-body" style="padding:0"><table class="tbl"><thead><tr><th>Severity</th><th>Category</th><th>Change</th></tr></thead><tbody>`;
    for (const it of d.items) {
      const cls = it.tier === 'breaking' ? 'forbid' : (it.tier === 'review_required' ? 'warn' : 'ok');
      h += `<tr><td><span class="tag ${cls}">${esc(it.tier)}</span></td><td><code>${esc(it.category)}</code></td><td>${esc(it.message)}</td></tr>`;
    }
    h += `</tbody></table></div></div>`;
  }
  el.innerHTML = h;
}

function viewAdrs() {
  const adrs = S.data.adrs;
  let html = `<div class="h1">Architectural Decision Records <span class="sub">${adrs.length} recorded</span></div>`;
  if (!adrs.length) return html + `<div class="card"><div class="card-body sub">No \`adr\` blocks declared yet. Add \`adr ID "title" { statement ...; rationale ...; reject ...; governs ... }\` so coding agents understand why boundaries exist.</div></div>`;
  for (const a of adrs) {
    html += `<div class="card"><div class="card-head"><span>${esc(a.id)} — ${esc(a.title)}</span><span><span class="tag ${a.status==='active'?'ok':'warn'}">${esc(a.status)}</span> <a href="javascript:void(0)" onclick="jumpSpecLine(${a.line})">line ${a.line}</a></span></div>
      <div class="card-body">
        ${a.statement ? `<p><b>Statement:</b> ${esc(a.statement)}</p>` : ''}
        ${a.rationale ? `<p style="margin-top:6px"><b>Rationale:</b> ${esc(a.rationale)}</p>` : ''}
        ${a.governs.length ? `<div style="margin-top:8px">${a.governs.map(g=>`<span class="tag adr">governs ${esc(g)}</span>`).join('')}</div>` : ''}
        ${a.rejected.length ? `<div style="margin-top:10px"><div class="ex-head">Rejected Alternatives (never re-propose)</div>${a.rejected.map(r=>`<div class="rej-item"><b>✕ ${esc(r.slug)}:</b> ${esc(r.reason)}</div>`).join('')}</div>` : ''}
      </div></div>`;
  }
  return html;
}

function viewSpec() {
  const lines = (S.data.spec_source || '').split('\n');
  const hl = line => {
    let s = esc(line);
    if (/^\s*\/\//.test(line)) return `<span class="cm">${s}</span>`;
    s = s.replace(/\b(spec|tier|base|protect|let|type|symmetric|fn|law|decision|machine|adr|component|waive|req|layers|files|file|added|each|lock|symbol|label|run|cases|forall|owns|uses|forbids|per|reason|statement|rationale|reject|governs|verified_by|state|init|terminal|invariant|property|action|fair|fault|step|require|ensure|bind|expect)\b/g, '<span class="kw">$1</span>');
    return s;
  };
  return `<div class="h1">Specification Source <span class="sub">${esc(S.data.spec)} (${lines.length} lines)</span></div>
    <div class="src-code">${lines.map((l,i)=>`<div id="spec-line-${i+1}" class="src-line${S.specHighlightLine===i+1?' hl':''}"><span class="ln">${i+1}</span><span>${hl(l)}</span></div>`).join('')}</div>`;
}

// Jump Command Palette (⌘K / Ctrl+K)
function openJump() {
  const m = document.getElementById('jump-modal');
  m.classList.add('open');
  const inp = document.getElementById('jump-input');
  inp.value = '';
  inp.focus();
  renderJumpList('');
}
function closeJump() { document.getElementById('jump-modal').classList.remove('open'); }
function renderJumpList(q) {
  const d = S.data; if (!d) return;
  const qq = q.toLowerCase();
  const items = [];
  for (const c of d.map.components) items.push({ kind: 'component', id: c.id, fn: () => pickComp(c.id) });
  for (const a of d.adrs) items.push({ kind: 'adr', id: `${a.id} — ${a.title}`, fn: () => go('adrs') });
  for (const m of d.map.formal_models) items.push({ kind: m.kind, id: m.name, fn: () => go('models') });
  for (const r of d.map.requirements) items.push({ kind: 'req', id: `${r.id||''} ${r.title||''}`, fn: () => go('check') });
  for (const f of d.files) items.push({ kind: 'file', id: f, fn: () => { S.selectedFile = f; go('contract'); } });
  const filtered = items.filter(x => x.id.toLowerCase().includes(qq) || x.kind.includes(qq)).slice(0, 30);
  window.__JUMP_ITEMS__ = filtered;
  document.getElementById('jump-list').innerHTML = filtered.map((it, idx) =>
    `<div class="modal-row" onclick="window.__JUMP_ITEMS__[${idx}].fn();closeJump()"><span>${esc(it.id)}</span><span class="tag">${esc(it.kind)}</span></div>`
  ).join('') || `<div class="modal-row sub">No matches</div>`;
}

document.querySelectorAll('.nav-item').forEach(el => el.addEventListener('click', () => go(el.dataset.view)));
document.getElementById('btn-jump').addEventListener('click', openJump);
document.getElementById('btn-refresh').addEventListener('click', loadSnapshot);
document.getElementById('btn-live').addEventListener('click', () => {
  const btn = document.getElementById('btn-live');
  if (S.autoTimer) {
    clearInterval(S.autoTimer);
    S.autoTimer = null;
    btn.textContent = 'Auto: off';
  } else {
    S.autoTimer = setInterval(loadSnapshot, 5000);
    btn.textContent = 'Auto: 5s';
  }
});
document.getElementById('btn-theme').addEventListener('click', () => {
  const next = document.documentElement.dataset.theme === 'dark' ? '' : 'dark';
  document.documentElement.dataset.theme = next;
  localStorage.setItem('meta-workbench-theme', next);
});
document.getElementById('jump-input').addEventListener('input', e => renderJumpList(e.target.value));
document.getElementById('jump-modal').addEventListener('click', e => { if (e.target.id === 'jump-modal') closeJump(); });
document.addEventListener('keydown', e => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); openJump(); }
  else if (e.key === 'Escape') closeJump();
});
if (localStorage.getItem('meta-workbench-theme') === 'dark') document.documentElement.dataset.theme = 'dark';
loadSnapshot();
</script>
</body>
</html>
"##;
