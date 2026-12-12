//! Groups, the conversations of the active group, and the app-wide buttons.

use super::common::{basename, Icon};
use super::icons;
use crate::actions::{archive_stored_session, close_session, delete_stored_session};
use crate::runtime::{agent, err_text, SETTINGS, STORE};
use crate::state::layout::{group_of_session, leaves, Dir};
use crate::state::reducer::InfoLevel;
use dioxus::prelude::*;
use mymux_core::t;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Waiting,
    Running,
}

#[component]
fn GroupTab(id: String, name: String, index: usize, active: bool, closable: bool, count: usize, status: Option<Status>) -> Element {
    let mut editing = use_signal(|| false);
    let mut draft = use_signal(|| name.clone());
    let mut menu = use_signal(|| None::<(f64, f64)>);
    let commit = {
        let id = id.clone();
        move || {
            editing.set(false);
            STORE.write().rename_group(&id, &draft.peek());
        }
    };
    if editing() {
        let (mut c1, mut c2) = (commit.clone(), commit);
        let name2 = name.clone();
        return rsx! {
            input {
                value: draft(),
                class: "h-7 w-24 px-2 rounded-md bg-bg border border-accent text-[12px] outline-none",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                oninput: move |e| draft.set(e.value()),
                onblur: move |_| c1(),
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Enter {
                        c2();
                    }
                    if e.key() == Key::Escape {
                        draft.set(name2.clone());
                        editing.set(false);
                    }
                },
            }
        };
    }
    let (i1, i2, i3) = (id.clone(), id.clone(), id);
    rsx! {
        if let Some((x, y)) = menu() {
            GroupMenu {
                id: i3.clone(),
                x,
                y,
                closable,
                on_close: move |_| menu.set(None),
                on_rename: {
                    let name = name.clone();
                    move |_| {
                        draft.set(name.clone());
                        editing.set(true);
                    }
                },
            }
        }
        div {
            title: format!("{} (Ctrl+{}) · {}", t(&name), index + 1, t("dvoklik za preimenovanje, desni klik za više")),
            oncontextmenu: move |e: MouseEvent| {
                e.prevent_default();
                let p = e.client_coordinates();
                menu.set(Some((p.x, p.y)));
            },
            class: if active {
                "group/tab relative flex items-center gap-1 h-7 pl-2 pr-1.5 rounded-md text-[12px] cursor-pointer select-none whitespace-nowrap transition bg-bg-elev2 text-fg border border-border-strong"
            } else {
                "group/tab relative flex items-center gap-1 h-7 pl-2 pr-1.5 rounded-md text-[12px] cursor-pointer select-none whitespace-nowrap transition text-fg-muted hover:text-fg hover:bg-bg-elev2/60 border border-transparent"
            },
            onclick: move |_| STORE.write().switch_group(&i1),
            ondoubleclick: {
                let name = name.clone();
                move |_| {
                    draft.set(name.clone());
                    editing.set(true);
                }
            },
            span { class: "text-[10px] text-fg-faint", "{index + 1}" }
            span { class: "max-w-[88px] truncate", {t(&name)} }
            if count > 0 {
                span { class: "text-[10px] text-fg-faint", "{count}" }
            }
            if let Some(s) = status {
                span {
                    title: if s == Status::Waiting { t("Razgovor čeka odobrenje") } else { t("Claude radi") },
                    class: if s == Status::Waiting { "w-1.5 h-1.5 rounded-full bg-warn" } else { "w-1.5 h-1.5 rounded-full bg-accent animate-pulse" },
                }
            }
            if closable {
                button {
                    title: t("Zatvori grupu (Ctrl+Shift+W)"),
                    class: "w-4 h-4 rounded flex items-center justify-center text-fg-faint hover:text-danger opacity-0 group-hover/tab:opacity-100",
                    onclick: move |e| {
                        e.stop_propagation();
                        STORE.write().remove_group(&i2);
                    },
                    Icon { svg: icons::X, size: 11 }
                }
            }
        }
    }
}

