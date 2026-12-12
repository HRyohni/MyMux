//! "Tim": the lead's diagram beside its conversation (or full window). Lead on top, workers below,
//! dependent tasks further down; a click on a node opens that agent's timeline ("tijek"), a feed of
//! one-line events sits under the diagram, and a short digest says what changed while you were away.

use super::common::{use_overlay, Icon};
use super::icons;
use crate::actions::{close_session, open_lead, save_team, worker_session};
use crate::runtime::{agent, err_text, STORE};
use crate::state::reducer::{now_ms, InfoLevel};
use crate::state::team::{digest, edge_path, edges, layout, lead_timeline, tone, tool_calls, worker_timeline, Line, Tone, NODE_H};
use crate::storage;
use dioxus::prelude::*;
use mymux_core::team::{Team, TeamChange, WorkState, LEAD};
use mymux_core::{t, tv};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

/// lucide "network".
pub const TEAM_ICON: &str = r#"<rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3"/><path d="M12 12V8"/>"#;
const MAXIMIZE: &str = r#"<path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="M21 3l-7 7"/><path d="M3 21l7-7"/>"#;
const MINIMIZE: &str = r#"<path d="M4 14h6v6"/><path d="M20 10h-6V4"/><path d="M14 10l7-7"/><path d="M3 21l7-7"/>"#;
const LIST: &str = r#"<path d="M3 12h.01"/><path d="M3 18h.01"/><path d="M3 6h.01"/><path d="M8 12h13"/><path d="M8 18h13"/><path d="M8 6h13"/>"#;

/// The lead whose diagram fills the window.
pub static TEAM_FULL: GlobalSignal<Option<String>> = Signal::global(|| None);
/// Team id -> the node whose timeline is open.
static SELECTED: GlobalSignal<HashMap<String, String>> = Signal::global(HashMap::new);
/// Lead session -> the worker conversation its pane shows instead of the lead's (a click on a node).
pub static VIEWING: GlobalSignal<HashMap<String, String>> = Signal::global(HashMap::new);
/// Edges a message just travelled: (team, from, to, seq).
static FLASH: GlobalSignal<Vec<(String, String, String, u64)>> = Signal::global(Vec::new);
/// Dragged node positions by team.
type Positions = BTreeMap<String, (f64, f64)>;
static POS: GlobalSignal<HashMap<String, Positions>> = Signal::global(HashMap::new);
/// When each team's diagram was last looked at (Unix ms).
static SEEN: GlobalSignal<HashMap<String, i64>> = Signal::global(|| storage::get_json(SEEN_KEY).unwrap_or_default());
const SEEN_KEY: &str = "mymux.teamSeen";

fn pos_key(team: &str) -> String {
    format!("mymux.teamPos.{team}")
}

