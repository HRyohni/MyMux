//! The integrated terminal: tabs of real shells (src/terminal.rs) per conversation, drawn with
//! xterm.js (assets/xterm.js), under the chat or as a tab of the side panel. A terminal lives as
//! long as its tab, not its panel: hiding the panel keeps the shell and its scrollback.

use super::common::{copy_text, Icon};
use super::icons;
use crate::runtime::{js, js_str, js_value, STORE};
use crate::storage;
use crate::terminal::{self, TermEvent};
use dioxus::core::{spawn_forever, Task};
use dioxus::prelude::*;
use futures_util::StreamExt;
use mymux_core::{t, tv};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

const BUNDLE: &str = include_str!("../../assets/xterm.js");
const SETTINGS_KEY: &str = "mymux.terminal";

/// Terminal settings (`mymux.terminal`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TermSettings {
    /// Shell command line; empty: PowerShell 7 if installed, else Windows PowerShell.
    pub shell: String,
    pub font_size: u32,
    /// Lines "Pošalji izlaz u chat" takes when nothing is selected.
    pub send_lines: u32,
    /// New terminals open under the chat (else as a tab next to the browser).
    pub bottom: bool,
}

impl Default for TermSettings {
    fn default() -> Self {
        Self { shell: String::new(), font_size: 13, send_lines: 40, bottom: true }
    }
}

pub static TERM_SETTINGS: GlobalSignal<TermSettings> =
    Signal::global(|| storage::get(SETTINGS_KEY).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());

pub fn save_settings(s: TermSettings) {
    storage::set_json(SETTINGS_KEY, &s);
    *TERM_SETTINGS.write() = s;
}

/// Where a conversation's terminals are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dock {
    #[default]
    Bottom,
    Side,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TermTab {
    pub id: String,
    pub title: String,
    pub exited: Option<u32>,
}

/// One conversation's terminals.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionTerms {
    pub tabs: Vec<TermTab>,
    pub active: Option<String>,
    pub dock: Dock,
    /// The panel under the chat is shown (Dock::Bottom).
    pub bottom_open: bool,
}

/// Session id -> its terminals.
pub static TERMS: GlobalSignal<HashMap<String, SessionTerms>> = Signal::global(HashMap::new);

thread_local! {
    static LOADED: Cell<bool> = const { Cell::new(false) };
    /// Terminal id -> the tasks that serve it (its page messages and its output).
    static TASKS: RefCell<HashMap<String, Vec<Task>>> = RefCell::new(HashMap::new());
}

fn ensure_bundle() {
    if !LOADED.with(|l| l.replace(true)) {
        js(BUNDLE);
    }
}

/// The shell command line used for new terminals.
pub fn shell_command() -> String {
    let s = TERM_SETTINGS.peek().shell.trim().to_string();
    if s.is_empty() {
        terminal::default_shell()
    } else {
        s
    }
}

fn shell_title(cmd: &str) -> String {
    let prog = terminal::split_command(cmd).into_iter().next().unwrap_or_default();
    let name = prog.rsplit(['\\', '/']).next().unwrap_or(&prog).to_string();
    name.strip_suffix(".exe").map(str::to_string).unwrap_or(name)
}

fn update(session_id: &str, f: impl FnOnce(&mut SessionTerms)) {
    let mut all = TERMS.write();
    f(all.entry(session_id.to_string()).or_default());
}

