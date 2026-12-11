//! Conformance traces synthesized from the explored graph.

use std::collections::BTreeSet;

use super::*;

/// Upper bound on synthesized transition-coverage traces per machine.
const MAX_EDGE_TRACES: usize = 128;

pub(super) fn synthesize_traces(mac: &MachineDecl, ex: &Explored) -> Vec<ConformanceTrace> {
    let mut traces = Vec::new();
    let is_deterministic = mac.actions.iter().all(|a| !a.steps.is_empty());
    let states = &ex.states;
    let step_to = |from: usize, ei: usize| -> TraceStep {
        let e = &ex.adj[from][ei];
        TraceStep {
            action: mac.actions[e.act].name.name.clone(),
            args: e.args.clone(),
            expect_ok: true,
            expected_state: is_deterministic.then(|| states[e.to].clone()),
            note: None,
        }
    };
    let probe = |sid: usize, act: usize, args: &ArgList, note: String| TraceStep {
        action: mac.actions[act].name.name.clone(),
        args: args.clone(),
        expect_ok: false,
        expected_state: is_deterministic.then(|| states[sid].clone()),
        note: Some(note),
    };
    let reject_note = |act: usize| {
        format!(
            "`require` guard of `{}` is false; SUT must reject without mutating state",
            mac.actions[act].name.name
        )
    };

    // 1. Shortest-path action coverage traces, each ending with one rejected call.
    for (act_idx, fire) in ex.first_fire.iter().enumerate() {
        let Some((from, ei)) = *fire else { continue };
        let mut steps: Vec<TraceStep> = path_to(from, &ex.parents)
            .into_iter()
            .map(|(f, i)| step_to(f, i))
            .collect();
        steps.push(step_to(from, ei));
        let post = ex.adj[from][ei].to;
        if let Some((bad, bad_args)) = ex.disabled[post].first() {
            steps.push(probe(post, *bad, bad_args, reject_note(*bad)));
        }
        traces.push(ConformanceTrace {
            label: format!("cover:{}", mac.actions[act_idx].name.name),
            steps,
        });
    }

    // 2. Transition coverage: every explored edge, with every action that is
    //    disabled at its source and target probed for rejection.
    let probes_at = |sid: usize| -> Vec<TraceStep> {
        let mut seen = BTreeSet::new();
        ex.disabled[sid]
            .iter()
            .filter(|(a, _)| seen.insert(*a))
            .map(|(a, args)| probe(sid, *a, args, reject_note(*a)))
            .collect()
    };
    let mut edge_no = 0usize;
    'edges: for (sid, edges) in ex.adj.iter().enumerate() {
        for (ei, e) in edges.iter().enumerate() {
            if edge_no >= MAX_EDGE_TRACES {
                break 'edges;
            }
            edge_no += 1;
            let mut steps: Vec<TraceStep> = path_to(sid, &ex.parents)
                .into_iter()
                .map(|(f, i)| step_to(f, i))
                .collect();
            steps.extend(probes_at(sid));
            steps.push(step_to(sid, ei));
            steps.extend(probes_at(e.to));
            traces.push(ConformanceTrace {
                label: format!("edge#{edge_no}"),
                steps,
            });
        }
    }

    // 3. Seeded random walks mixing valid transitions (75%) and invalid guard probes (25%).
    let walk_count = mac
        .bind
        .as_ref()
        .and_then(|b| b.traces.map(|(n, _)| n))
        .unwrap_or(16);
    let walk_steps = mac
        .bind
        .as_ref()
        .and_then(|b| b.steps.map(|(n, _)| n))
        .unwrap_or(6);
    let mut rng_state = mac
        .bind
        .as_ref()
        .and_then(|b| b.seed.map(|(s, _)| s))
        .unwrap_or(2026)
        ^ 0x9E37_79B9_7F4A_7C15;
    let mut next_u64 = || -> u64 {
        rng_state ^= rng_state << 13;
        rng_state ^= rng_state >> 7;
        rng_state ^= rng_state << 17;
        rng_state
    };

    for w in 0..walk_count {
        let mut cur = 0usize;
        let mut steps = Vec::new();
        for _ in 0..walk_steps {
            let disabled = &ex.disabled[cur];
            let try_invalid = (next_u64() % 4 == 0) && !disabled.is_empty();
            if try_invalid {
                let (bad, ref bad_args) = disabled[(next_u64() as usize) % disabled.len()];
                steps.push(probe(
                    cur,
                    bad,
                    bad_args,
                    format!(
                        "`require` guard of `{}` is false",
                        mac.actions[bad].name.name
                    ),
                ));
            } else if !ex.adj[cur].is_empty() {
                let ei = (next_u64() as usize) % ex.adj[cur].len();
                steps.push(step_to(cur, ei));
                cur = ex.adj[cur][ei].to;
            } else if !disabled.is_empty() {
                let (bad, ref bad_args) = disabled[(next_u64() as usize) % disabled.len()];
                steps.push(probe(
                    cur,
                    bad,
                    bad_args,
                    format!(
                        "`require` guard of `{}` is false in terminal state",
                        mac.actions[bad].name.name
                    ),
                ));
                break;
            } else {
                break;
            }
        }
        if !steps.is_empty() {
            traces.push(ConformanceTrace {
                label: format!("walk#{}", w + 1),
                steps,
            });
        }
    }

    traces
}
