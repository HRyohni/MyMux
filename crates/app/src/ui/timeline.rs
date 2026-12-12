//! Checkpoints of a conversation: every prompt with its time and what Claude changed from then on,
//! and rewinding the files to the state before one of them (optionally continuing from there in a
//! fork). Opened from the chat header or from a prompt's hover actions.

use super::common::{Icon, Modal, Shared, Spinner};
use super::icons;
use crate::actions::branch_before;
use crate::runtime::{agent, err_text, format_short_date, js, js_str, STORE};
use crate::state::checkpoints::{checkpoints, first_words};
use crate::state::reducer::{ChatItem, FileChange, InfoLevel};
use dioxus::prelude::*;
use mymux_core::types::RewindResult;
use mymux_core::{t, tv};
use std::rc::Rc;

/// Prompts listed at a time; older ones come a page at a time.
const PAGE: usize = 150;

/// Shared by a chat and its messages: whether the timeline is open, and the prompt it points at.
#[derive(Clone, Copy)]
pub struct TimelineCtx {
    pub open: Signal<bool>,
    pub focus: Signal<Option<String>>,
}

impl TimelineCtx {
    pub fn show(mut self, item_id: Option<String>) {
        self.focus.set(item_id);
        self.open.set(true);
    }
}

/// Time of day for today, else day, month and time.
pub fn checkpoint_time(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(d) = Local.timestamp_millis_opt(ms).single() else { return String::new() };
    if d.date_naive() == Local::now().date_naive() {
        d.format("%H:%M").to_string()
    } else {
        format_short_date(ms)
    }
}

fn rel_path(cwd: &str, p: &str) -> String {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_string();
    let (base, file) = (norm(cwd), norm(p));
    if file.to_lowercase().starts_with(&format!("{}/", base.to_lowercase())) {
        file[base.len() + 1..].to_string()
    } else {
        file
    }
}

/// What to rewind to: the prompt the files go back to the state before.
#[derive(Clone, PartialEq)]
pub struct RewindTarget {
    pub uuid: String,
    pub text: String,
    /// Changes Claude made from then on, for per-file line counts the CLI does not report.
    pub since: Vec<FileChange>,
}

enum Preview {
    Loading,
    Ready(RewindResult),
    Failed(String),
}

