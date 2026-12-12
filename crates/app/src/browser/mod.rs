//! The browser panel: one WebView2 child view per tab, per conversation, laid over the main window
//! (port of src/main/browser.ts, src/preload/page.ts and the browser half of src/main/index.ts).
//!
//! Everything touching a WebView runs on the main thread. WebView2 callbacks, the agent's
//! [`BrowserHost`] calls (any thread) and page messages all go through one channel to a task on the
//! UI runtime, so no callback ever runs while the panel's state is borrowed.

mod host;
pub(crate) mod os;
mod tab;
mod util;

pub use os::{open_path, show_in_folder};
pub use util::{google_url, normalize_input};

use anyhow::{anyhow, Result};
use dioxus::desktop::wry::{self, dpi};
use dioxus::desktop::DesktopContext;
use dioxus::core::{spawn, spawn_forever};
use host::{eval_result, Cmd, Host};
use mymux_core::debug_log::DebugLog;
use mymux_core::types::*;
use mymux_core::{t, tv, BrowserHost};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tab::{Key, Tab, TabSpec, BLANK};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio::sync::oneshot;
use util::clip;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;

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
    /// A short message for the panel (the "save login" result); `ok` false shows it as an error.
    Notice { session_id: String, text: String, ok: bool },
}

/// Everything the main-thread task handles.
pub(crate) enum Msg {
    /// The session's state changed; reported once per batch.
    Dirty(String),
    NewTab { session: String, url: String },
    Navigated { session: String, tab: String },
    /// A message from our page script (already checked against the tab's nonce).
    Ipc { session: String, tab: String, msg: Value },
    Key { session: String, action: Key },
    Find { session: String, tab: String, matches: u32, active: u32 },
    Download(DownloadInfo),
    ElementReady { session: String, element: ElementRef, quick: Option<String> },
    /// The PDF viewer's frame (DevTools session `from`) reported its text selection (JSON {text, x, y}).
    PdfSelection { session: String, tab: String, from: String, payload: String },
    Host(Cmd),
}

#[derive(Default)]
struct Session {
    tabs: Vec<Tab>,
    active: String,
    counter: u32,
    /// The tab waiting for the user to point at an element.
    picking: Option<String>,
    /// Tab and text of the running find-in-page.
    find: Option<(String, String)>,
}

impl Session {
    fn active(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == self.active).or(self.tabs.first())
    }
}

#[derive(Default, Clone, Copy)]
struct Layout {
    rect: Rect,
    visible: bool,
}

struct Shared {
    ctx: DesktopContext,
    sessions: RefCell<HashMap<String, Session>>,
    /// Kept for sessions without views too, so a view opened later lands in the right place.
    layout: RefCell<HashMap<String, Layout>>,
    quick: RefCell<Vec<(String, String)>>,
    env: RefCell<Option<ICoreWebView2Environment>>,
    events: Box<dyn Fn(BrowserEvent)>,
    tx: UnboundedSender<Msg>,
    ui_zoom: Cell<f64>,
    data_dir: PathBuf,
}

/// Main-thread handle used by the UI. Cheap to clone.
#[derive(Clone)]
pub struct Browser {
    inner: Rc<Shared>,
}

/// Creates the browser panel for `window`. `events` is called on the main thread.
/// The returned host is handed to the agent and may be used from any thread.
/// Call it once, from the app's root component (e.g. in `use_hook`): the panel's task lives in that scope.
pub fn init(window: DesktopContext, events: impl Fn(BrowserEvent) + 'static) -> (Browser, Arc<dyn BrowserHost>) {
    let (tx, mut rx) = unbounded_channel();
    // A dev/test profile (MYMUX_USER_DATA) gets its own browser profile too, apart from a running install.
    let data_dir = match std::env::var_os("MYMUX_USER_DATA").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("browser"),
        None => dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("mymux").join("browser"),
    };
    let browser = Browser {
        inner: Rc::new(Shared {
            ctx: window,
            sessions: RefCell::default(),
            layout: RefCell::default(),
            quick: RefCell::default(),
            env: RefCell::default(),
            events: Box::new(events),
            tx: tx.clone(),
            ui_zoom: Cell::new(1.0),
            data_dir,
        }),
    };
    let b = browser.clone();
    // In the caller's scope, so `events` may write the caller's signals.
    spawn(async move {
        while let Some(first) = rx.recv().await {
            let mut dirty: Vec<String> = Vec::new();
            let mut next = Some(first);
            while let Some(msg) = next.take() {
                match msg {
                    Msg::Dirty(s) if !dirty.contains(&s) => dirty.push(s),
                    Msg::Dirty(_) => {}
                    other => b.handle(other),
                }
                next = rx.try_recv().ok();
            }
            for s in dirty {
                if let Some(state) = b.state(&s) {
                    b.emit(BrowserEvent::State(state));
                }
            }
        }
    });
    (browser, Arc::new(Host { tx }))
}

impl Browser {
    /// Position of the panel in window (CSS) pixels.
    pub fn set_bounds(&self, session_id: &str, rect: Rect) {
        self.inner.layout.borrow_mut().entry(session_id.into()).or_default().rect = rect;
        self.apply_layout(session_id);
    }

    /// Showing a session's panel opens its browser (one empty tab) if it has none yet.
    pub fn set_visible(&self, session_id: &str, visible: bool) {
        self.inner.layout.borrow_mut().entry(session_id.into()).or_default().visible = visible;
        if visible {
            self.ensure(session_id);
        }
        self.apply_layout(session_id);
    }

