//! `--emit html` (`explorer`): zero-dependency, self-contained interactive
//! HTML State-Space & Trace Explorer.
//!
//! Works 100% offline with zero CDN scripts. Embeds the verified state graphs,
//! invariants, temporal properties, reachability witnesses, and Markov/cost
//! analytics as JSON inside a single HTML file with:
//! - Interactive step-through state inspector & field diff highlighting
//! - Clickable outgoing transitions (with keyboard shortcuts `1..9`, `←`, `r`)
//! - Built-in layered SVG state-graph renderer with zoom/pan and active path
//! - Trace timeline & copyable `meta trace` CLI command
//! - Markov absorption probability bars & latency/cost percentile cards

use serde_json::json;

use super::REPO_URL;
use crate::ir::Gate;

pub(super) fn html(gate: &Gate, spec_rel: &str) -> String {
    let machines_json: Vec<serde_json::Value> = gate
        .proof
        .machines
        .iter()
        .map(|m| {
            let graph = m.graph.as_ref().map(|g| {
                json!({
                    "states": g.states,
                    "fields": g.fields,
                    "depths": g.depths,
                    "terminal": g.terminal,
                    "edges": g.edges,
                })
            });
            json!({
                "name": m.name,
                "doc": m.doc,
                "verdict": m.verdict(),
                "exhaustive": m.exhaustive,
                "symmetry_reduced": m.symmetry_reduced,
                "reachable_states": m.reachable_states,
                "transitions_explored": m.transitions_explored,
                "invariants": m.invariants_proved,
                "liveness": m.liveness_proved,
                "transitions": m.transitions_proved,
                "reachables": m.reachable_witnesses,
                "markov": m.markov,
                "graph": graph,
            })
        })
        .collect();

    let payload = json!({
        "spec": spec_rel,
        "gate": gate.name,
        "tier": gate.tier.name(),
        "summary": gate.proof.summary_line(),
        "machines": machines_json,
    });
    // Prevent `</script>` inside embedded JSON strings from closing the script tag.
    let data_js = serde_json::to_string(&payload)
        .expect("serializes")
        .replace("</", "<\\/");

    HTML_TEMPLATE
        .replace("__TITLE__", &escape_html(&gate.name))
        .replace("__SPEC__", &escape_html(spec_rel))
        .replace("__REPO__", REPO_URL)
        .replace("__DATA__", &data_js)
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const HTML_TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>__TITLE__ — meta-lang State Explorer</title>
<style>
:root {
  --bg: #0d1117; --panel: #161b22; --card: #1c222b; --border: #2d333b;
  --text: #e6edf3; --muted: #8b949e; --accent: #58a6ff; --ok: #3fb950;
  --warn: #d29922; --err: #f85149; --diff-bg: rgba(210,153,34,0.16);
  --active: #1f6feb; --node: #21262d; --mono: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
body.light {
  --bg: #f6f8fa; --panel: #ffffff; --card: #f3f4f6; --border: #d0d7de;
  --text: #1f2328; --muted: #57606a; --accent: #0969da; --ok: #1a7f37;
  --warn: #9a6700; --err: #cf222e; --diff-bg: rgba(154,103,0,0.12);
  --active: #0969da; --node: #ffffff;
}
* { box-sizing: border-box; margin: 0; padding: 0; }
body { background: var(--bg); color: var(--text); font: 13px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; height: 100vh; display: flex; flex-direction: column; overflow: hidden; }
header { display: flex; align-items: center; gap: 12px; padding: 10px 16px; background: var(--panel); border-bottom: 1px solid var(--border); flex-wrap: wrap; }
header .brand { font-weight: 700; font-size: 15px; letter-spacing: -0.02em; }
header .brand span { color: var(--accent); }
.pill { display: inline-flex; align-items: center; gap: 5px; padding: 2px 8px; border-radius: 999px; font-size: 11px; font-weight: 600; border: 1px solid var(--border); background: var(--card); color: var(--muted); }
.pill.ok { color: var(--ok); border-color: rgba(63,185,80,0.4); }
.pill.warn { color: var(--warn); border-color: rgba(210,153,34,0.4); }
.pill.accent { color: var(--accent); border-color: rgba(88,166,255,0.4); }
.tabs { display: flex; gap: 4px; margin-left: 8px; }
.tab { padding: 4px 10px; border-radius: 6px; border: 1px solid var(--border); background: transparent; color: var(--muted); cursor: pointer; font-weight: 600; font-size: 12px; }
.tab.active { background: var(--active); color: #fff; border-color: var(--active); }
.spacer { flex: 1; }
button.btn { padding: 4px 10px; border-radius: 6px; border: 1px solid var(--border); background: var(--card); color: var(--text); cursor: pointer; font-size: 12px; font-weight: 500; }
button.btn:hover { border-color: var(--accent); color: var(--accent); }
button.btn:disabled { opacity: 0.4; cursor: default; }
main { flex: 1; display: grid; grid-template-columns: 320px 1fr 320px; min-height: 0; }
@media (max-width: 1024px) { main { grid-template-columns: 1fr; overflow-y: auto; } }
section.pane { display: flex; flex-direction: column; min-height: 0; border-right: 1px solid var(--border); background: var(--panel); }
section.pane:last-child { border-right: none; border-left: 1px solid var(--border); }
.pane-head { padding: 9px 14px; font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); border-bottom: 1px solid var(--border); display: flex; justify-content: space-between; align-items: center; }
.pane-body { flex: 1; overflow-y: auto; padding: 12px 14px; }
.state-card { background: var(--card); border: 1px solid var(--border); border-radius: 8px; padding: 10px 12px; margin-bottom: 14px; }
.field-row { display: flex; justify-content: space-between; align-items: baseline; gap: 8px; padding: 4px 6px; border-radius: 4px; font-family: var(--mono); font-size: 12px; }
.field-row.changed { background: var(--diff-bg); }
.field-k { color: var(--muted); }
.field-v { color: var(--text); text-align: right; word-break: break-word; }
.field-old { color: var(--warn); text-decoration: line-through; margin-right: 6px; font-size: 11px; }
.edge-btn { width: 100%; text-align: left; background: var(--card); border: 1px solid var(--border); border-radius: 7px; padding: 8px 10px; margin-bottom: 7px; cursor: pointer; color: var(--text); display: flex; flex-direction: column; gap: 3px; transition: border-color 0.12s, transform 0.08s; }
.edge-btn:hover { border-color: var(--accent); transform: translateX(2px); }
.edge-btn.crash { border-style: dashed; border-color: rgba(248,81,73,0.55); }
.edge-btn.crash:hover { border-color: var(--err); }
.edge-top { display: flex; justify-content: space-between; align-items: center; gap: 6px; font-family: var(--mono); font-size: 12px; font-weight: 600; }
.edge-key { font-size: 10px; padding: 1px 5px; border-radius: 4px; background: var(--panel); border: 1px solid var(--border); color: var(--muted); }
.edge-preview { font-family: var(--mono); font-size: 11px; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
#graph-pane { background: var(--bg); position: relative; display: flex; flex-direction: column; min-height: 0; }
#graph-wrap { flex: 1; overflow: auto; position: relative; cursor: grab; }
#graph-wrap:active { cursor: grabbing; }
svg#graph { display: block; min-width: 100%; min-height: 100%; }
.g-node { cursor: pointer; }
.g-node rect { fill: var(--node); stroke: var(--border); stroke-width: 1.5; rx: 8; }
.g-node.visited rect { stroke: var(--accent); }
.g-node.active rect { fill: var(--active); stroke: #fff; stroke-width: 2; }
.g-node.active text { fill: #fff; }
.g-node text { fill: var(--text); font-family: var(--mono); font-size: 11px; }
.g-edge { fill: none; stroke: var(--border); stroke-width: 1.4; }
.g-edge.crash { stroke: var(--err); stroke-dasharray: 4 3; opacity: 0.7; }
.g-edge.taken { stroke: var(--accent); stroke-width: 2.4; }
.g-elabel { fill: var(--muted); font-family: var(--mono); font-size: 9.5px; }
.trace-item { padding: 6px 8px; border-left: 2px solid var(--border); margin-left: 6px; margin-bottom: 6px; cursor: pointer; border-radius: 0 6px 6px 0; }
.trace-item:hover { background: var(--card); }
.trace-item.current { border-left-color: var(--accent); background: var(--card); }
.trace-act { font-family: var(--mono); font-size: 11.5px; color: var(--accent); font-weight: 600; }
.trace-st { font-family: var(--mono); font-size: 11px; color: var(--muted); margin-top: 2px; word-break: break-word; }
.prop-list { list-style: none; display: flex; flex-direction: column; gap: 5px; margin-bottom: 14px; }
.prop-list li { display: flex; align-items: center; gap: 7px; font-size: 12px; padding: 4px 8px; background: var(--card); border-radius: 5px; }
.prop-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--ok); flex-shrink: 0; }
.bar-row { margin-bottom: 8px; }
.bar-head { display: flex; justify-content: space-between; font-family: var(--mono); font-size: 11px; margin-bottom: 3px; }
.bar-track { height: 7px; border-radius: 4px; background: var(--card); overflow: hidden; border: 1px solid var(--border); }
.bar-fill { height: 100%; background: var(--accent); border-radius: 3px; }
.cost-grid { display: grid; grid-template-columns: repeat(2, 1fr); gap: 6px; margin-bottom: 12px; }
.cost-box { background: var(--card); border: 1px solid var(--border); border-radius: 6px; padding: 7px 9px; }
.cost-lbl { font-size: 10px; text-transform: uppercase; color: var(--muted); }
.cost-val { font-family: var(--mono); font-size: 14px; font-weight: 700; color: var(--text); }
.toast { position: fixed; bottom: 16px; right: 16px; background: var(--active); color: #fff; padding: 8px 14px; border-radius: 8px; font-size: 12px; opacity: 0; transition: opacity 0.2s; pointer-events: none; }
.toast.show { opacity: 1; }
.muted { color: var(--muted); font-size: 12px; }
h4 { font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--muted); margin: 12px 0 6px; }
</style>
</head>
<body>
<header>
  <div class="brand">meta-lang <span>explorer</span></div>
  <span class="pill" id="spec-pill">__SPEC__</span>
  <div class="tabs" id="machine-tabs"></div>
  <span class="pill ok" id="verdict-pill"></span>
  <div class="spacer"></div>
  <button class="btn" id="btn-back" title="Step back (Backspace / ←)">← Back</button>
  <button class="btn" id="btn-rand" title="Take a random transition">Random</button>
  <button class="btn" id="btn-reset" title="Reset to init (r)">Reset</button>
  <button class="btn" id="btn-copy" title="Copy meta trace CLI command">Copy trace</button>
  <button class="btn" id="btn-theme" title="Toggle light/dark theme">Theme</button>
</header>
<main>
  <section class="pane">
    <div class="pane-head"><span>Current State</span><span id="state-id-badge">s0 (init)</span></div>
    <div class="pane-body">
      <div class="state-card" id="state-fields"></div>
      <h4>Enabled Transitions <span id="edge-count"></span></h4>
      <div id="transitions"></div>
    </div>
  </section>
  <section id="graph-pane">
    <div class="pane-head">
      <span id="graph-title">State Graph</span>
      <span class="muted">Click any node to jump · Keys: 1-9 step, ← back, r reset</span>
    </div>
    <div id="graph-wrap"><svg id="graph"></svg></div>
  </section>
  <section class="pane">
    <div class="pane-head"><span>Trace &amp; Proof</span><span id="step-count">0 steps</span></div>
    <div class="pane-body">
      <h4>Trace History</h4>
      <div id="trace-list"></div>
      <h4>Verified Properties</h4>
      <ul class="prop-list" id="prop-list"></ul>
      <div id="markov-box"></div>
    </div>
  </section>
</main>
<div class="toast" id="toast">Copied!</div>
<script>
const DATA = __DATA__;
let curMach = 0;
let history = [{ sid: 0, label: 'init' }];

function activeMachine() { return DATA.machines[curMach]; }
function curSid() { return history[history.length - 1].sid; }
function prevSid() { return history.length > 1 ? history[history.length - 2].sid : null; }

function esc(s) {
  return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
}

function showToast(msg) {
  const t = document.getElementById('toast');
  t.textContent = msg;
  t.classList.add('show');
  setTimeout(() => t.classList.remove('show'), 1600);
}

function buildTabs() {
  const el = document.getElementById('machine-tabs');
  el.innerHTML = '';
  DATA.machines.forEach((m, i) => {
    const b = document.createElement('button');
    b.className = 'tab' + (i === curMach ? ' active' : '');
    b.textContent = m.name;
    b.onclick = () => { curMach = i; history = [{ sid: 0, label: 'init' }]; render(); };
    el.appendChild(b);
  });
}

function shortestPathTo(g, target) {
  if (target === 0) return [{ sid: 0, label: 'init' }];
  const prev = new Map([[0, null]]);
  const q = [0];
  while (q.length) {
    const u = q.shift();
    if (u === target) break;
    for (const [from, to, lbl] of g.edges) {
      if (from === u && !prev.has(to)) {
        prev.set(to, { u, lbl });
        q.push(to);
      }
    }
  }
  if (!prev.has(target)) return [{ sid: 0, label: 'init' }];
  const path = [];
  let c = target;
  while (c !== 0) {
    const p = prev.get(c);
    path.push({ sid: c, label: p.lbl });
    c = p.u;
  }
  path.reverse();
  return [{ sid: 0, label: 'init' }, ...path];
}

function renderState(m) {
  const g = m.graph;
  const sid = curSid();
  const psid = prevSid();
  const isTerm = g && g.terminal.includes(sid);
  document.getElementById('state-id-badge').textContent =
    `s${sid}${sid === 0 ? ' (init)' : ''}${isTerm ? ' [terminal]' : ''}`;
  const fieldsEl = document.getElementById('state-fields');
  if (!g) {
    fieldsEl.innerHTML = `<div class="muted">State graph has ${m.reachable_states} states (exceeds interactive render limit). Use <code>meta sim</code> or <code>meta trace</code>.</div>`;
    document.getElementById('transitions').innerHTML = '';
    return;
  }
  const curFields = g.fields[sid] || {};
  const prevFields = psid !== null ? (g.fields[psid] || {}) : null;
  const keys = Array.from(new Set([...Object.keys(curFields), ...(prevFields ? Object.keys(prevFields) : [])]));
  fieldsEl.innerHTML = keys.map(k => {
    const v = curFields[k] ?? '—';
    const ov = prevFields ? (prevFields[k] ?? '—') : v;
    const ch = prevFields !== null && v !== ov;
    return `<div class="field-row${ch ? ' changed' : ''}">
      <span class="field-k">${esc(k)}</span>
      <span class="field-v">${ch ? `<span class="field-old">${esc(ov)}</span>` : ''}${esc(v)}</span>
    </div>`;
  }).join('');

  const outs = g.edges.filter(e => e[0] === sid);
  document.getElementById('edge-count').textContent = `(${outs.length})`;
  const trEl = document.getElementById('transitions');
  if (!outs.length) {
    trEl.innerHTML = `<div class="muted">${isTerm ? 'Terminal state (legitimate end state).' : 'No outgoing transitions.'}</div>`;
  } else {
    trEl.innerHTML = '';
    outs.forEach((e, idx) => {
      const [, to, lbl] = e;
      const isCrash = lbl.includes(' crashes ');
      const btn = document.createElement('button');
      btn.className = 'edge-btn' + (isCrash ? ' crash' : '');
      btn.innerHTML = `<div class="edge-top"><span>${isCrash ? '⚡ ' : ''}${esc(lbl)}</span><span class="edge-key">${idx < 9 ? idx + 1 : `s${to}`}</span></div>
        <div class="edge-preview">→ s${to}: ${esc(g.states[to])}</div>`;
      btn.onclick = () => { history.push({ sid: to, label: lbl }); render(); };
      trEl.appendChild(btn);
    });
  }
}

function renderGraph(m) {
  const svg = document.getElementById('graph');
  const g = m.graph;
  document.getElementById('graph-title').textContent = `State Graph · ${m.name} (${m.reachable_states} states, ${m.transitions_explored} transitions)`;
  if (!g) { svg.innerHTML = ''; return; }

  const layers = new Map();
  g.depths.forEach((d, sid) => {
    if (!layers.has(d)) layers.set(d, []);
    layers.get(d).push(sid);
  });
  const sortedDepths = Array.from(layers.keys()).sort((a,b) => a - b);
  const nodeW = 190, nodeH = 44, gapX = 44, gapY = 82, pad = 36;
  const maxCols = Math.max(1, ...Array.from(layers.values()).map(v => v.length));
  const totalW = Math.max(640, maxCols * (nodeW + gapX) + pad * 2);
  const totalH = Math.max(380, sortedDepths.length * (nodeH + gapY) + pad * 2);
  const pos = new Map();
  sortedDepths.forEach((d, row) => {
    const nodes = layers.get(d);
    const rowW = nodes.length * nodeW + (nodes.length - 1) * gapX;
    const startX = (totalW - rowW) / 2;
    nodes.forEach((sid, col) => {
      pos.set(sid, { x: startX + col * (nodeW + gapX), y: pad + row * (nodeH + gapY) });
    });
  });

  const visitedSet = new Set(history.map(h => h.sid));
  const takenPairs = new Set();
  for (let i = 1; i < history.length; i++) {
    takenPairs.add(`${history[i-1].sid}->${history[i].sid}:${history[i].label}`);
  }
  const active = curSid();

  let out = `<defs>
    <marker id="arr" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M0 1 L10 5 L0 9 z" fill="currentColor"/></marker>
  </defs>`;
  // Edges
  const pairSeen = new Map();
  g.edges.forEach(([from, to, lbl]) => {
    const a = pos.get(from), b = pos.get(to);
    if (!a || !b) return;
    const key = `${Math.min(from,to)}-${Math.max(from,to)}`;
    const mult = pairSeen.get(key) || 0;
    pairSeen.set(key, mult + 1);
    const isCrash = lbl.includes(' crashes ');
    const isTaken = takenPairs.has(`${from}->${to}:${lbl}`);
    const cls = `g-edge${isCrash ? ' crash' : ''}${isTaken ? ' taken' : ''}`;
    let d, lx, ly;
    if (from === to) {
      const x = a.x + nodeW, y = a.y + nodeH / 2;
      d = `M ${x} ${y - 8} C ${x + 42} ${y - 30}, ${x + 42} ${y + 30}, ${x} ${y + 8}`;
      lx = x + 36; ly = y;
    } else {
      const x1 = a.x + nodeW / 2, y1 = a.y + (b.y >= a.y ? nodeH : 0);
      const x2 = b.x + nodeW / 2, y2 = b.y + (b.y >= a.y ? 0 : nodeH);
      const bend = (mult % 2 === 0 ? 1 : -1) * (mult > 0 ? 28 * Math.ceil(mult / 2) : (from > to ? 34 : 0));
      const mx = (x1 + x2) / 2 + bend, my = (y1 + y2) / 2;
      d = `M ${x1} ${y1} Q ${mx} ${my} ${x2} ${y2}`;
      lx = mx; ly = my - 4;
    }
    const shortLbl = lbl.length > 22 ? lbl.slice(0, 21) + '…' : lbl;
    out += `<path class="${cls}" d="${d}" style="color:${isTaken ? 'var(--accent)' : isCrash ? 'var(--err)' : 'var(--border)'}" marker-end="url(#arr)"/>`;
    if (g.edges.length <= 80 || isTaken) {
      out += `<text class="g-elabel" x="${lx}" y="${ly}" text-anchor="middle">${esc(shortLbl)}</text>`;
    }
  });
  // Nodes
  g.states.forEach((st, sid) => {
    const p = pos.get(sid);
    if (!p) return;
    const isTerm = g.terminal.includes(sid);
    const cls = `g-node${sid === active ? ' active' : ''}${visitedSet.has(sid) ? ' visited' : ''}`;
    const shortSt = st.length > 26 ? st.slice(0, 25) + '…' : st;
    out += `<g class="${cls}" data-sid="${sid}" transform="translate(${p.x},${p.y})">
      <rect width="${nodeW}" height="${nodeH}"/>
      ${isTerm ? `<rect x="3" y="3" width="${nodeW-6}" height="${nodeH-6}" style="fill:none;opacity:0.55"/>` : ''}
      <text x="10" y="17" style="font-weight:700">s${sid}${sid === 0 ? ' · init' : ''}${isTerm ? ' · ✓' : ''}</text>
      <text x="10" y="33" style="opacity:0.85">${esc(shortSt)}</text>
    </g>`;
  });
  svg.setAttribute('width', totalW);
  svg.setAttribute('height', totalH);
  svg.innerHTML = out;
  svg.querySelectorAll('.g-node').forEach(el => {
    el.onclick = () => {
      const target = Number(el.getAttribute('data-sid'));
      history = shortestPathTo(g, target);
      render();
    };
  });
}

function renderRight(m) {
  const g = m.graph;
  document.getElementById('step-count').textContent = `${history.length - 1} step${history.length === 2 ? '' : 's'}`;
  const list = document.getElementById('trace-list');
  list.innerHTML = '';
  history.forEach((h, i) => {
    const div = document.createElement('div');
    div.className = 'trace-item' + (i === history.length - 1 ? ' current' : '');
    const st = g ? g.states[h.sid] : '';
    div.innerHTML = `<div class="trace-act">${i}. ${esc(h.label)}</div><div class="trace-st">s${h.sid}: ${esc(st)}</div>`;
    div.onclick = () => { history = history.slice(0, i + 1); render(); };
    list.appendChild(div);
  });

  const props = [];
  (m.invariants || []).forEach(n => props.push(`invariant ${n}`));
  (m.liveness || []).forEach(n => props.push(`property ${n}`));
  (m.transitions || []).forEach(n => props.push(`transition ${n}`));
  (m.reachables || []).forEach(w => props.push(`reachable ${w.name} (${w.steps} steps)`));
  document.getElementById('prop-list').innerHTML = props.length
    ? props.map(p => `<li><span class="prop-dot"></span><span>${esc(p)}</span></li>`).join('')
    : '<li class="muted">No named invariants or properties.</li>';

  const mb = document.getElementById('markov-box');
  if (!m.markov) { mb.innerHTML = ''; return; }
  let mh = '<h4>Markov &amp; Cost Analytics</h4>';
  if (m.markov.terminal_probs && m.markov.terminal_probs.length) {
    mh += m.markov.terminal_probs.slice(0, 8).map(([st, p]) => {
      const pct = (p * 100).toFixed(2);
      return `<div class="bar-row"><div class="bar-head"><span>${esc(st)}</span><span>${pct}%</span></div><div class="bar-track"><div class="bar-fill" style="width:${Math.min(100, p*100)}%"></div></div></div>`;
    }).join('');
  }
  if (m.markov.costs && m.markov.costs.length) {
    m.markov.costs.forEach(c => {
      mh += `<div class="cost-grid">
        <div class="cost-box"><div class="cost-lbl">${esc(c.name)} mean</div><div class="cost-val">${c.mean.toFixed(2)}</div></div>
        ${c.p50 != null ? `<div class="cost-box"><div class="cost-lbl">p50 / p95 / p99</div><div class="cost-val">${c.p50.toFixed(0)} / ${c.p95.toFixed(0)} / ${c.p99.toFixed(0)}</div></div>` : ''}
      </div>`;
    });
  }
  if (m.markov.expects_proved && m.markov.expects_proved.length) {
    mh += '<ul class="prop-list">' + m.markov.expects_proved.map(e => `<li><span class="prop-dot"></span><span>expect ${esc(e)}</span></li>`).join('') + '</ul>';
  }
  mb.innerHTML = mh;
}

function render() {
  if (!DATA.machines.length) {
    document.getElementById('verdict-pill').textContent = 'No machines';
    document.getElementById('state-fields').innerHTML = '<div class="muted">This spec contains no state machines.</div>';
    return;
  }
  buildTabs();
  const m = activeMachine();
  const vp = document.getElementById('verdict-pill');
  vp.textContent = (m.exhaustive ? 'PROVED' : 'BOUNDED') + (m.symmetry_reduced ? ' · SYMMETRY' : '');
  vp.className = 'pill ' + (m.exhaustive ? 'ok' : 'warn');
  document.getElementById('btn-back').disabled = history.length <= 1;
  renderState(m);
  renderGraph(m);
  renderRight(m);
}

document.getElementById('btn-back').onclick = () => { if (history.length > 1) { history.pop(); render(); } };
document.getElementById('btn-reset').onclick = () => { history = [{ sid: 0, label: 'init' }]; render(); };
document.getElementById('btn-rand').onclick = () => {
  const g = activeMachine()?.graph;
  if (!g) return;
  const outs = g.edges.filter(e => e[0] === curSid());
  if (!outs.length) return;
  const pick = outs[Math.floor(Math.random() * outs.length)];
  history.push({ sid: pick[1], label: pick[2] });
  render();
};
document.getElementById('btn-copy').onclick = () => {
  const m = activeMachine();
  const steps = history.slice(1).map(h => h.label).join(', ');
  const cmd = `meta trace ${DATA.spec} --machine ${m.name} --steps "${steps}" --extend 1`;
  navigator.clipboard?.writeText(cmd).then(() => showToast('Copied meta trace command')).catch(() => showToast(cmd));
};
document.getElementById('btn-theme').onclick = () => document.body.classList.toggle('light');
document.addEventListener('keydown', e => {
  if (e.target.tagName === 'INPUT' || e.target.tagName === 'TEXTAREA') return;
  if (e.key === 'Backspace' || e.key === 'ArrowLeft') { if (history.length > 1) { history.pop(); render(); } }
  else if (e.key === 'r' || e.key === 'R') { history = [{ sid: 0, label: 'init' }]; render(); }
  else if (e.key >= '1' && e.key <= '9') {
    const g = activeMachine()?.graph;
    if (!g) return;
    const outs = g.edges.filter(x => x[0] === curSid());
    const idx = Number(e.key) - 1;
    if (outs[idx]) { history.push({ sid: outs[idx][1], label: outs[idx][2] }); render(); }
  }
});

render();
</script>
</body>
</html>
"##;
