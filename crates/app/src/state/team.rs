//! The team diagram's pure logic: the vertical layered layout, its edges, node colours, the
//! per-agent timeline ("tijek") and the "what changed while you were away" digest.

use super::reducer::{Block, ChatItem, Items};
use mymux_core::team::{FeedEntry, FeedKind, Team, WorkState, Worker, LEAD};
use mymux_core::{t, tv};
use std::collections::{BTreeMap, BTreeSet};

pub const NODE_H: f64 = 58.0;
const NODE_MAX_W: f64 = 210.0;
const GAP_X: f64 = 14.0;
const GAP_Y: f64 = 34.0;
pub const PAD: f64 = 12.0;
/// At most this many nodes side by side; a fuller layer wraps into another row.
const MAX_PER_ROW: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct NodeBox {
    pub id: String,
    pub x: f64,
    pub y: f64,
    /// The lead is wider than the workers (it carries the totals and "Zaustavi sve").
    pub w: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diagram {
    pub nodes: Vec<NodeBox>,
    pub node_w: f64,
    pub width: f64,
    pub height: f64,
}

impl Diagram {
    pub fn get(&self, id: &str) -> Option<&NodeBox> {
        self.nodes.iter().find(|n| n.id == id)
    }
}

/// Dependency depth of a worker: 1 below the lead, one more than its deepest dependency.
fn depth(team: &Team, worker: &str, seen: &mut Vec<String>) -> usize {
    if seen.iter().any(|s| s == worker) || seen.len() > 32 {
        return 1;
    }
    seen.push(worker.to_string());
    let deps: Vec<String> = team.task_of(worker).map(|t| t.depends_on.clone()).unwrap_or_default();
    let d = deps.iter().filter_map(|d| team.tasks.iter().find(|t| &t.id == d)).map(|t| depth(team, &t.worker, seen) + 1).max().unwrap_or(1);
    seen.pop();
    d
}

/// Lead on top, workers in layers by dependency depth; a layer of more than a few nodes wraps,
/// so the panel never scrolls sideways. `moved` positions (dragged nodes) win over the layout.
pub fn layout(team: &Team, width: f64, moved: &BTreeMap<String, (f64, f64)>) -> Diagram {
    let width = width.max(160.0);
    let per_row = (((width - 2.0 * PAD + GAP_X) / (140.0 + GAP_X)).floor() as usize).clamp(1, MAX_PER_ROW);
    let node_w = ((width - 2.0 * PAD - (per_row as f64 - 1.0) * GAP_X) / per_row as f64).min(NODE_MAX_W);
    let mut layers: BTreeMap<usize, Vec<&Worker>> = BTreeMap::new();
    for w in &team.workers {
        layers.entry(depth(team, &w.id, &mut vec![])).or_default().push(w);
    }
    let row_x = |n: usize| {
        let used = n as f64 * node_w + (n as f64 - 1.0) * GAP_X;
        (width - used) / 2.0
    };
    let lead_w = (2.0 * node_w + GAP_X).min(width - 2.0 * PAD).min(260.0).max(node_w);
    let mut nodes = vec![NodeBox { id: LEAD.into(), x: (width - lead_w) / 2.0, y: PAD, w: lead_w }];
    let mut y = PAD + NODE_H + GAP_Y;
    for ws in layers.values() {
        for row in ws.chunks(per_row) {
            let x0 = row_x(row.len());
            for (i, w) in row.iter().enumerate() {
                nodes.push(NodeBox { id: w.id.clone(), x: x0 + i as f64 * (node_w + GAP_X), y, w: node_w });
            }
            y += NODE_H + GAP_Y;
        }
    }
    for n in &mut nodes {
        if let Some((x, y)) = moved.get(&n.id) {
            n.x = x.clamp(0.0, (width - n.w).max(0.0));
            n.y = y.max(0.0);
        }
    }
    let height = nodes.iter().map(|n| n.y + NODE_H).fold(0.0, f64::max) + PAD;
    Diagram { nodes, node_w, width, height }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    /// A dependency (dashed, "ovisi") rather than a task from the lead.
    pub dependency: bool,
}

/// Lead → worker for tasks without dependencies, dependency → dependent otherwise.
pub fn edges(team: &Team) -> Vec<Edge> {
    let mut out = vec![];
    for task in &team.tasks {
        let deps: Vec<&str> = task.depends_on.iter().filter_map(|d| team.tasks.iter().find(|t| &t.id == d)).map(|t| t.worker.as_str()).collect();
        if deps.is_empty() {
            out.push(Edge { from: LEAD.into(), to: task.worker.clone(), dependency: false });
        }
        for d in deps {
            out.push(Edge { from: d.into(), to: task.worker.clone(), dependency: true });
        }
    }
    out
}

/// SVG path of an edge: from the bottom middle of one node to the top middle of the other.
pub fn edge_path(d: &Diagram, e: &Edge) -> Option<String> {
    let (a, b) = (d.get(&e.from)?, d.get(&e.to)?);
    let (x1, y1) = (a.x + a.w / 2.0, a.y + NODE_H);
    let (x2, y2) = (b.x + b.w / 2.0, b.y);
    let bend = ((y2 - y1).abs() / 2.0).max(18.0);
    Some(format!("M {x1:.1} {y1:.1} C {x1:.1} {:.1}, {x2:.1} {:.1}, {x2:.1} {y2:.1}", y1 + bend, y2 - bend))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Green,
    /// Needs attention soon: waits for an approval, or has not reported for a while.
    Yellow,
    Red,
    Grey,
    Done,
}

impl Tone {
    pub fn dot(self) -> &'static str {
        match self {
            Tone::Green => "bg-ok",
            Tone::Yellow => "bg-warn",
            Tone::Red => "bg-danger",
            Tone::Grey => "bg-fg-faint",
            Tone::Done => "bg-ok",
        }
    }
}

