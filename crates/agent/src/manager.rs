//! Open conversations and their CLI processes (port of AgentManager in src/main/agent.ts).
//! Every method is callable from any thread; events go out through the `EventSender`.

use anyhow::Result;
use mymux_core::types::*;
use mymux_core::{BrowserHost, EventSender};
use std::sync::Arc;

/// Cheap to clone; all clones share the same sessions.
#[derive(Clone)]
pub struct AgentManager {
    _private: Arc<()>,
}

#[allow(unused_variables)]
impl AgentManager {
    /// `browser` serves the mymux browser tools; `events` receives everything the UI must show.
    /// Must be created inside a tokio runtime.
    pub fn new(events: EventSender, browser: Arc<dyn BrowserHost>) -> Self { todo!() }

    pub fn create_session(&self, opts: CreateSessionOptions) -> Result<SessionMeta> { todo!() }
    /// While a turn is running the message is queued unless `now` is set.
    pub fn send(&self, session_id: &str, text: &str, images: Vec<ImageAttachment>, now: bool) -> Result<()> { todo!() }
    pub fn cancel_queued(&self, session_id: &str, id: &str) -> Result<()> { todo!() }
    pub fn send_queued_now(&self, session_id: &str, id: &str) -> Result<()> { todo!() }
    pub async fn interrupt(&self, session_id: &str) -> Result<()> { todo!() }
    pub async fn set_permission_mode(&self, session_id: &str, mode: &str) -> Result<()> { todo!() }
    pub fn close_session(&self, session_id: &str) { todo!() }
    pub fn close_all(&self) { todo!() }
    pub fn answer_permission(&self, request_id: &str, answer: PermissionAnswer) { todo!() }
    pub fn answer_elicitation(&self, request_id: &str, answer: ElicitationAnswer) { todo!() }
    pub fn meta_of(&self, session_id: &str) -> Option<SessionMeta> { todo!() }

    pub async fn set_model(&self, session_id: &str, model: Option<String>) -> Result<()> { todo!() }
    pub async fn set_effort(&self, session_id: &str, effort: Option<EffortLevel>) -> Result<()> { todo!() }
    /// Empty while the session is asleep or its CLI failed.
    pub async fn get_models(&self, session_id: &str) -> Result<Vec<ModelOption>> { todo!() }
    /// Errors while asleep, so the composer asks again once the CLI is up.
    pub async fn get_commands(&self, session_id: &str) -> Result<Vec<SlashCommandInfo>> { todo!() }
    pub async fn get_mcp_status(&self, session_id: &str) -> Result<Vec<McpServerInfo>> { todo!() }
    pub async fn reconnect_mcp(&self, session_id: &str, name: &str) -> Result<()> { todo!() }
    pub async fn toggle_mcp(&self, session_id: &str, name: &str, enabled: bool) -> Result<()> { todo!() }
    /// Replaces the app-added MCP servers of a live session.
    pub async fn set_mcp_servers(&self, session_id: &str, servers: McpServers) -> Result<()> { todo!() }
    pub async fn stop_task(&self, session_id: &str, task_id: &str) -> Result<()> { todo!() }
    pub async fn set_thinking(&self, session_id: &str, enabled: bool) -> Result<()> { todo!() }
    pub async fn set_fast_mode(&self, session_id: &str, enabled: bool) -> Result<()> { todo!() }
    pub async fn get_usage(&self, session_id: &str) -> Result<UsageInfo> { todo!() }
    /// Renames an open session (and its transcript once it exists).
    pub async fn rename_session(&self, session_id: &str, title: &str) -> Result<()> { todo!() }
    /// Copies the conversation into a new transcript; None means there was nothing before the message.
    pub async fn fork(&self, session_id: &str, opts: ForkOptions) -> Result<Option<String>> { todo!() }
    pub async fn rewind_files(&self, session_id: &str, user_message_uuid: &str, dry_run: bool) -> Result<RewindResult> { todo!() }
    /// Returns the claude.ai link when enabled, None when disabled.
    pub async fn set_remote_control(&self, session_id: &str, enabled: bool) -> Result<Option<String>> { todo!() }
}
