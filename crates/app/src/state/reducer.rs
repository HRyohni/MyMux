//! Pure reduction of SDK messages into chat items. No store or DOM access, so it is unit-testable.
//! Items are shared (`Rc`): a reduction that changes nothing returns the very same list, and
//! unchanged items keep their identity, so the UI re-renders only what changed.

use super::diff::diff_stats;
use mymux_core::types::HistoryMessage;
use mymux_core::{t, tv};
use regex::Regex;
use serde_json::{json, Value};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub text: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolBlock {
    pub id: String,
    pub name: String,
    pub input: Value,
    pub input_json: String,
    pub result: Option<ToolResult>,
    /// Transcript of the subagent this Agent/Task call started.
    pub sub: Option<Items>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    Thinking(String),
    Tool(Rc<ToolBlock>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoLevel {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatItem {
    /// `time` is when it was sent (Unix ms): from the transcript for history, else when it arrived.
    User { id: String, uuid: Option<String>, text: String, images: Vec<String>, time: Option<i64> },
    Assistant { id: String, blocks: Vec<Block>, streaming: bool },
    /// `cost_usd` is this turn's share, `total_cost_usd` the session's running total.
    Result { id: String, cost_usd: f64, total_cost_usd: f64, duration_ms: f64, turns: u64, is_error: bool, text: Option<String> },
    Info { id: String, text: String, level: InfoLevel, markdown: bool },
}

impl ChatItem {
    pub fn id(&self) -> &str {
        match self {
            Self::User { id, .. } | Self::Assistant { id, .. } | Self::Result { id, .. } | Self::Info { id, .. } => id,
        }
    }
    pub fn info(text: impl Into<String>, level: InfoLevel) -> Self {
        Self::Info { id: nid(), text: text.into(), level, markdown: false }
    }
}

pub type ItemRef = Rc<ChatItem>;
pub type Items = Rc<Vec<ItemRef>>;

const SUB_LIMIT: usize = 300;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn base36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A fresh local id.
pub fn nid() -> String {
    format!("i{}{}", base36(now_ms() as u64), base36(COUNTER.fetch_add(1, Ordering::Relaxed)))
}

fn s(v: &Value) -> Option<&str> {
    v.as_str()
}

pub fn content_to_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|c| match c["type"].as_str() {
                Some("text") => c["text"].as_str().unwrap_or("").to_string(),
                Some("image") => t("[slika]"),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

fn api_blocks_to_blocks(content: &Value) -> Vec<Block> {
    let mut out = Vec::new();
    for b in content.as_array().into_iter().flatten() {
        match b["type"].as_str() {
            Some("text") => out.push(Block::Text(s(&b["text"]).unwrap_or("").into())),
            Some("thinking") => out.push(Block::Thinking(s(&b["thinking"]).unwrap_or("").into())),
            Some("tool_use") => {
                let Some(id) = s(&b["id"]).filter(|x| !x.is_empty()) else { continue };
                let input = b.get("input").cloned().unwrap_or(Value::Null);
                let input_json = if input.is_null() { "{}".into() } else { input.to_string() };
                out.push(Block::Tool(Rc::new(ToolBlock {
                    id: id.into(),
                    name: s(&b["name"]).unwrap_or("tool").into(),
                    input,
                    input_json,
                    result: None,
                    sub: None,
                })));
            }
            _ => {}
        }
    }
    out
}

fn update_blocks(blocks: &[Block], id: &str, f: &mut dyn FnMut(&ToolBlock) -> ToolBlock) -> Option<Vec<Block>> {
    let mut hit = false;
    let out = blocks
        .iter()
        .map(|b| {
            let Block::Tool(tb) = b else { return b.clone() };
            if tb.id == id {
                hit = true;
                return Block::Tool(Rc::new(f(tb)));
            }
            if let Some(sub) = &tb.sub {
                let next = update_tool(sub, id, f);
                if !Rc::ptr_eq(&next, sub) {
                    hit = true;
                    return Block::Tool(Rc::new(ToolBlock { sub: Some(next), ..(**tb).clone() }));
                }
            }
            b.clone()
        })
        .collect();
    hit.then_some(out)
}

/// Applies `f` to the tool block with the given id, at any subagent depth.
pub fn update_tool(items: &Items, id: &str, f: &mut dyn FnMut(&ToolBlock) -> ToolBlock) -> Items {
    let mut touched = false;
    let out: Vec<ItemRef> = items
        .iter()
        .map(|it| {
            if let ChatItem::Assistant { id: iid, blocks, streaming } = &**it {
                if let Some(blocks) = update_blocks(blocks, id, f) {
                    touched = true;
                    return Rc::new(ChatItem::Assistant { id: iid.clone(), blocks, streaming: *streaming });
                }
            }
            it.clone()
        })
        .collect();
    if touched {
        Rc::new(out)
    } else {
        items.clone()
    }
}

/// What a prompt stored in the transcript should look like in the chat: slash commands are wrapped
/// in <command-name> tags, and command output or caveats are not something the user typed.
pub fn display_prompt(text: &str) -> Option<String> {
    static CMD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<command-name>\s*(/?[^<\s]+)\s*</command-name>").unwrap());
    static ARGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<command-args>(.*?)</command-args>").unwrap());
    static NOISE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^<(local-command-[a-z]+|command-message|system-reminder|task-notification)>").unwrap());
    let tr = text.trim();
    if tr.is_empty() {
        return None;
    }
    if let Some(c) = CMD.captures(tr) {
        let raw = &c[1];
        let name = if raw.starts_with('/') { raw.to_string() } else { format!("/{raw}") };
        let args = ARGS.captures(tr).map(|a| a[1].trim().to_string()).filter(|a| !a.is_empty());
        return Some(match args {
            Some(a) => format!("{name} {a}"),
            None => name,
        });
    }
    if NOISE.is_match(tr) || tr.starts_with("Caveat: The messages below were generated by the user while running local commands") {
        return None;
    }
    Some(text.to_string())
}

fn push(items: &Items, it: ChatItem) -> Items {
    let mut v = (**items).clone();
    v.push(Rc::new(it));
    Rc::new(v)
}

fn replace_last(items: &Items, it: ChatItem) -> Items {
    let mut v = (**items).clone();
    v.pop();
    v.push(Rc::new(it));
    Rc::new(v)
}

fn parent_of(msg: &Value) -> Option<&str> {
    msg["parent_tool_use_id"].as_str()
}

fn without_parent(msg: &Value) -> Value {
    let mut inner = msg.clone();
    inner["parent_tool_use_id"] = Value::Null;
    inner
}

fn nest(items: &Items, parent: &str, msg: &Value) -> Items {
    let inner = without_parent(msg);
    update_tool(items, parent, &mut |b| {
        let sub = reduce(&b.sub.clone().unwrap_or_default(), &inner);
        let start = sub.len().saturating_sub(SUB_LIMIT);
        ToolBlock { sub: Some(Rc::new(sub[start..].to_vec())), ..b.clone() }
    })
}

fn k(n: f64) -> String {
    format!("{}k", (n / 1000.0).round() as i64)
}

pub fn reduce(items: &Items, msg: &Value) -> Items {
    let last = items.last();
    let streaming_last = last.and_then(|it| match &**it {
        ChatItem::Assistant { id, blocks, streaming: true } => Some((id, blocks)),
        _ => None,
    });

    match msg["type"].as_str().unwrap_or("") {
        "stream_event" => {
            if parent_of(msg).is_some() {
                return items.clone();
            }
            let ev = &msg["event"];
            let et = ev["type"].as_str().unwrap_or("");
            if et == "message_start" {
                return push(items, ChatItem::Assistant { id: nid(), blocks: vec![], streaming: true });
            }
            let Some((id, blocks)) = streaming_last else { return items.clone() };
            let mut blocks = blocks.clone();
            let index = ev["index"].as_u64().map(|i| i as usize);
            match et {
                "content_block_start" if ev["content_block"].is_object() => {
                    let cb = &ev["content_block"];
                    match cb["type"].as_str() {
                        Some("text") => blocks.push(Block::Text(s(&cb["text"]).unwrap_or("").into())),
                        Some("thinking") => blocks.push(Block::Thinking(s(&cb["thinking"]).unwrap_or("").into())),
                        Some("tool_use") => blocks.push(Block::Tool(Rc::new(ToolBlock {
                            id: s(&cb["id"]).map(str::to_string).unwrap_or_else(nid),
                            name: s(&cb["name"]).unwrap_or("tool").into(),
                            input: json!({}),
                            input_json: String::new(),
                            result: None,
                            sub: None,
                        }))),
                        _ => return items.clone(),
                    }
                }
                "content_block_delta" if ev["delta"].is_object() && index.is_some() => {
                    let d = &ev["delta"];
                    let i = index.unwrap();
                    let Some(b) = blocks.get_mut(i) else { return items.clone() };
                    match (d["type"].as_str(), b) {
                        (Some("text_delta"), Block::Text(text)) => text.push_str(s(&d["text"]).unwrap_or("")),
                        (Some("thinking_delta"), Block::Thinking(text)) => text.push_str(s(&d["thinking"]).unwrap_or("")),
                        (Some("input_json_delta"), Block::Tool(tb)) => {
                            Rc::make_mut(tb).input_json.push_str(s(&d["partial_json"]).unwrap_or(""))
                        }
                        _ => return items.clone(),
                    }
                }
                "content_block_stop" if index.is_some() => {
                    if let Some(Block::Tool(tb)) = blocks.get_mut(index.unwrap()) {
                        let input = if tb.input_json.is_empty() {
                            json!({})
                        } else {
                            serde_json::from_str(&tb.input_json).unwrap_or_else(|_| json!({ "_raw": tb.input_json }))
                        };
                        Rc::make_mut(tb).input = input;
                    }
                }
                "message_stop" => {
                    return replace_last(items, ChatItem::Assistant { id: id.clone(), blocks, streaming: false });
                }
                _ => return items.clone(),
            }
            replace_last(items, ChatItem::Assistant { id: id.clone(), blocks, streaming: true })
        }

        "assistant" => {
            let content = &msg["message"]["content"];
            if let Some(parent) = parent_of(msg) {
                // A subagent's message: reduce it into the transcript nested under the Agent call that started it.
                return nest(items, parent, msg);
            }
            if let Some((id, blocks)) = streaming_last {
                // While streaming, the SDK emits one `assistant` message per finished block.
                // Stream events already built the blocks; only take authoritative tool inputs from here.
                let incoming = api_blocks_to_blocks(content);
                let mut touched = false;
                let next: Vec<Block> = blocks
                    .iter()
                    .map(|b| {
                        let Block::Tool(tb) = b else { return b.clone() };
                        let found = incoming.iter().find_map(|x| match x {
                            Block::Tool(m) if m.id == tb.id => Some(m),
                            _ => None,
                        });
                        match found {
                            Some(m) => {
                                touched = true;
                                Block::Tool(Rc::new(ToolBlock { input: m.input.clone(), input_json: m.input_json.clone(), ..(**tb).clone() }))
                            }
                            None => b.clone(),
                        }
                    })
                    .collect();
                return if touched {
                    replace_last(items, ChatItem::Assistant { id: id.clone(), blocks: next, streaming: true })
                } else {
                    items.clone()
                };
            }
            // No streaming item (history replay, subagents). The transcript stores one entry per block,
            // so consecutive entries are parts of the same reply.
            let fresh = api_blocks_to_blocks(content);
            if let Some(ChatItem::Assistant { id, blocks, streaming }) = last.map(|l| &**l) {
                let mut all = blocks.clone();
                all.extend(fresh);
                return replace_last(items, ChatItem::Assistant { id: id.clone(), blocks: all, streaming: *streaming });
            }
            push(items, ChatItem::Assistant { id: nid(), blocks: fresh, streaming: false })
        }

        "user" => {
            if let Some(parent) = parent_of(msg) {
                // Tool results inside a subagent address blocks of its own transcript; its prompt is appended to it.
                return nest(items, parent, msg);
            }
            let uuid = msg["uuid"].as_str().map(str::to_string);
            let time = sent_at(msg);
            let content = &msg["message"]["content"];
            let synthetic = msg["isSynthetic"].as_bool().unwrap_or(false);
            // The CLI records an interrupt as a user message; it is a note, not something the user typed.
            if content_to_text(content).trim().starts_with("[Request interrupted by user") {
                return push(items, ChatItem::info(t("Prekinuto."), InfoLevel::Info));
            }
            if let Some(text) = content.as_str() {
                if synthetic {
                    return items.clone();
                }
                return match display_prompt(text) {
                    Some(text) => push(items, ChatItem::User { id: nid(), uuid, text, images: vec![], time }),
                    None => items.clone(),
                };
            }
            let Some(blocks) = content.as_array() else { return items.clone() };
            let results: Vec<&Value> = blocks.iter().filter(|c| c["type"] == "tool_result").collect();
            if results.is_empty() {
                if synthetic {
                    return items.clone();
                }
                let raw = blocks.iter().filter(|b| b["type"] == "text").map(|b| s(&b["text"]).unwrap_or("")).collect::<Vec<_>>().join("\n");
                let images: Vec<String> = blocks
                    .iter()
                    .filter(|b| b["type"] == "image" && b["source"]["type"] == "base64" && s(&b["source"]["data"]).is_some_and(|d| !d.is_empty()))
                    .map(|b| format!("data:{};base64,{}", s(&b["source"]["media_type"]).unwrap_or(""), s(&b["source"]["data"]).unwrap_or("")))
                    .collect();
                let text = display_prompt(&raw).unwrap_or_default();
                if text.is_empty() && images.is_empty() {
                    return items.clone();
                }
                return push(items, ChatItem::User { id: nid(), uuid, text, images, time });
            }
            let mut out = items.clone();
            for r in results {
                let id = s(&r["tool_use_id"]).unwrap_or("");
                let result = ToolResult { text: content_to_text(&r["content"]), is_error: r["is_error"].as_bool().unwrap_or(false) };
                out = update_tool(&out, id, &mut |b| ToolBlock { result: Some(result.clone()), ..b.clone() });
            }
            out
        }

        "result" => {
            let prev_total = items
                .iter()
                .rev()
                .find_map(|it| match &**it {
                    ChatItem::Result { total_cost_usd, .. } => Some(*total_cost_usd),
                    _ => None,
                })
                .unwrap_or(0.0);
            let total = msg["total_cost_usd"].as_f64().unwrap_or(0.0);
            let is_error = msg["is_error"].as_bool().unwrap_or(false);
            let text = is_error.then(|| match msg.get("result") {
                Some(Value::String(r)) => r.clone(),
                Some(r) => r.to_string(),
                None => s(&msg["subtype"]).unwrap_or("").to_string(),
            });
            let item = ChatItem::Result {
                id: nid(),
                // The SDK reports a running total; a smaller value means the total was reset (/clear).
                cost_usd: if total >= prev_total { total - prev_total } else { total },
                total_cost_usd: total,
                duration_ms: msg["duration_ms"].as_f64().unwrap_or(0.0),
                turns: msg["num_turns"].as_u64().unwrap_or(0),
                is_error,
                text,
            };
            // An interrupt can leave the streaming item behind other items (e.g. the "Prekinuto." note), so close them all.
            let mut closed: Vec<ItemRef> = items
                .iter()
                .map(|it| match &**it {
                    ChatItem::Assistant { id, blocks, streaming: true } => {
                        Rc::new(ChatItem::Assistant { id: id.clone(), blocks: blocks.clone(), streaming: false })
                    }
                    _ => it.clone(),
                })
                .collect();
            closed.push(Rc::new(item));
            Rc::new(closed)
        }

        "system" => {
            let subtype = msg["subtype"].as_str().unwrap_or("");
            if subtype == "compact_boundary" {
                let m = &msg["compact_metadata"];
                let pre = m["pre_tokens"].as_f64().unwrap_or(0.0);
                let post = m["post_tokens"].as_f64().unwrap_or(0.0);
                let size = if post != 0.0 {
                    tv("{before} → {after} tokena", &[("before", &k(pre)), ("after", &k(post))])
                } else {
                    tv("{before} tokena prije sažimanja", &[("before", &k(pre))])
                };
                let how = if m["trigger"] == "auto" { t("automatski") } else { "/compact".into() };
                return push(items, ChatItem::info(tv("Kontekst je sažet ({how}): {size}", &[("how", &how), ("size", &size)]), InfoLevel::Info));
            }
            if subtype == "local_command_output" {
                let content = s(&msg["content"]).unwrap_or("");
                if content.trim().is_empty() {
                    return items.clone();
                }
                return push(items, ChatItem::Info { id: nid(), text: content.into(), level: InfoLevel::Info, markdown: true });
            }
            // Hooks run constantly; only the ones that fail are worth a line in the conversation.
            if subtype == "hook_response" && msg["outcome"] == "error" {
                static ERR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u)^\w*Error\b").unwrap());
                let raw = s(&msg["stderr"]).filter(|x| !x.is_empty()).or(s(&msg["output"])).unwrap_or("");
                let detail: String = raw.trim().chars().take(600).collect();
                // The headline carries the actual error line, since the rest stays collapsed in the chat.
                let lines: Vec<&str> = detail.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect();
                let summary = lines.iter().find(|l| ERR.is_match(l)).or(lines.first());
                let name = s(&msg["hook_name"]).unwrap_or("");
                // Names like "PreToolUse:Edit" already say which event fired.
                let event = match s(&msg["hook_event"]) {
                    Some(e) if !e.is_empty() && !name.contains(e) => format!(" ({e})"),
                    _ => String::new(),
                };
                let mut text = tv("Hook {name} nije uspio", &[("name", &format!("{name}{event}"))]);
                if let Some(summary) = summary {
                    text.push_str(&format!(": {summary}"));
                    if lines.len() > 1 {
                        text.push_str(&format!("\n{detail}"));
                    }
                }
                return push(items, ChatItem::info(text, InfoLevel::Error));
            }
            if subtype == "status" && msg["compact_result"] == "failed" {
                let err = s(&msg["compact_error"]).map(str::to_string).unwrap_or_else(|| t("nepoznata greška"));
                return push(items, ChatItem::info(tv("Sažimanje nije uspjelo: {error}", &[("error", &err)]), InfoLevel::Error));
            }
            items.clone()
        }

        // /clear starts a new conversation: the model no longer sees anything above.
        "conversation_reset" => Rc::new(vec![Rc::new(ChatItem::info(
            t("Razgovor je očišćen. Claude više ne vidi prethodne poruke."),
            InfoLevel::Info,
        ))]),

        _ => items.clone(),
    }
}

/// When a user message was sent: history carries its transcript timestamp (possibly null), live
/// messages have none and are stamped now.
fn sent_at(msg: &Value) -> Option<i64> {
    match msg.get("timestamp") {
        None => Some(now_ms()),
        Some(v) => v.as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d| d.timestamp_millis()),
    }
}

/// A history message as the reducer reads it.
pub fn history_to_msg(m: &HistoryMessage) -> Value {
    json!({ "type": m.kind, "uuid": m.uuid, "message": m.message, "parent_tool_use_id": m.parent_tool_use_id, "timestamp": m.timestamp })
}

// ---------------------------------------------------------------------------
// Subagent transcripts of resumed sessions

/// Every tool call of the conversation in order, including the ones made by subagents when `deep`.
fn tool_blocks(items: &[ItemRef], deep: bool, out: &mut Vec<Rc<ToolBlock>>) {
    for it in items {
        let ChatItem::Assistant { blocks, .. } = &**it else { continue };
        for b in blocks {
            let Block::Tool(tb) = b else { continue };
            out.push(tb.clone());
            if deep {
                if let Some(sub) = &tb.sub {
                    tool_blocks(sub, true, out);
                }
            }
        }
    }
}

fn all_tools(items: &[ItemRef], deep: bool) -> Vec<Rc<ToolBlock>> {
    let mut out = Vec::new();
    tool_blocks(items, deep, &mut out);
    out
}

/// Agent calls whose transcript is not loaded yet, as (tool id, agent id from their result).
pub fn unloaded_agents(items: &[ItemRef]) -> Vec<(String, String)> {
    static AGENT_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"agentId:\s*([\w-]+)").unwrap());
    all_tools(items, true)
        .into_iter()
        .filter(|b| (b.name == "Agent" || b.name == "Task") && b.sub.as_ref().is_none_or(|s| s.is_empty()))
        .filter_map(|b| {
            let text = b.result.as_ref().map(|r| r.text.as_str()).unwrap_or("");
            AGENT_ID.captures(text).map(|c| (b.id.clone(), c[1].to_string()))
        })
        .collect()
}

