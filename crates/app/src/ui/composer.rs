//! The message box: attachments, slash-command and @file completion, the queue, model / effort /
//! approval pickers and the context meter.

use super::bridge::use_bridge_handler;
use super::common::Icon;
use super::icons;
use crate::actions::{close_session, element_context, element_images, open_session, save_folder_defaults, tab_context};
use crate::runtime::{agent, browser, err_text, format_date, format_int, js, js_str, SETTINGS, STORE};
use crate::state::reducer::InfoLevel;
use crate::state::store::{effort_label, fallback_models, Place, PERMISSION_MODES};
use base64::Engine;
use dioxus::prelude::*;
use mymux_core::types::*;
use mymux_core::{t, tv};
use regex::Regex;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
/// Files without a path on disk (pasted from another app) are copied to a temp folder up to this size.
const MAX_TEMP_BYTES: u64 = 25 * 1024 * 1024;

/// Caret positions of the composers, by textarea id (reported by the bridge).
pub static CARETS: GlobalSignal<HashMap<String, usize>> = Signal::global(HashMap::new);

#[derive(Debug, Clone, PartialEq)]
pub enum Attachment {
    Image { id: String, url: String, media_type: String, data: String },
    File { id: String, name: String, path: String },
}

impl Attachment {
    fn id(&self) -> &str {
        match self {
            Self::Image { id, .. } | Self::File { id, .. } => id,
        }
    }
}

thread_local! {
    /// What was typed but not sent, kept while a conversation is out of view (tucked to the edge).
    static UNSENT: RefCell<HashMap<String, (String, Vec<Attachment>)>> = RefCell::new(HashMap::new());
    static COMMANDS: RefCell<HashMap<String, Vec<SlashCommandInfo>>> = RefCell::new(HashMap::new());
}

fn new_id() -> String {
    crate::state::reducer::nid()
}

fn image_type(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next()?;
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// A file on disk: small images go inline, anything else is handed to Claude by path.
fn attachment_for_path(path: &std::path::Path) -> Option<Attachment> {
    let meta = std::fs::metadata(path).ok()?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(mt) = image_type(&name).filter(|_| meta.len() <= MAX_IMAGE_BYTES) {
        let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(path).ok()?);
        return Some(Attachment::Image { id: new_id(), url: format!("data:{mt};base64,{data}"), media_type: mt.into(), data });
    }
    let p = path.to_string_lossy().into_owned();
    Some(Attachment::File { id: new_id(), name: if name.is_empty() { p.clone() } else { name }, path: p })
}

/// A pasted file (no path on disk): images inline, the rest saved to a temp file.
async fn attachment_for_paste(f: &Value) -> Option<Attachment> {
    let name = f["name"].as_str().unwrap_or("").to_string();
    let mime = f["type"].as_str().unwrap_or("");
    let size = f["size"].as_u64().unwrap_or(0);
    let url = f["data"].as_str()?.to_string();
    let data = url.split_once(',').map(|(_, d)| d.to_string())?;
    if ["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&mime) && size <= MAX_IMAGE_BYTES {
        return Some(Attachment::Image { id: new_id(), url, media_type: mime.into(), data });
    }
    if size > MAX_TEMP_BYTES {
        return None;
    }
    let file_name = if name.is_empty() { "prilog".to_string() } else { name.clone() };
    let path = mymux_store::files::save_temp_file(&file_name, &data).await.ok()?;
    let shown = if name.is_empty() { path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string() } else { name };
    Some(Attachment::File { id: new_id(), name: shown, path })
}

/// `@path` mention as the CLI reads it; paths with spaces need quotes.
fn mention(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    }
}