/// Opens a new terminal tab in the conversation's folder and shows it.
pub fn new_terminal(session_id: &str, cwd: &str) {
    ensure_bundle();
    let id = format!("t{}", crate::state::reducer::nid());
    let cmd = shell_command();
    let n = TERMS.peek().get(session_id).map(|s| s.tabs.len()).unwrap_or(0) + 1;
    let title = if n > 1 { format!("{} {n}", shell_title(&cmd)) } else { shell_title(&cmd) };
    update(session_id, |s| {
        if s.tabs.is_empty() {
            s.dock = if TERM_SETTINGS.peek().bottom { Dock::Bottom } else { Dock::Side };
        }
        s.tabs.push(TermTab { id: id.clone(), title, exited: None });
        s.active = Some(id.clone());
        s.bottom_open = true;
    });
    if TERMS.peek().get(session_id).is_some_and(|s| s.dock == Dock::Side) {
        super::side_panel::show_side(session_id, super::side_panel::SideTab::Terminal);
    }

    let (tx, mut rx) = futures_channel::mpsc::unbounded::<TermEvent>();
    let font = TERM_SETTINGS.peek().font_size;
    // Page side: keys, size changes, copy and paste. The shell starts once the page knows its size.
    let page = {
        let (id, sid, cwd) = (id.clone(), session_id.to_string(), cwd.to_string());
        spawn_forever(async move {
            let mut ev = document::eval(&format!("mymuxTerm.create({}, {font}, (m) => dioxus.send(m)); await new Promise(() => {{}})", js_str(&id)));
            let mut started = false;
            while let Ok(m) = ev.recv::<serde_json::Value>().await {
                match m["t"].as_str().unwrap_or("") {
                    "input" => terminal::write(&id, m["data"].as_str().unwrap_or("").as_bytes()),
                    "resize" => {
                        let (cols, rows) = (m["cols"].as_u64().unwrap_or(80) as u16, m["rows"].as_u64().unwrap_or(24) as u16);
                        if started {
                            terminal::resize(&id, cols, rows);
                            continue;
                        }
                        started = true;
                        let tx = tx.clone();
                        if let Err(e) = terminal::spawn(&id, &cmd, &cwd, cols, rows, move |e| {
                            let _ = tx.unbounded_send(e);
                        }) {
                            let text = format!("\x1b[31m{}\x1b[0m\r\n", tv("Shell se nije pokrenuo ({cmd}): {error}", &[("cmd", &cmd), ("error", &format!("{e:#}"))]));
                            write_text(&id, &text);
                            set_exited(&sid, &id, 1);
                        }
                    }
                    "copy" => {
                        copy_text(m["text"].as_str().unwrap_or(""));
                    }
                    "paste" => {
                        if let Some(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok().filter(|t| !t.is_empty()) {
                            js(format!("mymuxTerm.paste({}, {})", js_str(&id), js_str(&text)));
                        }
                    }
                    "title" => {
                        // Shells name the window after their own .exe; the program name says the same, shorter.
                        let raw = m["title"].as_str().unwrap_or("").trim();
                        let raw = if raw.to_lowercase().ends_with(".exe") { shell_title(&format!("\"{raw}\"")) } else { raw.to_string() };
                        let title: String = raw.chars().take(40).collect();
                        if !title.trim().is_empty() {
                            update(&sid, |s| {
                                if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) {
                                    tab.title = title;
                                }
                            });
                        }
                    }
                    _ => {}
                }
            }
        })
    };
    // Shell side: output in batches, so a flood of text is not one page call per read.
    let out = {
        let (id, sid) = (id.clone(), session_id.to_string());
        spawn_forever(async move {
            while let Some(ev) = rx.next().await {
                let mut chunk = Vec::new();
                let mut exit = None;
                let mut next = Some(ev);
                while let Some(ev) = next.take() {
                    match ev {
                        TermEvent::Output(b) => chunk.extend(b),
                        TermEvent::Exit(code) => exit = Some(code),
                    }
                    if chunk.len() < 512 * 1024 {
                        next = rx.try_recv().ok();
                    }
                }
                if !chunk.is_empty() {
                    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &chunk);
                    js(format!("mymuxTerm.write({}, {})", js_str(&id), js_str(&b64)));
                }
                if let Some(code) = exit {
                    write_text(&id, &format!("\r\n\x1b[2m[{}]\x1b[0m\r\n", tv("proces je završio, kod {code}", &[("code", &code)])));
                    set_exited(&sid, &id, code);
                }
            }
        })
    };
    TASKS.with(|t| t.borrow_mut().insert(id, vec![page, out]));
}

fn write_text(id: &str, text: &str) {
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, text.as_bytes());
    js(format!("mymuxTerm.write({}, {})", js_str(id), js_str(&b64)));
}

fn set_exited(session_id: &str, id: &str, code: u32) {
    update(session_id, |s| {
        if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) {
            tab.exited = Some(code);
        }
    });
}

