//! Claude Code settings files: where they are, the permission rules and hooks in them (port of
//! settingsPaths/editPermissionRule in extras.ts and resolveSettings in the SDK).

use anyhow::Result;
use mymux_core::types::SettingsSourceInfo;

/// (source, path) for `user`, `project` and `local`.
pub fn settings_paths(cwd: &str) -> Vec<(String, String)> { let _ = cwd; todo!() }

/// Permission rules and hooks per settings file, as a session in `cwd` would load them; files that do not exist are listed empty.
pub fn settings_info(cwd: &str) -> Vec<SettingsSourceInfo> { let _ = cwd; todo!() }

/// Adds or removes one rule in the permissions.allow/ask/deny list of a settings file.
pub fn edit_permission_rule(cwd: &str, path: &str, list: &str, rule: &str, add: bool) -> Result<()> { let _ = (cwd, path, list, rule, add); todo!() }
