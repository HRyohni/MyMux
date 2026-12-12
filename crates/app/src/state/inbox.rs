//! "Čeka tebe": everything waiting for the user across all open conversations, and the answers
//! its keys give. The permission cards build their answers here too, so both behave the same.

use super::layout::group_of_session;
use super::store::Store;
use mymux_core::types::{ElicitationAnswer, ElicitationRequest, LoginAnswer, LoginRequest, PermissionAnswer, PermissionRequest};
use mymux_core::{t, tv};
use serde_json::{json, Value};

/// What waits. New kinds (a login to approve, …) get a variant here, a line in `collect`, and their keys in `answer`.
#[derive(Debug, Clone, PartialEq)]
pub enum InboxKind {
    /// A tool waiting for approval.
    Permission(PermissionRequest),
    /// AskUserQuestion: needs choices made in the conversation.
    Question(PermissionRequest),
    /// ExitPlanMode: a plan to review.
    Plan(PermissionRequest),
    /// An MCP server asking for input.
    Elicitation(ElicitationRequest),
    /// browser_login waiting to sign in with a saved account.
    Login(LoginRequest),
    /// A team worker waits for the human to pick one of its options (keys 1–4).
    Decision { team: String, worker: String, decision: mymux_core::team::Decision },
    /// A turn finished while the conversation was out of view.
    Finished { is_error: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboxItem {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    /// Name of the group showing the conversation, if any.
    pub group: Option<String>,
    pub kind: InboxKind,
}

impl InboxItem {
    /// Stable identity in the list.
    pub fn key(&self) -> String {
        match &self.kind {
            InboxKind::Permission(r) | InboxKind::Question(r) | InboxKind::Plan(r) => format!("p:{}", r.request_id),
            InboxKind::Elicitation(e) => format!("e:{}", e.request_id),
            InboxKind::Login(l) => format!("l:{}", l.request_id),
            InboxKind::Decision { decision, .. } => format!("d:{}", decision.id),
            InboxKind::Finished { .. } => format!("f:{}", self.session_id),
        }
    }
    pub fn has_suggestions(&self) -> bool {
        matches!(&self.kind, InboxKind::Permission(r) if r.suggestions.as_ref().is_some_and(|s| !s.is_empty()))
    }
}

/// Everything waiting, blocking items first; within each part conversations in sidebar order.
pub fn collect(st: &Store) -> Vec<InboxItem> {
    let mut blocking = vec![];
    let mut finished = vec![];
    for s in st.order.iter().filter_map(|id| st.sessions.get(id)) {
        let base = |kind| InboxItem {
            session_id: s.meta.id.clone(),
            title: s.meta.title.clone(),
            cwd: s.meta.cwd.clone(),
            group: group_of_session(&st.groups, &s.meta.id).map(|g| g.name.clone()),
            kind,
        };
        for p in &s.pending {
            blocking.push(base(match p.tool_name.as_str() {
                "AskUserQuestion" => InboxKind::Question(p.clone()),
                "ExitPlanMode" => InboxKind::Plan(p.clone()),
                _ => InboxKind::Permission(p.clone()),
            }));
        }
        for e in &s.elicitations {
            blocking.push(base(InboxKind::Elicitation(e.clone())));
        }
        for l in &s.logins {
            blocking.push(base(InboxKind::Login(l.clone())));
        }
        if let Some((team, worker, d)) = decision_of(st, &s.meta.id) {
            blocking.push(base(InboxKind::Decision { team, worker, decision: d }));
        }
        // A worker's finished turns show on the team diagram instead.
        if let Some(is_error) = s.unread.filter(|_| !s.waiting() && !is_worker(s)) {
            finished.push(base(InboxKind::Finished { is_error }));
        }
    }
    blocking.extend(finished);
    blocking
}

fn is_worker(s: &super::store::SessionState) -> bool {
    s.meta.team.as_ref().is_some_and(|r| !r.is_lead())
}

/// The decision a worker conversation waits for: (team, worker, decision).
pub fn decision_of(st: &Store, session_id: &str) -> Option<(String, String, mymux_core::team::Decision)> {
    let role = st.sessions.get(session_id)?.meta.team.as_ref()?;
    let wid = role.worker.as_ref()?;
    let w = st.teams.get(&role.team)?.worker(wid)?;
    let d = w.status.decision.clone().filter(|_| w.status.state == mymux_core::team::WorkState::NeedsDecision)?;
    Some((role.team.clone(), wid.clone(), d))
}

/// How many items wait, for the badge.
pub fn count(st: &Store) -> usize {
    st.sessions
        .values()
        .map(|s| s.pending.len() + s.elicitations.len() + s.logins.len() + usize::from(decision_of(st, &s.meta.id).is_some()) + usize::from(s.unread.is_some() && !s.waiting() && !is_worker(s)))
        .sum()
}

fn clip(s: &str, n: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > n {
        format!("{}…", flat.chars().take(n).collect::<String>())
    } else {
        flat
    }
}

/// One line about a tool call's input: the command, path, URL or pattern it acts on.
pub fn input_summary(tool: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().unwrap_or("").to_string();
    let text = match tool {
        "Bash" | "PowerShell" => s("command"),
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => [s("file_path"), s("notebook_path")].into_iter().find(|x| !x.is_empty()).unwrap_or_default(),
        "WebFetch" => s("url"),
        "WebSearch" => s("query"),
        "Glob" | "Grep" => s("pattern"),
        _ => input
            .as_object()
            .and_then(|o| o.values().find_map(|v| v.as_str().filter(|x| !x.is_empty()).map(str::to_string)))
            .unwrap_or_else(|| if input.is_null() { String::new() } else { input.to_string() }),
    };
    clip(&text, 140)
}

/// The item's line in the list.
pub fn summary(item: &InboxItem) -> String {
    match &item.kind {
        InboxKind::Permission(r) => {
            // Paths inside the conversation's folder read shorter relative to it.
            let full = input_summary(&r.tool_name, &r.input);
            let what = full
                .strip_prefix(item.cwd.trim_end_matches(['\\', '/']))
                .and_then(|rest| rest.strip_prefix(['\\', '/']))
                .filter(|_| !item.cwd.is_empty())
                .map(str::to_string)
                .unwrap_or(full);
            if what.is_empty() {
                r.tool_name.clone()
            } else {
                format!("{}: {what}", r.tool_name)
            }
        }
        InboxKind::Question(r) => clip(r.input["questions"][0]["question"].as_str().unwrap_or(""), 140),
        InboxKind::Plan(r) => clip(r.input["plan"].as_str().unwrap_or("").lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim_start_matches('#').trim(), 140),
        InboxKind::Elicitation(e) => clip(&format!("{}: {}", e.server_name, e.message), 140),
        InboxKind::Login(l) => clip(&format!("{} · {}", l.account.username, l.account.origin), 140),
        InboxKind::Decision { decision, .. } => clip(&decision.question, 140),
        InboxKind::Finished { .. } => String::new(),
    }
}

/// What kind of wait it is, for the label above the line.
pub fn kind_label(item: &InboxItem) -> String {
    match &item.kind {
        InboxKind::Permission(_) => t("čeka odobrenje"),
        InboxKind::Question(_) => t("ima pitanje"),
        InboxKind::Plan(_) => t("plan čeka pregled"),
        InboxKind::Elicitation(e) => tv("MCP server {name} traži unos", &[("name", &e.server_name)]),
        InboxKind::Login(l) => tv("želi se prijaviti ({account})", &[("account", &l.account.name)]),
        InboxKind::Decision { .. } => t("treba tvoju odluku"),
        InboxKind::Finished { is_error: false } => t("gotovo, nepročitano"),
        InboxKind::Finished { is_error: true } => t("završio s greškom"),
    }
}

// Answers, shared with the cards in the conversation.

pub fn allow() -> PermissionAnswer {
    PermissionAnswer::Allow { updated_permissions: None, updated_input: None }
}
/// Allow and remember the CLI's suggested rule ("Dopusti i zapamti").
pub fn allow_always(req: &PermissionRequest) -> PermissionAnswer {
    PermissionAnswer::Allow { updated_permissions: req.suggestions.clone(), updated_input: None }
}
pub fn deny_tool(reason: &str) -> PermissionAnswer {
    let r = reason.trim();
    let message = if r.is_empty() { t("Korisnik je odbio ovaj alat") } else { tv("Korisnik je odbio ovaj alat. Razlog: {reason}", &[("reason", &r)]) };
    PermissionAnswer::Deny { message: Some(message) }
}
pub fn skip_question() -> PermissionAnswer {
    PermissionAnswer::Deny { message: Some(t("Korisnik nije odgovorio na pitanje; nastavi bez odgovora ili pitaj drugačije.")) }
}
/// Approves a plan; `mode` is how edits are handled from here on.
pub fn approve_plan(mode: &str) -> PermissionAnswer {
    PermissionAnswer::Allow { updated_permissions: Some(vec![json!({ "type": "setMode", "mode": mode, "destination": "session" })]), updated_input: None }
}
pub fn keep_planning(feedback: &str) -> PermissionAnswer {
    let f = feedback.trim();
    let message = if f.is_empty() {
        t("Korisnik još ne odobrava plan. Ostani u načinu planiranja i pitaj što treba promijeniti.")
    } else {
        tv("Korisnik želi izmjene plana: {feedback}", &[("feedback", &f)])
    };
    PermissionAnswer::Deny { message: Some(message) }
}

/// The inbox's answer keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxKey {
    /// Y
    Allow,
    /// N
    Deny,
    /// A
    Always,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InboxAnswer {
    Permission { session_id: String, request_id: String, answer: PermissionAnswer },
    Elicitation { session_id: String, request_id: String, answer: ElicitationAnswer },
    Login { session_id: String, request_id: String, answer: LoginAnswer },
    /// A worker's decision: the option at `choice`.
    Decision { team: String, worker: String, choice: usize },
    /// Dismisses a finished turn.
    Read(String),
}

/// Number key `n` (1-based) on a decision picks its option.
pub fn pick(item: &InboxItem, n: usize) -> Option<InboxAnswer> {
    match &item.kind {
        InboxKind::Decision { team, worker, decision } if n >= 1 && n <= decision.options.len() => Some(InboxAnswer::Decision { team: team.clone(), worker: worker.clone(), choice: n - 1 }),
        _ => None,
    }
}

/// What a key does to an item, if anything. Questions and forms need the conversation; Enter opens it.
pub fn answer(item: &InboxItem, key: InboxKey) -> Option<InboxAnswer> {
    let perm = |r: &PermissionRequest, answer| Some(InboxAnswer::Permission { session_id: r.session_id.clone(), request_id: r.request_id.clone(), answer });
    let elic = |e: &ElicitationRequest, answer| Some(InboxAnswer::Elicitation { session_id: e.session_id.clone(), request_id: e.request_id.clone(), answer });
    match (&item.kind, key) {
        (InboxKind::Permission(r), InboxKey::Allow) => perm(r, allow()),
        (InboxKind::Permission(r), InboxKey::Always) if item.has_suggestions() => perm(r, allow_always(r)),
        (InboxKind::Permission(r), InboxKey::Deny) => perm(r, deny_tool("")),
        (InboxKind::Question(r), InboxKey::Deny) => perm(r, skip_question()),
        (InboxKind::Plan(r), InboxKey::Allow) => perm(r, approve_plan("default")),
        (InboxKind::Plan(r), InboxKey::Always) => perm(r, approve_plan("acceptEdits")),
        (InboxKind::Plan(r), InboxKey::Deny) => perm(r, keep_planning("")),
        (InboxKind::Elicitation(e), InboxKey::Allow) if e.mode == "url" => elic(e, ElicitationAnswer::Accept { content: None }),
        (InboxKind::Elicitation(e), InboxKey::Deny) => elic(e, ElicitationAnswer::Decline),
        (InboxKind::Login(l), key) => Some(InboxAnswer::Login {
            session_id: l.session_id.clone(),
            request_id: l.request_id.clone(),
            answer: match key {
                InboxKey::Allow => LoginAnswer::Once,
                InboxKey::Always => LoginAnswer::Session,
                InboxKey::Deny => LoginAnswer::Deny,
            },
        }),
        (InboxKind::Finished { .. }, InboxKey::Deny) => Some(InboxAnswer::Read(item.session_id.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::store::Place;
    use mymux_core::types::SessionMeta;

    fn meta(id: &str, title: &str) -> SessionMeta {
        SessionMeta { id: id.into(), cwd: "C:/p".into(), title: title.into(), permission_mode: "default".into(), ..Default::default() }
    }
    fn req(id: &str, sid: &str, tool: &str, input: Value, suggestions: bool) -> PermissionRequest {
        PermissionRequest {
            request_id: id.into(),
            session_id: sid.into(),
            tool_name: tool.into(),
            input,
            suggestions: suggestions.then(|| vec![json!({ "type": "addRules" })]),
            blocked_path: None,
        }
    }

    fn store() -> Store {
        let mut s = Store::default();
        s.add_session(meta("A", "Prvi"), Place::Focused, false);
        s.add_session(meta("B", "Drugi"), Place::Sidebar, false);
        s.add_session(meta("C", "Treći"), Place::Sidebar, false);
        s
    }

    #[test]
    fn collects_waiting_items_before_finished_turns() {
        let mut s = store();
        s.mark_finished("A", false);
        s.mark_finished("B", true);
        s.add_permission(req("r1", "A", "Bash", json!({ "command": "ls -la" }), false));
        s.add_permission(req("r2", "C", "ExitPlanMode", json!({ "plan": "# Plan\nkorak" }), false));
        s.add_elicitation(ElicitationRequest { request_id: "e1".into(), session_id: "C".into(), server_name: "srv".into(), message: "Token?".into(), mode: "form".into(), url: None, schema: None });
        let items = collect(&s);
        // A is on screen, so its finished turn is not unread; C waits (plan, form); B finished with an error.
        let keys: Vec<String> = items.iter().map(|i| i.key()).collect();
        assert_eq!(keys, ["p:r2", "e:e1", "p:r1", "f:B"]);
        assert_eq!(count(&s), 4);
        assert_eq!(summary(&items[2]), "Bash: ls -la");
        assert_eq!(summary(&items[0]), "Plan");
        assert_eq!(items[3].kind, InboxKind::Finished { is_error: true });
    }

    #[test]
    fn a_new_turn_or_showing_the_conversation_clears_unread() {
        let mut s = store();
        s.mark_finished("B", false);
        assert_eq!(count(&s), 1);
        s.show_session("B");
        assert!(s.mark_visible_read());
        assert_eq!(count(&s), 0);
        s.mark_finished("C", false);
        s.apply_meta(SessionMeta { running: true, ..meta("C", "Treći") });
        assert!(collect(&s).is_empty());
    }

    #[test]
    fn keys_answer_like_the_cards() {
        let s = {
            let mut s = store();
            s.add_permission(req("r1", "B", "Write", json!({ "file_path": "C:/p/src/a.txt" }), true));
            s.add_permission(req("r2", "B", "Bash", json!({ "command": "x" }), false));
            s.add_permission(req("r3", "B", "AskUserQuestion", json!({ "questions": [{ "question": "Koja boja?" }] }), false));
            s
        };
        let items = collect(&s);
        let Some(InboxAnswer::Permission { answer: a, .. }) = answer(&items[0], InboxKey::Always) else { panic!() };
        assert_eq!(a, PermissionAnswer::Allow { updated_permissions: Some(vec![json!({ "type": "addRules" })]), updated_input: None });
        assert_eq!(answer(&items[1], InboxKey::Always), None, "no suggestion to remember");
        assert!(matches!(answer(&items[1], InboxKey::Deny), Some(InboxAnswer::Permission { answer: PermissionAnswer::Deny { .. }, .. })));
        assert_eq!(answer(&items[2], InboxKey::Allow), None, "a question needs its choices");
        assert_eq!(summary(&items[2]), "Koja boja?");
        assert_eq!(summary(&items[0]), "Write: src/a.txt");
    }

    #[test]
    fn worker_decisions_wait_and_number_keys_pick_an_option() {
        use mymux_core::team::{parse_report, Team, TeamRole};
        let mut s = store();
        let mut tm = Team::new("T", "Vođa", "A");
        tm.add_worker("Store", "x", "B", "C:/p", None, "default", vec![], 1);
        tm.apply_report("w1", parse_report(&json!({ "state": "needs_decision", "step": "s", "decision": { "question": "SQL ili JSON?", "options": ["SQL", "JSON"] } }), "d1").unwrap(), 2);
        s.teams.insert("T".into(), tm);
        s.sessions.get_mut("B").unwrap().meta.team = Some(TeamRole { team: "T".into(), worker: Some("w1".into()) });
        let items = collect(&s);
        assert_eq!((items.len(), count(&s), items[0].key()), (1, 1, "d:d1".to_string()));
        assert_eq!(summary(&items[0]), "SQL ili JSON?");
        assert_eq!(pick(&items[0], 2), Some(InboxAnswer::Decision { team: "T".into(), worker: "w1".into(), choice: 1 }));
        assert_eq!(pick(&items[0], 3), None);
        assert_eq!(answer(&items[0], InboxKey::Allow), None, "Y/N do not apply");
    }

    #[test]
    fn logins_wait_and_answer_once_for_the_conversation_or_no() {
        let mut s = store();
        let account = mymux_core::types::LoginAccount { name: "github".into(), origin: "https://github.com".into(), username: "ana".into() };
        s.add_login(LoginRequest { request_id: "l1".into(), session_id: "B".into(), account, url: "https://github.com/login".into() });
        let items = collect(&s);
        assert_eq!((items.len(), count(&s), items[0].key()), (1, 1, "l:l1".to_string()));
        assert_eq!(summary(&items[0]), "ana · https://github.com");
        let ans = |k| match answer(&items[0], k) {
            Some(InboxAnswer::Login { session_id, request_id, answer }) if session_id == "B" && request_id == "l1" => answer,
            other => panic!("{other:?}"),
        };
        assert_eq!((ans(InboxKey::Allow), ans(InboxKey::Always), ans(InboxKey::Deny)), (LoginAnswer::Once, LoginAnswer::Session, LoginAnswer::Deny));
        s.resolve_login("B", "l1");
        assert_eq!(count(&s), 0);
    }
}
