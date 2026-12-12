//! What the agent's browser tools need from the browser panel. The app implements it on top of
//! the WebView2 views of each session (JavaScript evaluation plus the DevTools protocol).

use crate::debug_log::DebugLog;
use crate::types::{BrowserState, TabInfo};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;

#[async_trait]
pub trait BrowserHost: Send + Sync {
    /// Opens a URL (or a bare domain / search text, normalised like the address bar) in the active tab.
    async fn navigate(&self, session_id: &str, url: &str) -> Result<()>;
    /// Shows a local file (PDF, image, HTML, text, Office document) in the active tab.
    async fn open_file(&self, session_id: &str, path: &str) -> Result<()>;
    /// Waits until the active tab stops loading, at most `ms` milliseconds.
    async fn wait_settled(&self, session_id: &str, ms: u64);
    async fn state(&self, session_id: &str) -> Option<BrowserState>;
    /// Evaluates a JavaScript expression in the active tab and returns its JSON value.
    async fn eval(&self, session_id: &str, js: &str) -> Result<Value>;
    /// Calls a Chrome DevTools Protocol method on the active tab (Input.dispatchKeyEvent, Page.captureScreenshot, ...).
    async fn cdp(&self, session_id: &str, method: &str, params: Value) -> Result<Value>;
    async fn back(&self, session_id: &str) -> Result<()>;
    /// Returns the new tab's id.
    async fn new_tab(&self, session_id: &str, url: Option<&str>) -> Result<String>;
    async fn select_tab(&self, session_id: &str, tab_id: &str) -> Result<()>;
    async fn close_tab(&self, session_id: &str, tab_id: &str) -> Result<()>;
    async fn tab_list(&self, session_id: &str) -> Vec<TabInfo>;
    /// Recent console messages and failed requests of the active tab; `clear` empties them afterwards.
    async fn debug_log(&self, session_id: &str, clear: bool) -> Result<DebugLog>;
}
