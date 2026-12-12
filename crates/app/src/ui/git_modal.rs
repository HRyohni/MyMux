//! Working tree of the session's folder: what really changed on disk, with commit, stash and worktree.

use super::common::{Icon, Modal, Spinner};
use super::icons;
use crate::actions::{open_session, session_defaults};
use crate::runtime::{err_text, STORE};
use crate::state::layout::Dir;
use crate::state::store::Place;
use dioxus::prelude::*;
use mymux_core::types::{CreateSessionOptions, GitStatus};
use mymux_core::{t, tv};

fn status_label(s: &str) -> String {
    match s.chars().next() {
        Some('?') => t("novo"),
        Some('A') => t("dodano"),
        Some('M') => t("izmijenjeno"),
        Some('D') => t("obrisano"),
        Some('R') => t("preimenovano"),
        Some('U') => t("konflikt"),
        _ => s.to_string(),
    }
}

/// A unified diff with added and removed lines tinted.
#[component]
fn UnifiedDiff(text: String) -> Element {
    let lines: Vec<String> = text.replace("\r\n", "\n").split('\n').map(str::to_string).collect();
    rsx! {
        pre { class: "font-mono text-[12px] leading-[1.5] rounded-lg border border-border bg-bg overflow-auto max-h-[22rem]",
            for (i, l) in lines.into_iter().enumerate() {
                {
                    let tone = if ["+++", "---", "diff ", "index "].iter().any(|p| l.starts_with(p)) {
                        "text-fg-faint"
                    } else if l.starts_with("@@") {
                        "text-link bg-bg-elev"
                    } else if l.starts_with('+') {
                        "bg-ok/10"
                    } else if l.starts_with('-') {
                        "bg-danger/10"
                    } else {
                        ""
                    };
                    rsx! { div { key: "{i}", class: "px-2.5 whitespace-pre {tone}", {if l.is_empty() { " ".to_string() } else { l }} } }
                }
            }
        }
    }
}

const BUTTON: &str = "px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] hover:bg-bg-elev2 disabled:opacity-40";
const INPUT: &str = "flex-1 min-w-0 bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong placeholder:text-fg-faint";

