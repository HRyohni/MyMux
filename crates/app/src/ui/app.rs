//! The root: wires the agent, the browser panel, the tray and the page bridge to the store, runs the
//! keyboard shortcuts, persists settings and the workspace, and lays out sidebar, panes and dialogs.

use super::bridge::dispatch;
use super::chat::Chat;
use super::common::close_top_modal;
use super::composer::CARETS;
use super::guide::{Guide, GUIDE_KEY};
use super::broadcast::BroadcastModal;
use super::git_modal::GitModal;
use super::inbox::InboxModal;
use super::overview::OverviewModal;
use super::palette::{PaletteModal, GIT_FOR};
use super::selection_bubble::{selection_from, SELECTION};
use super::settings_modal::{SettingsModal, KEY_RECORD};
use super::sidebar::{Sidebar, TuckStrip};
use super::welcome::Welcome;
use super::window_controls::{ResizeEdges, WindowControls, MAXIMIZED};
use super::browser_panel::BROWSER_FIND;
use super::side_panel::{show_side, SideTab};
use super::usage_view::{UsageModal, USAGE_OPEN};
use crate::actions::{ask_about, element_context, element_images, open_session, quote_selection, restore_workspace, send_quick_ask, session_defaults, toggle_pick};
use crate::browser::{self, BrowserEvent};
use crate::platform;
use crate::runtime::{agent, browser as panel, js, js_str, post, set_agent, set_browser, take_receiver, DevCommand, UiMsg, SETTINGS, STORE};
use crate::state::keys::{action_for, ActionId, KeyLike, ACTIONS};
use crate::state::layout::{leaves, Dir, Layout};
use crate::state::reducer::InfoLevel;
use crate::state::settings;
use crate::state::store::{Place, WORKSPACE_KEY};
use crate::storage;
use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::trayicon::menu::{Menu, MenuItem, PredefinedMenuItem};
use dioxus::desktop::{use_tray_icon_event_handler, use_tray_menu_event_handler, use_wry_event_handler, window};
use dioxus::prelude::*;
use futures_util::StreamExt;
use mymux_agent::AgentManager;
use mymux_core::types::PermissionAnswer;
use mymux_core::{t, tv, AgentEvent, EventSender};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The tray menu's items and the icon, kept for the life of the app.
struct Tray {
    icon: Option<dioxus::desktop::trayicon::TrayIcon>,
    show: String,
    quit: String,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    static RESTORED: Cell<bool> = const { Cell::new(false) };
    static QUICK_HOTKEY: RefCell<Option<dioxus::desktop::ShortcutHandle>> = const { RefCell::new(None) };
}

static SEQ: AtomicU64 = AtomicU64::new(1);

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// A conversation's title for notifications; the untouched default title is shown in the chosen language.
fn title_of(session_id: &str) -> String {
    match STORE.peek().sessions.get(session_id).map(|s| s.meta.title.clone()) {
        None => "Claude".into(),
        Some(s) if s == "Novi razgovor" => t("Novi razgovor"),
        Some(s) => s,
    }
}

/// Tells the user something needs them while the window is not in front.
fn notify(session_id: &str, body: String) {
    if !window().is_focused() {
        platform::toast(&body, Some(session_id.to_string()));
    }
}

fn play_done(is_error: bool) {
    js(format!("mymuxSound({is_error})"));
}

