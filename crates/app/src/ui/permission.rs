//! Claude asking: to run a tool, a question with choices (AskUserQuestion), or approval of a plan.

use super::common::Icon;
use super::diff_view::DiffView;
use super::icons;
use super::markdown::Markdown;
use crate::runtime::{agent, STORE};
use crate::state::reducer::edits_of;
use dioxus::prelude::*;
use mymux_core::types::{PermissionAnswer, PermissionRequest};
use mymux_core::{t, tv};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn describe(req: &PermissionRequest) -> String {
    let s = |k: &str| req.input[k].as_str().unwrap_or("").to_string();
    match req.tool_name.as_str() {
        "Bash" | "PowerShell" => s("command"),
        "Read" | "Write" | "Edit" | "MultiEdit" => s("file_path"),
        "WebFetch" => s("url"),
        _ => serde_json::to_string_pretty(&req.input).unwrap_or_default(),
    }
}

fn answer(req: &PermissionRequest, a: PermissionAnswer) {
    STORE.write().resolve_permission(&req.session_id, &req.request_id);
    agent().answer_permission(&req.request_id, a);
}

pub(super) const PRIMARY: &str = "px-3 py-1.5 rounded-lg bg-accent text-black text-[13px] font-medium hover:brightness-110 disabled:opacity-40 disabled:hover:brightness-100";
pub(super) const SECONDARY: &str = "px-3 py-1.5 rounded-lg border border-border bg-bg-elev text-[13px] hover:bg-bg-elev2";
const FIELD: &str = "w-full bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong placeholder:text-fg-faint";

#[component]
pub fn PermissionCard(req: PermissionRequest) -> Element {
    match req.tool_name.as_str() {
        "AskUserQuestion" => rsx! { QuestionCard { req } },
        "ExitPlanMode" => rsx! { PlanCard { req } },
        _ => rsx! { ToolPermissionCard { req } },
    }
}

#[derive(Clone, PartialEq)]
struct Question {
    question: String,
    header: Option<String>,
    multi: bool,
    options: Vec<(String, Option<String>, Option<String>)>,
}