/// Closes a terminal tab: ends its shell (and what the shell started) and forgets its screen.
pub fn close_terminal(session_id: &str, id: &str) {
    terminal::kill(id);
    if let Some(tasks) = TASKS.with(|t| t.borrow_mut().remove(id)) {
        for task in tasks {
            task.cancel();
        }
    }
    js(format!("window.mymuxTerm && mymuxTerm.dispose({})", js_str(id)));
    update(session_id, |s| {
        let at = s.tabs.iter().position(|t| t.id == id);
        s.tabs.retain(|t| t.id != id);
        if s.active.as_deref() == Some(id) {
            s.active = at.and_then(|i| s.tabs.get(i.min(s.tabs.len().saturating_sub(1)))).map(|t| t.id.clone());
        }
        if s.tabs.is_empty() {
            s.bottom_open = false;
        }
    });
    let empty = TERMS.peek().get(session_id).is_some_and(|s| s.tabs.is_empty());
    if empty && super::side_panel::side_tab(session_id) == super::side_panel::SideTab::Terminal {
        super::side_panel::show_side(session_id, super::side_panel::SideTab::Browser);
    }
}

/// Ends every terminal of a closed conversation.
pub fn close_session_terms(session_id: &str) {
    let ids: Vec<String> = TERMS.peek().get(session_id).map(|s| s.tabs.iter().map(|t| t.id.clone()).collect()).unwrap_or_default();
    for id in ids {
        close_terminal(session_id, &id);
    }
    TERMS.write().remove(session_id);
}

/// The terminal button of the chat header: opens a terminal if there is none, else shows or hides it.
pub fn toggle_terminal(session_id: &str, cwd: &str) {
    let state = TERMS.peek().get(session_id).cloned().unwrap_or_default();
    if state.tabs.is_empty() {
        new_terminal(session_id, cwd);
        return;
    }
    match state.dock {
        Dock::Bottom => update(session_id, |s| s.bottom_open = !s.bottom_open),
        Dock::Side => {
            let shown = STORE.peek().sessions.get(session_id).is_some_and(|s| s.browser_open) && super::side_panel::side_tab(session_id) == super::side_panel::SideTab::Terminal;
            if shown {
                STORE.write().set_browser_open(session_id, false);
            } else {
                super::side_panel::show_side(session_id, super::side_panel::SideTab::Terminal);
            }
        }
    }
}

/// Whether the terminal panel under the chat is shown.
pub fn bottom_visible(session_id: &str) -> bool {
    TERMS.read().get(session_id).is_some_and(|s| s.dock == Dock::Bottom && s.bottom_open && !s.tabs.is_empty())
}

/// Shows the conversation's terminals as the side panel's tab, opening one if there is none.
pub fn show_in_side(session_id: &str, cwd: &str) {
    update(session_id, |s| s.dock = Dock::Side);
    if TERMS.peek().get(session_id).is_some_and(|s| s.tabs.is_empty()) {
        new_terminal(session_id, cwd);
    }
    super::side_panel::show_side(session_id, super::side_panel::SideTab::Terminal);
}

/// Moves a conversation's terminals between the bottom of the chat and the side panel.
fn switch_dock(session_id: &str) {
    let dock = TERMS.peek().get(session_id).map(|s| s.dock).unwrap_or_default();
    if dock == Dock::Bottom {
        update(session_id, |s| s.dock = Dock::Side);
        super::side_panel::show_side(session_id, super::side_panel::SideTab::Terminal);
    } else {
        update(session_id, |s| {
            s.dock = Dock::Bottom;
            s.bottom_open = true;
        });
        if super::side_panel::side_tab(session_id) == super::side_panel::SideTab::Terminal {
            super::side_panel::show_side(session_id, super::side_panel::SideTab::Browser);
            STORE.write().set_browser_open(session_id, false);
        }
    }
}

/// Puts the selected text of the terminal, or its last lines, into the composer as a code block.
fn send_output(session_id: String, id: String) {
    let n = TERM_SETTINGS.peek().send_lines.max(1);
    spawn(async move {
        let text = js_value(format!("return mymuxTerm.output({}, {n})", js_str(&id))).await.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
        if text.trim().is_empty() {
            return;
        }
        STORE.write().append_draft(&session_id, &format!("```text\n{}\n```\n", text.trim_end()));
    });
}

