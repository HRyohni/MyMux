//! Settings → "Zadano po mapama": the per-folder defaults of new conversations, edited or removed here.

use super::common::{Icon, Modal};
use super::icons;
use crate::runtime::{SETTINGS, STORE};
use crate::state::folder_defaults::{folder_key, FolderDefaults};
use crate::state::store::{effort_label, fallback_models, PERMISSION_MODES};
use dioxus::prelude::*;
use mymux_core::t;
use mymux_core::types::{EffortLevel, McpServers};

const SELECT: &str = "bg-bg border border-border rounded-md px-1.5 py-1 text-[12px] outline-none focus:border-border-strong max-w-[11rem]";
/// Select value standing for "use the global setting".
const GLOBAL: &str = "__global";

fn edit(key: &str, f: impl FnOnce(&mut FolderDefaults)) {
    if let Some(d) = SETTINGS.write().folder_defaults.get_mut(key) {
        f(d);
    }
}

fn opt_str(v: String) -> Option<String> {
    (v != GLOBAL).then_some(v)
}

fn opt_bool(v: String) -> Option<bool> {
    match v.as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn bool_value(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "on",
        Some(false) => "off",
        None => GLOBAL,
    }
}

#[component]
fn Field(label: String, children: Element) -> Element {
    rsx! {
        label { class: "flex flex-col gap-0.5",
            span { class: "text-[10.5px] uppercase tracking-wider text-fg-faint", "{label}" }
            {children}
        }
    }
}