    /// Zoom of the app's own webview, which scales the CSS pixels given to `set_bounds`.
    pub fn set_ui_zoom(&self, factor: f64) {
        self.inner.ui_zoom.set(factor);
        let ids: Vec<String> = self.inner.sessions.borrow().keys().cloned().collect();
        for id in ids {
            self.apply_layout(&id);
        }
    }

    /// Opens an address bar entry: a URL, a bare domain or a Google search.
    pub fn navigate(&self, session_id: &str, url: &str) {
        let _ = self.go(session_id, url);
    }

    pub fn back(&self, session_id: &str) {
        self.with_active(session_id, Tab::back);
    }

    pub fn forward(&self, session_id: &str) {
        self.with_active(session_id, Tab::forward);
    }

    pub fn reload(&self, session_id: &str) {
        self.with_active(session_id, Tab::reload);
        self.dirty(session_id);
    }

    /// Shows a local file; None asks with a file dialog.
    pub fn open_file(&self, session_id: &str, path: Option<String>) {
        let (b, sid) = (self.clone(), session_id.to_string());
        spawn_forever(async move {
            let path = match path {
                Some(p) => p,
                None => {
                    let mut dialog = rfd::AsyncFileDialog::new().set_parent(&*b.inner.ctx.window);
                    let exts = mymux_store::documents::VIEWABLE_EXTENSIONS;
                    if !exts.is_empty() {
                        dialog = dialog.add_filter(t("Dokumenti"), exts);
                    }
                    match dialog.add_filter(t("Sve"), &["*"]).pick_file().await {
                        Some(f) => f.path().to_string_lossy().into_owned(),
                        None => return,
                    }
                }
            };
            if let Err(e) = b.show_file(&sid, &path).await {
                tracing::warn!("open file {path}: {e}");
            }
        });
    }

    /// None until the session's browser is open (`set_visible(true)`, `navigate`, `new_tab`, ...).
    pub fn state(&self, session_id: &str) -> Option<BrowserState> {
        let sessions = self.inner.sessions.borrow();
        let sess = sessions.get(session_id)?;
        let active = sess.active()?;
        let tabs: Vec<BrowserTab> = sess
            .tabs
            .iter()
            .map(|t| {
                let blank = t.is_blank();
                BrowserTab {
                    id: t.id.clone(),
                    title: if blank { String::new() } else { t.title() },
                    url: if blank { String::new() } else { t.url() },
                    loading: t.loading.get(),
                }
            })
            .collect();
        let cur = tabs.iter().find(|t| t.id == active.id)?.clone();
        let (can_go_back, can_go_forward) = active.history();
        Some(BrowserState {
            session_id: session_id.to_string(),
            url: cur.url,
            title: cur.title,
            loading: cur.loading,
            can_go_back,
            can_go_forward,
            tabs,
            active_tab: active.id.clone(),
            zoom: active.zoom(),
            picking: sess.picking.is_some(),
            login_form: login_offer(active),
        })
    }

    /// "Save login": asks the active tab's page for the user name and password in its login form
    /// (or uses the login it last sent) and saves them under the site's name. The result arrives as
    /// BrowserEvent::Notice.
    pub fn save_login(&self, session_id: &str) {
        let Some(tab) = self.with_active(session_id, |t| {
            t.want_login.set(Some(std::time::Instant::now()));
            t.eval("window.__mymux&&window.__mymux.login()");
            t.id.clone()
        }) else {
            return;
        };
        // A page without our script (or a stuck one) never answers: fall back to what it sent before.
        let (b, s) = (self.clone(), session_id.to_string());
        spawn_forever(async move {
            tokio::time::sleep(LOGIN_ANSWER).await;
            if b.with_tab(&s, &tab, |t| t.want_login.take().is_some()) == Some(true) {
                b.finish_login(&s, &tab, None);
            }
        });
    }

    /// Saves the login the page gave (`page`: its address, user name, password), or the one it sent
    /// with its form before, and tells the panel how it went.
    fn finish_login(&self, session: &str, tab: &str, page: Option<(String, String, String)>) {
        let Some((url, seen)) = self.with_tab(session, tab, |t| {
            let seen = t.seen.borrow().as_ref().filter(|l| l.fresh()).map(|l| (l.url.clone(), l.user.clone(), l.pass.clone()));
            (t.url(), seen)
        }) else {
            return;
        };
        let origin = mymux_store::credentials::login_origin(&url);
        let same_site = |u: &str| origin.is_some() && mymux_store::credentials::login_origin(u) == origin;
        let found = match page {
            Some(p) if !p.2.is_empty() => Some(p),
            _ => seen.filter(|l| same_site(&l.0)),
        };
        let notice = |text: String, ok: bool| self.emit(BrowserEvent::Notice { session_id: session.to_string(), text, ok });
        let Some((page_url, user, pass)) = found else {
            return notice(t("Upiši lozinku u obrazac na stranici, pa klikni opet"), false);
        };
        if user.is_empty() {
            return notice(t("Na stranici nema korisničkog imena: upiši ga, pa klikni opet"), false);
        }
        match mymux_store::credentials::save_site_login(&page_url, &user, &pass) {
            Ok(name) => {
                let key = tab::SeenLogin::key(&page_url, &user, &pass);
                self.with_tab(session, tab, |t| {
                    t.seen.borrow_mut().take();
                    t.saved_login.set(key);
                });
                notice(tv("Prijava spremljena: {name}", &[("name", &name)]), true);
            }
            Err(e) => notice(format!("{e:#}"), false),
        }
        self.dirty(session);
    }