fn handle_agent(ev: AgentEvent) {
    match ev {
        AgentEvent::Message { session_id, msg } => {
            STORE.write().apply_message(&session_id, &msg);
            if msg["type"] == "result" {
                let is_error = msg["is_error"].as_bool().unwrap_or(false);
                STORE.write().mark_finished(&session_id, is_error);
                if SETTINGS.peek().sound {
                    play_done(is_error);
                }
                notify(&session_id, format!("{} · {}", title_of(&session_id), if is_error { t("greška") } else { t("gotovo") }));
            }
        }
        AgentEvent::Meta(meta) => STORE.write().apply_meta(meta),
        AgentEvent::Permission(req) => {
            let what = match req.tool_name.as_str() {
                "AskUserQuestion" => t("ima pitanje"),
                "ExitPlanMode" => t("plan čeka pregled"),
                tool => tv("čeka odobrenje ({tool})", &[("tool", &tool)]),
            };
            notify(&req.session_id, format!("{} · {what}", title_of(&req.session_id)));
            if let Ok(mode) = std::env::var("MYMUX_AUTOANSWER") {
                let id = req.request_id.clone();
                let delay = std::env::var("MYMUX_AUTOANSWER_DELAY").ok().and_then(|d| d.parse().ok()).unwrap_or(2500);
                spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    let answer = if mode == "deny" { PermissionAnswer::Deny { message: None } } else { PermissionAnswer::Allow { updated_permissions: None, updated_input: None } };
                    agent().answer_permission(&id, answer);
                });
            }
            STORE.write().add_permission(req);
        }
        AgentEvent::PermissionResolved { session_id, request_id } => STORE.write().resolve_permission(&session_id, &request_id),
        AgentEvent::Elicitation(req) => {
            notify(&req.session_id, format!("{} · {}", title_of(&req.session_id), tv("MCP server {name} traži unos", &[("name", &req.server_name)])));
            STORE.write().add_elicitation(req);
        }
        AgentEvent::ElicitationResolved { session_id, request_id } => STORE.write().resolve_elicitation(&session_id, &request_id),
        AgentEvent::Login(req) => {
            notify(&req.session_id, format!("{} · {}", title_of(&req.session_id), tv("želi se prijaviti ({account})", &[("account", &req.account.name)])));
            STORE.write().add_login(req);
        }
        AgentEvent::LoginResolved { session_id, request_id } => STORE.write().resolve_login(&session_id, &request_id),
        AgentEvent::Error { session_id, error } => STORE.write().add_info(&session_id, error, InfoLevel::Error),
        // Claude uses the browser: show it, also when the side panel shows the terminal or the board.
        AgentEvent::BrowserActivity { session_id } => show_side(&session_id, SideTab::Browser),
        AgentEvent::Team { team, change } => super::team_panel::on_team(*team, change),
    }
}

fn handle_browser(ev: BrowserEvent) {
    match ev {
        BrowserEvent::State(state) => STORE.write().apply_browser_state(state),
        BrowserEvent::Activity(sid) => STORE.write().set_browser_open(&sid, true),
        BrowserEvent::Download(mut d) => {
            // A download whose page is unknown is shown in the focused conversation.
            let known = STORE.peek().sessions.contains_key(&d.session_id);
            if !known {
                match STORE.peek().focused_session() {
                    Some(s) => d.session_id = s,
                    None => return,
                }
            }
            STORE.write().apply_download(d);
        }
        BrowserEvent::Find(r) => {
            BROWSER_FIND.write().insert(r.session_id.clone(), (r.matches, r.active));
        }
        BrowserEvent::Shortcut(sid, shortcut) => {
            use mymux_core::types::BrowserShortcut;
            match shortcut {
                BrowserShortcut::Find => STORE.write().set_browser_find_open(&sid, true),
                BrowserShortcut::Pick => toggle_pick(&sid),
                BrowserShortcut::NewTab => panel().new_tab(&sid, None),
                BrowserShortcut::CloseTab => {
                    let tab = STORE.peek().sessions.get(&sid).and_then(|s| s.browser.as_ref().map(|b| b.active_tab.clone()));
                    if let Some(tab) = tab {
                        panel().close_tab(&sid, &tab);
                    }
                }
            }
        }
        BrowserEvent::Ask { session_id, text, title, url, quick_id } => {
            if !STORE.peek().sessions.contains_key(&session_id) {
                return;
            }
            match quick_id {
                Some(q) => send_quick_ask(&session_id, &quote_selection(&text, Some((&title, &url))), &q, vec![]),
                None => ask_about(&session_id, &text, Some((&title, &url))),
            }
        }
        BrowserEvent::Element { session_id, element, quick_id } => {
            let Some(ended) = STORE.peek().sessions.get(&session_id).map(|s| s.meta.ended) else { return };
            match quick_id {
                Some(q) if !ended => send_quick_ask(&session_id, &element_context(&element), &q, element_images(std::slice::from_ref(&element))),
                _ => STORE.write().add_element(&session_id, element),
            }
        }
        BrowserEvent::Notice { session_id, text, ok } => super::browser_panel::show_notice(&session_id, text, ok),
    }
}