/// Which app MCP servers new conversations in the folder get: the global list or a chosen part of it.
#[component]
fn McpChoice(folder: String, own: Option<McpServers>) -> Element {
    let global = SETTINGS.read().mcp_servers.clone();
    let mut names: Vec<String> = global.keys().cloned().collect();
    names.extend(own.iter().flat_map(|o| o.keys()).filter(|k| !global.contains_key(*k)).cloned());
    let k1 = folder.clone();
    rsx! {
        div { class: "flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px]",
            label { class: "flex items-center gap-1.5",
                input {
                    r#type: "checkbox",
                    class: "accent-accent",
                    checked: own.is_none(),
                    onchange: move |e| edit(&k1, |d| d.mcp_servers = if e.checked() { None } else { Some(SETTINGS.peek().mcp_servers.clone()) }),
                }
                {t("Globalni MCP serveri")}
            }
            if let Some(own) = own.clone() {
                if names.is_empty() {
                    span { class: "text-fg-faint", {t("U Postavke → MCP serveri nema dodanih servera.")} }
                }
                for name in names {
                    {
                        let (key, n) = (folder.clone(), name.clone());
                        rsx! {
                            label { key: "{name}", class: "flex items-center gap-1.5 font-mono",
                                input {
                                    r#type: "checkbox",
                                    class: "accent-accent",
                                    checked: own.contains_key(&name),
                                    onchange: move |e| {
                                        let spec = SETTINGS.peek().mcp_servers.get(&n).cloned();
                                        let n = n.clone();
                                        edit(&key, |d| {
                                            let m = d.mcp_servers.get_or_insert_with(McpServers::new);
                                            match (e.checked(), spec) {
                                                (true, Some(s)) => {
                                                    m.insert(n, s);
                                                }
                                                (false, _) => {
                                                    m.remove(&n);
                                                }
                                                _ => {}
                                            }
                                        });
                                    },
                                }
                                "{name}"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn FolderDefaultsTab() -> Element {
    let all: Vec<(String, FolderDefaults)> = SETTINGS.read().folder_defaults.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let models = STORE.read().models.clone();
    let options: Vec<_> = (if models.is_empty() { fallback_models() } else { models }).into_iter().filter(|m| m.value != "default").collect();
    let mut confirm = use_signal(|| None::<String>);
    let add = move |_| {
        spawn(async move {
            if let Some(dir) = crate::platform::pick_folder().await {
                let key = folder_key(&dir);
                SETTINGS.write().folder_defaults.entry(key).or_insert_with(|| FolderDefaults { path: dir.clone(), ..Default::default() });
            }
        });
    };
    rsx! {
        div { class: "space-y-3",
            div { class: "flex items-start gap-3",
                div { class: "flex-1 text-[12px] text-fg-faint leading-relaxed",
                    {t("Novi razgovori u mapi (i njezinim podmapama) kreću s ovim postavkama; „globalno” znači kao u Općenito. Spremaš ih i iz razgovora: izbornik … pored polja za poruku → Spremi kao zadano za ovu mapu.")}
                }
                button { class: "shrink-0 px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] hover:bg-bg-elev2 flex items-center gap-1.5", onclick: add,
                    Icon { svg: icons::FOLDER_PLUS, size: 14 }
                    {t("Dodaj mapu…")}
                }
            }
            if all.is_empty() {
                div { class: "py-8 text-center text-[13px] text-fg-faint", {t("Još nema mapa s vlastitim zadanim postavkama.")} }
            }
            for (key, d) in all {
                {
                    let (k1, k2, k3, k4, k5, k6) = (key.clone(), key.clone(), key.clone(), key.clone(), key.clone(), key.clone());
                    let model = d.model.clone().unwrap_or_else(|| GLOBAL.into());
                    let effort = d.effort.clone().unwrap_or_else(|| GLOBAL.into());
                    let mode = d.mode.clone().unwrap_or_else(|| GLOBAL.into());
                    rsx! {
                        div { key: "{key}", class: "rounded-lg border border-border bg-bg/40 p-3 space-y-2.5",
                            div { class: "flex items-center gap-2 min-w-0",
                                Icon { svg: icons::FOLDER, size: 14, class: "text-fg-faint" }
                                span { class: "flex-1 truncate font-mono text-[12.5px]", title: "{d.path}", "{d.path}" }
                                button {
                                    class: "w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-danger hover:bg-bg-elev2",
                                    title: t("Ukloni zadane postavke ove mape"),
                                    onclick: move |_| confirm.set(Some(k6.clone())),
                                    Icon { svg: icons::TRASH_2, size: 13 }
                                }
                            }
                            div { class: "flex flex-wrap gap-2.5",
                                Field { label: t("Model"),
                                    select { class: SELECT, value: "{model}", onchange: move |e| edit(&k1, |d| d.model = opt_str(e.value())),
                                        option { value: GLOBAL, {t("globalno")} }
                                        option { value: "", {t("Kao u Claude Code postavkama")} }
                                        for m in options.iter() {
                                            option { key: "{m.value}", value: "{m.value}", "{m.label}" }
                                        }
                                        if model != GLOBAL && !model.is_empty() && !options.iter().any(|m| m.value == model) {
                                            option { value: "{model}", "{model}" }
                                        }
                                    }
                                }
                                Field { label: "Effort".to_string(),
                                    select { class: SELECT, value: "{effort}", onchange: move |e| edit(&k2, |d| d.effort = opt_str(e.value())),
                                        option { value: GLOBAL, {t("globalno")} }
                                        option { value: "", {t("Kao u Claude Code postavkama")} }
                                        for ef in EffortLevel::ALL {
                                            option { key: "{ef.as_str()}", value: ef.as_str(), {t(effort_label(ef))} }
                                        }
                                    }
                                }
                                Field { label: t("Način odobravanja"),
                                    select { class: SELECT, value: "{mode}", onchange: move |e| edit(&k3, |d| d.mode = opt_str(e.value())),
                                        option { value: GLOBAL, {t("globalno")} }
                                        for m in PERMISSION_MODES {
                                            option { key: "{m.value}", value: m.value, {t(m.label)} }
                                        }
                                    }
                                }
                                Field { label: t("Razmišljanje"),
                                    select { class: SELECT, value: bool_value(d.thinking), onchange: move |e| edit(&k4, |d| d.thinking = opt_bool(e.value())),
                                        option { value: GLOBAL, {t("globalno")} }
                                        option { value: "on", {t("uključeno")} }
                                        option { value: "off", {t("isključeno")} }
                                    }
                                }
                                Field { label: t("Brzi način"),
                                    select { class: SELECT, value: bool_value(d.fast_mode), onchange: move |e| edit(&k5, |d| d.fast_mode = opt_bool(e.value())),
                                        option { value: GLOBAL, {t("globalno")} }
                                        option { value: "on", {t("uključeno")} }
                                        option { value: "off", {t("isključeno")} }
                                    }
                                }
                            }
                            McpChoice { folder: key.clone(), own: d.mcp_servers.clone() }
                        }
                    }
                }
            }
        }
        if let Some(key) = confirm() {
            Modal { title: t("Ukloniti zadane postavke mape?"), on_close: move |_| confirm.set(None),
                div { class: "p-4 space-y-3 text-[13px]",
                    div { class: "font-mono text-[12.5px] break-all", {SETTINGS.read().folder_defaults.get(&key).map(|d| d.path.clone()).unwrap_or_default()} }
                    div { class: "text-fg-muted", {t("Novi razgovori u toj mapi opet kreću s globalnim postavkama. Otvoreni razgovori se ne mijenjaju.")} }
                    div { class: "flex justify-end gap-2",
                        button { class: "px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] hover:bg-bg-elev2", onclick: move |_| confirm.set(None), {t("Odustani")} }
                        button {
                            class: "px-3 py-1.5 rounded-lg bg-danger text-white text-[12.5px] hover:brightness-110",
                            onclick: {
                                let key = key.clone();
                                move |_| {
                                    SETTINGS.write().folder_defaults.remove(&key);
                                    confirm.set(None);
                                }
                            },
                            {t("Ukloni")}
                        }
                    }
                }
            }
        }
    }
}