    /// Queued, not made here: creating a WebView2 inside a UI event handler (a click on "Google it")
    /// waits on a callback that never comes and the app froze.
    pub fn new_tab(&self, session_id: &str, url: Option<String>) {
        let url = url.as_deref().and_then(normalize_input).unwrap_or_else(|| BLANK.to_string());
        let _ = self.inner.tx.send(Msg::NewTab { session: session_id.to_string(), url });
    }

    pub fn close_tab(&self, session_id: &str, tab_id: &str) {
        let removed = {
            let mut sessions = self.inner.sessions.borrow_mut();
            let Some(sess) = sessions.get_mut(session_id) else { return };
            let Some(idx) = sess.tabs.iter().position(|t| t.id == tab_id) else { return };
            if sess.tabs.len() == 1 {
                // The panel always keeps one tab; closing the last one just empties it.
                let _ = sess.tabs[0].load(BLANK);
                None
            } else {
                if sess.picking.as_deref() == Some(tab_id) {
                    sess.picking = None;
                }
                let tab = sess.tabs.remove(idx);
                if sess.active == tab_id {
                    sess.active = sess.tabs[idx.saturating_sub(1)].id.clone();
                }
                Some(tab)
            }
        };
        drop(removed);
        self.apply_layout(session_id);
        self.dirty(session_id);
    }

    pub fn select_tab(&self, session_id: &str, tab_id: &str) {
        let stop_pick = {
            let sessions = self.inner.sessions.borrow();
            let Some(sess) = sessions.get(session_id) else { return };
            if !sess.tabs.iter().any(|t| t.id == tab_id) {
                return;
            }
            sess.picking.as_deref().is_some_and(|p| p != tab_id)
        };
        if stop_pick {
            self.pick(session_id, false);
        }
        if let Some(sess) = self.inner.sessions.borrow_mut().get_mut(session_id) {
            sess.active = tab_id.to_string();
        }
        self.apply_layout(session_id);
        self.dirty(session_id);
    }

