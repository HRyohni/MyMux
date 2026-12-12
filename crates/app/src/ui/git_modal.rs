//! Working tree of the session's folder: what really changed on disk, reviewed hunk by hunk (keep
//! or discard each), then commit what was kept; also stash and worktree.

use super::common::{Icon, Modal, Spinner};
use super::icons;
use crate::actions::{open_session, session_defaults};
use crate::runtime::{err_text, STORE};
use crate::state::layout::Dir;
use crate::state::store::Place;
use dioxus::prelude::*;
use mymux_core::types::{CreateSessionOptions, GitStatus};
use mymux_core::{t, tv};
use mymux_store::hunks::{self, FileDiff, FileKind, Hunk, Pick, Review};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Hunks longer than this show their beginning only.
const MAX_HUNK_LINES: usize = 400;

fn kind_label(f: &FileDiff) -> String {
    match f.kind {
        FileKind::Untracked => t("novo"),
        FileKind::Added => t("dodano"),
        FileKind::Modified => t("izmijenjeno"),
        FileKind::Deleted => t("obrisano"),
        FileKind::Renamed => t("preimenovano"),
    }
}

/// Files whose hunks can be kept one by one; the others (untracked, binary, mode changes) go whole.
fn hunk_level(f: &FileDiff) -> bool {
    !f.whole && !f.hunks.is_empty()
}

fn file_key(f: &FileDiff) -> u64 {
    let mut h = DefaultHasher::new();
    ("file", &f.path, &f.old_path).hash(&mut h);
    h.finish()
}

/// The keys a file's keep decisions are stored under: one per hunk, or one for the whole file.
fn units(f: &FileDiff) -> Vec<u64> {
    if hunk_level(f) {
        f.hunks.iter().map(|h| h.key(&f.path)).collect()
    } else {
        vec![file_key(f)]
    }
}

/// What to stage: the kept hunks of each file, whole files where they cannot be split.
fn picks(files: &[FileDiff], kept: &HashSet<u64>) -> Vec<Pick> {
    files
        .iter()
        .filter_map(|f| {
            if hunk_level(f) {
                let idx: Vec<usize> = f.hunks.iter().enumerate().filter(|(_, h)| kept.contains(&h.key(&f.path))).map(|(i, _)| i).collect();
                (!idx.is_empty()).then(|| Pick { file: f.clone(), hunks: idx })
            } else {
                kept.contains(&file_key(f)).then(|| Pick::whole(f))
            }
        })
        .collect()
}

/// Paths Claude reported (absolute, or relative to the session folder) as paths relative to the repository root.
fn repo_relative(root: &str, cwd: &str, paths: &[String]) -> HashSet<String> {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_string();
    let key = |s: &str| if cfg!(windows) { s.to_lowercase() } else { s.to_string() };
    let (root, cwd) = (norm(root), norm(cwd));
    paths
        .iter()
        .filter_map(|p| {
            let p = norm(p);
            let abs = if p.starts_with('/') || p.get(1..2) == Some(":") { p } else { format!("{cwd}/{p}") };
            let prefix = format!("{}/", key(&root));
            key(&abs).starts_with(&prefix).then(|| key(&abs[prefix.len()..]))
        })
        .collect()
}

#[derive(Clone, PartialEq, Debug)]
enum Mark {
    None,
    Some,
    All,
}

fn mark_of(f: &FileDiff, kept: &HashSet<u64>) -> Mark {
    let u = units(f);
    let n = u.iter().filter(|k| kept.contains(k)).count();
    if n == 0 {
        Mark::None
    } else if n == u.len() {
        Mark::All
    } else {
        Mark::Some
    }
}

fn line_tone(l: &str) -> &'static str {
    match l.as_bytes().first() {
        Some(b'+') => "bg-ok/10",
        Some(b'-') => "bg-danger/10",
        Some(b'\\') => "text-fg-faint",
        _ => "",
    }
}

#[component]
fn HunkLines(hunk: Hunk) -> Element {
    let extra = hunk.lines.len().saturating_sub(MAX_HUNK_LINES);
    rsx! {
        pre { class: "font-mono text-[12px] leading-[1.5] overflow-x-auto",
            for (i, l) in hunk.lines.iter().take(MAX_HUNK_LINES).enumerate() {
                div { key: "{i}", class: "px-2.5 whitespace-pre {line_tone(l)}", {if l.is_empty() { " ".to_string() } else { l.trim_end_matches('\r').to_string() }} }
            }
            if extra > 0 {
                div { class: "px-2.5 text-fg-faint", {tv("… još {n} redaka", &[("n", &extra)])} }
            }
        }
    }
}

