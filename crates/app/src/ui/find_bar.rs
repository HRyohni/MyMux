//! Search within the rendered conversation. Matches are painted with the CSS Custom Highlight API
//! (assets/bridge.js), so the message DOM is left untouched. Collapsed tool cards are searched once expanded.

use super::common::Icon;
use super::icons;
use crate::runtime::{js, js_str, js_value};
use dioxus::prelude::*;
use mymux_core::t;

#[component]
pub fn FindBar(
    /// Id of the element whose text is searched.
    container: String,
    /// Changes whenever the conversation content does, so matches are recomputed.
    version: usize,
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
    use_effect(use_reactive!(|(container, version)| {
        let _ = version;
        let q = query();
        spawn(async move {
            // Wait a frame so freshly rendered messages are in the DOM.
            let n = js_value(format!("await new Promise(r => requestAnimationFrame(r)); return mymuxFind.run({}, {})", js_str(&container), js_str(&q)))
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