    /// Starts or continues a find-in-page; results arrive as BrowserEvent::Find.
    pub fn find(&self, session_id: &str, text: &str, forward: bool, next: bool) {
        if text.is_empty() {
            return self.stop_find(session_id);
        }
        self.ensure(session_id);
        let tx = self.inner.tx.clone();
        let mut sessions = self.inner.sessions.borrow_mut();
        let Some(sess) = sessions.get_mut(session_id) else { return };
        let Some(tab) = sess.active() else { return };
        let key = (tab.id.clone(), text.to_string());
        let again = next && sess.find.as_ref() == Some(&key);
        if tab.find.is_some() {
            if again {
                tab.find_step(forward);
            } else {
                tab.find_start(text);
            }
        } else {
            // Older WebView2 runtimes have no find API: the page searches itself.
            let js = format!("({})({},{},{})", FIND_JS, json!(text), !forward, again);
            let (s, t) = (session_id.to_string(), tab.id.clone());
            let _ = tab.view.evaluate_script_with_callback(&js, move |res| {
                let v: Value = serde_json::from_str(&res).unwrap_or_default();
                let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0) as u32;
                let _ = tx.send(Msg::Find { session: s.clone(), tab: t.clone(), matches: n("matches"), active: n("active") });
            });
        }
        sess.find = Some(key);
    }

    pub fn stop_find(&self, session_id: &str) {
        let mut sessions = self.inner.sessions.borrow_mut();
        let Some(sess) = sessions.get_mut(session_id) else { return };
        let Some((tab_id, _)) = sess.find.take() else { return };
        if let Some(tab) = sess.tabs.iter().find(|t| t.id == tab_id) {
            if tab.find.is_some() {
                tab.find_stop();
            } else {
                tab.eval("getSelection().removeAllRanges()");
            }
        }
    }

    pub fn set_zoom(&self, session_id: &str, factor: f64) {
        let z = ((factor * 10.0).round() / 10.0).clamp(0.3, 3.0);
        self.with_active(session_id, |t| t.set_zoom(z));
        self.dirty(session_id);
    }

    /// Opens the DevTools window of the active tab (WebView2 has no API to close it again).
    pub fn dev_tools(&self, session_id: &str) {
        self.ensure(session_id);
        self.with_active(session_id, Tab::dev_tools);
    }

    /// PNG of what the active tab shows, as base64.
    pub async fn capture(&self, session_id: &str) -> anyhow::Result<String> {
        let (tx, rx) = oneshot::channel();
        self.cdp_with(session_id, "Page.captureScreenshot", json!({ "format": "png" }), move |r| {
            let _ = tx.send(r);
        });
        let v = rx.await.map_err(|_| anyhow!("capture failed"))??;
        v.get("data").and_then(Value::as_str).map(String::from).ok_or_else(|| anyhow!("no image"))
    }

    /// Calls a DevTools protocol method on the active tab (what `BrowserHost::cdp` does, for the UI thread).
    pub async fn cdp(&self, session_id: &str, method: &str, params: Value) -> anyhow::Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.cdp_with(session_id, method, params, move |r| {
            let _ = tx.send(r);
        });
        rx.await.map_err(|_| anyhow!("the browser panel did not answer"))?
    }

    /// Starts or cancels pointing at an element on the active tab.
    pub fn pick(&self, session_id: &str, on: bool) {
        {
            let mut sessions = self.inner.sessions.borrow_mut();
            let Some(sess) = sessions.get_mut(session_id) else { return };
            if let Some(prev) = sess.picking.take() {
                if let Some(t) = sess.tabs.iter().find(|t| t.id == prev) {
                    t.eval("window.__mymux&&window.__mymux.pick(false)");
                }
            }
            if on {
                sess.picking = sess.active().map(|t| {
                    t.eval("window.__mymux&&window.__mymux.pick(true)");
                    // Keyboard focus lets the page hear Esc.
                    let _ = t.view.focus();
                    t.id.clone()
                });
            }
        }
        self.dirty(session_id);
    }

    /// Names of the quick questions, offered by the pie menu of the pages: (id, name).
    pub fn set_quick_asks(&self, items: Vec<(String, String)>) {
        *self.inner.quick.borrow_mut() = items;
        self.push_config(None);
    }

    /// Recent console messages and failed requests of the active tab; `clear` starts the log afresh.
    pub fn debug_log(&self, session_id: &str, clear: bool) -> Result<DebugLog> {
        self.with_active(session_id, |t| {
            let (url, title) = if t.is_blank() { Default::default() } else { (t.url(), t.title()) };
            let log = t.debug.borrow().snapshot(&url, &title);
            if clear {
                t.debug.borrow_mut().clear();
            }
            log
        })
        .ok_or_else(|| anyhow!("the browser panel is not open"))
    }

    /// Destroys the session's views (conversation closed).
    pub fn close_session(&self, session_id: &str) {
        let removed = self.inner.sessions.borrow_mut().remove(session_id);
        self.inner.layout.borrow_mut().remove(session_id);
        drop(removed);
    }

    // ---- internals --------------------------------------------------------

    fn emit(&self, ev: BrowserEvent) {
        (self.inner.events)(ev);
    }

    fn dirty(&self, session_id: &str) {
        let _ = self.inner.tx.send(Msg::Dirty(session_id.to_string()));
    }

    fn with_active<R>(&self, session_id: &str, f: impl FnOnce(&Tab) -> R) -> Option<R> {
        let sessions = self.inner.sessions.borrow();
        sessions.get(session_id)?.active().map(f)
    }

    fn with_tab<R>(&self, session_id: &str, tab_id: &str, f: impl FnOnce(&Tab) -> R) -> Option<R> {
        let sessions = self.inner.sessions.borrow();
        sessions.get(session_id)?.tabs.iter().find(|t| t.id == tab_id).map(f)
    }

    /// Opens the session's browser with one empty tab if it has none.
    fn ensure(&self, session_id: &str) -> bool {
        let open = self.inner.sessions.borrow().get(session_id).is_some_and(|s| !s.tabs.is_empty());
        open || self.add_tab(session_id, None).is_ok()
    }

    fn wry_rect(&self, r: Rect) -> wry::Rect {
        let z = self.inner.ui_zoom.get();
        wry::Rect {
            position: dpi::LogicalPosition::new(r.x * z, r.y * z).into(),
            size: dpi::LogicalSize::new((r.width * z).max(0.0), (r.height * z).max(0.0)).into(),
        }
    }

    fn apply_layout(&self, session_id: &str) {
        let lay = self.inner.layout.borrow().get(session_id).copied().unwrap_or_default();
        let sessions = self.inner.sessions.borrow();
        let Some(sess) = sessions.get(session_id) else { return };
        let active = sess.active().map(|t| t.id.clone());
        for t in &sess.tabs {
            let show = lay.visible && Some(&t.id) == active.as_ref();
            if show {
                let _ = t.view.set_bounds(self.wry_rect(lay.rect));
            }
            let _ = t.view.set_visible(show);
        }
    }

    /// Adds a tab (creating the session if needed), makes it active and returns its id.
    fn add_tab(&self, session_id: &str, url: Option<&str>) -> Result<String> {
        let tab_id = {
            let mut sessions = self.inner.sessions.borrow_mut();
            let sess = sessions.entry(session_id.to_string()).or_default();
            sess.counter += 1;
            format!("t{}", sess.counter)
        };
        let lay = self.inner.layout.borrow().get(session_id).copied().unwrap_or_default();
        let env = self.inner.env.borrow().clone();
        // Creating a WebView2 pumps window messages, so nothing may be borrowed here.
        let created = tab::create(
            &self.inner.ctx.window,
            TabSpec {
                session: session_id,
                tab: &tab_id,
                url: url.unwrap_or(BLANK),
                bounds: self.wry_rect(lay.rect),
                tx: self.inner.tx.clone(),
                env,
                data_dir: self.inner.data_dir.clone(),
            },
        );
        let tab = match created {
            Ok(tab) => tab,
            Err(e) => {
                tracing::error!("browser tab: {e}");
                let mut sessions = self.inner.sessions.borrow_mut();
                if sessions.get(session_id).is_some_and(|s| s.tabs.is_empty()) {
                    sessions.remove(session_id);
                }
                return Err(e);
            }
        };
        if self.inner.env.borrow().is_none() {
            *self.inner.env.borrow_mut() = Some(tab.env.clone());
        }
        let leftover = match self.inner.sessions.borrow_mut().get_mut(session_id) {
            Some(sess) => {
                sess.tabs.push(tab);
                None
            }
            // Closed while the view was being made.
            None => Some(tab),
        };
        if leftover.is_some() {
            drop(leftover);
            return Err(anyhow!("session closed"));
        }
        self.select_tab(session_id, &tab_id);
        Ok(tab_id)
    }

    fn go(&self, session_id: &str, input: &str) -> Result<()> {
        let url = normalize_input(input).ok_or_else(|| anyhow!("empty address"))?;
        self.load(session_id, &url)
    }

    fn load(&self, session_id: &str, url: &str) -> Result<()> {
        if !self.ensure(session_id) {
            return Err(anyhow!("the browser panel could not be opened"));
        }
        let r = self.with_active(session_id, |t| t.load(url)).unwrap_or_else(|| Err(anyhow!("no tab")));
        self.dirty(session_id);
        r
    }

    async fn show_file(&self, session_id: &str, path: &str) -> Result<()> {
        let p = Path::new(path);
        let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir()?.join(p) };
        let url = mymux_store::documents::to_viewable_url(&abs.to_string_lossy()).await?;
        self.load(session_id, &url)
    }

    fn cdp_with(&self, session_id: &str, method: &str, params: Value, done: impl FnOnce(Result<Value>) + 'static) {
        self.ensure(session_id);
        let mut done = Some(done);
        self.with_active(session_id, |t| t.cdp(method, &params, done.take().unwrap()));
        if let Some(done) = done {
            done(Err(anyhow!("the browser panel is not open")));
        }
    }

    /// Sends the quick questions and translated labels to one tab, or to all.
    fn push_config(&self, only: Option<(&str, &str)>) {
        let quick: Vec<Value> = self.inner.quick.borrow().iter().map(|(id, name)| json!({ "id": id, "name": name })).collect();
        let cfg = json!({ "quick": quick, "tips": { "hold": t("Drži za brza pitanja"), "cancel": t("Odustani") } });
        let js = format!("window.__mymux&&window.__mymux.config({cfg})");
        let sessions = self.inner.sessions.borrow();
        for (sid, sess) in sessions.iter() {
            for tab in &sess.tabs {
                if only.is_none_or(|(s, t)| s == sid && t == tab.id) {
                    tab.eval(&js);
                }
            }
        }
    }

    fn handle(&self, msg: Msg) {
        match msg {
            // Collected and reported by the loop in `init`.
            Msg::Dirty(_) => {}
            Msg::NewTab { session, url } => {
                let _ = self.add_tab(&session, Some(&url));
            }
            Msg::Navigated { session, tab } => {
                let picking = self.inner.sessions.borrow().get(&session).and_then(|s| s.picking.clone());
                if picking.as_deref() == Some(&tab) {
                    self.pick(&session, false);
                }
            }
            Msg::Ipc { session, tab, msg } => self.on_page(&session, &tab, msg),
            Msg::Key { session, action } => match action {
                Key::Shortcut(s) => self.emit(BrowserEvent::Shortcut(session, s)),
                Key::Zoom(step) => {
                    let z = self.with_active(&session, Tab::zoom).unwrap_or(1.0);
                    self.set_zoom(&session, step.map_or(1.0, |d| z + d));
                }
                Key::DevTools => self.dev_tools(&session),
            },
            Msg::Find { session, tab, matches, active } => {
                let current = self.with_active(&session, |t| t.id == tab).unwrap_or(false);
                if current {
                    self.emit(BrowserEvent::Find(FindResult { session_id: session, matches, active }));
                }
            }
            Msg::Download(d) => self.emit(BrowserEvent::Download(d)),
            Msg::ElementReady { session, element, quick } => {
                self.emit(BrowserEvent::Element { session_id: session, element, quick_id: quick });
                let _ = self.inner.ctx.webview.focus();
            }
            Msg::PdfSelection { session, tab, from, payload } => self.on_pdf_selection(&session, &tab, &from, &payload),
            Msg::Host(cmd) => self.on_host(cmd),
        }
    }

    /// Calls a DevTools protocol method on a tab, or on one of its attached targets (`target`).
    async fn tab_cdp(&self, session: &str, tab: &str, target: Option<&str>, method: &str, params: Value) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        let found = self.with_tab(session, tab, |t| {
            let done = move |r| {
                let _ = tx.send(r);
            };
            match target {
                Some(sid) => t.cdp_session(sid, method, &params, done),
                None => t.cdp(method, &params, done),
            }
        });
        if found.is_none() {
            return Err(anyhow!("no tab {tab}"));
        }
        rx.await.map_err(|_| anyhow!("the browser panel did not answer"))?
    }

    /// The built-in PDF viewer keeps its text selection inside the plugin, out of the page script's
    /// reach. Attaches to the viewer's frames once they exist and installs a listener there that
    /// reports the selection after each mouse-up (see PDF_JS).
    fn hook_pdf(&self, session: &str, tab: &str) {
        let (b, s, t) = (self.clone(), session.to_string(), tab.to_string());
        spawn_forever(async move {
            for _ in 0..40 {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                match b.try_hook_pdf(&s, &t).await {
                    Ok(true) => return,
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!("PDF selection: {e:#}");
                        return;
                    }
                }
            }
        });
    }

    /// False while the viewer's frames are not there yet.
    async fn try_hook_pdf(&self, s: &str, t: &str) -> Result<bool> {
        let me = self.tab_cdp(s, t, None, "Target.getTargetInfo", json!({})).await.ok();
        let me = me.as_ref().and_then(|m| m.pointer("/targetInfo/targetId")).and_then(Value::as_str).map(String::from);
        let all = self.tab_cdp(s, t, None, "Target.getTargets", json!({})).await?;
        let infos = all["targetInfos"].as_array().cloned().unwrap_or_default();
        let url = self.with_tab(s, t, Tab::url).unwrap_or_default();
        let ours = |parent: &str| match &me {
            Some(id) => parent == id,
            None => infos.iter().any(|i| i["targetId"] == parent && i["type"] == "page" && i["url"] == url.as_str()),
        };
        let Some(viewer) = infos.iter().find(|i| i["type"] == "webview" && ours(i["parentId"].as_str().unwrap_or_default())) else { return Ok(false) };
        let Some(plugin) = infos.iter().find(|i| i["type"] == "iframe" && i["parentId"] == viewer["targetId"]) else { return Ok(false) };
        let attach = |target: &Value| self.tab_cdp(s, t, None, "Target.attachToTarget", json!({ "targetId": target["targetId"], "flatten": true }));
        let viewer = attach(viewer).await?["sessionId"].as_str().unwrap_or_default().to_string();
        let plugin = attach(plugin).await?["sessionId"].as_str().unwrap_or_default().to_string();
        self.tab_cdp(s, t, Some(&plugin), "Runtime.addBinding", json!({ "name": tab::PDF_BINDING })).await?;
        let r = self.tab_cdp(s, t, Some(&plugin), "Runtime.evaluate", json!({ "expression": PDF_JS.replace("__BINDING__", tab::PDF_BINDING) })).await?;
        eval_result(r)?;
        self.with_tab(s, t, |tab| *tab.pdf.borrow_mut() = Some(tab::PdfHook { plugin, viewer }));
        Ok(true)
    }

    /// Hands the PDF selection to the page script, which shows the "Ask mymux" bubble at that point.
    fn on_pdf_selection(&self, session: &str, tab: &str, from: &str, payload: &str) {
        let Some(Some(hook)) = self.with_tab(session, tab, |t| t.pdf.borrow().clone()) else { return };
        if hook.plugin != from {
            return;
        }
        let v: Value = serde_json::from_str(payload).unwrap_or_default();
        let text = clip(v["text"].as_str().unwrap_or_default(), 20000);
        let (x, y) = (v["x"].as_f64().unwrap_or(-1.0), v["y"].as_f64().unwrap_or(-1.0));
        let (b, s, t) = (self.clone(), session.to_string(), tab.to_string());
        spawn_forever(async move {
            // The plugin sits below the viewer's toolbar.
            let at = "(() => { const e = document.querySelector('embed'); const r = e ? e.getBoundingClientRect() : { left: 0, top: 0 }; return [r.left, r.top] })()";
            let off = b.tab_cdp(&s, &t, Some(&hook.viewer), "Runtime.evaluate", json!({ "expression": at, "returnByValue": true })).await.and_then(eval_result).unwrap_or_default();
            let dx = off.get(0).and_then(Value::as_f64).unwrap_or(0.0);
            let dy = off.get(1).and_then(Value::as_f64).unwrap_or(0.0);
            let (x, y) = if x < 0.0 || y < 0.0 { (-1.0, -1.0) } else { (x + dx, y + dy) };
            b.with_tab(&s, &t, |tab| tab.eval(&format!("window.__mymux&&window.__mymux.pdfSelection({},{x},{y})", json!(text))));
        });
    }

    /// A message from the page script of a tab (selection bubble, element picker).
    fn on_page(&self, session: &str, tab: &str, msg: Value) {
        let str_of = |k: &str| msg.get(k).and_then(Value::as_str).map(String::from);
        let quick = str_of("quick").filter(|q| self.inner.quick.borrow().iter().any(|(id, _)| id == q));
        match msg.get("t").and_then(Value::as_str).unwrap_or("") {
            "hello" => {
                // A new document: its script reports a login form again if it has one.
                if self.with_tab(session, tab, |t| t.login.replace(false)) == Some(true) {
                    self.dirty(session);
                }
                self.push_config(Some((session, tab)));
                if msg.get("pdf").and_then(Value::as_bool) == Some(true) {
                    self.hook_pdf(session, tab);
                }
            }
            "sel" => {
                let text = str_of("text").unwrap_or_default();
                if text.trim().is_empty() {
                    return;
                }
                match str_of("action").as_deref() {
                    Some("google") => {
                        let _ = self.add_tab(session, Some(&google_url(&text)));
                    }
                    Some("ask") => {
                        let Some((title, url)) = self.with_tab(session, tab, |t| (t.title(), t.url())) else { return };
                        self.emit(BrowserEvent::Ask {
                            session_id: session.to_string(),
                            text: clip(&text, 20000),
                            title,
                            url: source_url(url),
                            quick_id: quick,
                        });
                    }
                    _ => {}
                }
            }
            "login" => {
                let on = msg.get("on").and_then(Value::as_bool) == Some(true);
                if self.with_tab(session, tab, |t| t.login.replace(on) != on) == Some(true) {
                    self.dirty(session);
                }
            }
            "loginSeen" | "loginNow" => {
                let (src, user, pass) = (str_of("src").unwrap_or_default(), str_of("user").unwrap_or_default(), str_of("pass").unwrap_or_default());
                if msg["t"] == "loginNow" {
                    let asked = self.with_tab(session, tab, |t| t.want_login.take().is_some_and(|at| at.elapsed() < LOGIN_ANSWER));
                    if asked == Some(true) {
                        self.finish_login(session, tab, Some((src, clip(&user, 500), pass)));
                    }
                } else if !pass.is_empty() && pass.len() <= 1000 {
                    let user = clip(&user, 500);
                    let key = tab::SeenLogin::key(&src, &user, &pass);
                    let seen = tab::SeenLogin { url: src, user, pass, at: std::time::Instant::now() };
                    let kept = self.with_tab(session, tab, |t| {
                        let new = t.saved_login.get() != key;
                        *t.seen.borrow_mut() = new.then_some(seen);
                        new
                    });
                    if kept == Some(true) {
                        self.dirty(session);
                        // The button goes away again once the kept login is too old.
                        let (b, s) = (self.clone(), session.to_string());
                        spawn_forever(async move {
                            tokio::time::sleep(tab::SeenLogin::KEEP).await;
                            b.dirty(&s);
                        });
                    }
                }
            }
            "pickEnd" => {
                let ended = {
                    let mut sessions = self.inner.sessions.borrow_mut();
                    match sessions.get_mut(session) {
                        Some(s) if s.picking.as_deref() == Some(tab) => {
                            s.picking = None;
                            true
                        }
                        _ => false,
                    }
                };
                if ended {
                    self.dirty(session);
                }
            }
            "el" => {
                let Some(el) = msg.get("el").cloned().and_then(|v| serde_json::from_value::<PickedElement>(v).ok()) else { return };
                let num = |k: &str, d: f64| msg.get(k).and_then(Value::as_f64).unwrap_or(d);
                let clip_rect = element_clip(el.rect, num("sx", 0.0), num("sy", 0.0), num("vw", 1e5), num("vh", 1e5), num("dpr", 1.0));
                let tx = self.inner.tx.clone();
                let s = session.to_string();
                let found = self.with_tab(session, tab, |t| {
                    let element = ElementRef {
                        id: uuid::Uuid::new_v4().to_string(),
                        url: source_url(t.url()),
                        title: t.title(),
                        tag: clip(&el.tag, 300),
                        selector: clip(&el.selector, 1000),
                        text: clip(&el.text, 500),
                        html: clip(&el.html, 2000),
                        image: None,
                    };
                    match clip_rect {
                        Some(c) => t.cdp("Page.captureScreenshot", &json!({ "format": "png", "clip": c }), move |r| {
                            let image = r.ok().and_then(|v| v.get("data").and_then(Value::as_str).map(String::from));
                            let _ = tx.send(Msg::ElementReady { session: s, element: ElementRef { image, ..element }, quick });
                        }),
                        None => {
                            let _ = tx.send(Msg::ElementReady { session: s, element, quick });
                        }
                    }
                });
                let _ = found;
            }
            _ => {}
        }
    }

    fn on_host(&self, cmd: Cmd) {
        let (sid, uses_panel) = cmd.session();
        if uses_panel {
            self.emit(BrowserEvent::Activity(sid.to_string()));
        }
        match cmd {
            Cmd::Navigate(s, url, r) => {
                let _ = r.send(self.go(&s, &url));
            }
            Cmd::OpenFile(s, path, r) => {
                let b = self.clone();
                spawn_forever(async move {
                    let _ = r.send(b.show_file(&s, &path).await);
                });
            }
            Cmd::State(s, r) => {
                let _ = r.send(self.state(&s));
            }
            Cmd::Eval(s, js, r) => {
                let params = json!({ "expression": js, "awaitPromise": true, "returnByValue": true, "userGesture": true });
                self.cdp_with(&s, "Runtime.evaluate", params, move |res| {
                    let _ = r.send(res.and_then(eval_result));
                });
            }
            Cmd::Cdp(s, method, params, r) => self.cdp_with(&s, &method, params, move |res| {
                let _ = r.send(res);
            }),
            Cmd::Back(s, r) => {
                let ok = self.with_active(&s, Tab::back).is_some();
                let _ = r.send(if ok { Ok(()) } else { Err(anyhow!("the browser panel is not open")) });
            }
            Cmd::NewTab(s, url, r) => {
                self.ensure(&s);
                let url = url.as_deref().and_then(normalize_input);
                let _ = r.send(self.add_tab(&s, url.as_deref()));
            }
            Cmd::SelectTab(s, tab, r) => {
                let exists = self.with_tab(&s, &tab, |_| ()).is_some();
                if exists {
                    self.select_tab(&s, &tab);
                }
                let _ = r.send(if exists { Ok(()) } else { Err(anyhow!("no tab {tab}")) });
            }
            Cmd::CloseTab(s, tab, r) => {
                let exists = self.with_tab(&s, &tab, |_| ()).is_some();
                if exists {
                    self.close_tab(&s, &tab);
                }
                let _ = r.send(if exists { Ok(()) } else { Err(anyhow!("no tab {tab}")) });
            }
            Cmd::TabList(s, r) => {
                let list = self
                    .state(&s)
                    .map(|st| {
                        st.tabs
                            .into_iter()
                            .map(|t| TabInfo { active: t.id == st.active_tab, id: t.id, title: t.title, url: t.url })
                            .collect()
                    })
                    .unwrap_or_default();
                let _ = r.send(list);
            }
            Cmd::DebugLog(s, clear, r) => {
                let _ = r.send(self.debug_log(&s, clear));
            }
        }
    }
}

