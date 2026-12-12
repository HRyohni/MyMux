//! Updates of the Rust build from the GitHub releases of HRyohni/MyMux: a release qualifies when it
//! has the asset [`ASSET`] (a zip of mymux.exe and WebView2Loader.dll, see scripts/release-rust.ps1),
//! optionally with `<asset>.sha256` next to it. The zip is downloaded and unpacked into
//! `<exe dir>/mymux-update`; at quit (or "Restart now") the running files are renamed to `.old`,
//! the new ones moved in, and the `.old` files are deleted at the next start.

use crate::runtime::{post, UiMsg};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The release asset of the Windows x64 Rust build.
pub const ASSET: &str = "mymux-rust-x64.zip";
const FEED: &str = "https://api.github.com/repos/HRyohni/MyMux/releases?per_page=20";
const STAGE_DIR: &str = "mymux-update";
const READY_FILE: &str = "ready.json";

/// What the updater is doing, for the settings and toasts.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Idle,
    /// Dev runs and installs whose folder can't be written don't update themselves.
    Unsupported(String),
    Checking,
    UpToDate,
    /// A newer release (version, release page); not downloaded because auto-update is off.
    Available(String, String),
    Downloading(String, u8),
    /// Staged; applied at quit or on restart.
    Ready(String),
    Failed(String),
}

/// A release that can be installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub url: String,
    pub size: u64,
    pub sha256_url: Option<String>,
}

pub fn version_key(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split(['.', '-']).map(|p| p.parse().unwrap_or(0)).take(3).collect()
}

/// The newest published release above `current` that has the Rust asset.
pub fn select_release(feed: &Value, current: &str) -> Option<Release> {
    feed.as_array()?
        .iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false) && !r["prerelease"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            let assets = r["assets"].as_array()?;
            let asset = assets.iter().find(|a| a["name"] == ASSET)?;
            let sha = assets.iter().find(|a| a["name"].as_str() == Some(&format!("{ASSET}.sha256"))).and_then(|a| a["browser_download_url"].as_str());
            Some(Release {
                version: tag.trim_start_matches('v').to_string(),
                page: r["html_url"].as_str().unwrap_or_default().to_string(),
                url: asset["browser_download_url"].as_str()?.to_string(),
                size: asset["size"].as_u64()?,
                sha256_url: sha.map(str::to_string),
            })
        })
        .filter(|r| version_key(&r.version) > version_key(current))
        .max_by(|a, b| version_key(&a.version).cmp(&version_key(&b.version)))
}

/// The hex digest in a `.sha256` file (`<hex>` or `<hex>  <name>`).
pub fn parse_sha256(text: &str) -> Option<String> {
    let h = text.split_whitespace().next()?.to_ascii_lowercase();
    (h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).then_some(h)
}

/// What is staged: the version and the files to move into the exe's folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Staged {
    pub version: String,
    pub files: Vec<String>,
}

/// One rename of the swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// The renames that put the staged files in place: each existing file aside to `.old` first, then the new one in.
pub fn plan_swap(app_dir: &Path, stage: &Path, staged: &Staged, exists: impl Fn(&Path) -> bool) -> Vec<Move> {
    let mut aside = Vec::new();
    let mut place = Vec::new();
    for f in &staged.files {
        let target = app_dir.join(f);
        if exists(&target) {
            aside.push(Move { from: target.clone(), to: old_path(&target) });
        }
        place.push(Move { from: stage.join(&staged.version).join(f), to: target });
    }
    aside.into_iter().chain(place).collect()
}

