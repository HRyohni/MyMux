//! Keyboard shortcut actions and combo matching.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionId {
    NewGroup,
    NextGroup,
    PrevGroup,
    CloseGroup,
    ToggleSidebar,
    NewChat,
    SplitRight,
    SplitDown,
    ClosePane,
    TuckPane,
    UntuckPane,
    ToggleBrowser,
    Find,
    Settings,
    Overview,
    Inbox,
    Palette,
    Usage,
}

pub struct Action {
    pub id: ActionId,
    /// Key in the saved settings (the TypeScript action id).
    pub key: &'static str,
    pub label: &'static str,
    pub combo: &'static str,
}

pub const ACTIONS: &[Action] = &[
    Action { id: ActionId::NewChat, key: "newChat", label: "Novi razgovor u fokusiranom panelu", combo: "Ctrl+N" },
    Action { id: ActionId::SplitRight, key: "splitRight", label: "Podijeli panel desno", combo: "Ctrl+\\" },
    Action { id: ActionId::SplitDown, key: "splitDown", label: "Podijeli panel dolje", combo: "Ctrl+Shift+\\" },
    Action { id: ActionId::ClosePane, key: "closePane", label: "Zatvori fokusirani panel", combo: "Ctrl+W" },
    Action { id: ActionId::TuckPane, key: "tuckPane", label: "Povuci fokusirani razgovor u rub", combo: "Ctrl+Shift+H" },
    Action { id: ActionId::UntuckPane, key: "untuckPane", label: "Vrati zadnji povučeni razgovor", combo: "Ctrl+Shift+J" },
    Action { id: ActionId::ToggleBrowser, key: "toggleBrowser", label: "Prikaži/sakrij browser panel", combo: "Ctrl+B" },
    Action { id: ActionId::Find, key: "find", label: "Pretraži razgovor", combo: "Ctrl+F" },
    Action { id: ActionId::NewGroup, key: "newGroup", label: "Nova grupa", combo: "Ctrl+T" },
    Action { id: ActionId::NextGroup, key: "nextGroup", label: "Sljedeća grupa", combo: "Ctrl+Tab" },
    Action { id: ActionId::PrevGroup, key: "prevGroup", label: "Prethodna grupa", combo: "Ctrl+Shift+Tab" },
    Action { id: ActionId::CloseGroup, key: "closeGroup", label: "Zatvori grupu", combo: "Ctrl+Shift+W" },
    Action { id: ActionId::ToggleSidebar, key: "toggleSidebar", label: "Sakrij/prikaži bočnu traku", combo: "Ctrl+Shift+B" },
    Action { id: ActionId::Overview, key: "overview", label: "Pregled svih razgovora", combo: "Ctrl+Shift+O" },
    Action { id: ActionId::Settings, key: "settings", label: "Postavke", combo: "Ctrl+," },
    Action { id: ActionId::Inbox, key: "inbox", label: "Čeka tebe: odobrenja, pitanja i završeni razgovori", combo: "Ctrl+I" },
    Action { id: ActionId::Palette, key: "palette", label: "Paleta naredbi", combo: "Ctrl+K" },
    Action { id: ActionId::Usage, key: "usage", label: "Potrošnja (zadnjih 30 dana)", combo: "Ctrl+Shift+U" },
];

/// Action key -> combo.
pub type Keymap = BTreeMap<String, String>;

pub fn default_keys() -> Keymap {
    ACTIONS.iter().map(|a| (a.key.to_string(), a.combo.to_string())).collect()
}

pub fn action(id: ActionId) -> &'static Action {
    ACTIONS.iter().find(|a| a.id == id).expect("every action is listed")
}

/// The combo bound to an action, falling back to its default.
pub fn combo_for(keys: &Keymap, id: ActionId) -> &str {
    let a = action(id);
    keys.get(a.key).map(String::as_str).unwrap_or(a.combo)
}

/// Characters a shifted key produces, mapped back to the key itself so "Ctrl+Shift+\" stays stable.
fn unshift(c: &str) -> Option<&'static str> {
    Some(match c {
        "|" => "\\",
        "<" => ",",
        ">" => ".",
        "?" => "/",
        ":" => ";",
        "\"" => "'",
        "{" => "[",
        "}" => "]",
        "_" => "-",
        "+" => "=",
        _ => return None,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyLike {
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

/// "Ctrl+Shift+W" for a keydown event, or "" while only modifier keys are held.
pub fn combo_of(e: &KeyLike) -> String {
    if ["Control", "Shift", "Alt", "Meta", "AltGraph"].contains(&e.key.as_str()) {
        return String::new();
    }
    let key = if e.key == " " {
        "Space".to_string()
    } else if e.key.chars().count() == 1 {
        match (e.shift, unshift(&e.key)) {
            (true, Some(k)) => k.to_string(),
            _ => e.key.to_uppercase(),
        }
    } else {
        e.key.clone()
    };
    let mut parts = Vec::new();
    if e.ctrl || e.meta {
        parts.push("Ctrl".to_string());
    }
    if e.alt {
        parts.push("Alt".to_string());
    }
    if e.shift {
        parts.push("Shift".to_string());
    }
    parts.push(key);
    parts.join("+")
}

/// Whether a combo may be a shortcut: without Ctrl or Alt it is typing.
pub fn is_shortcut_combo(combo: &str) -> bool {
    combo.starts_with("Ctrl+") || combo.starts_with("Alt+")
}

/// The action bound to a combo. Combos without Ctrl or Alt are never shortcuts, they are typing.
pub fn action_for(combo: &str, keys: &Keymap) -> Option<ActionId> {
    if combo.is_empty() || !is_shortcut_combo(combo) {
        return None;
    }
    ACTIONS.iter().find(|a| keys.get(a.key).map(String::as_str).unwrap_or(a.combo) == combo).map(|a| a.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(key: &str, ctrl: bool, shift: bool) -> KeyLike {
        KeyLike { key: key.into(), ctrl, shift, ..Default::default() }
    }

    #[test]
    fn names_combos_consistently() {
        assert_eq!(combo_of(&ev("t", true, false)), "Ctrl+T");
        assert_eq!(combo_of(&ev("W", true, true)), "Ctrl+Shift+W");
        assert_eq!(combo_of(&ev("|", true, true)), "Ctrl+Shift+\\");
        assert_eq!(combo_of(&ev("Tab", true, false)), "Ctrl+Tab");
        assert_eq!(combo_of(&ev("Control", true, false)), "");
    }

    #[test]
    fn maps_default_combos_to_actions() {
        let k = default_keys();
        assert_eq!(action_for("Ctrl+T", &k), Some(ActionId::NewGroup));
        assert_eq!(action_for("Ctrl+Shift+\\", &k), Some(ActionId::SplitDown));
        assert_eq!(action_for("Ctrl+F", &k), Some(ActionId::Find));
        assert_eq!(action_for("Ctrl+K", &k), Some(ActionId::Palette));
        assert_eq!(action_for("Ctrl+I", &k), Some(ActionId::Inbox));
        assert_eq!(action_for("Ctrl+Q", &k), None);
    }

    #[test]
    fn honours_rebinding_and_never_fires_on_plain_typing() {
        let mut keys = default_keys();
        keys.insert("newChat".into(), "Alt+N".into());
        assert_eq!(action_for("Alt+N", &keys), Some(ActionId::NewChat));
        assert_eq!(action_for("Ctrl+N", &keys), None);
        keys.insert("newChat".into(), "N".into());
        assert_eq!(action_for("N", &keys), None);
        keys.insert("newChat".into(), "Shift+N".into());
        assert_eq!(action_for("Shift+N", &keys), None);
    }
}
