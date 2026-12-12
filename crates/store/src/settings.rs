//! Claude Code settings files: where they are, the permission rules and hooks in them (port of
//! settingsPaths/editPermissionRule in extras.ts and resolveSettings in the SDK).

use crate::util;
use anyhow::{bail, Result};
use mymux_core::t;
use mymux_core::types::{HookInfo, SettingsSourceInfo};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// (source, path) for `user`, `project` and `local`.
pub fn settings_paths(cwd: &str) -> Vec<(String, String)> {
    paths_with(&util::claude_dir(), cwd)
}

fn paths_with(claude: &Path, cwd: &str) -> Vec<(String, String)> {
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let dot = Path::new(cwd).join(".claude");
    vec![
        ("user".into(), s(claude.join("settings.json"))),
        ("project".into(), s(dot.join("settings.json"))),
        ("local".into(), s(dot.join("settings.local.json"))),
    ]
}

/// Settings an administrator installed for every user of this machine.
fn managed_path() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(PathBuf::from(r"C:\Program Files\ClaudeCode\managed-settings.json"))
    } else if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json"))
    } else {
        Some(PathBuf::from("/etc/claude-code/managed-settings.json"))
    }
}

fn read_settings(path: &Path) -> Option<Map<String, Value>> {
    match serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn source_info(source: &str, path: Option<String>, settings: &Map<String, Value>) -> SettingsSourceInfo {
    let perms = settings.get("permissions");
    let mut hooks = Vec::new();
    for (event, matchers) in settings.get("hooks").and_then(Value::as_object).into_iter().flatten() {
        for m in matchers.as_array().into_iter().flatten() {
            let matcher = m.get("matcher").and_then(Value::as_str).map(String::from);
            for h in m.get("hooks").and_then(Value::as_array).into_iter().flatten() {
                let field = |k: &str| h.get(k).and_then(Value::as_str);
                let command = field("command").or(field("prompt")).or(field("url")).or(field("type")).unwrap_or_default();
                hooks.push(HookInfo { event: event.clone(), matcher: matcher.clone(), command: command.into() });
            }
        }
    }
    SettingsSourceInfo {
        source: source.into(),
        path,
        allow: strings(perms.and_then(|p| p.get("allow"))),
        deny: strings(perms.and_then(|p| p.get("deny"))),
        ask: strings(perms.and_then(|p| p.get("ask"))),
        default_mode: perms.and_then(|p| p.get("defaultMode")).and_then(Value::as_str).map(String::from),
        hooks,
    }
}

/// Permission rules and hooks per settings file, as a session in `cwd` would load them; files that do not exist are listed empty.
pub fn settings_info(cwd: &str) -> Vec<SettingsSourceInfo> {
    info_with(&util::claude_dir(), cwd, managed_path().as_deref())
}

fn info_with(claude: &Path, cwd: &str, managed: Option<&Path>) -> Vec<SettingsSourceInfo> {
    let paths = paths_with(claude, cwd);
    let mut out: Vec<SettingsSourceInfo> = Vec::new();
    for (source, path) in &paths {
        if let Some(s) = read_settings(Path::new(path)) {
            out.push(source_info(source, Some(path.clone()), &s));
        }
    }
    if let Some(s) = managed.and_then(read_settings) {
        out.push(source_info("managed", None, &s));
    }
    // Files that do not exist yet are listed too, so a first rule can be written to them.
    for (source, path) in paths {
        if !out.iter().any(|s| s.source == source) {
            out.push(SettingsSourceInfo { source, path: Some(path), allow: vec![], deny: vec![], ask: vec![], default_mode: None, hooks: vec![] });
        }
    }
    out
}

/// Adds or removes one rule in the permissions.allow/ask/deny list of a settings file.
/// Only the user, project and local settings files of `cwd` can be edited, and everything else in the file is left as it was.
pub fn edit_permission_rule(cwd: &str, path: &str, list: &str, rule: &str, add: bool) -> Result<()> {
    edit_with(&util::claude_dir(), cwd, path, list, rule, add)
}

fn edit_with(claude: &Path, cwd: &str, path: &str, list: &str, rule: &str, add: bool) -> Result<()> {
    let value = rule.trim();
    if value.is_empty() {
        bail!(t("Pravilo je prazno"));
    }
    if !["allow", "ask", "deny"].contains(&list) {
        bail!("unknown permission list: {list}");
    }
    if !paths_with(claude, cwd).iter().any(|(_, p)| util::same_path(Path::new(p), Path::new(path))) {
        bail!(t("Ova datoteka postavki se ne može uređivati iz aplikacije"));
    }
    let mut json = Map::new();
    if Path::new(path).exists() {
        let text = std::fs::read_to_string(path)?;
        match serde_json::from_str(&text) {
            Ok(Value::Object(m)) => json = m,
            _ => bail!(t("Datoteka postavki nije ispravan JSON; uredi je ručno")),
        }
    }
    let mut perms = match json.get("permissions") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let mut cur = strings(perms.get(list));
    if add {
        if !cur.iter().any(|r| r == value) {
            cur.push(value.into());
        }
    } else {
        cur.retain(|r| r != value);
    }
    // An emptied list is removed rather than left behind as [].
    if cur.is_empty() {
        perms.shift_remove(list);
    } else {
        perms.insert(list.into(), cur.into());
    }
    json.insert("permissions".into(), Value::Object(perms));
    if let Some(dir) = Path::new(path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&json)? + "\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_rules_and_hooks_and_lists_missing_files() {
        let claude = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let cwd_s = cwd.path().to_str().unwrap();
        std::fs::create_dir(cwd.path().join(".claude")).unwrap();
        let settings = json!({
            "permissions": { "allow": ["Bash(git:*)"], "deny": ["Read(.env)"], "defaultMode": "acceptEdits" },
            "hooks": { "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": "echo hi" }] }], "Stop": [{ "hooks": [{ "type": "prompt", "prompt": "ok?" }] }] }
        });
        std::fs::write(cwd.path().join(".claude/settings.json"), settings.to_string()).unwrap();
        let info = info_with(claude.path(), cwd_s, None);
        let sources: Vec<_> = info.iter().map(|s| s.source.as_str()).collect();
        assert_eq!(sources, ["project", "user", "local"]);
        let p = &info[0];
        assert_eq!((p.allow.clone(), p.deny.clone(), p.default_mode.as_deref()), (vec!["Bash(git:*)".to_string()], vec!["Read(.env)".to_string()], Some("acceptEdits")));
        assert_eq!(p.hooks[0], HookInfo { event: "PreToolUse".into(), matcher: Some("Bash".into()), command: "echo hi".into() });
        assert_eq!(p.hooks[1].command, "ok?");
        assert!(info[1].path.as_deref().unwrap().ends_with("settings.json") && info[1].allow.is_empty());
    }

    #[test]
    fn edits_one_rule_and_keeps_the_rest() {
        let claude = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let cwd_s = cwd.path().to_str().unwrap();
        let local = cwd.path().join(".claude/settings.local.json").to_string_lossy().into_owned();
        edit_with(claude.path(), cwd_s, &local, "allow", "Bash(ls)", true).unwrap();
        edit_with(claude.path(), cwd_s, &local, "allow", " Bash(ls) ", true).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&local).unwrap()).unwrap();
        assert_eq!(v, json!({ "permissions": { "allow": ["Bash(ls)"] } }));

        let user = claude.path().join("settings.json");
        std::fs::write(&user, r#"{"model":"opus","permissions":{"deny":["X"],"allow":["Y"]},"z":1}"#).unwrap();
        let user = user.to_string_lossy().into_owned();
        edit_with(claude.path(), cwd_s, &user, "deny", "X", false).unwrap();
        let text = std::fs::read_to_string(&user).unwrap();
        assert_eq!(text, "{\n  \"model\": \"opus\",\n  \"permissions\": {\n    \"allow\": [\n      \"Y\"\n    ]\n  },\n  \"z\": 1\n}\n");

        let other = cwd.path().join("other.json").to_string_lossy().into_owned();
        assert!(edit_with(claude.path(), cwd_s, &other, "allow", "Y", true).is_err());
        assert!(edit_with(claude.path(), cwd_s, &local, "allow", "  ", true).is_err());
        std::fs::write(&local, "{ broken").unwrap();
        assert!(edit_with(claude.path(), cwd_s, &local, "allow", "Y", true).is_err());
    }
}