/// Opens "Čeka tebe"; the badge counts what waits.
#[component]
fn InboxButton(class: String) -> Element {
    let n = crate::state::inbox::count(&STORE.read());
    let key = crate::state::keys::combo_for(&SETTINGS.read().keys, crate::state::keys::ActionId::Inbox).to_string();
    rsx! {
        button {
            class: "no-drag relative {class}",
            title: format!("{} ({key})", t("Čeka tebe")),
            onclick: move |_| STORE.write().inbox_open = true,
            Icon { svg: super::inbox::INBOX_ICON, size: 15 }
            if n > 0 {
                span { class: "absolute -top-1 -right-1.5 min-w-[14px] h-[14px] px-[3px] rounded-full bg-warn text-black text-[9px] font-semibold leading-[14px] text-center tabular-nums ring-2 ring-bg-elev", "{n}" }
            }
        }
    }
}

/// Right-click menu of a group tab.
#[component]
fn GroupMenu(id: String, x: f64, y: f64, closable: bool, on_close: EventHandler<()>, on_rename: EventHandler<()>) -> Element {
    let item = "w-full flex items-center gap-2.5 px-3 py-1.5 text-left text-[12.5px] text-fg-muted hover:text-fg hover:bg-bg-elev2";
    let (i1, i2) = (id.clone(), id);
    rsx! {
        div {
            class: "fixed inset-0 z-30",
            onmousedown: move |_| on_close.call(()),
            oncontextmenu: move |e| {
                e.prevent_default();
                on_close.call(());
            },
        }
        div { class: "fixed z-40 w-64 rounded-xl border border-border-strong bg-bg-elev shadow-2xl py-1 fade-in", style: "left: {x}px; top: {y}px",
            button {
                class: item,
                onclick: move |_| {
                    on_close.call(());
                    STORE.write().broadcast = Some(i1.clone());
                },
                Icon { svg: super::inbox::SEND_ICON, size: 14 }
                {t("Pošalji poruku svim razgovorima…")}
            }
            button {
                class: item,
                onclick: move |_| {
                    on_close.call(());
                    on_rename.call(());
                },
                Icon { svg: icons::PENCIL, size: 14 }
                {t("Preimenuj grupu")}
            }
            if closable {
                button {
                    class: item,
                    onclick: move |_| {
                        on_close.call(());
                        STORE.write().remove_group(&i2);
                    },
                    Icon { svg: icons::X, size: 14 }
                    {t("Zatvori grupu")}
                }
            }
        }
    }
}

/// Asks for a second click within a few seconds before running a destructive action.
#[component]
fn ConfirmButton(on_confirm: EventHandler<()>, title: String, children: Element) -> Element {
    let mut armed = use_signal(|| false);
    rsx! {
        button {
            title: if armed() { t("Klikni ponovno za potvrdu") } else { title },
            class: if armed() { "h-5 rounded flex items-center justify-center transition px-1.5 bg-danger text-white text-[10.5px]" } else { "h-5 rounded flex items-center justify-center transition w-5 text-fg-faint hover:text-danger" },
            onclick: move |e| {
                e.stop_propagation();
                if armed() {
                    on_confirm.call(());
                } else {
                    armed.set(true);
                    spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        armed.set(false);
                    });
                }
            },
            if armed() {
                {t("Obriši?")}
            } else {
                {children}
            }
        }
    }
}

