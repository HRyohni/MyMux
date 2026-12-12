//! `BrowserHost` for the agent: every call becomes a command for the main thread, where the
//! WebViews live, and waits for its reply.

use super::Msg;
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use mymux_core::types::{BrowserState, LoginAccount, TabInfo};
use mymux_core::BrowserHost;
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

pub type Reply<T> = oneshot::Sender<T>;

pub enum Cmd {
    Navigate(String, String, Reply<Result<()>>),
    OpenFile(String, String, Reply<Result<()>>),
    State(String, Reply<Option<BrowserState>>),
    Eval(String, String, Reply<Result<Value>>),
    Cdp(String, String, Value, Reply<Result<Value>>),
    Back(String, Reply<Result<()>>),
    NewTab(String, Option<String>, Reply<Result<String>>),
    SelectTab(String, String, Reply<Result<()>>),
    CloseTab(String, String, Reply<Result<()>>),
    TabList(String, Reply<Vec<TabInfo>>),
    ConfirmLogin(String, LoginAccount, String, Reply<bool>),
}

impl Cmd {
    /// The session, and whether the command uses the panel (the UI then shows it).
    pub fn session(&self) -> (&str, bool) {
        match self {
            Cmd::State(s, _) | Cmd::TabList(s, _) => (s, false),
            Cmd::Navigate(s, ..)
            | Cmd::OpenFile(s, ..)
            | Cmd::Eval(s, ..)
            | Cmd::Cdp(s, ..)
            | Cmd::Back(s, _)
            | Cmd::NewTab(s, ..)
            | Cmd::SelectTab(s, ..)
            | Cmd::CloseTab(s, ..)
            | Cmd::ConfirmLogin(s, ..) => (s, true),
        }
    }
}

pub struct Host {
    pub tx: UnboundedSender<Msg>,
}

impl Host {
    async fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Cmd) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Host(make(tx))).map_err(|_| anyhow!("browser panel is closed"))?;
        rx.await.map_err(|_| anyhow!("browser panel did not answer"))
    }
}

#[async_trait]
impl BrowserHost for Host {
    async fn navigate(&self, session_id: &str, url: &str) -> Result<()> {
        self.ask(|r| Cmd::Navigate(session_id.into(), url.into(), r)).await?
    }

    async fn open_file(&self, session_id: &str, path: &str) -> Result<()> {
        self.ask(|r| Cmd::OpenFile(session_id.into(), path.into(), r)).await?
    }

    async fn wait_settled(&self, session_id: &str, ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            let loading = self.state(session_id).await.is_some_and(|s| s.loading);
            if !loading || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn state(&self, session_id: &str) -> Option<BrowserState> {
        self.ask(|r| Cmd::State(session_id.into(), r)).await.ok().flatten()
    }

    async fn eval(&self, session_id: &str, js: &str) -> Result<Value> {
        self.ask(|r| Cmd::Eval(session_id.into(), js.into(), r)).await?
    }

    async fn cdp(&self, session_id: &str, method: &str, params: Value) -> Result<Value> {
        self.ask(|r| Cmd::Cdp(session_id.into(), method.into(), params, r)).await?
    }

    async fn back(&self, session_id: &str) -> Result<()> {
        self.ask(|r| Cmd::Back(session_id.into(), r)).await?
    }

    async fn new_tab(&self, session_id: &str, url: Option<&str>) -> Result<String> {
        self.ask(|r| Cmd::NewTab(session_id.into(), url.map(Into::into), r)).await?
    }

    async fn select_tab(&self, session_id: &str, tab_id: &str) -> Result<()> {
        self.ask(|r| Cmd::SelectTab(session_id.into(), tab_id.into(), r)).await?
    }

    async fn close_tab(&self, session_id: &str, tab_id: &str) -> Result<()> {
        self.ask(|r| Cmd::CloseTab(session_id.into(), tab_id.into(), r)).await?
    }

    async fn tab_list(&self, session_id: &str) -> Vec<TabInfo> {
        self.ask(|r| Cmd::TabList(session_id.into(), r)).await.unwrap_or_default()
    }

    async fn confirm_login(&self, session_id: &str, account: &LoginAccount, origin: &str) -> bool {
        self.ask(|r| Cmd::ConfirmLogin(session_id.into(), account.clone(), origin.into(), r)).await.unwrap_or(false)
    }
}

/// What Runtime.evaluate returned: the value, or the exception as an error.
pub fn eval_result(reply: Value) -> Result<Value> {
    if let Some(ex) = reply.get("exceptionDetails") {
        let text = ex
            .pointer("/exception/description")
            .and_then(Value::as_str)
            .or_else(|| ex.get("text").and_then(Value::as_str))
            .unwrap_or("JavaScript error");
        return Err(anyhow!("{text}"));
    }
    Ok(reply.pointer("/result/value").cloned().unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn eval_values() {
        assert_eq!(eval_result(json!({"result": {"type": "number", "value": 2}})).unwrap(), json!(2));
        assert_eq!(eval_result(json!({"result": {"type": "undefined"}})).unwrap(), Value::Null);
        let err = eval_result(json!({"result": {}, "exceptionDetails": {"text": "Uncaught", "exception": {"description": "ReferenceError: x is not defined"}}}));
        assert_eq!(err.unwrap_err().to_string(), "ReferenceError: x is not defined");
    }
}