#[component]
pub fn TerminalPanel(session_id: String, cwd: String, #[props(default)] side: bool) -> Element {
    let state = TERMS.read().get(&session_id).cloned().unwrap_or_default();
    let host_id = format!("term-host-{}-{}", session_id, if side { "s" } else { "b" });
    let active = state.active.clone();

    // Show the active terminal in this panel's host; on the way out, give it back to the parking div.
    let (shown, host) = (active.clone(), host_id.clone());
    use_effect(use_reactive!(|(shown, host)| {
        if let Some(a) = shown {
            js(format!("setTimeout(() => {{ if (window.mymuxTerm && mymuxTerm.attach({0}, {1})) mymuxTerm.focus({0}) }}, 0)", js_str(&a), js_str(&host)));
        }
    }));
    use_drop({
        let (sid, host) = (session_id.clone(), host_id.clone());
        move || {
            if let Some(a) = TERMS.peek().get(&sid).and_then(|s| s.active.clone()) {
                js(format!("window.mymuxTerm && mymuxTerm.detach({}, {})", js_str(&a), js_str(&host)));
            }
        }
    });

    let btn = "h-6 px-1.5 shrink-0 rounded-md flex items-center gap-1 text-[11.5px] text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-40";
    let sid = session_id.clone();
    rsx! {
        div { class: "flex-1 min-h-0 flex flex-col bg-bg-code",
            div { class: "h-8 shrink-0 flex items-center gap-0.5 pl-1.5 pr-1 border-b border-border bg-bg-elev text-[12px] min-w-0",
                div { class: "flex items-center gap-0.5 min-w-0 overflow-x-auto",
                    for tab in state.tabs.iter().cloned() {
                        div {
                            key: "{tab.id}",
                            class: if state.active.as_deref() == Some(tab.id.as_str()) { "group h-6 pl-2 pr-0.5 rounded-md flex items-center gap-1 bg-bg-elev2 text-fg shrink-0" } else { "group h-6 pl-2 pr-0.5 rounded-md flex items-center gap-1 text-fg-muted hover:text-fg hover:bg-bg-elev2/60 shrink-0" },
                            onclick: {
                                let (sid, id) = (sid.clone(), tab.id.clone());
                                move |_| update(&sid, |s| s.active = Some(id.clone()))
                            },
                            Icon { svg: icons::TERMINAL, size: 12, class: if tab.exited.is_some() { "text-fg-faint" } else { "text-accent" } }
                            span { class: if tab.exited.is_some() { "max-w-32 truncate line-through text-fg-faint" } else { "max-w-32 truncate" }, "{tab.title}" }
                            button {
                                class: "w-4 h-4 rounded flex items-center justify-center text-fg-faint hover:text-danger",
                                title: t("Zatvori terminal (završava njegove procese)"),
                                onclick: {
                                    let (sid, id) = (sid.clone(), tab.id.clone());
                                    move |e: MouseEvent| {
                                        e.stop_propagation();
                                        close_terminal(&sid, &id);
                                    }
                                },
                                Icon { svg: icons::X, size: 11 }
                            }
                        }
                    }
                }
                button {
                    class: btn,
                    title: t("Novi terminal u mapi razgovora"),
                    onclick: {
                        let (sid, cwd) = (sid.clone(), cwd.clone());
                        move |_| new_terminal(&sid, &cwd)
                    },
                    Icon { svg: icons::PLUS, size: 13 }
                }
                div { class: "flex-1" }
                if let Some(a) = active.clone() {
                    button {
                        class: btn,
                        title: tv("Označeni tekst, ili zadnjih {n} redaka, ide u polje za poruku", &[("n", &TERM_SETTINGS.read().send_lines)]),
                        onclick: {
                            let sid = sid.clone();
                            move |_| send_output(sid.clone(), a.clone())
                        },
                        Icon { svg: icons::MESSAGE_SQUARE, size: 12 }
                        span { class: "truncate", {t("Pošalji izlaz u chat")} }
                    }
                }
                button {
                    class: btn,
                    title: if side { t("Premjesti terminal ispod chata") } else { t("Premjesti terminal uz browser") },
                    onclick: {
                        let sid = sid.clone();
                        move |_| switch_dock(&sid)
                    },
                    Icon { svg: if side { icons::ROWS_2 } else { icons::PANEL_RIGHT }, size: 13 }
                }
                if !side {
                    button {
                        class: btn,
                        title: t("Sakrij terminal (procesi rade dalje)"),
                        onclick: {
                            let sid = sid.clone();
                            move |_| update(&sid, |s| s.bottom_open = false)
                        },
                        Icon { svg: icons::CHEVRON_DOWN, size: 13 }
                    }
                }
            }
            if state.tabs.is_empty() {
                div { class: "flex-1 flex flex-col items-center justify-center gap-3 text-[12.5px] text-fg-faint",
                    span { {t("Nema otvorenih terminala.")} }
                    button {
                        class: "px-3 h-7 rounded-md border border-border text-fg-muted hover:text-fg hover:border-border-strong",
                        onclick: {
                            let (sid, cwd) = (sid.clone(), cwd.clone());
                            move |_| new_terminal(&sid, &cwd)
                        },
                        {t("Novi terminal")}
                    }
                }
            } else {
                div { id: "{host_id}", class: "flex-1 min-h-0 overflow-hidden", "data-terminal": "1" }
            }
        }
    }
}

