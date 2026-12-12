//! Per-folder defaults: model, effort, approval mode, thinking, fast mode and app MCP servers that
//! new conversations in a working folder (or below it) start with, over the global settings.

use super::settings::Settings;
use mymux_core::types::{CreateSessionOptions, EffortLevel, McpServers};
use serde::{Deserialize, Serialize};

/// What one folder overrides; None keeps the global setting.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDefaults {
    /// The folder as the user picked it (the map key is its normalized form).
    pub path: String,
    /// A model alias or id; "" is Claude Code's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// An effort level or "" for Claude Code's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    /// The app-added MCP servers for this folder instead of the global ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<McpServers>,
}

/// Map key of a folder: separators unified, no trailing slash, case folded (Windows paths).
pub fn folder_key(path: &str) -> String {
    path.trim().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// The defaults of the folder itself or of its nearest parent that has some.
pub fn folder_entry<'a>(s: &'a Settings, cwd: &str) -> Option<&'a FolderDefaults> {
    let key = folder_key(cwd);
    s.folder_defaults
        .iter()
        .filter(|(k, _)| !k.is_empty() && (key == **k || key.starts_with(&format!("{k}/"))))
        .max_by_key(|(k, _)| k.len())
        .map(|(_, v)| v)
}

/// What a new conversation in `cwd` starts with.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub model: Option<String>,
    pub effort: Option<EffortLevel>,
    pub mode: String,
    pub thinking_off: bool,
    pub fast_mode: Option<bool>,
    pub mcp_servers: McpServers,
}

pub fn resolve(s: &Settings, cwd: &str) -> Resolved {
    let f = folder_entry(s, cwd);
    let model = f.and_then(|f| f.model.clone()).unwrap_or_else(|| s.default_model.clone());
    let effort = f.and_then(|f| f.effort.clone()).unwrap_or_else(|| s.default_effort.clone());
    Resolved {
        model: Some(model).filter(|m| !m.is_empty()),
        effort: EffortLevel::parse(&effort),
        mode: f.and_then(|f| f.mode.clone()).unwrap_or_else(|| s.default_mode.clone()),
        thinking_off: f.and_then(|f| f.thinking).is_some_and(|on| !on),
        fast_mode: f.and_then(|f| f.fast_mode),
        mcp_servers: f.and_then(|f| f.mcp_servers.clone()).unwrap_or_else(|| s.mcp_servers.clone()),
    }
}

/// Session options for a new conversation in `cwd`.
pub fn options_for(s: &Settings, cwd: &str) -> CreateSessionOptions {
    let r = resolve(s, cwd);
    CreateSessionOptions {
        cwd: cwd.to_string(),
        permission_mode: Some(r.mode),
        model: r.model,
        effort: r.effort,
        mcp_servers: Some(r.mcp_servers),
        thinking_off: r.thinking_off,
        fast_mode: r.fast_mode,
        ..Default::default()
    }
}

/// Stores what a conversation uses now as its folder's defaults, keeping the folder's MCP choice.
pub fn save_for(s: &mut Settings, cwd: &str, model: Option<&str>, effort: Option<EffortLevel>, mode: &str, thinking: bool, fast_mode: bool) {
    let key = folder_key(cwd);
    let mcp_servers = s.folder_defaults.get(&key).and_then(|f| f.mcp_servers.clone());
    s.folder_defaults.insert(
        key,
        FolderDefaults {
            path: cwd.trim().trim_end_matches(['\\', '/']).to_string(),
            model: Some(model.unwrap_or("").to_string()),
            effort: Some(effort.map(|e| e.as_str().to_string()).unwrap_or_default()),
            mode: Some(mode.to_string()),
            thinking: Some(thinking),
            fast_mode: Some(fast_mode),
            mcp_servers,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use mymux_core::types::McpServerSpec;

    fn settings() -> Settings {
        Settings { default_model: "sonnet".into(), default_mode: "default".into(), default_effort: "high".into(), ..Default::default() }
    }

    #[test]
    fn falls_back_to_the_global_settings() {
        let r = resolve(&settings(), "C:/p");
        assert_eq!((r.model.as_deref(), r.effort, r.mode.as_str(), r.thinking_off, r.fast_mode), (Some("sonnet"), Some(EffortLevel::High), "default", false, None));
    }

    #[test]
    fn the_nearest_folder_wins_and_unset_fields_stay_global() {
        let mut s = settings();
        save_for(&mut s, "C:\\Work\\", Some("opus"), None, "plan", false, true);
        s.folder_defaults.insert(folder_key("C:/Work/app"), FolderDefaults { path: "C:/Work/app".into(), mode: Some("acceptEdits".into()), ..Default::default() });
        let r = resolve(&s, "c:/work");
        assert_eq!((r.model.as_deref(), r.effort, r.mode.as_str(), r.thinking_off, r.fast_mode), (Some("opus"), None, "plan", true, Some(true)));
        let r = resolve(&s, "C:\\Work\\app\\src");
        assert_eq!((r.model.as_deref(), r.mode.as_str(), r.fast_mode), (Some("sonnet"), "acceptEdits", None));
        assert_eq!(resolve(&s, "C:/Workshop").mode, "default");
    }

    #[test]
    fn a_folder_can_have_its_own_mcp_servers() {
        let mut s = settings();
        s.mcp_servers.insert("global".into(), McpServerSpec::Http { url: "https://g".into() });
        save_for(&mut s, "C:/p", None, None, "default", true, false);
        assert_eq!(options_for(&s, "C:/p").mcp_servers.unwrap().keys().collect::<Vec<_>>(), ["global"]);
        s.folder_defaults.get_mut("c:/p").unwrap().mcp_servers = Some(McpServers::new());
        // Saving again from a conversation keeps the folder's own MCP choice.
        save_for(&mut s, "C:/p", Some("haiku"), Some(EffortLevel::Low), "default", true, false);
        let o = options_for(&s, "C:/p");
        assert!(o.mcp_servers.unwrap().is_empty());
        assert_eq!((o.model.as_deref(), o.effort), (Some("haiku"), Some(EffortLevel::Low)));
    }
}
