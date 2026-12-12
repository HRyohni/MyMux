//! One conversation in a pane: header with its actions, the transcript, the cards waiting for the
//! user, the strips above the composer, and the browser panel beside it.

use super::bridge::{use_bridge_handler, use_controls_inset};
use super::common::{copy_text, Icon, Modal, Shared};
use super::composer::Composer;
use super::elicitation::ElicitationCard;
use super::find_bar::FindBar;
use super::git_modal::GitModal;
use super::icons;
use super::markdown::SessionCtx;
use super::message::{Message, MessageCtx};
use super::login_card::LoginCard;
use super::permission::PermissionCard;
use super::selection_bubble::{Quote, SelectionBubble};
use super::side_panel::{toggle_kanban, SidePanel, SideTab, SIDE_TABS, KANBAN_ICON};
use super::terminal_panel::{bottom_visible, toggle_terminal, TerminalPanel, TERMS};
use super::split::Split;
use super::timeline::{Timeline, TimelineCtx};
use super::tool_card::TodoList;
use crate::actions::{export_session, fork_to_split, open_file_in_panel};
use crate::runtime::{agent, err_text, js, js_str, STORE};
use crate::state::layout::{leaves, Dir};
use crate::state::reducer::{changed_file_count, changed_files, latest_todos, ChatItem, InfoLevel, Items};
use dioxus::prelude::*;
use mymux_core::types::BackgroundTask;
use mymux_core::{t, tv};
use std::rc::Rc;

/// Agents and shells still running in the background, each with its own stop button.
#[component]
fn TaskStrip(session_id: String, tasks: Vec<BackgroundTask>) -> Element {
    if tasks.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "shrink-0 px-6 pt-2",
            div { class: "max-w-3xl mx-auto rounded-xl border border-border bg-bg-elev text-[12.5px] divide-y divide-border",
                for task in tasks {
                    div { key: "{task.id}", class: "flex items-center gap-2 pl-3 pr-1.5 py-1 text-fg-muted",
                        Icon { svg: icons::BOT, size: 13, class: "text-accent pulse" }
                        span { class: "shrink-0 text-[11px] text-fg-faint", "{task.kind}" }
                        span { class: "flex-1 truncate", title: "{task.description}", "{task.description}" }
                        span { class: "text-[11px] text-fg-faint shrink-0", {t("u pozadini")} }
                        button {
                            title: t("Zaustavi ovaj zadatak"),
                            class: "w-6 h-6 rounded-md flex items-center justify-center hover:text-danger hover:bg-bg-elev2",
                            onclick: {
                                let (sid, id) = (session_id.clone(), task.id.clone());
                                move |_| {
                                    let (sid, id) = (sid.clone(), id.clone());
                                    spawn(async move {
                                        if let Err(e) = agent().stop_task(&sid, &id).await {
                                            STORE.write().add_info(&sid, format!("{}: {}", t("Zadatak nije zaustavljen"), err_text(&e)), InfoLevel::Error);
                                        }
                                    });
                                }
                            },
                            Icon { svg: icons::SQUARE, size: 11, fill: "currentColor" }
                        }
                    }
                }
            }
        }
    }
}

/// The current task list, pinned above the composer while there is unfinished work.
#[component]
fn TodoStrip(items: Shared<Vec<Rc<ChatItem>>>) -> Element {
    let mut open = use_signal(|| false);
    let todos = latest_todos(&items);
    let done = todos.iter().filter(|t| t.status == "completed").count();
    if todos.is_empty() || done == todos.len() {
        return rsx! {};
    }
    let active = todos.iter().find(|t| t.status == "in_progress").map(|a| a.active_form.clone().unwrap_or_else(|| a.content.clone())).unwrap_or_default();
    rsx! {
        div { class: "shrink-0 px-6 pt-2",
            div { class: "max-w-3xl mx-auto rounded-xl border border-border bg-bg-elev text-[12.5px]",
                button { class: "w-full flex items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:text-fg", onclick: move |_| open.toggle(),
                    Icon { svg: icons::LIST_TODO, size: 14 }
                    span { class: "shrink-0 tabular-nums", {format!("{} {done}/{}", t("Zadaci"), todos.len())} }
                    span { class: "flex-1 truncate text-fg", "{active}" }
                    Icon { svg: icons::CHEVRON_RIGHT, size: 13, class: if open() { "transition rotate-90" } else { "transition" } }
                }
                if open() {
                    div { class: "border-t border-border px-3 py-2 max-h-56 overflow-auto", TodoList { todos } }
                }
            }
        }
    }
}