#[derive(Clone, PartialEq)]
struct Suggestion {
    key: String,
    label: String,
    detail: Option<String>,
    insert: String,
    tab: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum CompletionKind {
    Command,
    File,
}

/// Which completion the text before the caret asks for: a slash command or a file mention.
fn completion_at(text: &str, caret: usize) -> Option<(CompletionKind, String, usize)> {
    static CMD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/(\S*)$").unwrap());
    static FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:^|\s)@([^\s"]*)$"#).unwrap());
    // The caret comes from the page in UTF-16 units.
    let units: Vec<u16> = text.encode_utf16().collect();
    let before = String::from_utf16_lossy(&units[..caret.min(units.len())]);
    if let Some(c) = CMD.captures(&before) {
        return Some((CompletionKind::Command, c[1].to_string(), 0));
    }
    if let Some(c) = FILE.captures(&before) {
        let q = c[1].to_string();
        let start = before.encode_utf16().count() - q.encode_utf16().count() - 1;
        return Some((CompletionKind::File, q, start));
    }
    None
}

/// Replaces the UTF-16 range `start..end` of `text` with `insert`; returns the new text and caret.
fn splice(text: &str, start: usize, end: usize, insert: &str) -> (String, usize) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let (start, end) = (start.min(units.len()), end.min(units.len()).max(start.min(units.len())));
    let mut out = String::from_utf16_lossy(&units[..start]);
    out.push_str(insert);
    let pos = out.encode_utf16().count();
    out.push_str(&String::from_utf16_lossy(&units[end..]));
    (out, pos)
}

#[component]
fn ContextMeter(session_id: String) -> Element {
    let st = STORE.read();
    let Some(meta) = st.sessions.get(&session_id).map(|s| &s.meta) else { return rsx! {} };
    let limit = meta.rate_limit.clone();
    // Worth showing only once the plan's limit is in sight or already hit.
    let limit_pct = limit.as_ref().and_then(|l| l.utilization).map(|u| if u <= 1.0 { (u * 100.0).round() } else { u.round() } as i64);
    let limit_shown = limit.as_ref().is_some_and(|l| l.status != "allowed" || limit_pct.is_some_and(|p| p >= 50));
    if meta.context.is_none() && meta.cost_usd.is_none() && !limit_shown {
        return rsx! {};
    }
    let k = |n: u64| if n >= 1000 { format!("{}k", (n as f64 / 1000.0).round() as u64) } else { n.to_string() };
    rsx! {
        div { class: "flex items-center gap-2 text-[11px] text-fg-faint shrink-0 select-none",
            if let Some(ctx) = meta.context.clone() {
                {
                    let pct = ctx.percentage.min(100);
                    let tone = if pct >= 90 { "bg-danger" } else if pct >= 70 { "bg-warn" } else { "bg-accent" };
                    rsx! {
                        span {
                            class: "flex items-center gap-1.5",
                            title: tv("Kontekst: {used} od {max} tokena. /compact ga sažima.", &[("used", &format_int(ctx.tokens)), ("max", &format_int(ctx.max))]),
                            span { class: "w-14 h-1.5 rounded-full bg-bg-elev2 overflow-hidden",
                                span { class: "block h-full {tone}", style: "width: {pct}%" }
                            }
                            "{ctx.percentage}% · {k(ctx.tokens)}"
                        }
                    }
                }
            }
            if let Some(cost) = meta.cost_usd.filter(|c| *c > 0.0) {
                span { title: t("Procijenjeni trošak ove sesije"), {format!("${cost:.2}")} }
            }
            if let Some(l) = limit.filter(|_| limit_shown) {
                span {
                    class: if l.status == "rejected" { "text-danger" } else if l.status == "allowed_warning" { "text-warn" } else { "" },
                    title: format!(
                        "{}{}{}",
                        t("Limit pretplate"),
                        l.kind.as_ref().map(|k| format!(" ({k})")).unwrap_or_default(),
                        l.resets_at.map(|r| tv(", obnavlja se {when}", &[("when", &format_date(r * 1000))])).unwrap_or_default()
                    ),
                    if l.status == "rejected" {
                        {t("limit dosegnut")}
                    } else {
                        {tv("limit {pct}%", &[("pct", &limit_pct.map(|p| p.to_string()).unwrap_or_else(|| "?".into()))])}
                    }
                }
            }
        }
    }
}

#[component]
pub fn Composer(session_id: String, pane_id: String) -> Element {
    let sid = session_id.clone();
    let dom_id = format!("composer-{session_id}");
    let session = use_memo({
        let sid = sid.clone();
        move || STORE.read().sessions.get(&sid).map(|s| (s.meta.clone(), s.draft.clone(), s.elements.clone(), s.browser.clone(), s.browser_open))
    });
    let mut text = use_signal(|| UNSENT.with(|u| u.borrow().get(&session_id).map(|x| x.0.clone())).unwrap_or_default());
    let mut attachments = use_signal(|| UNSENT.with(|u| u.borrow().get(&session_id).map(|x| x.1.clone())).unwrap_or_default());
    let mut drag_over = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut commands = use_signal(Vec::<SlashCommandInfo>::new);
    let mut files = use_signal(Vec::<String>::new);
    let mut selected = use_signal(|| 0usize);
    let mut dismissed = use_signal(|| false);
    let mut menu_open = use_signal(|| false);
    let mut last_nonce = use_signal(|| 0u64);

    let caret = CARETS.read().get(&dom_id).copied().unwrap_or_else(|| text.read().encode_utf16().count());
    let Some((meta, draft, elements, browser_state, browser_open)) = session() else { return rsx! {} };
    let cwd = meta.cwd.clone();
    // The CLI process is up (an idle conversation's starts with the next prompt).
    let awake = !meta.ended && !meta.asleep;

    // Keep what was typed while the conversation is out of view.
    use_effect({
        let sid = sid.clone();
        move || {
            let entry = (text(), attachments());
            UNSENT.with(|u| u.borrow_mut().insert(sid.clone(), entry));
        }
    });

    // Focus on mount and when an element is referenced.
    let n_elements = elements.len();
    use_effect(use_reactive!(|(n_elements)| {
        let _ = n_elements;
        js(format!("mymuxUi.focus({})", js_str(&format!("composer-{}", session_id))));
    }));

    // Text put into the composer from outside (edit of an earlier message, Ask mymux).
    if let Some(d) = draft.clone().filter(|d| d.nonce != *last_nonce.peek()) {
        last_nonce.set(d.nonce);
        let cur = text.peek().clone();
        let next = if d.append && !cur.trim().is_empty() { format!("{}\n\n{}", cur.trim_end(), d.text) } else { d.text.clone() };
        let pos = next.encode_utf16().count();
        text.set(next);
        CARETS.write().insert(dom_id.clone(), pos);
        let id = dom_id.clone();
        spawn(async move {
            js(format!("setTimeout(() => mymuxUi.setCaret({}, {pos}), 0)", js_str(&id)));
        });
    }

    // Slash commands and models come from the session's CLI process, once it has started.
    use_effect({
        let sid = sid.clone();
        move || {
            if !awake {
                return;
            }
            let sid = sid.clone();
            spawn(async move {
                if let Some(c) = COMMANDS.with(|c| c.borrow().get(&sid).cloned()) {
                    commands.set(c);
                } else if let Ok(c) = agent().get_commands(&sid).await {
                    COMMANDS.with(|m| m.borrow_mut().insert(sid.clone(), c.clone()));
                    commands.set(c);
                }
                if STORE.peek().models.is_empty() {
                    if let Ok(m) = agent().get_models(&sid).await {
                        if !m.is_empty() {
                            STORE.write().models = m;
                        }
                    }
                }
            });
        }
    });

    let completion = if dismissed() { None } else { completion_at(&text.read(), caret) };
    let file_query = completion.as_ref().filter(|c| c.0 == CompletionKind::File).map(|c| c.1.clone());

    use_effect(use_reactive!(|(file_query, cwd)| {
        let Some(q) = file_query else {
            files.set(vec![]);
            return;
        };
        if cwd.is_empty() {
            return;
        }
        spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            if let Ok(r) = mymux_store::files::search_files(&cwd, &q).await {
                files.set(r);
            }
        });
    }));

    let completion_key = completion.as_ref().map(|c| (c.0 == CompletionKind::File, c.1.clone()));
    use_effect(use_reactive!(|(completion_key)| {
        let _ = completion_key;
        selected.set(0);
    }));

    let suggestions: Vec<Suggestion> = match &completion {
        None => vec![],
        Some((CompletionKind::File, q, _)) => {
            let q = q.to_lowercase();
            let tabs = browser_state.as_ref().map(|b| b.tabs.clone()).unwrap_or_default();
            let mut out: Vec<Suggestion> = tabs
                .iter()
                .enumerate()
                .filter_map(|(i, tb)| {
                    let name = format!("tab{}", i + 1);
                    let hit = q.is_empty() || name.starts_with(&q) || (q.chars().count() > 1 && format!("{} {}", tb.title, tb.url).to_lowercase().contains(&q));
                    (hit && !tb.url.is_empty() && !tb.url.starts_with("data:")).then(|| Suggestion {
                        key: format!("@{name}"),
                        label: format!("@{name}"),
                        detail: Some(if tb.title.is_empty() { tb.url.clone() } else { tb.title.clone() }),
                        insert: format!("@{name} "),
                        tab: true,
                    })
                })
                .collect();
            out.extend(files.read().iter().map(|f| Suggestion { key: f.clone(), label: f.clone(), detail: None, insert: format!("{} ", mention(f)), tab: false }));
            out
        }
        Some((CompletionKind::Command, q, _)) => {
            let q = q.to_lowercase();
            let mut list: Vec<SlashCommandInfo> = commands.read().iter().filter(|c| c.name.to_lowercase().contains(&q)).cloned().collect();
            list.sort_by_key(|c| !c.name.to_lowercase().starts_with(&q));
            list.into_iter()
                .take(40)
                .map(|c| Suggestion {
                    key: c.name.clone(),
                    label: if c.argument_hint.is_empty() { format!("/{}", c.name) } else { format!("/{} {}", c.name, c.argument_hint) },
                    detail: Some(c.description.clone()).filter(|d| !d.is_empty()),
                    insert: format!("/{} ", c.name),
                    tab: false,
                })
                .collect()
        }
    };
    let is_file_completion = completion.as_ref().is_some_and(|c| c.0 == CompletionKind::File);

    let add_info = |sid: &str, text: String| STORE.write().add_info(sid, text, InfoLevel::Error);

    // Pasted files (from the bridge).
    {
        let sid = sid.clone();
        use_bridge_handler(format!("paste:{dom_id}"), move |v: Value| {
            let sid = sid.clone();
            spawn(async move {
                let list = v["files"].as_array().cloned().unwrap_or_default();
                let mut ok = Vec::new();
                for f in &list {
                    if let Some(a) = attachment_for_paste(f).await {
                        ok.push(a);
                    }
                }
                if ok.len() < list.len() {
                    STORE.write().add_info(&sid, t("Neki prilozi nisu dodani. Zalijepljene datoteke bez putanje na disku mogu imati do 25 MB."), InfoLevel::Error);
                }
                let mut cur = attachments.write();
                cur.extend(ok);
                cur.truncate(20);
            });
        });
    }
    // A browser tab dropped on the box: put the mention where the caret is, with a space on either side.
    {
        let id = dom_id.clone();
        use_bridge_handler(format!("tab:{dom_id}"), move |v: Value| {
            let n = v["value"].as_str().unwrap_or("").to_string();
            let cur = text.peek().clone();
            let at = v["caret"].as_u64().map(|c| c as usize).unwrap_or_else(|| cur.encode_utf16().count());
            let units: Vec<u16> = cur.encode_utf16().collect();
            let before = String::from_utf16_lossy(&units[..at.min(units.len())]);
            let piece = format!("{}@tab{n} ", if !before.is_empty() && !before.ends_with(char::is_whitespace) { " " } else { "" });
            let (next, pos) = splice(&cur, at, at, &piece);
            text.set(next);
            CARETS.write().insert(id.clone(), pos);
            js(format!("setTimeout(() => mymuxUi.setCaret({}, {pos}), 0)", js_str(&id)));
        });
    }

    let send = {
        let sid = sid.clone();
        move || {
            let msg = text.peek().trim().to_string();
            let atts = attachments.peek().clone();
            let els = STORE.peek().sessions.get(&sid).map(|s| s.elements.clone()).unwrap_or_default();
            if msg.is_empty() && atts.is_empty() && els.is_empty() {
                return;
            }
            let mut imgs = element_images(&els);
            imgs.extend(atts.iter().filter_map(|a| match a {
                Attachment::Image { media_type, data, .. } => Some(ImageAttachment { media_type: media_type.clone(), data: data.clone() }),
                _ => None,
            }));
            let paths: Vec<String> = atts.iter().filter_map(|a| if let Attachment::File { path, .. } = a { Some(mention(path)) } else { None }).collect();
            let browser = STORE.peek().sessions.get(&sid).and_then(|s| s.browser.clone());
            let mut body: String = els.iter().map(element_context).collect();
            if paths.is_empty() {
                body.push_str(&msg);
            } else {
                body.push_str(&format!("{msg}{}Priložene datoteke: {}", if msg.is_empty() { "" } else { "\n\n" }, paths.join(" ")));
            }
            body.push_str(&tab_context(&msg, browser.as_ref().map(|b| b.tabs.as_slice()).unwrap_or(&[]), browser.as_ref().map(|b| b.active_tab.as_str())));
            text.set(String::new());
            attachments.set(vec![]);
            STORE.write().clear_elements(&sid);
            if let Err(e) = agent().send(&sid, &body, imgs, false) {
                add_info(&sid, format!("{}: {}", t("Poruka nije poslana"), err_text(&e)));
            }
            js(format!("mymuxUi.autosize({})", js_str(&format!("composer-{sid}"))));
        }
    };

    let pick = {
        let id = dom_id.clone();
        let completion = completion.clone();
        move |s: &Suggestion| {
            let Some((_, _, start)) = completion.clone() else { return };
            let cur = text.peek().clone();
            let (next, pos) = splice(&cur, start, caret, &s.insert);
            text.set(next);
            CARETS.write().insert(id.clone(), pos);
            js(format!("setTimeout(() => mymuxUi.setCaret({}, {pos}), 0)", js_str(&id)));
        }
    };

    if meta.ended {
        let m = meta.clone();
        let pane = pane_id.clone();
        return rsx! {
            div { class: "shrink-0 px-6 pb-5 pt-2",
                div { class: "max-w-3xl mx-auto rounded-2xl border border-border bg-bg-elev px-4 py-3 flex items-center gap-3 text-[13px] text-fg-muted",
                    span { class: "flex-1", {t("Sesija je završila. Možeš je nastaviti s cijelom poviješću.")} }
                    button {
                        class: "flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-accent text-black font-medium hover:brightness-110 disabled:opacity-50",
                        disabled: m.sdk_session_id.is_none() || busy(),
                        onclick: move |_| {
                            let (m, pane) = (m.clone(), pane.clone());
                            if busy() || m.sdk_session_id.is_none() {
                                return;
                            }
                            busy.set(true);
                            spawn(async move {
                                close_session(&m.id);
                                let opts = CreateSessionOptions {
                                    cwd: m.cwd.clone(),
                                    resume: m.sdk_session_id.clone(),
                                    permission_mode: Some(m.permission_mode.clone()),
                                    model: m.model.clone(),
                                    effort: m.effort,
                                    title: Some(m.title.clone()),
                                    ..Default::default()
                                };
                                if let Err(e) = open_session(Place::Pane(pane), opts, false).await {
                                    tracing::warn!("resume failed: {e:#}");
                                }
                                busy.set(false);
                            });
                        },
                        Icon { svg: icons::ROTATE_CCW, size: 14 }
                        " "
                        {t("Nastavi")}
                    }
                }
            }
        };
    }

    let running = meta.running;
    let can_send = !text.read().trim().is_empty() || !attachments.read().is_empty() || !elements.is_empty();
    let queued = meta.queued.clone();
    let models = STORE.read().models.clone();
    let model_options = if models.is_empty() { fallback_models() } else { models };
    // Sessions report the full model id, the list offers aliases; match either.
    let current = model_options
        .iter()
        .find(|m| Some(&m.value) == meta.model.as_ref())
        .or_else(|| model_options.iter().find(|m| m.resolved.is_some() && m.resolved == meta.model))
        .cloned();
    let efforts = current.as_ref().and_then(|c| c.efforts.clone()).unwrap_or_else(|| EffortLevel::ALL.to_vec());
    let select_class = "bg-transparent rounded-md px-1 py-0.5 text-[11.5px] text-fg-muted hover:text-fg hover:bg-bg-elev2 outline-none cursor-pointer max-w-[9.5rem] min-w-0 shrink truncate";
    let option_class = "bg-bg-elev text-fg";
    let menu_item = "w-full flex items-center gap-2.5 px-3 py-1.5 text-left text-[12.5px] text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-40 disabled:hover:bg-transparent";
    let prompts = SETTINGS.read().prompts.clone();
    let sel = selected().min(suggestions.len().saturating_sub(1));
    let typed_out = matches!(completion, Some((CompletionKind::Command, _, _))) && suggestions.get(sel).is_some_and(|s| s.insert.trim() == text.read().trim());

    let insert = {
        let id = dom_id.clone();
        move |value: String| {
            let pos = value.encode_utf16().count();
            text.set(value);
            CARETS.write().insert(id.clone(), pos);
            menu_open.set(false);
            js(format!("setTimeout(() => mymuxUi.setCaret({}, {pos}), 0)", js_str(&id)));
        }
    };
    let fail = |sid: String, what: String| move |e: anyhow::Error| STORE.write().add_info(&sid, format!("{what}: {}", err_text(&e)), InfoLevel::Error);

    let placeholder = if drag_over() {
        t("Ispusti datoteku ovdje…")
    } else if running {
        t("Poruka ide u red dok Claude radi…")
    } else {
        t("Napiši poruku, / za komande, @ za datoteke…")
    };
    let border = if drag_over() { "border-accent" } else { "border-border focus-within:border-border-strong" };

    let mut send_click = send.clone();
    let mut send_key = send.clone();
    let suggestions_key = suggestions.clone();
    let mut pick_key = pick.clone();
    let mut insert_s = insert.clone();

    rsx! {
        div { class: "shrink-0 px-6 pb-3 pt-2",
            div { class: "max-w-3xl mx-auto relative",
                if !queued.is_empty() {
                    div { class: "mb-2 space-y-1",
                        for m in queued {
                            div { key: "{m.id}", class: "flex items-center gap-2 pl-3 pr-1.5 py-1 rounded-lg border border-border bg-bg-elev text-[12.5px] text-fg-muted",
                                Icon { svg: icons::CLOCK, size: 13, class: "text-fg-faint" }
                                span { class: "flex-1 truncate", title: "{m.text}",
                                    {if m.text.is_empty() { t("Slika") } else { m.text.clone() }}
                                    {if m.images > 0 && !m.text.is_empty() { format!(" · {}", tv("{n} sl.", &[("n", &m.images)])) } else { String::new() }}
                                }
                                span { class: "text-[11px] text-fg-faint shrink-0", {t("čeka kraj odgovora")} }
                                button {
                                    class: "w-6 h-6 rounded-md flex items-center justify-center hover:text-accent hover:bg-bg-elev2",
                                    title: t("Pošalji odmah: Claude je vidi između dva koraka, bez čekanja kraja odgovora"),
                                    onclick: {
                                        let (sid, id) = (sid.clone(), m.id.clone());
                                        move |_| { let _ = agent().send_queued_now(&sid, &id).map_err(fail(sid.clone(), t("Poruka nije poslana"))); }
                                    },
                                    Icon { svg: icons::ZAP, size: 13 }
                                }
                                button {
                                    class: "w-6 h-6 rounded-md flex items-center justify-center hover:text-danger hover:bg-bg-elev2",
                                    title: t("Ukloni iz reda"),
                                    onclick: {
                                        let (sid, id) = (sid.clone(), m.id.clone());
                                        move |_| { let _ = agent().cancel_queued(&sid, &id).map_err(fail(sid.clone(), t("Poruka nije uklonjena"))); }
                                    },
                                    Icon { svg: icons::X, size: 13 }
                                }
                            }
                        }
                    }
                }

                if let Some(sug) = meta.suggestion.clone().filter(|_| !running && text.read().is_empty() && suggestions.is_empty()) {
                    button {
                        class: "mb-2 max-w-full flex items-center gap-2 px-3 py-1 rounded-full border border-border bg-bg-elev text-[12.5px] text-fg-muted hover:text-fg hover:border-border-strong",
                        title: t("Claudeov prijedlog sljedeće poruke: klik ga upisuje u polje"),
                        onclick: move |_| insert_s(sug.clone()),
                        Icon { svg: icons::SPARKLES, size: 12, class: "text-accent" }
                        " "
                        span { class: "truncate", "{sug}" }
                    }
                }

                if menu_open() {
                    div { class: "fixed inset-0 z-10", onmousedown: move |_| menu_open.set(false) }
                    div { class: "absolute bottom-full left-0 mb-2 z-20 w-80 max-h-96 overflow-y-auto rounded-xl border border-border-strong bg-bg-elev shadow-2xl py-1",
                        button {
                            class: menu_item,
                            disabled: !browser_open,
                            title: if browser_open { t("Slika onoga što browser panel trenutno prikazuje") } else { t("Otvori browser panel da bi ga mogao snimiti") },
                            onclick: {
                                let sid = sid.clone();
                                move |_| {
                                    menu_open.set(false);
                                    let sid = sid.clone();
                                    spawn(async move {
                                        match browser().capture(&sid).await {
                                            Ok(data) => {
                                                let mut a = attachments.write();
                                                a.push(Attachment::Image { id: new_id(), url: format!("data:image/png;base64,{data}"), media_type: "image/png".into(), data });
                                                a.truncate(20);
                                            }
                                            Err(e) => fail(sid.clone(), t("Screenshot nije snimljen"))(e),
                                        }
                                    });
                                }
                            },
                            Icon { svg: icons::CAMERA, size: 14 }
                            {t("Priloži screenshot browser panela")}
                        }
                        button {
                            class: menu_item,
                            title: t("Claude dobiva pristup još jednoj mapi (/add-dir)"),
                            onclick: {
                                let sid = sid.clone();
                                move |_| {
                                    menu_open.set(false);
                                    let sid = sid.clone();
                                    spawn(async move {
                                        if let Some(dir) = crate::platform::pick_folder().await {
                                            if let Err(e) = agent().send(&sid, &format!("/add-dir {dir}"), vec![], false) {
                                                fail(sid.clone(), t("Mapa nije dodana"))(e);
                                            }
                                        }
                                    });
                                }
                            },
                            Icon { svg: icons::FOLDER_PLUS, size: 14 }
                            {t("Dodaj radnu mapu…")}
                        }
                        button {
                            class: menu_item,
                            onclick: {
                                let (sid, off) = (sid.clone(), meta.thinking_off);
                                move |_| {
                                    menu_open.set(false);
                                    let sid = sid.clone();
                                    spawn(async move {
                                        if let Err(e) = agent().set_thinking(&sid, off).await {
                                            fail(sid.clone(), t("Razmišljanje nije promijenjeno"))(e);
                                        }
                                    });
                                }
                            },
                            Icon { svg: icons::BRAIN, size: 14 }
                            span { class: "flex-1", {t("Prošireno razmišljanje")} }
                            if !meta.thinking_off {
                                Icon { svg: icons::CHECK, size: 13, class: "text-ok" }
                            }
                        }
                        button {
                            class: menu_item,
                            title: t("Brži izlaz istog modela, uz veću cijenu; dostupno samo na nekim modelima i pretplatama"),
                            onclick: {
                                let (sid, fast) = (sid.clone(), meta.fast_mode);
                                move |_| {
                                    menu_open.set(false);
                                    let sid = sid.clone();
                                    spawn(async move {
                                        if let Err(e) = agent().set_fast_mode(&sid, !fast).await {
                                            fail(sid.clone(), t("Brzi način nije promijenjen"))(e);
                                        }
                                    });
                                }
                            },
                            Icon { svg: icons::GAUGE, size: 14 }
                            span { class: "flex-1", {t("Brzi način (fast mode)")} }
                            if meta.fast_mode {
                                Icon { svg: icons::CHECK, size: 13, class: "text-ok" }
                            }
                        }
                        button {
                            class: menu_item,
                            title: t("Novi razgovori u ovoj mapi kreću s ovim modelom, effortom, načinom odobravanja, razmišljanjem i brzim načinom (Postavke → Zadano po mapama)"),
                            onclick: {
                                let sid = sid.clone();
                                move |_| {
                                    menu_open.set(false);
                                    save_folder_defaults(&sid);
                                }
                            },
                            Icon { svg: icons::FOLDER, size: 14 }
                            {t("Spremi kao zadano za ovu mapu")}
                        }
                        div { class: "mt-1 pt-1 border-t border-border",
                            div { class: "px-3 py-1 text-[10.5px] uppercase tracking-wider text-fg-faint", {t("Predlošci")} }
                            if prompts.is_empty() {
                                div { class: "px-3 pb-1.5 text-[12px] text-fg-faint", {t("Dodaj ih u Postavke → Predlošci.")} }
                            }
                            for p in prompts {
                                button {
                                    key: "{p.id}",
                                    class: menu_item,
                                    title: "{p.text}",
                                    onclick: {
                                        let (mut insert, text) = (insert.clone(), p.text.clone());
                                        move |_| insert(text.clone())
                                    },
                                    Icon { svg: icons::BOOK_TEXT, size: 14 }
                                    span { class: "truncate", "{p.name}" }
                                }
                            }
                        }
                    }
                }

                if !suggestions.is_empty() {
                    div { class: "absolute bottom-full left-0 right-0 mb-2 z-10 max-h-72 overflow-y-auto rounded-xl border border-border-strong bg-bg-elev shadow-2xl py-1",
                        for (i, s) in suggestions.iter().cloned().enumerate() {
                            button {
                                key: "{s.key}",
                                id: "sug-{dom_id}-{i}",
                                class: if i == sel { "w-full text-left px-3 py-1.5 flex items-baseline gap-3 text-[12.5px] bg-bg-elev2 text-fg" } else { "w-full text-left px-3 py-1.5 flex items-baseline gap-3 text-[12.5px] text-fg-muted" },
                                onmousedown: {
                                    let s = s.clone();
                                    let mut pick = pick.clone();
                                    move |e: MouseEvent| {
                                        e.prevent_default();
                                        pick(&s);
                                    }
                                },
                                onmouseenter: move |_| selected.set(i),
                                span { class: "shrink-0 self-center text-fg-faint",
                                    if s.tab {
                                        Icon { svg: icons::GLOBE, size: 12 }
                                    } else if is_file_completion {
                                        Icon { svg: icons::FILE, size: 12 }
                                    } else {
                                        Icon { svg: icons::SLASH, size: 12 }
                                    }
                                }
                                span { class: "font-mono shrink-0 max-w-full truncate", "{s.label}" }
                                if let Some(d) = s.detail.clone() {
                                    span { class: "truncate text-fg-faint", "{d}" }
                                }
                            }
                        }
                    }
                }

                div {
                    class: "rounded-2xl border bg-bg-elev transition px-3 pt-2 pb-1.5 {border}",
                    "data-drop": "tab:tab:{dom_id}",
                    ondragover: move |e| {
                        e.prevent_default();
                        drag_over.set(true);
                    },
                    ondragleave: move |_| drag_over.set(false),
                    ondrop: {
                        let sid = sid.clone();
                        move |e: DragEvent| {
                            e.prevent_default();
                            drag_over.set(false);
                            let paths: Vec<std::path::PathBuf> = e.data_transfer().files().iter().map(|f| f.path()).collect();
                            let wanted = paths.len();
                            let ok: Vec<Attachment> = paths.iter().filter_map(|p| attachment_for_path(p)).collect();
                            if ok.len() < wanted {
                                STORE.write().add_info(&sid, t("Neki prilozi nisu dodani. Zalijepljene datoteke bez putanje na disku mogu imati do 25 MB."), InfoLevel::Error);
                            }
                            let mut a = attachments.write();
                            a.extend(ok);
                            a.truncate(20);
                        }
                    },
                    if !attachments.read().is_empty() || !elements.is_empty() {
                        div { class: "flex flex-wrap gap-2 pb-2",
                            for el in elements.iter().cloned() {
                                div { key: "{el.id}", class: "relative", title: "{el.selector}\n{el.url}",
                                    div { class: "h-16 max-w-64 pr-3 flex items-center gap-2 rounded-lg border border-accent/50 bg-bg text-[12px] overflow-hidden",
                                        if let Some(img) = el.image.clone() {
                                            img { src: "data:image/png;base64,{img}", alt: t("Element"), class: "h-full w-16 shrink-0 object-contain bg-white" }
                                        } else {
                                            Icon { svg: icons::CROSSHAIR, size: 18, class: "ml-3 text-accent" }
                                        }
                                        span { class: "min-w-0",
                                            span { class: "block truncate font-mono", "{el.tag}" }
                                            if !el.text.is_empty() {
                                                span { class: "block truncate text-fg-faint", "{el.text}" }
                                            }
                                        }
                                    }
                                    button {
                                        class: "absolute -top-1.5 -right-1.5 w-5 h-5 rounded-full bg-bg-elev2 border border-border-strong text-fg-muted hover:text-danger flex items-center justify-center",
                                        title: t("Ukloni element"),
                                        onclick: {
                                            let (sid, id) = (sid.clone(), el.id.clone());
                                            move |_| STORE.write().remove_element(&sid, &id)
                                        },
                                        Icon { svg: icons::X, size: 11 }
                                    }
                                }
                            }
                            for a in attachments.read().iter().cloned() {
                                div { key: "{a.id()}", class: "relative",
                                    match a.clone() {
                                        Attachment::Image { url, .. } => rsx! { img { src: "{url}", alt: t("Prilog"), class: "h-16 w-16 object-cover rounded-lg border border-border" } },
                                        Attachment::File { name, path, .. } => rsx! {
                                            div { title: "{path}", class: "h-16 max-w-52 px-3 flex items-center gap-2 rounded-lg border border-border bg-bg text-[12px]",
                                                Icon { svg: icons::FILE_TEXT, size: 18, class: "text-fg-muted" }
                                                span { class: "truncate", "{name}" }
                                            }
                                        },
                                    }
                                    button {
                                        class: "absolute -top-1.5 -right-1.5 w-5 h-5 rounded-full bg-bg-elev2 border border-border-strong text-fg-muted hover:text-danger flex items-center justify-center",
                                        title: t("Ukloni prilog"),
                                        onclick: {
                                            let id = a.id().to_string();
                                            move |_| attachments.write().retain(|x| x.id() != id)
                                        },
                                        Icon { svg: icons::X, size: 11 }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "flex items-end gap-2",
                        button {
                            class: "shrink-0 w-8 h-8 rounded-full text-fg-muted hover:text-fg hover:bg-bg-elev2 flex items-center justify-center",
                            title: t("Priloži datoteku ili sliku (može i povlačenjem ili Ctrl+V)"),
                            onclick: move |_| {
                                spawn(async move {
                                    let picked = crate::platform::pick_files().await;
                                    let ok: Vec<Attachment> = picked.iter().filter_map(|p| attachment_for_path(p)).collect();
                                    let mut a = attachments.write();
                                    a.extend(ok);
                                    a.truncate(20);
                                });
                            },
                            Icon { svg: icons::PAPERCLIP, size: 16 }
                        }
                        button {
                            class: if menu_open() { "shrink-0 w-8 h-8 -ml-1.5 rounded-full hover:bg-bg-elev2 flex items-center justify-center text-accent" } else { "shrink-0 w-8 h-8 -ml-1.5 rounded-full hover:bg-bg-elev2 flex items-center justify-center text-fg-muted hover:text-fg" },
                            title: t("Više: screenshot, radne mape, razmišljanje, predlošci"),
                            onclick: move |_| menu_open.toggle(),
                            Icon { svg: icons::MORE_HORIZONTAL, size: 16 }
                        }
                        textarea {
                            id: "{dom_id}",
                            "data-composer": "{dom_id}",
                            "data-autosize": "",
                            "data-suggest": if suggestions.is_empty() { "0" } else { "1" },
                            rows: "1",
                            value: "{text}",
                            placeholder,
                            class: "flex-1 resize-none bg-transparent outline-none text-[14.5px] leading-relaxed py-1.5 placeholder:text-fg-faint max-h-60",
                            oninput: move |e| {
                                text.set(e.value());
                                dismissed.set(false);
                            },
                            onkeydown: {
                                let sid = sid.clone();
                                move |e: KeyboardEvent| {
                                let key = e.key();
                                if !suggestions_key.is_empty() {
                                    let n = suggestions_key.len();
                                    if key == Key::ArrowDown || key == Key::ArrowUp {
                                        e.prevent_default();
                                        let cur = selected().min(n - 1);
                                        selected.set(if key == Key::ArrowDown { (cur + 1) % n } else { (cur + n - 1) % n });
                                        js(format!("mymuxUi.scrollIntoView({})", js_str(&format!("sug-composer-{}-{}", sid, selected()))));
                                        return;
                                    }
                                    let cur = suggestions_key[selected().min(n - 1)].clone();
                                    // Enter on a command that is already typed out in full sends it instead of completing again.
                                    if key == Key::Tab || (key == Key::Enter && !e.modifiers().shift() && !typed_out) {
                                        e.prevent_default();
                                        pick_key(&cur);
                                        return;
                                    }
                                    if key == Key::Escape {
                                        e.prevent_default();
                                        dismissed.set(true);
                                        return;
                                    }
                                }
                                if key == Key::Enter && !e.modifiers().shift() && !e.is_composing() {
                                    e.prevent_default();
                                    send_key();
                                }
                            }},
                        }
                        if running {
                            button {
                                class: "shrink-0 w-8 h-8 rounded-full bg-bg-elev2 border border-border text-fg hover:text-danger flex items-center justify-center",
                                title: t("Zaustavi"),
                                onclick: {
                                    let sid = sid.clone();
                                    move |_| {
                                        let sid = sid.clone();
                                        spawn(async move {
                                            let _ = agent().interrupt(&sid).await;
                                        });
                                    }
                                },
                                Icon { svg: icons::SQUARE, size: 13, fill: "currentColor" }
                            }
                        }
                        if !running || can_send {
                            button {
                                class: "shrink-0 w-8 h-8 rounded-full bg-accent text-black disabled:opacity-30 flex items-center justify-center hover:brightness-110 transition",
                                disabled: !can_send,
                                title: if running { t("Dodaj u red (Enter)") } else { t("Pošalji (Enter)") },
                                onclick: move |_| send_click(),
                                Icon { svg: icons::ARROW_UP, size: 16, stroke: 2.5 }
                            }
                        }
                    }
                    div { class: "flex items-center gap-1 pt-1.5 mt-1 border-t border-border/60 min-w-0 overflow-hidden",
                        select {
                            class: select_class,
                            title: format!("Model: {}", meta.model.clone().unwrap_or_else(|| t("zadani"))),
                            value: current.as_ref().map(|c| c.value.clone()).or(meta.model.clone()).unwrap_or_default(),
                            onchange: {
                                let sid = sid.clone();
                                move |e: FormEvent| {
                                    let sid = sid.clone();
                                    let v = Some(e.value()).filter(|v| !v.is_empty());
                                    spawn(async move {
                                        if let Err(e) = agent().set_model(&sid, v).await {
                                            fail(sid.clone(), t("Model nije promijenjen"))(e);
                                        }
                                    });
                                }
                            },
                            if !model_options.iter().any(|m| m.value == "default") {
                                option { class: option_class, value: "", {t("Zadani model")} }
                            }
                            for m in model_options.iter() {
                                option { key: "{m.value}", class: option_class, value: "{m.value}", title: m.description.clone().unwrap_or_default(), "{m.label}" }
                            }
                            if let Some(model) = meta.model.clone().filter(|_| current.is_none()) {
                                option { class: option_class, value: "{model}", "{model}" }
                            }
                        }
                        select {
                            class: select_class,
                            title: t("Effort: koliko Claude razmišlja prije odgovora"),
                            value: meta.effort.map(|e| e.as_str()).unwrap_or(""),
                            onchange: {
                                let sid = sid.clone();
                                move |e: FormEvent| {
                                    let sid = sid.clone();
                                    let v = EffortLevel::parse(&e.value());
                                    spawn(async move {
                                        if let Err(e) = agent().set_effort(&sid, v).await {
                                            fail(sid.clone(), t("Effort nije promijenjen"))(e);
                                        }
                                    });
                                }
                            },
                            option { class: option_class, value: "", {t("Effort: zadani")} }
                            for ef in efforts.iter().copied() {
                                option { key: "{ef.as_str()}", class: option_class, value: "{ef.as_str()}", "Effort: {t(effort_label(ef))}" }
                            }
                            if let Some(ef) = meta.effort.filter(|e| !efforts.contains(e)) {
                                option { class: option_class, value: "{ef.as_str()}", "Effort: {t(effort_label(ef))}" }
                            }
                        }
                        select {
                            class: select_class,
                            title: t("Način odobravanja alata"),
                            value: "{meta.permission_mode}",
                            onchange: {
                                let sid = sid.clone();
                                move |e: FormEvent| {
                                    let sid = sid.clone();
                                    let v = e.value();
                                    spawn(async move {
                                        if let Err(e) = agent().set_permission_mode(&sid, &v).await {
                                            fail(sid.clone(), t("Način odobravanja nije promijenjen"))(e);
                                        }
                                    });
                                }
                            },
                            for m in PERMISSION_MODES {
                                option { key: "{m.value}", class: option_class, value: m.value, title: t(m.hint), {t(m.label)} }
                            }
                            if !PERMISSION_MODES.iter().any(|m| m.value == meta.permission_mode) {
                                option { class: option_class, value: "{meta.permission_mode}", "{meta.permission_mode}" }
                            }
                        }
                        span { class: "flex-1" }
                        if meta.compacting {
                            span { class: "text-[11px] text-accent pulse shrink-0", {t("sažimam kontekst…")} }
                        }
                        ContextMeter { session_id: sid.clone() }
                    }
                }
            }
        }
    }
}