const BUTTON: &str = "px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] hover:bg-bg-elev2 disabled:opacity-40";
const SMALL: &str = "h-6 px-2 rounded-md border border-border bg-bg text-[11.5px] flex items-center gap-1 hover:bg-bg-elev2 disabled:opacity-40";
const INPUT: &str = "flex-1 min-w-0 bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong placeholder:text-fg-faint";

type Job = std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<String>>>>;

#[component]
pub fn GitModal(
    cwd: String,
    pane_id: String,
    mode: String,
    /// Files this conversation changed; the review starts filtered to them.
    #[props(default)]
    focus: Vec<String>,
    on_close: EventHandler<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let status = use_resource({
        let cwd = cwd.clone();
        move || {
            let cwd = cwd.clone();
            let _ = reload();
            async move { mymux_store::git::git_status(&cwd).await }
        }
    });
    let review = use_resource({
        let cwd = cwd.clone();
        move || {
            let cwd = cwd.clone();
            let _ = reload();
            async move { hunks::review(&cwd).await.map_err(|e| err_text(&e)) }
        }
    });
    let mut kept = use_signal(HashSet::<u64>::new);
    let mut selected = use_signal(|| None::<String>);
    let mut only_focus = use_signal(|| !focus.is_empty());
    // Discarding asks first: what it would discard and the question.
    let mut confirm = use_signal(|| None::<(String, Vec<Pick>)>);
    let mut message = use_signal(String::new);
    let mut branch = use_signal(String::new);
    let mut note = use_signal(|| None::<(String, bool)>);
    let mut busy = use_signal(|| false);

    let mut run = move |fut: Job, after: Box<dyn FnOnce()>| {
        if busy() {
            return;
        }
        busy.set(true);
        note.set(None);
        spawn(async move {
            match fut.await {
                Ok(text) => {
                    note.set((!text.is_empty()).then_some((text, false)));
                    after();
                }
                Err(e) => note.set(Some((err_text(&e), true))),
            }
            reload += 1;
            busy.set(false);
        });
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
                div { class: "p-8 text-center text-[13px] text-fg-faint", {t("Radna mapa nije git repozitorij.")} }
            }
        };
    };
    let rv: Option<Result<Review, String>> = review.read().clone();
    let (rv, review_err) = match rv {
        Some(Ok(r)) => (r, None),
        Some(Err(e)) => (Review::default(), Some(e)),
        None => (Review::default(), None),
    };
    let root = rv.root.clone();
    let focus_set = repo_relative(&root, &cwd, &focus);
    let has_focus = !focus_set.is_empty();
    let in_focus = |f: &FileDiff| {
        let k = |p: &str| if cfg!(windows) { p.to_lowercase() } else { p.to_string() };
        focus_set.contains(&k(&f.path)) || f.old_path.as_deref().is_some_and(|o| focus_set.contains(&k(o)))
    };
    let files: Vec<FileDiff> = rv.files.iter().filter(|f| !(only_focus() && has_focus) || in_focus(f)).cloned().collect();
    let hidden = rv.files.len() - files.len();
    let current = selected().and_then(|p| files.iter().find(|f| f.path == p).cloned()).or_else(|| files.first().cloned());
    let kept_now = kept.read().clone();
    let chosen = picks(&files, &kept_now);
    let kept_hunks: usize = chosen.iter().map(|p| if hunk_level(&p.file) { p.hunks.len() } else { 1 }).sum();
    let (added, removed) = st.files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
    let no_files = st.files.is_empty();
    let staged = rv.staged.clone();
    let can_commit_kept = !chosen.is_empty() || !staged.is_empty();

    let commit_kept = {
        let (root, chosen) = (root.clone(), chosen.clone());
        move || {
            let (root, chosen, msg) = (root.clone(), chosen.clone(), message.peek().clone());
            run(Box::pin(async move { hunks::commit_picks(&root, &chosen, &msg).await }), Box::new(move || {
                message.set(String::new());
                kept.set(HashSet::new());
            }));
        }
    };
    let commit_all = {
        let cwd = cwd.clone();
        move || {
            let (cwd, msg) = (cwd.clone(), message.peek().clone());
            run(Box::pin(async move { mymux_store::git::git_commit(&cwd, &msg).await }), Box::new(move || {
                message.set(String::new());
                kept.set(HashSet::new());
            }));
        }
    };
    let stage_kept = {
        let (root, chosen) = (root.clone(), chosen.clone());
        move |_| {
            let (root, chosen) = (root.clone(), chosen.clone());
            run(
                Box::pin(async move {
                    hunks::stage(&root, &chosen).await?;
                    Ok(t("Zadržane izmjene su u indeksu (staged)."))
                }),
                Box::new(move || kept.set(HashSet::new())),
            );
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
    // Discards right away (one hunk) or after the confirmation (files).
    let discard = {
        let root = root.clone();
        move |list: Vec<Pick>| {
            let root = root.clone();
            run(
                Box::pin(async move {
                    for p in &list {
                        hunks::revert(&root, p).await?;
                    }
                    Ok(String::new())
                }),
                Box::new(|| {}),
            );
        }
    };
    let ask_discard = move |list: Vec<Pick>| {
        let untracked = list.iter().filter(|p| p.file.kind == FileKind::Untracked).count();
        let mut q = tv("Odbaciti izmjene u {n} datoteka? To se ne može poništiti.", &[("n", &list.len())]);
        if untracked > 0 {
            q = format!("{q} {}", tv("Novih datoteka koje će biti obrisane: {n}.", &[("n", &untracked)]));
        }
        confirm.set(Some((q, list)));
    };

    let (mut c1, mut c2, mut ca, mut w1, mut w2) = (commit_kept.clone(), commit_kept, commit_all, worktree.clone(), worktree);
    let stash_cwd = cwd.clone();
    let all_units: Vec<u64> = files.iter().flat_map(units).collect();
    let all_picks: Vec<Pick> = files.iter().map(Pick::whole).collect();
    let (mut ask1, mut ask2) = (ask_discard, ask_discard);
    let discard1 = discard.clone();
    let mut discard2 = discard;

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
                if let Some(e) = review_err {
                    div { class: "text-[12px] whitespace-pre-wrap text-danger", "{e}" }
                } else if rv.files.is_empty() {
                    div { class: "py-6 text-center text-fg-faint",
                        if staged.is_empty() { {t("Nema izmjena u radnom stablu.")} } else { {t("Sve je izmjene već u indeksu (staged).")} }
                    }
                } else {
                    div { class: "flex items-center gap-2 flex-wrap text-[12px]",
                        if has_focus {
                            label { class: "flex items-center gap-1.5 text-fg-muted cursor-pointer select-none",
                                input { r#type: "checkbox", class: "accent-accent", checked: only_focus(), onchange: move |e| only_focus.set(e.checked()) }
                                {t("Samo datoteke ovog razgovora")}
                                if only_focus() && hidden > 0 {
                                    span { class: "text-fg-faint", {tv("(još {n} skriveno)", &[("n", &hidden)])} }
                                }
                            }
                        }
                        span { class: "flex-1" }
                        span { class: "text-fg-faint", {tv("Zadržano: {n}", &[("n", &kept_hunks)])} }
                        button {
                            class: SMALL,
                            disabled: busy() || files.is_empty(),
                            title: t("Označi sve prikazane izmjene za commit"),
                            onclick: move |_| kept.with_mut(|k| k.extend(all_units.iter().copied())),
                            Icon { svg: icons::CHECK, size: 12 }
                            {t("Zadrži sve")}
                        }
                        button {
                            class: SMALL,
                            disabled: busy() || files.is_empty(),
                            title: t("Vrati sve prikazane datoteke na stanje iz indeksa; nove datoteke se brišu"),
                            onclick: move |_| ask1(all_picks.clone()),
                            Icon { svg: icons::UNDO_2, size: 12 }
                            {t("Odbaci sve")}
                        }
                    }
                    div { class: "grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)] gap-3",
                        div { class: "border border-border rounded-lg overflow-auto max-h-[22rem] bg-bg",
                            for f in files.iter().cloned() {
                                {
                                    let mark = mark_of(&f, &kept_now);
                                    let active = current.as_ref().is_some_and(|c| c.path == f.path);
                                    let p = f.path.clone();
                                    rsx! {
                                        button {
                                            key: "{f.path}",
                                            title: "{f.path}",
                                            class: if active { "w-full flex items-center gap-2 px-2.5 py-1 text-left bg-bg-elev2" } else { "w-full flex items-center gap-2 px-2.5 py-1 text-left hover:bg-bg-elev" },
                                            onclick: move |_| selected.set(Some(p.clone())),
                                            match mark {
                                                Mark::All => rsx! { Icon { svg: icons::CIRCLE_CHECK, size: 13, class: "text-ok" } },
                                                Mark::Some => rsx! { Icon { svg: icons::CIRCLE_DOT, size: 13, class: "text-ok" } },
                                                Mark::None => rsx! { Icon { svg: icons::CIRCLE, size: 13, class: "text-fg-faint" } },
                                            }
                                            span { class: "font-mono text-[12px] truncate flex-1", "{f.path}" }
                                            span { class: "text-[10.5px] text-fg-faint shrink-0", {kind_label(&f)} }
                                            span { class: "font-mono text-[11px] shrink-0",
                                                span { class: "text-ok", "+{f.added()}" }
                                                " "
                                                span { class: "text-danger", "−{f.removed()}" }
                                            }
                                        }
                                    }
                                }
                            }
                            if files.is_empty() {
                                div { class: "p-4 text-center text-fg-faint text-[12px]", {t("Ovaj razgovor nema izmjena koje git vidi.")} }
                            }
                        }
                        if let Some(f) = current.clone() {
                            {
                                let fk = file_key(&f);
                                let units_of = units(&f);
                                let all_kept = mark_of(&f, &kept_now) == Mark::All;
                                let whole_pick = Pick::whole(&f);
                                let split = hunk_level(&f);
                                let untracked = f.kind == FileKind::Untracked;
                                rsx! {
                                    div { class: "rounded-lg border border-border bg-bg overflow-auto max-h-[22rem]",
                                        div { class: "flex items-center gap-1.5 px-2.5 py-1.5 border-b border-border bg-bg-elev text-[12px]",
                                            span { class: "font-mono truncate flex-1 min-w-0", title: "{f.path}",
                                                if let Some(o) = f.old_path.clone() { "{o} → " }
                                                "{f.path}"
                                            }
                                            button {
                                                class: if all_kept { "{SMALL} text-ok" } else { SMALL.to_string() },
                                                disabled: busy(),
                                                title: t("Označi cijelu datoteku za commit"),
                                                onclick: move |_| kept.with_mut(|k| if all_kept { units_of.iter().for_each(|u| { k.remove(u); }) } else { k.extend(units_of.iter().copied()) }),
                                                Icon { svg: icons::CHECK, size: 12 }
                                                if all_kept { {t("Zadržano")} } else { {t("Zadrži datoteku")} }
                                            }
                                            button {
                                                class: "{SMALL} hover:text-danger",
                                                disabled: busy(),
                                                title: if untracked { t("Obriši ovu novu datoteku") } else { t("Vrati cijelu datoteku na stanje iz indeksa") },
                                                onclick: move |_| ask2(vec![whole_pick.clone()]),
                                                Icon { svg: if untracked { icons::TRASH_2 } else { icons::UNDO_2 }, size: 12 }
                                                if untracked { {t("Obriši")} } else { {t("Odbaci datoteku")} }
                                            }
                                        }
                                        if f.whole && f.hunks.is_empty() {
                                            div { class: "p-4 text-center text-fg-faint text-[12px]", {t("Binarna ili prevelika datoteka: može se zadržati ili odbaciti samo cijela.")} }
                                        } else if f.hunks.is_empty() {
                                            div { class: "p-4 text-center text-fg-faint text-[12px]", {t("Promijenjena su samo prava pristupa datoteci.")} }
                                        }
                                        for (i, h) in f.hunks.iter().cloned().enumerate() {
                                            {
                                                let key = if split { h.key(&f.path) } else { fk };
                                                let is_kept = kept_now.contains(&key);
                                                let pick = Pick { file: f.clone(), hunks: vec![i] };
                                                let mut d = discard1.clone();
                                                rsx! {
                                                    div {
                                                        key: "{key}",
                                                        class: "border-b border-border",
                                                        style: if is_kept { "box-shadow: inset 3px 0 0 var(--color-ok)" } else { "" },
                                                        if split {
                                                            div { class: "flex items-center gap-1.5 px-2.5 py-1 bg-bg-elev text-[11.5px]",
                                                                span { class: "font-mono text-link truncate flex-1 min-w-0", "{h.header}" }
                                                                span { class: "font-mono shrink-0",
                                                                    span { class: "text-ok", "+{h.added()}" }
                                                                    " "
                                                                    span { class: "text-danger", "−{h.removed()}" }
                                                                }
                                                                button {
                                                                    class: if is_kept { "{SMALL} text-ok" } else { SMALL.to_string() },
                                                                    disabled: busy(),
                                                                    title: t("Zadrži ovaj dio: ide u commit"),
                                                                    onclick: move |_| kept.with_mut(|k| if !k.remove(&key) { k.insert(key); }),
                                                                    Icon { svg: icons::CHECK, size: 12 }
                                                                    if is_kept { {t("Zadržano")} } else { {t("Zadrži")} }
                                                                }
                                                                button {
                                                                    class: "{SMALL} hover:text-danger",
                                                                    disabled: busy(),
                                                                    title: t("Odbaci ovaj dio iz radnog stabla (git apply -R)"),
                                                                    onclick: move |_| d(vec![pick.clone()]),
                                                                    Icon { svg: icons::UNDO_2, size: 12 }
                                                                    {t("Odbaci")}
                                                                }
                                                            }
                                                        }
                                                        HunkLines { hunk: h }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "rounded-lg border border-border flex items-center justify-center text-fg-faint text-[12.5px]", {t("Odaberi datoteku za prikaz razlike")} }
                        }
                    }
                }
                if !staged.is_empty() {
                    div { class: "text-[12px] text-fg-muted truncate", title: staged.join("\n"),
                        {tv("Već u indeksu, ide u svaki commit ({n}): ", &[("n", &staged.len())])}
                        span { class: "font-mono", {staged.join(", ")} }
                    }
                }
                if let Some((q, list)) = confirm() {
                    div { class: "flex items-center gap-2 px-3 py-2 rounded-lg border border-danger/40 bg-danger/10 text-[12.5px]",
                        Icon { svg: icons::ALERT_CIRCLE, size: 14, class: "text-danger" }
                        span { class: "flex-1", "{q}" }
                        button { class: BUTTON, onclick: move |_| confirm.set(None), {t("Odustani")} }
                        button {
                            class: "px-3 py-1.5 rounded-lg bg-danger text-white text-[12.5px] font-medium hover:brightness-110 disabled:opacity-40",
                            disabled: busy(),
                            onclick: move |_| {
                                confirm.set(None);
                                discard2(list.clone());
                            },
                            {t("Odbaci")}
                        }
                    }
                }
                div { class: "flex gap-2",
                    input {
                        class: INPUT,
                        value: message(),
                        placeholder: t("Poruka commita"),
                        oninput: move |e| message.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter && !message.read().trim().is_empty() && !busy() && can_commit_kept { c1() },
                    }
                    button {
                        class: BUTTON,
                        disabled: busy() || chosen.is_empty(),
                        title: t("Stavi zadržane dijelove u indeks bez commita"),
                        onclick: stage_kept,
                        "Stage"
                    }
                    button {
                        class: "px-3 py-1.5 rounded-lg bg-accent text-black text-[12.5px] font-medium hover:brightness-110 disabled:opacity-40",
                        disabled: busy() || message.read().trim().is_empty() || !can_commit_kept,
                        title: t("Commit zadržanih dijelova (i onoga što je već u indeksu)"),
                        onclick: move |_| c2(),
                        {t("Commit zadržanog")}
                    }
                    button {
                        class: BUTTON,
                        disabled: busy() || message.read().trim().is_empty() || no_files,
                        title: t("Commit svih izmjena, i novih datoteka (git add -A)"),
                        onclick: move |_| ca(),
                        {t("Commit sve")}
                    }
                    button {
                        class: BUTTON,
                        disabled: busy() || no_files,
                        title: t("Spremi sve izmjene u stash (git stash --include-untracked)"),
                        onclick: move |_| {
                            let cwd = stash_cwd.clone();
                            run(Box::pin(async move { mymux_store::git::git_stash(&cwd).await }), Box::new(move || kept.set(HashSet::new())));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_paths_relative_to_the_repository() {
        let paths = vec!["C:\\work\\repo\\src\\a.rs".to_string(), "lib/b.rs".to_string(), "C:/elsewhere/c.rs".to_string()];
        let got = repo_relative("C:/work/repo", "C:\\work\\repo\\crates", &paths);
        let want: HashSet<String> = ["src/a.rs", "crates/lib/b.rs"].iter().map(|s| s.to_string()).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn kept_hunks_become_picks() {
        let f = hunks::parse_diff("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,1 +1,1 @@\n-a\n+b\n@@ -9,1 +9,1 @@\n-c\n+d\n").remove(0);
        let untracked = FileDiff { path: "new.txt".into(), old_path: None, kind: FileKind::Untracked, header: vec![], hunks: vec![], whole: true };
        let kept: HashSet<u64> = [f.hunks[1].key("f"), file_key(&untracked)].into_iter().collect();
        let p = picks(&[f.clone(), untracked.clone()], &kept);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].hunks, [1]);
        assert_eq!(p[1].file.path, "new.txt");
        assert_eq!(mark_of(&f, &kept), Mark::Some);
        assert_eq!(mark_of(&untracked, &kept), Mark::All);
    }
}