#[component]
fn SessionTitle(id: String, title: String) -> Element {
    let mut draft = use_signal(|| None::<String>);
    let mut commit = {
        let (id, title) = (id.clone(), title.clone());
        move || {
            let name = draft.peek().clone().map(|n| n.trim().to_string());
            draft.set(None);
            if let Some(name) = name.filter(|n| !n.is_empty() && *n != title) {
                let id = id.clone();
                spawn(async move {
                    if let Err(e) = agent().rename_session(&id, &name).await {
                        STORE.write().add_info(&id, format!("{}: {}", t("Preimenovanje nije uspjelo"), err_text(&e)), InfoLevel::Error);
                    }
                });
            }
        }
    };
    if let Some(d) = draft() {
        let mut c2 = commit.clone();
        return rsx! {
            input {
                value: d,
                class: "w-full h-5 px-1 -mx-1 rounded bg-bg border border-accent text-[13px] outline-none",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onclick: move |e| e.stop_propagation(),
                oninput: move |e| draft.set(Some(e.value())),
                onblur: move |_| commit(),
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Enter {
                        c2();
                    }
                    if e.key() == Key::Escape {
                        draft.set(None);
                    }
                },
            }
        };
    }
    rsx! {
        div {
            title: format!("{} · {}", t(&title), t("dvoklik za preimenovanje")),
            class: "truncate text-[13px] leading-tight pr-14",
            ondoubleclick: {
                let title = title.clone();
                move |e: MouseEvent| {
                    e.stop_propagation();
                    draft.set(Some(title.clone()));
                }
            },
            {t(&title)}
        }
    }
}

/// Runs a change to a conversation's stored transcript; one never sent has none, so closing it is all there is to do.
fn stored(id: &str, what: String, archive: bool) {
    let Some(meta) = STORE.read().sessions.get(id).map(|s| s.meta.clone()) else { return };
    let Some(sdk) = meta.sdk_session_id.clone() else { return close_session(id) };
    let id = id.to_string();
    spawn(async move {
        let r = if archive { archive_stored_session(sdk, Some(meta.cwd), true).await } else { delete_stored_session(sdk, Some(meta.cwd)).await };
        if let Err(e) = r {
            STORE.write().add_info(&id, format!("{what}: {}", err_text(&e)), InfoLevel::Error);
        }
    });
}