fn change(f: impl FnOnce(&mut TermSettings)) {
    let mut s = TERM_SETTINGS.peek().clone();
    f(&mut s);
    save_settings(s);
}

/// The "Terminal" page of the settings.
#[component]
pub fn TerminalSettings() -> Element {
    let s = TERM_SETTINGS.read().clone();
    let input = "bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong";
    let default = terminal::default_shell();
    rsx! {
        div { class: "divide-y divide-border",
            div { class: "py-2.5",
                div { class: "text-[13px]", {t("Shell")} }
                div { class: "text-[11.5px] text-fg-faint mt-0.5 mb-1.5", {tv("Naredba za nove terminale. Prazno: {shell}.", &[("shell", &default)])} }
                input { class: "{input} w-full font-mono", value: "{s.shell}", placeholder: "{default}", onchange: move |e| change(|s| s.shell = e.value()) }
            }
            div { class: "flex items-center gap-4 py-2.5",
                div { class: "flex-1 text-[13px]", {t("Veličina slova")} }
                input {
                    r#type: "number",
                    min: "8",
                    max: "28",
                    class: "{input} w-20",
                    value: "{s.font_size}",
                    onchange: move |e| {
                        if let Ok(v) = e.value().parse::<u32>() {
                            change(|s| s.font_size = v.clamp(8, 28));
                        }
                    },
                }
            }
            div { class: "flex items-center gap-4 py-2.5",
                div { class: "flex-1",
                    div { class: "text-[13px]", {t("Redaka za \"Pošalji izlaz u chat\"")} }
                    div { class: "text-[11.5px] text-fg-faint mt-0.5", {t("Kad ništa nije označeno, ide toliko zadnjih redaka.")} }
                }
                input {
                    r#type: "number",
                    min: "1",
                    max: "2000",
                    class: "{input} w-20",
                    value: "{s.send_lines}",
                    onchange: move |e| {
                        if let Ok(v) = e.value().parse::<u32>() {
                            change(|s| s.send_lines = v.clamp(1, 2000));
                        }
                    },
                }
            }
            div { class: "flex items-center gap-4 py-2.5",
                div { class: "flex-1 text-[13px]", {t("Novi terminal se otvara")} }
                select {
                    class: input,
                    value: if s.bottom { "bottom" } else { "side" },
                    onchange: move |e| change(|s| s.bottom = e.value() == "bottom"),
                    option { value: "bottom", {t("ispod chata")} }
                    option { value: "side", {t("kao tab uz browser")} }
                }
            }
            div { class: "py-2.5 text-[11.5px] text-fg-faint",
                {t("Ctrl+C kopira označeno (bez oznake prekida), Ctrl+V lijepi, desni klik kopira ili lijepi. Zatvaranje taba ili razgovora završava shell i sve što je pokrenuo.")}
            }
        }
    }
}
