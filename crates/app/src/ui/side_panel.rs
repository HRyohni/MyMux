//! The panel beside a conversation: the browser, and for a lead also its team diagram, one at a
//! time behind a row of tabs. The browser's page is a native view, so it is only mounted while its
//! tab is shown (it hides itself when unmounted).

use super::browser_panel::BrowserPanel;
use super::common::Icon;
use super::icons;
use crate::runtime::STORE;
use dioxus::prelude::*;
use mymux_core::t;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideTab {
    #[default]
    Browser,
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

#[component]
pub fn SidePanel(session_id: String) -> Element {
    let is_lead = STORE.read().sessions.get(&session_id).and_then(|s| s.meta.team.as_ref()).is_some_and(|r| r.is_lead());
    let tab = SIDE_TABS.read().get(&session_id).copied().unwrap_or(if is_lead { SideTab::Team } else { SideTab::Browser });
    let tab = if tab == SideTab::Team && !is_lead { SideTab::Browser } else { tab };
    let tab_btn = |on: bool| {
        if on {
            "h-6 px-2 rounded-md flex items-center gap-1.5 text-[12px] bg-bg-elev2 text-fg"
        } else {
            "h-6 px-2 rounded-md flex items-center gap-1.5 text-[12px] text-fg-muted hover:text-fg hover:bg-bg-elev2/60"
        }
    };
    let (s1, s4, s5) = (session_id.clone(), session_id.clone(), session_id.clone());
    rsx! {
        div { class: "flex-1 min-h-0 flex flex-col",
            // Only a lead has more than the browser to choose from.
            if is_lead {
            div { class: "h-8 shrink-0 flex items-center gap-0.5 px-1.5 border-b border-border bg-bg-elev",
                    button { class: tab_btn(tab == SideTab::Team), title: t("Tim: voditelj, radnici i njihovo stanje"), onclick: move |_| show_side(&s5, SideTab::Team),
                        Icon { svg: super::team_panel::TEAM_ICON, size: 13 }
                        {t("Tim")}
                    }
                button { class: tab_btn(tab == SideTab::Browser), onclick: move |_| show_side(&s1, SideTab::Browser),
                    Icon { svg: icons::GLOBE, size: 13 }
                    {t("Browser")}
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
            }
            match tab {
                SideTab::Browser => rsx! { BrowserPanel { key: "browser-{session_id}", session_id: session_id.clone() } },
                SideTab::Team => rsx! { super::team_panel::TeamPanel { key: "team-{session_id}", session_id: session_id.clone() } },
            }
        }
    }
}