#[component]
pub fn Sidebar() -> Element {
    let st = STORE.read();
    let sound = SETTINGS.read().sound;
    let toggle_sound = move |_| {
        let mut s = SETTINGS.write();
        s.sound = !s.sound;
    };
    let sound_title = if sound { t("Zvuk kad Claude završi: uključen") } else { t("Zvuk kad Claude završi: isključen") };
    let icon_btn = "w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2";
    let active_group = st.active_group.clone();
    let group = st.active().clone();
    let group_of = |id: &str| st.home_of(id);
    let listed: Vec<String> = st.order.iter().filter(|id| st.sessions.contains_key(*id) && group_of(id) == active_group).cloned().collect();
    let group_status = |gid: &str| {
        let mine: Vec<_> = st.order.iter().filter(|id| st.sessions.contains_key(*id) && group_of(id) == gid).filter_map(|id| st.sessions.get(id)).collect();
        if mine.iter().any(|s| !s.pending.is_empty()) {
            Some(Status::Waiting)
        } else if mine.iter().any(|s| s.meta.running) {
            Some(Status::Running)
        } else {
            None
        }
    };

    if st.sidebar_collapsed {
        let waiting = st.sessions.values().any(|s| !s.pending.is_empty());
        let running = st.sessions.values().any(|s| s.meta.running);
        return rsx! {
            aside { class: "w-11 shrink-0 flex flex-col items-center bg-bg-elev border-r border-border",
                div { class: "h-10 flex items-center",
                    button { class: icon_btn, title: t("Prikaži bočnu traku (Ctrl+Shift+B)"), onclick: move |_| STORE.write().toggle_sidebar(),
                        Icon { svg: icons::PANEL_LEFT_OPEN, size: 16 }
                    }
                }
                div { class: "flex flex-col items-center gap-1 pt-1",
                    for (i, g) in st.groups.iter().enumerate() {
                        button {
                            key: "{g.id}",
                            title: format!("{} (Ctrl+{})", t(&g.name), i + 1),
                            class: if g.id == active_group { "w-7 h-7 rounded-md text-[12px] flex items-center justify-center border transition bg-bg-elev2 text-fg border-border-strong" } else { "w-7 h-7 rounded-md text-[12px] flex items-center justify-center border transition text-fg-muted hover:text-fg hover:bg-bg-elev2/60 border-transparent" },
                            onclick: {
                                let id = g.id.clone();
                                move |_| STORE.write().switch_group(&id)
                            },
                            "{i + 1}"
                        }
                    }
                    button { class: icon_btn, title: t("Nova grupa (Ctrl+T)"), onclick: move |_| STORE.write().add_group(),
                        Icon { svg: icons::PLUS, size: 14 }
                    }
                }
                div { class: "drag flex-1 w-full" }
                div { class: "pb-3 flex flex-col items-center gap-2",
                    button { class: icon_btn, title: sound_title, onclick: toggle_sound,
                        if sound {
                            Icon { svg: icons::VOLUME_2, size: 15 }
                        } else {
                            Icon { svg: icons::VOLUME_X, size: 15 }
                        }
                    }
                    InboxButton { class: icon_btn.to_string() }
                    button { class: icon_btn, title: t("Pregled svih razgovora (Ctrl+Shift+O)"), onclick: move |_| STORE.write().overview_open = true,
                        Icon { svg: icons::LAYOUT_DASHBOARD, size: 15 }
                    }
                    button { class: icon_btn, title: t("Postavke (Ctrl+,)"), onclick: move |_| STORE.write().settings_open = true,
                        Icon { svg: icons::SETTINGS, size: 15 }
                    }
                    if waiting {
                        span { title: t("Razgovor čeka odobrenje"), class: "w-2 h-2 rounded-full bg-warn pulse" }
                    }
                    if running {
                        span { title: t("Claude radi"), class: "w-3.5 h-3.5 rounded-full border-2 border-accent border-t-transparent animate-spin" }
                    }
                }
            }
        };
    }

    let focused_pane = group.focused_pane.clone();
    let shown: Vec<(String, String)> = leaves(&group.layout).into_iter().filter_map(|l| l.session_id.map(|s| (s, l.id))).collect();
    let welcome_active = leaves(&group.layout).iter().any(|l| l.id == focused_pane && l.session_id.is_none());
    let (fp1, fp2, fp3) = (focused_pane.clone(), focused_pane.clone(), focused_pane.clone());
    let n_groups = st.groups.len();

    rsx! {
        aside { class: "w-64 shrink-0 flex flex-col bg-bg-elev border-r border-border",
            div { class: "drag h-10 flex items-center pl-4 pr-2 text-[13px] font-semibold tracking-wide text-fg-muted select-none",
                span { class: "text-accent mr-1.5", "●" }
                " mymux"
                button { class: "no-drag ml-auto {icon_btn}", title: sound_title, onclick: toggle_sound,
                    if sound {
                        Icon { svg: icons::VOLUME_2, size: 15 }
                    } else {
                        Icon { svg: icons::VOLUME_X, size: 15 }
                    }
                }
                InboxButton { class: icon_btn.to_string() }
                button { class: "no-drag {icon_btn}", title: t("Pregled svih razgovora (Ctrl+Shift+O)"), onclick: move |_| STORE.write().overview_open = true,
                    Icon { svg: icons::LAYOUT_DASHBOARD, size: 15 }
                }
                button { class: "no-drag {icon_btn}", title: t("Postavke (Ctrl+,)"), onclick: move |_| STORE.write().settings_open = true,
                    Icon { svg: icons::SETTINGS, size: 15 }
                }
                button { class: "no-drag {icon_btn}", title: t("Sakrij bočnu traku (Ctrl+Shift+B)"), onclick: move |_| STORE.write().toggle_sidebar(),
                    Icon { svg: icons::PANEL_LEFT_CLOSE, size: 16 }
                }
            }

            div { class: "px-3 pb-2",
                div { class: "flex items-center gap-1 text-[10.5px] uppercase tracking-wider text-fg-faint mb-1.5",
                    Icon { svg: icons::LAYOUT_GRID, size: 11 }
                    " "
                    {t("Grupe")}
                }
                div { class: "flex flex-wrap gap-1",
                    for (i, g) in st.groups.iter().enumerate() {
                        GroupTab {
                            key: "{g.id}",
                            id: g.id.clone(),
                            name: g.name.clone(),
                            index: i,
                            active: g.id == active_group,
                            closable: n_groups > 1,
                            count: st.order.iter().filter(|id| st.sessions.contains_key(*id) && group_of(id) == g.id).count(),
                            status: group_status(&g.id),
                        }
                    }
                    button {
                        class: "h-7 w-7 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2 border border-transparent",
                        title: t("Nova grupa (Ctrl+T)"),
                        onclick: move |_| STORE.write().add_group(),
                        Icon { svg: icons::PLUS, size: 14 }
                    }
                }
            }

            div { class: "px-3 pb-2 flex gap-1.5 border-t border-border pt-2",
                button {
                    title: t("Novi razgovor (Ctrl+N)"),
                    class: if welcome_active { "flex-1 min-w-0 overflow-hidden whitespace-nowrap flex items-center gap-2 px-3 py-2 rounded-lg text-[13px] border transition bg-bg-elev2 border-border-strong text-fg" } else { "flex-1 min-w-0 overflow-hidden whitespace-nowrap flex items-center gap-2 px-3 py-2 rounded-lg text-[13px] border transition border-border text-fg-muted hover:text-fg hover:bg-bg-elev2" },
                    onclick: move |_| STORE.write().set_pane_session(&fp1, None),
                    Icon { svg: icons::PLUS, size: 15 }
                    " "
                    {t("Novi razgovor")}
                }
                button { class: "{icon_btn} border border-border", title: t("Nova aplikacija: ideja → arhitektura → maketa → izrada"), onclick: move |_| *super::new_app::NEW_APP_OPEN.write() = true,
                    Icon { svg: icons::ROCKET, size: 15 }
                }
                button { class: "{icon_btn} border border-border", title: t("Novi voditelj: jedan razgovor koji pokreće i prati radnike"), onclick: move |_| super::team_panel::new_lead(),
                    Icon { svg: super::team_panel::TEAM_ICON, size: 15 }
                }
                button { class: "{icon_btn} border border-border", title: t("Podijeli desno (Ctrl+\\)"), onclick: move |_| { STORE.write().split_pane(&fp2, Dir::Horizontal); },
                    Icon { svg: icons::COLUMNS_2, size: 15 }
                }
                button { class: "{icon_btn} border border-border", title: t("Podijeli dolje (Ctrl+Shift+\\)"), onclick: move |_| { STORE.write().split_pane(&fp3, Dir::Vertical); },
                    Icon { svg: icons::ROWS_2, size: 15 }
                }
            }

            div { class: "flex-1 overflow-y-auto px-2 pb-2 space-y-0.5",
                if listed.is_empty() {
                    div { class: "px-3 py-6 text-xs text-fg-faint text-center", {t("Nema razgovora u ovoj grupi")} }
                }
                for id in listed {
                    {
                        let s = &st.sessions[&id];
                        let pane = shown.iter().find(|(sid, _)| *sid == id).map(|(_, p)| p.clone());
                        let active = pane.as_deref() == Some(focused_pane.as_str());
                        let other_group = if pane.is_some() { None } else { group_of_session(&st.groups, &id).map(|g| g.name.clone()) };
                        let row = if active {
                            "group relative flex items-start gap-2 px-3 py-2 rounded-lg cursor-pointer transition bg-bg-elev2 text-fg"
                        } else if pane.is_some() {
                            "group relative flex items-start gap-2 px-3 py-2 rounded-lg cursor-pointer transition bg-bg-elev2/50 text-fg"
                        } else {
                            "group relative flex items-start gap-2 px-3 py-2 rounded-lg cursor-pointer transition text-fg-muted hover:bg-bg-elev2/60 hover:text-fg"
                        };
                        let (i1, i2, i3, i4) = (id.clone(), id.clone(), id.clone(), id.clone());
                        rsx! {
                            div {
                                key: "{id}",
                                class: row,
                                "data-drag-kind": "session",
                                "data-drag-value": "{id}",
                                "data-drag-label": t(&s.meta.title),
                                onclick: move |_| STORE.write().show_session(&i1),
                                div { class: "mt-0.5 shrink-0",
                                    if s.meta.running {
                                        span { class: "block w-3.5 h-3.5 rounded-full border-2 border-accent border-t-transparent animate-spin" }
                                    } else {
                                        Icon { svg: icons::MESSAGE_SQUARE, size: 14 }
                                    }
                                }
                                div { class: "min-w-0 flex-1",
                                    SessionTitle { id: id.clone(), title: s.meta.title.clone() }
                                    div { class: "truncate text-[11px] text-fg-faint flex items-center gap-1 mt-0.5",
                                        Icon { svg: icons::FOLDER, size: 10 }
                                        " {basename(&s.meta.cwd)}"
                                        if let Some(g) = other_group {
                                            span { class: "ml-1 text-fg-faint", "· " {t(&g)} }
                                        }
                                        if !s.pending.is_empty() {
                                            span { class: "ml-1 text-warn", "● " {t("čeka odobrenje")} }
                                        }
                                        if s.meta.ended {
                                            span { class: "ml-1", "· " {t("završeno")} }
                                        }
                                    }
                                }
                                div { class: "absolute right-1.5 top-1.5 flex items-center gap-0.5 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition",
                                    button {
                                        title: t("Arhiviraj: zatvori i sakrij s popisa prijašnjih sesija"),
                                        class: "w-5 h-5 rounded flex items-center justify-center text-fg-faint hover:text-fg",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            stored(&i2, t("Arhiviranje nije uspjelo"), true);
                                        },
                                        Icon { svg: icons::ARCHIVE, size: 12 }
                                    }
                                    ConfirmButton { title: t("Obriši razgovor i njegov transkript"), on_confirm: move |_| stored(&i3, t("Brisanje nije uspjelo"), false),
                                        Icon { svg: icons::TRASH_2, size: 12 }
                                    }
                                    button {
                                        title: t("Zatvori razgovor (ostaje u prijašnjim sesijama)"),
                                        class: "w-5 h-5 rounded flex items-center justify-center text-fg-faint hover:text-fg",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            close_session(&i4);
                                        },
                                        Icon { svg: icons::X, size: 13 }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            div { class: "px-4 py-2 text-[10.5px] text-fg-faint border-t border-border leading-relaxed",
                {t("Ctrl+K paleta · Ctrl+I čeka tebe · Ctrl+N novi · Ctrl+\\ split · Ctrl+B browser · Ctrl+, postavke i svi prečaci")}
            }
        }
    }
}

/// Conversations pulled to the window's edge. They keep running; a click puts one back in its split.
#[component]
pub fn TuckStrip() -> Element {
    let st = STORE.read();
    let shown: Vec<_> = st.active().tucked.iter().filter(|x| st.sessions.contains_key(&x.session_id)).cloned().collect();
    if shown.is_empty() {
        return rsx! {};
    }
    rsx! {
        aside { class: "w-8 shrink-0 pt-11 pb-2 flex flex-col items-center gap-1.5 overflow-y-auto border-l border-border bg-bg-elev [scrollbar-width:none]",
            for x in shown {
                {
                    let s = &st.sessions[&x.session_id];
                    let waiting = s.waiting();
                    let dot = if waiting { "bg-warn pulse" } else if s.meta.running { "bg-accent pulse" } else if s.meta.ended { "bg-fg-faint" } else { "bg-ok" };
                    let status = if waiting { t("čeka tebe") } else if s.meta.running { t("radi") } else if s.meta.ended { t("završio") } else { t("slobodan") };
                    let id = x.session_id.clone();
                    rsx! {
                        button {
                            key: "{x.session_id}",
                            title: format!("{} · {status}\n{}", t(&s.meta.title), t("Klik vraća razgovor (Ctrl+Shift+J za zadnji)")),
                            class: "tuck-in w-6 shrink-0 py-2 flex flex-col items-center gap-2 rounded-md text-[11.5px] text-fg-muted hover:text-fg hover:bg-bg-elev2",
                            onclick: move |_| STORE.write().untuck_session(&id),
                            span { class: "w-2 h-2 shrink-0 rounded-full {dot}" }
                            span { class: "[writing-mode:vertical-rl] max-h-36 truncate", {t(&s.meta.title)} }
                        }
                    }
                }
            }
        }
    }
}
