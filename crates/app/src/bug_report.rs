//! The app's log file and "Prijavi grešku": everything the app logged (tracing, panics) goes to
//! `<data dir>/logs/mymux.log`; a bug report packs those logs with the version, the system and a
//! safe summary of the settings into a zip under `<data dir>/bug-reports`, shows the zip in Explorer
//! and opens a prefilled GitHub issue on HRyohni/MyMux, where the zip is dragged in.
//!
//! Never packed: credentials, storage.json, MCP server definitions (their env and headers can hold
//! tokens) and conversations.

use anyhow::{Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const REPO_ISSUES: &str = "https://github.com/HRyohni/MyMux/issues/new";
/// The log is rotated to `mymux.1.log` at start once it is bigger than this.
const MAX_LOG: u64 = 4 * 1024 * 1024;
/// At most this much of each log goes into a report (the tail, where the bug is).
const MAX_PACKED: u64 = 8 * 1024 * 1024;

fn log_dir() -> PathBuf {
    crate::storage::data_dir().join("logs")
}

pub fn log_path() -> PathBuf {
    log_dir().join("mymux.log")
}

/// Sends `tracing` output (info and up, plus debug from mymux crates) to the log file.
pub fn init_log() {
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = log_path();
    if std::fs::metadata(&path).map(|m| m.len() > MAX_LOG).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("mymux.1.log"));
    }
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    let filter = tracing_subscriber::filter::Targets::new()
        .with_default(tracing::Level::INFO)
        .with_target("mymux", tracing::Level::DEBUG)
        .with_target("mymux_agent", tracing::Level::DEBUG)
        .with_target("mymux_core", tracing::Level::DEBUG)
        .with_target("mymux_store", tracing::Level::DEBUG);
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let layer = tracing_subscriber::fmt::layer().with_ansi(false).with_target(true).with_writer(Mutex::new(file));
    if tracing_subscriber::registry().with(layer.with_filter(filter)).try_init().is_ok() {
        tracing::info!("mymux {} started ({} {})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    }
}

use tracing_subscriber::Layer as _;

/// What a report says about the machine and the app.
pub fn system_info(s: Option<&crate::state::settings::Settings>) -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let mut out = format!(
        "mymux {}\nOS: {} {} ({})\nexe: {exe}\nvrijeme: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        windows_version(),
        chrono::Local::now().format("%d.%m.%Y %H:%M:%S"),
    );
    if let Some(s) = s {
        let mcp: Vec<&String> = s.mcp_servers.keys().collect();
        out.push_str(&format!(
            "jezik: {}\ntema: {}\nzoom: {}\nmodel: {}\nnačin: {}\nauto-update: {}\nradnika voditelja: {}\nMCP serveri (samo imena): {mcp:?}\n",
            s.language, s.theme, s.zoom, s.default_model, s.default_mode, s.auto_update, s.max_workers
        ));
    }
    out
}

#[cfg(windows)]
fn windows_version() -> String {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("cmd")
        .args(["/c", "ver"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[cfg(not(windows))]
fn windows_version() -> String {
    String::new()
}

/// The last `max` bytes of a file.
fn tail(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len > max {
        f.seek(SeekFrom::Start(len - max)).ok()?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Writes the report zip and returns its path.
pub fn create(description: &str, info: &str) -> Result<PathBuf> {
    tracing::info!("bug report: {}", description.lines().next().unwrap_or(""));
    let data = crate::storage::data_dir();
    let dir = data.join("bug-reports");
    std::fs::create_dir_all(&dir).context("bug-reports folder")?;
    let path = dir.join(format!("mymux-bug-{}.zip", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let file = std::fs::File::create(&path).with_context(|| path.display().to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut add = |name: &str, bytes: &[u8]| -> Result<()> {
        zip.start_file(name, opts)?;
        zip.write_all(bytes)?;
        Ok(())
    };
    let desc = if description.trim().is_empty() { "(bez opisa)" } else { description.trim() };
    add("opis.txt", desc.as_bytes())?;
    add("sustav.txt", info.as_bytes())?;
    for (name, p) in [
        ("logs/mymux.log", log_path()),
        ("logs/mymux.1.log", log_dir().join("mymux.1.log")),
        ("crash.log", data.join("crash.log")),
    ] {
        if let Some(bytes) = tail(&p, MAX_PACKED) {
            add(name, &bytes)?;
        }
    }
    zip.finish()?;
    Ok(path)
}

/// Percent-encodes a query value.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The "new issue" page with the title and body filled in.
pub fn issue_url(description: &str, zip_name: &str) -> String {
    let first = description.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Greška u mymuxu");
    let title: String = first.chars().take(80).collect();
    let desc: String = description.trim().chars().take(1500).collect();
    let body = format!(
        "**Što se dogodilo**\n{}\n\n**Logovi**\nPovuci ovdje `{zip_name}` (Explorer ga je otvorio).\n\n---\nmymux {} · {} {}",
        if desc.is_empty() { "(bez opisa)".into() } else { desc },
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    format!("{REPO_ISSUES}?title={}&body={}&labels=bug", encode(&title), encode(&body))
}

/// Writes the report, shows it in Explorer and opens the issue page. Returns the zip's path.
/// `info` is [`system_info`], taken on the UI thread where the settings live.
pub fn send(description: &str, info: &str) -> Result<PathBuf> {
    let path = create(description, info)?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    #[cfg(windows)]
    {
        crate::browser::os::show_in_folder(&path.to_string_lossy());
        crate::browser::os::open_path(&issue_url(description, &name));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_url_is_encoded() {
        let u = issue_url("Pukne kad kliknem\n& onda ništa", "mymux-bug-1.zip");
        assert!(u.starts_with("https://github.com/HRyohni/MyMux/issues/new?title=Pukne%20kad%20kliknem&body="));
        assert!(!u.contains(' ') && !u.contains('\n'));
        assert!(u.contains("ni%C5%A1ta"));
        assert!(u.contains("mymux-bug-1.zip"));
    }

    #[test]
    fn report_packs_logs_but_no_secrets() {
        let dir = std::env::temp_dir().join(format!("mymux-bug-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::env::set_var("MYMUX_USER_DATA", &dir);
        std::fs::write(dir.join("logs/mymux.log"), "line one
").unwrap();
        std::fs::write(dir.join("crash.log"), "panic here
").unwrap();
        std::fs::write(dir.join("credentials.json"), "secret").unwrap();
        std::fs::write(dir.join("storage.json"), "{}").unwrap();
        let zip_path = create("Pukne", &system_info(None)).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().to_string()).collect();
        names.sort();
        assert_eq!(names, ["crash.log", "logs/mymux.log", "opis.txt", "sustav.txt"]);
        let mut opis = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("opis.txt").unwrap(), &mut opis).unwrap();
        assert_eq!(opis, "Pukne");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_description_gets_a_title() {
        assert!(issue_url("  ", "x.zip").contains("title=Gre%C5%A1ka%20u%20mymuxu"));
    }
}