/// Asks the CLI what a rewind would change (dry run), shows it, then rewinds for real; optionally
/// the conversation then continues from before that prompt in a new panel.
#[component]
pub fn RewindDialog(session_id: String, pane_id: String, cwd: String, target: RewindTarget, on_close: EventHandler<()>) -> Element {
    let mut preview = use_signal(|| Preview::Loading);
    let mut fork = use_signal(|| false);
    let mut busy = use_signal(|| false);
    use_hook({
        let (sid, uuid) = (session_id.clone(), target.uuid.clone());
        move || {
            spawn(async move {
                let r = agent().rewind_files(&sid, &uuid, true).await;
                preview.set(match r {
                    Ok(r) if r.can_rewind => Preview::Ready(r),
                    Ok(r) => Preview::Failed(r.error.unwrap_or_else(|| t("za ovu poruku nema spremljenog stanja datoteka"))),
                    Err(e) => Preview::Failed(err_text(&e)),
                });
            });
        }
    });
    let apply = {
        let (sid, pane, target) = (session_id.clone(), pane_id.clone(), target.clone());
        move |_| {
            if busy() {
                return;
            }
            busy.set(true);
            let (sid, pane, target, fork) = (sid.clone(), pane.clone(), target.clone(), fork());
            // The CLI lists the files in the dry run only.
            let previewed = match &*preview.peek() {
                Preview::Ready(r) => r.files_changed.as_ref().map_or(0, |f| f.len()),
                _ => 0,
            };
            spawn(async move {
                let res: anyhow::Result<usize> = async {
                    let r = agent().rewind_files(&sid, &target.uuid, false).await?;
                    if !r.can_rewind {
                        anyhow::bail!(r.error.clone().unwrap_or_else(|| t("nepoznata greška")));
                    }
                    Ok(r.files_changed.as_ref().map_or(previewed, |f| f.len()))
                }
                .await;
                match res {
                    Ok(n) => {
                        let text = if fork {
                            tv("Datoteke su vraćene na stanje prije ove poruke ({n} datoteka). Razgovor se nastavlja u novom panelu.", &[("n", &n)])
                        } else {
                            tv("Datoteke su vraćene na stanje prije ove poruke ({n} datoteka). Razgovor nije promijenjen.", &[("n", &n)])
                        };
                        STORE.write().add_info(&sid, text, InfoLevel::Info);
                        if fork {
                            if let Err(e) = branch_before(&sid, &pane, Some(target.uuid.clone()), &target.text, false).await {
                                STORE.write().add_info(&sid, format!("{}: {}", t("Grananje nije uspjelo"), err_text(&e)), InfoLevel::Error);
                            }
                        }
                    }
                    Err(e) => STORE.write().add_info(&sid, format!("{}: {}", t("Vraćanje datoteka nije uspjelo"), err_text(&e)), InfoLevel::Error),
                }
                busy.set(false);
                on_close.call(());
            });
        }
    };

    let body = match &*preview.read() {
        Preview::Loading => rsx! {
            div { class: "p-6 text-center text-fg-faint",
                Spinner { class: "inline mr-2" }
                {t("Provjeravam što bi se vratilo…")}
            }
        },
        Preview::Failed(e) => rsx! {
            div { class: "p-4 space-y-3",
                p { class: "text-danger whitespace-pre-wrap", {format!("{}: {e}", t("Vraćanje datoteka nije moguće"))} }
                div { class: "flex justify-end",
                    button { class: "px-3 py-1.5 rounded-lg border border-border hover:bg-bg-elev2", onclick: move |_| on_close.call(()), {t("Zatvori")} }
                }
            }
        },
        Preview::Ready(r) => {
            let files = r.files_changed.clone().unwrap_or_default();
            let none = files.is_empty();
            let counts = |f: &str| {
                let key = rel_path(&cwd, f).to_lowercase();
                // As the rewind changes it: what Claude added goes away.
                target.since.iter().find(|c| rel_path(&cwd, &c.path).to_lowercase() == key).map(|c| (c.removed, c.added))
            };
            rsx! {
                div { class: "p-4 space-y-3",
                    p { class: "text-[13px]",
                        {t("Datoteke će se vratiti na stanje prije ove poruke")}
                        if let Some(ins) = r.insertions {
                            " ("
                            span { class: "text-ok", "+{ins}" }
                            " "
                            span { class: "text-danger", "−{r.deletions.unwrap_or(0)}" }
                            " "{t("redaka")}")"
                        }
                        "."
                    }
                    div { class: "text-[12px] text-fg-muted bg-bg border border-border rounded-lg px-3 py-2 truncate", title: "{target.text}",
                        Icon { svg: icons::MESSAGE_SQUARE, size: 12, class: "inline mr-1.5 text-accent" }
                        {first_words(&target.text, 90)}
                    }
                    if none {
                        p { class: "text-fg-muted text-[13px]", {t("Nema datoteka koje bi se promijenile.")} }
                    } else {
                        ul { class: "font-mono text-[12px] bg-bg border border-border rounded-lg p-2.5 max-h-56 overflow-auto space-y-0.5",
                            for f in files {
                                li { key: "{f}", class: "flex items-center gap-2",
                                    span { class: "break-all flex-1 min-w-0", {rel_path(&cwd, &f)} }
                                    if let Some((a, d)) = counts(&f) {
                                        span { class: "shrink-0 text-[11px]", title: t("Procjena iz Claudeovih izmjena od te poruke"),
                                            span { class: "text-ok", "+{a}" }
                                            " "
                                            span { class: "text-danger", "−{d}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    label { class: "flex items-center gap-2 text-[13px] cursor-pointer select-none",
                        input { r#type: "checkbox", class: "accent-accent", checked: fork(), onchange: move |e| fork.set(e.checked()) }
                        {t("i nastavi razgovor odavde u novom panelu (fork)")}
                    }
                    p { class: "text-[12px] text-fg-faint",
                        if fork() { {t("Ovaj razgovor ostaje kakav jest; kopija bez ove i kasnijih poruka otvara se desno.")} } else { {t("Razgovor ostaje kakav jest.")} }
                    }
                    div { class: "flex justify-end gap-2 pt-1",
                        button { class: "px-3 py-1.5 rounded-lg border border-border hover:bg-bg-elev2", onclick: move |_| on_close.call(()), {t("Odustani")} }
                        button {
                            class: "px-3 py-1.5 rounded-lg bg-accent text-black font-medium hover:brightness-110 disabled:opacity-40",
                            disabled: busy() || (none && !fork()),
                            onclick: apply,
                            if fork() { {t("Vrati i nastavi odavde")} } else { {t("Vrati datoteke")} }
                        }
                    }
                }
            }
        }
    };
    rsx! {
        Modal { title: t("Vrati na ovo stanje"), on_close, width: "max-w-lg", {body} }
    }
}

/// The checkpoints panel, over the top right of the conversation.
#[component]
pub fn Timeline(session_id: String, pane_id: String, cwd: String, items: Shared<Vec<Rc<ChatItem>>>, scroll_id: String, busy: bool, ended: bool) -> Element {
    let ctx = use_context::<TimelineCtx>();
    let mut open = ctx.open;
    let focus = ctx.focus;
    let mut target = use_signal(|| None::<RewindTarget>);
    let list = use_memo(use_reactive!(|items| checkpoints(&items)));
    let mut shown = use_signal(|| PAGE);
    let n = list.read().len();
    // Long conversations show their latest prompts, and the one it was opened for.
    let wanted = focus().and_then(|id| list.read().iter().position(|c| c.id == id)).map_or(0, |i| n - i);
    let count = shown().max(wanted.div_ceil(PAGE) * PAGE);
    let from = n.saturating_sub(count);
    let list_id = format!("timeline-{session_id}");
    // Open at the newest prompt, or at the one it was opened for.
    use_effect({
        let id = list_id.clone();
        move || match focus() {
            Some(cp) => js(format!("const el = document.querySelector('[data-cp=\"' + CSS.escape({}) + '\"]'); if (el) el.scrollIntoView({{ block: 'center' }})", js_str(&cp))),
            None => js(format!("const el = document.getElementById({}); if (el) el.scrollTop = el.scrollHeight", js_str(&id))),
        }
    });
    let cps: Vec<_> = list.read()[from..].to_vec();
    let why = if busy { format!(" ({})", t("pričekaj da Claude završi")) } else { String::new() };
    rsx! {
        div {
            class: "absolute right-2 top-2 z-20 w-80 flex flex-col rounded-xl border border-border-strong bg-bg-elev shadow-2xl fade-in text-[12.5px]",
            style: "max-height: calc(100% - 16px); max-width: 90%",
            div { class: "shrink-0 flex items-center gap-2 px-3 h-9 border-b border-border",
                Icon { svg: icons::HISTORY, size: 14, class: "text-accent" }
                span { class: "font-semibold flex-1", {tv("Točke vraćanja ({n})", &[("n", &n)])} }
                button {
                    class: "w-6 h-6 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2",
                    title: t("Zatvori"),
                    onclick: move |_| open.set(false),
                    Icon { svg: icons::X, size: 14 }
                }
            }
            if cps.is_empty() {
                div { class: "p-4 text-center text-fg-faint", {t("Još nema poruka.")} }
            }
            div { id: "{list_id}", class: "min-h-0 overflow-y-auto py-1",
                if from > 0 {
                    button {
                        class: "w-full px-3 py-1 text-left text-[11.5px] text-fg-faint hover:text-fg",
                        onclick: move |_| shown.set(count + PAGE),
                        {tv("Starije poruke ({n})", &[("n", &from)])}
                    }
                }
                for (i, cp) in cps.into_iter().enumerate() {
                    {
                        let i = i + from;
                        let last = i + 1 == n;
                        let focused = focus().as_deref() == Some(cp.id.as_str());
                        let (added, removed) = cp.since.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
                        let files = cp.since.len();
                        let file_list = cp.since.iter().map(|f| rel_path(&cwd, &f.path)).collect::<Vec<_>>().join("\n");
                        let can = cp.uuid.is_some() && !ended && !busy;
                        let rt = cp.uuid.clone().map(|uuid| RewindTarget { uuid, text: cp.text.clone(), since: cp.since.clone() });
                        let (sc, id) = (scroll_id.clone(), cp.id.clone());
                        let label = if cp.text.trim().is_empty() { t("(slika)") } else { first_words(&cp.text, 60) };
                        rsx! {
                            div {
                                key: "{cp.id}",
                                "data-cp": "{cp.id}",
                                class: if focused { "relative flex gap-2.5 pl-3 pr-2 py-1.5 bg-bg-elev2" } else { "relative flex gap-2.5 pl-3 pr-2 py-1.5 hover:bg-bg-elev2" },
                                // The rail with a dot per prompt.
                                div { class: "relative shrink-0 flex justify-center", style: "width: 12px",
                                    div { class: "absolute top-0 bottom-0 w-px bg-border", style: if i == 0 { "top: 10px" } else if last { "bottom: calc(100% - 10px)" } else { "" } }
                                    div { class: if files > 0 { "relative mt-1.5 w-2 h-2 rounded-full bg-accent" } else { "relative mt-1.5 w-2 h-2 rounded-full bg-fg-faint" } }
                                }
                                button {
                                    class: "flex-1 min-w-0 text-left",
                                    title: format!("{}\n\n{}", cp.text.trim(), t("Klik vodi na poruku")),
                                    onclick: move |_| js(format!("mymuxChat.jump({}, {})", js_str(&sc), js_str(&id))),
                                    div { class: "flex items-center gap-1.5 text-[11px] text-fg-faint",
                                        if let Some(ms) = cp.time { span { class: "tabular-nums", {checkpoint_time(ms)} } }
                                        if files > 0 {
                                            span { title: "{file_list}",
                                                {tv("{n} dat.", &[("n", &files)])}
                                                " "
                                                span { class: "text-ok", "+{added}" }
                                                " "
                                                span { class: "text-danger", "−{removed}" }
                                            }
                                        } else {
                                            span { {t("bez izmjena datoteka")} }
                                        }
                                    }
                                    div { class: "truncate text-fg", "{label}" }
                                }
                                if let Some(rt) = rt {
                                    button {
                                        class: "self-center w-6 h-6 shrink-0 rounded-md flex items-center justify-center text-fg-faint hover:text-accent disabled:opacity-30",
                                        disabled: !can,
                                        title: format!("{}{why}", t("Vrati na ovo stanje: datoteke kakve su bile prije ove poruke")),
                                        onclick: move |_| target.set(Some(rt.clone())),
                                        Icon { svg: icons::UNDO_2, size: 13 }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(rt) = target() {
            RewindDialog { session_id: session_id.clone(), pane_id: pane_id.clone(), cwd: cwd.clone(), target: rt, on_close: move |_| target.set(None) }
        }
    }
}
