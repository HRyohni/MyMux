//! What the agent reports to the UI (the `agent:*` IPC events of the Electron app).

use crate::types::*;

// Meta is the common case and goes straight into the store; boxing it would buy nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum AgentEvent {
    /// A CLI message for the conversation, or a prompt the app just sent.
    Message { session_id: String, msg: SdkMessage },
    Meta(SessionMeta),
    Permission(PermissionRequest),
    /// A request was answered or cancelled outside the card (turn interrupted, dev auto-answer).
    PermissionResolved { session_id: String, request_id: String },
    Elicitation(ElicitationRequest),
    ElicitationResolved { session_id: String, request_id: String },
    /// `browser_login` waits for the user to allow signing in with a saved account.
    Login(LoginRequest),
    /// Answered, or dropped because the conversation or its CLI ended.
    LoginResolved { session_id: String, request_id: String },
    Error { session_id: String, error: String },
    /// A browser tool is working on the session's panel; the UI opens the panel.
    BrowserActivity { session_id: String },
    /// A team's tree changed; carries the whole tree.
    Team { team: Box<crate::team::Team>, change: crate::team::TeamChange },
}

/// The agent and the UI live on different runtimes, so events go through a callback;
/// the UI side decides how to wake itself up.
#[derive(Clone)]
pub struct EventSender(std::sync::Arc<dyn Fn(AgentEvent) + Send + Sync>);

impl EventSender {
    pub fn new(f: impl Fn(AgentEvent) + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(f))
    }
    pub fn send(&self, ev: AgentEvent) {
        (self.0)(ev)
    }
}

impl std::fmt::Debug for EventSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventSender")
    }
}
