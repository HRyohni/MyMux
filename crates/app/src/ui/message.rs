//! One chat item: a prompt (with edit, retry, branch and rewind), a reply, a result line or a note.

use super::common::{ClaudeLogo, CopyButton, Icon, Modal, Shared};
use super::icons;
use super::markdown::Markdown;
use super::tool_card::ToolCard;
use crate::actions::branch_before;
use crate::runtime::{agent, err_text, STORE};
use crate::state::reducer::{Block, ChatItem, InfoLevel};
use base64::Engine;
use dioxus::prelude::*;
use mymux_core::types::{ImageAttachment, RewindResult};
use mymux_core::{t, tv};

/// Where a top-level message lives; nested subagent messages have none and get no actions.
#[derive(Clone, PartialEq)]
pub struct MessageCtx {
    pub session_id: String,
    pub pane_id: String,
    pub busy: bool,
    pub ended: bool,
}

#[component]
fn Thinking(text: String) -> Element {
    let mut open = use_signal(|| false);
    if text.trim().is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "text-fg-faint text-[13px]",
            button { class: "flex items-center gap-1.5 hover:text-fg-muted", onclick: move |_| open.toggle(),
                Icon { svg: icons::BRAIN, size: 13 }
                {t("Razmišljanje")}
                Icon { svg: icons::CHEVRON_RIGHT, size: 12, class: if open() { "transition rotate-90" } else { "transition" } }
            }
            if open() {
                div { class: "mt-2 pl-5 whitespace-pre-wrap italic leading-relaxed border-l border-border ml-1.5", "{text}" }
            }
        }
    }
}

fn to_attachment(data_url: &str) -> Option<ImageAttachment> {
    let rest = data_url.strip_prefix("data:")?;
    let (media_type, data) = rest.split_once(";base64,")?;
    let _ = base64::engine::general_purpose::STANDARD.decode(data.as_bytes()).ok()?;
    Some(ImageAttachment { media_type: media_type.into(), data: data.into() })
}

type ActionFuture = std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>>>>;

/// Runs one action at a time; the session may have been replaced meanwhile, so errors go wherever it still is.
fn run_action(mut working: Signal<bool>, sid: String, what: String, fut: ActionFuture) {
    if working() {
        return;
    }
    working.set(true);
    spawn(async move {
        if let Err(e) = fut.await {
            if STORE.read().sessions.contains_key(&sid) {
                STORE.write().add_info(&sid, format!("{what}: {}", err_text(&e)), InfoLevel::Error);
            } else {
                tracing::error!("{what}: {e:#}");
            }
        }
        working.set(false);
    });
}