/// A report older than this makes a running worker yellow.
pub const STALE_MS: i64 = 5 * 60_000;

pub fn tone(state: WorkState, waits_for_human: bool, since_report_ms: Option<i64>) -> Tone {
    match state {
        WorkState::NeedsDecision | WorkState::Blocked | WorkState::Error => Tone::Red,
        WorkState::Done => Tone::Done,
        WorkState::Waiting | WorkState::Stopped => Tone::Grey,
        WorkState::Running if waits_for_human || since_report_ms.is_some_and(|a| a > STALE_MS) => Tone::Yellow,
        WorkState::Running => Tone::Green,
    }
}

/// One line of an agent's timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub at: Option<i64>,
    pub text: String,
    pub state: Option<WorkState>,
    /// Condensed tool activity rather than a report.
    pub tools: bool,
}

/// Tool calls of a conversation in order: (name, input).
pub fn tool_calls(items: &Items) -> Vec<(String, serde_json::Value)> {
    items
        .iter()
        .filter_map(|i| match &**i {
            ChatItem::Assistant { blocks, .. } => Some(blocks),
            _ => None,
        })
        .flatten()
        .filter_map(|b| match b {
            Block::Tool(tb) => Some((tb.name.clone(), tb.input.clone())),
            _ => None,
        })
        .collect()
}

fn short_tool(name: &str) -> String {
    name.strip_prefix("mcp__mymux__").or_else(|| name.strip_prefix("mcp__")).unwrap_or(name).to_string()
}

/// The folder a file tool works in, relative to the conversation's folder ("store/").
fn dir_of(input: &serde_json::Value, cwd: &str) -> Option<String> {
    let p = input["file_path"].as_str().or(input["notebook_path"].as_str()).or(input["path"].as_str())?;
    let p = p.replace('\\', "/");
    let base = cwd.replace('\\', "/");
    let rel = p.strip_prefix(base.trim_end_matches('/')).map(|r| r.trim_start_matches('/').to_string()).unwrap_or(p.clone());
    let dir = rel.rsplit_once('/').map(|(d, _)| d.rsplit('/').next().unwrap_or(d).to_string());
    Some(dir.map(|d| format!("{d}/")).unwrap_or_else(|| "./".into()))
}

