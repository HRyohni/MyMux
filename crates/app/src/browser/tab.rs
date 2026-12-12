//! One tab: a child WebView2 of the main window plus the COM event handlers wry does not cover
//! (loading, history, downloads with progress, find-in-page, keyboard shortcuts, zoom).

use super::util::unique_download_path;
use super::Msg;
use anyhow::{anyhow, Result};
use dioxus::desktop::wry::{self, NewWindowResponse, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};
use mymux_core::types::{BrowserShortcut, DownloadInfo};
use serde_json::Value;
use mymux_core::debug_log::{self, DebugCapture};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};

const PAGE_JS: &str = include_str!("page.js");
/// Name of the binding through which the PDF viewer's frame reports the selected text.
pub const PDF_BINDING: &str = "__mymuxPdfSelection";
pub const BLANK: &str = "about:blank";

/// DevTools sessions of the PDF viewer's frames, attached to read the plugin's text selection.
#[derive(Debug, Default, Clone)]
pub struct PdfHook {
    /// The frame that hosts the PDF plugin.
    pub plugin: String,
    /// The viewer page around it (toolbar), for the plugin's position.
    pub viewer: String,
}

pub struct Tab {
    pub id: String,
    pub view: WebView,
    pub core: ICoreWebView2,
    pub controller: ICoreWebView2Controller,
    pub env: ICoreWebView2Environment,
    /// The native find bar API (WebView2 runtime 1.0.2849+); None falls back to window.find.
    pub find: Option<ICoreWebView2Find>,
    pub loading: Rc<Cell<bool>>,
    /// Console messages and failed requests of the current page.
    pub debug: Rc<RefCell<DebugCapture>>,
    pub pdf: RefCell<Option<PdfHook>>,
    /// The page shows a password field (reported by the page script).
    pub login: Cell<bool>,
    /// The login last sent from a form of this tab, kept a short while for the "save login" button.
    pub seen: RefCell<Option<SeenLogin>>,
    /// When the user clicked "save login"; the page's answer is only taken right after that.
    pub want_login: Cell<Option<Instant>>,
    /// Hash of the login saved last from this tab, so the same login sent again offers nothing new.
    pub saved_login: Cell<u64>,
    _receivers: Vec<ICoreWebView2DevToolsProtocolEventReceiver>,
}

impl Tab {
    pub fn url(&self) -> String {
        self.view.url().unwrap_or_default()
    }

    pub fn title(&self) -> String {
        let mut p = PWSTR::null();
        unsafe { self.core.DocumentTitle(&mut p) }.map(|_| take_pwstr(p)).unwrap_or_default()
    }

    pub fn is_blank(&self) -> bool {
        let url = self.url();
        url.is_empty() || url == BLANK
    }

    pub fn history(&self) -> (bool, bool) {
        let (mut back, mut fwd) = (false.into(), false.into());
        unsafe {
            let _ = self.core.CanGoBack(&mut back);
            let _ = self.core.CanGoForward(&mut fwd);
        }
        (back.as_bool(), fwd.as_bool())
    }

    pub fn zoom(&self) -> f64 {
        let mut z = 1.0;
        let _ = unsafe { self.controller.ZoomFactor(&mut z) };
        z
    }

    pub fn set_zoom(&self, z: f64) {
        let _ = unsafe { self.controller.SetZoomFactor(z) };
    }

    pub fn load(&self, url: &str) -> Result<()> {
        self.loading.set(true);
        self.view.load_url(url).map_err(|e| anyhow!("{e}"))
    }

    pub fn back(&self) {
        let _ = unsafe { self.core.GoBack() };
    }

    pub fn forward(&self) {
        let _ = unsafe { self.core.GoForward() };
    }

    pub fn reload(&self) {
        self.loading.set(true);
        let _ = unsafe { self.core.Reload() };
    }

    pub fn dev_tools(&self) {
        let _ = unsafe { self.core.OpenDevToolsWindow() };
    }

    /// Calls a DevTools protocol method; `done` gets the parsed reply. If the call cannot even be
    /// made, `done` is dropped uncalled (a oneshot sender inside it then reports the failure).
    pub fn cdp(&self, method: &str, params: &Value, done: impl FnOnce(Result<Value>) + 'static) {
        call_cdp(&self.core, None, method, params, done);
    }

