//! "Voditelj" (lead) mode: one lead conversation starts worker conversations, gives each a task and
//! follows the structured status they report. The agent owns the tree; the UI mirrors snapshots of it.

use crate::types::SessionMeta;
use crate::{t, tv};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Node id of the lead in edges, the feed and the diagram.
pub const LEAD: &str = "lead";
/// The longest `step` a report may carry.
pub const MAX_STEP: usize = 160;
const FEED_LIMIT: usize = 300;
const HISTORY_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    /// Created; its prompt waits for the tasks it depends on.
    #[default]
    Waiting,
    Running,
    Blocked,
    NeedsDecision,
    Done,
    Error,
    /// Stopped by the lead or the user.
    Stopped,
}

impl WorkState {
    /// The states a worker may report.
    pub const REPORTED: [&'static str; 5] = ["running", "blocked", "needs_decision", "done", "error"];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Blocked => "blocked",
            Self::NeedsDecision => "needs_decision",
            Self::Done => "done",
            Self::Error => "error",
            Self::Stopped => "stopped",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Waiting, Self::Running, Self::Blocked, Self::NeedsDecision, Self::Done, Self::Error, Self::Stopped].into_iter().find(|x| x.as_str() == s)
    }
    /// No more work will come without a new message.
    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Error | Self::Stopped)
    }
    /// Shown in the UI.
    pub fn label(self) -> String {
        match self {
            Self::Waiting => t("čeka"),
            Self::Running => t("radi"),
            Self::Blocked => t("zapeo"),
            Self::NeedsDecision => t("treba odluku"),
            Self::Done => t("gotovo"),
            Self::Error => t("greška"),
            Self::Stopped => t("zaustavljen"),
        }
    }
}

