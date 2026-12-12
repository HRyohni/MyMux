//! "Voditelj" mode on the agent side: the team trees, the lead's tools (worker_spawn, worker_stop,
//! worker_message, task_list), the workers' report_status, and decisions only the human answers.

use super::{now_ms, AgentManager, Inner, Out, State};
use crate::mcp::{self, text, ToolDef, ToolResult};
use anyhow::{anyhow, bail};
use mymux_core::team::{parse_report, FeedKind, Team, TeamChange, TeamRole, WorkState, LEAD};
use mymux_core::types::CreateSessionOptions;
use mymux_core::{t, tv, AgentEvent};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::oneshot;

pub(super) const DEFAULT_MAX_WORKERS: usize = 5;

/// A `report_status` call waiting for the human's choice; dropping it ends the wait unanswered.
pub(super) struct PendingDecision {
    pub team: String,
    pub worker: String,
    pub tx: oneshot::Sender<String>,
}

pub(super) fn emit(st: &State, team: &str, change: TeamChange, out: &mut Out) {
    if let Some(tm) = st.teams.get(team) {
        out.push(AgentEvent::Team { team: Box::new(tm.clone()), change });
    }
}

fn safety() -> String {
    t("Nikad ne zaustavljaj procese po imenu (Stop-Process -Name, Get-Process … | Stop-Process, taskkill /IM, pkill, killall), a posebno ne mymux.exe: u njemu rade ovaj razgovor i tvoj tim. Zaustavljaj samo procese koje si sam pokrenuo, po njihovom PID-u.")
}

/// What the role adds to the system prompt.
pub(super) fn prompt_for(st: &State, role: &TeamRole, max: usize) -> String {
    let Some(tm) = st.teams.get(&role.team) else { return safety() };
    match &role.worker {
        None => format!(
            "{}\n\n{}",
            tv("Ti si voditelj tima u mymuxu. Korisnik razgovara samo s tobom, a posao dijeliš radnicima (zasebni razgovori s Claudeom): mcp__mymux__worker_spawn pokreće radnika sa zadatkom, worker_message mu šalje poruku, worker_stop ga zaustavlja, task_list pokazuje stablo zadataka i stanja. Najviše {n} radnika istovremeno. Radnik ne vidi ovaj razgovor, pa zadatak napiši samostalno razumljivo; depends_on koristi kad zadatak treba rezultat drugog (pokreće se tek kad oni završe). Radnici javljaju stanje sami; kad netko završi ili padne, stiže ti poruka [mymux · radnik …] pa nastavi bez korisnika. Odobrenja i pitanja radnika idu korisniku: ti na njih ne odgovaraš i ne zaobilaziš ih.", &[("n", &max)]),
            safety()
        ),
        Some(wid) => {
            let name = tm.worker(wid).map(|w| w.name.clone()).unwrap_or_default();
            format!(
                "{}\n\n{}",
                tv("Ti si radnik \"{name}\" ({id}) u timu; zadatak ti daje voditelj. Stanje javljaš isključivo alatom mcp__mymux__report_status, ne prozom: na početku (running), kod svakog bitnog koraka, kad zapneš (blocked), kad trebaš odluku korisnika (needs_decision s pitanjem i 2 do 4 opcije; poziv čeka odgovor korisnika) i na kraju (done s outcome, risks, untested; ili error). step je jedan kratak redak.", &[("name", &name), ("id", wid)]),
                safety()
            )
        }
    }
}

