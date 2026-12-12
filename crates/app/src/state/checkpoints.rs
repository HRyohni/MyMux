//! The prompts of a conversation as points its files can be rewound to, each with what Claude
//! changed from then on.

use super::reducer::{changed_files, ChatItem, FileChange, ItemRef};

#[derive(Debug, Clone, PartialEq)]
pub struct Checkpoint {
    /// Item id of the prompt.
    pub id: String,
    /// The CLI's message uuid, which rewinding needs.
    pub uuid: Option<String>,
    pub text: String,
    pub time: Option<i64>,
    /// Files changed by this prompt's turn and every later one (by Claude's Edit/Write calls).
    pub since: Vec<FileChange>,
}

/// Every prompt in order. One pass over the turns, then their changes are summed from the end.
pub fn checkpoints(items: &[ItemRef]) -> Vec<Checkpoint> {
    let starts: Vec<usize> = items.iter().enumerate().filter(|(_, i)| matches!(&***i, ChatItem::User { .. })).map(|(i, _)| i).collect();
    let mut out: Vec<Checkpoint> = Vec::with_capacity(starts.len());
    let mut since: Vec<FileChange> = Vec::new();
    for (n, &start) in starts.iter().enumerate().rev() {
        let end = starts.get(n + 1).copied().unwrap_or(items.len());
        // This turn's changes come first, so files keep the order they were first touched in.
        let mut merged = changed_files(&items[start..end]);
        for later in since {
            match merged.iter_mut().find(|f| f.path == later.path) {
                Some(f) => {
                    f.edits += later.edits;
                    f.added += later.added;
                    f.removed += later.removed;
                }
                None => merged.push(later),
            }
        }
        since = merged;
        let ChatItem::User { id, uuid, text, time, .. } = &*items[start] else { continue };
        out.push(Checkpoint { id: id.clone(), uuid: uuid.clone(), text: text.clone(), time: *time, since: since.clone() });
    }
    out.reverse();
    out
}

/// The first words of a prompt, on one line.
pub fn first_words(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let cut: String = flat.chars().take(max_chars).collect();
    let cut = cut.rsplit_once(' ').map(|(a, _)| a.to_string()).filter(|a| a.chars().count() > max_chars / 2).unwrap_or(cut);
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::reducer::{Block, ToolBlock, ToolResult};
    use serde_json::json;
    use std::rc::Rc;

    fn user(id: &str) -> ItemRef {
        Rc::new(ChatItem::User { id: id.into(), uuid: Some(format!("u-{id}")), text: format!("prompt {id}"), images: vec![], time: Some(1) })
    }
    fn edit(path: &str, old: &str, new: &str) -> ItemRef {
        let tool = ToolBlock {
            id: format!("t-{path}-{new}"),
            name: "Edit".into(),
            input: json!({ "file_path": path, "old_string": old, "new_string": new }),
            input_json: String::new(),
            result: Some(ToolResult { text: "ok".into(), is_error: false }),
            sub: None,
        };
        Rc::new(ChatItem::Assistant { id: format!("a-{path}-{new}"), blocks: vec![Block::Tool(Rc::new(tool))], streaming: false })
    }

    #[test]
    fn sums_the_changes_of_later_turns() {
        let items = vec![user("1"), edit("/a.rs", "x", "y\nz"), user("2"), edit("/b.rs", "q", "r"), edit("/a.rs", "y", "w"), user("3")];
        let c = checkpoints(&items);
        assert_eq!(c.len(), 3);
        let files = |i: usize| c[i].since.iter().map(|f| (f.path.as_str(), f.edits)).collect::<Vec<_>>();
        assert_eq!(files(0), [("/a.rs", 2), ("/b.rs", 1)]);
        assert_eq!(files(1), [("/b.rs", 1), ("/a.rs", 1)]);
        assert!(c[2].since.is_empty());
        assert_eq!(c[0].uuid.as_deref(), Some("u-1"));
    }

    #[test]
    fn shortens_prompts_at_a_word() {
        assert_eq!(first_words("  fix   the\nbug ", 40), "fix the bug");
        assert_eq!(first_words("please refactor the whole parser module", 20), "please refactor the…");
    }
}
