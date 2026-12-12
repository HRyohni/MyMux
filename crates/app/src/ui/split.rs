//! Two resizable panels (react-resizable-panels): the separator is dragged in the page, and the
//! final ratio is remembered under `key`.

use super::bridge::use_bridge_handler;
use crate::runtime::js;
use crate::state::sizes::{save_sizes, saved_sizes, Sizes};
use dioxus::prelude::*;

#[component]
pub fn Split(
    /// Key of the remembered sizes.
    key_id: String,
    /// Ids of the two panels in the remembered sizes.
    ids: (String, String),
    vertical: bool,
    /// Share of the first panel in percent when nothing is remembered.
    default_pct: f64,
    min_a: f64,
    min_b: f64,
    first: Element,
    second: Element,
    /// Without the second panel the first fills the space (it stays mounted).
    #[props(default = true)]
    show_second: bool,
) -> Element {
    let dom_id = format!("split-{}", key_id.replace(':', "-"));
    let mut pct = use_signal({
        let (key, a) = (key_id.clone(), ids.0.clone());
        move || saved_sizes(&key).and_then(|s| s.get(&a).copied()).unwrap_or(default_pct)
    });
    use_bridge_handler(format!("split:{dom_id}"), move |v| {
        if let Some(p) = v["pct"].as_f64() {
            pct.set(p);
            let sizes: Sizes = [(ids.0.clone(), p), (ids.1.clone(), 100.0 - p)].into_iter().collect();
            save_sizes(&key_id, sizes);
        }
    });
    let (dir, sep) = if vertical {
        ("flex-col", "sep h-1 shrink-0 cursor-row-resize bg-border hover:bg-accent/60 transition-colors")
    } else {
        ("flex-row", "sep w-1 shrink-0 cursor-col-resize bg-border hover:bg-accent/60 transition-colors")
    };
    let start = {
        let id = dom_id.clone();
        move |e: MouseEvent| {
            e.prevent_default();
            js(format!("mymuxSplit.start({}, {vertical}, {min_a}, {min_b})", crate::runtime::js_str(&id)));
        }
    };
    rsx! {
        div { id: "{dom_id}", class: "flex {dir} h-full w-full min-h-0 min-w-0",
            div { class: "min-w-0 min-h-0 flex flex-col", style: if show_second { format!("flex: 0 0 {}%", pct()) } else { "flex: 1 1 0%".to_string() }, {first} }
            if show_second {
                div { class: sep, onmousedown: start }
                div { class: "flex-1 min-w-0 min-h-0 flex flex-col", {second} }
            }
        }
    }
}