/// Runs a keyboard shortcut action against the focused pane (also from the palette).
pub fn run_action(action: ActionId) {
    let (pane, session) = {
        let st = STORE.peek();
        (st.focused_pane(), st.focused_session())
    };
    let mut st = STORE.write();
    match action {
        ActionId::NewGroup => st.add_group(),
        ActionId::NextGroup | ActionId::PrevGroup => {
            let n = st.groups.len();
            let idx = st.groups.iter().position(|g| g.id == st.active_group).unwrap_or(0);
            let next = if action == ActionId::PrevGroup { (idx + n - 1) % n } else { (idx + 1) % n };
            let id = st.groups[next].id.clone();
            st.switch_group(&id);
        }
        ActionId::CloseGroup => {
            let id = st.active_group.clone();
            st.remove_group(&id);
        }
        ActionId::ToggleSidebar => st.toggle_sidebar(),
        ActionId::NewChat => st.set_pane_session(&pane, None),
        ActionId::SplitRight => {
            st.split_pane(&pane, Dir::Horizontal);
        }
        ActionId::SplitDown => {
            st.split_pane(&pane, Dir::Vertical);
        }
        ActionId::ClosePane => st.close_pane(&pane),
        ActionId::TuckPane => st.tuck_pane(&pane),
        ActionId::UntuckPane => {
            if let Some(last) = st.active().tucked.last().map(|t| t.session_id.clone()) {
                st.untuck_session(&last);
            }
        }
        ActionId::ToggleBrowser => {
            if let Some(sid) = session {
                let open = st.sessions.get(&sid).is_some_and(|s| s.browser_open);
                st.set_browser_open(&sid, !open);
            }
        }
        ActionId::Find => {
            if let Some(sid) = session {
                st.set_find_open(&sid, true);
            }
        }
        ActionId::Settings => st.settings_open = !st.settings_open,
        ActionId::Overview => st.overview_open = !st.overview_open,
        ActionId::Inbox => st.inbox_open = !st.inbox_open,
        ActionId::Palette => st.palette_open = !st.palette_open,
        ActionId::Usage => {
            let open = *USAGE_OPEN.peek();
            *USAGE_OPEN.write() = !open;
        }
    }
}

fn handle_bridge(m: Value) {
    match m["t"].as_str().unwrap_or("") {
        "drag" => window().drag(),
        "max" => window().toggle_maximized(),
        "action" => {
            let key = m["action"].as_str().unwrap_or("");
            if let Some(a) = ACTIONS.iter().find(|a| a.key == key) {
                run_action(a.id);
            }
        }
        "group" => {
            let n = m["n"].as_u64().unwrap_or(0) as usize;
            let id = STORE.peek().groups.get(n.wrapping_sub(1)).map(|g| g.id.clone());
            if let Some(id) = id {
                STORE.write().switch_group(&id);
            }
        }
        "pick" => {
            if let Some(sid) = STORE.peek().focused_session() {
                toggle_pick(&sid);
            }
        }
        "escape" => {
            close_top_modal();
        }
        "guide" => *GUIDE_KEY.write() = Some((m["key"].as_str().unwrap_or("").to_string(), next_seq())),
        "record" => {
            let k = KeyLike {
                key: m["key"].as_str().unwrap_or("").into(),
                ctrl: m["ctrl"].as_bool().unwrap_or(false),
                shift: m["shift"].as_bool().unwrap_or(false),
                alt: m["alt"].as_bool().unwrap_or(false),
                meta: m["meta"].as_bool().unwrap_or(false),
            };
            *KEY_RECORD.write() = Some((k, next_seq()));
        }
        "caret" => {
            if let (Some(id), Some(pos)) = (m["id"].as_str(), m["pos"].as_u64()) {
                let mut c = CARETS.write();
                if c.get(id) != Some(&(pos as usize)) {
                    c.insert(id.to_string(), pos as usize);
                }
            }
        }
        "paste" => {
            let id = m["id"].as_str().unwrap_or("").to_string();
            dispatch(&format!("paste:{id}"), m);
        }
        "sel" => *SELECTION.write() = selection_from(&m["sel"]),
        "pie" => {
            let key = m["key"].as_str().unwrap_or("").to_string();
            dispatch(&format!("pie:{key}"), m);
        }
        "split" => {
            let id = m["id"].as_str().unwrap_or("").to_string();
            dispatch(&format!("split:{id}"), m);
        }
        "virt" => {
            let id = m["id"].as_str().unwrap_or("").to_string();
            dispatch(&format!("virt:{id}"), m);
        }
        // Page-side measurements of the dev scripts (MYMUX_DEV_JS).
        "log" => println!("[mymux js] {}", m["text"].as_str().unwrap_or("")),
        "drop" => {
            let target = m["target"].as_str().unwrap_or("").to_string();
            if let (Some("session"), Some(pane)) = (m["kind"].as_str(), target.strip_prefix("pane:")) {
                let sid = m["value"].as_str().unwrap_or("").to_string();
                STORE.write().move_session(&sid, pane);
            } else {
                dispatch(&target, m);
            }
        }
        _ => {}
    }
}

