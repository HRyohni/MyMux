//! The panel beside a conversation: the browser, the terminal (when docked there) and the Kanban
//! board, one at a time behind a row of tabs. The browser's page is a native view, so it is only
//! mounted while its tab is shown (it hides itself when unmounted).

use super::browser_panel::BrowserPanel;
use super::common::Icon;
use super::icons;
use super::kanban_panel::KanbanPanel;
use super::terminal_panel::{show_in_side, TerminalPanel, TERMS};
use crate::runtime::STORE;
use dioxus::prelude::*;
use mymux_core::t;
use std::collections::HashMap;

/// lucide square-kanban.
pub const KANBAN_ICON: &str = r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M8 7v7"/><path d="M12 7v4"/><path d="M16 7v9"/>"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideTab {
    #[default]
    Browser,
    Terminal,
    Kanban,
    /// The team diagram of a lead conversation (its default tab).
    Team,
}

/// Session id -> the tab its side panel shows.
pub static SIDE_TABS: GlobalSignal<HashMap<String, SideTab>> = Signal::global(HashMap::new);

pub fn side_tab(session_id: &str) -> SideTab {
    SIDE_TABS.peek().get(session_id).copied().unwrap_or_else(|| default_tab(session_id))
}

/// Lead conversations open on their team diagram.
fn default_tab(session_id: &str) -> SideTab {
    let lead = STORE.peek().sessions.get(session_id).and_then(|s| s.meta.team.as_ref()).is_some_and(|r| r.is_lead());
    if lead { SideTab::Team } else { SideTab::Browser }
}

/// Opens the side panel on `tab`.
pub fn show_side(session_id: &str, tab: SideTab) {
    if side_tab(session_id) != tab {
        SIDE_TABS.write().insert(session_id.to_string(), tab);
    }
    let open = STORE.peek().sessions.get(session_id).is_some_and(|s| s.browser_open);
    if !open {
        STORE.write().set_browser_open(session_id, true);
    }
}

/// The Kanban button of the chat header: shows the board, or closes the panel when it already does.
pub fn toggle_kanban(session_id: &str) {
    let open = STORE.peek().sessions.get(session_id).is_some_and(|s| s.browser_open);
    if open && side_tab(session_id) == SideTab::Kanban {
        STORE.write().set_browser_open(session_id, false);
    } else {
        show_side(session_id, SideTab::Kanban);
    }
}

#[component]
pub fn SidePanel(session_id: String, cwd: String) -> Element {
    let is_lead = STORE.read().sessions.get(&session_id).and_then(|s| s.meta.team.as_ref()).is_some_and(|r| r.is_lead());
    let tab = SIDE_TABS.read().get(&session_id).copied().unwrap_or(if is_lead { SideTab::Team } else { SideTab::Browser });
    let tab = if tab == SideTab::Team && !is_lead { SideTab::Browser } else { tab };
    let terms = TERMS.read().get(&session_id).map(|s| (s.tabs.len(), s.dock));
    // Terminals docked under the chat are not offered here.
    let term_here = matches!(terms, Some((n, super::terminal_panel::Dock::Side)) if n > 0);
    let tab = if tab == SideTab::Terminal && !term_here { SideTab::Browser } else { tab };
    let tab_btn = |on: bool| {
        if on {
            "h-6 px-2 rounded-md flex items-center gap-1.5 text-[12px] bg-bg-elev2 text-fg"
        } else {
            "h-6 px-2 rounded-md flex items-center gap-1.5 text-[12px] text-fg-muted hover:text-fg hover:bg-bg-elev2/60"
        }
    };
    let (s1, s2, s3, s4, s5) = (session_id.clone(), session_id.clone(), session_id.clone(), session_id.clone(), session_id.clone());
    let cwd1 = cwd.clone();
    rsx! {
        div { class: "flex-1 min-h-0 flex flex-col",
            div { class: "h-8 shrink-0 flex items-center gap-0.5 px-1.5 border-b border-border bg-bg-elev",
                if is_lead {
                    button { class: tab_btn(tab == SideTab::Team), title: t("Tim: voditelj, radnici i njihovo stanje"), onclick: move |_| show_side(&s5, SideTab::Team),
                        Icon { svg: super::team_panel::TEAM_ICON, size: 13 }
                        {t("Tim")}
                    }
                }
                button { class: tab_btn(tab == SideTab::Browser), onclick: move |_| show_side(&s1, SideTab::Browser),
                    Icon { svg: icons::GLOBE, size: 13 }
                    {t("Browser")}
                }
                button {
                    class: tab_btn(tab == SideTab::Terminal),
                    title: t("Terminal u mapi razgovora"),
                    onclick: move |_| show_in_side(&s2, &cwd1),
                    Icon { svg: icons::TERMINAL, size: 13 }
                    {t("Terminal")}
                }
                button { class: tab_btn(tab == SideTab::Kanban), title: t("Obsidian Kanban ploča projekta"), onclick: move |_| show_side(&s3, SideTab::Kanban),
                    Icon { svg: KANBAN_ICON, size: 13 }
                    {t("Kanban")}
                }
                div { class: "flex-1" }
                // The browser's own bar has a close button.
                if tab != SideTab::Browser {
                    button {
                        class: "w-6 h-6 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2",
                        title: t("Zatvori bočni panel"),
                        onclick: move |_| STORE.write().set_browser_open(&s4, false),
                        Icon { svg: icons::X, size: 13 }
                    }
                }
            }
            match tab {
                SideTab::Browser => rsx! { BrowserPanel { key: "browser-{session_id}", session_id: session_id.clone() } },
                SideTab::Terminal => rsx! { TerminalPanel { key: "term-side-{session_id}", session_id: session_id.clone(), cwd: cwd.clone(), side: true } },
                SideTab::Kanban => rsx! { KanbanPanel { key: "kanban-{session_id}", session_id: session_id.clone(), cwd: cwd.clone() } },
                SideTab::Team => rsx! { super::team_panel::TeamPanel { key: "team-{session_id}", session_id: session_id.clone() } },
            }
        }
    }
}