/// The prompt Claude is currently answering, pinned on top so each pane says what it is working on.
#[component]
fn PromptStrip(items: Shared<Vec<Rc<ChatItem>>>, scroll_id: String) -> Element {
    let Some((id, text)) = items.iter().rev().find_map(|i| match &**i {
        ChatItem::User { id, text, .. } => Some((id.clone(), text.clone())),
        _ => None,
    }) else {
        return rsx! {};
    };
    let text = if text.trim().is_empty() { t("(slika)") } else { text.trim().to_string() };
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    rsx! {
        button {
            class: "shrink-0 w-full flex items-center gap-2 px-4 py-1.5 border-b border-border bg-bg-elev text-left text-[12.5px] hover:bg-bg-elev2",
            title: format!("{text}\n\n{}", t("Klik vodi na poruku")),
            onclick: move |_| js(format!("mymuxChat.jump({}, {})", js_str(&scroll_id), js_str(&id))),
            Icon { svg: icons::MESSAGE_SQUARE, size: 13, class: "text-accent" }
            span { class: "truncate min-w-0 text-fg", "{flat}" }
        }
    }
}

#[component]
fn ChangesModal(session_id: String, items: Shared<Vec<Rc<ChatItem>>>, cwd: String, on_review: EventHandler<()>, on_close: EventHandler<()>) -> Element {
    let files = changed_files(&items);
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_string();
    let base = norm(&cwd);
    let rel = move |p: &str| {
        let file = norm(p);
        if file.to_lowercase().starts_with(&format!("{}/", base.to_lowercase())) {
            file[base.len() + 1..].to_string()
        } else {
            file
        }
    };
    let (added, removed) = files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
    rsx! {
        Modal { title: tv("Izmijenjene datoteke ({n})", &[("n", &files.len())]), on_close, width: "max-w-2xl",
            if files.is_empty() {
                div { class: "p-6 text-[13px] text-fg-faint text-center", {t("Claude u ovom razgovoru još nije mijenjao datoteke.")} }
            } else {
                div { class: "p-2",
                    for f in files.iter().cloned() {
                        button {
                            key: "{f.path}",
                            class: "w-full flex items-center gap-2.5 px-3 py-1.5 rounded-lg text-left text-[13px] hover:bg-bg-elev2",
                            title: format!("{}\n{}", f.path, t("Klik otvara datoteku u browser panelu")),
                            onclick: {
                                let (sid, cwd, path) = (session_id.clone(), cwd.clone(), f.path.clone());
                                move |_| {
                                    open_file_in_panel(&sid, &cwd, &path);
                                    on_close.call(());
                                }
                            },
                            if f.created {
                                Icon { svg: icons::FILE_PLUS, size: 14, class: "text-ok" }
                            } else {
                                Icon { svg: icons::FILE_PEN, size: 14, class: "text-fg-muted" }
                            }
                            span { class: "font-mono text-[12.5px] truncate flex-1", {rel(&f.path)} }
                            span { class: "text-[11px] text-fg-faint shrink-0", "{f.edits}×" }
                            span { class: "font-mono text-[11.5px] shrink-0 w-20 text-right",
                                span { class: "text-ok", "+{f.added}" }
                                " "
                                span { class: "text-danger", "−{f.removed}" }
                            }
                        }
                    }
                    div { class: "px-3 pt-2 mt-1 border-t border-border text-[11.5px] text-fg-faint flex",
                        span { class: "flex-1", {t("Brojevi su iz Claudeovih Edit/Write poziva u ovom razgovoru, ne iz gita.")} }
                        span { class: "font-mono",
                            span { class: "text-ok", "+{added}" }
                            " "
                            span { class: "text-danger", "−{removed}" }
                        }
                    }
                    div { class: "px-3 pt-2 flex justify-end",
                        button {
                            class: "px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] flex items-center gap-1.5 hover:bg-bg-elev2",
                            title: t("Pregled po dijelovima (hunkovima): zadrži ili odbaci svaki, pa commit zadržanog"),
                            onclick: move |_| on_review.call(()),
                            Icon { svg: icons::FILE_DIFF, size: 13 }
                            {t("Pregledaj izmjene")}
                        }
                    }
                }
            }
        }
    }
}

