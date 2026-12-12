//! "Ask mymux" / "Google it" over text selected inside a container (the chat transcript, a code
//! editor); holding Ask mymux opens the pie of quick questions (assets/bridge.js). Pages in the
//! browser panel get the same bubble from the panel's own page script.

use super::bridge::use_bridge_handler;
use super::common::Icon;
use super::icons;
use crate::actions::{google_it, quote_selection, send_quick_ask};
use crate::runtime::{js, SETTINGS, STORE};
use dioxus::prelude::*;
use mymux_core::t;
use serde_json::Value;

/// What the bridge reports about the current selection.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub key: String,
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub area_left: f64,
    pub area_right: f64,
    pub first: u64,
    pub last: u64,
}

pub static SELECTION: GlobalSignal<Option<Selection>> = Signal::global(|| None);

pub fn selection_from(v: &Value) -> Option<Selection> {
    Some(Selection {
        key: v["key"].as_str()?.to_string(),
        text: v["text"].as_str()?.to_string(),
        left: v["left"].as_f64().unwrap_or(0.0),
        top: v["top"].as_f64().unwrap_or(0.0),
        area_left: v["areaLeft"].as_f64().unwrap_or(0.0),
        area_right: v["areaRight"].as_f64().unwrap_or(0.0),
        first: v["first"].as_u64().unwrap_or(0),
        last: v["last"].as_u64().unwrap_or(0),
    })
}

/// How the selection reads in a message.
#[derive(Clone, PartialEq)]
pub enum Quote {
    Chat,
    /// Names the file and lines, so Claude can find the code without searching for it.
    Code(String),
}

fn quote(q: &Quote, s: &Selection) -> String {
    match q {
        Quote::Chat => quote_selection(&s.text, None),
        Quote::Code(path) => {
            let fence = if s.text.contains("```") { "````" } else { "```" };
            let lines = if s.last > s.first { format!("{}-{}", s.first, s.last) } else { s.first.to_string() };
            format!("{path}:{lines}\n{fence}\n{}\n{fence}\n\n", s.text)
        }
    }
}

fn finish() {
    js("mymuxBubble.clear()");
    *SELECTION.write() = None;
}

#[component]
pub fn SelectionBubble(session_id: String, container_key: String, quote_as: Quote) -> Element {
    let mut size = use_signal(|| (200.0, 32.0));
    {
        let (sid, key, q) = (session_id.clone(), container_key.clone(), quote_as.clone());
        use_bridge_handler(format!("pie:{container_key}"), move |v| {
            let Some(sel) = SELECTION.peek().clone().filter(|s| s.key == key) else { return };
            let Some(ask) = v["index"].as_u64().and_then(|i| SETTINGS.peek().quick_asks.get(i as usize).cloned()) else { return };
            send_quick_ask(&sid, &quote(&q, &sel), &ask.id, vec![]);
            finish();
        });
    }
    let Some(sel) = SELECTION.read().clone().filter(|s| s.key == container_key) else { return rsx! {} };
    // Keep the bubble inside its panel: a resize handle under it would take its clicks.
    let (w, h) = size();
    let left = (sel.left - w / 2.0).max(sel.area_left + 8.0).min(sel.area_right - w - 8.0);
    let top = if sel.top - h - 8.0 >= 4.0 { sel.top - h - 8.0 } else { sel.top + 24.0 };
    let btn = "flex items-center gap-1.5 px-2.5 py-1.5 rounded-md hover:bg-bg-elev2 whitespace-nowrap";
    let (s1, s2) = (sel.clone(), sel);
    let (sid1, sid2) = (session_id.clone(), session_id);
    let q = quote_as.clone();
    rsx! {
        div {
            "data-bubble": "1",
            class: "fixed z-50 flex gap-0.5 p-[3px] rounded-[10px] border border-border-strong bg-bg-elev shadow-lg text-[12.5px] font-medium text-fg select-none fade-in",
            style: "left: {left}px; top: {top}px",
            onmousedown: move |e| e.prevent_default(),
            onmounted: move |e| async move {
                if let Ok(r) = e.get_client_rect().await {
                    let s = (r.width(), r.height());
                    if s != *size.peek() {
                        size.set(s);
                    }
                }
            },
            button {
                class: btn,
                "data-askhold": "{container_key}",
                title: t("Drži za brza pitanja"),
                onclick: move |_| {
                    STORE.write().append_draft(&sid1, &quote(&q, &s1));
                    finish();
                },
                Icon { svg: icons::MESSAGE_CIRCLE, size: 13, class: "text-accent" }
                " Ask mymux"
            }
            button {
                class: btn,
                onclick: move |_| {
                    google_it(&sid2, &s2.text);
                    finish();
                },
                Icon { svg: icons::SEARCH, size: 13 }
                " Google it"
            }
        }
    }
}
