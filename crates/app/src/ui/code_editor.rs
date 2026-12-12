//! One file open in the browser panel's code editor (CodeMirror, assets/codemirror.js). The editor
//! state lives in the page, keyed by session and path, so undo and scroll survive while another tab
//! is shown; saving, conflict checks and reloads happen here.

use super::common::Icon;
use super::icons;
use super::selection_bubble::{Quote, SelectionBubble};
use crate::runtime::{err_text, js, js_str, js_value, STORE};
use dioxus::prelude::*;
use mymux_core::{t, tv};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

const BUNDLE: &str = include_str!("../../assets/codemirror.js");

/// What a later save is checked against, and whether the file used CRLF line ends.
#[derive(Clone, Copy)]
struct DocMeta {
    mtime: i64,
    crlf: bool,
}

thread_local! {
    static DOCS: RefCell<HashMap<String, DocMeta>> = RefCell::new(HashMap::new());
    static LOADED: Cell<bool> = const { Cell::new(false) };
}

fn doc_key(session_id: &str, path: &str) -> String {
    format!("{session_id}\u{0}{path}")
}

/// Drops the editor state of a closed file.
pub fn forget_doc(session_id: &str, path: &str) {
    let key = doc_key(session_id, path);
    DOCS.with(|d| d.borrow_mut().remove(&key));
    js(format!("window.mymuxCM && mymuxCM.forget({})", js_str(&key)));
}

/// Drops the editor state of every file of a closed conversation.
pub fn forget_session(session_id: &str) {
    let prefix = format!("{session_id}\u{0}");
    let keys: Vec<String> = DOCS.with(|d| d.borrow().keys().filter(|k| k.starts_with(&prefix)).cloned().collect());
    for k in keys {
        DOCS.with(|d| d.borrow_mut().remove(&k));
        js(format!("window.mymuxCM && mymuxCM.forget({})", js_str(&k)));
    }
}

fn ensure_bundle() {
    if !LOADED.with(|l| l.replace(true)) {
        js(BUNDLE);
    }
}