/// Messages rendered before the page has measured anything: the newest ones.
const INITIAL_WINDOW: usize = 40;

/// Index range of the messages to render, from the ids the page asked for; the newest messages
/// when it has not asked yet or the ids are gone (the session was replaced).
fn message_window(items: &[Rc<ChatItem>], ids: Option<&(String, Option<String>)>) -> (usize, usize) {
    let n = items.len();
    let newest = (n.saturating_sub(INITIAL_WINDOW), n);
    let Some((start, end)) = ids else { return newest };
    let pos = |id: &str| items.iter().position(|i| i.id() == id);
    let Some(a) = pos(start) else { return newest };
    let b = end.as_deref().and_then(pos).map_or(n, |b| b + 1);
    (a.min(b), b)
}

#[component]
/// `side`: a lead whose pane shows one of its workers here; the side panel (team diagram) and
/// its buttons stay the lead's.
pub fn Chat(session_id: String, pane_id: String, #[props(default)] side: Option<String>) -> Element {
    let sid = session_id.clone();
    let session = use_memo({
        let sid = sid.clone();
        move || STORE.read().sessions.get(&sid).cloned()
    });
    let multi = use_memo(|| leaves(&STORE.read().active().layout).len() > 1);
    let mut renaming = use_signal(|| None::<String>);
    let mut changes_open = use_signal(|| false);
    let mut git_open = use_signal(|| false);
    // Opened from "Pregledaj izmjene": the review starts with this conversation's files.
    let mut git_focus = use_signal(|| false);
    let header_id = format!("chat-header-{pane_id}");
    let scroll_id = format!("chat-scroll-{session_id}");
    let inset = use_controls_inset(header_id.clone());
    let timeline = use_context_provider(|| TimelineCtx { open: Signal::new(false), focus: Signal::new(None) });
    let mut timeline_open = timeline.open;

    use_context_provider({
        let s = session.peek().clone();
        move || SessionCtx { session_id: sid.clone(), cwd: s.map(|s| s.meta.cwd).unwrap_or_default() }
    });

    // Follow the conversation while the view is at the bottom.
    let shape = session.read().as_ref().map(|s| (Rc::as_ptr(&s.items) as usize, s.pending.len(), s.elicitations.len(), s.logins.len(), s.find_open));
    let stick_id = scroll_id.clone();
    use_effect(use_reactive!(|(shape)| {
        if shape.is_some_and(|s| !s.4) {
            js(format!("mymuxChat.stick({})", js_str(&stick_id)));
        }
    }));

    // The rendered range of messages, by id: from the first to the last (None: to the end).
    // The page asks for it as the view scrolls; until then the newest messages are shown.
    let mut window_ids = use_signal(|| None::<(String, Option<String>)>);
    use_bridge_handler(format!("virt:{scroll_id}"), move |m| {
        let Some(start) = m["s"].as_str().map(str::to_string) else { return };
        let next = Some((start, m["e"].as_str().map(str::to_string)));
        if *window_ids.peek() != next {
            window_ids.set(next);
        }
    });
    // The page learns the message ids whenever they change (not on every streamed token).
    let id_shape = session.read().as_ref().map(|s| (s.items.len(), s.items.first().map(|i| i.id().to_string()), s.items.last().map(|i| i.id().to_string())));
    use_effect(use_reactive!(|(id_shape)| {
        let _ = id_shape;
        let ids: Vec<String> = STORE.peek().sessions.get(&session_id).map(|s| s.items.iter().map(|i| i.id().to_string()).collect()).unwrap_or_default();
        js(format!("mymuxVirt.ids({}, {})", js_str(&format!("chat-scroll-{session_id}")), serde_json::to_string(&ids).unwrap_or_default()));
    }));
    use_drop({
        let id = scroll_id.clone();
        move || js(format!("mymuxVirt.forget({})", js_str(&id)))
    });

    let Some(s) = session() else { return rsx! {} };
    let meta = s.meta.clone();
    let sid = s.meta.id.clone();
    let items: Items = s.items.clone();
    let shared = Shared(items.clone());
    let changed = changed_file_count(&items);
    let ctx = MessageCtx { session_id: sid.clone(), pane_id: pane_id.clone(), busy: meta.running, ended: meta.ended };
    let icon_btn = "w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-40";
    let dot = if meta.running { "bg-accent pulse" } else if meta.ended { "bg-fg-faint" } else { "bg-ok" };
    let last_is_user = items.last().is_some_and(|i| matches!(&**i, ChatItem::User { .. }));
    let (lo, hi) = message_window(&items, window_ids.read().as_ref());

    let info = |sid: &str, text: String, level| STORE.write().add_info(sid, text, level);
    let mut commit_rename = {
        let (sid, title) = (sid.clone(), meta.title.clone());
        move || {
            let name = renaming.peek().clone().map(|n| n.trim().to_string());
            renaming.set(None);
            if let Some(name) = name.filter(|n| !n.is_empty() && *n != title) {
                let sid = sid.clone();
                spawn(async move {
                    if let Err(e) = agent().rename_session(&sid, &name).await {
                        info(&sid, format!("{}: {}", t("Preimenovanje nije uspjelo"), err_text(&e)), InfoLevel::Error);
                    }
                });
            }
        }
    };
    let toggle_remote = {
        let (sid, enable) = (sid.clone(), meta.remote_url.is_none());
        move |_| {
            let sid = sid.clone();
            spawn(async move {
                match agent().set_remote_control(&sid, enable).await {
                    Ok(None) => info(&sid, t("Remote Control isključen"), InfoLevel::Info),
                    Ok(Some(url)) => {
                        copy_text(&url);
                        info(&sid, tv("Remote Control uključen, poveznica je kopirana: {url}", &[("url", &url)]), InfoLevel::Info);
                    }
                    Err(e) => {
                        let what = if enable { t("Remote Control nije uključen") } else { t("Remote Control nije isključen") };
                        info(&sid, format!("{what}: {}", err_text(&e)), InfoLevel::Error);
                    }
                }
            });
        }
    };
    let fork = {
        let (sid, pane) = (sid.clone(), pane_id.clone());
        move |_| {
            let (sid, pane) = (sid.clone(), pane.clone());
            spawn(async move {
                if let Err(e) = fork_to_split(&sid, &pane).await {
                    info(&sid, format!("{}: {}", t("Kopija razgovora nije napravljena"), err_text(&e)), InfoLevel::Error);
                }
            });
        }
    };
    let export_chat = {
        let sid = sid.clone();
        move |_| export_session(&sid)
    };

    let (p1, p2, p3, p4, p5) = (pane_id.clone(), pane_id.clone(), pane_id.clone(), pane_id.clone(), pane_id.clone());
    let find_open = s.find_open;
    let viewing = side.is_some();
    let side_sid = side.clone().unwrap_or_else(|| sid.clone());
    let side_cwd = STORE.read().sessions.get(&side_sid).map(|x| x.meta.cwd.clone()).unwrap_or_else(|| meta.cwd.clone());
    let browser_open = if viewing { STORE.read().sessions.get(&side_sid).is_some_and(|x| x.browser_open) } else { s.browser_open };
    let (s1, s2) = (sid.clone(), side_sid.clone());
    let side_tab = SIDE_TABS.read().get(&side_sid).copied().unwrap_or_default();
    let term_bottom = bottom_visible(&side_sid);
    let term_on = term_bottom || (browser_open && side_tab == SideTab::Terminal && TERMS.read().get(&side_sid).is_some_and(|t| !t.tabs.is_empty()));
    let kanban_on = browser_open && side_tab == SideTab::Kanban;
    let (s3, s4, cwd3) = (side_sid.clone(), side_sid.clone(), side_cwd.clone());
    let back_to_lead = {
        let lead = side_sid.clone();
        move |_| {
            super::team_panel::VIEWING.write().remove(&lead);
        }
    };

    let chat_column = rsx! {
        if find_open {
            FindBar {
                container: scroll_id.clone(),
                version: Rc::as_ptr(&items) as usize,
                items: Some(shared.clone()),
                on_close: {
                    let sid = sid.clone();
                    move |_| STORE.write().set_find_open(&sid, false)
                },
            }
        }
        super::new_app::AppStepper { session_id: sid.clone(), cwd: meta.cwd.clone(), running: meta.running, ended: meta.ended }
        PromptStrip { items: shared.clone(), scroll_id: scroll_id.clone() }
        div { class: "relative flex-1 min-h-0 flex flex-col",
        div { id: "{scroll_id}", "data-stick": "1", "data-selbubble": "chat:{sid}", class: "flex-1 overflow-y-auto",
            div { class: "max-w-3xl mx-auto px-6 py-6 space-y-5",
                if items.is_empty() {
                    div { class: "text-center text-fg-faint py-24 fade-in",
                        div { class: "text-lg text-fg-muted", {t("Što radimo danas?")} }
                        div { class: "text-xs mt-2 font-mono", "{meta.cwd}" }
                    }
                }
                // Only the messages near the viewport are rendered (assets/bridge.js, mymuxVirt).
                div { "data-vlist": "",
                    div { "data-vtop": "" }
                    for it in items[lo..hi].iter() {
                        div { key: "{it.id()}", "data-vid": "{it.id()}", class: "mymux-vitem",
                            Message { item: Shared(it.clone()), ctx: Some(ctx.clone()) }
                        }
                    }
                    div { "data-vbot": "" }
                }
                for p in s.pending.iter().cloned() {
                    PermissionCard { key: "{p.request_id}", req: p }
                }
                for e in s.elicitations.iter().cloned() {
                    ElicitationCard { key: "{e.request_id}", req: e }
                }
                for l in s.logins.iter().cloned() {
                    LoginCard { key: "{l.request_id}", req: l }
                }
                if meta.running && last_is_user {
                    div { class: "flex items-center gap-2 text-fg-faint text-[13px] pl-1",
                        span { class: "w-1.5 h-1.5 rounded-full bg-fg-muted pulse" }
                        " "
                        {t("Claude razmišlja…")}
                    }
                }
            }
        }
        if timeline_open() {
            Timeline {
                session_id: sid.clone(),
                pane_id: pane_id.clone(),
                cwd: meta.cwd.clone(),
                items: shared.clone(),
                scroll_id: scroll_id.clone(),
                busy: meta.running,
                ended: meta.ended,
            }
        }
        }
        SelectionBubble { session_id: sid.clone(), container_key: "chat:{sid}", quote_as: Quote::Chat }
        TaskStrip { session_id: sid.clone(), tasks: meta.tasks.clone() }
        TodoStrip { items: shared.clone() }
        Composer { session_id: sid.clone(), pane_id: pane_id.clone() }
    };

    rsx! {
        div { class: "flex-1 flex flex-col min-h-0",
            header { id: "{header_id}", class: "drag h-10 shrink-0 flex items-center gap-3 px-3 border-b border-border text-[12.5px] text-fg-muted select-none",
                if viewing {
                    button {
                        class: "no-drag h-7 px-2 -ml-1 rounded-md flex items-center gap-1 text-[12px] text-accent hover:bg-bg-elev2 shrink-0",
                        title: t("Natrag na razgovor voditelja"),
                        onclick: back_to_lead,
                        "← "
                        {t("Voditelj")}
                    }
                }
                span { class: "w-2 h-2 rounded-full shrink-0 {dot}" }
                if let Some(r) = renaming() {
                    input {
                        id: "rename-{pane_id}",
                        value: r,
                        class: "no-drag h-7 w-64 max-w-[40%] px-2 rounded-md bg-bg border border-accent text-[12.5px] text-fg outline-none",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| renaming.set(Some(e.value())),
                        onblur: {
                            let mut c = commit_rename.clone();
                            move |_| c()
                        },
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                commit_rename();
                            }
                            if e.key() == Key::Escape {
                                renaming.set(None);
                            }
                        },
                    }
                } else {
                    span {
                        class: "no-drag truncate text-fg max-w-[35%]",
                        title: t("Dvoklik za preimenovanje"),
                        ondoubleclick: {
                            let title = meta.title.clone();
                            move |_| renaming.set(Some(title.clone()))
                        },
                        {t(&meta.title)}
                    }
                }
                span { class: "flex items-center gap-1 truncate min-w-0", title: "{meta.cwd}",
                    Icon { svg: icons::FOLDER, size: 12 }
                    " "
                    span { class: "font-mono truncate", "{meta.cwd}" }
                }
                div { class: "ml-auto no-drag flex items-center gap-1 shrink-0", style: "padding-right: {inset() + 4.0}px",
                    if changed > 0 {
                        button {
                            class: "h-7 px-2 rounded-md flex items-center gap-1.5 text-fg-muted hover:text-fg hover:bg-bg-elev2 text-[12px]",
                            title: t("Datoteke izmijenjene u ovom razgovoru"),
                            onclick: move |_| changes_open.set(true),
                            Icon { svg: icons::FILE_DIFF, size: 14 }
                            " {changed}"
                        }
                    }
                    button {
                        class: if find_open { "{icon_btn} text-accent" } else { icon_btn.to_string() },
                        title: t("Pretraži razgovor (Ctrl+F)"),
                        onclick: move |_| STORE.write().set_find_open(&s1, !find_open),
                        Icon { svg: icons::SEARCH, size: 15 }
                    }
                    button {
                        class: if timeline_open() { "{icon_btn} text-accent" } else { icon_btn.to_string() },
                        disabled: items.is_empty(),
                        title: t("Točke vraćanja: poruke i izmjene datoteka od njih, vraćanje na stanje prije poruke"),
                        onclick: move |_| {
                            let mut focus = timeline.focus;
                            focus.set(None);
                            timeline_open.toggle();
                        },
                        Icon { svg: icons::HISTORY, size: 15 }
                    }
                    button { class: icon_btn, title: t("Git: stvarne izmjene, commit, stash, worktree"), onclick: move |_| git_open.set(true),
                        Icon { svg: icons::GIT_BRANCH, size: 15 }
                    }
                    button { class: icon_btn, disabled: items.is_empty(), title: t("Izvezi razgovor (Markdown ili HTML)"), onclick: export_chat,
                        Icon { svg: icons::DOWNLOAD, size: 15 }
                    }
                    button { class: icon_btn, disabled: meta.sdk_session_id.is_none() || meta.running, title: t("Kopiraj razgovor u novi panel (fork)"), onclick: fork,
                        Icon { svg: icons::GIT_FORK, size: 15 }
                    }
                    button {
                        class: if meta.remote_url.is_some() { "{icon_btn} text-accent" } else { icon_btn.to_string() },
                        disabled: meta.ended,
                        title: match &meta.remote_url {
                            Some(url) => tv("Remote Control uključen: {url}\nKlik za isključivanje", &[("url", url)]),
                            None => t("Remote Control: nastavi razgovor s claude.ai ili mobitela"),
                        },
                        onclick: toggle_remote,
                        Icon { svg: icons::SMARTPHONE, size: 15 }
                    }
                    button {
                        class: if term_on { "{icon_btn} text-accent" } else { icon_btn.to_string() },
                        title: t("Terminal u mapi razgovora"),
                        onclick: move |_| toggle_terminal(&s3, &cwd3),
                        Icon { svg: icons::TERMINAL, size: 15 }
                    }
                    button {
                        class: if kanban_on { "{icon_btn} text-accent" } else { icon_btn.to_string() },
                        title: t("Obsidian Kanban ploča projekta"),
                        onclick: move |_| toggle_kanban(&s4),
                        Icon { svg: KANBAN_ICON, size: 15 }
                    }
                    button {
                        class: if browser_open { "{icon_btn} text-accent" } else { icon_btn.to_string() },
                        title: t("Browser panel (Ctrl+B)"),
                        onclick: move |_| STORE.write().set_browser_open(&s2, !browser_open),
                        Icon { svg: icons::PANEL_RIGHT, size: 15 }
                    }
                    button { class: icon_btn, title: t("Podijeli desno (Ctrl+\\)"), onclick: move |_| { STORE.write().split_pane(&p1, Dir::Horizontal); },
                        Icon { svg: icons::COLUMNS_2, size: 15 }
                    }
                    button { class: icon_btn, title: t("Podijeli dolje (Ctrl+Shift+\\)"), onclick: move |_| { STORE.write().split_pane(&p2, Dir::Vertical); },
                        Icon { svg: icons::ROWS_2, size: 15 }
                    }
                    if multi() {
                        button { class: icon_btn, title: t("Povuci u rub, razgovor nastavlja raditi (Ctrl+Shift+H)"), onclick: move |_| STORE.write().tuck_pane(&p3),
                            Icon { svg: icons::ARROW_RIGHT_TO_LINE, size: 15 }
                        }
                        button { class: icon_btn, title: t("Zatvori panel (Ctrl+W)"), onclick: move |_| STORE.write().close_pane(&p4),
                            Icon { svg: icons::X, size: 15 }
                        }
                    }
                }
            }
            div { class: "flex-1 min-h-0 flex",
                Split {
                        key_id: "chat:{p5}",
                        ids: ("chat".to_string(), "browser".to_string()),
                        vertical: false,
                        default_pct: 55.0,
                        min_a: 320.0,
                        min_b: 300.0,
                        first: rsx! {
                            Split {
                                key_id: "term:{p5}",
                                ids: ("chat".to_string(), "terminal".to_string()),
                                vertical: true,
                                default_pct: 62.0,
                                min_a: 200.0,
                                min_b: 120.0,
                                first: chat_column,
                                second: rsx! { TerminalPanel { key: "term-bottom-{side_sid}", session_id: side_sid.clone(), cwd: side_cwd.clone() } },
                                show_second: term_bottom,
                            }
                        },
                        second: rsx! { SidePanel { session_id: side_sid.clone(), cwd: side_cwd.clone() } },
                        show_second: browser_open,
                    }
            }
            if git_open() {
                GitModal {
                    cwd: meta.cwd.clone(),
                    pane_id: pane_id.clone(),
                    mode: meta.permission_mode.clone(),
                    focus: if git_focus() { changed_files(&items).into_iter().map(|f| f.path).collect() } else { Vec::new() },
                    on_close: move |_| {
                        git_open.set(false);
                        git_focus.set(false);
                    },
                }
            }
            if changes_open() {
                ChangesModal {
                    session_id: sid.clone(),
                    items: shared.clone(),
                    cwd: meta.cwd.clone(),
                    on_review: move |_| {
                        changes_open.set(false);
                        git_focus.set(true);
                        git_open.set(true);
                    },
                    on_close: move |_| changes_open.set(false),
                }
            }
        }
    }
}