/// Puts a stored subagent transcript under the Agent call that produced it.
pub fn with_subagent(items: &Items, tool_id: &str, msgs: &[HistoryMessage]) -> Items {
    let mut sub: Items = Rc::default();
    for m in msgs {
        if m.kind == "system" {
            continue;
        }
        sub = reduce(&sub, &json!({ "type": m.kind, "uuid": m.uuid, "message": m.message, "parent_tool_use_id": null }));
    }
    if sub.is_empty() {
        return items.clone();
    }
    let start = sub.len().saturating_sub(SUB_LIMIT);
    let sub: Items = Rc::new(sub[start..].to_vec());
    update_tool(items, tool_id, &mut |b| ToolBlock { sub: Some(sub.clone()), ..b.clone() })
}

// ---------------------------------------------------------------------------
// Derived views

#[derive(Debug, Clone, PartialEq)]
pub struct TodoEntry {
    pub content: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: String,
    pub active_form: Option<String>,
}

fn todo_of(v: &Value) -> Option<TodoEntry> {
    Some(TodoEntry {
        content: v["content"].as_str()?.to_string(),
        status: v["status"].as_str().unwrap_or("pending").to_string(),
        active_form: v["activeForm"].as_str().map(str::to_string),
    })
}

/// The entries of a TodoWrite input.
pub fn todos_of(input: &Value) -> Option<Vec<TodoEntry>> {
    input["todos"].as_array().map(|a| a.iter().filter_map(todo_of).collect())
}

