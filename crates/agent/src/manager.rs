//! Open conversations and their CLI processes (port of AgentManager in src/main/agent.ts).
//! Every method is callable from any thread; events go out through the `EventSender`.

use crate::mcp::{self, text, ToolDef, ToolResult, ToolServer};
use crate::process::{CliOptions, CliProcess};
use crate::tools::{BrowserTools, LoginApprover};
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use mymux_core::types::*;
use mymux_core::{t, tv, AgentEvent, BrowserHost, EventSender};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

mod team;

pub const DEFAULT_TITLE: &str = "Novi razgovor";

/// An idle conversation's CLI process is stopped after this long; the next prompt starts it again.
fn idle_time() -> Duration {
    let min = std::env::var("MYMUX_IDLE_MINUTES").ok().and_then(|v| v.parse::<f64>().ok()).filter(|m| *m > 0.0).unwrap_or(10.0);
    Duration::from_millis((min * 60_000.0) as u64)
}

fn system_prompt_append() -> String {
    t("Imaš browser panel koji korisnik vidi uživo u aplikaciji (alati mcp__mymux__browser_*). Koristi ga za web, PDF-ove i lokalne dokumente umjesto WebFetch-a kad korisnik želi nešto vidjeti. U aplikaciji mogu biti otvoreni i drugi razgovori s Claudeom: mcp__mymux__session_list ih nabraja, a mcp__mymux__session_send im šalje poruku (korisnik to odobrava). Koristi ih samo kad korisnik traži suradnju između razgovora. Za prijavu na stranice koristi mcp__mymux__browser_login sa spremljenim računom; nikad ne traži lozinku u razgovoru.")
}

/// Text of a prompt's content (a string or text blocks).
pub fn prompt_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .map(|b| b.get("text").and_then(Value::as_str).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A title from the first prompt: whitespace collapsed, at most 60 characters.
pub fn title_from(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    if space {
        out.push(' ');
    }
    out.chars().take(60).collect()
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// App-added servers in `--mcp-config` / `mcp_set_servers` form; "mymux" is reserved for our own.
fn to_mcp_config(servers: Option<&McpServers>) -> Map<String, Value> {
    servers
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.as_str() != mcp::SERVER_NAME)
        .filter_map(|(name, s)| Some((name.clone(), serde_json::to_value(s).ok()?)))
        .collect()
}

fn allow(input: Value, permissions: Option<Vec<PermissionUpdate>>, tool_use_id: &Option<Value>) -> Value {
    let mut r = json!({ "behavior": "allow", "updatedInput": input });
    if let Some(p) = permissions {
        r["updatedPermissions"] = json!(p);
    }
    if let Some(id) = tool_use_id {
        r["toolUseID"] = id.clone();
    }
    r
}

fn deny(message: String, tool_use_id: &Option<Value>) -> Value {
    let mut r = json!({ "behavior": "deny", "message": message });
    if let Some(id) = tool_use_id {
        r["toolUseID"] = id.clone();
    }
    r
}

fn debug_line(msg: &Value) -> String {
    let ty = msg["type"].as_str().unwrap_or("?");
    let mut extra = vec![];
    if let Some(s) = msg.get("subtype") {
        extra.push(format!("subtype={}", s.as_str().unwrap_or_default()));
    }
    if ty == "user" {
        let c = &msg["message"]["content"];
        let kind = match c {
            Value::String(_) => "string".to_string(),
            Value::Array(a) => a.iter().map(|b| b["type"].as_str().unwrap_or_default()).collect::<Vec<_>>().join(","),
            _ => "other".to_string(),
        };
        extra.push(format!("content={kind}"));
        extra.push(format!("synthetic={} uuid={} replay={}", msg["isSynthetic"], if msg.get("uuid").is_some() { "yes" } else { "no" }, msg.get("tool_use_result").is_some()));
    }
    if ty == "stream_event" {
        extra.push(format!("event={}", msg["event"]["type"].as_str().unwrap_or_default()));
    }
    if ty == "assistant" {
        let blocks = msg["message"]["content"].as_array().map(|a| a.iter().map(|b| b["type"].as_str().unwrap_or_default()).collect::<Vec<_>>().join(",")).unwrap_or_default();
        extra.push(format!("blocks={blocks}"));
    }
    format!("[sdk] {ty} {}", extra.join(" "))
}

struct Queued {
    id: String,
    text: String,
    images: Vec<ImageAttachment>,
}

/// A running CLI process behind a conversation.
struct Runtime {
    proc: CliProcess,
    /// The `initialize` reply (commands, models, account), once it arrives.
    init: watch::Receiver<Option<std::result::Result<Value, String>>>,
    /// Commands from the last `commands_changed` message, newer than the initialize list.
    latest_commands: Mutex<Option<Value>>,
    tools: Arc<SessionTools>,
}

impl Runtime {
    async fn init(&self) -> Result<Value> {
        let mut rx = self.init.clone();
        let v = rx.wait_for(Option::is_some).await.map_err(|_| anyhow!(t("Claude Code proces je završio")))?;
        v.clone().unwrap_or_else(|| Err(String::new())).map_err(|e| anyhow!(e))
    }

    async fn request(&self, req: Value) -> Result<Value> {
        self.proc.request(req).await
    }
}

/// What the user chose, reapplied whenever the CLI starts again.
#[derive(Default)]
struct Want {
    model: Option<String>,
    effort: Option<EffortLevel>,
    fast_mode: Option<bool>,
    mcp_servers: Option<McpServers>,
}

struct Session {
    meta: SessionMeta,
    /// None while asleep: the conversation stays open in the app, its CLI process starts on demand.
    rt: Option<Arc<Runtime>>,
    want: Want,
    last_active: Instant,
    idle: Option<JoinHandle<()>>,
    queue: Vec<Queued>,
    /// The user pressed stop: leave queued messages alone instead of sending the next one.
    interrupted: bool,
    /// Uuids of prompts sent from here; their replay echo is already in the UI.
    sent: HashSet<String>,
    /// The title was set by the user, so the first prompt must not replace it.
    custom_title: bool,
    /// Saved logins the user allowed for the whole conversation; kept when the CLI restarts.
    approved_logins: HashSet<String>,
}

impl Session {
    fn sync_queue(&mut self) {
        self.meta.queued = self.queue.iter().map(|m| QueuedMessage { id: m.id.clone(), text: m.text.chars().take(200).collect(), images: m.images.len() }).collect();
    }
}

struct PendingPermission {
    session_id: String,
    cli_request_id: String,
    rt: Weak<Runtime>,
    input: Value,
    tool_use_id: Option<Value>,
}

struct PendingElicitation {
    session_id: String,
    rt: Weak<Runtime>,
}

/// `browser_login` waiting for the login card; dropping it answers Deny.
struct PendingLogin {
    session_id: String,
    account: String,
    /// `SessionTools::owner` of the CLI process whose tool asked.
    owner: u64,
    tx: oneshot::Sender<LoginAnswer>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Session>,
    permissions: HashMap<String, PendingPermission>,
    /// Keyed by the CLI's request id, which the UI answers with.
    elicitations: HashMap<String, PendingElicitation>,
    logins: HashMap<String, PendingLogin>,
    /// Team trees by team id.
    teams: HashMap<String, mymux_core::team::Team>,
    /// Keyed by decision id.
    decisions: HashMap<String, team::PendingDecision>,
}

struct Inner {
    events: EventSender,
    browser: Arc<dyn BrowserHost>,
    handle: Handle,
    state: Mutex<State>,
    max_workers: AtomicUsize,
}

type Out = Vec<AgentEvent>;

impl Inner {
    /// Runs `f` under the lock and sends the events it collected once the lock is released.
    fn with<R>(&self, f: impl FnOnce(&mut State, &mut Out) -> R) -> R {
        let _rt = self.handle.enter();
        let mut out = Vec::new();
        let r = f(&mut self.state.lock().unwrap(), &mut out);
        for ev in out {
            self.events.send(ev);
        }
        r
    }
}

fn must<'a>(st: &'a mut State, id: &str) -> Result<&'a mut Session> {
    st.sessions.get_mut(id).ok_or_else(|| anyhow!(tv("Nepoznata sesija {id}", &[("id", &id)])))
}