fn questions_of(input: &Value) -> Vec<Question> {
    input["questions"]
        .as_array()
        .map(|qs| {
            qs.iter()
                .map(|q| Question {
                    question: q["question"].as_str().unwrap_or("").into(),
                    header: q["header"].as_str().map(str::to_string),
                    multi: q["multiSelect"].as_bool().unwrap_or(false),
                    options: q["options"]
                        .as_array()
                        .map(|o| {
                            o.iter()
                                .map(|o| (o["label"].as_str().unwrap_or("").into(), o["description"].as_str().map(str::to_string), o["preview"].as_str().map(str::to_string)))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// AskUserQuestion: Claude offers choices; the picked labels go back as the tool's `answers`.
#[component]
fn QuestionCard(req: PermissionRequest) -> Element {
    let questions = questions_of(&req.input);
    let mut picked = use_signal(BTreeMap::<usize, Vec<String>>::new);
    let mut other = use_signal(BTreeMap::<usize, String>::new);

    let value_of = {
        let questions = questions.clone();
        move |qi: usize| -> String {
            let typed = other.read().get(&qi).map(|s| s.trim().to_string()).unwrap_or_default();
            let mut labels = if questions[qi].multi || typed.is_empty() { picked.read().get(&qi).cloned().unwrap_or_default() } else { vec![] };
            if !typed.is_empty() {
                labels.push(typed);
            }
            labels.join(", ")
        }
    };
    let complete = !questions.is_empty() && (0..questions.len()).all(|qi| !value_of(qi).is_empty());
    let submit = {
        let (req, questions, value_of) = (req.clone(), questions.clone(), value_of.clone());
        move || {
            let mut answers = serde_json::Map::new();
            for (qi, q) in questions.iter().enumerate() {
                answers.insert(q.question.clone(), json!(value_of(qi)));
            }
            let mut input = req.input.clone();
            input["answers"] = Value::Object(answers);
            answer(&req, PermissionAnswer::Allow { updated_permissions: None, updated_input: Some(input) });
        }
    };

    rsx! {
        div { class: "ml-10 rounded-xl border border-accent/40 bg-accent-soft/20 p-3.5 fade-in space-y-4",
            div { class: "flex items-center gap-2 text-accent text-[13px] font-medium",
                Icon { svg: icons::MESSAGE_CIRCLE_QUESTION, size: 16 }
                {t("Claude ima pitanje")}
            }
            for (qi, q) in questions.iter().cloned().enumerate() {
                div { key: "{qi}",
                    div { class: "text-[13.5px] font-medium",
                        if let Some(h) = q.header.clone() {
                            span { class: "mr-2 px-1.5 py-0.5 rounded bg-bg-elev2 text-[11px] text-fg-muted align-middle", "{h}" }
                        }
                        "{q.question}"
                    }
                    if q.multi {
                        div { class: "text-[11.5px] text-fg-faint mt-0.5", {t("Možeš odabrati više odgovora.")} }
                    }
                    div { class: "mt-2 grid gap-1.5",
                        for (label, description, _) in q.options.iter().cloned() {
                            {
                                let typed = other.read().get(&qi).is_some_and(|s| !s.trim().is_empty());
                                let on = picked.read().get(&qi).is_some_and(|p| p.contains(&label)) && (q.multi || !typed);
                                let multi = q.multi;
                                let l = label.clone();
                                rsx! {
                                    button {
                                        key: "{label}",
                                        class: if on { "text-left px-3 py-2 rounded-lg border transition flex items-start gap-2.5 border-accent bg-accent-soft/60" } else { "text-left px-3 py-2 rounded-lg border transition flex items-start gap-2.5 border-border bg-bg-elev hover:bg-bg-elev2" },
                                        onclick: move |_| {
                                            let mut p = picked.write();
                                            let have = p.entry(qi).or_default();
                                            if multi {
                                                if have.contains(&l) { have.retain(|x| x != &l) } else { have.push(l.clone()) }
                                            } else {
                                                *have = if have.contains(&l) { vec![] } else { vec![l.clone()] };
                                                other.write().insert(qi, String::new());
                                            }
                                        },
                                        span {
                                            class: format!(
                                                "mt-0.5 shrink-0 w-4 h-4 flex items-center justify-center border {} {}",
                                                if multi { "rounded" } else { "rounded-full" },
                                                if on { "border-accent bg-accent text-black" } else { "border-border-strong" }
                                            ),
                                            if on {
                                                Icon { svg: icons::CHECK, size: 11, stroke: 3.0 }
                                            }
                                        }
                                        span { class: "min-w-0",
                                            span { class: "block text-[13px] font-medium", "{label}" }
                                            if let Some(d) = description {
                                                span { class: "block text-[12px] text-fg-muted mt-0.5", "{d}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        input {
                            class: FIELD,
                            value: other.read().get(&qi).cloned().unwrap_or_default(),
                            placeholder: t("Drugo: upiši vlastiti odgovor"),
                            oninput: move |e| { other.write().insert(qi, e.value()); },
                            onkeydown: {
                                let submit = submit.clone();
                                move |e: KeyboardEvent| if e.key() == Key::Enter && complete { submit() }
                            },
                        }
                    }
                    if let Some(preview) = q.options.iter().find(|o| o.2.is_some() && picked.read().get(&qi).is_some_and(|p| p.contains(&o.0))).and_then(|o| o.2.clone()) {
                        pre { class: "mt-2 font-mono text-[12px] whitespace-pre-wrap bg-bg rounded-lg p-2.5 border border-border max-h-64 overflow-auto", "{preview}" }
                    }
                }
            }
            div { class: "flex flex-wrap gap-2",
                button { class: PRIMARY, disabled: !complete, onclick: move |_| submit(), {t("Odgovori")} }
                button {
                    class: "{SECONDARY} text-fg-muted",
                    onclick: move |_| answer(&req, PermissionAnswer::Deny { message: Some(t("Korisnik nije odgovorio na pitanje; nastavi bez odgovora ili pitaj drugačije.")) }),
                    {t("Preskoči")}
                }
            }
        }
    }
}

/// ExitPlanMode: the plan is shown in full; approving it also picks how edits are handled from here on.
#[component]
fn PlanCard(req: PermissionRequest) -> Element {
    let mut feedback = use_signal(String::new);
    let plan = req.input["plan"].as_str().unwrap_or("").to_string();
    let approve = {
        let req = req.clone();
        move |mode: &str| {
            answer(&req, PermissionAnswer::Allow { updated_permissions: Some(vec![json!({ "type": "setMode", "mode": mode, "destination": "session" })]), updated_input: None })
        }
    };
    let keep_planning = {
        let req = req.clone();
        move || {
            let f = feedback.read().trim().to_string();
            let message = if f.is_empty() {
                t("Korisnik još ne odobrava plan. Ostani u načinu planiranja i pitaj što treba promijeniti.")
            } else {
                tv("Korisnik želi izmjene plana: {feedback}", &[("feedback", &f)])
            };
            answer(&req, PermissionAnswer::Deny { message: Some(message) });
        }
    };
    let (a1, a2, k1, k2) = (approve.clone(), approve, keep_planning.clone(), keep_planning);
    rsx! {
        div { class: "ml-10 rounded-xl border border-accent/40 bg-accent-soft/20 p-3.5 fade-in",
            div { class: "flex items-center gap-2 text-accent text-[13px] font-medium",
                Icon { svg: icons::CLIPBOARD_LIST, size: 16 }
                {t("Plan je spreman za pregled")}
            }
            div { class: "mt-2.5 bg-bg rounded-lg p-3.5 border border-border max-h-[28rem] overflow-auto",
                if plan.is_empty() {
                    pre { class: "font-mono text-[12px] whitespace-pre-wrap", {serde_json::to_string_pretty(&req.input).unwrap_or_default()} }
                } else {
                    Markdown { text: plan }
                }
            }
            input {
                class: "{FIELD} mt-3",
                value: feedback(),
                placeholder: t("Što treba promijeniti u planu? (opcionalno)"),
                oninput: move |e| feedback.set(e.value()),
                onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter && !feedback.read().trim().is_empty() { k1() },
            }
            div { class: "mt-3 flex flex-wrap gap-2",
                button { class: PRIMARY, title: t("Claude kreće s provedbom; izmjene datoteka više ne traže odobrenje"), onclick: move |_| a1("acceptEdits"),
                    {t("Odobri i prihvaćaj izmjene")}
                }
                button { class: SECONDARY, title: t("Claude kreće s provedbom; svaka izmjena i dalje traži odobrenje"), onclick: move |_| a2("default"),
                    {t("Odobri, pitaj za svaku izmjenu")}
                }
                button { class: "{SECONDARY} text-fg-muted", onclick: move |_| k2(), {t("Nastavi planirati")} }
            }
        }
    }
}

#[component]
fn ToolPermissionCard(req: PermissionRequest) -> Element {
    let mut reason = use_signal(String::new);
    let can_remember = req.suggestions.as_ref().is_some_and(|s| !s.is_empty());
    let edits = edits_of(&req.tool_name, &req.input);
    let deny = {
        let req = req.clone();
        move || {
            let r = reason.read().trim().to_string();
            let message = if r.is_empty() { t("Korisnik je odbio ovaj alat") } else { tv("Korisnik je odbio ovaj alat. Razlog: {reason}", &[("reason", &r)]) };
            answer(&req, PermissionAnswer::Deny { message: Some(message) });
        }
    };
    let (d1, d2) = (deny.clone(), deny);
    let (r1, r2) = (req.clone(), req.clone());
    rsx! {
        div { class: "ml-10 rounded-xl border border-warn/40 bg-warn/5 p-3.5 fade-in",
            div { class: "flex items-center gap-2 text-warn text-[13px] font-medium",
                Icon { svg: icons::SHIELD_ALERT, size: 16 }
                {t("Claude želi pokrenuti")}
                span { class: "font-mono", "{req.tool_name}" }
            }
            pre { class: "mt-2.5 font-mono text-[12.5px] whitespace-pre-wrap break-all bg-bg rounded-lg p-2.5 border border-border max-h-56 overflow-auto", {describe(&req)} }
            if let Some(e) = edits {
                div { class: "mt-2 space-y-2",
                    for (i, (o, n)) in e.pairs.into_iter().enumerate() {
                        DiffView { key: "{i}", old_text: o, new_text: n, numbered: req.tool_name == "Write" }
                    }
                }
            }
            if let Some(p) = req.blocked_path.clone() {
                div { class: "mt-2 text-[12px] text-fg-muted",
                    {t("Putanja izvan radne mape:")}
                    " "
                    span { class: "font-mono", "{p}" }
                }
            }
            div { class: "mt-3 flex flex-wrap gap-2",
                button { class: PRIMARY, onclick: move |_| answer(&r1, PermissionAnswer::Allow { updated_permissions: None, updated_input: None }), {t("Dopusti")} }
                if can_remember {
                    button {
                        class: SECONDARY,
                        onclick: move |_| answer(&r2, PermissionAnswer::Allow { updated_permissions: r2.suggestions.clone(), updated_input: None }),
                        {t("Dopusti i zapamti")}
                    }
                }
            }
            div { class: "mt-2.5 flex gap-2",
                input {
                    class: FIELD,
                    value: reason(),
                    placeholder: t("Razlog odbijanja ili uputa što da napravi umjesto toga (opcionalno)"),
                    oninput: move |e| reason.set(e.value()),
                    onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter { d1() },
                }
                button { class: "{SECONDARY} shrink-0 text-fg-muted hover:text-danger hover:border-danger/50", onclick: move |_| d2(), {t("Odbij")} }
            }
        }
    }
}