/// The task list as Claude last left it (TodoWrite, or the TaskCreate/TaskUpdate tools).
pub fn latest_todos(items: &[ItemRef]) -> Vec<TodoEntry> {
    static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#?(\d+)").unwrap());
    let mut todos = Vec::new();
    let mut tasks: Vec<(String, TodoEntry)> = Vec::new();
    for b in all_tools(items, false) {
        let input = &b.input;
        if b.name == "TodoWrite" && input["todos"].is_array() {
            todos = todos_of(input).unwrap_or_default();
            tasks.clear();
        } else if b.name == "TaskCreate" && input["subject"].is_string() {
            let text = b.result.as_ref().map(|r| r.text.as_str()).unwrap_or("");
            let id = NUM.captures(text).map(|c| c[1].to_string()).unwrap_or_else(|| (tasks.len() + 1).to_string());
            let entry = TodoEntry {
                content: input["subject"].as_str().unwrap_or("").into(),
                status: "pending".into(),
                active_form: input["activeForm"].as_str().map(str::to_string),
            };
            match tasks.iter_mut().find(|(k, _)| *k == id) {
                Some(slot) => slot.1 = entry,
                None => tasks.push((id, entry)),
            }
        } else if b.name == "TaskUpdate" && input["taskId"].is_string() {
            let id = input["taskId"].as_str().unwrap_or("");
            let Some(pos) = tasks.iter().position(|(k, _)| k == id) else { continue };
            if input["status"] == "deleted" {
                tasks.remove(pos);
            } else {
                let cur = &mut tasks[pos].1;
                if let Some(subject) = input["subject"].as_str() {
                    cur.content = subject.into();
                }
                if let Some(status) = input["status"].as_str() {
                    cur.status = status.into();
                }
            }
        }
    }
    if tasks.is_empty() {
        todos
    } else {
        tasks.into_iter().map(|(_, e)| e).collect()
    }
}