pub(super) fn lead_defs() -> Vec<ToolDef> {
    let modes = json!({ "type": "string", "enum": ["default", "acceptEdits", "plan", "bypassPermissions", "dontAsk", "auto"] });
    vec![
        ToolDef {
            name: "worker_spawn",
            description: t("Pokreni radnika: novi razgovor u grupi voditelja s jednim zadatkom. Vraća id radnika. Radna mapa, način odobravanja i model nasljeđuju se od voditelja ako ih ne navedeš. depends_on: id-evi zadataka ili radnika koji moraju završiti prije."),
            input_schema: mcp::object(&[
                ("name", json!({ "type": "string", "minLength": 1, "maxLength": 40, "description": t("Kratko ime radnika, npr. Store") }), true),
                ("task", json!({ "type": "string", "minLength": 1, "maxLength": 120, "description": t("Naslov zadatka u jednom retku") }), true),
                ("prompt", json!({ "type": "string", "minLength": 1, "description": t("Puni zadatak za radnika") }), true),
                ("cwd", json!({ "type": "string" }), false),
                ("model", json!({ "type": "string" }), false),
                ("permission_mode", modes, false),
                ("depends_on", json!({ "type": "array", "items": { "type": "string" }, "maxItems": 10 }), false),
            ]),
        },
        ToolDef { name: "worker_stop", description: t("Zaustavi radnika i zatvori njegov razgovor."), input_schema: mcp::object(&[("id", json!({ "type": "string", "minLength": 1 }), true)]) },
        ToolDef {
            name: "worker_message",
            description: t("Pošalji radniku poruku (dodatna uputa, odgovor, novi posao). Ako radi, poruka čeka u njegovom redu."),
            input_schema: mcp::object(&[("id", json!({ "type": "string", "minLength": 1 }), true), ("text", json!({ "type": "string", "minLength": 1 }), true)]),
        },
        ToolDef { name: "task_list", description: t("Stablo zadataka tima: radnici, ovisnosti, stanja, trenutni koraci i ishodi."), input_schema: mcp::object(&[]) },
    ]
}

pub(super) fn worker_defs() -> Vec<ToolDef> {
    let list = |max: u64, what: String| json!({ "type": "array", "items": { "type": "string", "minLength": 1 }, "maxItems": max, "description": what });
    vec![ToolDef {
        name: "report_status",
        description: t("Javi voditelju i korisniku stanje svog zadatka. Zovi na početku, kod svakog bitnog koraka, kad zapneš i na kraju. needs_decision čeka da korisnik odabere opciju i vraća izbor; done i error idu voditelju."),
        input_schema: mcp::object(&[
            ("state", json!({ "type": "string", "enum": WorkState::REPORTED }), true),
            ("step", json!({ "type": "string", "minLength": 1, "maxLength": mymux_core::team::MAX_STEP, "description": t("Što radiš sada, jedan kratak redak") }), true),
            ("progress", json!({ "type": "integer", "minimum": 0, "maximum": 100 }), false),
            (
                "decision",
                json!({
                    "type": "object",
                    "description": t("Samo uz needs_decision: pitanje za korisnika i 2 do 4 opcije"),
                    "properties": {
                        "question": { "type": "string", "minLength": 1 },
                        "options": { "type": "array", "items": { "type": "string", "minLength": 1 }, "minItems": 2, "maxItems": 4 },
                    },
                    "required": ["question", "options"],
                    "additionalProperties": false,
                }),
                false,
            ),
            ("outcome", json!({ "type": "string", "description": t("Uz done: ishod u jednom retku") }), false),
            ("risks", list(3, t("Najviše 3 rizika")), false),
            ("untested", json!({ "type": "string", "description": t("Što nije provjereno") }), false),
            ("details", json!({ "type": "string" }), false),
        ]),
    }]
}

/// A new conversation got a team role: a lead role of an unknown team starts the team.
pub(super) fn bind(st: &mut State, session_id: &str, title: &str, role: &TeamRole) {
    match &role.worker {
        None => {
            let tm = st.teams.entry(role.team.clone()).or_insert_with(|| Team::new(&role.team, title, session_id));
            tm.lead_session = session_id.to_string();
        }
        Some(w) => {
            if let Some(w) = st.teams.get_mut(&role.team).and_then(|tm| tm.worker_mut(w)) {
                w.session_id = session_id.to_string();
            }
        }
    }
}