    /// Like `cdp`, on a target attached with Target.attachToTarget (flatten), such as the PDF viewer's frames.
    pub fn cdp_session(&self, session_id: &str, method: &str, params: &Value, done: impl FnOnce(Result<Value>) + 'static) {
        call_cdp(&self.core, Some(session_id), method, params, done);
    }

    pub fn eval(&self, js: &str) {
        let _ = self.view.evaluate_script(js);
    }

    pub fn find_start(&self, text: &str) -> bool {
        let Some(find) = &self.find else { return false };
        let Ok(env15) = self.env.cast::<ICoreWebView2Environment15>() else { return false };
        unsafe {
            let Ok(opts) = env15.CreateFindOptions() else { return false };
            let _ = opts.SetFindTerm(&HSTRING::from(text));
            let _ = opts.SetSuppressDefaultFindDialog(true);
            let _ = opts.SetShouldHighlightAllMatches(true);
            find.Start(&opts, &FindStartCompletedHandler::create(Box::new(|_| Ok(())))).is_ok()
        }
    }

    pub fn find_step(&self, forward: bool) {
        if let Some(find) = &self.find {
            let _ = unsafe { if forward { find.FindNext() } else { find.FindPrevious() } };
        }
    }

    pub fn find_stop(&self) {
        if let Some(find) = &self.find {
            let _ = unsafe { find.Stop() };
        }
    }
}

/// A login a page sent with its form. Only kept in memory, for a few minutes.
pub struct SeenLogin {
    /// The page the form was on.
    pub url: String,
    pub user: String,
    pub pass: String,
    pub at: Instant,
}

impl SeenLogin {
    pub const KEEP: Duration = Duration::from_secs(180);

    pub fn fresh(&self) -> bool {
        self.at.elapsed() < Self::KEEP
    }

    /// Tells logins apart without keeping another copy of the password.
    pub fn key(url: &str, user: &str, pass: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (mymux_store::credentials::login_origin(url), user, pass).hash(&mut h);
        h.finish()
    }
}

pub struct TabSpec<'a> {
    pub session: &'a str,
    pub tab: &'a str,
    pub url: &'a str,
    pub bounds: wry::Rect,
    pub tx: UnboundedSender<Msg>,
    /// The environment of the first tab, shared by all others (one browser process).
    pub env: Option<ICoreWebView2Environment>,
    pub data_dir: PathBuf,
}