/// The old/new text pairs of one file-editing tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct Edits {
    pub path: String,
    pub pairs: Vec<(String, String)>,
    pub created: bool,
}

pub fn edits_of(name: &str, input: &Value) -> Option<Edits> {
    let path = input["file_path"].as_str().or(input["notebook_path"].as_str()).unwrap_or("");
    if path.is_empty() {
        return None;
    }
    let st = |v: &Value| v.as_str().unwrap_or("").to_string();
    let (pairs, created) = match name {
        "Edit" => (vec![(st(&input["old_string"]), st(&input["new_string"]))], false),
        "MultiEdit" if input["edits"].is_array() => {
            (input["edits"].as_array().unwrap().iter().map(|e| (st(&e["old_string"]), st(&e["new_string"]))).collect(), false)
        }
        "Write" => (vec![(String::new(), st(&input["content"]))], true),
        "NotebookEdit" => (vec![(String::new(), st(&input["new_source"]))], false),
        _ => return None,
    };
    Some(Edits { path: path.into(), pairs, created })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub edits: usize,
    pub added: usize,
    pub removed: usize,
    pub created: bool,
}

/// Files changed by successful Edit/Write calls in this conversation, in order of first change.
pub fn changed_files(items: &[ItemRef]) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = Vec::new();
    for b in all_tools(items, true) {
        if b.result.as_ref().is_none_or(|r| r.is_error) {
            continue;
        }
        let Some(e) = edits_of(&b.name, &b.input) else { continue };
        let idx = match out.iter().position(|f| f.path == e.path) {
            Some(i) => i,
            None => {
                out.push(FileChange { path: e.path.clone(), edits: 0, added: 0, removed: 0, created: false });
                out.len() - 1
            }
        };
        let cur = &mut out[idx];
        for (old, new) in &e.pairs {
            let st = diff_stats(old, new);
            cur.added += st.added;
            cur.removed += st.removed;
        }
        cur.edits += 1;
        // Only a Write as the first change means the file may be new; a later Write overwrites a known file.
        if cur.edits == 1 {
            cur.created = e.created;
        }
    }
    out
}