/// A conversation was closed: a worker that was still busy counts as stopped; its decision is dropped.
pub(super) fn on_closed(st: &mut State, role: &TeamRole, out: &mut Out) {
    let Some(wid) = &role.worker else { return };
    st.decisions.retain(|_, d| !(d.team == role.team && &d.worker == wid));
    let Some(tm) = st.teams.get_mut(&role.team) else { return };
    let Some(w) = tm.worker(wid) else { return };
    if w.status.state.finished() {
        return;
    }
    let name = w.name.clone();
    tm.set_state(wid, WorkState::Stopped, &t("razgovor zatvoren"), now_ms());
    tm.log(wid, FeedKind::Stopped, tv("{name} zatvoren", &[("name", &name)]), Some(WorkState::Stopped), now_ms());
    emit(st, &role.team, TeamChange::Updated, out);
}

/// Keeps the tree's transcript ids and costs in step with the conversations.
pub(super) fn sync(st: &mut State, session_id: &str, out: &mut Out) {
    let Some(s) = st.sessions.get(session_id) else { return };
    let Some(role) = s.meta.team.clone() else { return };
    let (sdk, cost) = (s.meta.sdk_session_id.clone(), s.meta.cost_usd);
    let Some(tm) = st.teams.get_mut(&role.team) else { return };
    let changed = match &role.worker {
        None => {
            let c = tm.lead_sdk != sdk;
            tm.lead_sdk = sdk;
            c
        }
        Some(wid) => {
            let Some(w) = tm.worker_mut(wid) else { return };
            let c = w.sdk_session_id != sdk || (cost.is_some() && w.cost_usd != cost);
            w.sdk_session_id = sdk;
            if cost.is_some() {
                w.cost_usd = cost;
            }
            c
        }
    };
    if changed {
        emit(st, &role.team, TeamChange::Updated, out);
    }
}

fn arg<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args[k].as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// Sends a waiting worker its task once its dependencies are done.
fn start(inner: &Arc<Inner>, team: &str, wid: &str) -> anyhow::Result<()> {
    let sent = inner.with(|st, out| {
        let tm = st.teams.get_mut(team)?;
        let prompt = tm.worker_mut(wid)?.pending_prompt.take()?;
        let full = format!("{prompt}{}", tm.dependency_outcomes(wid));
        tm.set_state(wid, WorkState::Running, &t("započinje"), now_ms());
        let sid = tm.worker(wid)?.session_id.clone();
        emit(st, team, TeamChange::Message { from: LEAD.into(), to: wid.into() }, out);
        Some((sid, full))
    });
    if let Some((sid, text)) = sent {
        AgentManager { inner: inner.clone() }.send(&sid, &text, vec![], false)?;
    }
    Ok(())
}

fn start_ready(inner: &Arc<Inner>, team: &str) {
    let ready = inner.with(|st, _| st.teams.get(team).map(Team::ready).unwrap_or_default());
    for w in ready {
        if let Err(e) = start(inner, team, &w) {
            tracing::warn!("worker {w} not started: {e:#}");
        }
    }
}

/// The tools of a team member; None when `name` is not one of them.
pub(super) async fn call(inner: &Arc<Inner>, me: &str, role: &TeamRole, name: &str, args: &Value) -> Option<ToolResult> {
    let lead = role.is_lead();
    Some(match name {
        "worker_spawn" if lead => spawn(inner, me, &role.team, args),
        "worker_stop" if lead => stop(inner, &role.team, args["id"].as_str().unwrap_or_default(), &t("zaustavio voditelj")),
        "worker_message" if lead => message(inner, &role.team, args),
        "task_list" if lead => Ok(text(inner.with(|st, _| st.teams.get(&role.team).map(Team::list_text).unwrap_or_default()))),
        "report_status" if !lead => report(inner, role, args).await,
        _ => return None,
    })
}