#[component]
pub fn CodeEditor(session_id: String, cwd: String, path: String, visible: bool, on_preview: EventHandler<()>) -> Element {
    let key = doc_key(&session_id, &path);
    let host_id = format!("cm-{:x}", {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut h);
        h.finish()
    });
    let mut error = use_signal(String::new);
    let mut conflict = use_signal(|| false);
    let mut dirty = use_signal(|| false);

    let set_dirty = {
        let (sid, path) = (session_id.clone(), path.clone());
        move |now: bool| {
            dirty.set(now);
            STORE.write().set_code_dirty(&sid, &path, now);
        }
    };

    let save = {
        let (key, path) = (key.clone(), path.clone());
        move |force: bool| {
            let (key, path) = (key.clone(), path.clone());
            spawn(async move {
                let Some(text) = js_value(format!("return mymuxCM.text({})", js_str(&key))).await.and_then(|v| v.as_str().map(str::to_string)) else { return };
                let Some(meta) = DOCS.with(|d| d.borrow().get(&key).copied()) else { return };
                let content = if meta.crlf { text.replace('\n', "\r\n") } else { text };
                match mymux_store::files::write_text_file(&path, &content, if force { None } else { Some(meta.mtime) }).await {
                    Ok(mtime) => {
                        DOCS.with(|d| d.borrow_mut().insert(key.clone(), DocMeta { mtime, ..meta }));
                        conflict.set(false);
                        error.set(String::new());
                        js(format!("mymuxCM.markSaved({})", js_str(&key)));
                    }
                    Err(e) if err_text(&e).contains("CONFLICT") => conflict.set(true),
                    Err(e) => error.set(tv("Nije spremljeno: {error}", &[("error", &err_text(&e))])),
                }
            });
        }
    };

    let reload = {
        let (key, cwd, path) = (key.clone(), cwd.clone(), path.clone());
        move || {
            let (key, cwd, path) = (key.clone(), cwd.clone(), path.clone());
            spawn(async move {
                let Ok(file) = mymux_store::files::read_text_file(&cwd, &path).await else { return };
                DOCS.with(|d| d.borrow_mut().insert(key.clone(), DocMeta { mtime: file.mtime, crlf: file.content.contains("\r\n") }));
                let content = file.content.replace("\r\n", "\n");
                js(format!("mymuxCM.setText({}, {})", js_str(&key), js_str(&content)));
                conflict.set(false);
            });
        }
    };

    // Mount the editor; its messages (dirty state, Ctrl+S) come back over the eval channel.
    use_future({
        let (key, host_id, cwd, path, save) = (key.clone(), host_id.clone(), cwd.clone(), path.clone(), save.clone());
        let set_dirty = set_dirty.clone();
        move || {
            let (key, host_id, cwd, path, save) = (key.clone(), host_id.clone(), cwd.clone(), path.clone(), save.clone());
            let mut set_dirty = set_dirty.clone();
            async move {
                ensure_bundle();
                let fresh = DOCS.with(|d| !d.borrow().contains_key(&key));
                let mut content = String::new();
                if fresh {
                    match mymux_store::files::read_text_file(&cwd, &path).await {
                        Ok(f) => {
                            DOCS.with(|d| d.borrow_mut().insert(key.clone(), DocMeta { mtime: f.mtime, crlf: f.content.contains("\r\n") }));
                            content = f.content.replace("\r\n", "\n");
                        }
                        Err(e) => return error.set(err_text(&e)),
                    }
                }
                let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string();
                let mut ev = document::eval(&format!(
                    "await mymuxCM.mount({}, {}, {}, {}, (m) => dioxus.send(m)); await new Promise(() => {{}})",
                    js_str(&key),
                    js_str(&host_id),
                    js_str(&content),
                    js_str(&name)
                ));
                while let Ok(m) = ev.recv::<serde_json::Value>().await {
                    match m["t"].as_str() {
                        Some("dirty") => set_dirty(m["dirty"].as_bool().unwrap_or(false)),
                        Some("save") => save(false),
                        _ => {}
                    }
                }
            }
        }
    });
    use_drop({
        let key = key.clone();
        move || js(format!("window.mymuxCM && mymuxCM.unmount({})", js_str(&key)))
    });

    let focus_key = key.clone();
    use_effect(use_reactive!(|(visible, focus_key)| {
        if visible {
            js(format!("setTimeout(() => window.mymuxCM && mymuxCM.focus({}), 0)", js_str(&focus_key)));
        }
    }));

    // Claude edits files too: follow the disk while nothing is unsaved, otherwise ask.
    use_future({
        let (key, path, reload, sid) = (key.clone(), path.clone(), reload.clone(), session_id.clone());
        move || {
            let (key, path, reload, sid) = (key.clone(), path.clone(), reload.clone(), sid.clone());
            async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let shown = STORE.peek().sessions.get(&sid).is_some_and(|s| s.code.active.as_deref() == Some(path.as_str()));
                    if !shown {
                        continue;
                    }
                    let Some(meta) = DOCS.with(|d| d.borrow().get(&key).copied()) else { continue };
                    let Some(mtime) = mymux_store::files::file_mtime(&path).await else { continue };
                    if mtime == meta.mtime {
                        continue;
                    }
                    if *dirty.peek() {
                        conflict.set(true);
                    } else {
                        reload();
                    }
                }
            }
        }
    });

    let btn = "h-6 px-2 shrink-0 rounded-md flex items-center gap-1.5 text-[11.5px] text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-40 disabled:hover:bg-transparent";
    let (save1, save2, reload1) = (save.clone(), save, reload);
    rsx! {
        div { class: if visible { "absolute inset-0 z-10 flex flex-col bg-bg-code" } else { "absolute inset-0 z-10 hidden flex-col bg-bg-code" },
            div { class: "h-8 shrink-0 flex items-center gap-1 pl-3 pr-1 border-b border-border bg-bg-elev text-[11.5px] text-fg-faint min-w-0",
                span { class: "flex-1 truncate font-mono", title: "{path}", "{path}" }
                button { class: btn, title: t("Prikaži datoteku u browseru (Markdown, HTML, tablice…)"), onclick: move |_| on_preview.call(()),
                    Icon { svg: icons::EXTERNAL_LINK, size: 12 }
                    " " {t("Prikaz")}
                }
                button { class: btn, disabled: !dirty(), title: t("Spremi (Ctrl+S)"), onclick: move |_| save1(false),
                    Icon { svg: icons::SAVE, size: 12 }
                    " " {t("Spremi")}
                }
            }
            if conflict() {
                div { class: "shrink-0 flex items-center gap-2 pl-3 pr-1 h-8 border-b border-border bg-accent-soft/40 text-[12px]",
                    span { class: "flex-1 truncate", {t("Datoteka je promijenjena na disku.")} }
                    button { class: btn, onclick: move |_| reload1(),
                        Icon { svg: icons::REFRESH_CW, size: 12 }
                        " " {t("Učitaj s diska")}
                    }
                    button { class: btn, onclick: move |_| save2(true),
                        Icon { svg: icons::SAVE, size: 12 }
                        " " {t("Prepiši mojom verzijom")}
                    }
                }
            }
            if !error.read().is_empty() {
                div { class: "shrink-0 px-3 py-1.5 border-b border-border text-[12px] text-danger", "{error}" }
            }
            div { id: "{host_id}", "data-selbubble": "code:{key}", "data-cm": "{key}", class: "flex-1 min-h-0 overflow-hidden" }
            if visible {
                SelectionBubble { session_id: session_id.clone(), container_key: "code:{key}", quote_as: Quote::Code(path.clone()) }
            }
        }
    }
}
