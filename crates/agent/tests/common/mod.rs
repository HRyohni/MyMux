#![allow(dead_code)]

use anyhow::Result;
use async_trait::async_trait;
use mymux_agent::AgentManager;
use mymux_core::types::*;
use mymux_core::debug_log::{ConsoleEntry, DebugLog, NetworkFailure};
use mymux_core::{AgentEvent, BrowserHost, EventSender};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

/// A browser panel with one fixed page; records the DevTools calls it gets.
#[derive(Default)]
pub struct FakeBrowser {
    pub cdp_calls: Mutex<Vec<String>>,
    pub debug_clears: Mutex<Vec<bool>>,
}

#[async_trait]
impl BrowserHost for FakeBrowser {
    async fn navigate(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    async fn open_file(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    async fn wait_settled(&self, _: &str, _: u64) {}
    async fn state(&self, session_id: &str) -> Option<BrowserState> {
        Some(BrowserState {
            session_id: session_id.into(),
            url: "https://example.com/".into(),
            title: "Example".into(),
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            tabs: vec![],
            active_tab: "t1".into(),
            zoom: 1.0,
            picking: false,
            login_form: false,
        })
    }
    async fn eval(&self, _: &str, js: &str) -> Result<Value> {
        Ok(if js.contains("data-mymux-ref', ref") { json!("[e1] link \"More\" -> https://example.com/more") } else { json!("- heading \"Example\" [level=1]") })
    }
    async fn cdp(&self, _: &str, method: &str, _: Value) -> Result<Value> {
        self.cdp_calls.lock().unwrap().push(method.into());
        Ok(json!({ "data": "AAAA" }))
    }
    async fn back(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn new_tab(&self, _: &str, _: Option<&str>) -> Result<String> {
        Ok("t2".into())
    }
    async fn select_tab(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    async fn close_tab(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    async fn tab_list(&self, _: &str) -> Vec<TabInfo> {
        vec![TabInfo { id: "t1".into(), title: "Example".into(), url: "https://example.com/".into(), active: true }]
    }
    async fn debug_log(&self, _: &str, clear: bool) -> Result<DebugLog> {
        self.debug_clears.lock().unwrap().push(clear);
        Ok(DebugLog {
            url: "https://example.com/".into(),
            title: "Example".into(),
            console: vec![ConsoleEntry { level: "error".into(), text: "boom".into(), source: Some("https://example.com/app.js:3".into()), time: "10:00:00".into() }],
            network: vec![NetworkFailure { method: "GET".into(), url: "https://example.com/api".into(), status: Some(404), error: Some("Not Found".into()), kind: None, time: "10:00:01".into() }],
            ..Default::default()
        })
    }
}

pub struct Harness {
    pub mgr: AgentManager,
    pub rx: mpsc::UnboundedReceiver<AgentEvent>,
    pub seen: Vec<AgentEvent>,
}

pub fn use_fake_cli() {
    std::env::set_var("MYMUX_CLAUDE_PATH", env!("CARGO_BIN_EXE_mymux-fake-claude"));
}

impl Harness {
    pub fn new() -> Self {
        use_fake_cli();
        Self::real()
    }

    /// Uses whatever CLI `resolve_cli` finds (claude on PATH unless MYMUX_CLAUDE_PATH is set).
    pub fn real() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let mgr = AgentManager::new(EventSender::new(move |e| drop(tx.send(e))), Arc::new(FakeBrowser::default()));
        Self { mgr, rx, seen: vec![] }
    }

    pub fn open(&self, lazy: bool) -> SessionMeta {
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();
        self.mgr.create_session(CreateSessionOptions { cwd, lazy, ..Default::default() }).unwrap()
    }

    /// Waits (up to 10 s) for an event `f` accepts.
    pub async fn until<T>(&mut self, mut f: impl FnMut(&AgentEvent) -> Option<T>) -> T {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, self.rx.recv()).await {
                Ok(Some(ev)) => {
                    let r = f(&ev);
                    self.seen.push(ev);
                    if let Some(r) = r {
                        return r;
                    }
                }
                _ => panic!("timed out; events so far:\n{:#?}", self.seen),
            }
        }
    }

    /// The text of the next assistant message of `session` that starts with `prefix`.
    pub async fn said(&mut self, session: &str, prefix: &str) -> String {
        self.until(|e| match e {
            AgentEvent::Message { session_id, msg } if session_id == session && msg["type"] == "assistant" => {
                msg["message"]["content"][0]["text"].as_str().filter(|t| t.starts_with(prefix)).map(String::from)
            }
            _ => None,
        })
        .await
    }

    pub async fn system(&mut self, session: &str, subtype: &str) -> Value {
        self.until(|e| match e {
            AgentEvent::Message { session_id, msg } if session_id == session && msg["type"] == "system" && msg["subtype"] == subtype => Some(msg.clone()),
            _ => None,
        })
        .await
    }

    pub async fn meta(&mut self, session: &str, mut f: impl FnMut(&SessionMeta) -> bool) -> SessionMeta {
        self.until(|e| match e {
            AgentEvent::Meta(m) if m.id == session && f(m) => Some(m.clone()),
            _ => None,
        })
        .await
    }
}