pub fn create(window: &dioxus::desktop::tao::window::Window, spec: TabSpec) -> Result<Tab> {
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let script = PAGE_JS.replace("__MYMUX_NONCE__", &nonce);
    let (session, tab_id) = (spec.session.to_string(), spec.tab.to_string());
    let tx = spec.tx.clone();

    let mut context = wry::WebContext::new(Some(spec.data_dir.clone()));
    let mut builder = match &spec.env {
        Some(env) => WebViewBuilder::new().with_environment(env.clone()),
        None => WebViewBuilder::new_with_web_context(&mut context),
    };
    builder = builder
        .with_url(spec.url)
        .with_bounds(spec.bounds)
        .with_visible(false)
        .with_focused(false)
        .with_background_color((15, 17, 21, 255))
        .with_devtools(true)
        .with_hotkeys_zoom(false)
        .with_initialization_script(script)
        .with_document_title_changed_handler({
            let (tx, s) = (tx.clone(), session.clone());
            move |_| {
                let _ = tx.send(Msg::Dirty(s.clone()));
            }
        })
        .with_new_window_req_handler({
            let (tx, s) = (tx.clone(), session.clone());
            move |url, _| {
                let _ = tx.send(Msg::NewTab { session: s.clone(), url });
                NewWindowResponse::Deny
            }
        });
    let view = builder.build_as_child(window).map_err(|e| anyhow!("WebView2: {e}"))?;
    let core = view.webview();
    let controller = view.controller();
    let env = view.environment();
    let loading = Rc::new(Cell::new(true));
    let debug = Rc::new(RefCell::new(DebugCapture::new()));
    let mut receivers = Vec::new();
    let find = core.cast::<ICoreWebView2_28>().ok().and_then(|w| unsafe { w.Find() }.ok());

    unsafe {
        let mut token = Default::default();
        let dirty = |tx: &UnboundedSender<Msg>, s: &str| {
            let _ = tx.send(Msg::Dirty(s.to_string()));
        };
        // Page messages straight from WebView2: wry's IPC handler panics on file:// pages, whose
        // source URL is not a valid http::Uri.
        {
            let (tx, s, t) = (tx.clone(), session.clone(), tab_id.clone());
            core.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut p = PWSTR::null();
                    if args.TryGetWebMessageAsString(&mut p).is_err() {
                        return Ok(());
                    }
                    let Ok(mut msg) = serde_json::from_str::<Value>(&take_pwstr(p)) else { return Ok(()) };
                    // Only messages signed by our own script; the page can post too.
                    if msg.get("n").and_then(Value::as_str) == Some(nonce.as_str()) {
                        // The address of the document that sent it, from WebView2 rather than the page.
                        let mut src = PWSTR::null();
                        let src = if args.Source(&mut src).is_ok() { take_pwstr(src) } else { String::new() };
                        if let Value::Object(m) = &mut msg {
                            m.insert("src".into(), Value::String(src));
                        }
                        let _ = tx.send(Msg::Ipc { session: s.clone(), tab: t.clone(), msg });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        {
            let (tx, s, t, loading, debug) = (tx.clone(), session.clone(), tab_id.clone(), loading.clone(), debug.clone());
            core.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, _| {
                    loading.set(true);
                    // Like the DevTools console: each page starts a new log.
                    if let Ok(mut d) = debug.try_borrow_mut() {
                        d.clear();
                    }
                    let _ = tx.send(Msg::Navigated { session: s.clone(), tab: t.clone() });
                    dirty(&tx, &s);
                    Ok(())
                })),
                &mut token,
            )?;
        }
        {
            let (tx, s, loading) = (tx.clone(), session.clone(), loading.clone());
            core.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                    loading.set(false);
                    dirty(&tx, &s);
                    Ok(())
                })),
                &mut token,
            )?;
        }
        {
            let (tx, s) = (tx.clone(), session.clone());
            core.add_SourceChanged(&SourceChangedEventHandler::create(Box::new(move |_, _| { dirty(&tx, &s); Ok(()) })), &mut token)?;
        }
        {
            let (tx, s) = (tx.clone(), session.clone());
            core.add_HistoryChanged(&HistoryChangedEventHandler::create(Box::new(move |_, _| { dirty(&tx, &s); Ok(()) })), &mut token)?;
        }
        {
            let (tx, s) = (tx.clone(), session.clone());
            controller
                .add_ZoomFactorChanged(&ZoomFactorChangedEventHandler::create(Box::new(move |_, _| { dirty(&tx, &s); Ok(()) })), &mut token)?;
        }
        {
            let (tx, s) = (tx.clone(), session.clone());
            controller.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    args.KeyEventKind(&mut kind)?;
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                        return Ok(());
                    }
                    let mut key = 0u32;
                    args.VirtualKey(&mut key)?;
                    let down = |vk: u16| GetKeyState(vk as i32) < 0;
                    if let Some(action) = shortcut(key, down(VK_CONTROL.0), down(VK_SHIFT.0), down(VK_MENU.0)) {
                        args.SetHandled(true)?;
                        let _ = tx.send(Msg::Key { session: s.clone(), action });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        if let Some(find) = &find {
            let report = {
                let (tx, s, t) = (tx.clone(), session.clone(), tab_id.clone());
                move |f: Option<ICoreWebView2Find>| {
                    let Some(f) = f else { return Ok(()) };
                    let (mut count, mut index) = (0, 0);
                    f.MatchCount(&mut count)?;
                    f.ActiveMatchIndex(&mut index)?;
                    let _ = tx.send(Msg::Find {
                        session: s.clone(),
                        tab: t.clone(),
                        matches: count.max(0) as u32,
                        // 1-based like Electron's activeMatchOrdinal; -1 when there is none.
                        active: index.max(0) as u32,
                    });
                    Ok(())
                }
            };
            let r2 = report.clone();
            find.add_MatchCountChanged(&FindMatchCountChangedEventHandler::create(Box::new(move |f, _| report(f))), &mut token)?;
            find.add_ActiveMatchIndexChanged(&FindActiveMatchIndexChangedEventHandler::create(Box::new(move |f, _| r2(f))), &mut token)?;
        }
        // Console and network events for the debug log; the PDF viewer's selection binding.
        for name in debug_log::EVENTS.iter().copied().chain(["Runtime.bindingCalled"]) {
            let receiver = core.GetDevToolsProtocolEventReceiver(&HSTRING::from(name))?;
            let (debug, tx, s, t) = (debug.clone(), tx.clone(), session.clone(), tab_id.clone());
            receiver.add_DevToolsProtocolEventReceived(
                &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut p = PWSTR::null();
                    args.ParameterObjectAsJson(&mut p)?;
                    let params: Value = serde_json::from_str(&take_pwstr(p)).unwrap_or_default();
                    let from = args
                        .cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()
                        .ok()
                        .map(|a| {
                            let mut sid = PWSTR::null();
                            let _ = a.SessionId(&mut sid);
                            take_pwstr(sid)
                        })
                        .unwrap_or_default();
                    if name == "Runtime.bindingCalled" {
                        if params.get("name").and_then(Value::as_str) == Some(PDF_BINDING) {
                            let payload = params.get("payload").and_then(Value::as_str).unwrap_or_default().to_string();
                            let _ = tx.send(Msg::PdfSelection { session: s.clone(), tab: t.clone(), from, payload });
                        }
                        return Ok(());
                    }
                    // Only the page itself; attached frames (the PDF viewer) have a session of their own.
                    if from.is_empty() {
                        if let Ok(mut d) = debug.try_borrow_mut() {
                            d.on_event(name, &params, &chrono::Local::now().format("%H:%M:%S").to_string());
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            receivers.push(receiver);
        }
        for (method, params) in [
            ("Runtime.enable", serde_json::json!({})),
            ("Log.enable", serde_json::json!({})),
            // Small buffers: response bodies are never read.
            ("Network.enable", serde_json::json!({ "maxTotalBufferSize": 1_000_000, "maxResourceBufferSize": 100_000 })),
        ] {
            call_cdp(&core, None, method, &params, move |r| {
                if let Err(e) = r {
                    tracing::warn!("{method}: {e}");
                }
            });
        }
        if let Ok(core4) = core.cast::<ICoreWebView2_4>() {
            let (tx, s) = (tx.clone(), session.clone());
            core4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        start_download(&args, &s, &tx)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
    }

    Ok(Tab { id: spec.tab.to_string(), view, core, controller, env, find, loading, debug, pdf: RefCell::default(), login: Cell::new(false), seen: RefCell::default(), want_login: Cell::new(None), saved_login: Cell::new(0), _receivers: receivers })
}

/// Calls a DevTools protocol method on the page, or on an attached target's session.
fn call_cdp(core: &ICoreWebView2, session: Option<&str>, method: &str, params: &Value, done: impl FnOnce(Result<Value>) + 'static) {
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |res, json: String| {
        done(match res {
            Ok(()) => serde_json::from_str(&json).map_err(Into::into),
            Err(e) => Err(anyhow!("{}", if json.is_empty() { e.message() } else { json })),
        });
        Ok(())
    }));
    let (m, p) = (HSTRING::from(method), HSTRING::from(params.to_string()));
    let r = unsafe {
        match session {
            None => core.CallDevToolsProtocolMethod(&m, &p, &handler),
            Some(sid) => core.cast::<ICoreWebView2_11>().and_then(|c| c.CallDevToolsProtocolMethodForSession(&HSTRING::from(sid), &m, &p, &handler)),
        }
    };
    if let Err(e) = r {
        tracing::warn!("CallDevToolsProtocolMethod {method}: {e}");
    }
}

/// The panel's own keys: the page has keyboard focus, so the app window never sees them.
pub fn shortcut(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<Key> {
    const F12: u32 = 0x7B;
    if vk == F12 && !ctrl && !alt {
        return Some(Key::DevTools);
    }
    if !ctrl || alt {
        return None;
    }
    Some(match (vk, shift) {
        (0x46, false) => Key::Shortcut(BrowserShortcut::Find),
        (0x54, false) => Key::Shortcut(BrowserShortcut::NewTab),
        (0x57, false) => Key::Shortcut(BrowserShortcut::CloseTab),
        (0x45, true) => Key::Shortcut(BrowserShortcut::Pick),
        // = / + on the main keys and the keypad
        (0xBB | 0x6B, _) => Key::Zoom(Some(0.1)),
        (0xBD | 0x6D, _) => Key::Zoom(Some(-0.1)),
        (0x30 | 0x60, false) => Key::Zoom(None),
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    Shortcut(BrowserShortcut),
    /// A step, or None to reset.
    Zoom(Option<f64>),
    DevTools,
}

/// Saves the download straight to the Downloads folder (" (n)" when the name is taken) and reports progress.
unsafe fn start_download(args: &ICoreWebView2DownloadStartingEventArgs, session: &str, tx: &UnboundedSender<Msg>) -> windows::core::Result<()> {
    let mut p = PWSTR::null();
    args.ResultFilePath(&mut p)?;
    let suggested = PathBuf::from(take_pwstr(p));
    let name = suggested.file_name().and_then(|n| n.to_str()).unwrap_or("download").to_string();
    let dir = dirs::download_dir().or_else(|| suggested.parent().map(PathBuf::from)).unwrap_or_default();
    let path = unique_download_path(&dir, &name);
    args.SetResultFilePath(&HSTRING::from(path.as_os_str()))?;
    // No download flyout: the panel shows the download itself.
    args.SetHandled(true)?;

    let op = args.DownloadOperation()?;
    let info = DownloadInfo {
        id: uuid::Uuid::new_v4().to_string(),
        session_id: session.to_string(),
        filename: path.file_name().and_then(|n| n.to_str()).unwrap_or(&name).to_string(),
        path: path.to_string_lossy().into_owned(),
        received: 0,
        total: 0,
        state: "progressing".into(),
    };
    let report = {
        let tx = tx.clone();
        move |op: &ICoreWebView2DownloadOperation, info: &DownloadInfo| {
            let (mut received, mut total) = (0i64, 0i64);
            let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
            let _ = op.BytesReceived(&mut received);
            let _ = op.TotalBytesToReceive(&mut total);
            let _ = op.State(&mut state);
            let _ = op.InterruptReason(&mut reason);
            let state = match state {
                COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "completed",
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => "cancelled",
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => "interrupted",
                _ => "progressing",
            };
            let _ = tx.send(Msg::Download(DownloadInfo {
                received: received.max(0) as u64,
                total: total.max(0) as u64,
                state: state.into(),
                ..info.clone()
            }));
        }
    };
    report(&op, &info);
    let mut token = Default::default();
    {
        let (report, info) = (report.clone(), info.clone());
        let last = Cell::new(Instant::now());
        op.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                if let Some(op) = op {
                    if last.get().elapsed() >= Duration::from_millis(250) {
                        last.set(Instant::now());
                        report(&op, &info);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    op.add_StateChanged(
        &StateChangedEventHandler::create(Box::new(move |op, _| {
            if let Some(op) = op {
                report(&op, &info);
            }
            Ok(())
        })),
        &mut token,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(shortcut(0x46, true, false, false), Some(Key::Shortcut(BrowserShortcut::Find)));
        assert_eq!(shortcut(0x46, false, false, false), None);
        assert_eq!(shortcut(0x45, true, true, false), Some(Key::Shortcut(BrowserShortcut::Pick)));
        assert_eq!(shortcut(0x45, true, false, false), None);
        assert_eq!(shortcut(0x7B, false, false, false), Some(Key::DevTools));
        assert_eq!(shortcut(0xBB, true, true, false), Some(Key::Zoom(Some(0.1))));
        assert_eq!(shortcut(0x30, true, false, false), Some(Key::Zoom(None)));
        assert_eq!(shortcut(0x54, true, false, true), None);
    }
}