#[component]
fn UserActions(text: String, uuid: Option<String>, images: Vec<String>, ctx: MessageCtx) -> Element {
    let working = use_signal(|| false);
    let mut rewind = use_signal(|| None::<RewindResult>);
    let pane = ctx.pane_id.clone();
    let run = move |sid: String, what: String, fut: ActionFuture| run_action(working, sid, what, fut);
    let edit = {
        let (sid, pane, text, uuid) = (ctx.session_id.clone(), pane.clone(), text.clone(), uuid.clone());
        move |_| {
            let (sid, pane, text, uuid) = (sid.clone(), pane.clone(), text.clone(), uuid.clone());
            run(sid.clone(), t("Uređivanje nije uspjelo"), Box::pin(async move {
                let meta = branch_before(&sid, &pane, uuid, &text, true).await?;
                STORE.write().set_draft(&meta.id, &text);
                Ok(())
            }));
        }
    };
    let retry = {
        let (sid, pane, text, uuid, images) = (ctx.session_id.clone(), pane.clone(), text.clone(), uuid.clone(), images.clone());
        move |_| {
            let (sid, pane, text, uuid, images) = (sid.clone(), pane.clone(), text.clone(), uuid.clone(), images.clone());
            run(sid.clone(), t("Ponavljanje nije uspjelo"), Box::pin(async move {
                let meta = branch_before(&sid, &pane, uuid, &text, true).await?;
                let imgs = images.iter().filter_map(|i| to_attachment(i)).collect();
                agent().send(&meta.id, &text, imgs, false)
            }));
        }
    };
    let branch = {
        let (sid, pane, text, uuid) = (ctx.session_id.clone(), pane.clone(), text.clone(), uuid.clone());
        move |_| {
            let (sid, pane, text, uuid) = (sid.clone(), pane.clone(), text.clone(), uuid.clone());
            run(sid.clone(), t("Grananje nije uspjelo"), Box::pin(async move {
                let meta = branch_before(&sid, &pane, uuid, &text, false).await?;
                STORE.write().set_draft(&meta.id, &text);
                Ok(())
            }));
        }
    };
    let preview_rewind = {
        let (sid, uuid) = (ctx.session_id.clone(), uuid.clone().unwrap_or_default());
        move |_| {
            let (sid, uuid) = (sid.clone(), uuid.clone());
            run(sid.clone(), t("Vraćanje datoteka nije moguće"), Box::pin(async move {
                let r = agent().rewind_files(&sid, &uuid, true).await?;
                if !r.can_rewind {
                    anyhow::bail!(r.error.clone().unwrap_or_else(|| t("za ovu poruku nema spremljenog stanja datoteka")));
                }
                rewind.set(Some(r));
                Ok(())
            }));
        }
    };
    let apply_rewind = {
        let (sid, uuid) = (ctx.session_id.clone(), uuid.clone().unwrap_or_default());
        move |_| {
            rewind.set(None);
            let (sid, uuid) = (sid.clone(), uuid.clone());
            run(sid.clone(), t("Vraćanje datoteka nije uspjelo"), Box::pin(async move {
                let r = agent().rewind_files(&sid, &uuid, false).await?;
                if !r.can_rewind {
                    anyhow::bail!(r.error.clone().unwrap_or_else(|| t("nepoznata greška")));
                }
                let n = r.files_changed.as_ref().map_or(0, |f| f.len());
                STORE.write().add_info(&sid, tv("Datoteke su vraćene na stanje prije ove poruke ({n} datoteka). Razgovor nije promijenjen.", &[("n", &n)]), InfoLevel::Info);
                Ok(())
            }));
        }
    };

    let btn = "w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-fg hover:bg-bg-elev2 disabled:opacity-30 disabled:hover:bg-transparent";
    let blocked = ctx.busy || working();
    let why = if ctx.busy { format!(" ({})", t("pričekaj da Claude završi")) } else { String::new() };
    let rw = rewind.read().clone();

    rsx! {
        div { class: "flex items-center gap-0.5 opacity-0 group-hover/msg:opacity-100 focus-within:opacity-100 transition",
            CopyButton { text: text.clone(), title: t("Kopiraj poruku") }
            button { class: btn, disabled: blocked, onclick: edit, title: format!("{}{why}", t("Uredi i pošalji ponovno: razgovor se nastavlja od prije ove poruke")),
                Icon { svg: icons::PENCIL, size: 13 }
            }
            button { class: btn, disabled: blocked, onclick: retry, title: format!("{}{why}", t("Ponovi: pošalji istu poruku ponovno od ove točke")),
                Icon { svg: icons::ROTATE_CCW, size: 13 }
            }
            button { class: btn, disabled: blocked, onclick: branch, title: format!("{}{why}", t("Grananje: nastavi od prije ove poruke u novom panelu")),
                Icon { svg: icons::GIT_FORK, size: 13 }
            }
            if uuid.is_some() && !ctx.ended {
                button { class: btn, disabled: blocked, onclick: preview_rewind, title: format!("{}{why}", t("Vrati datoteke na stanje prije ove poruke")),
                    Icon { svg: icons::UNDO_2, size: 13 }
                }
            }
            if let Some(r) = rw {
                Modal { title: t("Vrati datoteke"), on_close: move |_| rewind.set(None), width: "max-w-lg",
                    div { class: "p-4 text-[13px] space-y-3",
                        p {
                            {t("Datoteke će se vratiti na stanje prije ove poruke")}
                            if let Some(ins) = r.insertions {
                                " ("
                                span { class: "text-ok", "+{ins}" }
                                " "
                                span { class: "text-danger", "−{r.deletions.unwrap_or(0)}" }
                                " "{t("redaka")}")"
                            }
                            ". "
                            {t("Razgovor ostaje kakav jest.")}
                        }
                        if let Some(files) = r.files_changed.clone().filter(|f| !f.is_empty()) {
                            ul { class: "font-mono text-[12px] bg-bg border border-border rounded-lg p-2.5 max-h-56 overflow-auto space-y-0.5",
                                for f in files {
                                    li { key: "{f}", class: "break-all", "{f}" }
                                }
                            }
                        } else {
                            p { class: "text-fg-muted", {t("Nema datoteka koje bi se promijenile.")} }
                        }
                        div { class: "flex justify-end gap-2 pt-1",
                            button { class: "px-3 py-1.5 rounded-lg border border-border hover:bg-bg-elev2", onclick: move |_| rewind.set(None), {t("Odustani")} }
                            button {
                                class: "px-3 py-1.5 rounded-lg bg-accent text-black font-medium hover:brightness-110 disabled:opacity-40",
                                disabled: r.files_changed.as_ref().is_none_or(|f| f.is_empty()),
                                onclick: apply_rewind,
                                {t("Vrati datoteke")}
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn Message(item: Shared<ChatItem>, ctx: Option<MessageCtx>, #[props(default)] nested: bool) -> Element {
    match &*item {
        ChatItem::User { id, uuid, text, images } => rsx! {
            div { "data-item": "{id}", class: "group/msg flex justify-end fade-in",
                div { class: "max-w-[80%] flex flex-col items-end gap-1.5",
                    if !images.is_empty() {
                        div { class: "flex flex-wrap justify-end gap-2",
                            for (i, src) in images.iter().enumerate() {
                                img { key: "{i}", src: "{src}", alt: t("Priložena slika"), class: "max-h-64 max-w-full rounded-xl border border-border" }
                            }
                        }
                    }
                    if !text.trim().is_empty() {
                        div {
                            class: if nested {
                                "bg-user rounded-2xl rounded-tr-md px-4 py-2.5 max-w-full whitespace-pre-wrap wrap-anywhere leading-relaxed text-[13px]"
                            } else {
                                "bg-user rounded-2xl rounded-tr-md px-4 py-2.5 max-w-full whitespace-pre-wrap wrap-anywhere leading-relaxed text-[14.5px]"
                            },
                            "{text}"
                        }
                    }
                    if let Some(ctx) = ctx.clone() {
                        UserActions { text: text.clone(), uuid: uuid.clone(), images: images.clone(), ctx }
                    }
                }
            }
        },
        ChatItem::Assistant { blocks, streaming, .. } => {
            let visible: Vec<&Block> = blocks
                .iter()
                .filter(|b| match b {
                    Block::Tool(_) => true,
                    Block::Text(t) | Block::Thinking(t) => !t.trim().is_empty(),
                })
                .collect();
            if visible.is_empty() && !streaming {
                return rsx! {};
            }
            let text = blocks.iter().filter_map(|b| if let Block::Text(t) = b { Some(t.as_str()) } else { None }).collect::<Vec<_>>().join("\n\n");
            let has_text = blocks.iter().any(|b| matches!(b, Block::Text(t) if !t.trim().is_empty()));
            let streaming = *streaming;
            let none_visible = visible.is_empty();
            rsx! {
                div { class: "group/msg flex gap-3 fade-in",
                    if !nested {
                        div { class: "shrink-0 w-7 h-7 flex items-center justify-center mt-0.5 select-none", ClaudeLogo {} }
                    }
                    div { class: "min-w-0 flex-1 space-y-3",
                        for (i, b) in visible.into_iter().enumerate() {
                            match b {
                                Block::Text(text) => rsx! { Markdown { key: "t{i}", text: text.clone() } },
                                Block::Thinking(text) => rsx! { Thinking { key: "k{i}", text: text.clone() } },
                                Block::Tool(tb) => rsx! { ToolCard { key: "{tb.id}", block: Shared(tb.clone()), streaming } },
                            }
                        }
                        if streaming && none_visible {
                            div { class: "flex items-center gap-1 h-6 pl-1",
                                span { class: "w-1.5 h-1.5 rounded-full bg-fg-muted pulse" }
                                span { class: "w-1.5 h-1.5 rounded-full bg-fg-muted pulse [animation-delay:.2s]" }
                                span { class: "w-1.5 h-1.5 rounded-full bg-fg-muted pulse [animation-delay:.4s]" }
                            }
                        }
                        if has_text && !streaming && !nested {
                            div { class: "opacity-0 group-hover/msg:opacity-100 transition -mt-1", CopyButton { text, title: t("Kopiraj odgovor") } }
                        }
                    }
                }
            }
        }
        ChatItem::Result { cost_usd, total_cost_usd, duration_ms, turns, is_error, text, .. } => {
            let secs = format!("{:.1}", duration_ms / 1000.0);
            let cost = if total_cost_usd - cost_usd > 0.00005 {
                format!("${cost_usd:.4} · {} ${total_cost_usd:.4}", t("ukupno"))
            } else {
                format!("${total_cost_usd:.4}")
            };
            let pad = if nested { "" } else { "pl-10" };
            let tone = if *is_error { "text-danger" } else { "text-fg-faint" };
            rsx! {
                div { class: "{pad} text-[11.5px] {tone} fade-in",
                    if *is_error {
                        span { class: "flex items-start gap-1.5",
                            Icon { svg: icons::ALERT_CIRCLE, size: 13, class: "mt-0.5" }
                            " "
                            {tv("Greška: {error}", &[("error", &text.clone().unwrap_or_default())])}
                        }
                    } else {
                        span { "{secs}s · {turns} " {if *turns == 1 { t("korak") } else { t("koraka") }} " · {cost}" }
                    }
                }
            }
        }
        ChatItem::Info { text, level, markdown, .. } => rsx! { InfoView { text: text.clone(), error: *level == InfoLevel::Error, markdown: *markdown } },
    }
}

#[component]
fn InfoView(text: String, error: bool, markdown: bool) -> Element {
    let mut open = use_signal(|| false);
    // Multi-line notices (hook stack traces and the like) show their first line until opened.
    let nl = if markdown { None } else { text.find('\n') };
    let box_class = if error { "border-danger/40 bg-danger/10 text-danger" } else { "border-border bg-bg-elev text-fg-muted" };
    rsx! {
        div { class: "flex items-start gap-2 text-[13px] px-3 py-2 rounded-lg border fade-in {box_class}",
            Icon { svg: if error { icons::ALERT_CIRCLE } else { icons::INFO }, size: 15, class: "mt-0.5" }
            if markdown {
                div { class: "min-w-0 flex-1 [&_.md]:text-[13px]", Markdown { text: text.clone() } }
            } else if let Some(nl) = nl {
                div { class: "min-w-0 flex-1",
                    button {
                        class: "flex items-center gap-1.5 w-full text-left",
                        title: if open() { t("Sakrij detalje") } else { t("Prikaži detalje") },
                        onclick: move |_| open.toggle(),
                        span { class: "truncate min-w-0", {text[..nl].to_string()} }
                        Icon { svg: icons::CHEVRON_RIGHT, size: 12, class: if open() { "transition rotate-90" } else { "transition" } }
                    }
                    if open() {
                        pre { class: "mt-1.5 font-mono text-[11.5px] whitespace-pre-wrap break-words max-h-56 overflow-auto opacity-90", {text[nl + 1..].to_string()} }
                    }
                }
            } else {
                span { class: "whitespace-pre-wrap break-words min-w-0", "{text}" }
            }
        }
    }
}