#[component]
pub fn GitModal(cwd: String, pane_id: String, mode: String, on_close: EventHandler<()>) -> Element {
    let mut reload = use_signal(|| 0u32);
    let status = use_resource({
        let cwd = cwd.clone();
        move || {
            let cwd = cwd.clone();
            let _ = reload();
            async move { mymux_store::git::git_status(&cwd).await }
        }
    });
    let mut selected = use_signal(|| None::<String>);
    let mut message = use_signal(String::new);
    let mut branch = use_signal(String::new);
    let mut note = use_signal(|| None::<(String, bool)>);
    let mut busy = use_signal(|| false);
    let diff = use_resource({
        let cwd = cwd.clone();
        move || {
            let (cwd, sel) = (cwd.clone(), selected());
            let _ = reload();
            async move {
                match sel {
                    None => String::new(),
                    Some(p) => mymux_store::git::git_diff(&cwd, &p).await.unwrap_or_else(|e| err_text(&e)),
                }
            }
        }
    });

    let mut run = move |fut: std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<String>>>>, after: Box<dyn FnOnce()>| {
        busy.set(true);
        note.set(None);
        spawn(async move {
            match fut.await {
                Ok(text) => {
                    note.set(Some((text, false)));
                    after();
                    reload += 1;
                }
                Err(e) => note.set(Some((err_text(&e), true))),
            }
            busy.set(false);
        });
    };
    let commit = {
        let cwd = cwd.clone();
        move || {
            let (cwd, msg) = (cwd.clone(), message.peek().clone());
            run(Box::pin(async move { mymux_store::git::git_commit(&cwd, &msg).await }), Box::new(move || {
                message.set(String::new());
                selected.set(None);
            }));
        }
    };
    let worktree = {
        let (cwd, pane, mode) = (cwd.clone(), pane_id.clone(), mode.clone());
        move || {
            let (cwd, pane, mode, b) = (cwd.clone(), pane.clone(), mode.clone(), branch.peek().clone());
            run(
                Box::pin(async move {
                    let path = mymux_store::git::git_worktree(&cwd, &b).await?;
                    let new_pane = STORE.write().split_pane(&pane, Dir::Horizontal);
                    open_session(Place::Pane(new_pane), CreateSessionOptions { cwd: path.clone(), permission_mode: Some(mode), ..session_defaults() }, false).await?;
                    on_close.call(());
                    Ok(tv("Worktree je na {path}", &[("path", &path)]))
                }),
                Box::new(|| {}),
            );
        }
    };

    let st: Option<Option<GitStatus>> = status.read().clone();
    let Some(st) = st else {
        return rsx! {
            Modal { title: "Git", on_close,
                div { class: "p-8 text-center text-[13px] text-fg-faint",
                    Spinner { class: "inline mr-2" }
                    {t("Učitavam…")}
                }
            }
        };
    };
    let Some(st) = st else {
        return rsx! {
            Modal { title: "Git", on_close,
                div { class: "p-8 text-center text-[13px] text-fg-faint",
                    {t("Radna mapa nije git repozitorij.")}
                    if let Some((n, _)) = note() {
                        div { class: "mt-2 text-danger", "{n}" }
                    }
                }
            }
        };
    };
    let (added, removed) = st.files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
    let no_files = st.files.is_empty();
    let (mut c1, mut c2, mut w1, mut w2) = (commit.clone(), commit, worktree.clone(), worktree);
    let stash_cwd = cwd.clone();
    rsx! {
        Modal { title: "Git", on_close, width: "max-w-4xl",
            div { class: "p-4 space-y-3 text-[13px]",
                div { class: "flex items-center gap-2",
                    Icon { svg: icons::GIT_BRANCH, size: 14, class: "text-fg-muted" }
                    span { class: "font-mono", "{st.branch}" }
                    if let Some(u) = st.upstream.clone() {
                        span { class: "text-fg-faint text-[12px]", "→ {u}" }
                    }
                    if st.ahead > 0 {
                        span { class: "flex items-center text-[12px] text-fg-muted", title: t("Commitova ispred udaljene grane"),
                            Icon { svg: icons::ARROW_UP, size: 12 }
                            "{st.ahead}"
                        }
                    }
                    if st.behind > 0 {
                        span { class: "flex items-center text-[12px] text-fg-muted", title: t("Commitova iza udaljene grane"),
                            Icon { svg: icons::ARROW_DOWN, size: 12 }
                            "{st.behind}"
                        }
                    }
                    span { class: "flex-1" }
                    span { class: "font-mono text-[12px]",
                        span { class: "text-ok", "+{added}" }
                        " "
                        span { class: "text-danger", "−{removed}" }
                    }
                    button { class: BUTTON, title: t("Osvježi"), onclick: move |_| reload += 1,
                        Icon { svg: icons::REFRESH_CW, size: 12 }
                    }
                }
                if no_files {
                    div { class: "py-6 text-center text-fg-faint", {t("Nema izmjena u radnom stablu.")} }
                } else {
                    div { class: "grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)] gap-3",
                        div { class: "border border-border rounded-lg overflow-auto max-h-[22rem] bg-bg",
                            for f in st.files.iter().cloned() {
                                button {
                                    key: "{f.path}",
                                    title: "{f.path}",
                                    class: if selected().as_ref() == Some(&f.path) { "w-full flex items-center gap-2 px-2.5 py-1 text-left bg-bg-elev2" } else { "w-full flex items-center gap-2 px-2.5 py-1 text-left hover:bg-bg-elev" },
                                    onclick: {
                                        let p = f.path.clone();
                                        move |_| selected.set(Some(p.clone()))
                                    },
                                    span { class: "font-mono text-[12px] truncate flex-1", "{f.path}" }
                                    span { class: "text-[10.5px] text-fg-faint shrink-0", {status_label(&f.status)} }
                                    span { class: "font-mono text-[11px] shrink-0",
                                        span { class: "text-ok", "+{f.added}" }
                                        " "
                                        span { class: "text-danger", "−{f.removed}" }
                                    }
                                }
                            }
                        }
                        if selected().is_some() {
                            UnifiedDiff { text: diff.read().clone().filter(|d| !d.is_empty()).unwrap_or_else(|| t("(nema razlike)")) }
                        } else {
                            div { class: "rounded-lg border border-border flex items-center justify-center text-fg-faint text-[12.5px]", {t("Odaberi datoteku za prikaz razlike")} }
                        }
                    }
                }
                div { class: "flex gap-2",
                    input {
                        class: INPUT,
                        value: message(),
                        placeholder: t("Poruka commita (uključuje sve izmjene)"),
                        oninput: move |e| message.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter && !message.read().trim().is_empty() && !busy() { c1() },
                    }
                    button { class: BUTTON, disabled: busy() || message.read().trim().is_empty() || no_files, onclick: move |_| c2(), "Commit" }
                    button {
                        class: BUTTON,
                        disabled: busy() || no_files,
                        title: t("Spremi sve izmjene u stash (git stash --include-untracked)"),
                        onclick: move |_| {
                            let cwd = stash_cwd.clone();
                            run(Box::pin(async move { mymux_store::git::git_stash(&cwd).await }), Box::new(move || selected.set(None)));
                        },
                        "Stash"
                    }
                }
                div { class: "flex gap-2",
                    input {
                        class: INPUT,
                        value: branch(),
                        placeholder: t("Nova grana za worktree, npr. feature/api"),
                        oninput: move |e| branch.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter && !branch.read().trim().is_empty() && !busy() { w1() },
                    }
                    button {
                        class: BUTTON,
                        disabled: busy() || branch.read().trim().is_empty(),
                        title: t("Napravi worktree na novoj grani u susjednoj mapi i otvori razgovor u njemu, da dva razgovora ne mijenjaju iste datoteke"),
                        onclick: move |_| w2(),
                        {t("Novi worktree + razgovor")}
                    }
                }
                if let Some((text, error)) = note() {
                    div { class: if error { "text-[12px] whitespace-pre-wrap text-danger" } else { "text-[12px] whitespace-pre-wrap text-fg-muted" }, "{text}" }
                }
            }
        }
    }
}