fn old_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// Runs the renames, undoing the ones done if one fails. A running exe can be renamed, not overwritten.
pub fn apply_swap(moves: &[Move]) -> Result<()> {
    for (i, m) in moves.iter().enumerate() {
        if m.to.extension().is_some_and(|e| e == "old") && m.to.exists() {
            let _ = std::fs::remove_file(&m.to);
        }
        if let Err(e) = std::fs::rename(&m.from, &m.to) {
            for done in moves[..i].iter().rev() {
                let _ = std::fs::rename(&done.to, &done.from);
            }
            return Err(e).with_context(|| format!("{} -> {}", m.from.display(), m.to.display()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------

/// The exe as it was started (after a swap `current_exe` may name the `.old` file).
fn exe() -> Option<&'static PathBuf> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| std::env::current_exe().ok()).as_ref()
}

fn app_dir() -> Option<PathBuf> {
    exe()?.parent().map(Path::to_path_buf)
}

fn stage_dir() -> Option<PathBuf> {
    Some(app_dir()?.join(STAGE_DIR))
}

/// A test feed (MYMUX_UPDATE_FEED) also enables the updater in dev builds.
fn feed_url() -> Option<String> {
    if let Some(f) = std::env::var("MYMUX_UPDATE_FEED").ok().filter(|f| !f.is_empty()) {
        return Some(f);
    }
    (!cfg!(debug_assertions) && std::env::var_os("MYMUX_NO_UPDATE").is_none()).then(|| FEED.to_string())
}

static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
static BUSY: AtomicBool = AtomicBool::new(false);
static AUTO: AtomicBool = AtomicBool::new(true);

fn set_status(s: Status) {
    *STATUS.lock().unwrap() = s.clone();
    post(UiMsg::Update(s));
}

pub fn status() -> Status {
    STATUS.lock().unwrap().clone()
}

pub fn set_auto(on: bool) {
    AUTO.store(on, Ordering::SeqCst);
}

fn read_staged() -> Option<Staged> {
    let text = std::fs::read_to_string(stage_dir()?.join(READY_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

/// At start: deletes the `.old` files of the last swap and a staged update that is not newer,
/// then checks now and every six hours.
pub fn start() {
    let Some(dir) = app_dir() else { return };
    if feed_url().is_none() {
        *STATUS.lock().unwrap() = Status::Unsupported(mymux_core::t("Ažuriranje radi samo u izdanoj verziji."));
        return;
    }
    std::thread::spawn(move || {
        // The previous process may still be exiting.
        for _ in 0..10 {
            let left: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "old")).collect();
            if left.into_iter().filter(|p| std::fs::remove_file(p).is_err()).count() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        match read_staged() {
            Some(s) if version_key(&s.version) > version_key(env!("CARGO_PKG_VERSION")) => set_status(Status::Ready(s.version)),
            _ => {
                if let Some(stage) = stage_dir() {
                    let _ = std::fs::remove_dir_all(stage);
                }
            }
        }
        loop {
            check(false);
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}

/// Looks for a newer release; downloads it when auto-update is on or the user asked (`manual`).
pub fn check(manual: bool) {
    let Some(feed) = feed_url() else { return };
    if matches!(status(), Status::Ready(_)) || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let run = move || -> Result<()> {
        if manual {
            set_status(Status::Checking);
        }
        let agent = agent();
        let body = agent.get(&feed).header("Accept", "application/vnd.github+json").call()?.body_mut().read_to_string()?;
        let v: Value = serde_json::from_str(&body)?;
        let Some(rel) = select_release(&v, env!("CARGO_PKG_VERSION")) else {
            set_status(Status::UpToDate);
            return Ok(());
        };
        if !manual && !AUTO.load(Ordering::SeqCst) {
            set_status(Status::Available(rel.version.clone(), rel.page.clone()));
            return Ok(());
        }
        install(&agent, &rel)?;
        set_status(Status::Ready(rel.version));
        Ok(())
    };
    std::thread::spawn(move || {
        if let Err(e) = run() {
            tracing::warn!("update failed: {e:#}");
            set_status(Status::Failed(format!("{e:#}")));
        }
        BUSY.store(false, Ordering::SeqCst);
    });
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(600))).user_agent("mymux").build().into()
}

/// Downloads, verifies and unpacks a release into the staging folder.
fn install(agent: &ureq::Agent, rel: &Release) -> Result<()> {
    let stage = stage_dir().ok_or_else(|| anyhow!("no app folder"))?;
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).context(mymux_core::t("Mapa aplikacije nije zapisiva"))?;
    let expected_sha = match &rel.sha256_url {
        Some(u) => Some(parse_sha256(&agent.get(u).call()?.body_mut().read_to_string()?).ok_or_else(|| anyhow!("bad .sha256 file"))?),
        None => None,
    };
    let zip_path = stage.join(ASSET);
    let mut resp = agent.get(&rel.url).call()?;
    let mut reader = resp.body_mut().with_config().limit(rel.size + 1).reader();
    let mut file = std::fs::File::create(&zip_path)?;
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let (mut got, mut shown) = (0u64, 0u8);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        sha2::Digest::update(&mut hasher, &buf[..n]);
        got += n as u64;
        let pct = (got * 100 / rel.size.max(1)).min(100) as u8;
        if pct >= shown + 5 {
            shown = pct;
            set_status(Status::Downloading(rel.version.clone(), pct));
        }
    }
    drop(file);
    ensure!(got == rel.size, "downloaded {got} of {} bytes", rel.size);
    if let Some(want) = expected_sha {
        let have: String = sha2::Digest::finalize(hasher).iter().map(|b| format!("{b:02x}")).collect();
        ensure!(have == want, "SHA-256 mismatch");
    }
    let files = unpack(&zip_path, &stage.join(&rel.version))?;
    let _ = std::fs::remove_file(&zip_path);
    std::fs::write(stage.join(READY_FILE), serde_json::to_string(&Staged { version: rel.version.clone(), files })?)?;
    Ok(())
}

/// Unpacks the files at the zip's top level; it must contain mymux.exe.
fn unpack(zip_path: &Path, to: &Path) -> Result<Vec<String>> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(zip_path)?)?;
    std::fs::create_dir_all(to)?;
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(name) = entry.enclosed_name() else { continue };
        if entry.is_dir() || name.components().count() != 1 {
            continue;
        }
        let name = name.to_string_lossy().into_owned();
        std::io::copy(&mut entry, &mut std::fs::File::create(to.join(&name))?)?;
        files.push(name);
    }
    if !files.iter().any(|f| f.eq_ignore_ascii_case("mymux.exe")) {
        bail!("{ASSET} has no mymux.exe");
    }
    Ok(files)
}

/// Puts a staged update in place (at quit); with `relaunch` starts the new version. True when swapped.
pub fn apply_staged(relaunch: bool) -> bool {
    let (Some(staged), Some(dir), Some(stage), Some(exe)) = (read_staged(), app_dir(), stage_dir(), exe()) else { return false };
    let moves = plan_swap(&dir, &stage, &staged, |p| p.exists());
    if let Err(e) = apply_swap(&moves) {
        tracing::warn!("update not applied: {e:#}");
        return false;
    }
    let _ = std::fs::remove_dir_all(&stage);
    if relaunch {
        crate::platform::release_instance_lock();
        let _ = std::process::Command::new(exe).args(std::env::args().skip(1)).env("MYMUX_RELAUNCH", "1").spawn();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rel(tag: &str, assets: Value) -> Value {
        json!({ "tag_name": tag, "html_url": format!("https://github.com/HRyohni/MyMux/releases/tag/{tag}"), "draft": false, "prerelease": false, "assets": assets })
    }

    fn asset(name: &str, size: u64) -> Value {
        json!({ "name": name, "size": size, "browser_download_url": format!("https://dl/{name}") })
    }

    #[test]
    fn compares_release_versions() {
        assert!(version_key("v0.10.0") > version_key("0.4.0"));
        assert!(version_key("0.4.0") == version_key("v0.4.0"));
    }

    #[test]
    fn picks_the_newest_release_with_the_rust_asset() {
        let mut draft = rel("v0.8.0", json!([asset(ASSET, 8)]));
        draft["draft"] = json!(true);
        let feed = json!([
            rel("v0.9.0", json!([asset("mymux-Setup-0.9.0.exe", 1)])),
            rel("v0.6.0", json!([asset(ASSET, 10), asset(&format!("{ASSET}.sha256"), 80)])),
            rel("v0.5.0", json!([asset(ASSET, 9)])),
            draft,
            rel("v0.3.0", json!([asset(ASSET, 3)])),
        ]);
        let r = select_release(&feed, "0.4.0").unwrap();
        assert_eq!((r.version.as_str(), r.size), ("0.6.0", 10));
        assert_eq!(r.url, format!("https://dl/{ASSET}"));
        assert_eq!(r.sha256_url, Some(format!("https://dl/{ASSET}.sha256")));
        assert_eq!(select_release(&feed, "0.6.0"), None);
        assert_eq!(select_release(&json!({"message": "rate limited"}), "0.1.0"), None);
    }

    #[test]
    fn reads_sha256_files() {
        let h = "A".repeat(64);
        assert_eq!(parse_sha256(&format!("{h}  {ASSET}\n")), Some(h.to_lowercase()));
        assert_eq!(parse_sha256("abc"), None);
    }

    #[test]
    fn plans_old_files_aside_before_moving_new_ones_in() {
        let staged = Staged { version: "0.5.0".into(), files: vec!["mymux.exe".into(), "WebView2Loader.dll".into(), "new.txt".into()] };
        let (app, stage) = (Path::new("C:/app"), Path::new("C:/app/mymux-update"));
        let moves = plan_swap(app, stage, &staged, |p| !p.ends_with("new.txt"));
        let pairs: Vec<(String, String)> = moves.iter().map(|m| (m.from.display().to_string().replace('\\', "/"), m.to.display().to_string().replace('\\', "/"))).collect();
        assert_eq!(
            pairs,
            [
                ("C:/app/mymux.exe", "C:/app/mymux.exe.old"),
                ("C:/app/WebView2Loader.dll", "C:/app/WebView2Loader.dll.old"),
                ("C:/app/mymux-update/0.5.0/mymux.exe", "C:/app/mymux.exe"),
                ("C:/app/mymux-update/0.5.0/WebView2Loader.dll", "C:/app/WebView2Loader.dll"),
                ("C:/app/mymux-update/0.5.0/new.txt", "C:/app/new.txt"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
    }

    #[test]
    fn swaps_files_and_rolls_back_on_failure() {
        let root = std::env::temp_dir().join(format!("mymux-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let stage = root.join(STAGE_DIR);
        std::fs::create_dir_all(stage.join("1.0.0")).unwrap();
        std::fs::write(root.join("mymux.exe"), "old").unwrap();
        std::fs::write(root.join("mymux.exe.old"), "older").unwrap();
        std::fs::write(stage.join("1.0.0/mymux.exe"), "new").unwrap();
        let staged = Staged { version: "1.0.0".into(), files: vec!["mymux.exe".into()] };
        apply_swap(&plan_swap(&root, &stage, &staged, |p| p.exists())).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("mymux.exe")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(root.join("mymux.exe.old")).unwrap(), "old");

        // A missing staged file undoes the renames already done.
        std::fs::write(stage.join("1.0.0/mymux.exe"), "newer").unwrap();
        let staged = Staged { version: "1.0.0".into(), files: vec!["mymux.exe".into(), "gone.dll".into()] };
        assert!(apply_swap(&plan_swap(&root, &stage, &staged, |p| p.exists())).is_err());
        assert_eq!(std::fs::read_to_string(root.join("mymux.exe")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(stage.join("1.0.0/mymux.exe")).unwrap(), "newer");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unpacks_top_level_files_only() {
        let root = std::env::temp_dir().join(format!("mymux-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let zp = root.join(ASSET);
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
        for (name, body) in [("mymux.exe", "exe"), ("WebView2Loader.dll", "dll"), ("sub/x.txt", "x")] {
            w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        let files = unpack(&zp, &root.join("out")).unwrap();
        assert_eq!(files, ["mymux.exe", "WebView2Loader.dll"]);
        assert_eq!(std::fs::read_to_string(root.join("out/mymux.exe")).unwrap(), "exe");
        let _ = std::fs::remove_dir_all(&root);
    }
}
