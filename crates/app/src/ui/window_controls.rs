//! Our own minimize / maximize / close buttons, always on top of every pane, and the resize edges
//! of the frameless window.

use super::common::Icon;
use super::icons;
use dioxus::desktop::tao::window::ResizeDirection;
use dioxus::desktop::window;
use dioxus::prelude::*;
use mymux_core::t;

/// Width of the in-app window controls (3 buttons x 46px).
pub const WINDOW_CONTROLS_WIDTH: f64 = 138.0;

/// Whether the window is maximized, kept current by the root component.
pub static MAXIMIZED: GlobalSignal<bool> = Signal::global(|| false);

#[component]
pub fn WindowControls() -> Element {
    let max = MAXIMIZED();
    let btn = "no-drag w-[46px] h-10 flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2 transition-colors";
    rsx! {
        div { class: "fixed top-0 right-0 z-50 flex bg-bg", style: "width: {WINDOW_CONTROLS_WIDTH}px",
            button { class: btn, title: t("Minimiziraj"), onclick: move |_| window().set_minimized(true),
                Icon { svg: icons::MINUS, size: 15 }
            }
            button { class: btn, title: if max { t("Vrati") } else { t("Maksimiziraj") }, onclick: move |_| window().toggle_maximized(),
                if max {
                    Icon { svg: icons::COPY, size: 13 }
                } else {
                    Icon { svg: icons::SQUARE, size: 12 }
                }
            }
            button { class: "{btn} hover:bg-danger hover:text-white", title: t("Zatvori"), onclick: move |_| {
                    if let Some(a) = crate::runtime::agent_opt() {
                        a.close_all();
                    }
                    window().close();
                },
                Icon { svg: icons::X, size: 16 }
            }
        }
    }
}

/// Invisible borders along the window's edges that resize the frameless window.
#[component]
pub fn ResizeEdges() -> Element {
    if MAXIMIZED() {
        return rsx! {};
    }
    let edge = |dir: ResizeDirection| move |e: MouseEvent| {
        e.prevent_default();
        let _ = window().drag_resize_window(dir);
    };
    rsx! {
        div { class: "fixed top-0 left-2 right-2 h-[3px] z-[60] cursor-n-resize", onmousedown: edge(ResizeDirection::North) }
        div { class: "fixed bottom-0 left-2 right-2 h-[4px] z-[60] cursor-s-resize", onmousedown: edge(ResizeDirection::South) }
        div { class: "fixed left-0 top-2 bottom-2 w-[4px] z-[60] cursor-w-resize", onmousedown: edge(ResizeDirection::West) }
        div { class: "fixed right-0 top-2 bottom-2 w-[4px] z-[60] cursor-e-resize", onmousedown: edge(ResizeDirection::East) }
        div { class: "fixed top-0 left-0 w-2 h-2 z-[60] cursor-nw-resize", onmousedown: edge(ResizeDirection::NorthWest) }
        div { class: "fixed top-0 right-0 w-2 h-2 z-[60] cursor-ne-resize", onmousedown: edge(ResizeDirection::NorthEast) }
        div { class: "fixed bottom-0 left-0 w-2 h-2 z-[60] cursor-sw-resize", onmousedown: edge(ResizeDirection::SouthWest) }
        div { class: "fixed bottom-0 right-0 w-2 h-2 z-[60] cursor-se-resize", onmousedown: edge(ResizeDirection::SouthEast) }
    }
}
