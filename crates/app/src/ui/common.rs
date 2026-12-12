//! Small shared pieces: lucide icons, the modal dialog, Claude's logo, copy buttons.

use super::icons;
use crate::runtime::STORE;
use dioxus::prelude::*;
use mymux_core::t;
use std::cell::RefCell;
use std::time::Duration;

/// Shared data as a prop: equal when it is the very same allocation, so unchanged chat items skip re-rendering.
pub struct Shared<T>(pub std::rc::Rc<T>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> std::ops::Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// A lucide icon (24x24 viewBox, stroked with the current colour).
#[component]
pub fn Icon(
    svg: &'static str,
    #[props(default = 16)] size: u32,
    #[props(into, default)] class: String,
    #[props(default = 2.0)] stroke: f64,
    #[props(default = "none")] fill: &'static str,
) -> Element {
    rsx! {
        svg {
            class: "lucide shrink-0 {class}",
            width: "{size}",
            height: "{size}",
            view_box: "0 0 24 24",
            fill,
            stroke: "currentColor",
            stroke_width: "{stroke}",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            dangerous_inner_html: svg,
        }
    }
}

/// Claude's little pixel creature, the avatar of its messages.
#[component]
pub fn ClaudeLogo(#[props(default = 26)] size: u32) -> Element {
    rsx! {
        svg { width: "{size}", height: "{size}", view_box: "0 0 16 16", shape_rendering: "crispEdges", role: "img", "aria-label": "Claude", class: "text-accent",
            path { fill: "currentColor", d: "M3 2h10v3h2v3h-2v3H3V8H1V5h2zM4 11h1v3H4zM6 11h1v3H6zM9 11h1v3H9zM11 11h1v3h-1z" }
            path { fill: "#1b120e", d: "M5 4h1v2H5zM10 4h1v2h-1z" }
        }
    }
}

/// Puts text on the system clipboard.
pub fn copy_text(text: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())).is_ok()
}

#[component]
pub fn CopyButton(text: String, #[props(into, default = t("Kopiraj"))] title: String, #[props(into, default)] class: String) -> Element {
    let mut done = use_signal(|| false);
    rsx! {
        button {
            title,
            class: "w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-fg hover:bg-bg-elev2 {class}",
            onclick: move |e| {
                e.stop_propagation();
                if copy_text(&text) {
                    done.set(true);
                    spawn(async move {
                        tokio::time::sleep(Duration::from_millis(1200)).await;
                        done.set(false);
                    });
                }
            },
            if done() {
                Icon { svg: icons::CHECK, size: 13, class: "text-ok" }
            } else {
                Icon { svg: icons::COPY, size: 13 }
            }
        }
    }
}

thread_local! {
    /// Open dialogs, innermost last; Esc closes the last one.
    static MODALS: RefCell<Vec<(u64, EventHandler<()>)>> = const { RefCell::new(Vec::new()) };
}

/// Closes the innermost dialog (Esc). Returns whether there was one.
pub fn close_top_modal() -> bool {
    let top = MODALS.with(|m| m.borrow().last().map(|(_, h)| *h));
    if let Some(h) = top {
        h.call(());
    }
    top.is_some()
}

/// While a dialog or the walkthrough is open the embedded browser views are hidden, because they
/// are native views drawn above the DOM and would otherwise cover it.
pub fn use_overlay() {
    use_hook(|| {
        spawn(async { STORE.write().push_overlay() });
    });
    use_drop(|| {
        STORE.write().pop_overlay();
    });
}

/// Centered dialog.
#[component]
pub fn Modal(title: String, on_close: EventHandler<()>, #[props(into, default = "max-w-xl".to_string())] width: String, children: Element) -> Element {
    use_overlay();
    let id = use_hook(|| {
        let id = crate::state::reducer::now_ms() as u64 ^ rand_bits();
        MODALS.with(|m| m.borrow_mut().push((id, on_close)));
        id
    });
    use_drop(move || MODALS.with(|m| m.borrow_mut().retain(|(x, _)| *x != id)));
    rsx! {
        div { class: "no-drag fixed inset-0 z-40 flex items-center justify-center bg-black/50 p-6", onmousedown: move |_| on_close.call(()),
            div {
                class: "w-full {width} max-h-full flex flex-col rounded-xl border border-border-strong bg-bg-elev shadow-2xl fade-in",
                onmousedown: move |e| e.stop_propagation(),
                div { class: "shrink-0 flex items-center gap-2 px-4 h-11 border-b border-border",
                    span { class: "text-[13.5px] font-semibold flex-1 truncate", "{title}" }
                    button {
                        title: t("Zatvori (Esc)"),
                        class: "w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2",
                        onclick: move |_| on_close.call(()),
                        Icon { svg: icons::X, size: 15 }
                    }
                }
                div { class: "min-h-0 overflow-y-auto", {children} }
            }
        }
    }
}

fn rand_bits() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed) << 48
}

/// The last path component of a folder or file path.
pub fn basename(p: &str) -> String {
    let trimmed = p.trim_end_matches(['\\', '/']);
    trimmed.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).unwrap_or(p).to_string()
}

/// A sized box with a spinner.
#[component]
pub fn Spinner(#[props(default = 14)] size: u32, #[props(into, default)] class: String) -> Element {
    rsx! { Icon { svg: icons::LOADER_2, size, class: "animate-spin {class}" } }
}