fn handle_ui(msg: UiMsg) {
    match msg {
        UiMsg::Agent(ev) => handle_agent(ev),
        UiMsg::Browser(ev) => handle_browser(ev),
        UiMsg::Reveal(sid) => {
            platform::reveal();
            if let Some(sid) = sid.filter(|s| STORE.peek().sessions.contains_key(s)) {
                STORE.write().show_session(&sid);
            }
        }
        UiMsg::Update(status) => super::system_settings::on_update(status),
        UiMsg::RestartForUpdate => super::system_settings::restart_for_update(),
        UiMsg::QuickAsk(cap) => super::quick_popup::open_popup(cap),
        UiMsg::QuickSend(q) => super::quick_popup::quick_send(q),
        UiMsg::Dev(cmd) => match cmd {
            DevCommand::Resume { sdk_session_id, cwd } => {
                spawn(async move {
                    let opts = mymux_core::types::CreateSessionOptions { resume: Some(sdk_session_id), ..session_defaults(&cwd) };
                    if let Err(e) = open_session(Place::Focused, opts, false).await {
                        tracing::warn!("autoresume failed: {e:#}");
                    }
                });
            }
            DevCommand::Split(dir) => {
                let pane = STORE.peek().focused_pane();
                STORE.write().split_pane(&pane, dir);
            }
            DevCommand::ToggleSidebar => STORE.write().toggle_sidebar(),
        },
        UiMsg::Quit => {
            if let Some(a) = crate::runtime::agent_opt() {
                a.close_all();
            }
            crate::terminal::kill_all();
            crate::updater::apply_staged(false);
            std::process::exit(0);
        }
    }
}

fn install_tray() {
    let menu = Menu::new();
    let show = MenuItem::new(t("Prikaži mymux"), true, None);
    let quit = MenuItem::new(t("Zatvori"), true, None);
    let _ = menu.append_items(&[&show, &PredefinedMenuItem::separator(), &quit]);
    let icon = platform::icon_rgba().and_then(|(rgba, w, h)| dioxus::desktop::trayicon::Icon::from_rgba(rgba, w, h).ok());
    let tray = dioxus::desktop::trayicon::init_tray_icon(menu, icon);
    let _ = tray.set_tooltip(Some("mymux"));
    TRAY.with(|t| *t.borrow_mut() = Some(Tray { icon: Some(tray), show: show.id().0.clone(), quit: quit.id().0.clone() }));
}