fn spawn(inner: &Arc<Inner>, me: &str, team: &str, args: &Value) -> ToolResult {
    let max = inner.max_workers.load(std::sync::atomic::Ordering::Relaxed);
    let name = arg(args, "name").unwrap_or("?").to_string();
    let title = arg(args, "task").unwrap_or(&name).to_string();
    // Everything checked and the worker reserved under one lock, so two calls can't both pass the limit.
    let (wid, tid, opts) = inner.with(|st, _| {
        let lead = st.sessions.get(me).ok_or_else(|| anyhow!(t("Voditelj nije otvoren")))?;
        let (meta, want) = (lead.meta.clone(), (lead.want.model.clone(), lead.want.effort, lead.want.fast_mode, lead.want.mcp_servers.clone()));
        let tm = st.teams.get_mut(team).ok_or_else(|| anyhow!(t("Tim nije pronađen")))?;
        if tm.active_count() >= max {
            bail!("{}", tv("Već radi {n} radnika, a najviše je {max}. Pričekaj da neki završi ili ga zaustavi (worker_stop).", &[("n", &tm.active_count()), ("max", &max)]));
        }
        let mut deps = vec![];
        for r in args["depends_on"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let w = tm.resolve(r).ok_or_else(|| anyhow!(tv("Nepoznat zadatak ili radnik: {id}", &[("id", &r)])))?;
            deps.push(tm.task_of(&w).map(|t| t.id.clone()).unwrap_or_default());
        }
        let cwd = arg(args, "cwd").map(String::from).unwrap_or(meta.cwd.clone());
        let model = arg(args, "model").map(String::from).or(want.0);
        let mode = arg(args, "permission_mode").map(String::from).unwrap_or(meta.permission_mode.clone());
        let (wid, tid) = tm.add_worker(&name, &title, "", &cwd, model.clone(), &mode, deps, now_ms());
        let opts = CreateSessionOptions {
            cwd,
            permission_mode: Some(mode),
            model,
            effort: want.1,
            title: Some(name.clone()),
            mcp_servers: want.3,
            lazy: true,
            thinking_off: meta.thinking_off,
            fast_mode: want.2,
            team: Some(TeamRole { team: team.into(), worker: Some(wid.clone()) }),
            ..Default::default()
        };
        Ok((wid, tid, opts))
    })?;
    let mgr = AgentManager { inner: inner.clone() };
    let meta = match mgr.create_session(opts) {
        Ok(m) => m,
        Err(e) => {
            inner.with(|st, out| {
                if let Some(tm) = st.teams.get_mut(team) {
                    tm.set_state(&wid, WorkState::Error, &e.to_string(), now_ms());
                }
                emit(st, team, TeamChange::Updated, out);
            });
            return Err(e);
        }
    };
    let ready = inner.with(|st, out| {
        let tm = st.teams.get_mut(team)?;
        let lead_name = tm.name.clone();
        let header = tv("[Zadatak od voditelja \"{lead}\" · {task}: {title}]", &[("lead", &lead_name), ("task", &tid), ("title", &title)]);
        tm.worker_mut(&wid)?.pending_prompt = Some(format!("{header}\n\n{}", args["prompt"].as_str().unwrap_or_default()));
        let ready = tm.deps_done(&wid);
        emit(st, team, TeamChange::WorkerSpawned { worker: wid.clone(), meta: Box::new(meta.clone()) }, out);
        emit(st, team, TeamChange::TaskCreated { task: tid.clone() }, out);
        Some(ready)
    });
    if ready == Some(true) {
        start(inner, team, &wid)?;
        Ok(text(tv("Radnik {id} ({name}) pokrenut sa zadatkom {task}.", &[("id", &wid), ("name", &name), ("task", &tid)])))
    } else {
        Ok(text(tv("Radnik {id} ({name}) stvoren; zadatak {task} počinje kad završe zadaci o kojima ovisi.", &[("id", &wid), ("name", &name), ("task", &tid)])))
    }
}

