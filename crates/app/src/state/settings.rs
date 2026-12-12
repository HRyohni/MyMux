//! Persisted app settings (`mymux.settings`, same JSON as the Electron app).

use super::folder_defaults::FolderDefaults;
use super::keys::{default_keys, Keymap, ACTIONS};
use crate::storage;
use mymux_core::pie::{default_quick_asks, QuickAsk};
use mymux_core::types::{EffortLevel, McpServers};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A reusable prompt offered from the composer menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// `dark` or `light`.
    pub theme: String,
    /// Interface language (`hr` or `en`); applied at the next start.
    pub language: String,
    /// Zoom factor of the whole UI; this is how the font size is changed.
    pub zoom: f64,
    pub sound: bool,
    pub default_model: String,
    pub default_mode: String,
    /// An effort level or "".
    pub default_effort: String,
    pub keys: Keymap,
    pub prompts: Vec<PromptTemplate>,
    /// Questions of the pie menu behind a long press on Ask mymux.
    pub quick_asks: Vec<QuickAsk>,
    /// MCP servers added in the app; every new session gets them on top of Claude Code's own.
    pub mcp_servers: McpServers,
    /// Defaults of new conversations by working folder (normalized path -> overrides).
    pub folder_defaults: BTreeMap<String, FolderDefaults>,
    /// The first-start walkthrough was seen (or skipped).
    pub onboarded: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            language: "hr".into(),
            zoom: 1.0,
            sound: true,
            default_model: String::new(),
            default_mode: "default".into(),
            default_effort: String::new(),
            keys: default_keys(),
            prompts: vec![],
            quick_asks: default_quick_asks(),
            mcp_servers: McpServers::new(),
            folder_defaults: BTreeMap::new(),
            onboarded: false,
        }
    }
}

const KEY: &str = "mymux.settings";

fn system_lang() -> String {
    let locale = sys_locale::get_locale().unwrap_or_default().to_lowercase();
    if ["hr", "bs", "sr", "sh"].iter().any(|p| locale == *p || locale.starts_with(&format!("{p}-"))) {
        "hr".into()
    } else {
        "en".into()
    }
}

/// Builds the settings from what was saved, field by field, so older or partial JSON still loads.
pub fn from_saved(saved: Option<&Value>, legacy_sound: Option<&str>, system: &str) -> Settings {
    let mut s = Settings::default();
    if let Some(v) = legacy_sound {
        // The sound toggle used to be stored on its own.
        s.sound = v != "0";
    }
    let Some(saved) = saved.and_then(Value::as_object) else {
        s.language = system.into();
        return s;
    };
    let str_of = |k: &str| saved.get(k).and_then(Value::as_str).map(str::to_string);
    if let Some(v) = str_of("theme").filter(|v| v == "dark" || v == "light") {
        s.theme = v;
    }
    if let Some(v) = saved.get("zoom").and_then(Value::as_f64) {
        s.zoom = v;
    }
    if let Some(v) = saved.get("sound").and_then(Value::as_bool) {
        s.sound = v;
    }
    if let Some(v) = str_of("defaultModel") {
        s.default_model = v;
    }
    if let Some(v) = str_of("defaultMode") {
        s.default_mode = v;
    }
    if let Some(v) = str_of("defaultEffort").filter(|v| v.is_empty() || EffortLevel::parse(v).is_some()) {
        s.default_effort = v;
    }
    if let Some(v) = saved.get("prompts").and_then(|v| serde_json::from_value(v.clone()).ok()) {
        s.prompts = v;
    }
    if let Some(v) = saved.get("quickAsks").and_then(|v| serde_json::from_value(v.clone()).ok()) {
        s.quick_asks = v;
    }
    if let Some(v) = saved.get("mcpServers").and_then(|v| serde_json::from_value(v.clone()).ok()) {
        s.mcp_servers = v;
    }
    if let Some(v) = saved.get("folderDefaults").and_then(|v| serde_json::from_value(v.clone()).ok()) {
        s.folder_defaults = v;
    }
    // Settings saved before the walkthrough existed mean the app is not new to this user.
    s.onboarded = saved.get("onboarded").and_then(Value::as_bool).unwrap_or(true);
    // Existing users keep Croatian; a new install follows the system language.
    s.language = str_of("language").filter(|l| l == "hr" || l == "en").unwrap_or_else(|| "hr".into());
    // Saved shortcuts of actions that still exist (removed actions are dropped).
    if let Some(keys) = saved.get("keys").and_then(Value::as_object) {
        for (id, combo) in keys {
            if let (true, Some(c)) = (ACTIONS.iter().any(|a| a.key == id), combo.as_str()) {
                s.keys.insert(id.clone(), c.to_string());
            }
        }
    }
    s
}

pub fn load() -> Settings {
    let saved: Option<Value> = storage::get(KEY).and_then(|t| serde_json::from_str(&t).ok()).filter(|v: &Value| !v.is_null());
    from_saved(saved.as_ref(), storage::get("mymux.sound").as_deref(), &system_lang())
}

pub fn save(s: &Settings) {
    storage::set_json(KEY, s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_installs_follow_the_system_and_start_the_walkthrough() {
        let s = from_saved(None, None, "en");
        assert_eq!((s.language.as_str(), s.onboarded), ("en", false));
    }

    #[test]
    fn old_settings_keep_croatian_and_skip_the_walkthrough() {
        let s = from_saved(Some(&json!({ "theme": "light", "keys": { "newChat": "Alt+N", "gone": "Ctrl+Q" } })), Some("0"), "en");
        assert_eq!((s.language.as_str(), s.onboarded, s.theme.as_str(), s.sound), ("hr", true, "light", false));
        assert_eq!(s.keys.get("newChat").map(String::as_str), Some("Alt+N"));
        assert!(!s.keys.contains_key("gone"));
        assert_eq!(s.keys.get("find").map(String::as_str), Some("Ctrl+F"));
    }

    #[test]
    fn round_trips_through_json() {
        let mut s = Settings { zoom: 1.25, ..Default::default() };
        crate::state::folder_defaults::save_for(&mut s, "C:\\Work", Some("opus"), None, "plan", false, true);
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["quickAsks"][0]["id"], "explain");
        assert_eq!(from_saved(Some(&v), None, "en"), Settings { onboarded: false, ..s });
    }
}
