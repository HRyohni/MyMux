//! The empty pane: pick a folder and an approval mode, or resume an earlier conversation.

use super::bridge::use_controls_inset;
use super::common::Icon;
use super::icons;
use crate::actions::{archive_stored_session, delete_stored_session, open_session, session_defaults};
use crate::runtime::{blocking, err_text, format_date, SETTINGS, STORE};
use crate::state::folder_defaults::resolve;
use crate::state::layout::leaves;
use crate::state::store::{read_recent, Place, RecentEntry, PERMISSION_MODES};
use crate::storage;
use dioxus::prelude::*;
use mymux_core::types::{CreateSessionOptions, StoredSessionInfo, TranscriptHit};
use mymux_core::{t, tv};
use std::collections::HashSet;

const FAV_KEY: &str = "mymux.favDirs";
const RECENT_DIRS_KEY: &str = "mymux.recentDirs";

fn read_list(key: &str) -> Vec<String> {
    storage::get_json(key).unwrap_or_default()
}

fn norm(p: &str) -> String {
    p.trim().trim_end_matches(['\\', '/']).to_string()
}

fn short_name(p: &str) -> String {
    let n = norm(p);
    n.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| p.to_string())
}

fn label(r: &StoredSessionInfo) -> String {
    [r.custom_title.clone(), Some(r.summary.clone()), r.first_prompt.clone()]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| r.session_id.clone())
}

