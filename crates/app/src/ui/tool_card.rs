//! One tool call in the conversation: a summary line that expands to input, result and subagent.

use super::common::{Icon, Shared};
use super::diff_view::DiffView;
use super::icons;
use super::markdown::{external_icon, Markdown, SessionCtx};
use super::message::Message;
use crate::actions::open_file_in_panel;
use crate::state::diff::diff_stats;
use crate::state::reducer::{edits_of, todos_of, ChatItem, TodoEntry, ToolBlock};
use dioxus::prelude::*;
use mymux_core::{t, tv};
use serde_json::Value;

fn icon_for(name: &str) -> &'static str {
    match name {
        "Bash" | "PowerShell" => icons::TERMINAL,
        "Read" => icons::FILE_TEXT,
        "Edit" | "MultiEdit" | "NotebookEdit" => icons::FILE_PEN,
        "Write" => icons::FILE_PLUS,
        "Grep" => icons::SEARCH,
        "Glob" => icons::FOLDER_SEARCH,
        "WebFetch" | "WebSearch" => icons::GLOBE,
        "Agent" | "Task" => icons::BOT,
        "TodoWrite" | "TaskCreate" | "TaskUpdate" => icons::LIST_TODO,
        "AskUserQuestion" => icons::MESSAGE_CIRCLE_QUESTION,
        "ExitPlanMode" => icons::CLIPBOARD_LIST,
        _ => icons::WRENCH,
    }
}

fn st<'a>(i: &'a Value, k: &str) -> Option<&'a str> {
    i[k].as_str()
}

