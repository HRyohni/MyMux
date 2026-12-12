//! The browser panel: one WebView2 child view per tab, per conversation, laid over the main window
//! (port of src/main/browser.ts, src/preload/page.ts and the browser half of src/main/index.ts).

use dioxus::desktop::DesktopContext;
use mymux_core::types::*;
use mymux_core::BrowserHost;
use std::sync::Arc;

/// What the panel reports to the UI.
#[derive(Debug, Clone)]
pub enum BrowserEvent {
    State(BrowserState),
    /// A browser tool used the panel; the UI shows it.
    Activity(String),
    Download(DownloadInfo),
    Find(FindResult),
    /// Keyboard shortcut pressed while the page has focus.
    Shortcut(String, BrowserShortcut),
    /// "Ask mymux" from a page's selection bubble.
    Ask { session_id: String, text: String, title: String, url: String, quick_id: Option<String> },
    /// The user pointed at an element; a quick question from the pie goes along if one was chosen.
    Element { session_id: String, element: ElementRef, quick_id: Option<String> },
}

/// Main-thread handle used by the UI. Cheap to clone.
#[derive(Clone)]
pub struct Browser {
    _private: std::rc::Rc<()>,
}

/// Creates the browser panel for `window`. `events` is called on the main thread.
/// The returned host is handed to the agent and may be used from any thread.
pub fn init(window: DesktopContext, events: impl Fn(BrowserEvent) + 'static) -> (Browser, Arc<dyn BrowserHost>) {
    let _ = (window, events);
    todo!()
}

#[allow(unused_variables)]
impl Browser {
    /// Position of the panel in window (CSS) pixels.
    pub fn set_bounds(&self, session_id: &str, rect: Rect) {}
    pub fn set_visible(&self, session_id: &str, visible: bool) {}
    pub fn navigate(&self, session_id: &str, url: &str) {}
    pub fn back(&self, session_id: &str) {}
    pub fn forward(&self, session_id: &str) {}
    pub fn reload(&self, session_id: &str) {}
    /// Shows a local file; None asks with a file dialog.
    pub fn open_file(&self, session_id: &str, path: Option<String>) {}
    pub fn state(&self, session_id: &str) -> Option<BrowserState> { None }
    pub fn new_tab(&self, session_id: &str, url: Option<String>) {}
    pub fn close_tab(&self, session_id: &str, tab_id: &str) {}
    pub fn select_tab(&self, session_id: &str, tab_id: &str) {}
    /// Starts or continues a find-in-page; results arrive as BrowserEvent::Find.
    pub fn find(&self, session_id: &str, text: &str, forward: bool, next: bool) {}
    pub fn stop_find(&self, session_id: &str) {}
    pub fn set_zoom(&self, session_id: &str, factor: f64) {}
    pub fn dev_tools(&self, session_id: &str) {}
    /// PNG of what the active tab shows, as base64.
    pub async fn capture(&self, session_id: &str) -> anyhow::Result<String> { todo!() }
    /// Starts or cancels pointing at an element on the active tab.
    pub fn pick(&self, session_id: &str, on: bool) {}
    /// Names of the quick questions, offered by the pie menu of the pages.
    pub fn set_quick_asks(&self, items: Vec<(String, String)>) {}
    /// Destroys the session's views (conversation closed).
    pub fn close_session(&self, session_id: &str) {}
}