/// Runs of the same tool in the same folder become one line: "7× Edit u store/".
pub fn condense(calls: &[(String, serde_json::Value)], cwd: &str) -> Vec<String> {
    let mut runs: Vec<(String, Option<String>, usize)> = vec![];
    for (name, input) in calls {
        let key = (short_tool(name), dir_of(input, cwd));
        match runs.last_mut() {
            Some(last) if last.0 == key.0 && last.1 == key.1 => last.2 += 1,
            _ => runs.push((key.0, key.1, 1)),
        }
    }
    runs.into_iter()
        .map(|(name, dir, n)| {
            let count = if n > 1 { format!("{n}× ") } else { String::new() };
            match dir {
                Some(d) => tv("{count}{tool} u {dir}", &[("count", &count), ("tool", &name), ("dir", &d)]),
                None => format!("{count}{name}"),
            }
        })
        .collect()
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A worker's timeline: its reports with their times, and between them what it did with tools.
pub fn worker_timeline(w: &Worker, calls: &[(String, serde_json::Value)]) -> Vec<Line> {
    let mut out = vec![];
    let mut k = 0;
    let mut run: Vec<(String, serde_json::Value)> = vec![];
    let flush = |run: &mut Vec<(String, serde_json::Value)>, out: &mut Vec<Line>| {
        out.extend(condense(run, &w.cwd).into_iter().map(|text| Line { at: None, text, state: None, tools: true }));
        run.clear();
    };
    let status = |e: &mymux_core::team::StatusEntry| Line {
        at: Some(e.at),
        text: match e.progress {
            Some(p) if e.state != WorkState::Done => format!("{} · {p}%", e.step),
            _ => e.step.clone(),
        },
        state: Some(e.state),
        tools: false,
    };
    for (name, input) in calls {
        if name.ends_with("__report_status") {
            let step = norm(input["step"].as_str().unwrap_or_default());
            // Entries the app set before this report (start, a decision) came before the tools since the last one.
            match w.history[k..].iter().position(|e| e.step == step) {
                Some(j) => {
                    out.extend(w.history[k..k + j].iter().map(status));
                    flush(&mut run, &mut out);
                    out.push(status(&w.history[k + j]));
                    k += j + 1;
                }
                None => flush(&mut run, &mut out),
            }
        } else {
            run.push((name.clone(), input.clone()));
        }
    }
    flush(&mut run, &mut out);
    out.extend(w.history[k..].iter().map(status));
    out
}

/// The lead's timeline: whom it started, stopped and told what, and the reports it got back.
/// `calls` are its tool calls, for the reason behind each start (the first line of the prompt).
pub fn lead_timeline(team: &Team, calls: &[(String, serde_json::Value)]) -> Vec<Line> {
    let why: BTreeMap<String, String> = calls
        .iter()
        .filter(|(n, _)| n.ends_with("__worker_spawn"))
        .filter_map(|(_, i)| Some((i["name"].as_str()?.to_string(), norm(i["prompt"].as_str()?.lines().find(|l| !l.trim().is_empty())?))))
        .collect();
    team.feed
        .iter()
        .filter(|f| f.node == LEAD || f.kind == FeedKind::Reported)
        .map(|f| {
            let mut text = f.text.clone();
            if f.kind == FeedKind::Spawned {
                if let Some(reason) = team.workers.iter().find(|w| f.text.contains(&w.name)).and_then(|w| why.get(&w.name)) {
                    let mut r: String = reason.chars().take(90).collect();
                    if reason.chars().count() > 90 {
                        r.push('…');
                    }
                    text = format!("{text} — {r}");
                }
            }
            Line { at: Some(f.at), text, state: f.state, tools: false }
        })
        .collect()
}

/// Up to three lines about what changed since `since`, and the nodes whose state changed.
pub fn digest(team: &Team, since: i64) -> (Vec<String>, BTreeSet<String>) {
    let recent: Vec<&FeedEntry> = team.feed.iter().filter(|f| f.at > since).collect();
    let changed: BTreeSet<String> = recent.iter().filter(|f| f.node != LEAD && f.state.is_some()).map(|f| f.node.clone()).collect();
    let in_state = |s: WorkState| -> Vec<String> { team.workers.iter().filter(|w| changed.contains(&w.id) && w.status.state == s).map(|w| w.name.clone()).collect() };
    let started: Vec<String> = recent.iter().filter(|f| f.kind == FeedKind::Spawned).filter_map(|f| team.workers.iter().find(|w| f.text.contains(&w.name)).map(|w| w.name.clone())).collect();
    let mut lines = vec![];
    for (names, label) in [
        (in_state(WorkState::NeedsDecision), t("čeka tvoju odluku")),
        (in_state(WorkState::Error).into_iter().chain(in_state(WorkState::Blocked)).collect(), t("ima problem")),
        (in_state(WorkState::Done), t("gotovo")),
        (started, t("novo pokrenuto")),
    ] {
        if !names.is_empty() {
            lines.push(format!("{label}: {}", names.join(", ")));
        }
    }
    if lines.is_empty() && !recent.is_empty() {
        lines.push(tv("{n} promjena, ništa ne čeka tebe", &[("n", &recent.len())]));
    }
    lines.truncate(3);
    (lines, changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mymux_core::team::{parse_report, StatusEntry};
    use serde_json::json;

    fn team(n: usize, chain: bool) -> Team {
        let mut tm = Team::new("T", "Vođa", "L");
        for i in 0..n {
            let deps = if chain && i > 0 { vec![format!("t{i}")] } else { vec![] };
            tm.add_worker(&format!("W{i}"), "x", "s", "C:/p", None, "default", deps, i as i64);
        }
        tm
    }

    fn overlaps(d: &Diagram) -> bool {
        d.nodes.iter().enumerate().any(|(i, a)| d.nodes[i + 1..].iter().any(|b| a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + NODE_H && b.y < a.y + NODE_H))
    }

    #[test]
    fn layers_follow_dependencies() {
        let tm = team(3, true);
        let d = layout(&tm, 400.0, &BTreeMap::new());
        let y = |id: &str| d.get(id).unwrap().y;
        assert!(y(LEAD) < y("w1") && y("w1") < y("w2") && y("w2") < y("w3"));
        assert!(!overlaps(&d));
        let e = edges(&tm);
        assert_eq!(e[0], Edge { from: LEAD.into(), to: "w1".into(), dependency: false });
        assert_eq!(e[1], Edge { from: "w1".into(), to: "w2".into(), dependency: true });
        assert!(edge_path(&d, &e[1]).unwrap().starts_with("M "));
    }

    #[test]
    fn a_full_layer_wraps_and_never_overflows_the_width() {
        for width in [220.0, 360.0, 520.0, 900.0] {
            let d = layout(&team(5, false), width, &BTreeMap::new());
            assert!(!overlaps(&d), "{width}");
            assert!(d.nodes.iter().all(|n| n.x >= 0.0 && n.x + n.w <= width + 0.01), "{width}");
            let rows: BTreeSet<i64> = d.nodes.iter().filter(|n| n.id != LEAD).map(|n| n.y as i64).collect();
            assert!(rows.len() >= 2, "five workers never fit one row ({width})");
        }
        let narrow = layout(&team(3, false), 220.0, &BTreeMap::new());
        assert_eq!(narrow.nodes.iter().filter(|n| n.id != LEAD).map(|n| n.y as i64).collect::<BTreeSet<_>>().len(), 3);
    }

    #[test]
    fn dragged_nodes_keep_their_place_inside_the_panel() {
        let moved = BTreeMap::from([("w1".to_string(), (5000.0, 40.0))]);
        let d = layout(&team(2, false), 400.0, &moved);
        let n = d.get("w1").unwrap();
        assert_eq!((n.x, n.y), (400.0 - n.w, 40.0));
    }

    #[test]
    fn colours_by_state() {
        assert_eq!(tone(WorkState::Running, false, Some(1000)), Tone::Green);
        assert_eq!(tone(WorkState::Running, true, None), Tone::Yellow);
        assert_eq!(tone(WorkState::Running, false, Some(STALE_MS + 1)), Tone::Yellow);
        assert_eq!(tone(WorkState::NeedsDecision, false, None), Tone::Red);
        assert_eq!(tone(WorkState::Waiting, false, None), Tone::Grey);
        assert_eq!(tone(WorkState::Done, false, None), Tone::Done);
    }

    #[test]
    fn timeline_interleaves_reports_with_condensed_tools() {
        let mut w = team(1, false).workers[0].clone();
        w.cwd = "C:/p".into();
        w.history = vec![
            StatusEntry { at: 1, state: WorkState::Running, step: "započinje".into(), progress: None },
            StatusEntry { at: 2, state: WorkState::Running, step: "čitam".into(), progress: Some(10) },
            StatusEntry { at: 3, state: WorkState::Done, step: "kraj".into(), progress: Some(100) },
        ];
        let edit = |p: &str| ("Edit".to_string(), json!({ "file_path": p }));
        let report = |s: &str| ("mcp__mymux__report_status".to_string(), json!({ "step": s }));
        let calls = vec![("Glob".to_string(), json!({})), report("čitam"), edit("C:/p/store/a.rs"), edit("C:/p/store/b.rs"), edit("C:/p/ui/c.rs"), ("Bash".into(), json!({ "command": "ls" })), report("kraj")];
        let lines: Vec<String> = worker_timeline(&w, &calls).into_iter().map(|l| l.text).collect();
        assert_eq!(lines, ["započinje", "Glob", "čitam · 10%", "2× Edit u store/", "Edit u ui/", "Bash", "kraj"]);
    }

    #[test]
    fn digest_names_what_changed() {
        let mut tm = team(2, false);
        tm.apply_report("w1", parse_report(&json!({ "state": "done", "step": "k", "outcome": "o" }), "").unwrap(), 100);
        tm.apply_report("w2", parse_report(&json!({ "state": "needs_decision", "step": "k", "decision": { "question": "?", "options": ["a", "b"] } }), "d").unwrap(), 101);
        let (lines, changed) = digest(&tm, 50);
        assert_eq!(lines, ["čeka tvoju odluku: W1", "gotovo: W0"]);
        assert_eq!(changed, BTreeSet::from(["w1".to_string(), "w2".to_string()]));
        assert!(digest(&tm, 200).0.is_empty());
        let lead = lead_timeline(&tm, &[("mcp__mymux__worker_spawn".into(), json!({ "name": "W0", "prompt": "Napravi tablicu\nviše" }))]);
        assert!(lead[0].text.ends_with("— Napravi tablicu"), "{:?}", lead[0]);
    }
}