/// Stops a worker: its decision is dropped, its conversation closed; the node stays in the tree.
pub(super) fn stop(inner: &Arc<Inner>, team: &str, r: &str, why: &str) -> ToolResult {
    let sid = inner.with(|st, out| {
        let tm = st.teams.get_mut(team).ok_or_else(|| anyhow!(t("Tim nije pronađen")))?;
        let wid = tm.resolve(r).ok_or_else(|| anyhow!(tv("Nepoznat zadatak ili radnik: {id}", &[("id", &r)])))?;
        let w = tm.worker(&wid).unwrap();
        let (name, sid, was) = (w.name.clone(), w.session_id.clone(), w.status.state);
        if !was.finished() {
            tm.set_state(&wid, WorkState::Stopped, why, now_ms());
            tm.worker_mut(&wid).unwrap().pending_prompt = None;
            tm.log(LEAD, FeedKind::Stopped, format!("{name}: {why}"), Some(WorkState::Stopped), now_ms());
        }
        st.decisions.retain(|_, d| !(d.team == team && d.worker == wid));
        emit(st, team, TeamChange::WorkerStopped { worker: wid.clone() }, out);
        Ok::<_, anyhow::Error>((sid, name))
    })?;
    AgentManager { inner: inner.clone() }.close_session(&sid.0);
    Ok(text(tv("Radnik {name} zaustavljen.", &[("name", &sid.1)])))
}

fn message(inner: &Arc<Inner>, team: &str, args: &Value) -> ToolResult {
    let r = args["id"].as_str().unwrap_or_default();
    let body = args["text"].as_str().unwrap_or_default();
    let (sid, name) = inner.with(|st, out| {
        let tm = st.teams.get_mut(team).ok_or_else(|| anyhow!(t("Tim nije pronađen")))?;
        let wid = tm.resolve(r).ok_or_else(|| anyhow!(tv("Nepoznat zadatak ili radnik: {id}", &[("id", &r)])))?;
        let w = tm.worker(&wid).unwrap();
        let (sid, name, state) = (w.session_id.clone(), w.name.clone(), w.status.state);
        match state {
            WorkState::Stopped => bail!("{}", tv("Radnik {name} je zaustavljen.", &[("name", &name)])),
            WorkState::Waiting => bail!("{}", tv("Radnik {name} još čeka zadatke o kojima ovisi.", &[("name", &name)])),
            WorkState::Done | WorkState::Error => tm.set_state(&wid, WorkState::Running, &t("nova poruka od voditelja"), now_ms()),
            _ => {}
        }
        tm.log(LEAD, FeedKind::Message, format!("→ {name}: {}", body.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect::<String>()), None, now_ms());
        emit(st, team, TeamChange::Message { from: LEAD.into(), to: wid }, out);
        Ok::<_, anyhow::Error>((sid, name))
    })?;
    AgentManager { inner: inner.clone() }.send(&sid, &format!("{}\n\n{body}", t("[Poruka od voditelja]")), vec![], false)?;
    Ok(text(tv("Poslano radniku {name}.", &[("name", &name)])))
}

async fn report(inner: &Arc<Inner>, role: &TeamRole, args: &Value) -> ToolResult {
    let team = role.team.as_str();
    let wid = role.worker.clone().unwrap_or_default();
    let decision_id = uuid::Uuid::new_v4().to_string();
    let mut status = parse_report(args, &decision_id).map_err(|e| anyhow!(e))?;
    let (tx, rx) = oneshot::channel();
    let waits = status.decision.is_some();
    if let Some(d) = &mut status.decision {
        d.live = true;
    }
    let state = status.state;
    let forward = inner.with(|st, out| {
        let tm = st.teams.get_mut(team).ok_or_else(|| anyhow!(t("Tim nije pronađen")))?;
        if tm.worker(&wid).is_none() {
            bail!("{}", t("Radnik nije pronađen"));
        }
        tm.apply_report(&wid, status, now_ms());
        let forward = if matches!(state, WorkState::Done | WorkState::Error) {
            let msg = tm.report_for_lead(&wid);
            let name = tm.node_name(&wid);
            tm.log(&wid, FeedKind::Reported, tv("{name} javlja voditelju: {state}", &[("name", &name), ("state", &state.label())]), Some(state), now_ms());
            msg.map(|m| (tm.lead_session.clone(), m))
        } else {
            None
        };
        if waits {
            st.decisions.insert(decision_id.clone(), PendingDecision { team: team.into(), worker: wid.clone(), tx });
        }
        emit(st, team, TeamChange::StatusReported { worker: wid.clone() }, out);
        if forward.is_some() {
            emit(st, team, TeamChange::Message { from: wid.clone(), to: LEAD.into() }, out);
        }
        Ok::<_, anyhow::Error>(forward.filter(|(lead, _)| st.sessions.contains_key(lead)))
    })?;
    if let Some((lead, msg)) = forward {
        AgentManager { inner: inner.clone() }.send(&lead, &msg, vec![], false)?;
        start_ready(inner, team);
    }
    if !waits {
        return Ok(text(t("Zabilježeno.")));
    }
    match rx.await {
        Ok(choice) => Ok(text(tv("Korisnik je odabrao: {choice}", &[("choice", &choice)]))),
        Err(_) => Ok(text(t("Odluka nije stigla (radnik zaustavljen ili zahtjev prekinut). Nastavi samo ako je izbor očit, inače javi blocked."))),
    }
}