fn meta_event(s: &Session) -> AgentEvent {
    AgentEvent::Meta(s.meta.clone())
}

fn same(a: &Weak<Runtime>, b: &Arc<Runtime>) -> bool {
    std::ptr::eq(a.as_ptr(), Arc::as_ptr(b))
}

fn can_sleep(st: &State, s: &Session) -> bool {
    if s.rt.is_none() || s.meta.running || s.meta.compacting || s.meta.remote_url.is_some() || !s.queue.is_empty() || !s.meta.tasks.is_empty() {
        return false;
    }
    let id = &s.meta.id;
    !st.permissions.values().any(|p| &p.session_id == id) && !st.elicitations.values().any(|p| &p.session_id == id) && !st.logins.values().any(|p| &p.session_id == id)
}

/// Cheap to clone; all clones share the same sessions.
#[derive(Clone)]
pub struct AgentManager {
    inner: Arc<Inner>,
}

impl AgentManager {
    /// `browser` serves the mymux browser tools; `events` receives everything the UI must show.
    /// Must be created inside a tokio runtime.
    pub fn new(events: EventSender, browser: Arc<dyn BrowserHost>) -> Self {
        Self { inner: Arc::new(Inner { events, browser, handle: Handle::current(), state: Mutex::default(), max_workers: AtomicUsize::new(team::DEFAULT_MAX_WORKERS) }) }
    }

    pub fn create_session(&self, opts: CreateSessionOptions) -> Result<SessionMeta> {
        let id = uuid::Uuid::new_v4().to_string();
        let model = opts.model.filter(|m| !m.is_empty());
        let meta = SessionMeta {
            id: id.clone(),
            sdk_session_id: opts.resume,
            cwd: opts.cwd,
            title: opts.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or(DEFAULT_TITLE).to_string(),
            model: model.clone(),
            effort: opts.effort,
            permission_mode: opts.permission_mode.unwrap_or_else(|| "default".into()),
            running: false,
            asleep: true,
            thinking_off: opts.thinking_off,
            fast_mode: opts.fast_mode.unwrap_or(false),
            created_at: now_ms(),
            team: opts.team.clone(),
            ..Default::default()
        };
        let session = Session {
            meta,
            rt: None,
            want: Want { model, effort: opts.effort, fast_mode: opts.fast_mode, mcp_servers: opts.mcp_servers },
            last_active: Instant::now(),
            idle: None,
            queue: vec![],
            interrupted: false,
            sent: HashSet::new(),
            custom_title: false,
            approved_logins: HashSet::new(),
        };
        Ok(self.inner.with(|st, out| {
            let role = session.meta.team.clone();
            if let Some(role) = &role {
                team::bind(st, &id, &session.meta.title, role);
            }
            st.sessions.insert(id.clone(), session);
            if let Some(role) = &role {
                team::emit(st, &role.team, mymux_core::team::TeamChange::Updated, out);
            }
            // Restored conversations wait for a prompt; ones the user just opened start right away.
            if !opts.lazy {
                if let Err(e) = ensure(&self.inner, st, &id, out) {
                    failed_start(st, &id, e, out);
                }
            }
            st.sessions[&id].meta.clone()
        }))
    }

    /// While a turn is running the message is queued unless `now` is set.
    pub fn send(&self, session_id: &str, text: &str, images: Vec<ImageAttachment>, now: bool) -> Result<()> {
        self.inner.with(|st, out| {
            let s = must(st, session_id)?;
            if s.meta.running && !now {
                s.queue.push(Queued { id: uuid::Uuid::new_v4().to_string(), text: text.to_string(), images });
                s.sync_queue();
                out.push(meta_event(s));
                return Ok(());
            }
            dispatch(&self.inner, st, session_id, text, images, out)
        })
    }

    pub fn cancel_queued(&self, session_id: &str, id: &str) -> Result<()> {
        self.inner.with(|st, out| {
            let s = must(st, session_id)?;
            s.queue.retain(|m| m.id != id);
            s.sync_queue();
            out.push(meta_event(s));
            Ok(())
        })
    }

    /// Sends a queued message right away; mid-turn it reaches Claude between tool calls.
    pub fn send_queued_now(&self, session_id: &str, id: &str) -> Result<()> {
        self.inner.with(|st, out| {
            let s = must(st, session_id)?;
            let Some(i) = s.queue.iter().position(|m| m.id == id) else { return Ok(()) };
            let m = s.queue.remove(i);
            s.sync_queue();
            dispatch(&self.inner, st, session_id, &m.text, m.images, out)
        })
    }

    pub async fn interrupt(&self, session_id: &str) -> Result<()> {
        let rt = self.inner.with(|st, out| {
            let s = must(st, session_id)?;
            if s.rt.is_some() {
                s.interrupted = true;
            }
            let rt = s.rt.clone();
            // Stop also turns down a sign-in that is still waiting for the user.
            drop_logins(st, |p| p.session_id == session_id, out);
            Ok::<_, anyhow::Error>(rt)
        })?;
        if let Some(rt) = rt {
            rt.request(json!({ "subtype": "interrupt" })).await?;
        }
        Ok(())
    }

    pub async fn set_permission_mode(&self, session_id: &str, mode: &str) -> Result<()> {
        if let Some(rt) = self.rt_of(session_id)? {
            rt.request(json!({ "subtype": "set_permission_mode", "mode": mode })).await?;
        }
        self.update(session_id, |s| s.meta.permission_mode = mode.to_string())
    }

    pub fn close_session(&self, session_id: &str) {
        self.inner.with(|st, out| {
            let Some(mut s) = st.sessions.remove(session_id) else { return };
            if let Some(h) = s.idle.take() {
                h.abort();
            }
            if let Some(rt) = s.rt.take() {
                rt.proc.close();
            }
            drop_pending(st, |sid| sid == session_id, out);
            if let Some(role) = &s.meta.team {
                team::on_closed(st, role, out);
            }
        })
    }

    pub fn close_all(&self) {
        let ids: Vec<String> = self.inner.state.lock().unwrap().sessions.keys().cloned().collect();
        for id in ids {
            self.close_session(&id);
        }
    }

