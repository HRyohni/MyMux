//! Small helpers shared by the store modules.

use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Node's path.resolve: `p` against `base`, with `.` and `..` folded away (no file system access).
pub fn resolve(base: &str, p: &str) -> PathBuf {
    let joined = if Path::new(p).is_absolute() { PathBuf::from(p) } else { Path::new(base).join(p) };
    normalize(&joined)
}

pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// Paths compare without regard to case on Windows, like the file system does.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let (a, b) = (normalize(a), normalize(b));
    if cfg!(windows) {
        a.to_string_lossy().replace('/', "\\").to_lowercase() == b.to_string_lossy().replace('/', "\\").to_lowercase()
    } else {
        a == b
    }
}

/// fs.realpath: the canonical path, without the `\\?\` prefix Windows adds; the input when it does not exist.
pub fn real_path(p: &str) -> String {
    match std::fs::canonicalize(p) {
        Ok(c) => strip_verbatim(&c.to_string_lossy()),
        Err(_) => p.to_string(),
    }
}

pub fn strip_verbatim(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

/// Modification time in Unix milliseconds, rounded like Node's `stats.mtime`.
pub fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| ((d.as_nanos() + 500_000) / 1_000_000) as i64)
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Claude Code's config folder: CLAUDE_CONFIG_DIR like the CLI, else ~/.claude.
pub fn claude_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => home().join(".claude"),
    }
}

/// Where the app keeps its own data: MYMUX_USER_DATA, else the folder Electron used (%APPDATA%\mymux).
pub fn user_data_dir() -> PathBuf {
    match std::env::var_os("MYMUX_USER_DATA") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => dirs::config_dir().unwrap_or_else(home).join("mymux"),
    }
}

/// Scratch space for converted documents and pasted attachments.
pub fn temp_dir(sub: &str) -> PathBuf {
    std::env::temp_dir().join("mymux").join(sub)
}

/// file:// URL of an absolute path.
pub fn file_url(p: &Path) -> String {
    url::Url::from_file_path(p).map(|u| u.to_string()).unwrap_or_else(|_| format!("file:///{}", p.to_string_lossy().replace('\\', "/")))
}

pub fn esc_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// A command without a console window flashing up on Windows.
pub fn command(program: &str) -> tokio::process::Command {
    #[allow(unused_mut)]
    let mut c = tokio::process::Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c.stdin(std::process::Stdio::null());
    c
}

pub fn std_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(std::process::Stdio::null());
    c
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