/// Dev aids: MYMUX_AUTOPROMPT sends a prompt on startup, MYMUX_SCREENSHOT captures the window to a PNG.
async fn dev_hooks() {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let cwd = env("MYMUX_CWD").unwrap_or_else(|| std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default());
    let mut dev_session = None;
    let prompt = env("MYMUX_AUTOPROMPT");
    let auto_open = env("MYMUX_AUTOOPEN");
    if prompt.is_some() || auto_open.is_some() || env("MYMUX_AUTOURL").is_some() {
        // MYMUX_DEV_LEAD makes it a lead ("Voditelj") with its team diagram open.
        let lead = env("MYMUX_DEV_LEAD").map(|_| mymux_core::team::TeamRole::lead(&uuid::Uuid::new_v4().to_string()));
        let opts = mymux_core::types::CreateSessionOptions {
            cwd: cwd.clone(),
            permission_mode: Some(env("MYMUX_MODE").unwrap_or_else(|| "default".into())),
            model: env("MYMUX_MODEL"),
            title: lead.as_ref().map(|_| t("Voditelj")),
            team: lead,
            ..Default::default()
        };
        match agent().create_session(opts) {
            Ok(meta) => {
                dev_session = Some(meta.id.clone());
                STORE.write().apply_meta(meta.clone());
                if meta.team.is_some() {
                    show_side(&meta.id, SideTab::Team);
                }
                if let Some(prompt) = prompt {
                    let id = meta.id.clone();
                    spawn(async move {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let images = env("MYMUX_AUTOIMAGE")
                            .and_then(|p| std::fs::read(p).ok())
                            .map(|b| vec![mymux_core::types::ImageAttachment { media_type: "image/png".into(), data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b) }])
                            .unwrap_or_default();
                        if let Err(e) = agent().send(&id, &prompt, images, false) {
                            tracing::warn!("autoprompt failed: {e:#}");
                        }
                    });
                }
                if let Some(url) = env("MYMUX_AUTOURL") {
                    let id = meta.id.clone();
                    spawn(async move {
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        STORE.write().set_browser_open(&id, true);
                        panel().navigate(&id, &url);
                    });
                }
                if let Some(path) = auto_open {
                    let id = meta.id.clone();
                    spawn(async move {
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        STORE.write().set_browser_open(&id, true);
                        panel().open_file(&id, Some(path));
                    });
                }
            }
            Err(e) => tracing::warn!("dev session not created: {e:#}"),
        }
    }
    if let Some(ms) = env("MYMUX_TOGGLE_SIDEBAR").and_then(|v| v.parse::<u64>().ok()) {
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            post(UiMsg::Dev(DevCommand::ToggleSidebar));
        });
    }
    // MYMUX_DEV_QUICKASK opens the quick-ask window with that text, as the hotkey would.
    if let Some(text) = env("MYMUX_DEV_QUICKASK") {
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            let p = window().outer_position().map(|p| (p.x + 200, p.y + 200)).unwrap_or((200, 200));
            post(UiMsg::QuickAsk(crate::quick_ask::Capture { text, cursor: p }));
        });
    }
    if let Some(dir) = env("MYMUX_AUTOSPLIT") {
        post(UiMsg::Dev(DevCommand::Split(if dir == "vertical" { Dir::Vertical } else { Dir::Horizontal })));
    }
    if let Some(target) = env("MYMUX_AUTORESUME") {
        let cwd = cwd.clone();
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            let c = cwd.clone();
            let list = crate::runtime::blocking(move || mymux_store::transcripts::list_sessions(Some(&c), 80)).await;
            let id = if target == "latest" { list.first().map(|s| s.session_id.clone()) } else { Some(target) };
            if let Some(id) = id {
                post(UiMsg::Dev(DevCommand::Resume { sdk_session_id: id, cwd }));
            }
        });
    }
    // MYMUX_DEV_JS runs page scripts at the MYMUX_DEV_JS_DELAY times (ms, comma separated; scripts split on `;;`), for UI tests.
    if let Some(code) = env("MYMUX_DEV_JS") {
        let delays: Vec<u64> = env("MYMUX_DEV_JS_DELAY").unwrap_or_else(|| "3000".into()).split(',').filter_map(|d| d.trim().parse().ok()).collect();
        for (script, delay) in code.split(";;").map(str::to_string).zip(delays) {
            spawn(async move {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                js(script);
            });
        }
    }
    // MYMUX_DEV_CDP sends DevTools protocol calls ("Method {json}", split on `;;`) to the dev session's
    // browser tab at the MYMUX_DEV_CDP_DELAY times: real input for browser panel tests.
    if let (Some(calls), Some(dev)) = (env("MYMUX_DEV_CDP"), dev_session.clone()) {
        let delays: Vec<u64> = env("MYMUX_DEV_CDP_DELAY").unwrap_or_else(|| "5000".into()).split(',').filter_map(|d| d.trim().parse().ok()).collect();
        for (call, delay) in calls.split(";;").map(str::to_string).zip(delays) {
            let dev = dev.clone();
            spawn(async move {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let (method, params) = call.trim().split_once(' ').unwrap_or((call.trim(), "{}"));
                let r = panel().cdp(&dev, method, serde_json::from_str(params).unwrap_or_default()).await;
                println!("[mymux] cdp {method} -> {r:?}");
            });
        }
    }
    if let Some(shot) = env("MYMUX_SCREENSHOT") {
        let delays: Vec<u64> = env("MYMUX_SCREENSHOT_DELAY").unwrap_or_else(|| "8000".into()).split(',').filter_map(|d| d.trim().parse().ok()).collect();
        let many = delays.len() > 1;
        for (i, delay) in delays.into_iter().enumerate() {
            let shot = shot.clone();
            let dev = dev_session.clone();
            spawn(async move {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let file = if many { regex::Regex::new(r"(?i)\.png$").unwrap().replace(&shot, format!("-{}.png", i + 1).as_str()).into_owned() } else { shot };
                match platform::capture_window(&file) {
                    Ok(()) => println!("[mymux] screenshot -> {file}"),
                    Err(e) => eprintln!("[mymux] screenshot failed: {e:#}"),
                }
                if let Some(dev) = dev {
                    if let Ok(png) = panel().capture(&dev).await {
                        if let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, png) {
                            let _ = std::fs::write(regex::Regex::new(r"(?i)\.png$").unwrap().replace(&file, "-browser.png").as_ref(), bytes);
                        }
                    }
                }
            });
        }
    }
}