    pub fn answer_permission(&self, request_id: &str, answer: PermissionAnswer) {
        let Some(p) = self.inner.with(|st, out| {
            let p = st.permissions.remove(request_id)?;
            out.push(AgentEvent::PermissionResolved { session_id: p.session_id.clone(), request_id: request_id.to_string() });
            Some(p)
        }) else {
            return;
        };
        let Some(rt) = p.rt.upgrade() else { return };
        let resp = match answer {
            PermissionAnswer::Allow { updated_permissions, updated_input } => allow(updated_input.unwrap_or(p.input), updated_permissions, &p.tool_use_id),
            PermissionAnswer::Deny { message } => {
                let m = message.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).unwrap_or_else(|| t("Korisnik je odbio"));
                deny(m, &p.tool_use_id)
            }
        };
        rt.proc.respond(&p.cli_request_id, Ok(resp));
    }

    pub fn answer_elicitation(&self, request_id: &str, answer: ElicitationAnswer) {
        let Some(p) = self.inner.with(|st, out| {
            let p = st.elicitations.remove(request_id)?;
            out.push(AgentEvent::ElicitationResolved { session_id: p.session_id.clone(), request_id: request_id.to_string() });
            Some(p)
        }) else {
            return;
        };
        if let Some(rt) = p.rt.upgrade() {
            rt.proc.respond(request_id, Ok(serde_json::to_value(answer).unwrap_or(Value::Null)));
        }
    }

    /// The user's answer on a login card.
    pub fn answer_login(&self, request_id: &str, answer: LoginAnswer) {
        let Some(p) = self.inner.with(|st, out| {
            let p = st.logins.remove(request_id)?;
            if answer == LoginAnswer::Session {
                if let Some(s) = st.sessions.get_mut(&p.session_id) {
                    s.approved_logins.insert(p.account.clone());
                }
            }
            out.push(AgentEvent::LoginResolved { session_id: p.session_id.clone(), request_id: request_id.to_string() });
            Some(p)
        }) else {
            return;
        };
        let _ = p.tx.send(answer);
    }

    pub fn meta_of(&self, session_id: &str) -> Option<SessionMeta> {
        self.inner.state.lock().unwrap().sessions.get(session_id).map(|s| s.meta.clone())
    }

    /// Ids of the open conversations.
    pub fn session_ids(&self) -> Vec<String> {
        self.inner.state.lock().unwrap().sessions.keys().cloned().collect()
    }

    pub async fn set_model(&self, session_id: &str, model: Option<String>) -> Result<()> {
        if let Some(rt) = self.rt_of(session_id)? {
            let mut req = json!({ "subtype": "set_model" });
            if let Some(m) = &model {
                req["model"] = json!(m);
            }
            rt.request(req).await?;
        }
        self.update(session_id, |s| {
            s.want.model = model.clone();
            if model.is_some() {
                s.meta.model = model;
            }
        })
    }

    pub async fn set_effort(&self, session_id: &str, effort: Option<EffortLevel>) -> Result<()> {
        if let Some(rt) = self.rt_of(session_id)? {
            rt.request(json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": effort } })).await?;
        }
        self.update(session_id, |s| {
            s.want.effort = effort;
            s.meta.effort = effort;
        })
    }

    /// Empty while the session is asleep or its CLI failed.
    pub async fn get_models(&self, session_id: &str) -> Result<Vec<ModelOption>> {
        let rt = self.awake(session_id)?;
        let Ok(init) = rt.init().await else { return Ok(vec![]) };
        let models = init["models"].as_array().cloned().unwrap_or_default();
        Ok(models
            .iter()
            .map(|m| ModelOption {
                value: m["value"].as_str().unwrap_or_default().into(),
                resolved: m["resolvedModel"].as_str().map(String::from),
                label: m["displayName"].as_str().unwrap_or_default().into(),
                description: m["description"].as_str().map(String::from),
                efforts: (m["supportsEffort"] == true).then(|| m["supportedEffortLevels"].as_array().into_iter().flatten().filter_map(|e| e.as_str().and_then(EffortLevel::parse)).collect()),
            })
            .collect())
    }

    /// Errors while asleep, so the composer asks again once the CLI is up.
    pub async fn get_commands(&self, session_id: &str) -> Result<Vec<SlashCommandInfo>> {
        let rt = self.awake(session_id)?;
        let latest = rt.latest_commands.lock().unwrap().clone();
        let cmds = match latest {
            Some(c) => c,
            None => match rt.init().await {
                Ok(init) => init["commands"].clone(),
                Err(_) => return Ok(vec![]),
            },
        };
        Ok(cmds
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| SlashCommandInfo {
                name: c["name"].as_str().unwrap_or_default().into(),
                description: c["description"].as_str().unwrap_or_default().into(),
                argument_hint: c["argumentHint"].as_str().unwrap_or_default().into(),
            })
            .collect())
    }

    pub async fn get_mcp_status(&self, session_id: &str) -> Result<Vec<McpServerInfo>> {
        let r = self.live(session_id)?.request(json!({ "subtype": "mcp_status" })).await?;
        Ok(r["mcpServers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| McpServerInfo {
                name: m["name"].as_str().unwrap_or_default().into(),
                status: m["status"].as_str().unwrap_or_default().into(),
                error: m["error"].as_str().map(String::from),
                scope: m["scope"].as_str().map(String::from),
                version: m["serverInfo"]["version"].as_str().map(String::from),
                url: m["config"]["url"].as_str().map(String::from),
                tools: m["tools"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str().map(String::from)).collect(),
            })
            .collect())
    }

    pub async fn reconnect_mcp(&self, session_id: &str, name: &str) -> Result<()> {
        self.live(session_id)?.request(json!({ "subtype": "mcp_reconnect", "serverName": name })).await.map(drop)
    }

    pub async fn toggle_mcp(&self, session_id: &str, name: &str, enabled: bool) -> Result<()> {
        self.live(session_id)?.request(json!({ "subtype": "mcp_toggle", "serverName": name, "enabled": enabled })).await.map(drop)
    }

    /// Replaces the app-added MCP servers of a live session.
    pub async fn set_mcp_servers(&self, session_id: &str, servers: McpServers) -> Result<()> {
        let rt = self.inner.with(|st, _| {
            let s = must(st, session_id)?;
            s.want.mcp_servers = Some(servers.clone());
            Ok::<_, anyhow::Error>(s.rt.clone())
        })?;
        let Some(rt) = rt else { return Ok(()) };
        let mut all = to_mcp_config(Some(&servers));
        all.insert(mcp::SERVER_NAME.into(), json!({ "type": "sdk", "name": mcp::SERVER_NAME }));
        let r = rt.request(json!({ "subtype": "mcp_set_servers", "servers": all })).await?;
        let failed: Vec<String> = r["errors"].as_object().into_iter().flatten().map(|(n, e)| format!("{n}: {}", e.as_str().map(String::from).unwrap_or_else(|| e.to_string()))).collect();
        if !failed.is_empty() {
            bail!("{}", failed.join("; "));
        }
        Ok(())
    }

    pub async fn stop_task(&self, session_id: &str, task_id: &str) -> Result<()> {
        if let Some(rt) = self.rt_of(session_id)? {
            rt.request(json!({ "subtype": "stop_task", "task_id": task_id })).await?;
        }
        Ok(())
    }

    pub async fn set_thinking(&self, session_id: &str, enabled: bool) -> Result<()> {
        if let Some(rt) = self.rt_of(session_id)? {
            let tokens = if enabled { Value::Null } else { json!(0) };
            rt.request(json!({ "subtype": "set_max_thinking_tokens", "max_thinking_tokens": tokens })).await?;
        }
        self.update(session_id, |s| s.meta.thinking_off = !enabled)
    }

    pub async fn set_fast_mode(&self, session_id: &str, enabled: bool) -> Result<()> {
        if let Some(rt) = self.rt_of(session_id)? {
            rt.request(json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": enabled } })).await?;
        }
        self.update(session_id, |s| {
            s.want.fast_mode = Some(enabled);
            s.meta.fast_mode = enabled;
        })
    }

    pub async fn get_usage(&self, session_id: &str) -> Result<UsageInfo> {
        let rt = self.live(session_id)?;
        let (init, usage) = tokio::join!(rt.init(), rt.request(json!({ "subtype": "get_usage" })));
        let account = init.ok().map(|i| i["account"].clone()).unwrap_or(Value::Null);
        let usage = usage.unwrap_or(Value::Null);
        let rl = &usage["rate_limits"];
        let week = t("7 dana");
        let windows = [
            (t("5 sati"), &rl["five_hour"]),
            (week.clone(), &rl["seven_day"]),
            (format!("{week} · Opus"), &rl["seven_day_opus"]),
            (format!("{week} · Sonnet"), &rl["seven_day_sonnet"]),
        ];
        let extra = &rl["extra_usage"];
        Ok(UsageInfo {
            email: account["email"].as_str().map(String::from),
            organization: account["organization"].as_str().map(String::from),
            subscription: account["subscriptionType"].as_str().or(usage["subscription_type"].as_str()).map(String::from),
            limits: windows
                .into_iter()
                .filter_map(|(label, w)| {
                    let u = w["utilization"].as_f64()?;
                    Some(UsageLimit { label, percent: u.round().max(0.0) as u32, resets_at: w["resets_at"].as_str().map(String::from) })
                })
                .collect(),
            extra: (extra["is_enabled"] == true).then(|| ExtraUsage { used: extra["used_credits"].as_f64(), limit: extra["monthly_limit"].as_f64(), currency: extra["currency"].as_str().map(String::from) }),
            lines_added: usage["session"]["total_lines_added"].as_u64().unwrap_or(0),
            lines_removed: usage["session"]["total_lines_removed"].as_u64().unwrap_or(0),
        })
    }

    /// Renames an open session (and its transcript once it exists).
    pub async fn rename_session(&self, session_id: &str, title: &str) -> Result<()> {
        let title = title.trim().to_string();
        if title.is_empty() {
            return Ok(());
        }
        let stored = self.inner.with(|st, out| {
            let s = must(st, session_id)?;
            s.meta.title = title.clone();
            s.custom_title = true;
            out.push(meta_event(s));
            Ok::<_, anyhow::Error>(s.meta.sdk_session_id.clone().map(|id| (id, s.meta.cwd.clone())))
        })?;
        if let Some((sdk, cwd)) = stored {
            blocking(move || mymux_store::transcripts::rename_session(&sdk, &title, Some(&cwd))).await??;
        }
        Ok(())
    }

    /// Copies the conversation into a new transcript; None means there was nothing before the message.
    pub async fn fork(&self, session_id: &str, opts: ForkOptions) -> Result<Option<String>> {
        let (sdk, cwd) = self.inner.with(|st, _| {
            let s = must(st, session_id)?;
            Ok::<_, anyhow::Error>((s.meta.sdk_session_id.clone(), s.meta.cwd.clone()))
        })?;
        let Some(sdk) = sdk else { return Ok(None) };
        let mut up_to = None;
        if opts.before_uuid.is_some() || opts.before_text.is_some() {
            let (s2, c2) = (sdk.clone(), cwd.clone());
            let msgs = blocking(move || mymux_store::transcripts::session_messages(&s2, Some(&c2))).await??;
            let Some(i) = fork_point(&msgs, opts.before_uuid.as_deref(), opts.before_text.as_deref()) else {
                bail!("{}", t("Poruka nije pronađena u transkriptu"));
            };
            if i == 0 {
                return Ok(None);
            }
            up_to = msgs[i - 1].uuid.clone();
        }
        let title = opts.title;
        let id = blocking(move || mymux_store::transcripts::fork_session(&sdk, Some(&cwd), up_to.as_deref(), title.as_deref())).await??;
        Ok(Some(id))
    }

    pub async fn rewind_files(&self, session_id: &str, user_message_uuid: &str, dry_run: bool) -> Result<RewindResult> {
        let r = self.live(session_id)?.request(json!({ "subtype": "rewind_files", "user_message_id": user_message_uuid, "dry_run": dry_run })).await?;
        Ok(serde_json::from_value(r).unwrap_or_default())
    }

    /// Returns the claude.ai link when enabled, None when disabled.
    pub async fn set_remote_control(&self, session_id: &str, enabled: bool) -> Result<Option<String>> {
        let rt = self.live(session_id)?;
        let title = self.meta_of(session_id).map(|m| m.title).unwrap_or_default();
        let mut req = json!({ "subtype": "remote_control", "enabled": enabled });
        if title != DEFAULT_TITLE {
            req["name"] = json!(title);
        }
        let res = rt.request(req).await?;
        let url = res["session_url"].as_str().map(String::from);
        if enabled && url.is_none() {
            bail!("{}", t("Remote Control nije vratio poveznicu"));
        }
        let url = if enabled { url } else { None };
        self.update(session_id, |s| s.meta.remote_url = url.clone())?;
        Ok(url)
    }

    fn update(&self, session_id: &str, f: impl FnOnce(&mut Session)) -> Result<()> {
        self.inner.with(|st, out| {
            let s = must(st, session_id)?;
            f(s);
            out.push(meta_event(s));
            Ok(())
        })
    }

    fn rt_of(&self, session_id: &str) -> Result<Option<Arc<Runtime>>> {
        self.inner.with(|st, _| Ok(must(st, session_id)?.rt.clone()))
    }

    /// The session's CLI, woken up if needed (for things the user asked for explicitly).
    fn live(&self, session_id: &str) -> Result<Arc<Runtime>> {
        self.inner.with(|st, out| {
            must(st, session_id)?;
            ensure(&self.inner, st, session_id, out)
        })
    }

    fn awake(&self, session_id: &str) -> Result<Arc<Runtime>> {
        self.rt_of(session_id)?.ok_or_else(|| anyhow!(t("Sesija miruje")))
    }
}