/// How long the page has to answer a click on "save login".
const LOGIN_ANSWER: std::time::Duration = std::time::Duration::from_millis(1500);

/// Whether the "save login" button shows for a tab: its page has a login form, or sent one a moment
/// ago from the same site, and logins of the site can be saved (https, or http on this machine).
fn login_offer(tab: &Tab) -> bool {
    let Some(origin) = mymux_store::credentials::login_origin(&tab.url()) else { return false };
    tab.login.get() || tab.seen.borrow().as_ref().is_some_and(|l| l.fresh() && mymux_store::credentials::login_origin(&l.url).as_deref() == Some(&origin))
}

/// The real file behind a URL made for a document, so asks and element refs name the file.
fn source_url(url: String) -> String {
    mymux_store::documents::source_of_viewable_url(&url).unwrap_or(url)
}

/// CDP clip (document CSS pixels) around an element seen at `r` in the viewport, with some margin,
/// scaled so the picture is at most 1200 pixels wide. None when too little of it is on screen.
fn element_clip(r: Rect, sx: f64, sy: f64, vw: f64, vh: f64, dpr: f64) -> Option<Value> {
    const PAD: f64 = 8.0;
    let x = (r.x - PAD).max(0.0);
    let y = (r.y - PAD).max(0.0);
    let width = (vw - x).min(r.width + PAD * 2.0 - (x - (r.x - PAD)));
    let height = (vh - y).min(r.height + PAD * 2.0 - (y - (r.y - PAD)));
    if width < 2.0 || height < 2.0 {
        return None;
    }
    let scale = (1200.0 / (width * dpr.max(0.1))).min(1.0);
    Some(json!({ "x": x + sx, "y": y + sy, "width": width, "height": height, "scale": scale }))
}