pub fn changed_file_count(items: &[ItemRef]) -> usize {
    let mut paths: Vec<String> = Vec::new();
    for b in all_tools(items, true) {
        if b.result.as_ref().is_none_or(|r| r.is_error) {
            continue;
        }
        if let Some(e) = edits_of(&b.name, &b.input) {
            if !paths.contains(&e.path) {
                paths.push(e.path);
            }
        }
    }
    paths.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(event: Value) -> Value {
        json!({ "type": "stream_event", "event": event, "parent_tool_use_id": null })
    }
    fn run(msgs: &[Value], start: Items) -> Items {
        msgs.iter().fold(start, |acc, m| reduce(&acc, m))
    }
    fn run0(msgs: &[Value]) -> Items {
        run(msgs, Rc::default())
    }
    fn assistant_with(blocks: Value, parent: Option<&str>) -> Value {
        json!({ "type": "assistant", "message": { "content": blocks }, "parent_tool_use_id": parent, "uuid": "a1" })
    }
    fn tool_result(id: &str, content: Value, is_error: bool, parent: Option<&str>) -> Value {
        json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": content, "is_error": is_error }] }, "parent_tool_use_id": parent })
    }
    fn result(total: f64, is_error: bool) -> Value {
        json!({ "type": "result", "subtype": "success", "total_cost_usd": total, "duration_ms": 1200, "num_turns": 2, "is_error": is_error, "result": "boom" })
    }
    fn blocks(it: &ChatItem) -> &Vec<Block> {
        match it {
            ChatItem::Assistant { blocks, .. } => blocks,
            _ => panic!("not an assistant item"),
        }
    }
    fn tool(b: &Block) -> &ToolBlock {
        match b {
            Block::Tool(t) => t,
            _ => panic!("not a tool block"),
        }
    }
    fn kinds(items: &Items) -> Vec<&'static str> {
        items
            .iter()
            .map(|i| match &**i {
                ChatItem::User { .. } => "user",
                ChatItem::Assistant { .. } => "assistant",
                ChatItem::Result { .. } => "result",
                ChatItem::Info { .. } => "info",
            })
            .collect()
    }

    #[test]
    fn builds_text_from_deltas_and_closes_the_message() {
        let items = run0(&[
            stream(json!({ "type": "message_start" })),
            stream(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } })),
            stream(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "Bok" } })),
            stream(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": " svima" } })),
            stream(json!({ "type": "message_stop" })),
        ]);
        assert_eq!(items.len(), 1);
        match &*items[0] {
            ChatItem::Assistant { blocks, streaming, .. } => {
                assert!(!streaming);
                assert_eq!(blocks, &vec![Block::Text("Bok svima".into())]);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn parses_tool_input_from_partial_json_and_attaches_the_result() {
        let items = run0(&[
            stream(json!({ "type": "message_start" })),
            stream(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "t1", "name": "Bash" } })),
            stream(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{\"command\":" } })),
            stream(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "\"ls\"}" } })),
            stream(json!({ "type": "content_block_stop", "index": 0 })),
            stream(json!({ "type": "message_stop" })),
            tool_result("t1", json!([{ "type": "text", "text": "a.txt" }]), false, None),
        ]);
        let b = tool(&blocks(&items[0])[0]);
        assert_eq!(b.input, json!({ "command": "ls" }));
        assert_eq!(b.result, Some(ToolResult { text: "a.txt".into(), is_error: false }));
    }

    #[test]
    fn keeps_unparseable_tool_input_as_raw_text() {
        let items = run0(&[
            stream(json!({ "type": "message_start" })),
            stream(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "t1", "name": "Bash" } })),
            stream(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{\"command\":" } })),
            stream(json!({ "type": "content_block_stop", "index": 0 })),
        ]);
        assert_eq!(tool(&blocks(&items[0])[0]).input, json!({ "_raw": "{\"command\":" }));
    }

    #[test]
    fn ignores_deltas_when_no_message_is_open() {
        let items: Items = Rc::default();
        let out = reduce(&items, &stream(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "x" } })));
        assert!(Rc::ptr_eq(&items, &out));
    }

    #[test]
    fn appends_complete_assistant_messages_when_nothing_is_streaming() {
        let items = run0(&[assistant_with(
            json!([{ "type": "text", "text": "gotovo" }, { "type": "tool_use", "id": "t9", "name": "Read", "input": { "file_path": "a" } }]),
            None,
        )]);
        assert_eq!(items.len(), 1);
        assert!(matches!(&*items[0], ChatItem::Assistant { streaming: false, .. }));
    }

    #[test]
    fn joins_consecutive_transcript_entries_and_marks_interrupts() {
        let items = run0(&[
            assistant_with(json!([{ "type": "text", "text": "prvo" }]), None),
            assistant_with(json!([{ "type": "tool_use", "id": "t1", "name": "Read", "input": {} }]), None),
            tool_result("t1", json!("sadržaj"), false, None),
            json!({ "type": "user", "message": { "content": [{ "type": "text", "text": "[Request interrupted by user for tool use]" }] }, "parent_tool_use_id": null }),
            assistant_with(json!([{ "type": "text", "text": "novi odgovor" }]), None),
        ]);
        assert_eq!(kinds(&items), ["assistant", "info", "assistant"]);
        assert_eq!(blocks(&items[0]).len(), 2);
    }

    #[test]
    fn keeps_the_uuid_of_user_prompts_and_splits_images_from_text() {
        let items = run0(&[json!({
            "type": "user", "uuid": "u-1", "parent_tool_use_id": null,
            "message": { "content": [{ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AAA" } }, { "type": "text", "text": "što je ovo" }] },
        })]);
        match &*items[0] {
            ChatItem::User { uuid, text, images, .. } => {
                assert_eq!(uuid.as_deref(), Some("u-1"));
                assert_eq!(text, "što je ovo");
                assert_eq!(images, &vec!["data:image/png;base64,AAA".to_string()]);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn skips_synthetic_prompts_and_command_output() {
        assert!(run0(&[json!({ "type": "user", "message": { "content": "nastavi" }, "parent_tool_use_id": null, "isSynthetic": true })]).is_empty());
        assert!(run0(&[json!({ "type": "user", "message": { "content": "<local-command-stdout>ok</local-command-stdout>" }, "parent_tool_use_id": null })]).is_empty());
    }

    #[test]
    fn display_prompt_shows_slash_commands_as_typed() {
        assert_eq!(
            display_prompt("<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args>samo api</command-args>").as_deref(),
            Some("/compact samo api")
        );
        assert_eq!(display_prompt("<command-name>clear</command-name>").as_deref(), Some("/clear"));
        assert_eq!(display_prompt("popravi bug").as_deref(), Some("popravi bug"));
        assert_eq!(display_prompt("   "), None);
    }

    fn agent_parent() -> Items {
        run0(&[assistant_with(json!([{ "type": "tool_use", "id": "agent1", "name": "Agent", "input": { "description": "istraži" } }]), None)])
    }

    #[test]
    fn nests_subagent_messages_under_the_agent_call() {
        let items = run(
            &[
                assistant_with(json!([{ "type": "tool_use", "id": "sub1", "name": "Grep", "input": { "pattern": "x" } }]), Some("agent1")),
                tool_result("sub1", json!("nađeno"), false, Some("agent1")),
                assistant_with(json!([{ "type": "text", "text": "zaključak" }]), Some("agent1")),
            ],
            agent_parent(),
        );
        assert_eq!(items.len(), 1);
        let agent = tool(&blocks(&items[0])[0]);
        let sub = agent.sub.as_ref().unwrap();
        assert_eq!(sub.len(), 1);
        let b = blocks(&sub[0]);
        assert_eq!(tool(&b[0]).name, "Grep");
        assert_eq!(tool(&b[0]).result.as_ref().unwrap().text, "nađeno");
        assert_eq!(b[1], Block::Text("zaključak".into()));
    }

    #[test]
    fn reaches_tool_blocks_two_levels_deep() {
        let nested = run(
            &[
                assistant_with(json!([{ "type": "tool_use", "id": "agent2", "name": "Agent", "input": {} }]), Some("agent1")),
                assistant_with(json!([{ "type": "text", "text": "duboko" }]), Some("agent2")),
            ],
            agent_parent(),
        );
        let mut seen = String::new();
        update_tool(&nested, "agent2", &mut |b| {
            seen = format!("{:?}", b.sub);
            b.clone()
        });
        assert!(seen.contains("duboko"));
    }

    #[test]
    fn leaves_items_untouched_when_the_parent_is_unknown() {
        let parent = agent_parent();
        let out = reduce(&parent, &assistant_with(json!([{ "type": "text", "text": "x" }]), Some("nema")));
        assert!(Rc::ptr_eq(&parent, &out));
    }

    #[test]
    fn reports_per_turn_cost_from_the_running_total() {
        let items = run0(&[result(0.1, false), result(0.25, false)]);
        match (&*items[0], &*items[1]) {
            (ChatItem::Result { cost_usd: a, total_cost_usd: ta, .. }, ChatItem::Result { cost_usd: b, .. }) => {
                assert_eq!((*a, *ta), (0.1, 0.1));
                assert!((b - 0.15).abs() < 1e-9);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn treats_a_smaller_total_as_a_reset() {
        let items = run0(&[result(0.5, false), result(0.02, false)]);
        assert!(matches!(&*items[1], ChatItem::Result { cost_usd, total_cost_usd, .. } if *cost_usd == 0.02 && *total_cost_usd == 0.02));
    }

    #[test]
    fn closes_a_streaming_message_and_carries_the_error_text() {
        let items = run0(&[stream(json!({ "type": "message_start" })), result(0.0, true)]);
        assert!(matches!(&*items[0], ChatItem::Assistant { streaming: false, .. }));
        assert!(matches!(&*items[1], ChatItem::Result { is_error: true, text: Some(t), .. } if t == "boom"));
    }

    #[test]
    fn closes_a_streaming_message_left_behind_an_interrupt_note() {
        let interrupt = json!({ "type": "user", "message": { "content": [{ "type": "text", "text": "[Request interrupted by user]" }] }, "parent_tool_use_id": null });
        let items = run0(&[stream(json!({ "type": "message_start" })), interrupt, result(0.0, true)]);
        assert_eq!(kinds(&items), ["assistant", "info", "result"]);
        assert!(matches!(&*items[0], ChatItem::Assistant { streaming: false, .. }));
    }

    #[test]
    fn notes_a_compaction_with_token_counts() {
        let items = run0(&[json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "manual", "pre_tokens": 120000, "post_tokens": 30000 } })]);
        assert!(matches!(&*items[0], ChatItem::Info { text, .. } if text == "Kontekst je sažet (/compact): 120k → 30k tokena"));
    }

    #[test]
    fn wipes_the_conversation_on_clear() {
        let items = run(&[json!({ "type": "conversation_reset" })], run0(&[result(0.1, false)]));
        assert_eq!(kinds(&items), ["info"]);
    }

    #[test]
    fn shows_local_command_output_as_markdown() {
        let items = run0(&[json!({ "type": "system", "subtype": "local_command_output", "content": "## Kontekst" })]);
        assert!(matches!(&*items[0], ChatItem::Info { markdown: true, .. }));
    }

    #[test]
    fn reports_a_failed_hook_with_its_stderr() {
        let hook = |outcome: &str| json!({ "type": "system", "subtype": "hook_response", "hook_name": "lint", "hook_event": "PostToolUse", "outcome": outcome, "stderr": "exit 2", "output": "" });
        let items = run0(&[hook("error")]);
        match &*items[0] {
            ChatItem::Info { level, text, .. } => {
                assert_eq!(*level, InfoLevel::Error);
                assert!(text.contains("lint (PostToolUse)"));
                assert!(text.contains("exit 2"));
            }
            _ => panic!(),
        }
        assert!(run0(&[hook("success")]).is_empty());
    }

    fn tool_items(id: &str, name: &str, input: Value, res: Option<(&str, bool)>) -> Vec<ItemRef> {
        let items = run0(&[assistant_with(json!([{ "type": "tool_use", "id": id, "name": name, "input": input }]), None)]);
        let items = match res {
            Some((text, err)) => run(&[tool_result(id, json!(text), err, None)], items),
            None => items,
        };
        (*items).clone()
    }

    #[test]
    fn returns_the_latest_todowrite_list() {
        let mut items = tool_items("a", "TodoWrite", json!({ "todos": [{ "content": "prvo", "status": "pending" }] }), None);
        items.extend(tool_items(
            "b",
            "TodoWrite",
            json!({ "todos": [{ "content": "prvo", "status": "completed" }, { "content": "drugo", "status": "in_progress", "activeForm": "Radim drugo" }] }),
            None,
        ));
        assert_eq!(latest_todos(&items).iter().map(|t| t.status.as_str()).collect::<Vec<_>>(), ["completed", "in_progress"]);
    }

    #[test]
    fn tracks_taskcreate_and_taskupdate() {
        let mut items = tool_items("a", "TaskCreate", json!({ "subject": "testovi" }), Some(("Task #1 created", false)));
        items.extend(tool_items("b", "TaskCreate", json!({ "subject": "dokumentacija" }), Some(("Task #2 created", false))));
        items.extend(tool_items("c", "TaskUpdate", json!({ "taskId": "1", "status": "completed" }), None));
        items.extend(tool_items("d", "TaskUpdate", json!({ "taskId": "2", "status": "deleted" }), None));
        assert_eq!(latest_todos(&items), vec![TodoEntry { content: "testovi".into(), status: "completed".into(), active_form: None }]);
    }

    #[test]
    fn counts_changed_files_only_for_edits_that_succeeded() {
        let mut items = tool_items("a", "Edit", json!({ "file_path": "/p/a.ts", "old_string": "x\ny", "new_string": "x\nz\nw" }), Some(("ok", false)));
        items.extend(tool_items("b", "Write", json!({ "file_path": "/p/b.ts", "content": "1\n2\n3" }), Some(("ok", false))));
        items.extend(tool_items("c", "Edit", json!({ "file_path": "/p/c.ts", "old_string": "a", "new_string": "b" }), Some(("nije nađeno", true))));
        items.extend(tool_items("d", "Edit", json!({ "file_path": "/p/d.ts", "old_string": "a", "new_string": "b" }), None));
        assert_eq!(changed_file_count(&items), 2);
        assert_eq!(
            changed_files(&items),
            vec![
                FileChange { path: "/p/a.ts".into(), edits: 1, added: 2, removed: 1, created: false },
                FileChange { path: "/p/b.ts".into(), edits: 1, added: 3, removed: 0, created: true },
            ]
        );
    }

    fn hist(kind: &str, message: Value) -> HistoryMessage {
        HistoryMessage { kind: kind.into(), uuid: None, message, parent_tool_use_id: None, timestamp: None }
    }

    fn resumed() -> Items {
        run0(&[
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "a1", "name": "Agent", "input": { "description": "istraži" } }, { "type": "tool_use", "id": "r1", "name": "Read", "input": {} }] }, "parent_tool_use_id": null }),
            tool_result("a1", json!("Zaključak.\nagentId: abc-123 (use SendMessage to continue)"), false, None),
            tool_result("r1", json!("agentId: nije-agent"), false, None),
        ])
    }

    #[test]
    fn finds_agent_calls_whose_transcript_is_missing() {
        assert_eq!(unloaded_agents(&resumed()), vec![("a1".to_string(), "abc-123".to_string())]);
    }

    #[test]
    fn attaches_a_stored_transcript() {
        let loaded = with_subagent(
            &resumed(),
            "a1",
            &[
                hist("user", json!({ "content": "istraži kod" })),
                hist("assistant", json!({ "content": [{ "type": "text", "text": "našao sam" }] })),
                hist("system", json!({})),
            ],
        );
        let agent = tool(&blocks(&loaded[0])[0]);
        assert_eq!(kinds(agent.sub.as_ref().unwrap()), ["user", "assistant"]);
        assert!(unloaded_agents(&loaded).is_empty());
    }

    #[test]
    fn leaves_items_untouched_when_the_transcript_is_empty() {
        let r = resumed();
        assert!(Rc::ptr_eq(&with_subagent(&r, "a1", &[]), &r));
    }
}
