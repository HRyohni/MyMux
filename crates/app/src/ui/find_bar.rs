//! Search within the rendered conversation. Matches are painted with the CSS Custom Highlight API
//! (assets/bridge.js), so the message DOM is left untouched. Collapsed tool cards are searched once expanded.
//! A long chat renders only the messages near the viewport, so the others are searched here in their
//! text and counted in; stepping to one of their matches renders the message first.

use super::common::{Icon, Shared};
use super::icons;
use crate::runtime::{js, js_str, js_value};
use crate::state::reducer::{Block, ChatItem};
use dioxus::prelude::*;
use mymux_core::t;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Matches of `needle` (lowercase) in the text a message shows: prompts, replies, notes and errors.
fn count_in(item: &ChatItem, needle: &str) -> usize {
    let n = |s: &str| s.to_lowercase().matches(needle).count();
    match item {
        ChatItem::User { text, .. } => n(text),
        ChatItem::Assistant { blocks, .. } => blocks.iter().map(|b| if let Block::Text(t) = b { n(t) } else { 0 }).sum(),
        ChatItem::Info { text, .. } => n(text),
        ChatItem::Result { text, is_error, .. } => text.as_deref().filter(|_| *is_error).map_or(0, n),
    }
}

/// Message id -> matches, for the messages that have any.
fn counts(items: &[Rc<ChatItem>], query: &str) -> BTreeMap<String, usize> {
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return BTreeMap::new();
    }
    items.iter().filter_map(|i| Some((i.id().to_string(), count_in(i, &needle))).filter(|(_, c)| *c > 0)).collect()
}

#[component]
pub fn FindBar(
    /// Id of the element whose text is searched.
    container: String,
    /// Changes whenever the conversation content does, so matches are recomputed.
    version: usize,
    /// The conversation's messages when it is windowed (see chat.rs).
    #[props(default)]
    items: Option<Shared<Vec<Rc<ChatItem>>>>,
    on_close: EventHandler<()>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut index = use_signal(|| 0usize);
    let mut count = use_signal(|| 0usize);
    let input_id = format!("find-{container}");

    use_effect({
        let id = input_id.clone();
        move || js(format!("mymuxUi.select({})", js_str(&id)))
    });
    use_effect(use_reactive!(|(container, version, items)| {
        let _ = version;
        let q = query();
        let per_item = match &items {
            Some(items) => serde_json::to_string(&counts(items, &q)).unwrap_or_else(|_| "null".into()),
            None => "null".into(),
        };
        spawn(async move {
            // Wait a frame so freshly rendered messages are in the DOM.
            let n = js_value(format!("await new Promise(r => requestAnimationFrame(r)); return mymuxFind.run({}, {}, {per_item})", js_str(&container), js_str(&q)))
                .await
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            count.set(n);
        });
    }));
    use_effect(move || {
        let _ = query();
        index.set(0);
    });
    use_effect(move || {
        let (n, i) = (count(), index());
        if n > 0 {
            js(format!("mymuxFind.show({i})"));
        } else {
            js("mymuxFind.clear()");
        }
    });
    use_drop(|| js("mymuxFind.clear()"));

    let mut step = move |d: i64| {
        let n = count() as i64;
        if n > 0 {
            index.set(((index().min(n as usize - 1) as i64 + d + n) % n) as usize);
        }
    };
    let btn = "w-6 h-6 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-30";
    let n = count();
    rsx! {
        div { class: "shrink-0 flex items-center gap-1.5 px-3 h-9 border-b border-border bg-bg-elev",
            Icon { svg: icons::SEARCH, size: 13, class: "text-fg-faint" }
            input {
                id: "{input_id}",
                value: query(),
                placeholder: t("Pretraži razgovor…"),
                spellcheck: false,
                class: "flex-1 min-w-0 bg-transparent outline-none text-[13px] placeholder:text-fg-faint",
                oninput: move |e| query.set(e.value()),
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Enter {
                        e.prevent_default();
                        step(if e.modifiers().shift() { -1 } else { 1 });
                    }
                    if e.key() == Key::Escape {
                        e.prevent_default();
                        on_close.call(());
                    }
                },
            }
            span { class: "text-[11.5px] text-fg-faint tabular-nums shrink-0",
                {if query.read().is_empty() { String::new() } else if n > 0 { format!("{} / {n}", index().min(n - 1) + 1) } else { t("nema rezultata") }}
            }
            button { class: btn, disabled: n == 0, title: t("Prethodni (Shift+Enter)"), onclick: move |_| step(-1), Icon { svg: icons::CHEVRON_UP, size: 14 } }
            button { class: btn, disabled: n == 0, title: t("Sljedeći (Enter)"), onclick: move |_| step(1), Icon { svg: icons::CHEVRON_DOWN, size: 14 } }
            button { class: btn, title: t("Zatvori (Esc)"), onclick: move |_| on_close.call(()), Icon { svg: icons::X, size: 14 } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_matches_per_message_ignoring_case() {
        let items = vec![
            Rc::new(ChatItem::User { id: "u".into(), uuid: None, text: "Fix the Parser, then the parser tests".into(), images: vec![], time: None }),
            Rc::new(ChatItem::Assistant { id: "a".into(), blocks: vec![Block::Thinking("parser".into()), Block::Text("**Parser** fixed".into())], streaming: false }),
            Rc::new(ChatItem::info("nothing here", crate::state::reducer::InfoLevel::Info)),
        ];
        let c = counts(&items, "PARSER");
        assert_eq!(c.into_iter().collect::<Vec<_>>(), [("a".to_string(), 1), ("u".to_string(), 2)]);
        assert!(counts(&items, "").is_empty());
    }
}
