//! The quick-ask window of the global hotkey: a small always-on-top window of its own (a separate
//! VirtualDom, so it gets everything as props and answers through the UI channel).

use crate::quick_ask::{place_popup, Capture, QuickSend};
use crate::runtime::{post, UiMsg, SETTINGS, STORE};
use dioxus::desktop::tao::dpi::PhysicalPosition;
use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::{use_wry_event_handler, window, Config, DesktopContext, LogicalSize, WindowBuilder};
use dioxus::prelude::*;
use mymux_core::t;
use std::cell::RefCell;

const W: f64 = 460.0;
const H: f64 = 380.0;

thread_local! {
    static POPUP: RefCell<Option<DesktopContext>> = const { RefCell::new(None) };
}

#[derive(Props, Clone, PartialEq)]
pub struct PopupProps {
    text: String,
    /// (session id, title) of the open conversations.
    sessions: Vec<(String, String)>,
    /// Preselected conversation; None is a new one.
    target: Option<String>,
    /// (id, name) of the quick asks.
    quick: Vec<(String, String)>,
}

/// Closes the popup if it is open.
pub fn close_popup() {
    if let Some(ctx) = POPUP.with(|p| p.borrow_mut().take()) {
        ctx.close();
    }
}

fn session_title(title: &str) -> String {
    if title == "Novi razgovor" { t("Novi razgovor") } else { title.to_string() }
}

/// Opens the popup near the cursor (main window's UI thread).
pub fn open_popup(cap: Capture) {
    close_popup();
    let (props, theme) = {
        let st = STORE.peek();
        let sessions: Vec<(String, String)> =
            st.order.iter().filter_map(|id| st.sessions.get(id)).filter(|s| !s.meta.ended).map(|s| (s.meta.id.clone(), session_title(&s.meta.title))).collect();
        // The conversation in the focused pane is the one last worked in.
        let target = st.focused_session().filter(|f| sessions.iter().any(|(id, _)| id == f)).or_else(|| sessions.first().map(|s| s.0.clone()));
        let s = SETTINGS.peek();
        let quick = s.quick_asks.iter().map(|q| (q.id.clone(), q.name.clone())).collect();
        (PopupProps { text: cap.text, sessions, target, quick }, s.theme.clone())
    };
    let main = window();
    let monitor = main.available_monitors().find(|m| {
        let (p, s) = (m.position(), m.size());
        (p.x..p.x + s.width as i32).contains(&cap.cursor.0) && (p.y..p.y + s.height as i32).contains(&cap.cursor.1)
    });
    let scale = monitor.as_ref().map_or(main.scale_factor(), |m| m.scale_factor());
    let size = ((W * scale) as i32, (H * scale) as i32);
    // Keep clear of a bottom taskbar.
    let rect = monitor.map_or((0, 0, 1920, 1080), |m| (m.position().x, m.position().y, m.position().x + m.size().width as i32, m.position().y + m.size().height as i32 - (48.0 * scale) as i32));
    let (x, y) = place_popup(cap.cursor, size, rect);

    let mut builder = WindowBuilder::new()
        .with_title("mymux")
        .with_inner_size(LogicalSize::new(W, H))
        .with_position(PhysicalPosition::new(x, y))
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top(true);
    #[cfg(windows)]
    {
        use dioxus::desktop::tao::platform::windows::WindowBuilderExtWindows;
        builder = builder.with_skip_taskbar(true);
    }
    if let Some(icon) = crate::platform::window_icon() {
        builder = builder.with_window_icon(Some(icon));
    }
    let index = format!(
        r#"<!doctype html><html lang="hr" data-theme="{theme}"><head><meta charset="UTF-8"><title>mymux</title><style>{}</style></head><body><div id="main"></div></body></html>"#,
        crate::APP_CSS
    );
    let cfg = Config::new().with_window(builder).with_menu(None).with_background_color((15, 17, 21, 255)).with_custom_index(index).with_disable_context_menu(!cfg!(debug_assertions));
    let pending = main.new_window(VirtualDom::new_with_props(QuickPopup, props), cfg);
    spawn(async move {
        let ctx = pending.await;
        ctx.set_focus();
        POPUP.with(|p| *p.borrow_mut() = Some(ctx));
    });
}

