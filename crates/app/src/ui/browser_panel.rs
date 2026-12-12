//! Chrome around the session's web views: address bar, tabs (pages and open files), zoom, find,
//! downloads and the file tree. The page itself is a native view laid over the placeholder, which
//! this component measures and reports.

use super::bridge::use_controls_inset;
use super::code_editor::{forget_doc, CodeEditor};
use super::common::Icon;
use super::file_tree::FileTree;
use super::icons;
use crate::actions::{open_file_in_panel, toggle_pick};
use crate::runtime::{browser, js_str, js_value, STORE};
use dioxus::prelude::*;
use crate::state::reducer::InfoLevel;
use mymux_core::debug_log::{format_debug_log, DebugLog};
use mymux_core::types::{DownloadInfo, Rect};
use mymux_core::{t, tv};
use std::collections::HashMap;
use std::time::Duration;

/// Find-in-page results per session (matches, active).
pub static BROWSER_FIND: GlobalSignal<HashMap<String, (u32, u32)>> = Signal::global(HashMap::new);

/// A short message shown under the toolbar per session (number, text, ok), such as "login saved".
pub static BROWSER_NOTICE: GlobalSignal<HashMap<String, (u64, String, bool)>> = Signal::global(HashMap::new);

/// Shows `text` under the session's browser toolbar for a few seconds.
pub fn show_notice(session_id: &str, text: String, ok: bool) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    BROWSER_NOTICE.write().insert(session_id.to_string(), (n, text, ok));
    let sid = session_id.to_string();
    dioxus::core::spawn_forever(async move {
        tokio::time::sleep(Duration::from_secs(if ok { 4 } else { 7 })).await;
        let mut all = BROWSER_NOTICE.write();
        if all.get(&sid).is_some_and(|v| v.0 == n) {
            all.remove(&sid);
        }
    });
}

fn mb(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / 1024.0 / 1024.0)
    } else {
        format!("{} kB", ((n as f64 / 1024.0).round() as u64).max(1))
    }
}

#[component]
fn DownloadRow(d: DownloadInfo) -> Element {
    let pct = (d.total > 0).then(|| ((d.received as f64 / d.total as f64) * 100.0).round() as u64);
    let status = match d.state.as_str() {
        "progressing" => match pct {
            Some(pct) => tv("{pct}% od {size}", &[("pct", &pct), ("size", &mb(d.total))]),
            None => mb(d.received),
        },
        "completed" => mb(d.received),
        "cancelled" => t("otkazano"),
        _ => t("prekinuto"),
    };
    let done = d.state == "completed";
    let (p1, p2) = (d.path.clone(), d.path.clone());
    rsx! {
        div { class: "flex items-center gap-2 px-2 h-7 text-[12px] min-w-0",
            if d.state == "progressing" {
                Icon { svg: icons::LOADER_2, size: 13, class: "animate-spin text-fg-muted" }
            } else {
                Icon { svg: icons::DOWNLOAD, size: 13, class: if done { "text-ok" } else { "text-danger" } }
            }
            button {
                disabled: !done,
                class: "truncate text-left enabled:hover:underline",
                title: if done { tv("Otvori {path}", &[("path", &d.path)]) } else { d.path.clone() },
                onclick: move |_| crate::browser::open_path(&p1),
                "{d.filename}"
            }
            span { class: "text-fg-faint shrink-0", "{status}" }
            if done {
                button { class: "shrink-0 text-fg-muted hover:text-fg", title: t("Prikaži u mapi"), onclick: move |_| crate::browser::show_in_folder(&p2),
                    Icon { svg: icons::FOLDER_OPEN, size: 13 }
                }
            }
        }
    }
}

/// How many entries of each kind the debug button puts in the message.
const DEBUG_LIMIT: usize = 50;