/// A choice a worker waits for; only the human answers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub id: String,
    pub question: String,
    pub options: Vec<String>,
    /// A `report_status` call is blocked on it; otherwise (after a restart) the answer goes as a message.
    #[serde(default)]
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerStatus {
    pub state: WorkState,
    /// One line: what the worker is doing now.
    pub step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    /// The result in one line, when done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub risks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untested: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

/// One report in a worker's history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEntry {
    /// Unix milliseconds.
    pub at: i64,
    pub state: WorkState,
    pub step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worker {
    /// `w1`, `w2`, … within the team.
    pub id: String,
    pub name: String,
    /// The conversation's current local id (changes when the app restores it).
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdk_session_id: Option<String>,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub permission_mode: String,
    pub status: WorkerStatus,
    #[serde(default)]
    pub history: Vec<StatusEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub created_at: i64,
    /// The task's prompt while it waits for its dependencies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    /// `t1`, `t2`, …
    pub id: String,
    pub title: String,
    /// Id of the worker doing it.
    pub worker: String,
    /// Task ids that must be done first.
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub state: WorkState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedKind {
    Spawned,
    Stopped,
    /// The lead sent a worker a message.
    Message,
    Status,
    Decision,
    Answered,
    /// A done or error report went to the lead.
    Reported,
}

/// One line of the event feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedEntry {
    pub at: i64,
    /// `lead` or a worker id.
    pub node: String,
    pub kind: FeedKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<WorkState>,
}

/// What a conversation is in a team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamRole {
    pub team: String,
    /// None for the lead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

impl TeamRole {
    pub fn lead(team: &str) -> Self {
        Self { team: team.into(), worker: None }
    }
    pub fn is_lead(&self) -> bool {
        self.worker.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    /// Stable id (storage key); the lead's session id when the team was made.
    pub id: String,
    pub name: String,
    pub lead_session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_sdk: Option<String>,
    #[serde(default)]
    pub workers: Vec<Worker>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub feed: Vec<FeedEntry>,
    #[serde(default)]
    pub next_id: u32,
}

/// What changed in a team (for the feed's animation and the UI's bookkeeping).
#[derive(Debug, Clone, PartialEq)]
pub enum TeamChange {
    /// The UI adds the conversation to the lead's group before its first event arrives.
    WorkerSpawned { worker: String, meta: Box<SessionMeta> },
    /// Its conversation was closed by the agent.
    WorkerStopped { worker: String },
    TaskCreated { task: String },
    TaskUpdated { task: String },
    StatusReported { worker: String },
    DecisionAnswered { worker: String, choice: String },
    /// A message went along an edge (lead → worker or worker → lead).
    Message { from: String, to: String },
    /// Anything else (cost, session ids, a restore).
    Updated,
}

impl Team {
    pub fn new(id: &str, name: &str, lead_session: &str) -> Self {
        Self { id: id.into(), name: name.into(), lead_session: lead_session.into(), ..Default::default() }
    }

    pub fn worker(&self, id: &str) -> Option<&Worker> {
        self.workers.iter().find(|w| w.id == id)
    }
    pub fn worker_mut(&mut self, id: &str) -> Option<&mut Worker> {
        self.workers.iter_mut().find(|w| w.id == id)
    }
    pub fn worker_by_session(&self, session_id: &str) -> Option<&Worker> {
        self.workers.iter().find(|w| w.session_id == session_id)
    }
    pub fn task_of(&self, worker: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.worker == worker)
    }

    /// Workers that still count against the limit (not done, failed or stopped).
    pub fn active_count(&self) -> usize {
        self.workers.iter().filter(|w| !w.status.state.finished()).count()
    }

    /// A worker by its id, its task's id or its name (any case).
    pub fn resolve(&self, r: &str) -> Option<String> {
        let r = r.trim();
        self.workers
            .iter()
            .find(|w| w.id == r)
            .or_else(|| self.tasks.iter().find(|t| t.id == r).and_then(|t| self.worker(&t.worker)))
            .or_else(|| self.workers.iter().find(|w| w.name.eq_ignore_ascii_case(r)))
            .map(|w| w.id.clone())
    }

    /// Adds a worker and its task; returns (worker id, task id).
    #[allow(clippy::too_many_arguments)]
    pub fn add_worker(&mut self, name: &str, title: &str, session_id: &str, cwd: &str, model: Option<String>, permission_mode: &str, depends_on: Vec<String>, now: i64) -> (String, String) {
        self.next_id += 1;
        let (wid, tid) = (format!("w{}", self.next_id), format!("t{}", self.next_id));
        self.workers.push(Worker {
            id: wid.clone(),
            name: name.into(),
            session_id: session_id.into(),
            sdk_session_id: None,
            cwd: cwd.into(),
            model,
            permission_mode: permission_mode.into(),
            status: WorkerStatus { step: t("čeka početak"), ..Default::default() },
            history: vec![],
            cost_usd: None,
            created_at: now,
            pending_prompt: None,
        });
        self.tasks.push(Task { id: tid.clone(), title: title.into(), worker: wid.clone(), depends_on, state: WorkState::Waiting });
        self.log(LEAD, FeedKind::Spawned, tv("pokrenuo {name}: {title}", &[("name", &name), ("title", &title)]), None, now);
        (wid, tid)
    }

    /// Whether every task the worker's task depends on is done.
    pub fn deps_done(&self, worker: &str) -> bool {
        let Some(task) = self.task_of(worker) else { return true };
        task.depends_on.iter().all(|d| self.tasks.iter().any(|t| &t.id == d && t.state == WorkState::Done))
    }

    /// Waiting workers whose dependencies are all done.
    pub fn ready(&self) -> Vec<String> {
        self.workers.iter().filter(|w| w.pending_prompt.is_some() && w.status.state == WorkState::Waiting && self.deps_done(&w.id)).map(|w| w.id.clone()).collect()
    }

    /// Sets a worker's state without a report (start, stop).
    pub fn set_state(&mut self, worker: &str, state: WorkState, step: &str, now: i64) {
        if let Some(w) = self.worker_mut(worker) {
            w.status.state = state;
            w.status.step = step.into();
            if state != WorkState::NeedsDecision {
                w.status.decision = None;
            }
            push_capped(&mut w.history, StatusEntry { at: now, state, step: step.into(), progress: w.status.progress }, HISTORY_LIMIT);
        }
        if let Some(task) = self.tasks.iter_mut().find(|t| t.worker == worker) {
            task.state = state;
        }
    }

    /// Records a worker's report.
    pub fn apply_report(&mut self, worker: &str, status: WorkerStatus, now: i64) {
        let Some(w) = self.worker_mut(worker) else { return };
        push_capped(&mut w.history, StatusEntry { at: now, state: status.state, step: status.step.clone(), progress: status.progress }, HISTORY_LIMIT);
        let line = match (&status.decision, &status.outcome) {
            (Some(d), _) => d.question.clone(),
            (None, Some(o)) if status.state.finished() => o.clone(),
            _ => status.step.clone(),
        };
        let (state, kind) = (status.state, if status.decision.is_some() { FeedKind::Decision } else { FeedKind::Status });
        w.status = status;
        if let Some(task) = self.tasks.iter_mut().find(|t| t.worker == worker) {
            task.state = state;
        }
        self.log(worker, kind, line, Some(state), now);
    }

    pub fn log(&mut self, node: &str, kind: FeedKind, text: String, state: Option<WorkState>, now: i64) {
        push_capped(&mut self.feed, FeedEntry { at: now, node: node.into(), kind, text, state }, FEED_LIMIT);
    }

    /// (done, all) tasks.
    pub fn done_count(&self) -> (usize, usize) {
        (self.tasks.iter().filter(|t| t.state == WorkState::Done).count(), self.tasks.len())
    }

    /// A node's display name.
    pub fn node_name(&self, node: &str) -> String {
        if node == LEAD {
            return t("Voditelj");
        }
        self.worker(node).map(|w| w.name.clone()).unwrap_or_else(|| node.to_string())
    }

    /// The tree for `task_list`: one line per task, compact.
    pub fn list_text(&self) -> String {
        if self.tasks.is_empty() {
            return t("Još nema radnika.");
        }
        let (done, all) = self.done_count();
        let mut out = vec![tv("{done}/{all} gotovo, {active} aktivno", &[("done", &done), ("all", &all), ("active", &self.active_count())])];
        for task in &self.tasks {
            let Some(w) = self.worker(&task.worker) else { continue };
            let deps = if task.depends_on.is_empty() { String::new() } else { format!(" ({} {})", t("ovisi o"), task.depends_on.join(", ")) };
            let pct = w.status.progress.map(|p| format!(" {p}%")).unwrap_or_default();
            let mut line = format!("- {} {} [{}] {}{deps}: {}{pct} · {}", w.id, task.id, w.name, task.title, task.state.as_str(), one_line(&w.status.step));
            if let Some(d) = &w.status.decision {
                line.push_str(&format!(" · {}: {}", t("čeka odluku korisnika"), d.question));
            }
            if let Some(o) = w.status.outcome.as_ref().filter(|_| task.state.finished()) {
                line.push_str(&format!(" · {}: {}", t("ishod"), one_line(o)));
            }
            out.push(line);
        }
        out.join("\n")
    }

    /// The compact message a done or error report sends to the lead.
    pub fn report_for_lead(&self, worker: &str) -> Option<String> {
        let w = self.worker(worker)?;
        let task = self.task_of(worker)?;
        let s = &w.status;
        let mut lines = vec![tv("[mymux · radnik \"{name}\" ({id}, zadatak {task}) · {state}]", &[("name", &w.name), ("id", &w.id), ("task", &task.id), ("state", &s.state.as_str())])];
        lines.push(format!("{}: {}", t("Ishod"), s.outcome.as_deref().unwrap_or(&s.step)));
        if !s.risks.is_empty() {
            lines.push(format!("{}: {}", t("Rizici"), s.risks.join("; ")));
        }
        if let Some(u) = &s.untested {
            lines.push(format!("{}: {u}", t("Netestirano")));
        }
        if let Some(d) = &s.details {
            lines.push(format!("{}: {d}", t("Detalji")));
        }
        Some(lines.join("\n"))
    }

    /// Outcomes of the tasks a worker's task depends on, added to its prompt when it starts.
    pub fn dependency_outcomes(&self, worker: &str) -> String {
        let Some(task) = self.task_of(worker) else { return String::new() };
        let lines: Vec<String> = task
            .depends_on
            .iter()
            .filter_map(|d| self.tasks.iter().find(|t| &t.id == d))
            .filter_map(|t| self.worker(&t.worker).map(|w| format!("- {} {} ({}): {}", t.id, t.title, w.name, w.status.outcome.as_deref().unwrap_or(&w.status.step))))
            .collect();
        if lines.is_empty() {
            return String::new();
        }
        format!("\n\n{}\n{}", t("Ishodi zadataka o kojima ovisiš:"), lines.join("\n"))
    }

    /// After a restart no `report_status` call waits any more: decisions are answered by message.
    pub fn restored(mut self) -> Self {
        for w in &mut self.workers {
            if let Some(d) = &mut w.status.decision {
                d.live = false;
            }
        }
        self
    }

    /// Total cost of the tree: the lead's (given) plus every worker's.
    pub fn total_cost(&self, lead: Option<f64>) -> f64 {
        lead.unwrap_or(0.0) + self.workers.iter().filter_map(|w| w.cost_usd).sum::<f64>()
    }
}

fn push_capped<T>(v: &mut Vec<T>, x: T, cap: usize) {
    v.push(x);
    if v.len() > cap {
        let extra = v.len() - cap;
        v.drain(..extra);
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn str_list(v: &Value, key: &str, max: usize) -> Result<Vec<String>, String> {
    let Some(a) = v.get(key).filter(|x| !x.is_null()) else { return Ok(vec![]) };
    let a = a.as_array().ok_or_else(|| format!("{key}: {}", t("mora biti popis tekstova")))?;
    if a.len() > max {
        return Err(tv("{key}: najviše {n}", &[("key", &key), ("n", &max)]));
    }
    a.iter().map(|x| x.as_str().map(one_line).filter(|s| !s.is_empty()).ok_or_else(|| format!("{key}: {}", t("mora biti popis tekstova")))).collect()
}

fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Checks a `report_status` call beyond its JSON schema and turns it into a status.
/// `decision_id` names the decision when the state asks for one.
pub fn parse_report(args: &Value, decision_id: &str) -> Result<WorkerStatus, String> {
    let state = args.get("state").and_then(Value::as_str).unwrap_or_default();
    let state = WorkState::parse(state).filter(|s| WorkState::REPORTED.contains(&s.as_str())).ok_or_else(|| tv("state mora biti jedno od: {list}", &[("list", &WorkState::REPORTED.join(", "))]))?;
    let raw_step = args.get("step").and_then(Value::as_str).unwrap_or_default();
    if raw_step.contains('\n') {
        return Err(t("step mora biti jedan redak"));
    }
    let step = one_line(raw_step);
    if step.is_empty() {
        return Err(t("step ne smije biti prazan"));
    }
    if step.chars().count() > MAX_STEP {
        return Err(tv("step je predug (najviše {n} znakova)", &[("n", &MAX_STEP)]));
    }
    let progress = match args.get("progress").filter(|p| !p.is_null()) {
        None => None,
        Some(p) => Some(p.as_u64().filter(|p| *p <= 100).ok_or_else(|| t("progress mora biti cijeli broj 0–100"))? as u8),
    };
    let decision = match (state, args.get("decision").filter(|d| !d.is_null())) {
        (WorkState::NeedsDecision, None) => return Err(t("needs_decision traži decision s pitanjem i opcijama")),
        (WorkState::NeedsDecision, Some(d)) => {
            let question = opt_str(d, "question").ok_or_else(|| t("decision.question ne smije biti prazan"))?;
            let options = str_list(d, "options", 4)?;
            if options.len() < 2 {
                return Err(t("decision.options traži 2 do 4 opcije"));
            }
            Some(Decision { id: decision_id.into(), question: one_line(&question), options, live: false })
        }
        (_, Some(_)) => return Err(t("decision ide samo uz state needs_decision")),
        _ => None,
    };
    let outcome = opt_str(args, "outcome").map(|o| one_line(&o));
    if state == WorkState::Done && outcome.is_none() {
        return Err(t("done traži outcome (ishod u jednom retku)"));
    }
    Ok(WorkerStatus {
        state,
        step,
        progress: if state == WorkState::Done { Some(100) } else { progress },
        decision,
        outcome,
        risks: str_list(args, "risks", 3)?,
        untested: opt_str(args, "untested"),
        details: opt_str(args, "details"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn team() -> Team {
        let mut tm = Team::new("T", "Vođa", "L");
        tm.add_worker("Store", "Spremanje", "S1", "C:/p", None, "default", vec![], 1);
        tm.add_worker("UI", "Sučelje", "S2", "C:/p", None, "default", vec!["t1".into()], 2);
        tm
    }

    #[test]
    fn reports_are_checked_strictly() {
        let ok = parse_report(&json!({ "state": "running", "step": "  čitam  kod ", "progress": 40 }), "d").unwrap();
        assert_eq!((ok.state, ok.step.as_str(), ok.progress), (WorkState::Running, "čitam kod", Some(40)));
        assert!(parse_report(&json!({ "state": "waiting", "step": "x" }), "d").is_err());
        assert!(parse_report(&json!({ "state": "running", "step": "a\nb" }), "d").is_err());
        assert!(parse_report(&json!({ "state": "running", "step": "x".repeat(200) }), "d").is_err());
        assert!(parse_report(&json!({ "state": "running", "step": "x", "progress": 101 }), "d").is_err());
        assert!(parse_report(&json!({ "state": "done", "step": "x" }), "d").is_err(), "done needs an outcome");
        assert!(parse_report(&json!({ "state": "done", "step": "x", "outcome": "o", "risks": ["a", "b", "c", "d"] }), "d").is_err());
        assert!(parse_report(&json!({ "state": "needs_decision", "step": "x" }), "d").is_err());
        assert!(parse_report(&json!({ "state": "needs_decision", "step": "x", "decision": { "question": "?", "options": ["a"] } }), "d").is_err());
        assert!(parse_report(&json!({ "state": "running", "step": "x", "decision": { "question": "?", "options": ["a", "b"] } }), "d").is_err());
        let d = parse_report(&json!({ "state": "needs_decision", "step": "x", "decision": { "question": "SQL ili JSON?", "options": ["SQL", "JSON"] } }), "d7").unwrap();
        assert_eq!(d.decision.unwrap(), Decision { id: "d7".into(), question: "SQL ili JSON?".into(), options: vec!["SQL".into(), "JSON".into()], live: false });
        let done = parse_report(&json!({ "state": "done", "step": "kraj", "outcome": "spremljeno", "risks": ["r1"], "untested": "UI" }), "d").unwrap();
        assert_eq!((done.progress, done.risks.len(), done.untested.as_deref()), (Some(100), 1, Some("UI")));
    }

    #[test]
    fn dependencies_hold_a_task_until_they_are_done() {
        let mut tm = team();
        tm.worker_mut("w2").unwrap().pending_prompt = Some("p".into());
        assert_eq!(tm.resolve("t2").as_deref(), Some("w2"));
        assert_eq!(tm.resolve("store").as_deref(), Some("w1"));
        assert!(tm.ready().is_empty());
        tm.apply_report("w1", parse_report(&json!({ "state": "done", "step": "kraj", "outcome": "tablica gotova" }), "").unwrap(), 5);
        assert_eq!(tm.ready(), vec!["w2".to_string()]);
        assert!(tm.dependency_outcomes("w2").contains("t1 Spremanje (Store): tablica gotova"));
        assert_eq!(tm.done_count(), (1, 2));
        assert_eq!(tm.active_count(), 1);
        let msg = tm.report_for_lead("w1").unwrap();
        assert!(msg.contains("(w1, zadatak t1) · done") && msg.contains("tablica gotova"), "{msg}");
        assert!(tm.list_text().contains("w2 t2 [UI] Sučelje (ovisi o t1): waiting"), "{}", tm.list_text());
    }

    #[test]
    fn survives_a_json_round_trip_and_forgets_live_decisions() {
        let mut tm = team();
        let mut s = parse_report(&json!({ "state": "needs_decision", "step": "x", "decision": { "question": "?", "options": ["a", "b"] } }), "d1").unwrap();
        s.decision.as_mut().unwrap().live = true;
        tm.apply_report("w1", s, 3);
        let back: Team = serde_json::from_str(&serde_json::to_string(&tm).unwrap()).unwrap();
        assert_eq!(back, tm);
        let r = back.restored();
        assert!(!r.workers[0].status.decision.as_ref().unwrap().live);
        assert_eq!(r.feed.last().unwrap().kind, FeedKind::Decision);
    }
}