/// Index of the user message a fork stops before: by uuid, else the last user prompt with that text.
fn fork_point(msgs: &[HistoryMessage], uuid: Option<&str>, text: Option<&str>) -> Option<usize> {
    if let Some(u) = uuid {
        if let Some(i) = msgs.iter().position(|m| m.uuid.as_deref() == Some(u)) {
            return Some(i);
        }
    }
    let want = text?.trim();
    msgs.iter().rposition(|m| m.kind == "user" && prompt_text(&m.message["content"]).trim() == want)
}

/// Runs a store call off the async threads; a panic becomes an error instead of killing the caller.
async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Result<R> {
    tokio::task::spawn_blocking(f).await.map_err(|e| anyhow!("{e}"))
}

fn failed_start(st: &mut State, id: &str, e: anyhow::Error, out: &mut Out) {
    out.push(AgentEvent::Error { session_id: id.to_string(), error: e.to_string() });
    if let Some(s) = st.sessions.get_mut(id) {
        s.meta.ended = true;
        s.meta.asleep = true;
        out.push(meta_event(s));
    }
}

/// Drops permission and elicitation requests of finished work, reporting each as resolved.
fn drop_pending(st: &mut State, matches: impl Fn(&str) -> bool, out: &mut Out) {
    let perms: Vec<String> = st.permissions.iter().filter(|(_, p)| matches(&p.session_id)).map(|(k, _)| k.clone()).collect();
    for k in perms {
        if let Some(p) = st.permissions.remove(&k) {
            if let Some(rt) = p.rt.upgrade() {
                rt.proc.respond(&p.cli_request_id, Ok(deny(t("Zahtjev prekinut"), &p.tool_use_id)));
            }
            out.push(AgentEvent::PermissionResolved { session_id: p.session_id, request_id: k });
        }
    }
    let elics: Vec<String> = st.elicitations.iter().filter(|(_, p)| matches(&p.session_id)).map(|(k, _)| k.clone()).collect();
    for k in elics {
        if let Some(p) = st.elicitations.remove(&k) {
            out.push(AgentEvent::ElicitationResolved { session_id: p.session_id, request_id: k });
        }
    }
    drop_logins(st, |p| matches(&p.session_id), out);
}