#[component]
fn PaneTree(layout: Layout) -> Element {
    let (focused, multi) = {
        let st = STORE.read();
        (st.focused_pane(), leaves(&st.active().layout).len() > 1)
    };
    match layout {
        Layout::Leaf { id, session_id } => {
            let border = if !multi { "" } else if id == focused { "border border-accent/50" } else { "border border-border" };
            let pid = id.clone();
            rsx! {
                div {
                    class: "h-full min-h-0 flex flex-col bg-bg {border}",
                    "data-drop": "session:pane:{id}",
                    onmousedown: move |_| STORE.write().focus_pane(&pid),
                    if let Some(sid) = session_id {
                        // A lead's pane shows the worker picked in its diagram, the diagram stays.
                        if let Some(w) = super::team_panel::VIEWING.read().get(&sid).filter(|w| STORE.read().sessions.contains_key(*w)).cloned() {
                            Chat { key: "{w}", session_id: w, pane_id: id.clone(), side: Some(sid.clone()) }
                        } else {
                            Chat { key: "{sid}", session_id: sid.clone(), pane_id: id.clone() }
                        }
                    } else {
                        Welcome { key: "{id}", pane_id: id.clone() }
                    }
                }
            }
        }
        Layout::Split { id, dir, a, b } => rsx! {
            super::split::Split {
                key_id: id.clone(),
                ids: (a.id().to_string(), b.id().to_string()),
                vertical: dir == Dir::Vertical,
                default_pct: 50.0,
                min_a: 280.0,
                min_b: 280.0,
                first: rsx! { PaneTree { layout: (*a).clone() } },
                second: rsx! { PaneTree { layout: (*b).clone() } },
            }
        },
    }
}

