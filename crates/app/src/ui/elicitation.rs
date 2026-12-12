//! An MCP server asks the user for input mid-call: a small form, or a step to finish in the browser.

use super::common::Icon;
use super::icons;
use crate::runtime::{agent, STORE};
use dioxus::prelude::*;
use mymux_core::t;
use mymux_core::types::{ElicitationAnswer, ElicitationRequest};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, PartialEq)]
enum Kind {
    Str,
    Number,
    Bool,
    Enum(Vec<(String, String)>),
}

#[derive(Clone, PartialEq)]
struct Field {
    key: String,
    title: String,
    description: Option<String>,
    kind: Kind,
    required: bool,
}

/// The fields of a flat JSON-schema form, which is all the MCP elicitation spec allows.
fn fields_of(schema: Option<&Value>) -> Vec<Field> {
    let Some(schema) = schema else { return vec![] };
    let required: Vec<&str> = schema["required"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let Some(props) = schema["properties"].as_object() else { return vec![] };
    props
        .iter()
        .map(|(key, p)| {
            let names = p["enumNames"].as_array();
            let options = p["enum"]
                .as_array()
                .map(|v| {
                    v.iter()
                        .enumerate()
                        .filter_map(|(i, x)| x.as_str().map(|s| (s.to_string(), names.and_then(|n| n.get(i)).and_then(Value::as_str).unwrap_or(s).to_string())))
                        .collect::<Vec<_>>()
                })
                .or_else(|| {
                    p["oneOf"].as_array().map(|o| {
                        o.iter()
                            .filter_map(|x| x["const"].as_str().map(|c| (c.to_string(), x["title"].as_str().unwrap_or(c).to_string())))
                            .collect()
                    })
                });
            let kind = match (options, p["type"].as_str()) {
                (Some(o), _) => Kind::Enum(o),
                (None, Some("boolean")) => Kind::Bool,
                (None, Some("number" | "integer")) => Kind::Number,
                _ => Kind::Str,
            };
            Field {
                key: key.clone(),
                title: p["title"].as_str().unwrap_or(key).to_string(),
                description: p["description"].as_str().map(str::to_string),
                kind,
                required: required.contains(&key.as_str()),
            }
        })
        .collect()
}

const PRIMARY: &str = "px-3 py-1.5 rounded-lg bg-accent text-black text-[13px] font-medium hover:brightness-110 disabled:opacity-40";
const SECONDARY: &str = "px-3 py-1.5 rounded-lg border border-border bg-bg-elev text-[13px] hover:bg-bg-elev2";
const INPUT: &str = "w-full bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong";

fn send(req: &ElicitationRequest, a: ElicitationAnswer) {
    answer_elicitation(&req.session_id, &req.request_id, a);
}

/// Answers an MCP server's request: the card goes away and the server gets the answer (cards and the inbox).
pub fn answer_elicitation(session_id: &str, request_id: &str, a: ElicitationAnswer) {
    STORE.write().resolve_elicitation(session_id, request_id);
    agent().answer_elicitation(request_id, a);
}

#[component]
pub fn ElicitationCard(req: ElicitationRequest) -> Element {
    let fields = fields_of(req.schema.as_ref());
    let mut values = use_signal(BTreeMap::<String, Value>::new);
    let missing = fields.iter().any(|f| f.required && f.kind != Kind::Bool && values.read().get(&f.key).is_none_or(|v| v.as_str() == Some("")));
    let submit = {
        let (req, fields) = (req.clone(), fields.clone());
        move |_| {
            let mut content = serde_json::Map::new();
            let vals = values.read();
            for f in &fields {
                let v = vals.get(&f.key);
                match f.kind {
                    Kind::Bool => {
                        content.insert(f.key.clone(), json!(v == Some(&json!(true))));
                    }
                    _ => {
                        if let Some(s) = v.and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            let val = if f.kind == Kind::Number { s.parse::<f64>().map(|n| json!(n)).unwrap_or(json!(s)) } else { json!(s) };
                            content.insert(f.key.clone(), val);
                        }
                    }
                }
            }
            send(&req, ElicitationAnswer::Accept { content: Some(content) });
        }
    };
    let (r1, r2) = (req.clone(), req.clone());
    rsx! {
        div { class: "ml-10 rounded-xl border border-accent/40 bg-accent-soft/20 p-3.5 fade-in space-y-3",
            div { class: "flex items-center gap-2 text-accent text-[13px] font-medium",
                Icon { svg: icons::PLUG, size: 16 }
                {t("MCP server")}
                span { class: "font-mono", "{req.server_name}" }
                {t("traži unos")}
            }
            div { class: "text-[13.5px] whitespace-pre-wrap", "{req.message}" }
            if let Some(url) = req.url.clone().filter(|_| req.mode == "url") {
                a { href: "{url}", class: "inline-flex items-center gap-1.5 text-[13px] text-link underline break-all",
                    Icon { svg: icons::EXTERNAL_LINK, size: 13 }
                    "{url}"
                }
            }
            if req.mode == "form" {
                for f in fields.iter().cloned() {
                    label { key: "{f.key}", class: "block",
                        span { class: "text-[12.5px] font-medium",
                            "{f.title}"
                            if f.required {
                                span { class: "text-danger", " *" }
                            }
                        }
                        if let Some(d) = f.description.clone() {
                            span { class: "block text-[11.5px] text-fg-muted", "{d}" }
                        }
                        {
                            let key = f.key.clone();
                            let cur = values.read().get(&key).cloned();
                            match f.kind.clone() {
                                Kind::Bool => rsx! {
                                    input {
                                        r#type: "checkbox",
                                        class: "accent-accent mt-1.5 w-4 h-4 block",
                                        checked: cur == Some(json!(true)),
                                        onchange: move |e| { values.write().insert(key.clone(), json!(e.checked())); },
                                    }
                                },
                                Kind::Enum(options) => rsx! {
                                    select {
                                        class: "{INPUT} mt-1",
                                        value: cur.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(),
                                        onchange: move |e| { values.write().insert(key.clone(), json!(e.value())); },
                                        option { value: "", {t("Odaberi…")} }
                                        for (v, l) in options {
                                            option { key: "{v}", value: "{v}", "{l}" }
                                        }
                                    }
                                },
                                kind => rsx! {
                                    input {
                                        r#type: if kind == Kind::Number { "number" } else { "text" },
                                        class: "{INPUT} mt-1",
                                        value: cur.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(),
                                        oninput: move |e| { values.write().insert(key.clone(), json!(e.value())); },
                                    }
                                },
                            }
                        }
                    }
                }
            }
            div { class: "flex flex-wrap gap-2",
                if req.mode == "url" {
                    button { class: PRIMARY, onclick: move |_| send(&r1, ElicitationAnswer::Accept { content: None }), {t("Gotovo, nastavi")} }
                } else {
                    button { class: PRIMARY, disabled: missing, onclick: submit, {t("Pošalji")} }
                }
                button { class: "{SECONDARY} text-fg-muted", onclick: move |_| send(&r2, ElicitationAnswer::Decline), {t("Odbij")} }
            }
        }
    }
}