/// The active tab's console messages and failed requests as a block for the composer, so the user
/// can ask about them.
pub fn debug_block(log: &DebugLog) -> String {
    let body = format_debug_log(log, DEBUG_LIMIT);
    let fence = if body.contains("```") { "````" } else { "```" };
    format!("{}
{fence}text
{body}
{fence}

", t("Debug iz browser panela (konzola i neuspjeli zahtjevi):"))
}

fn send_debug(session_id: &str) {
    match browser().debug_log(session_id, false) {
        Ok(log) => STORE.write().append_draft(session_id, &debug_block(&log)),
        Err(e) => STORE.write().add_info(session_id, format!("{e:#}"), InfoLevel::Error),
    }
}

async fn confirm_close(name: &str) -> bool {
    rfd::AsyncMessageDialog::new()
        .set_title("mymux")
        .set_description(tv("Zatvoriti {name} bez spremanja izmjena?", &[("name", &name)]))
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show()
        .await
        == rfd::MessageDialogResult::Ok
}

fn close_file(session_id: String, path: String, dirty: bool) {
    spawn(async move {
        let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string();
        if dirty && !confirm_close(&name).await {
            return;
        }
        forget_doc(&session_id, &path);
        STORE.write().close_code(&session_id, &path);
    });
}

#[component]
pub fn BrowserPanel(session_id: String) -> Element {
    let sid = session_id.clone();
    let view = use_memo({
        let sid = sid.clone();
        move || {
            let st = STORE.read();
            st.sessions.get(&sid).map(|s| (s.browser.clone(), s.downloads.clone(), s.browser_find_open, s.code.clone(), s.meta.cwd.clone(), st.overlays > 0))
        }
    });
    let mut draft = use_signal(String::new);
    let mut editing = use_signal(|| false);
    let mut query = use_signal(String::new);
    let mut tree_open = use_signal(|| false);
    let bar_id = format!("browser-bar-{session_id}");
    let holder_id = format!("browser-holder-{session_id}");
    let inset = use_controls_inset(bar_id.clone());

    // Report where the page goes. Position-only changes (split drag) fire no event, so poll.
    use_future({
        let (sid, holder) = (sid.clone(), holder_id.clone());
        move || {
            let (sid, holder) = (sid.clone(), holder.clone());
            async move {
                let mut last = None;
                loop {
                    let r = js_value(format!("return mymuxUi.rect({})", js_str(&holder))).await;
                    if let Some(r) = r.and_then(|v| serde_json::from_value::<Rect>(v).ok()) {
                        let rect = Rect { x: r.x.round(), y: r.y.round(), width: r.width.round(), height: r.height.round() };
                        if last != Some(rect) {
                            last = Some(rect);
                            browser().set_bounds(&sid, rect);
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    });

    // The native view covers any DOM drawn over it, so it steps aside while a dialog is open.
    let hidden = view.read().as_ref().map(|v| v.5 || v.3.active.is_some()).unwrap_or(true);
    use_effect(use_reactive!(|(hidden, session_id)| browser().set_visible(&session_id, !hidden)));
    use_drop({
        let sid = sid.clone();
        move || browser().set_visible(&sid, false)
    });

    let url = view.read().as_ref().and_then(|v| v.0.as_ref().map(|b| b.url.clone())).unwrap_or_default();
    use_effect(use_reactive!(|(url)| {
        if !*editing.peek() {
            draft.set(url);
        }
    }));

    let find_open = view.read().as_ref().is_some_and(|v| v.2);
    let sid_find = sid.clone();
    use_effect(use_reactive!(|(find_open)| {
        let q = query();
        let sid = sid_find.clone();
        if !find_open {
            BROWSER_FIND.write().remove(&sid);
            browser().stop_find(&sid);
        } else if !q.is_empty() {
            browser().find(&sid, &q, true, false);
        } else {
            BROWSER_FIND.write().remove(&sid);
            browser().stop_find(&sid);
        }
    }));

    let Some((state, downloads, find_open, code, cwd, _)) = view() else { return rsx! {} };
    let active_code = code.active.clone();
    let tabs = state.as_ref().map(|s| s.tabs.clone()).unwrap_or_default();
    let zoom = state.as_ref().map(|s| s.zoom).unwrap_or(1.0);
    let picking = state.as_ref().is_some_and(|s| s.picking);
    let found = BROWSER_FIND.read().get(&sid).copied();
    let btn = "w-7 h-7 shrink-0 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-30 disabled:hover:bg-transparent";
    let small = "w-6 h-6 shrink-0 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-30";
    let s = |x: &str| x.to_string();
    let (s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15, s16) =
        (s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid), s(&sid));
    let (s17, s18) = (s(&sid), s(&sid));
    let login_form = state.as_ref().is_some_and(|s| s.login_form);
    let notice = BROWSER_NOTICE.read().get(&sid).cloned();

    let mut go = move |sid: &str| {
        let u = draft.peek().trim().to_string();
        editing.set(false);
        if !u.is_empty() {
            browser().navigate(sid, &u);
        }
    };

    rsx! {
        div { class: "flex flex-col h-full bg-bg-elev border-l border-border",
            div { id: "{bar_id}", class: "drag h-10 shrink-0 flex items-center gap-1 px-2 border-b border-border", style: "padding-right: {inset() + 8.0}px",
                div { class: "no-drag flex items-center gap-0.5",
                    button { class: btn, disabled: !state.as_ref().is_some_and(|s| s.can_go_back), title: t("Natrag"), onclick: move |_| browser().back(&s1),
                        Icon { svg: icons::ARROW_LEFT, size: 15 }
                    }
                    button { class: btn, disabled: !state.as_ref().is_some_and(|s| s.can_go_forward), title: t("Naprijed"), onclick: move |_| browser().forward(&s2),
                        Icon { svg: icons::ARROW_RIGHT, size: 15 }
                    }
                    button { class: btn, title: t("Osvježi"), onclick: move |_| browser().reload(&s3),
                        if state.as_ref().is_some_and(|s| s.loading) {
                            Icon { svg: icons::LOADER_2, size: 15, class: "animate-spin" }
                        } else {
                            Icon { svg: icons::ROTATE_CW, size: 14 }
                        }
                    }
                }
                div { class: "no-drag flex-1 min-w-0 flex items-center gap-2 bg-bg border border-border rounded-md px-2 h-7 focus-within:border-border-strong",
                    Icon { svg: icons::GLOBE, size: 13, class: "text-fg-faint" }
                    input {
                        value: active_code.clone().unwrap_or_else(&*draft),
                        readonly: active_code.is_some(),
                        placeholder: t("Upiši URL ili otvori datoteku"),
                        spellcheck: false,
                        class: "flex-1 min-w-0 bg-transparent outline-none text-[12.5px] font-mono placeholder:text-fg-faint",
                        onfocus: move |_| editing.set(true),
                        onblur: move |_| editing.set(false),
                        oninput: move |e| draft.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                go(&s4);
                            }
                            if e.key() == Key::Escape {
                                editing.set(false);
                                crate::runtime::js("mymuxUi.blur()");
                            }
                        },
                    }
                }
                div { class: "no-drag flex items-center gap-0.5",
                    if login_form && active_code.is_none() {
                        button {
                            class: "w-7 h-7 shrink-0 rounded-md flex items-center justify-center text-accent bg-accent-soft hover:text-fg",
                            title: t("Spremi prijavu: korisničko ime i lozinku s ove stranice sprema u Prijave (šifrirano), da se Claude može prijaviti umjesto tebe"),
                            onclick: move |_| browser().save_login(&s18),
                            Icon { svg: icons::KEY_ROUND, size: 15 }
                        }
                    }
                    button {
                        class: if picking { "{btn} text-accent" } else { btn.to_string() },
                        disabled: url.is_empty() || active_code.is_some(),
                        title: t("Pokaži element Claudeu: klik ga dodaje u poruku, držanje otvara brza pitanja, Esc odustaje (Ctrl+Shift+E)"),
                        onclick: move |_| toggle_pick(&s5),
                        Icon { svg: icons::CROSSHAIR, size: 15 }
                    }
                    button {
                        class: btn,
                        disabled: url.is_empty() || active_code.is_some(),
                        title: t("Pošalji debug u chat: poruke konzole i neuspjele zahtjeve ove stranice dodaje u poruku"),
                        onclick: move |_| send_debug(&s17),
                        Icon { svg: icons::BUG, size: 15 }
                    }
                    button { class: btn, title: t("Otvori datoteku (PDF, DOCX, PPTX, slika…)"), onclick: move |_| browser().open_file(&s6, None),
                        Icon { svg: icons::FILE_UP, size: 15 }
                    }
                    button { class: btn, title: t("Zatvori panel"), onclick: move |_| STORE.write().set_browser_open(&s7, false),
                        Icon { svg: icons::X, size: 15 }
                    }
                }
            }

            div { class: "h-8 shrink-0 flex items-center gap-1 pl-2 pr-1 border-b border-border min-w-0",
                div { class: "flex-1 min-w-0 flex items-center gap-1 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden",
                    for f in code.files.iter().cloned() {
                        div {
                            key: "{f.path}",
                            title: "{f.path}",
                            class: if Some(&f.path) == active_code.as_ref() {
                                "group/tab shrink-0 max-w-40 h-6 pl-2 pr-1 flex items-center gap-1 rounded-md text-[11.5px] cursor-pointer select-none border bg-bg-elev2 text-fg border-border-strong"
                            } else {
                                "group/tab shrink-0 max-w-40 h-6 pl-2 pr-1 flex items-center gap-1 rounded-md text-[11.5px] cursor-pointer select-none border text-fg-muted border-transparent hover:bg-bg-elev2/60"
                            },
                            onclick: {
                                let (sid, p) = (sid.clone(), f.path.clone());
                                move |_| STORE.write().show_code(&sid, Some(&p))
                            },
                            onmouseup: {
                                let (sid, p, d) = (sid.clone(), f.path.clone(), f.dirty);
                                move |e: MouseEvent| if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) { close_file(sid.clone(), p.clone(), d) }
                            },
                            Icon { svg: icons::FILE_CODE_2, size: 11, class: "text-accent" }
                            span { class: "truncate font-mono", {f.path.rsplit(['\\', '/']).next().unwrap_or(&f.path).to_string()} }
                            if f.dirty {
                                span { title: t("Nespremljene izmjene"), class: "shrink-0 w-1.5 h-1.5 rounded-full bg-accent" }
                            }
                            button {
                                title: t("Zatvori datoteku"),
                                class: "shrink-0 w-4 h-4 rounded flex items-center justify-center text-fg-faint hover:text-danger opacity-0 group-hover/tab:opacity-100",
                                onclick: {
                                    let (sid, p, d) = (sid.clone(), f.path.clone(), f.dirty);
                                    move |e: MouseEvent| {
                                        e.stop_propagation();
                                        close_file(sid.clone(), p.clone(), d);
                                    }
                                },
                                Icon { svg: icons::X, size: 10 }
                            }
                        }
                    }
                    for (i, tb) in tabs.iter().cloned().enumerate() {
                        div {
                            key: "{tb.id}",
                            "data-drag-kind": "tab",
                            "data-drag-value": "{i + 1}",
                            "data-drag-label": "@tab{i + 1}",
                            title: format!("{}\n\n{}", if tb.url.is_empty() { t("Prazan tab") } else { tb.url.clone() }, tv("U poruci ga spominješ kao @tab{n} (ili ga povuci u polje za poruku)", &[("n", &(i + 1))])),
                            class: if active_code.is_none() && state.as_ref().is_some_and(|s| s.active_tab == tb.id) {
                                "group/tab shrink-0 max-w-40 h-6 pl-2 pr-1 flex items-center gap-1 rounded-md text-[11.5px] cursor-pointer select-none border bg-bg-elev2 text-fg border-border-strong"
                            } else {
                                "group/tab shrink-0 max-w-40 h-6 pl-2 pr-1 flex items-center gap-1 rounded-md text-[11.5px] cursor-pointer select-none border text-fg-muted border-transparent hover:bg-bg-elev2/60"
                            },
                            onclick: {
                                let (sid, id) = (sid.clone(), tb.id.clone());
                                move |_| {
                                    STORE.write().show_code(&sid, None);
                                    browser().select_tab(&sid, &id);
                                }
                            },
                            onmouseup: {
                                let (sid, id) = (sid.clone(), tb.id.clone());
                                move |e: MouseEvent| if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) { browser().close_tab(&sid, &id) }
                            },
                            if tb.loading {
                                Icon { svg: icons::LOADER_2, size: 10, class: "animate-spin" }
                            } else {
                                span { class: "shrink-0 min-w-3.5 h-3.5 px-0.5 rounded bg-bg text-[9.5px] leading-[14px] text-center tabular-nums text-fg-faint", "{i + 1}" }
                            }
                            span { class: "truncate",
                                {if !tb.title.is_empty() { tb.title.clone() } else if !tb.url.is_empty() { tb.url.clone() } else { t("Novi tab") }}
                            }
                            button {
                                title: t("Zatvori tab (Ctrl+W)"),
                                class: "shrink-0 w-4 h-4 rounded flex items-center justify-center text-fg-faint hover:text-danger opacity-0 group-hover/tab:opacity-100",
                                onclick: {
                                    let (sid, id) = (sid.clone(), tb.id.clone());
                                    move |e: MouseEvent| {
                                        e.stop_propagation();
                                        browser().close_tab(&sid, &id);
                                    }
                                },
                                Icon { svg: icons::X, size: 10 }
                            }
                        }
                    }
                    button { class: small, title: t("Novi tab (Ctrl+T)"), onclick: move |_| browser().new_tab(&s8, None),
                        Icon { svg: icons::PLUS, size: 13 }
                    }
                }
                button { class: if tree_open() { "{small} text-accent" } else { small.to_string() }, title: t("Datoteke radne mape"), onclick: move |_| tree_open.toggle(),
                    Icon { svg: icons::FOLDER_TREE, size: 13 }
                }
                button { class: small, title: t("Smanji (Ctrl+-)"), onclick: move |_| browser().set_zoom(&s9, zoom - 0.1),
                    Icon { svg: icons::ZOOM_OUT, size: 13 }
                }
                button { class: "shrink-0 w-9 text-[11px] tabular-nums text-fg-muted hover:text-fg", title: t("Vrati na 100% (Ctrl+0)"), onclick: move |_| browser().set_zoom(&s10, 1.0),
                    {format!("{}%", (zoom * 100.0).round())}
                }
                button { class: small, title: t("Povećaj (Ctrl++)"), onclick: move |_| browser().set_zoom(&s11, zoom + 0.1),
                    Icon { svg: icons::ZOOM_IN, size: 13 }
                }
                button { class: if find_open { "{small} text-accent" } else { small.to_string() }, title: t("Pretraži stranicu (Ctrl+F)"), onclick: move |_| STORE.write().set_browser_find_open(&s12, !find_open),
                    Icon { svg: icons::SEARCH, size: 13 }
                }
                button { class: small, title: "DevTools (F12)", onclick: move |_| browser().dev_tools(&s13),
                    Icon { svg: icons::BUG, size: 13 }
                }
            }

            if find_open {
                div { class: "h-8 shrink-0 flex items-center gap-1.5 px-2 border-b border-border",
                    Icon { svg: icons::SEARCH, size: 12, class: "text-fg-faint" }
                    input {
                        value: query(),
                        placeholder: t("Pretraži stranicu…"),
                        spellcheck: false,
                        class: "flex-1 min-w-0 bg-transparent outline-none text-[12.5px] placeholder:text-fg-faint",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: {
                            let sid = sid.clone();
                            move |e: FormEvent| {
                                let q = e.value();
                                query.set(q.clone());
                                if q.is_empty() {
                                    BROWSER_FIND.write().remove(&sid);
                                    browser().stop_find(&sid);
                                } else {
                                    browser().find(&sid, &q, true, false);
                                }
                            }
                        },
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter && !query.read().is_empty() {
                                browser().find(&s14, &query.read(), !e.modifiers().shift(), true);
                            }
                            if e.key() == Key::Escape {
                                STORE.write().set_browser_find_open(&s14, false);
                            }
                        },
                    }
                    span { class: "text-[11px] text-fg-faint tabular-nums shrink-0",
                        {match found.filter(|_| !query.read().is_empty()) {
                            Some((0, _)) => t("nema rezultata"),
                            Some((m, a)) => format!("{a} / {m}"),
                            None => String::new(),
                        }}
                    }
                    button { class: small, disabled: query.read().is_empty(), title: t("Prethodni (Shift+Enter)"), onclick: move |_| browser().find(&s15, &query.read(), false, true),
                        Icon { svg: icons::CHEVRON_UP, size: 13 }
                    }
                    button { class: small, disabled: query.read().is_empty(), title: t("Sljedeći (Enter)"), onclick: move |_| browser().find(&s16, &query.read(), true, true),
                        Icon { svg: icons::CHEVRON_DOWN, size: 13 }
                    }
                    button {
                        class: small,
                        title: t("Zatvori (Esc)"),
                        onclick: {
                            let sid = sid.clone();
                            move |_| STORE.write().set_browser_find_open(&sid, false)
                        },
                        Icon { svg: icons::X, size: 13 }
                    }
                }
            }

            if let Some((_, text, ok)) = notice {
                div { class: "h-7 shrink-0 flex items-center gap-1.5 px-2 border-b border-border text-[12px] min-w-0",
                    if ok {
                        Icon { svg: icons::CIRCLE_CHECK, size: 13, class: "text-ok shrink-0" }
                    } else {
                        Icon { svg: icons::ALERT_CIRCLE, size: 13, class: "text-danger shrink-0" }
                    }
                    span { class: "truncate", title: "{text}", "{text}" }
                }
            }

            div { class: "flex-1 min-h-0 flex",
                if tree_open() && !cwd.is_empty() {
                    div { class: "w-52 shrink-0 border-r border-border bg-bg-elev",
                        FileTree {
                            cwd: cwd.clone(),
                            on_open: {
                                let (sid, cwd) = (sid.clone(), cwd.clone());
                                move |path: String| open_file_in_panel(&sid, &cwd, &path)
                            },
                        }
                    }
                }
                div { id: "{holder_id}", class: "flex-1 min-w-0 relative",
                    if !cwd.is_empty() {
                        for f in code.files.iter().cloned() {
                            CodeEditor {
                                key: "{f.path}",
                                session_id: sid.clone(),
                                cwd: cwd.clone(),
                                path: f.path.clone(),
                                visible: Some(&f.path) == active_code.as_ref(),
                                on_preview: {
                                    let (sid, p) = (sid.clone(), f.path.clone());
                                    move |_| {
                                        STORE.write().show_code(&sid, None);
                                        browser().open_file(&sid, Some(p.clone()));
                                    }
                                },
                            }
                        }
                    }
                    if url.is_empty() && active_code.is_none() {
                        div { class: "absolute inset-0 flex flex-col items-center justify-center text-fg-faint text-[13px] gap-2 select-none",
                            Icon { svg: icons::GLOBE, size: 28, stroke: 1.2 }
                            div { "Browser panel" }
                            div { class: "text-[11.5px] text-center max-w-xs", {t("Claude ovdje otvara web stranice i dokumente. Možeš i sam upisati URL ili otvoriti PDF.")} }
                        }
                    }
                }
            }

            if !downloads.is_empty() {
                div { class: "shrink-0 border-t border-border max-h-28 overflow-y-auto",
                    div { class: "flex items-center px-2 h-6 text-[10.5px] uppercase tracking-wider text-fg-faint",
                        span { class: "flex-1", {t("Preuzimanja · mapa Preuzimanja")} }
                        button {
                            class: "hover:text-fg normal-case tracking-normal",
                            onclick: {
                                let sid = sid.clone();
                                move |_| STORE.write().clear_downloads(&sid)
                            },
                            {t("očisti")}
                        }
                    }
                    for d in downloads.iter().rev().cloned() {
                        DownloadRow { key: "{d.id}", d }
                    }
                }
            }
        }
    }
}