/// Away this long, the panel greets you with what changed.
fn away_ms() -> i64 {
    std::env::var("MYMUX_TEAM_AWAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(180_000)
}

/// "Novi voditelj" from the sidebar or the palette.
pub fn new_lead() {
    spawn(async {
        if let Err(e) = open_lead(None).await {
            tracing::warn!("lead not created: {e:#}");
        }
    });
}

/// A team's tree changed (AgentEvent::Team): mirrored into the store, saved, and shown.
pub fn on_team(team: Team, change: TeamChange) {
    save_team(&team);
    match &change {
        TeamChange::WorkerSpawned { meta, .. } => STORE.write().add_worker((**meta).clone(), &team.lead_session),
        TeamChange::WorkerStopped { worker } => {
            let sid = team.worker(worker).map(|w| w.session_id.clone()).unwrap_or_default();
            if STORE.peek().sessions.contains_key(&sid) {
                close_session(&sid);
            }
        }
        TeamChange::Message { from, to } => {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            FLASH.write().push((team.id.clone(), from.clone(), to.clone(), seq));
            spawn(async move {
                tokio::time::sleep(Duration::from_millis(1600)).await;
                FLASH.write().retain(|f| f.3 != seq);
            });
        }
        TeamChange::StatusReported { worker } => {
            if let Some(w) = team.worker(worker).filter(|w| w.status.state == WorkState::NeedsDecision) {
                let q = w.status.decision.as_ref().map(|d| d.question.clone()).unwrap_or_default();
                if !dioxus::desktop::window().is_focused() {
                    crate::platform::toast(&format!("{} · {q}", w.name), Some(w.session_id.clone()));
                }
            }
        }
        _ => {}
    }
    STORE.write().teams.insert(team.id.clone(), team);
}

/// Picks option `choice` of a worker's decision (node buttons, timeline, inbox).
pub fn answer_decision(team: &str, worker: &str, choice: usize) {
    if let Err(e) = agent().answer_decision(team, worker, choice) {
        let lead = STORE.peek().teams.get(team).map(|t| t.lead_session.clone()).unwrap_or_default();
        STORE.write().add_info(&lead, tv("Odluka nije poslana: {error}", &[("error", &err_text(&e))]), InfoLevel::Error);
    }
}

fn select(team: &str, node: Option<&str>) {
    let mut s = SELECTED.write();
    match node {
        Some(n) => s.insert(team.to_string(), n.to_string()),
        None => s.remove(team),
    };
}

/// Shows `node`'s conversation in the lead's pane, left of the diagram (the lead's own for LEAD).
fn view_node(team: &str, lead_session: &str, node: &str) {
    if node == LEAD {
        VIEWING.write().remove(lead_session);
        return;
    }
    let (team, lead, node) = (team.to_string(), lead_session.to_string(), node.to_string());
    spawn(async move {
        match worker_session(&team, &node).await {
            Ok(Some(sid)) => {
                VIEWING.write().insert(lead, sid);
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("worker not shown: {e:#}"),
        }
    });
}

fn clock(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_millis_opt(ms).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default()
}

fn money(v: f64) -> String {
    format!("${v:.2}")
}

fn dot_class(state: Option<WorkState>) -> &'static str {
    match state {
        Some(s) => tone(s, false, None).dot(),
        None => "bg-fg-faint",
    }
}

/// Cost of a worker: the live conversation's total, else the last one the tree saw.
fn worker_cost(w: &mymux_core::team::Worker) -> Option<f64> {
    STORE.read().sessions.get(&w.session_id).and_then(|s| s.meta.cost_usd).or(w.cost_usd)
}

#[component]
pub fn TeamPanel(session_id: String) -> Element {
    rsx! { TeamView { lead_session: session_id, full: false } }
}

/// The diagram over the whole window, the timeline on its right.
#[component]
pub fn TeamFull(lead_session: String) -> Element {
    use_overlay();
    rsx! {
        div { class: "fixed inset-0 z-40 bg-bg flex flex-col fade-in",
            TeamView { lead_session, full: true }
        }
    }
}

#[component]
fn TeamView(lead_session: String, full: bool) -> Element {
    let tid = STORE.read().sessions.get(&lead_session).and_then(|s| s.meta.team.as_ref().map(|r| r.team.clone())).unwrap_or_default();
    let mut width = use_signal(|| 360.0);
    let mut feed_open = use_signal(|| true);
    // "Što se promijenilo otkad nisi gledao": since when, while it is shown.
    let mut since = use_signal({
        let tid = tid.clone();
        move || {
            let seen = SEEN.peek().get(&tid).copied().unwrap_or(0);
            (seen > 0 && now_ms() - seen > away_ms()).then_some(seen)
        }
    });
    use_hook({
        let tid = tid.clone();
        move || {
            SEEN.write().insert(tid, now_ms());
            storage::set_json(SEEN_KEY, &*SEEN.peek());
        }
    });
    use_future({
        let tid = tid.clone();
        move || {
            let tid = tid.clone();
            async move {
                let mut tick = 0u64;
                loop {
                    tick += 1;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    if !dioxus::desktop::window().is_focused() {
                        continue;
                    }
                    let seen = SEEN.peek().get(&tid).copied().unwrap_or(0);
                    if seen > 0 && now_ms() - seen > away_ms() && since.peek().is_none() {
                        since.set(Some(seen));
                    }
                    SEEN.write().insert(tid.clone(), now_ms());
                    if tick.is_multiple_of(12) {
                        storage::set_json(SEEN_KEY, &*SEEN.peek());
                    }
                }
            }
        }
    });
    use_drop(|| storage::set_json(SEEN_KEY, &*SEEN.peek()));

    let Some(team) = STORE.read().teams.get(&tid).cloned() else {
        return rsx! { div { class: "p-6 text-center text-[12px] text-fg-faint", {t("Tim se priprema…")} } };
    };
    let selected = SELECTED.read().get(&tid).cloned().filter(|n| n == LEAD || team.worker(n).is_some());
    let (lines, changed) = match since() {
        Some(s) => digest(&team, s),
        None => (vec![], Default::default()),
    };
    let crumb = selected.as_ref().map(|n| team.node_name(n));
    let icon_btn = "w-6 h-6 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2";
    let t1 = tid.clone();
    let ls = lead_session.clone();
    let ls0 = lead_session.clone();
    let diagram = rsx! {
        div {
            class: if selected.is_some() && !full { "shrink-0 max-h-[42%] min-h-[130px] overflow-y-auto overflow-x-hidden border-b border-border" } else { "flex-1 min-h-0 overflow-y-auto overflow-x-hidden" },
            onresize: move |e| {
                if let Ok(s) = e.get_content_box_size() {
                    if (s.width - *width.peek()).abs() > 1.0 && s.width > 0.0 {
                        width.set(s.width);
                    }
                }
            },
            DiagramView { team: team.clone(), width: width(), changed: changed.into_iter().collect::<Vec<_>>(), lead_session: lead_session.clone() }
        }
    };
    let feed = rsx! {
        if feed_open() && (selected.is_none() || full) {
            Feed { team: team.clone() }
        }
    };
    rsx! {
        div { class: "flex-1 min-h-0 flex flex-col text-[12px]",
            // Full window: the window's own buttons sit at the top right.
            div { class: if full { "h-10 shrink-0 flex items-center gap-1 pl-3 pr-[150px] border-b border-border bg-bg-elev" } else { "h-8 shrink-0 flex items-center gap-1 px-2 border-b border-border bg-bg-elev" },
                Icon { svg: TEAM_ICON, size: 13, class: "text-fg-muted" }
                button {
                    class: "hover:text-fg text-fg-muted truncate",
                    onclick: move |_| {
                        select(&t1, None);
                        VIEWING.write().remove(&ls0);
                    },
                    {t("Voditelj")}
                }
                if let Some(c) = crumb.filter(|_| selected.as_deref() != Some(LEAD)) {
                    span { class: "text-fg-faint", "›" }
                    span { class: "truncate text-fg", "{c}" }
                }
                div { class: "flex-1" }
                button {
                    class: if feed_open() { "{icon_btn} text-accent" } else { icon_btn.to_string() },
                    title: t("Događaji"),
                    onclick: move |_| feed_open.toggle(),
                    Icon { svg: LIST, size: 13 }
                }
                button {
                    class: icon_btn,
                    title: if full { t("Vrati uz razgovor") } else { t("Proširi na cijeli prozor") },
                    onclick: move |_| *TEAM_FULL.write() = if full { None } else { Some(ls.clone()) },
                    Icon { svg: if full { MINIMIZE } else { MAXIMIZE }, size: 13 }
                }
            }
            if !lines.is_empty() {
                div { class: "shrink-0 flex items-start gap-2 px-3 py-2 border-b border-border bg-accent/10 fade-in",
                    div { class: "flex-1 min-w-0",
                        div { class: "text-[11px] text-fg-muted mb-0.5", {t("Što se promijenilo otkad nisi gledao")} }
                        for l in lines.iter() {
                            div { class: "truncate text-fg", "{l}" }
                        }
                    }
                    button { class: icon_btn, title: t("Makni"), onclick: move |_| since.set(None),
                        Icon { svg: icons::X, size: 12 }
                    }
                }
            }
            if full {
                div { class: "flex-1 min-h-0 flex",
                    div { class: "flex-1 min-w-0 flex flex-col", {diagram} {feed} }
                    if let Some(node) = selected.clone() {
                        div { class: "w-[400px] shrink-0 border-l border-border flex flex-col min-h-0",
                            TimelineView { team: team.clone(), node, full: true }
                        }
                    }
                }
            } else {
                {diagram}
                if let Some(node) = selected.clone() {
                    TimelineView { team: team.clone(), node, full: false }
                }
                {feed}
            }
            if team.workers.is_empty() && selected.is_none() {
                div { class: "shrink-0 px-3 py-2 text-[11.5px] text-fg-faint border-t border-border",
                    {t("Reci voditelju što treba napraviti; on pokreće radnike i ovdje vidiš njihovo stanje.")}
                }
            }
        }
    }
}

#[component]
fn DiagramView(team: Team, width: f64, changed: Vec<String>, lead_session: String) -> Element {
    // (node, mouse x, mouse y, node x, node y, moved)
    let mut drag = use_signal(|| None::<(String, f64, f64, f64, f64, bool)>);
    let mut live = use_signal(|| None::<(String, (f64, f64))>);
    let tid = team.id.clone();
    use_hook({
        let tid = tid.clone();
        move || {
            if !POS.peek().contains_key(&tid) {
                let saved: BTreeMap<String, (f64, f64)> = storage::get_json(&pos_key(&tid)).unwrap_or_default();
                POS.write().insert(tid, saved);
            }
        }
    });
    let mut moved = POS.read().get(&tid).cloned().unwrap_or_default();
    if let Some((n, p)) = live() {
        moved.insert(n, p);
    }
    let d = layout(&team, width, &moved);
    let flash = FLASH.read().iter().filter(|f| f.0 == tid).map(|f| (f.1.clone(), f.2.clone())).collect::<Vec<_>>();
    let selected = SELECTED.read().get(&tid).cloned();
    let finish = {
        let (tid, lead) = (tid.clone(), lead_session.clone());
        move |click: bool| {
            let Some((node, .., was_moved)) = drag.take() else { return };
            if was_moved {
                if let Some((_, p)) = live.take() {
                    let mut all = POS.write();
                    let m = all.entry(tid.clone()).or_default();
                    m.insert(node, p);
                    storage::set_json(&pos_key(&tid), &*m);
                }
            } else if click {
                let cur = SELECTED.peek().get(&tid).cloned();
                let again = cur.as_deref() == Some(node.as_str());
                select(&tid, if again { None } else { Some(&node) });
                // Beside the conversation the click also puts that agent's chat on the left;
                // a second click goes back to the lead's.
                if TEAM_FULL.peek().is_none() {
                    view_node(&tid, &lead, if again { LEAD } else { &node });
                }
            }
        }
    };
    let mut f1 = finish.clone();
    let mut f2 = finish;
    let lead_meta = STORE.read().sessions.get(&lead_session).map(|s| s.meta.clone());
    let lead_cost = lead_meta.as_ref().and_then(|m| m.cost_usd);
    let total = team.workers.iter().filter_map(worker_cost).sum::<f64>() + lead_cost.unwrap_or(0.0);
    let (done, all) = team.done_count();
    let now = now_ms();
    let has_moved = POS.read().get(&tid).is_some_and(|m| !m.is_empty());
    let tid_reset = tid.clone();
    rsx! {
        div {
            class: "relative select-none",
            style: "height: {d.height}px; width: 100%;",
            onmousemove: move |e| {
                let Some((node, mx, my, nx, ny, m)) = drag() else { return };
                let p = e.client_coordinates();
                let (dx, dy) = (p.x - mx, p.y - my);
                if !m && dx.abs() + dy.abs() < 4.0 {
                    return;
                }
                drag.set(Some((node.clone(), mx, my, nx, ny, true)));
                live.set(Some((node, (nx + dx, ny + dy))));
            },
            onmouseup: move |_| f1(true),
            onmouseleave: move |_| f2(false),
            svg { class: "absolute inset-0 pointer-events-none", width: "{d.width}", height: "{d.height}",
                for e in edges(&team) {
                    if let Some(path) = edge_path(&d, &e) {
                        {
                            let fwd = flash.iter().any(|(a, b)| *a == e.from && *b == e.to);
                            let back = flash.iter().any(|(a, b)| *a == e.to && *b == e.from);
                            let cls = if fwd { "team-edge team-flash" } else if back { "team-edge team-flash team-flash-back" } else if e.dependency { "team-edge team-dep" } else { "team-edge" };
                            let label = e.dependency.then(|| {
                                let (a, b) = (d.get(&e.from).unwrap(), d.get(&e.to).unwrap());
                                ((a.x + a.w / 2.0 + b.x + b.w / 2.0) / 2.0 + 4.0, (a.y + NODE_H + b.y) / 2.0)
                            });
                            rsx! {
                                path { key: "{e.from}-{e.to}", d: "{path}", class: cls, fill: "none" }
                                if let Some((x, y)) = label {
                                    text { x: "{x}", y: "{y}", class: "team-edge-label", {t("ovisi")} }
                                }
                            }
                        }
                    }
                }
            }
            for n in d.nodes.iter() {
                {
                    let id = n.id.clone();
                    let is_sel = selected.as_deref() == Some(id.as_str());
                    let hl = changed.contains(&id);
                    let ring = if is_sel { "ring-2 ring-accent" } else if hl { "ring-2 ring-warn" } else { "" };
                    let style = format!("left: {:.1}px; top: {:.1}px; width: {:.1}px; height: {NODE_H}px;", n.x, n.y, n.w);
                    let start = {
                        let (id, x, y) = (id.clone(), n.x, n.y);
                        move |e: MouseEvent| {
                            let p = e.client_coordinates();
                            drag.set(Some((id.clone(), p.x, p.y, x, y, false)));
                        }
                    };
                    if id == LEAD {
                        let running = lead_meta.as_ref().is_some_and(|m| m.running);
                        rsx! {
                            div { key: "{id}", "data-node": "{id}", class: "absolute rounded-lg border border-border-strong bg-bg-elev2 px-2 py-1.5 cursor-pointer shadow-sm {ring}", style, onmousedown: start,
                                div { class: "flex items-center gap-1.5 min-w-0",
                                    span { class: if running { "w-2 h-2 rounded-full shrink-0 bg-ok pulse" } else { "w-2 h-2 rounded-full shrink-0 bg-fg-faint" } }
                                    span { class: "truncate font-medium text-fg", "{team.name}" }
                                    div { class: "flex-1" }
                                    StopAll { team: team.id.clone() }
                                }
                                div { class: "mt-1 flex items-center gap-2 text-[11px] text-fg-muted",
                                    span { {tv("{done}/{all} gotovo", &[("done", &done), ("all", &all)])} }
                                    span { title: t("Ukupni trošak tima (voditelj i radnici)"), "{money(total)}" }
                                    if has_moved {
                                        button {
                                            class: "ml-auto text-fg-faint hover:text-fg",
                                            title: t("Vrati automatski raspored"),
                                            onmousedown: move |e| e.stop_propagation(),
                                            onclick: {
                                                let tid = tid_reset.clone();
                                                move |_| {
                                                    POS.write().insert(tid.clone(), BTreeMap::new());
                                                    storage::set_json(&pos_key(&tid), &BTreeMap::<String, (f64, f64)>::new());
                                                }
                                            },
                                            {t("raspored")}
                                        }
                                    }
                                }
                            }
                        }
                    } else if let Some(w) = team.worker(&id) {
                        let (waits, last) = {
                            let st = STORE.read();
                            (st.sessions.get(&w.session_id).is_some_and(|s| s.waiting()), w.history.last().map(|h| now - h.at))
                        };
                        let tn = tone(w.status.state, waits, last);
                        let cost = worker_cost(w);
                        let pct = w.status.progress.filter(|_| w.status.state != WorkState::Done);
                        let step = if waits && w.status.state == WorkState::Running { format!("{} · {}", t("čeka odobrenje"), w.status.step) } else { w.status.step.clone() };
                        let decision = w.status.decision.clone().filter(|_| w.status.state == WorkState::NeedsDecision);
                        let (team_id, wid) = (team.id.clone(), w.id.clone());
                        rsx! {
                            div { key: "{id}", "data-node": "{id}", class: "absolute rounded-lg border border-border bg-bg-elev px-2 py-1.5 cursor-pointer {ring}", style, onmousedown: start,
                                title: "{w.name}: {w.status.step}",
                                div { class: "flex items-center gap-1.5 min-w-0",
                                    if tn == Tone::Done {
                                        Icon { svg: icons::CHECK, size: 12, class: "text-ok shrink-0" }
                                    } else {
                                        span { class: "w-2 h-2 rounded-full shrink-0 {tn.dot()}" }
                                    }
                                    span { class: "truncate font-medium text-fg", "{w.name}" }
                                    div { class: "flex-1" }
                                    if let Some(p) = pct {
                                        span { class: "shrink-0 text-[11px] text-fg-muted", "{p}%" }
                                    }
                                    if let Some(c) = cost {
                                        span { class: "shrink-0 text-[11px] text-fg-faint", "{money(c)}" }
                                    }
                                }
                                div { class: "mt-1 truncate text-[11px] text-fg-muted", "{step}" }
                                if let Some(dc) = decision {
                                    div { class: "absolute left-0 right-0 top-full mt-0.5 flex gap-1 z-10",
                                        for (i, o) in dc.options.iter().enumerate() {
                                            button {
                                                key: "{i}",
                                                class: "min-w-0 flex-1 truncate h-6 px-1.5 rounded-md bg-danger/15 border border-danger/40 text-[11px] text-fg hover:bg-danger/25",
                                                title: "{dc.question} → {o}",
                                                onmousedown: move |e| e.stop_propagation(),
                                                onclick: {
                                                    let (team_id, wid) = (team_id.clone(), wid.clone());
                                                    move |e: MouseEvent| {
                                                        e.stop_propagation();
                                                        answer_decision(&team_id, &wid, i);
                                                    }
                                                },
                                                "{o}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        rsx! {}
                    }
                }
            }
        }
    }
}

/// The red "Zaustavi sve": a second click within a few seconds stops the whole tree.
#[component]
fn StopAll(team: String) -> Element {
    let mut armed = use_signal(|| false);
    rsx! {
        button {
            class: if armed() { "shrink-0 h-5 px-1.5 rounded bg-danger text-white text-[10.5px]" } else { "shrink-0 h-5 px-1.5 rounded border border-danger/60 text-danger text-[10.5px] hover:bg-danger/15" },
            title: t("Prekini voditelja i zaustavi i zatvori sve radnike"),
            onmousedown: move |e| e.stop_propagation(),
            onclick: move |e| {
                e.stop_propagation();
                if !armed() {
                    armed.set(true);
                    spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        armed.set(false);
                    });
                    return;
                }
                armed.set(false);
                let team = team.clone();
                spawn(async move {
                    if let Err(e) = agent().stop_team(&team).await {
                        tracing::warn!("stop all: {e:#}");
                    }
                });
            },
            {if armed() { t("Sigurno?") } else { t("Zaustavi sve") }}
        }
    }
}

/// One agent's timeline: its steps with times, condensed tool activity, the open decision.
#[component]
fn TimelineView(team: Team, node: String, full: bool) -> Element {
    let lead = node == LEAD;
    let worker = team.worker(&node).cloned();
    let session = if lead { team.lead_session.clone() } else { worker.as_ref().map(|w| w.session_id.clone()).unwrap_or_default() };
    let calls = STORE.read().sessions.get(&session).map(|s| tool_calls(&s.items)).unwrap_or_default();
    let lines: Vec<Line> = match &worker {
        Some(w) => worker_timeline(w, &calls),
        None => lead_timeline(&team, &calls),
    };
    let decision = worker.as_ref().and_then(|w| w.status.decision.clone().filter(|_| w.status.state == WorkState::NeedsDecision));
    let task = worker.as_ref().and_then(|w| team.task_of(&w.id).cloned());
    let (tid, nid, tid2) = (team.id.clone(), node.clone(), team.id.clone());
    let lead_sid = team.lead_session.clone();
    let open = move |_| {
        let (tid, nid, lead) = (tid.clone(), nid.clone(), lead_sid.clone());
        if full {
            *TEAM_FULL.write() = None;
        }
        STORE.write().show_session(&lead);
        view_node(&tid, &lead, &nid);
    };
    rsx! {
        div { class: "flex-1 min-h-0 flex flex-col",
            div { class: "shrink-0 px-3 pt-2 pb-1.5 border-b border-border",
                if let (Some(w), Some(task)) = (&worker, &task) {
                    div { class: "flex items-center gap-2",
                        span { class: "font-medium text-fg truncate", "{w.name}" }
                        span { class: "text-[11px] text-fg-faint shrink-0", "{task.id} · {w.status.state.label()}" }
                    }
                    div { class: "text-[11.5px] text-fg-muted truncate", title: "{task.title}", "{task.title}" }
                    if let Some(o) = w.status.outcome.as_ref().filter(|_| w.status.state.finished()) {
                        div { class: "mt-1 text-[11.5px] text-fg", "{t(\"Ishod\")}: {o}" }
                    }
                    if !w.status.risks.is_empty() {
                        div { class: "text-[11.5px] text-warn", "{t(\"Rizici\")}: {w.status.risks.join(\"; \")}" }
                    }
                    if let Some(u) = &w.status.untested {
                        div { class: "text-[11.5px] text-fg-muted", "{t(\"Netestirano\")}: {u}" }
                    }
                } else {
                    div { class: "font-medium text-fg", "{team.name}" }
                    div { class: "text-[11.5px] text-fg-muted", {t("Koga je voditelj pokrenuo, zaustavio i što im je rekao")} }
                }
            }
            if let Some(dc) = decision {
                div { class: "shrink-0 px-3 py-2 border-b border-border bg-danger/10",
                    div { class: "text-[12px] text-fg mb-1.5", "{dc.question}" }
                    div { class: "flex flex-wrap gap-1",
                        for (i, o) in dc.options.iter().enumerate() {
                            button {
                                key: "{i}",
                                class: "h-7 px-2 rounded-md bg-bg border border-danger/40 text-[12px] hover:bg-danger/20",
                                onclick: {
                                    let (tid, wid) = (tid2.clone(), node.clone());
                                    move |_| answer_decision(&tid, &wid, i)
                                },
                                kbd { class: "font-mono text-[10px] text-fg-faint mr-1", "{i + 1}" }
                                "{o}"
                            }
                        }
                    }
                }
            }
            div { class: "flex-1 min-h-0 overflow-y-auto px-3 py-1.5 font-mono text-[11.5px] leading-relaxed",
                if lines.is_empty() {
                    div { class: "py-3 text-fg-faint font-sans", {t("Još nema koraka.")} }
                }
                for (i, l) in lines.iter().enumerate() {
                    div { key: "{i}", class: if l.tools { "flex gap-2 text-fg-faint" } else { "flex gap-2 text-fg" },
                        span { class: "w-10 shrink-0 text-fg-faint", {l.at.map(clock).unwrap_or_default()} }
                        if l.tools {
                            span { class: "w-1.5 shrink-0" }
                        } else {
                            span { class: "w-1.5 h-1.5 mt-1.5 rounded-full shrink-0 {dot_class(l.state)}" }
                        }
                        span { class: "min-w-0 break-words", "{l.text}" }
                    }
                }
            }
            // Beside the conversation the chat on the left already is this agent's.
            if full {
            div { class: "shrink-0 px-3 py-1.5 border-t border-border flex items-center gap-2",
                button { class: "h-7 px-2.5 rounded-md border border-border text-[12px] text-fg-muted hover:text-fg hover:bg-bg-elev2 flex items-center gap-1.5", onclick: open,
                    Icon { svg: icons::MESSAGE_SQUARE, size: 12 }
                    {t("Otvori razgovor")}
                }
            }
            }
        }
    }
}

/// One line per event, newest first.
#[component]
fn Feed(team: Team) -> Element {
    let rows: Vec<_> = team.feed.iter().rev().take(80).cloned().collect();
    rsx! {
        div { class: "shrink-0 max-h-[30%] min-h-[60px] overflow-y-auto border-t border-border px-3 py-1 text-[11px] leading-relaxed",
            if rows.is_empty() {
                div { class: "py-1 text-fg-faint", {t("Još nema događaja.")} }
            }
            for (i, f) in rows.iter().enumerate() {
                div { key: "{i}", class: "flex gap-1.5 min-w-0 text-fg-muted",
                    span { class: "shrink-0 font-mono text-fg-faint", {clock(f.at)} }
                    span { class: "shrink-0 text-fg-faint", "·" }
                    span { class: "shrink-0 text-fg", {team.node_name(&f.node)} }
                    span { class: "shrink-0 text-fg-faint", "·" }
                    span { class: "truncate", title: "{f.text}", "{f.text}" }
                }
            }
        }
    }
}