impl AgentManager {
    /// The most workers a lead may have at once (not done, failed or stopped).
    pub fn set_max_workers(&self, n: usize) {
        self.inner.max_workers.store(n.max(1), std::sync::atomic::Ordering::Relaxed);
    }

    /// Puts back a saved tree before its conversations are reopened.
    pub fn restore_team(&self, team: Team) {
        self.inner.with(|st, out| {
            let id = team.id.clone();
            st.teams.entry(id.clone()).or_insert_with(|| team.restored());
            emit(st, &id, TeamChange::Updated, out);
        })
    }

    pub fn team(&self, id: &str) -> Option<Team> {
        self.inner.state.lock().unwrap().teams.get(id).cloned()
    }

    /// The human picked option `choice` of a worker's decision. A `report_status` call that waits gets
    /// it as its result; otherwise (after a restart) it goes to the worker as a message.
    pub fn answer_decision(&self, team: &str, worker: &str, choice: usize) -> anyhow::Result<()> {
        let (pick, live, sid, question) = self.inner.with(|st, out| {
            let tm = st.teams.get_mut(team).ok_or_else(|| anyhow!(t("Tim nije pronađen")))?;
            let w = tm.worker(worker).ok_or_else(|| anyhow!(t("Radnik nije pronađen")))?;
            let d = w.status.decision.clone().ok_or_else(|| anyhow!(t("Radnik ne čeka odluku")))?;
            let pick = d.options.get(choice).cloned().ok_or_else(|| anyhow!(t("Nema te opcije")))?;
            let (sid, name) = (w.session_id.clone(), w.name.clone());
            tm.set_state(worker, WorkState::Running, &tv("odluka: {choice}", &[("choice", &pick)]), now_ms());
            tm.log(worker, FeedKind::Answered, tv("{name}: odabrano „{choice}”", &[("name", &name), ("choice", &pick)]), Some(WorkState::Running), now_ms());
            let live = st.decisions.remove(&d.id).map(|p| p.tx);
            emit(st, team, TeamChange::DecisionAnswered { worker: worker.into(), choice: pick.clone() }, out);
            Ok::<_, anyhow::Error>((pick, live, sid, d.question))
        })?;
        match live.map(|tx| tx.send(pick.clone())) {
            Some(Ok(())) => Ok(()),
            _ => self.send(&sid, &tv("[Odluka korisnika] {question} → {choice}", &[("question", &question), ("choice", &pick)]), vec![], false),
        }
    }

    /// "Zaustavi sve": interrupts the lead and stops and closes every worker.
    pub async fn stop_team(&self, team: &str) -> anyhow::Result<()> {
        let (lead, workers) = self.inner.with(|st, _| {
            let tm = st.teams.get(team).ok_or_else(|| anyhow!(t("Tim nije pronađen")))?;
            Ok::<_, anyhow::Error>((tm.lead_session.clone(), tm.workers.iter().filter(|w| w.status.state != WorkState::Stopped).map(|w| w.id.clone()).collect::<Vec<_>>()))
        })?;
        if self.meta_of(&lead).is_some() {
            let _ = self.interrupt(&lead).await;
        }
        for w in workers {
            stop(&self.inner, team, &w, &t("Zaustavi sve"))?;
        }
        Ok(())
    }
}
