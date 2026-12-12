//! Conversation → Markdown, for saving a readable copy.

use super::reducer::{Block, ChatItem, ItemRef, ToolBlock};
use mymux_core::t;

fn tool_line(b: &ToolBlock) -> String {
    let arg = ["command", "file_path", "pattern", "url", "query", "description", "path"]
        .iter()
        .filter_map(|k| b.input[*k].as_str())
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let state = match &b.result {
        Some(r) if r.is_error => format!(" ({})", t("greška")),
        Some(_) => String::new(),
        None => format!(" ({})", t("bez rezultata")),
    };
    let arg = if arg.is_empty() {
        String::new()
    } else {
        let flat = regex::Regex::new(r"\s+").unwrap().replace_all(&arg.replace('`', "'"), " ").into_owned();
        format!("`{}`", flat.chars().take(160).collect::<String>())
    };
    format!("- **{}** {arg}{state}", b.name)
}

fn items_to_markdown(items: &[ItemRef], depth: usize) -> Vec<String> {
    let quote = |s: String| if depth > 0 { s.split('\n').map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n") } else { s };
    let mut out = Vec::new();
    for it in items {
        match &**it {
            ChatItem::User { text, images, .. } => {
                let pics = if images.is_empty() {
                    String::new()
                } else {
                    format!("\n\n_({} {})_", images.len(), if images.len() == 1 { t("slika") } else { t("slike") })
                };
                out.push(quote(format!("## {}\n\n{text}{pics}", t("Korisnik"))));
            }
            ChatItem::Assistant { blocks, .. } => {
                let mut parts = Vec::new();
                for b in blocks {
                    match b {
                        Block::Text(text) if !text.trim().is_empty() => parts.push(text.trim().to_string()),
                        Block::Tool(tb) => {
                            parts.push(tool_line(tb));
                            if let Some(sub) = tb.sub.as_ref().filter(|s| !s.is_empty()) {
                                parts.push(items_to_markdown(sub, depth + 1).join("\n\n"));
                            }
                        }
                        _ => {}
                    }
                }
                if !parts.is_empty() {
                    out.push(quote(format!("## Claude\n\n{}", parts.join("\n\n"))));
                }
            }
            ChatItem::Info { text, .. } => {
                let flat = text.split('\n').filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
                out.push(quote(format!("_{flat}_")));
            }
            ChatItem::Result { is_error: true, text, .. } => {
                out.push(quote(format!("**{}:** {}", t("Greška"), text.clone().unwrap_or_default())));
            }
            ChatItem::Result { .. } => {}
        }
    }
    out
}

/// Readable transcript: prompts and replies in full, tool calls as one line each, thinking left out.
pub fn to_markdown(items: &[ItemRef], title: &str, cwd: &str, model: Option<&str>) -> String {
    let model = model.map(|m| format!(" · {}: {m}", t("Model"))).unwrap_or_default();
    let mut all = vec![format!("# {title}"), format!("{}: `{cwd}`{model}", t("Radna mapa"))];
    all.extend(items_to_markdown(items, 0));
    all.join("\n\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::super::reducer::{reduce, with_subagent, Items};
    use super::*;
    use mymux_core::types::HistoryMessage;
    use serde_json::{json, Value};
    use std::rc::Rc;

    fn run(msgs: &[Value]) -> Items {
        msgs.iter().fold(Rc::default(), |acc, m| reduce(&acc, m))
    }

    fn sample() -> String {
        let items = run(&[
            json!({ "type": "user", "message": { "content": "popravi `bug`" }, "parent_tool_use_id": null }),
            json!({ "type": "assistant", "message": { "content": [
                { "type": "thinking", "thinking": "tajno" },
                { "type": "text", "text": "Evo popravka." },
                { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "npm   test" } },
                { "type": "tool_use", "id": "t2", "name": "Edit", "input": { "file_path": "src/a.ts" } },
            ] }, "parent_tool_use_id": null }),
            json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "ok" }] }, "parent_tool_use_id": null }),
        ]);
        to_markdown(&items, "Popravak", "C:/p", Some("opus"))
    }

    #[test]
    fn has_a_header_both_speakers_and_one_line_per_tool_call() {
        let md = sample();
        assert!(md.starts_with("# Popravak\n\nRadna mapa: `C:/p` · Model: opus"));
        assert!(md.contains("## Korisnik\n\npopravi `bug`"));
        assert!(md.contains("## Claude\n\nEvo popravka."));
        assert!(md.contains("- **Bash** `npm test`"));
        assert!(md.contains("- **Edit** `src/a.ts` (bez rezultata)"));
        assert!(!md.contains("tajno"));
    }

    #[test]
    fn quotes_a_subagent_transcript_under_its_agent_call() {
        let items = run(&[json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "a1", "name": "Agent", "input": { "description": "traži" } }] }, "parent_tool_use_id": null })]);
        let with = with_subagent(
            &items,
            "a1",
            &[HistoryMessage { kind: "assistant".into(), uuid: None, message: json!({ "content": [{ "type": "text", "text": "nalaz" }] }), parent_tool_use_id: None, timestamp: None }],
        );
        assert!(to_markdown(&with, "t", "c", None).contains("> ## Claude\n> \n> nalaz"));
    }
}