#[component]
pub fn Welcome(pane_id: String) -> Element {
    let mut cwd = use_signal(|| storage::get("mymux.cwd").filter(|c| !c.is_empty()).unwrap_or_else(|| dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()));
    // Follows the defaults of the folder (or the settings, also when they change while this screen is open) until a mode is picked here.
    let mut picked = use_signal(|| None::<String>);
    let mode = picked().unwrap_or_else(|| resolve(&SETTINGS.read(), &cwd.read()).mode);
    let mut show_archived = use_signal(|| false);
    let mut reload = use_signal(|| 0u32);
    let mut renaming = use_signal(|| None::<(String, String)>);
    let mut confirm_delete = use_signal(|| None::<String>);
    let mut error = use_signal(String::new);
    let mut hits = use_signal(|| None::<Vec<TranscriptHit>>);
    let mut searching = use_signal(|| false);
    let mut all_dirs = use_signal(|| false);
    let mut q = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let last_open = use_hook(|| {
        let open: HashSet<String> = STORE.peek().sessions.values().filter_map(|s| s.meta.sdk_session_id.clone()).collect();
        read_recent().into_iter().filter(|r| !open.contains(&r.sdk_session_id)).take(6).collect::<Vec<RecentEntry>>()
    });
    let mut favs = use_signal(|| read_list(FAV_KEY));
    let mut recent_dirs = use_signal(|| read_list(RECENT_DIRS_KEY));
    let multi = leaves(&STORE.read().active().layout).len() > 1;
    let top_id = format!("welcome-top-{pane_id}");
    let inset = use_controls_inset(top_id.clone());

    let recent = use_resource(move || {
        let (dir, all, _) = (cwd(), all_dirs(), reload());
        async move {
            if dir.is_empty() && !all {
                return vec![];
            }
            blocking(move || mymux_store::transcripts::list_sessions(if all { None } else { Some(&dir) }, 80)).await
        }
    });

    let open_ids: HashSet<String> = STORE.read().sessions.values().filter_map(|s| s.meta.sdk_session_id.clone()).collect();
    let needle = q.read().trim().to_lowercase();
    let filtered: Vec<StoredSessionInfo> = recent
        .read()
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !open_ids.contains(&r.session_id))
        .filter(|r| (r.tag.as_deref() == Some("archived")) == show_archived())
        .filter(|r| {
            needle.is_empty()
                || [r.custom_title.as_deref(), Some(r.summary.as_str()), r.first_prompt.as_deref(), r.cwd.as_deref()].iter().flatten().any(|x| x.to_lowercase().contains(&needle))
        })
        .collect();

    let is_fav = favs.read().iter().any(|f| f.to_lowercase() == norm(&cwd.read()).to_lowercase());
    let quick_dirs: Vec<String> = {
        let f = favs.read();
        let mut out = f.clone();
        out.extend(recent_dirs.read().iter().filter(|d| !f.iter().any(|x| x.to_lowercase() == d.to_lowercase())).cloned());
        out
    };

    let start = {
        let pane = pane_id.clone();
        move |resume: Option<String>, dir: Option<String>| {
            let target = dir.unwrap_or_else(|| cwd.peek().clone());
            if target.is_empty() || busy() {
                return;
            }
            busy.set(true);
            storage::set("mymux.cwd", &target);
            let t_norm = norm(&target);
            let mut next: Vec<String> = vec![t_norm.clone()];
            next.extend(recent_dirs.peek().iter().filter(|d| d.to_lowercase() != t_norm.to_lowercase()).cloned());
            next.truncate(8);
            storage::set_json(RECENT_DIRS_KEY, &next);
            recent_dirs.set(next);
            let mode = picked.peek().clone().unwrap_or_else(|| resolve(&SETTINGS.peek(), &target).mode);
            let pane = pane.clone();
            spawn(async move {
                // Model, effort and the rest come from the folder defaults or the settings, for resumed conversations too; the mode is the one chosen here.
                let opts = CreateSessionOptions { resume, permission_mode: Some(mode), ..session_defaults(&target) };
                if let Err(e) = open_session(Place::Pane(pane), opts, false).await {
                    error.set(format!("{}: {}", t("Razgovor nije otvoren"), err_text(&e)));
                }
                busy.set(false);
            });
        }
    };

    let search_content = move || {
        let query = q.peek().clone();
        if query.trim().chars().count() < 2 || searching() {
            return;
        }
        searching.set(true);
        error.set(String::new());
        let dir = if all_dirs() { None } else { Some(cwd.peek().clone()) };
        spawn(async move {
            let r = blocking(move || mymux_store::transcripts::search_transcripts(&query, dir.as_deref())).await;
            hits.set(Some(r));
            searching.set(false);
        });
    };

    let mut mutate = move |what: String, fut: std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>>>>| {
        error.set(String::new());
        spawn(async move {
            match fut.await {
                Ok(()) => reload += 1,
                Err(e) => error.set(format!("{what}: {}", err_text(&e))),
            }
        });
    };
    let commit_rename = move |r: &StoredSessionInfo| {
        let name = renaming.peek().as_ref().map(|(_, t)| t.trim().to_string());
        renaming.set(None);
        if let Some(name) = name.filter(|n| !n.is_empty() && *n != label(r)) {
            let (id, dir) = (r.session_id.clone(), r.cwd.clone());
            mutate(t("Preimenovanje nije uspjelo"), Box::pin(async move { blocking(move || mymux_store::transcripts::rename_session(&id, &name, dir.as_deref())).await }));
        }
    };

    let star_fill: &'static str = if is_fav { "currentColor" } else { "none" };
    let row_btn = "w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-fg hover:bg-bg-elev";
    let pane2 = pane_id.clone();
    let start_main = start.clone();
    let (mut search1, mut search2) = (search_content, search_content);

    rsx! {
        div { class: "flex-1 flex flex-col min-h-0",
            div { id: "{top_id}", class: "h-10 shrink-0 flex",
                div { class: "drag flex-1" }
                if multi {
                    button {
                        class: "no-drag shrink-0 self-center mr-1.5 w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-danger hover:bg-bg-elev2",
                        title: t("Zatvori panel (Ctrl+W)"),
                        onclick: move |_| STORE.write().close_pane(&pane2),
                        Icon { svg: icons::X, size: 15 }
                    }
                }
                div { class: "no-drag shrink-0", style: "width: {inset()}px" }
            }
            div { class: "flex-1 overflow-y-auto",
                div { class: "max-w-xl mx-auto px-6 py-8 fade-in",
                    h1 { class: "text-2xl font-semibold tracking-tight", {t("Novi razgovor")} }
                    p { class: "text-fg-muted mt-1.5", {t("Odaberi radnu mapu u kojoj Claude Code radi.")} }

                    if !last_open.is_empty() {
                        div { class: "mt-6",
                            div { class: "flex items-center gap-2 text-xs font-medium text-fg-muted uppercase tracking-wider",
                                Icon { svg: icons::ROTATE_CCW, size: 13 }
                                " "
                                {t("Nastavi gdje si stao")}
                            }
                            div { class: "mt-2 flex flex-wrap gap-2",
                                for r in last_open.iter().cloned() {
                                    button {
                                        key: "{r.sdk_session_id}",
                                        class: "max-w-full px-3 py-1.5 rounded-full border border-border bg-bg-elev hover:bg-bg-elev2 text-[12.5px] truncate",
                                        disabled: busy(),
                                        onclick: {
                                            let mut start = start.clone();
                                            move |_| start(Some(r.sdk_session_id.clone()), Some(r.cwd.clone()))
                                        },
                                        {t(&r.title)}
                                    }
                                }
                            }
                        }
                    }

                    label { class: "block mt-7 text-xs font-medium text-fg-muted uppercase tracking-wider", {t("Radna mapa")} }
                    div { class: "mt-2 flex gap-2",
                        input {
                            value: cwd(),
                            spellcheck: false,
                            class: "flex-1 bg-bg-elev border border-border rounded-lg px-3 py-2 font-mono text-[13px] outline-none focus:border-border-strong",
                            oninput: move |e| cwd.set(e.value()),
                        }
                        button {
                            class: "px-3 py-2 rounded-lg border border-border bg-bg-elev hover:bg-bg-elev2 text-fg-muted hover:text-fg flex items-center gap-2 text-[13px]",
                            onclick: move |_| {
                                spawn(async move {
                                    if let Some(dir) = crate::platform::pick_folder().await {
                                        cwd.set(dir);
                                    }
                                });
                            },
                            Icon { svg: icons::FOLDER_OPEN, size: 15 }
                            " "
                            {t("Odaberi")}
                        }
                        button {
                            disabled: cwd.read().is_empty(),
                            title: if is_fav { t("Ukloni iz omiljenih") } else { t("Dodaj u omiljene mape") },
                            class: if is_fav { "w-10 rounded-lg border flex items-center justify-center transition disabled:opacity-40 border-accent/60 bg-accent-soft/60 text-accent" } else { "w-10 rounded-lg border flex items-center justify-center transition disabled:opacity-40 border-border bg-bg-elev hover:bg-bg-elev2 text-fg-muted hover:text-fg" },
                            onclick: move |_| {
                                let c = norm(&cwd.peek());
                                if c.is_empty() {
                                    return;
                                }
                                let mut next = favs.peek().clone();
                                if next.iter().any(|f| f.to_lowercase() == c.to_lowercase()) {
                                    next.retain(|f| f.to_lowercase() != c.to_lowercase());
                                } else {
                                    next.push(c);
                                }
                                storage::set_json(FAV_KEY, &next);
                                favs.set(next);
                            },
                            Icon { svg: icons::STAR, size: 15, fill: star_fill }
                        }
                    }
                    if !quick_dirs.is_empty() {
                        div { class: "mt-2 flex flex-wrap gap-1.5",
                            for dir in quick_dirs {
                                {
                                    let fav = favs.read().contains(&dir);
                                    let active = norm(&cwd.read()).to_lowercase() == dir.to_lowercase();
                                    let (d1, d2) = (dir.clone(), dir.clone());
                                    rsx! {
                                        span {
                                            key: "{dir}",
                                            title: "{dir}",
                                            class: if active { "group inline-flex items-center gap-1 pl-2 pr-1.5 h-7 rounded-full border text-[12px] transition border-accent/60 bg-accent-soft/50 text-fg" } else { "group inline-flex items-center gap-1 pl-2 pr-1.5 h-7 rounded-full border text-[12px] transition border-border bg-bg-elev text-fg-muted hover:text-fg hover:bg-bg-elev2" },
                                            button { class: "flex items-center gap-1", onclick: move |_| cwd.set(d1.clone()),
                                                if fav {
                                                    Icon { svg: icons::STAR, size: 11, class: "text-accent", fill: "currentColor" }
                                                } else {
                                                    Icon { svg: icons::CLOCK, size: 11, class: "text-fg-faint" }
                                                }
                                                {short_name(&dir)}
                                            }
                                            if fav {
                                                button {
                                                    title: t("Ukloni"),
                                                    class: "w-4 h-4 rounded-full flex items-center justify-center text-fg-faint hover:text-danger opacity-0 group-hover:opacity-100",
                                                    onclick: move |_| {
                                                        let next: Vec<String> = favs.peek().iter().filter(|f| **f != d2).cloned().collect();
                                                        storage::set_json(FAV_KEY, &next);
                                                        favs.set(next);
                                                    },
                                                    Icon { svg: icons::X, size: 10 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    label { class: "block mt-6 text-xs font-medium text-fg-muted uppercase tracking-wider", {t("Odobravanje alata")} }
                    div { class: "mt-2 grid grid-cols-2 gap-2",
                        for m in PERMISSION_MODES {
                            button {
                                key: "{m.value}",
                                class: if mode == m.value { "text-left px-3 py-2.5 rounded-lg border transition border-accent bg-accent-soft/60" } else { "text-left px-3 py-2.5 rounded-lg border transition border-border bg-bg-elev hover:bg-bg-elev2" },
                                onclick: move |_| picked.set(Some(m.value.to_string())),
                                div { class: "text-[13px] font-medium", {t(m.label)} }
                                div { class: "text-[11.5px] text-fg-muted mt-0.5", {t(m.hint)} }
                            }
                        }
                    }

                    button {
                        class: "mt-8 w-full flex items-center justify-center gap-2 px-4 py-2.5 rounded-lg bg-accent text-black font-medium hover:brightness-110 disabled:opacity-50 disabled:hover:brightness-100 transition",
                        disabled: cwd.read().is_empty() || busy(),
                        onclick: {
                            let mut start = start_main.clone();
                            move |_| start(None, None)
                        },
                        {t("Započni razgovor")}
                        " "
                        Icon { svg: icons::ARROW_RIGHT, size: 16 }
                    }

                    div { class: "mt-10",
                        div { class: "flex items-center justify-between gap-2",
                            div { class: "flex items-center gap-2 text-xs font-medium text-fg-muted uppercase tracking-wider",
                                Icon { svg: icons::HISTORY, size: 13 }
                                " "
                                {t("Prijašnje sesije")}
                            }
                            div { class: "flex items-center gap-3 text-[12px] text-fg-muted select-none",
                                label { class: "flex items-center gap-1.5 cursor-pointer",
                                    input { r#type: "checkbox", class: "accent-accent", checked: show_archived(), onchange: move |e| show_archived.set(e.checked()) }
                                    {t("arhivirane")}
                                }
                                label { class: "flex items-center gap-1.5 cursor-pointer",
                                    input { r#type: "checkbox", class: "accent-accent", checked: all_dirs(), onchange: move |e| all_dirs.set(e.checked()) }
                                    {t("sve mape")}
                                }
                            }
                        }
                        div { class: "mt-2 flex items-center gap-2 bg-bg-elev border border-border rounded-lg px-3 h-9 focus-within:border-border-strong",
                            Icon { svg: icons::SEARCH, size: 14, class: "text-fg-faint" }
                            input {
                                value: q(),
                                placeholder: t("Pretraži po naslovu ili prvoj poruci…"),
                                class: "flex-1 bg-transparent outline-none text-[13px] placeholder:text-fg-faint",
                                oninput: move |e| {
                                    q.set(e.value());
                                    hits.set(None);
                                },
                                onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter { search1() },
                            }
                            button {
                                class: "shrink-0 text-[11.5px] text-fg-muted hover:text-fg disabled:opacity-40",
                                disabled: q.read().trim().chars().count() < 2 || searching(),
                                title: t("Pretraži i tekst poruka u transkriptima (Enter)"),
                                onclick: move |_| search2(),
                                {if searching() { t("tražim…") } else { t("u sadržaju") }}
                            }
                        }
                        if let Some(hits) = hits() {
                            div { class: "mt-2 border border-accent/40 rounded-lg overflow-hidden divide-y divide-border",
                                div { class: "px-3 py-1.5 text-[11px] uppercase tracking-wider text-fg-faint bg-bg-elev", {tv("Pronađeno u sadržaju ({n})", &[("n", &hits.len())])} }
                                if hits.is_empty() {
                                    div { class: "px-3 py-3 text-[12.5px] text-fg-faint text-center", {t("Nijedna poruka ne sadrži taj tekst.")} }
                                }
                                for h in hits {
                                    button {
                                        key: "{h.session_id}",
                                        class: "w-full text-left px-3 py-2 hover:bg-bg-elev2 disabled:opacity-50",
                                        disabled: busy() || open_ids.contains(&h.session_id),
                                        onclick: {
                                            let mut start = start.clone();
                                            let (id, dir) = (h.session_id.clone(), h.cwd.clone().unwrap_or_else(|| cwd.peek().clone()));
                                            move |_| start(Some(id.clone()), Some(dir.clone()))
                                        },
                                        div { class: "truncate text-[13px]",
                                            {t(&h.title)}
                                            {if open_ids.contains(&h.session_id) { format!(" {}", t("(već otvoren)")) } else { String::new() }}
                                        }
                                        div { class: "text-[12px] text-fg-muted mt-0.5 line-clamp-2", "{h.snippet}" }
                                        div { class: "truncate text-[11px] text-fg-faint mt-0.5",
                                            {format_date(h.last_modified)}
                                            {h.cwd.as_ref().map(|c| format!(" · {c}")).unwrap_or_default()}
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "mt-2 divide-y divide-border border border-border rounded-lg overflow-hidden",
                            if filtered.is_empty() {
                                div { class: "px-3 py-4 text-[12.5px] text-fg-faint text-center",
                                    {if show_archived() { t("Nema arhiviranih sesija") } else { t("Nema sesija") }}
                                }
                            }
                            for r in filtered.into_iter().take(30) {
                                {
                                    let is_renaming = renaming.read().as_ref().is_some_and(|(id, _)| *id == r.session_id);
                                    let (r1, r2, r3, r4, r5, r6) = (r.clone(), r.clone(), r.clone(), r.clone(), r.clone(), r.clone());
                                    let mut start = start.clone();
                                    let archived = show_archived();
                                    rsx! {
                                        div { key: "{r.session_id}", class: "group/row px-3 py-2.5 hover:bg-bg-elev2 transition flex items-center gap-2",
                                            if is_renaming {
                                                input {
                                                    value: renaming.read().as_ref().map(|x| x.1.clone()).unwrap_or_default(),
                                                    class: "flex-1 min-w-0 h-8 px-2 rounded-md bg-bg border border-accent text-[13px] outline-none",
                                                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                                                    oninput: move |e| renaming.set(Some((r1.session_id.clone(), e.value()))),
                                                    onblur: {
                                                        let mut c = commit_rename;
                                                        move |_| c(&r2)
                                                    },
                                                    onkeydown: {
                                                        let mut c = commit_rename;
                                                        move |e: KeyboardEvent| {
                                                            if e.key() == Key::Enter {
                                                                c(&r3);
                                                            }
                                                            if e.key() == Key::Escape {
                                                                renaming.set(None);
                                                            }
                                                        }
                                                    },
                                                }
                                            } else {
                                                button {
                                                    class: "min-w-0 flex-1 text-left",
                                                    disabled: busy(),
                                                    onclick: move |_| start(Some(r4.session_id.clone()), r4.cwd.clone()),
                                                    div { class: "truncate text-[13px]", {label(&r)} }
                                                    div { class: "truncate text-[11px] text-fg-faint mt-0.5",
                                                        {format_date(r.last_modified)}
                                                        {if all_dirs() { r.cwd.as_ref().map(|c| format!(" · {c}")).unwrap_or_default() } else { String::new() }}
                                                        {r.git_branch.as_ref().map(|b| format!(" · {b}")).unwrap_or_default()}
                                                    }
                                                }
                                            }
                                            div { class: "shrink-0 flex items-center gap-0.5 opacity-0 group-hover/row:opacity-100 focus-within:opacity-100",
                                                button { class: row_btn, title: t("Preimenuj"), onclick: move |_| renaming.set(Some((r5.session_id.clone(), label(&r5)))),
                                                    Icon { svg: icons::PENCIL, size: 13 }
                                                }
                                                button {
                                                    class: row_btn,
                                                    title: if archived { t("Vrati iz arhive") } else { t("Arhiviraj (sakrij s popisa)") },
                                                    onclick: {
                                                        let (id, dir) = (r.session_id.clone(), r.cwd.clone());
                                                        move |_| mutate(t("Arhiviranje nije uspjelo"), Box::pin(archive_stored_session(id.clone(), dir.clone(), !archived)))
                                                    },
                                                    if archived {
                                                        Icon { svg: icons::ARCHIVE_RESTORE, size: 13 }
                                                    } else {
                                                        Icon { svg: icons::ARCHIVE, size: 13 }
                                                    }
                                                }
                                                if confirm_delete().as_ref() == Some(&r.session_id) {
                                                    button {
                                                        class: "h-6 px-2 rounded-md bg-danger text-white text-[11px]",
                                                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                                                        onblur: move |_| confirm_delete.set(None),
                                                        onclick: move |_| {
                                                            confirm_delete.set(None);
                                                            mutate(t("Brisanje nije uspjelo"), Box::pin(delete_stored_session(r6.session_id.clone(), r6.cwd.clone())));
                                                        },
                                                        {t("Obriši trajno?")}
                                                    }
                                                } else {
                                                    button {
                                                        class: "{row_btn} hover:text-danger",
                                                        title: t("Obriši transkript"),
                                                        onclick: {
                                                            let id = r.session_id.clone();
                                                            move |_| confirm_delete.set(Some(id.clone()))
                                                        },
                                                        Icon { svg: icons::TRASH_2, size: 13 }
                                                    }
                                                }
                                            }
                                            Icon { svg: icons::ARROW_RIGHT, size: 14, class: "text-fg-faint" }
                                        }
                                    }
                                }
                            }
                        }
                        if !error.read().is_empty() {
                            div { class: "mt-2 text-[12px] text-danger", "{error}" }
                        }
                    }
                }
            }
        }
    }
}