/// Turns down waiting sign-ins (the tool hears Deny when the sender is dropped).
fn drop_logins(st: &mut State, matches: impl Fn(&PendingLogin) -> bool, out: &mut Out) {
    let keys: Vec<String> = st.logins.iter().filter(|(_, p)| matches(p)).map(|(k, _)| k.clone()).collect();
    for k in keys {
        if let Some(p) = st.logins.remove(&k) {
            out.push(AgentEvent::LoginResolved { session_id: p.session_id, request_id: k });
        }
    }
}

/// The session's CLI process, started if it is asleep.
fn ensure(inner: &Arc<Inner>, st: &mut State, id: &str, out: &mut Out) -> Result<Arc<Runtime>> {
    let s = must(st, id)?;
    if let Some(rt) = &s.rt {
        return Ok(rt.clone());
    }
    let rt = start(inner, st, &st.sessions[id])?;
    let s = must(st, id)?;
    s.rt = Some(rt.clone());
    s.meta.asleep = false;
    s.meta.ended = false;
    s.last_active = Instant::now();
    schedule_idle(inner, s);
    out.push(meta_event(s));
    Ok(rt)
}

fn start(inner: &Arc<Inner>, st: &State, s: &Session) -> Result<Arc<Runtime>> {
    let id = s.meta.id.clone();
    let events = inner.events.clone();
    let sid = id.clone();
    let on_activity = Arc::new(move || events.send(AgentEvent::BrowserActivity { session_id: sid.clone() }));
    static OWNERS: AtomicU64 = AtomicU64::new(1);
    let owner = OWNERS.fetch_add(1, Ordering::Relaxed);
    let approver = Arc::new(LoginCard { inner: Arc::downgrade(inner), session_id: id.clone(), owner });
    let browser = BrowserTools::new(&id, inner.browser.clone(), on_activity, approver);
    for name in &s.approved_logins {
        browser.approve_for_session(name);
    }
    let role = s.meta.team.clone();
    let mut append = system_prompt_append();
    if let Some(r) = &role {
        append = format!("{append}

{}", team::prompt_for(st, r, inner.max_workers.load(Ordering::Relaxed)));
    }
    let tools = Arc::new(SessionTools { inner: Arc::downgrade(inner), session_id: id.clone(), owner, browser, role });
    let opts = CliOptions {
        cwd: s.meta.cwd.clone(),
        resume: s.meta.sdk_session_id.clone(),
        permission_mode: s.meta.permission_mode.clone(),
        model: s.want.model.clone(),
        effort: s.want.effort.map(|e| e.as_str().to_string()),
        mcp_servers: to_mcp_config(s.want.mcp_servers.as_ref()),
        sdk_mcp_servers: vec![mcp::SERVER_NAME.into()],
        append_system_prompt: Some(append),
        prompt_suggestions: true,
        // The UI stops background tasks one by one, so Stop only ends the current turn.
        per_task_stop_affordance: true,
        // Lets "Vrati datoteke" restore files to their state at an earlier prompt.
        file_checkpointing: true,
    };
    let (proc, rx, init_reply) = CliProcess::spawn(&opts)?;
    let (init_tx, init_rx) = watch::channel(None);
    inner.handle.spawn(async move {
        let r = match init_reply.await {
            Ok(r) => r,
            Err(_) => Err(t("Claude Code proces je završio")),
        };
        if let Err(e) = &r {
            tracing::warn!("initialize failed: {e}");
        }
        let _ = init_tx.send(Some(r));
    });
    // Choices made while asleep (or before a restart) that are not start options.
    if s.meta.thinking_off {
        drop(proc.start_request(json!({ "subtype": "set_max_thinking_tokens", "max_thinking_tokens": 0 })));
    }
    if let Some(fast) = s.want.fast_mode {
        drop(proc.start_request(json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": fast } })));
    }
    let rt = Arc::new(Runtime { proc, init: init_rx, latest_commands: Mutex::default(), tools });
    inner.handle.spawn(pump(inner.clone(), id, rt.clone(), rx));
    Ok(rt)
}

fn schedule_idle(inner: &Arc<Inner>, s: &mut Session) {
    if let Some(h) = s.idle.take() {
        h.abort();
    }
    if s.rt.is_none() {
        return;
    }
    let idle = idle_time();
    let wait = (s.last_active + idle).saturating_duration_since(Instant::now()).max(Duration::from_secs(1));
    let (inner2, id) = (inner.clone(), s.meta.id.clone());
    s.idle = Some(inner.handle.spawn(async move {
        tokio::time::sleep(wait).await;
        let inner = inner2;
        inner.with(|st, out| {
            let Some(s) = st.sessions.get(&id) else { return };
            if s.rt.is_none() {
                return;
            }
            let free = can_sleep(st, s);
            let s = st.sessions.get_mut(&id).unwrap();
            // This task is finishing; it must not abort itself when rescheduling.
            s.idle = None;
            if s.last_active.elapsed() >= idle && free {
                sleep(s, out);
                return;
            }
            // Busy (or recently active): the idle time counts from when it is free again.
            if !free {
                s.last_active = Instant::now();
            }
            schedule_idle(&inner, s);
        });
    }));
}

/// Stops the CLI process; the conversation stays open and resumes on the next prompt.
fn sleep(s: &mut Session, out: &mut Out) {
    let Some(rt) = s.rt.take() else { return };
    if let Some(h) = s.idle.take() {
        h.abort();
    }
    s.meta.asleep = true;
    s.meta.running = false;
    s.meta.suggestion = None;
    rt.proc.close();
    out.push(meta_event(s));
}

fn dispatch(inner: &Arc<Inner>, st: &mut State, id: &str, text: &str, images: Vec<ImageAttachment>, out: &mut Out) -> Result<()> {
    let rt = ensure(inner, st, id, out)?;
    let s = must(st, id)?;
    s.last_active = Instant::now();
    if s.meta.title == DEFAULT_TITLE && !s.custom_title && !text.starts_with('/') {
        let t = title_from(text);
        s.meta.title = if t.is_empty() { mymux_core::t("Slika") } else { t };
    }
    let content = if images.is_empty() {
        json!(text)
    } else {
        let mut blocks: Vec<Value> = images.iter().map(|i| json!({ "type": "image", "source": { "type": "base64", "media_type": i.media_type, "data": i.data } })).collect();
        if !text.is_empty() {
            blocks.push(json!({ "type": "text", "text": text }));
        }
        Value::Array(blocks)
    };
    s.meta.running = true;
    s.meta.suggestion = None;
    out.push(meta_event(s));
    // Our own uuid lets the UI address this prompt later (fork, rewind).
    let uuid = uuid::Uuid::new_v4().to_string();
    let msg = json!({ "type": "user", "message": { "role": "user", "content": content }, "parent_tool_use_id": null, "uuid": uuid });
    // The CLI's replay of this prompt is skipped, so the UI learns about it from here.
    out.push(AgentEvent::Message { session_id: id.to_string(), msg: msg.clone() });
    s.sent.insert(uuid);
    rt.proc.send(&msg)
}

async fn pump(inner: Arc<Inner>, id: String, rt: Arc<Runtime>, mut rx: mpsc::UnboundedReceiver<crate::process::Incoming>) {
    use crate::process::Incoming;
    let mut exit_error = None;
    while let Some(inc) = rx.recv().await {
        match inc {
            Incoming::Message(msg) => on_message(&inner, &id, &rt, msg),
            Incoming::ControlRequest { request_id, request } => on_control(&inner, &id, &rt, request_id, request),
            Incoming::ControlCancel { request_id } => on_cancel(&inner, &rt, &request_id),
            Incoming::Exited(e) => {
                exit_error = e;
                break;
            }
        }
    }
    inner.with(|st, out| {
        let weak = Arc::downgrade(&rt);
        let perms: Vec<String> = st.permissions.iter().filter(|(_, p)| same(&p.rt, &rt)).map(|(k, _)| k.clone()).collect();
        for k in perms {
            if let Some(p) = st.permissions.remove(&k) {
                out.push(AgentEvent::PermissionResolved { session_id: p.session_id, request_id: k });
            }
        }
        let elics: Vec<String> = st.elicitations.iter().filter(|(_, p)| Weak::ptr_eq(&p.rt, &weak)).map(|(k, _)| k.clone()).collect();
        for k in elics {
            if let Some(p) = st.elicitations.remove(&k) {
                out.push(AgentEvent::ElicitationResolved { session_id: p.session_id, request_id: k });
            }
        }
        drop_logins(st, |p| p.owner == rt.tools.owner, out);
        if let Some(e) = exit_error {
            out.push(AgentEvent::Error { session_id: id.clone(), error: e });
        }
        // Put to sleep on purpose (or closed): that was already reported, and a newer process may own the state now.
        let Some(s) = st.sessions.get_mut(&id) else { return };
        if !s.rt.as_ref().is_some_and(|r| Arc::ptr_eq(r, &rt)) {
            return;
        }
        s.rt = None;
        if let Some(h) = s.idle.take() {
            h.abort();
        }
        s.meta.ended = true;
        s.meta.running = false;
        s.meta.compacting = false;
        s.meta.remote_url = None;
        out.push(meta_event(s));
    });
}

fn on_message(inner: &Arc<Inner>, id: &str, rt: &Arc<Runtime>, msg: Value) {
    if std::env::var_os("MYMUX_DEBUG").is_some() {
        tracing::info!("{}", debug_line(&msg));
    }
    if msg["type"] == "system" && msg["subtype"] == "commands_changed" && msg["commands"].is_array() {
        *rt.latest_commands.lock().unwrap() = Some(msg["commands"].clone());
    }
    inner.with(|st, out| {
        let Some(s) = st.sessions.get_mut(id) else { return };
        if !s.rt.as_ref().is_some_and(|r| Arc::ptr_eq(r, rt)) {
            return;
        }
        s.last_active = Instant::now();
        if msg["type"] == "user" && msg["isReplay"] == true {
            // Our own prompts were shown when sent; the rest came in over Remote Control.
            if msg["uuid"].as_str().is_some_and(|u| s.sent.remove(u)) {
                return;
            }
            let text = prompt_text(&msg["message"]["content"]);
            let text = text.trim();
            if msg["isSynthetic"] != true && !text.is_empty() && !text.starts_with('<') {
                if s.meta.title == DEFAULT_TITLE && !s.custom_title {
                    s.meta.title = title_from(text);
                }
                s.meta.running = true;
                out.push(meta_event(s));
            }
        }
        handle(inner, s, rt, &msg, out);
        out.push(AgentEvent::Message { session_id: id.to_string(), msg });
        team::sync(st, id, out);
    });
}

/// Session meta updates carried by CLI messages.
fn handle(inner: &Arc<Inner>, s: &mut Session, rt: &Arc<Runtime>, msg: &Value, out: &mut Out) {
    let mut changed = false;
    let ty = msg["type"].as_str().unwrap_or_default();
    let sub = msg["subtype"].as_str().unwrap_or_default();
    if let Some(sid) = msg["session_id"].as_str().filter(|x| !x.is_empty()) {
        if s.meta.sdk_session_id.as_deref() != Some(sid) {
            s.meta.sdk_session_id = Some(sid.to_string());
            changed = true;
            // A title chosen before the transcript existed could not be stored until now.
            if s.custom_title {
                let (sid, title, cwd) = (sid.to_string(), s.meta.title.clone(), s.meta.cwd.clone());
                drop(tokio::task::spawn_blocking(move || mymux_store::transcripts::rename_session(&sid, &title, Some(&cwd))));
            }
        }
    }
    match (ty, sub) {
        ("system", "init") => {
            s.meta.model = msg["model"].as_str().map(String::from);
            if let Some(m) = msg["permissionMode"].as_str() {
                s.meta.permission_mode = m.to_string();
            }
            if let Some(e) = msg["effort"].as_str().and_then(EffortLevel::parse) {
                s.meta.effort = Some(e);
            }
            if let Some(f) = msg["fast_mode_state"].as_str() {
                s.meta.fast_mode = f != "off";
            }
            changed = true;
        }
        ("prompt_suggestion", _) => {
            s.meta.suggestion = msg["suggestion"].as_str().map(String::from);
            changed = true;
        }
        ("system", "background_tasks_changed") => {
            s.meta.tasks = msg["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|t| t["ambient"] != true)
                .map(|t| BackgroundTask {
                    id: t["task_id"].as_str().unwrap_or_default().into(),
                    kind: t["subagent_type"].as_str().or(t["task_type"].as_str()).unwrap_or_default().into(),
                    description: t["description"].as_str().unwrap_or_default().into(),
                })
                .collect();
            changed = true;
        }
        ("rate_limit_event", _) => {
            let r = &msg["rate_limit_info"];
            s.meta.rate_limit = Some(RateLimitInfo {
                status: r["status"].as_str().unwrap_or_default().into(),
                kind: r["rateLimitType"].as_str().map(String::from),
                utilization: r["utilization"].as_f64(),
                resets_at: r["resetsAt"].as_f64().map(|v| v as i64),
            });
            changed = true;
        }
        ("system", "status") => {
            if let Some(m) = msg["permissionMode"].as_str() {
                s.meta.permission_mode = m.to_string();
            }
            s.meta.compacting = msg["status"] == "compacting";
            changed = true;
        }
        ("result", _) => {
            s.meta.cost_usd = msg["total_cost_usd"].as_f64();
            // A message steered in mid-turn gets a turn of its own; the session is not idle yet.
            let more = msg["queued_turn_count"].as_u64().unwrap_or(0) > 0;
            if !more {
                s.meta.running = false;
                let next = if s.interrupted || s.queue.is_empty() { None } else { Some(s.queue.remove(0)) };
                s.interrupted = false;
                if let Some(next) = next {
                    s.sync_queue();
                    let (inner2, id) = (inner.clone(), s.meta.id.clone());
                    inner.handle.spawn(async move {
                        inner2.with(|st, out| {
                            if !st.sessions.contains_key(&id) {
                                return;
                            }
                            if let Err(e) = dispatch(&inner2, st, &id, &next.text, next.images, out) {
                                out.push(AgentEvent::Error { session_id: id.clone(), error: e.to_string() });
                            }
                        })
                    });
                }
            }
            changed = true;
            refresh_context(inner, &s.meta.id, rt);
        }
        _ => {}
    }
    if changed {
        out.push(meta_event(s));
    }
}

fn refresh_context(inner: &Arc<Inner>, id: &str, rt: &Arc<Runtime>) {
    let (inner2, id, rt) = (inner.clone(), id.to_string(), rt.clone());
    inner.handle.spawn(async move {
        // Older CLIs and ended sessions just keep the last value.
        let Ok(u) = rt.request(json!({ "subtype": "get_context_usage" })).await else { return };
        let total = u["totalTokens"].as_u64().unwrap_or(0);
        let max = u["rawMaxTokens"].as_u64().filter(|m| *m > 0).or(u["maxTokens"].as_u64()).unwrap_or(0);
        if max == 0 {
            return;
        }
        inner2.with(|st, out| {
            let Some(s) = st.sessions.get_mut(&id) else { return };
            s.meta.context = Some(ContextInfo { tokens: total, max, percentage: ((total as f64 / max as f64) * 100.0).round() as u32 });
            out.push(meta_event(s));
        });
    });
}

fn on_control(inner: &Arc<Inner>, id: &str, rt: &Arc<Runtime>, request_id: String, req: Value) {
    let sub = req["subtype"].as_str().unwrap_or_default();
    match sub {
        "can_use_tool" => {
            let tool = req["tool_name"].as_str().unwrap_or_default().to_string();
            let input = if req["input"].is_object() { req["input"].clone() } else { json!({}) };
            let tool_use_id = req.get("tool_use_id").cloned().filter(|v| !v.is_null());
            // The app's own browser tools never need approval; sending work to another session does.
            if tool.starts_with("mcp__mymux__") && tool != "mcp__mymux__session_send" {
                rt.proc.respond(&request_id, Ok(allow(input, None, &tool_use_id)));
                return;
            }
            let ours = uuid::Uuid::new_v4().to_string();
            inner.with(|st, out| {
                st.permissions.insert(ours.clone(), PendingPermission { session_id: id.to_string(), cli_request_id: request_id, rt: Arc::downgrade(rt), input: input.clone(), tool_use_id });
                out.push(AgentEvent::Permission(PermissionRequest {
                    request_id: ours.clone(),
                    session_id: id.to_string(),
                    tool_name: tool,
                    input,
                    suggestions: req["permission_suggestions"].as_array().cloned(),
                    blocked_path: req["blocked_path"].as_str().map(String::from),
                }));
            });
            // Dev aid: answers every prompt by itself after a delay.
            if let Some(mode) = std::env::var("MYMUX_AUTOANSWER").ok().filter(|m| !m.is_empty()) {
                let delay = std::env::var("MYMUX_AUTOANSWER_DELAY").ok().and_then(|d| d.parse().ok()).unwrap_or(2500);
                let mgr = AgentManager { inner: inner.clone() };
                inner.handle.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    let answer = if mode == "deny" { PermissionAnswer::Deny { message: None } } else { PermissionAnswer::Allow { updated_permissions: None, updated_input: None } };
                    mgr.answer_permission(&ours, answer);
                });
            }
        }
        "elicitation" => inner.with(|st, out| {
            st.elicitations.insert(request_id.clone(), PendingElicitation { session_id: id.to_string(), rt: Arc::downgrade(rt) });
            out.push(AgentEvent::Elicitation(ElicitationRequest {
                request_id,
                session_id: id.to_string(),
                server_name: req["mcp_server_name"].as_str().unwrap_or_default().into(),
                message: req["message"].as_str().unwrap_or_default().into(),
                mode: if req["mode"] == "url" { "url".into() } else { "form".into() },
                url: req["url"].as_str().map(String::from),
                schema: req.get("requested_schema").cloned().filter(|v| !v.is_null()),
            }));
        }),
        "mcp_message" => {
            let server = req["server_name"].as_str().unwrap_or_default();
            if server != mcp::SERVER_NAME {
                rt.proc.respond(&request_id, Err(format!("SDK MCP server not found: {server}")));
                return;
            }
            let message = req["message"].clone();
            let rt = rt.clone();
            inner.handle.spawn(async move {
                let tools = rt.tools.clone();
                let m = message.clone();
                // A tool that panics still gets an answer, or the CLI would wait for it forever.
                let resp = match tokio::spawn(async move { mcp::handle(&*tools, &m).await }).await {
                    Ok(v) => v,
                    Err(e) => json!({ "mcp_response": { "jsonrpc": "2.0", "id": message["id"], "result": { "content": [{ "type": "text", "text": e.to_string() }], "isError": true } } }),
                };
                rt.proc.respond(&request_id, Ok(resp));
            });
        }
        "hook_callback" => rt.proc.respond(&request_id, Err(format!("No hook callback found for ID: {}", req["callback_id"].as_str().unwrap_or_default()))),
        _ => rt.proc.respond(&request_id, Err(format!("Unsupported control request subtype: {sub}"))),
    }
}

/// The CLI gave up on a request (turn interrupted): a pending permission is denied, an elicitation dropped.
fn on_cancel(inner: &Arc<Inner>, rt: &Arc<Runtime>, cli_id: &str) {
    inner.with(|st, out| {
        let key = st.permissions.iter().find(|(_, p)| p.cli_request_id == cli_id && same(&p.rt, rt)).map(|(k, _)| k.clone());
        if let Some(p) = key.and_then(|k| st.permissions.remove_entry(&k)) {
            rt.proc.respond(cli_id, Ok(deny(t("Zahtjev prekinut"), &p.1.tool_use_id)));
            out.push(AgentEvent::PermissionResolved { session_id: p.1.session_id, request_id: p.0 });
        }
        if st.elicitations.get(cli_id).is_some_and(|p| same(&p.rt, rt)) {
            if let Some(p) = st.elicitations.remove(cli_id) {
                out.push(AgentEvent::ElicitationResolved { session_id: p.session_id, request_id: cli_id.to_string() });
            }
        }
    })
}

/// The mymux MCP server of one session: the browser tools plus the tools that reach other conversations.
/// Listing is free; sending goes through the normal permission prompt.
struct SessionTools {
    inner: Weak<Inner>,
    session_id: String,
    /// Tells this process's pending sign-ins apart from those of a later one.
    owner: u64,
    browser: BrowserTools,
    /// Lead or worker: decides which team tools it has.
    role: Option<mymux_core::team::TeamRole>,
}

/// Asks through the chat: a `Login` event shows the card, `answer_login` replies.
struct LoginCard {
    inner: Weak<Inner>,
    session_id: String,
    owner: u64,
}

#[async_trait]
impl LoginApprover for LoginCard {
    async fn ask(&self, account: &LoginAccount, url: &str) -> LoginAnswer {
        let Some(inner) = self.inner.upgrade() else { return LoginAnswer::Deny };
        let (tx, rx) = oneshot::channel();
        let request_id = uuid::Uuid::new_v4().to_string();
        inner.with(|st, out| {
            st.logins.insert(request_id.clone(), PendingLogin { session_id: self.session_id.clone(), account: account.name.clone(), owner: self.owner, tx });
            out.push(AgentEvent::Login(LoginRequest { request_id: request_id.clone(), session_id: self.session_id.clone(), account: account.clone(), url: url.to_string() }));
        });
        drop(inner);
        rx.await.unwrap_or(LoginAnswer::Deny)
    }
}

#[async_trait]
impl ToolServer for SessionTools {
    fn tools(&self) -> Vec<ToolDef> {
        let mut v = BrowserTools::defs();
        v.push(ToolDef { name: "session_list", description: t("Popis drugih razgovora otvorenih u aplikaciji: id, naslov, radna mapa i stanje."), input_schema: mcp::object(&[]) });
        v.push(ToolDef {
            name: "session_send",
            description: t("Pošalji poruku drugom razgovoru (id iz session_list). Ako taj razgovor trenutno radi, poruka čeka u njegovom redu. Odgovor ne stiže automatski: zamoli primatelja da ti odgovori istim alatom ako ga trebaš."),
            input_schema: mcp::object(&[("id", json!({ "type": "string" }), true), ("message", json!({ "type": "string", "minLength": 1 }), true)]),
        });
        match &self.role {
            Some(r) if r.is_lead() => v.extend(team::lead_defs()),
            Some(_) => v.extend(team::worker_defs()),
            None => {}
        }
        v
    }

    async fn call(&self, name: &str, args: Value) -> ToolResult {
        if let Some(r) = self.browser.call(name, &args).await {
            return r;
        }
        let inner = self.inner.upgrade().ok_or_else(|| anyhow!(t("Sesija miruje")))?;
        let me = self.session_id.as_str();
        if let Some(role) = &self.role {
            if let Some(r) = team::call(&inner, me, role, name, &args).await {
                return r;
            }
        }
        match name {
            "session_list" => {
                let rows: Vec<String> = inner.with(|st, _| {
                    let mut v: Vec<&Session> = st.sessions.values().filter(|s| s.meta.id != me && !s.meta.ended).collect();
                    v.sort_by_key(|s| s.meta.created_at);
                    v.iter()
                        .map(|s| format!("[{}] \"{}\" · {} · {}", s.meta.id, s.meta.title, s.meta.cwd, if s.meta.running { t("radi") } else { t("slobodan") }))
                        .collect()
                });
                Ok(text(if rows.is_empty() { t("Nema drugih otvorenih razgovora.") } else { rows.join("\n") }))
            }
            "session_send" => {
                let target = args["id"].as_str().unwrap_or_default();
                let found = inner.with(|st, _| {
                    let title = st.sessions.get(target).filter(|s| !s.meta.ended && target != me).map(|s| s.meta.title.clone());
                    let own = st.sessions.get(me).map(|s| s.meta.title.clone()).unwrap_or_else(|| me.to_string());
                    title.map(|t| (t, own))
                });
                let Some((title, own)) = found else { return Ok(text(t("Razgovor s tim id-em nije otvoren."))) };
                let header = tv("[Poruka iz razgovora \"{title}\", id {id}]", &[("title", &own), ("id", &me)]);
                AgentManager { inner }.send(target, &format!("{header}\n\n{}", args["message"].as_str().unwrap_or_default()), vec![], false)?;
                Ok(text(tv("Poslano razgovoru \"{title}\".", &[("title", &title)])))
            }
            _ => bail!("Tool {name} not found"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_the_typescript_rule() {
        assert_eq!(title_from("Hello\n\n  world"), "Hello world");
        assert_eq!(title_from(&"x".repeat(80)).chars().count(), 60);
        assert_eq!(title_from("čćž đš"), "čćž đš");
        assert_eq!(title_from(""), "");
        assert_eq!(title_from("  hi  "), " hi ");
    }

    #[test]
    fn prompt_text_reads_strings_and_blocks() {
        assert_eq!(prompt_text(&json!("hi")), "hi");
        assert_eq!(prompt_text(&json!([{ "type": "image" }, { "type": "text", "text": "a" }, { "type": "text", "text": "b" }])), "a\nb");
        assert_eq!(prompt_text(&json!(null)), "");
    }

    #[test]
    fn permission_answers_have_the_sdk_shape() {
        let id = Some(json!("tu1"));
        assert_eq!(allow(json!({ "a": 1 }), None, &id), json!({ "behavior": "allow", "updatedInput": { "a": 1 }, "toolUseID": "tu1" }));
        assert_eq!(deny("no".into(), &None), json!({ "behavior": "deny", "message": "no" }));
        assert_eq!(allow(json!({}), Some(vec![json!({ "type": "addRules" })]), &None)["updatedPermissions"][0]["type"], "addRules");
    }

    #[test]
    fn mcp_config_skips_our_own_server() {
        let mut m = McpServers::new();
        m.insert("mymux".into(), McpServerSpec::Http { url: "x".into() });
        m.insert("fs".into(), McpServerSpec::Stdio { command: "npx".into(), args: vec!["a".into()] });
        let c = to_mcp_config(Some(&m));
        assert_eq!(Value::Object(c), json!({ "fs": { "type": "stdio", "command": "npx", "args": ["a"] } }));
    }

    #[test]
    fn fork_point_by_uuid_then_text() {
        let m = |kind: &str, uuid: &str, text: &str| HistoryMessage { kind: kind.into(), uuid: Some(uuid.into()), message: json!({ "content": text }), parent_tool_use_id: None, timestamp: None };
        let msgs = vec![m("user", "u1", "first"), m("assistant", "a1", "ok"), m("user", "u2", "second"), m("user", "u3", "second")];
        assert_eq!(fork_point(&msgs, Some("u2"), None), Some(2));
        assert_eq!(fork_point(&msgs, Some("zz"), Some(" second ")), Some(3));
        assert_eq!(fork_point(&msgs, None, Some("nope")), None);
    }
}
