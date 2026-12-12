//! The command palette (Ctrl+K): type to find a command, a conversation, a file or a setting.

use super::common::{basename, Icon, Modal};
use super::icons;
use super::settings_modal::{SETTINGS_TAB, TABS};
use crate::actions::{export_session, open_file_in_panel, open_session, save_folder_defaults, session_defaults};
use crate::runtime::{blocking, err_text, js, SETTINGS, STORE};
use crate::state::palette::{command_entries, file_entries, rank, read_recent, remember, session_entries, setting_entries, stored_entries, Cmd, Entry, Section, Target};
use crate::state::reducer::InfoLevel;
use crate::state::store::Place;
use dioxus::prelude::*;
use mymux_core::types::CreateSessionOptions;
use mymux_core::{t, tv};
use std::collections::HashSet;

/// The Git dialog opened from the palette: (cwd, pane, approval mode).
pub static GIT_FOR: GlobalSignal<Option<(String, String, String)>> = Signal::global(|| None);

fn focused() -> Option<(String, String, String, String)> {
    let st = STORE.peek();
    let sid = st.focused_session()?;
    let s = st.sessions.get(&sid)?;
    Some((sid, st.focused_pane(), s.meta.cwd.clone(), s.meta.permission_mode.clone()))
}

fn no_conversation() {
    if let Some(sid) = STORE.peek().order.first().cloned() {
        STORE.write().add_info(&sid, t("Za ovu naredbu fokusiraj razgovor."), InfoLevel::Info);
    }
}

fn run_command(c: Cmd) {
    let zoom = |d: f64| {
        let mut s = SETTINGS.write();
        s.zoom = ((s.zoom + d) * 20.0).round().clamp(16.0, 30.0) / 20.0;
    };
    match c {
        Cmd::Git => match focused() {
            Some((_, pane, cwd, mode)) => *GIT_FOR.write() = Some((cwd, pane, mode)),
            None => no_conversation(),
        },
        Cmd::Export => match focused() {
            Some((sid, ..)) => export_session(&sid),
            None => no_conversation(),
        },
        Cmd::SaveFolderDefaults => match focused() {
            Some((sid, ..)) => save_folder_defaults(&sid),
            None => no_conversation(),
        },
        Cmd::Broadcast => {
            let mut st = STORE.write();
            st.broadcast = Some(st.active_group.clone());
        }
        Cmd::Theme(th) => SETTINGS.write().theme = th.into(),
        Cmd::Language(l) => {
            SETTINGS.write().language = l.into();
            STORE.write().settings_open = true;
            *SETTINGS_TAB.write() = "general";
        }
        Cmd::ZoomIn => zoom(0.1),
        Cmd::ZoomOut => zoom(-0.1),
        Cmd::ZoomReset => SETTINGS.write().zoom = 1.0,
        Cmd::ToggleSound => {
            let mut s = SETTINGS.write();
            s.sound = !s.sound;
        }
        Cmd::Guide => STORE.write().guide_open = true,
        Cmd::Group(id) => STORE.write().switch_group(&id),
        Cmd::NewApp => *super::new_app::NEW_APP_OPEN.write() = true,
        Cmd::NewLead => super::team_panel::new_lead(),
        Cmd::ReportBug => {
            *SETTINGS_TAB.write() = "system";
            STORE.write().settings_open = true;
        }
    }
}

/// Does what an entry stands for and remembers it as recent.
fn run(e: &Entry) {
    remember(&e.id);
    match e.target.clone() {
        Target::Action(a) => super::app::run_action(a),
        Target::Command(c) => run_command(c),
        Target::Session(sid) => STORE.write().show_session(&sid),
        Target::Stored { sdk, cwd } => {
            let cwd = cwd.or_else(|| focused().map(|f| f.2)).unwrap_or_default();
            spawn(async move {
                let opts = CreateSessionOptions { resume: Some(sdk), ..session_defaults(&cwd) };
                if let Err(e) = open_session(Place::Focused, opts, false).await {
                    tracing::warn!("palette resume failed: {e:#}");
                    if let Some(sid) = STORE.peek().focused_session() {
                        STORE.write().add_info(&sid, format!("{}: {}", t("Razgovor nije otvoren"), err_text(&e)), InfoLevel::Error);
                    }
                }
            });
        }
        Target::File(path) => {
            if let Some((sid, _, cwd, _)) = focused() {
                open_file_in_panel(&sid, &cwd, &path);
            }
        }
        Target::Setting(tab) => {
            *SETTINGS_TAB.write() = tab;
            STORE.write().settings_open = true;
        }
    }
}

fn section_icon(s: Section) -> &'static str {
    match s {
        Section::Command => icons::ZAP,
        Section::Conversation => icons::MESSAGE_SQUARE,
        Section::Stored => icons::HISTORY,
        Section::File => icons::FILE,
        Section::Setting => icons::SETTINGS,
    }
}

