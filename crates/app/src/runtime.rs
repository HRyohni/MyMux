//! Globals shared by the UI: the store and settings signals, the agent and the browser panel,
//! and the channel through which other threads (agent, tray, notifications, the second instance)
//! reach the UI thread.

use crate::browser::{Browser, BrowserEvent};
use crate::state::settings::Settings;
use crate::state::store::Store;
use dioxus::prelude::*;
use futures_channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use mymux_agent::AgentManager;
use mymux_core::AgentEvent;
use serde_json::Value;
use std::cell::RefCell;
use std::sync::OnceLock;

pub static STORE: GlobalSignal<Store> = Signal::global(Store::new);
pub static SETTINGS: GlobalSignal<Settings> = Signal::global(|| INITIAL_SETTINGS.get().cloned().unwrap_or_default());

/// Loaded once in main, before the language is fixed for the life of the window.
pub static INITIAL_SETTINGS: OnceLock<Settings> = OnceLock::new();

/// Something for the UI thread.
pub enum UiMsg {
    Agent(AgentEvent),
    Browser(BrowserEvent),
    /// Bring the window to the front, and show the session if given (tray, notification, second launch).
    Reveal(Option<String>),
    /// The updater's state changed.
    Update(crate::updater::Status),
    /// Put the staged update in place and start the new version.
    RestartForUpdate,
    /// The quick-ask hotkey picked up a selection: open its window.
    QuickAsk(crate::quick_ask::Capture),
    /// The quick-ask window sends text and a question to a conversation.
    QuickSend(crate::quick_ask::QuickSend),
    Dev(DevCommand),
    Quit,
}

/// Dev aids driven by environment variables (installDevHooks).
pub enum DevCommand {
    Resume { sdk_session_id: String, cwd: String },
    Split(crate::state::layout::Dir),
    ToggleSidebar,
}

static TX: OnceLock<UnboundedSender<UiMsg>> = OnceLock::new();

thread_local! {
    static RX: RefCell<Option<UnboundedReceiver<UiMsg>>> = const { RefCell::new(None) };
    static BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
}

/// Creates the UI channel; called once on the UI thread before launch.
pub fn init_channel() {
    let (tx, rx) = unbounded();
    let _ = TX.set(tx);
    RX.with(|r| *r.borrow_mut() = Some(rx));
}

pub fn take_receiver() -> Option<UnboundedReceiver<UiMsg>> {
    RX.with(|r| r.borrow_mut().take())
}

/// Sends a message to the UI thread from anywhere.
pub fn post(msg: UiMsg) {
    if let Some(tx) = TX.get() {
        let _ = tx.unbounded_send(msg);
    }
}

static AGENT: OnceLock<AgentManager> = OnceLock::new();

pub fn set_agent(a: AgentManager) {
    let _ = AGENT.set(a);
}

pub fn agent() -> &'static AgentManager {
    AGENT.get().expect("agent manager is created by the root component")
}

pub fn agent_opt() -> Option<&'static AgentManager> {
    AGENT.get()
}

pub fn set_browser(b: Browser) {
    BROWSER.with(|x| *x.borrow_mut() = Some(b));
}

/// The browser panel (UI thread only).
pub fn browser() -> Browser {
    BROWSER.with(|x| x.borrow().clone()).expect("browser panel is created by the root component")
}

/// Runs JavaScript in the app's page without waiting for it.
pub fn js(code: impl AsRef<str>) {
    let _ = document::eval(code.as_ref());
}

/// Runs JavaScript (whose body may `return` a value) and returns its result.
pub async fn js_value(code: impl AsRef<str>) -> Option<Value> {
    document::eval(code.as_ref()).await.ok()
}

/// A JavaScript string literal.
pub fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Runs blocking work (disk, git, transcripts) off the UI thread.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("blocking task panicked")
}

/// An error as shown in the chat.
pub fn err_text(e: &anyhow::Error) -> String {
    format!("{e:#}")
}

/// Unix milliseconds as a local date and time in the interface language.
pub fn format_date(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(d) = Local.timestamp_millis_opt(ms).single() else { return String::new() };
    if mymux_core::i18n::get_lang() == mymux_core::i18n::Lang::En {
        d.format("%d/%m/%Y, %H:%M:%S").to_string()
    } else {
        d.format("%-d. %-m. %Y. %H:%M:%S").to_string()
    }
}

/// Day, month, hour and minute ("Obnavlja se ...").
pub fn format_short_date(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(d) = Local.timestamp_millis_opt(ms).single() else { return String::new() };
    if mymux_core::i18n::get_lang() == mymux_core::i18n::Lang::En {
        d.format("%d/%m, %H:%M").to_string()
    } else {
        d.format("%-d. %-m. %H:%M").to_string()
    }
}

/// A whole number with thousands separators in the interface language.
pub fn format_int(n: u64) -> String {
    let sep = if mymux_core::i18n::get_lang() == mymux_core::i18n::Lang::En { ',' } else { '.' };
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}