/// One-line human summary of a tool call.
fn summarize(name: &str, i: &Value) -> String {
    if name.starts_with("mcp__mymux__browser_") {
        if let Some(r) = i.get("ref").filter(|v| !v.is_null() && v.as_str() != Some("")) {
            let r = r.as_str().map(str::to_string).unwrap_or_else(|| r.to_string());
            return match st(i, "text").filter(|s| !s.is_empty()) {
                Some(text) => format!("{r}  \"{text}\""),
                None => r,
            };
        }
        return ["url", "path", "key", "script", "direction", "action"].iter().find_map(|k| st(i, k)).unwrap_or("").to_string();
    }
    let s = |k: &str| st(i, k).unwrap_or("").to_string();
    match name {
        "Bash" | "PowerShell" => st(i, "description").or(st(i, "command")).unwrap_or("").into(),
        "Read" | "Write" | "Edit" | "MultiEdit" => s("file_path"),
        "NotebookEdit" => s("notebook_path"),
        "Grep" => {
            let path = i.get("path").filter(|v| !v.is_null() && v.as_str() != Some(""));
            match path {
                Some(p) => format!("{}  {} {}", s("pattern"), t("u"), p.as_str().map(str::to_string).unwrap_or_else(|| p.to_string())),
                None => s("pattern"),
            }
        }
        "Glob" => s("pattern"),
        "WebFetch" => s("url"),
        "WebSearch" => s("query"),
        "Agent" | "Task" => s("description"),
        "TodoWrite" => {
            let todos = todos_of(i).unwrap_or_default();
            let done = todos.iter().filter(|x| x.status == "completed").count();
            tv("{done}/{total} dovršeno", &[("done", &done), ("total", &todos.len())])
        }
        "TaskCreate" => s("subject"),
        "TaskUpdate" => {
            let status = st(i, "status").map(|x| format!(" → {x}")).unwrap_or_default();
            format!("#{}{status}", s("taskId"))
        }
        "AskUserQuestion" => i["questions"]
            .as_array()
            .map(|q| q.iter().filter_map(|x| x["question"].as_str()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · "))
            .unwrap_or_default(),
        "ExitPlanMode" => t("plan spreman za pregled"),
        _ => i.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or("").to_string(),
    }
}

#[component]
pub fn TodoList(todos: Vec<TodoEntry>) -> Element {
    rsx! {
        ul { class: "space-y-1 text-[13px]",
            for (i, td) in todos.iter().enumerate() {
                li {
                    key: "{i}",
                    class: match td.status.as_str() {
                        "completed" => "flex items-start gap-2 text-fg-faint line-through",
                        "in_progress" => "flex items-start gap-2 text-fg",
                        _ => "flex items-start gap-2 text-fg-muted",
                    },
                    span { class: "mt-[3px] shrink-0",
                        match td.status.as_str() {
                            "completed" => rsx! { Icon { svg: icons::CIRCLE_CHECK, size: 14, class: "text-ok" } },
                            "in_progress" => rsx! { Icon { svg: icons::CIRCLE_DOT, size: 14, class: "text-accent" } },
                            _ => rsx! { Icon { svg: icons::CIRCLE, size: 14 } },
                        }
                    }
                    span {
                        {if td.status == "in_progress" { td.active_form.clone().unwrap_or_else(|| td.content.clone()) } else { td.content.clone() }}
                    }
                }
            }
        }
    }
}

#[component]
fn Label(children: Element) -> Element {
    rsx! { div { class: "text-[11px] uppercase tracking-wider text-fg-faint mb-1", {children} } }
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

#[component]
pub fn ToolCard(block: Shared<ToolBlock>, streaming: bool) -> Element {
    let mut open = use_signal(|| false);
    let ctx = try_use_context::<SessionCtx>();
    let b = &*block;
    let name = b.name.as_str();
    let is_browser = name.starts_with("mcp__mymux__browser_");
    let icon = if is_browser { icons::GLOBE } else { icon_for(name) };
    let label = if is_browser { format!("Browser · {}", name["mcp__mymux__browser_".len()..].replace('_', " ")) } else { name.to_string() };
    let input = &b.input;
    let summary = summarize(name, input);
    let done = b.result.is_some();
    let failed = b.result.as_ref().is_some_and(|r| r.is_error);
    let cmd = if name == "Bash" || name == "PowerShell" { st(input, "command").map(str::to_string) } else { None };
    let edits = edits_of(name, input);
    let stats = edits.as_ref().map(|e| {
        e.pairs.iter().fold((0, 0), |(a, r), (o, n)| {
            let s = diff_stats(o, n);
            (a + s.added, r + s.removed)
        })
    });
    let todos = if name == "TodoWrite" { todos_of(input) } else { None };
    let is_agent = name == "Agent" || name == "Task";
    let plan = if name == "ExitPlanMode" { st(input, "plan").map(str::to_string) } else { None };
    let file_path = if ["Read", "Edit", "MultiEdit", "Write"].contains(&name) { st(input, "file_path").map(str::to_string) } else { None };
    let sub: Vec<Shared<ChatItem>> = b
        .sub
        .as_ref()
        .map(|s| s.iter().enumerate().filter(|(i, it)| !(*i == 0 && matches!(&***it, ChatItem::User { .. }))).map(|(_, it)| Shared(it.clone())).collect())
        .unwrap_or_default();
    let sub_len = b.sub.as_ref().map_or(0, |s| s.len());
    let pending_input = streaming && !b.input_json.trim().ends_with('}');
    let border = if failed { "border-danger/40" } else { "border-border" };

    rsx! {
        div { class: "rounded-xl border text-[13px] overflow-hidden transition {border} bg-bg-elev",
            div {
                role: "button",
                tabindex: "0",
                class: "w-full flex items-center gap-2.5 px-3 py-2 text-left cursor-pointer hover:bg-bg-elev2/60",
                onclick: move |_| open.toggle(),
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Enter || e.key() == Key::Character(" ".into()) {
                        e.prevent_default();
                        open.toggle();
                    }
                },
                span { class: "shrink-0 text-fg-muted", Icon { svg: icon, size: 15 } }
                span { class: "font-medium shrink-0", "{label}" }
                span { class: "truncate text-fg-muted font-mono text-[12.5px] flex-1", "{summary}" }
                if let (Some(fp), Some(c)) = (file_path.clone(), ctx.clone()) {
                    button {
                        title: t("Otvori datoteku u browser panelu"),
                        class: "shrink-0 w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-fg hover:bg-bg-elev2",
                        onclick: move |e| {
                            e.stop_propagation();
                            open_file_in_panel(&c.session_id, &c.cwd, &fp);
                        },
                        {external_icon()}
                    }
                }
                if let Some((added, removed)) = stats.filter(|(a, r)| *a > 0 || *r > 0) {
                    span { class: "shrink-0 font-mono text-[11.5px]",
                        span { class: "text-ok", "+{added}" }
                        " "
                        span { class: "text-danger", "−{removed}" }
                    }
                }
                if is_agent && sub_len > 0 {
                    span { class: "shrink-0 text-[11.5px] text-fg-faint", {tv("{n} koraka", &[("n", &sub_len)])} }
                }
                span { class: "shrink-0 text-fg-faint",
                    if failed {
                        Icon { svg: icons::X, size: 14, class: "text-danger" }
                    } else if done {
                        Icon { svg: icons::CHECK, size: 14, class: "text-ok" }
                    } else if pending_input || !done {
                        Icon { svg: icons::LOADER_2, size: 14, class: "animate-spin" }
                    }
                }
                Icon { svg: icons::CHEVRON_RIGHT, size: 14, class: if open() { "text-fg-faint transition rotate-90" } else { "text-fg-faint transition" } }
            }

            // The task list is the point of a TodoWrite call, so it shows without expanding.
            if let Some(todos) = todos.clone().filter(|t| !t.is_empty() && !open()) {
                div { class: "border-t border-border px-3 py-2.5", TodoList { todos } }
            }

            if open() {
                div { class: "border-t border-border px-3 py-2.5 space-y-3 fade-in",
                    div {
                        Label {
                            {if edits.is_some() { t("Izmjena") } else if plan.is_some() { t("Plan") } else if todos.is_some() { t("Zadaci") } else { t("Ulaz") }}
                        }
                        if let Some(cmd) = cmd {
                            pre { class: "font-mono text-[12.5px] whitespace-pre-wrap break-all bg-bg rounded-lg p-2.5 border border-border", "{cmd}" }
                        } else if let Some(e) = edits.clone() {
                            div { class: "space-y-2",
                                for (i, (o, n)) in e.pairs.into_iter().enumerate() {
                                    DiffView { key: "{i}", old_text: o, new_text: n, numbered: name == "Write" }
                                }
                            }
                        } else if let Some(todos) = todos.clone() {
                            TodoList { todos }
                        } else if let Some(plan) = plan.clone() {
                            div { class: "bg-bg rounded-lg p-3 border border-border max-h-96 overflow-auto", Markdown { text: plan } }
                        } else if let Some(prompt) = st(input, "prompt").filter(|p| is_agent && !p.is_empty()) {
                            pre { class: "font-mono text-[12px] whitespace-pre-wrap break-words bg-bg rounded-lg p-2.5 border border-border max-h-48 overflow-auto text-fg-muted", "{prompt}" }
                        } else {
                            pre { class: "font-mono text-[12px] whitespace-pre-wrap break-all bg-bg rounded-lg p-2.5 border border-border max-h-64 overflow-auto", {pretty(input)} }
                        }
                    }
                    if sub_len > 0 {
                        div {
                            Label {
                                {t("Podagent")}
                                {st(input, "subagent_type").map(|s| format!(" · {s}")).unwrap_or_default()}
                            }
                            div { class: "border-l-2 border-border-strong pl-3 space-y-3 max-h-[32rem] overflow-auto",
                                // The first user item repeats the prompt shown above.
                                for it in sub {
                                    Message { key: "{it.id()}", item: it.clone(), nested: true }
                                }
                            }
                        }
                    }
                    if let Some(r) = b.result.clone() {
                        div {
                            Label { {if failed { t("Greška") } else { t("Rezultat") }} }
                            pre {
                                class: if failed {
                                    "font-mono text-[12px] whitespace-pre-wrap break-all rounded-lg p-2.5 border max-h-80 overflow-auto bg-danger/10 border-danger/30 text-danger"
                                } else {
                                    "font-mono text-[12px] whitespace-pre-wrap break-all rounded-lg p-2.5 border max-h-80 overflow-auto bg-bg border-border text-fg-muted"
                                },
                                {
                                    if r.text.chars().count() > 20000 {
                                        format!("{}\n… {}", r.text.chars().take(20000).collect::<String>(), t("(skraćeno)"))
                                    } else if r.text.is_empty() {
                                        t("(prazno)")
                                    } else {
                                        r.text.clone()
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