#[component]
pub fn PaletteModal(on_close: EventHandler<()>) -> Element {
    let mut query = use_signal(String::new);
    let mut selected = use_signal(|| 0usize);
    let recent = use_hook(read_recent);
    let cwd = use_hook(|| focused().map(|f| f.2).unwrap_or_default());
    let stored = use_resource(|| async { blocking(|| mymux_store::transcripts::list_sessions(None, 200)).await });
    let files = use_resource({
        let cwd = cwd.clone();
        move || {
            let (q, cwd) = (query(), cwd.clone());
            async move {
                if q.trim().is_empty() || cwd.is_empty() {
                    return vec![];
                }
                mymux_store::files::search_files(&cwd, q.trim()).await.unwrap_or_default()
            }
        }
    });

    let entries = {
        let st = STORE.read();
        let groups: Vec<(String, String)> = st.groups.iter().map(|g| (g.id.clone(), g.name.clone())).collect();
        let mut v = command_entries(&SETTINGS.read().keys, &groups);
        v.extend(session_entries(&st));
        let open: HashSet<String> = st.sessions.values().filter_map(|s| s.meta.sdk_session_id.clone()).collect();
        v.extend(stored_entries(&stored.read().clone().unwrap_or_default(), &open));
        v.extend(file_entries(&files.read().clone().unwrap_or_default()));
        v.extend(setting_entries(TABS));
        v
    };
    let ranked = rank(entries, &query.read(), &recent, 60);
    let n = ranked.len();
    let sel = selected().min(n.saturating_sub(1));
    let go = move |e: &Entry| {
        on_close.call(());
        run(e);
    };
    let onkey = {
        let ranked = ranked.clone();
        move |e: KeyboardEvent| match e.key() {
            Key::ArrowDown | Key::ArrowUp if n > 0 => {
                e.prevent_default();
                let next = if e.key() == Key::ArrowDown { (sel + 1) % n } else { (sel + n - 1) % n };
                selected.set(next);
                js(format!("mymuxUi.scrollIntoView('palette-{next}')"));
            }
            Key::Enter => {
                e.prevent_default();
                if let Some(x) = ranked.get(sel) {
                    go(x);
                }
            }
            _ => {}
        }
    };
    rsx! {
        Modal { title: t("Paleta naredbi"), on_close, width: "max-w-2xl",
            div { class: "p-2 border-b border-border",
                div { class: "flex items-center gap-2 px-2.5 rounded-lg bg-bg border border-border focus-within:border-border-strong",
                    Icon { svg: icons::SEARCH, size: 14, class: "text-fg-faint" }
                    input {
                        class: "flex-1 h-9 bg-transparent outline-none text-[13.5px] placeholder:text-fg-faint",
                        value: "{query}",
                        placeholder: t("Naredba, razgovor, datoteka ili postavka…"),
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| {
                            query.set(e.value());
                            selected.set(0);
                        },
                        onkeydown: onkey,
                    }
                }
            }
            div { class: "p-1.5 max-h-[60vh] overflow-y-auto",
                if ranked.is_empty() {
                    div { class: "p-8 text-center text-[13px] text-fg-faint", {t("Ništa ne odgovara.")} }
                }
                for (i, e) in ranked.iter().enumerate() {
                    {
                        let e2 = e.clone();
                        let detail = match e.section {
                            Section::Conversation | Section::Stored if !e.detail.is_empty() => basename(&e.detail),
                            _ => e.detail.clone(),
                        };
                        rsx! {
                            button {
                                key: "{e.id}",
                                id: "palette-{i}",
                                class: if i == sel { "w-full flex items-center gap-2.5 px-2.5 py-1.5 rounded-md text-left text-[13px] bg-bg-elev2 text-fg" } else { "w-full flex items-center gap-2.5 px-2.5 py-1.5 rounded-md text-left text-[13px] text-fg-muted" },
                                onmouseenter: move |_| selected.set(i),
                                onclick: move |_| go(&e2),
                                Icon { svg: section_icon(e.section), size: 14, class: "text-fg-faint" }
                                span { class: if e.section == Section::File { "truncate font-mono text-[12.5px]" } else { "truncate" }, "{e.label}" }
                                if !detail.is_empty() {
                                    span { class: "truncate text-[11.5px] text-fg-faint", title: "{e.detail}", "{detail}" }
                                }
                                span { class: "flex-1" }
                                if let Some(k) = e.shortcut.clone() {
                                    kbd { class: "shrink-0 px-1.5 py-0.5 rounded border border-border bg-bg font-mono text-[10.5px] text-fg-faint", "{k}" }
                                }
                                span { class: "shrink-0 text-[10.5px] text-fg-faint w-24 text-right truncate", {e.section.label()} }
                            }
                        }
                    }
                }
            }
            div { class: "px-4 py-2 border-t border-border text-[11px] text-fg-faint",
                {tv("↑↓ odabir · Enter pokreni · Esc zatvori · {n} rezultata", &[("n", &n)])}
            }
        }
    }
}