#[allow(non_snake_case)]
fn QuickPopup(props: PopupProps) -> Element {
    let PopupProps { text, sessions, target, quick } = props;
    let me = use_hook(window);
    let mut prompt = use_signal(String::new);
    let mut target = use_signal(|| target.unwrap_or_default());
    let mut focused_once = use_signal(|| false);
    let has_text = !text.trim().is_empty();
    let text2 = text.clone();
    let m = me.clone();
    let send = use_callback(move |quick_id: Option<String>| {
        let prompt = prompt.peek().trim().to_string();
        if quick_id.is_none() && prompt.is_empty() && text2.trim().is_empty() {
            return;
        }
        let target = Some(target.peek().clone()).filter(|t| !t.is_empty());
        post(UiMsg::QuickSend(QuickSend { target, text: text2.clone(), prompt, quick_id }));
        m.close();
    });

    // Clicking elsewhere dismisses it, like a menu.
    let m = me.clone();
    use_wry_event_handler(move |ev, _| {
        if let Event::WindowEvent { window_id, event, .. } = ev {
            if *window_id != m.id() {
                return;
            }
            match event {
                WindowEvent::Focused(true) => focused_once.set(true),
                WindowEvent::Focused(false) if *focused_once.peek() => m.close(),
                _ => {}
            }
        }
    });
    use_effect(|| {
        document::eval("setTimeout(() => document.getElementById('qa-prompt')?.focus(), 30)");
    });
    // UI checks: MYMUX_SCREENSHOT_POPUP captures this window, then MYMUX_DEV_QUICKASK_SEND sends that prompt.
    use_hook(move || {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let (shot, dev_prompt) = (env("MYMUX_SCREENSHOT_POPUP"), env("MYMUX_DEV_QUICKASK_SEND"));
        if shot.is_none() && dev_prompt.is_none() {
            return;
        }
        spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            if let Some(path) = shot {
                match crate::platform::capture_window(&path) {
                    Ok(()) => println!("[mymux] popup screenshot -> {path}"),
                    Err(e) => eprintln!("[mymux] popup screenshot failed: {e:#}"),
                }
            }
            if let Some(p) = dev_prompt {
                prompt.set(p);
                send(None);
            }
        });
    });

    let (m1, m2, m3) = (me.clone(), me.clone(), me.clone());
    rsx! {
        div {
            class: "h-full flex flex-col bg-bg-elev border border-border-strong text-fg",
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    m1.close();
                }
            },
            div { class: "flex items-center gap-2 px-3 h-9 border-b border-border select-none",
                onmousedown: move |_| m2.drag(),
                span { class: "text-[12.5px] font-semibold", "mymux" }
                span { class: "text-[12px] text-fg-faint", {t("Brzo pitanje")} }
                div { class: "flex-1" }
                button {
                    class: "w-6 h-6 flex items-center justify-center rounded-md text-fg-muted hover:text-fg hover:bg-bg-elev2",
                    title: t("Zatvori"),
                    onmousedown: move |e| e.stop_propagation(),
                    onclick: move |_| m3.close(),
                    "✕"
                }
            }
            div { class: "flex-1 min-h-0 flex flex-col gap-2.5 p-3",
                if has_text {
                    div { class: "max-h-28 overflow-auto whitespace-pre-wrap break-words text-[12.5px] text-fg-muted border-l-2 border-accent/60 pl-3", "{text}" }
                } else {
                    div { class: "text-[12px] text-fg-faint", {t("Ništa nije označeno. Napiši pitanje.")} }
                }
                textarea {
                    id: "qa-prompt",
                    class: "flex-1 min-h-0 resize-none bg-bg border border-border rounded-lg px-2.5 py-2 text-[13px] outline-none focus:border-border-strong",
                    placeholder: t("Pitaj nešto o tome… (Enter šalje)"),
                    value: "{prompt}",
                    oninput: move |e| prompt.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Enter && !e.modifiers().shift() {
                            e.prevent_default();
                            send(None);
                        }
                    },
                }
                if has_text && !quick.is_empty() {
                    div { class: "flex flex-wrap gap-1.5",
                        for (id, name) in quick.iter().cloned() {
                            button {
                                key: "{id}",
                                class: "px-2.5 py-1 rounded-full border border-border bg-bg text-[12px] hover:bg-bg-elev2 hover:border-border-strong",
                                onclick: move |_| send(Some(id.clone())),
                                "{name}"
                            }
                        }
                    }
                }
                div { class: "flex items-center gap-2",
                    select {
                        class: "flex-1 min-w-0 bg-bg border border-border rounded-lg px-2 py-1.5 text-[12.5px] outline-none focus:border-border-strong",
                        value: "{target}",
                        onchange: move |e| target.set(e.value()),
                        for (id, title) in sessions.iter() {
                            option { key: "{id}", value: "{id}", "{title}" }
                        }
                        option { value: "", {format!("+ {}", t("Novi razgovor"))} }
                    }
                    button {
                        class: "px-3 py-1.5 rounded-lg bg-accent text-white text-[12.5px] font-medium hover:brightness-110",
                        onclick: move |_| send(None),
                        {t("Pošalji")}
                    }
                }
            }
        }
    }
}

/// Puts what the popup sent into its conversation (a new one if none was chosen) and shows it.
pub fn quick_send(q: QuickSend) {
    use crate::actions::{open_session, quote_selection, send_quick_ask, session_defaults};
    use crate::state::store::Place;
    spawn(async move {
        let existing = q.target.clone().filter(|id| STORE.peek().sessions.contains_key(id));
        let sid = match existing {
            Some(id) => id,
            None => {
                let cwd = crate::storage::get("mymux.cwd").filter(|c| !c.is_empty()).or_else(|| dirs::home_dir().map(|h| h.to_string_lossy().into_owned())).unwrap_or_default();
                match open_session(Place::Focused, mymux_core::types::CreateSessionOptions { cwd: cwd.clone(), ..session_defaults(&cwd) }, false).await {
                    Ok(meta) => meta.id,
                    Err(e) => return tracing::warn!("quick ask: no session: {e:#}"),
                }
            }
        };
        let context = if q.text.trim().is_empty() { String::new() } else { quote_selection(&q.text, None) };
        let ended = STORE.peek().sessions.get(&sid).is_none_or(|s| s.meta.ended);
        match q.quick_id {
            Some(id) => send_quick_ask(&sid, &context, &id, vec![]),
            None if ended => STORE.write().append_draft(&sid, &format!("{context}{}", q.prompt)),
            None => {
                if let Err(e) = crate::runtime::agent().send(&sid, &format!("{context}{}", q.prompt), vec![], false) {
                    STORE.write().add_info(&sid, crate::runtime::err_text(&e), crate::state::reducer::InfoLevel::Error);
                }
            }
        }
        STORE.write().show_session(&sid);
        crate::platform::reveal();
    });
}