#[component]
pub fn App() -> Element {
    // The browser panel and the agent live as long as the window.
    use_hook(|| {
        let (b, host) = browser::init(window(), |ev| post(UiMsg::Browser(ev)));
        set_browser(b);
        set_agent(AgentManager::new(EventSender::new(|ev| post(UiMsg::Agent(ev))), host));
        install_tray();
        super::markdown::warm_up();
        crate::updater::start();
    });
    // Closing the main window ends the app: the quick-ask window goes too, a staged update is put in place.
    use_drop(|| {
        super::quick_popup::close_popup();
        crate::updater::apply_staged(false);
    });

    // The quick-ask hotkey follows the settings.
    use_effect(|| {
        let (on, combo) = {
            let s = SETTINGS.read();
            (s.quick_ask_enabled && !super::system_settings::RECORDING(), s.quick_ask_hotkey.clone())
        };
        QUICK_HOTKEY.with(|h| {
            if let Some(old) = h.borrow_mut().take() {
                window().remove_shortcut(old);
            }
            let mut error = None;
            if let (true, Some(hk)) = (on, crate::quick_ask::parse_hotkey(&combo)) {
                match window().create_shortcut(hk, |state| {
                    if state == dioxus::desktop::HotKeyState::Pressed {
                        crate::quick_ask::trigger();
                    }
                }) {
                    Ok(handle) => *h.borrow_mut() = Some(handle),
                    Err(_) => error = Some(tv("{combo} je zauzet (koristi ga druga aplikacija).", &[("combo", &combo)])),
                }
            }
            if *super::system_settings::HOTKEY_ERROR.peek() != error {
                *super::system_settings::HOTKEY_ERROR.write() = error;
            }
        });
    });

    // Everything other threads report.
    use_future(|| async {
        let Some(mut rx) = take_receiver() else { return };
        while let Some(msg) = rx.next().await {
            handle_ui(msg);
        }
    });

    // The page bridge (assets/bridge.js, loaded with the page).
    use_future(|| async {
        let mut ev = document::eval("const q = window.__mymux.queue; window.__mymux.send = (m) => dioxus.send(m); q.forEach((m) => dioxus.send(m)); q.length = 0; await new Promise(() => {})");
        while let Ok(m) = ev.recv::<Value>().await {
            handle_bridge(m);
        }
    });

    // Scheduled prompts, for the life of the window (also while it sits in the tray).
    use_future(super::schedules::run_scheduler);

    // Dev hooks first (their sessions own the initial pane), then the saved workspace.
    use_future(|| async {
        dev_hooks().await;
        restore_workspace().await;
        RESTORED.with(|r| r.set(true));
    });

    // Settings: theme, zoom, the quick asks of the pie, shortcuts known to the page; saved on every change.
    use_effect(|| {
        let s = SETTINGS.read().clone();
        crate::updater::set_auto(s.auto_update);
        agent().set_max_workers(s.max_workers as usize);
        js(format!("document.documentElement.dataset.theme = {}", js_str(&s.theme)));
        let zoom = s.zoom.clamp(0.5, 2.0);
        window().set_zoom_level(zoom);
        panel().set_ui_zoom(zoom);
        panel().set_quick_asks(s.quick_asks.iter().map(|q| (q.id.clone(), q.name.clone())).collect());
        let names: Vec<String> = s.quick_asks.iter().map(|q| q.name.clone()).collect();
        // Combo -> action, the first action on the list winning like in the original.
        let mut map = serde_json::Map::new();
        for a in ACTIONS {
            let combo = s.keys.get(a.key).cloned().unwrap_or_else(|| a.combo.to_string());
            if action_for(&combo, &s.keys) == Some(a.id) && !map.contains_key(&combo) {
                map.insert(combo, Value::String(a.key.into()));
            }
        }
        js(format!(
            "__mymux.quickNames = {}; __mymux.keys = {}; __mymux.cancelLabel = {}",
            serde_json::to_string(&names).unwrap_or_default(),
            Value::Object(map),
            js_str(&t("Odustani"))
        ));
        settings::save(&s);
    });

    // The store: the workspace is saved shortly after every change; the tray and taskbar show what waits.
    let mut save_gen = use_signal(|| 0u64);
    let mut last_saved = use_signal(String::new);
    let mut last_activity = use_signal(|| (usize::MAX, usize::MAX));
    use_effect(move || {
        let st = STORE.read();
        let waiting = st.sessions.values().filter(|s| s.waiting()).count();
        let running = st.sessions.values().filter(|s| s.meta.running).count();
        js(format!("__mymux.modal = {}; __mymux.guide = {}", st.overlays > 0, st.guide_open || !SETTINGS.peek().onboarded));
        if (waiting, running) != *last_activity.peek() {
            last_activity.set((waiting, running));
            let parts: Vec<String> = [
                (waiting > 0).then(|| tv("{n} čeka tebe", &[("n", &waiting)])),
                (running > 0).then(|| tv("{n} radi", &[("n", &running)])),
            ]
            .into_iter()
            .flatten()
            .collect();
            let tip = if parts.is_empty() { "mymux".to_string() } else { format!("mymux · {}", parts.join(" · ")) };
            TRAY.with(|t| {
                if let Some(Some(icon)) = t.borrow().as_ref().map(|t| t.icon.as_ref()) {
                    let _ = icon.set_tooltip(Some(tip));
                }
            });
            platform::flash(waiting > 0);
        }
        if !RESTORED.with(|r| r.get()) {
            return;
        }
        let json = serde_json::to_string(&st.workspace()).unwrap_or_default();
        drop(st);
        if json == *last_saved.peek() {
            return;
        }
        let gen = *save_gen.peek() + 1;
        save_gen.set(gen);
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if *save_gen.peek() == gen {
                storage::set(WORKSPACE_KEY, &json);
                last_saved.set(json);
            }
        });
    });

    // A finished turn stops being unread once its conversation is on screen.
    use_effect(|| {
        let unseen = {
            let st = STORE.read();
            st.visible_sessions().iter().any(|id| st.sessions.get(id).is_some_and(|s| s.unread.is_some()))
        };
        if unseen {
            STORE.write().mark_visible_read();
        }
    });

    use_wry_event_handler(|event, _| {
        if let Event::WindowEvent { event, .. } = event {
            match event {
                WindowEvent::Resized(_) => {
                    let max = window().is_maximized();
                    if max != *MAXIMIZED.peek() {
                        *MAXIMIZED.write() = max;
                    }
                }
                WindowEvent::Focused(true) => platform::flash(false),
                WindowEvent::CloseRequested => {
                    super::quick_popup::close_popup();
                    if let Some(a) = crate::runtime::agent_opt() {
                        a.close_all();
                    }
                    crate::terminal::kill_all();
                }
                _ => {}
            }
        }
    });
    use_tray_menu_event_handler(|ev| {
        let (show, quit) = TRAY.with(|t| t.borrow().as_ref().map(|t| (t.show.clone(), t.quit.clone()))).unwrap_or_default();
        if ev.id.0 == show {
            post(UiMsg::Reveal(None));
        } else if ev.id.0 == quit {
            post(UiMsg::Quit);
        }
    });
    use_tray_icon_event_handler(|ev| {
        if let dioxus::desktop::trayicon::TrayIconEvent::Click { button: dioxus::desktop::trayicon::MouseButton::Left, .. } = ev {
            post(UiMsg::Reveal(None));
        }
    });

    let (layout, gid, settings_open, overview_open, guide_open) = {
        let st = STORE.read();
        let g = st.active();
        (g.layout.clone(), g.id.clone(), st.settings_open, st.overview_open, st.guide_open)
    };
    let (inbox_open, palette_open, broadcast) = {
        let st = STORE.read();
        (st.inbox_open, st.palette_open, st.broadcast.clone())
    };
    let git_for = GIT_FOR.read().clone();
    let show_guide = guide_open || !SETTINGS.read().onboarded;

    rsx! {
        div { class: "flex h-full",
            WindowControls {}
            ResizeEdges {}
            Sidebar {}
            main { class: "flex-1 min-w-0 min-h-0 flex flex-col bg-bg",
                div { class: "flex-1 min-h-0 flex flex-col",
                    PaneTree { key: "{gid}", layout }
                }
            }
            TuckStrip {}
            if settings_open {
                SettingsModal { on_close: move |_| STORE.write().settings_open = false }
            }
            if overview_open {
                OverviewModal { on_close: move |_| STORE.write().overview_open = false }
            }
            if inbox_open {
                InboxModal { on_close: move |_| STORE.write().inbox_open = false }
            }
            if palette_open {
                PaletteModal { on_close: move |_| STORE.write().palette_open = false }
            }
            if let Some(group_id) = broadcast {
                BroadcastModal { key: "{group_id}", group_id: group_id.clone(), on_close: move |_| STORE.write().broadcast = None }
            }
            if let Some((cwd, pane_id, mode)) = git_for {
                GitModal { cwd, pane_id, mode, on_close: move |_| *GIT_FOR.write() = None }
            }
            if USAGE_OPEN() {
                UsageModal {}
            }
            if super::new_app::NEW_APP_OPEN() {
                super::new_app::NewAppModal {}
            }
            if let Some(lead) = super::team_panel::TEAM_FULL() {
                super::team_panel::TeamFull { key: "{lead}", lead_session: lead.clone() }
            }
            if show_guide {
                Guide {}
            }
        }
    }
}