/// Runs in the frame of the PDF viewer that hosts the plugin: after a mouse-up (or Shift/Ctrl+A) it
/// asks the plugin for the selected text (the viewer's own getSelectedText message) and reports it
/// with the pointer position through the DevTools binding; a click or scroll reports an empty text.
const PDF_JS: &str = r#"(() => {
  if (window.__mymuxPdfHooked) return true
  window.__mymuxPdfHooked = true
  const report = __BINDING__
  const plugin = () => document.querySelector('embed')
  const selected = () => new Promise((resolve) => {
    const e = plugin()
    if (!e || !e.postMessage) return resolve('')
    const done = (text) => { e.removeEventListener('message', on); clearTimeout(timer); resolve(text) }
    const on = (m) => { if (m.data && m.data.type === 'getSelectedTextReply') done(m.data.selectedText || '') }
    const timer = setTimeout(() => done(''), 1000)
    e.addEventListener('message', on)
    e.postMessage({ type: 'getSelectedText' })
  })
  let seq = 0
  const ask = (x, y) => {
    const n = ++seq
    setTimeout(async () => { const text = await selected(); if (n === seq) report(JSON.stringify({ text, x, y })) }, 40)
  }
  const clear = () => { seq++; report(JSON.stringify({ text: '', x: -1, y: -1 })) }
  addEventListener('mouseup', (e) => { if (e.button === 0) ask(e.clientX, e.clientY) }, true)
  addEventListener('keyup', (e) => { if (e.key === 'Shift' || e.shiftKey || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a')) ask(-1, -1) }, true)
  addEventListener('mousedown', clear, true)
  addEventListener('wheel', clear, { capture: true, passive: true })
  return true
})()"#;

/// Find-in-page for runtimes without the WebView2 find API: (text, backwards, again) → {matches, active}.
const FIND_JS: &str = r#"(q, back, again) => {
  const st = window.__mymuxFind || (window.__mymuxFind = { k: 0 })
  if (!again) { getSelection().removeAllRanges(); st.k = 0 }
  const found = window.find(q, false, back, true, false, false, false)
  const hay = ((document.body && document.body.innerText) || '').toLowerCase()
  const needle = q.toLowerCase()
  let n = 0
  for (let i = hay.indexOf(needle); i !== -1; i = hay.indexOf(needle, i + needle.length)) n++
  if (!found || n === 0) return { matches: n, active: 0 }
  st.k = again ? ((st.k - 1 + (back ? -1 : 1) + n) % n) + 1 : 1
  return { matches: n, active: st.k }
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_inside() {
        let c = element_clip(Rect { x: 100.0, y: 50.0, width: 200.0, height: 40.0 }, 0.0, 300.0, 1000.0, 800.0, 1.0).unwrap();
        assert_eq!(c, json!({ "x": 92.0, "y": 342.0, "width": 216.0, "height": 56.0, "scale": 1.0 }));
    }

    #[test]
    fn clip_edges() {
        // Starts left of the viewport: the margin is cut, the width shrinks by the same amount.
        let c = element_clip(Rect { x: 2.0, y: 2.0, width: 50.0, height: 20.0 }, 0.0, 0.0, 1000.0, 800.0, 1.0).unwrap();
        assert_eq!(c["x"], 0.0);
        assert_eq!(c["width"], 60.0);
        // Wider than 1200 device pixels: scaled down.
        let c = element_clip(Rect { x: 10.0, y: 10.0, width: 984.0, height: 100.0 }, 0.0, 0.0, 1000.0, 800.0, 2.0).unwrap();
        assert!((c["scale"].as_f64().unwrap() - 1200.0 / (998.0 * 2.0)).abs() < 1e-9);
        // Off screen.
        assert!(element_clip(Rect { x: 1200.0, y: 10.0, width: 50.0, height: 50.0 }, 0.0, 0.0, 1000.0, 800.0, 1.0).is_none());
    }
}
