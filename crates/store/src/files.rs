//! Project files: fuzzy search, text read/write with conflict checks, path resolution, temp blobs (port of src/main/files.ts).

use crate::util::{self, resolve};
use anyhow::{bail, Context, Result};
use base64::Engine;
use mymux_core::fuzzy::rank_files;
use mymux_core::t;
use mymux_core::types::{DirEntry, TextFile};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SKIP_DIRS: &[&str] = &[".git", "node_modules", "dist", "out", "build", "target", ".next", ".venv", "venv", "__pycache__", ".cache", ".idea", ".vs"];
const MAX_FILES: usize = 40000;
const CACHE_TTL: Duration = Duration::from_secs(20);
const MAX_EDITABLE: u64 = 2 * 1024 * 1024;

type Listing = Arc<Vec<String>>;

fn cache() -> &'static Mutex<HashMap<String, (Instant, Listing)>> {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, (Instant, Listing)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Tracked and untracked-but-not-ignored files, so .gitignore is respected.
async fn git_files(cwd: &str) -> Option<Vec<String>> {
    let out = util::command("git").args(["ls-files", "-co", "--exclude-standard"]).current_dir(cwd).output().await.ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).split('\n').filter(|l| !l.is_empty()).take(MAX_FILES).map(String::from).collect())
}

fn walk(cwd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue = VecDeque::from([String::new()]);
    while let Some(rel) = queue.pop_front() {
        if out.len() >= MAX_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(Path::new(cwd).join(&rel)) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    queue.push_back(p);
                }
            } else if ft.is_file() {
                out.push(p);
            }
        }
    }
    out
}

async fn list_files(cwd: &str) -> Listing {
    if let Some((at, files)) = cache().lock().unwrap().get(cwd) {
        if at.elapsed() < CACHE_TTL {
            return files.clone();
        }
    }
    let git = if Path::new(cwd).join(".git").exists() { git_files(cwd).await } else { None };
    let files = match git {
        Some(f) => f,
        None => {
            let dir = cwd.to_string();
            tokio::task::spawn_blocking(move || walk(&dir)).await.unwrap_or_default()
        }
    };
    let files = Arc::new(files);
    cache().lock().unwrap().insert(cwd.to_string(), (Instant::now(), files.clone()));
    files
}

/// Paths relative to `cwd` that best match `query` (git ls-files when possible, else a walk; cached briefly).
pub async fn search_files(cwd: &str, query: &str) -> Result<Vec<String>> {
    Ok(rank_files(&list_files(cwd).await, query, 30))
}

/// Errors for binary or very large files, which the browser panel shows instead.
pub async fn read_text_file(cwd: &str, path: &str) -> Result<TextFile> {
    let abs = resolve(cwd, path);
    let meta = tokio::fs::metadata(&abs).await.with_context(|| abs.display().to_string())?;
    if meta.len() > MAX_EDITABLE {
        bail!(t("Datoteka je prevelika za editor"));
    }
    let data = tokio::fs::read(&abs).await?;
    if data[..data.len().min(8000)].contains(&0) {
        bail!(t("Datoteka nije tekstualna"));
    }
    Ok(TextFile { path: abs.to_string_lossy().into_owned(), content: String::from_utf8_lossy(&data).into_owned(), mtime: util::mtime_ms(&meta) })
}

/// Returns the new mtime. Errors with a message starting `CONFLICT` if the file changed since `expected_mtime`; None overwrites.
pub async fn write_text_file(path: &str, content: &str, expected_mtime: Option<i64>) -> Result<i64> {
    if let Some(expected) = expected_mtime {
        if file_mtime(path).await != Some(expected) {
            bail!("CONFLICT");
        }
    }
    tokio::fs::write(path, content).await?;
    Ok(util::mtime_ms(&tokio::fs::metadata(path).await?))
}

/// None when the file is gone.
pub async fn file_mtime(path: &str) -> Option<i64> {
    tokio::fs::metadata(path).await.ok().map(|m| util::mtime_ms(&m))
}

/// Where `path` exists: as given if absolute, else under one of `bases` or `cwd`. Returns (absolute path, is_dir).
pub async fn resolve_existing(cwd: &str, bases: &[String], path: &str) -> Option<(String, bool)> {
    let trimmed = path.trim();
    let p = match trimmed.strip_prefix('~') {
        Some(rest) if rest.starts_with(['/', '\\']) => format!("{}{rest}", util::home().display()),
        _ => trimmed.to_string(),
    };
    let tries: Vec<PathBuf> = if Path::new(&p).is_absolute() {
        vec![PathBuf::from(&p)]
    } else {
        bases.iter().map(String::as_str).chain([cwd]).filter(|b| !b.is_empty()).map(|b| resolve(b, &p)).collect()
    };
    for abs in tries {
        if let Ok(m) = tokio::fs::metadata(&abs).await {
            return Some((abs.to_string_lossy().into_owned(), m.is_dir()));
        }
    }
    None
}

/// Stores a pasted/dropped blob that has no path on disk and returns where it was written.
pub async fn save_temp_file(name: &str, base64: &str) -> Result<String> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = util::temp_dir("attachments").join(&id[..8]);
    tokio::fs::create_dir_all(&dir).await?;
    let base = Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty());
    let file = dir.join(base.unwrap_or_else(|| "prilog".into()));
    let data = base64::engine::general_purpose::STANDARD.decode(base64.trim()).context("base64")?;
    tokio::fs::write(&file, data).await?;
    Ok(file.to_string_lossy().into_owned())
}

/// Entries of `cwd/rel`, directories first (port of listDir in extras.ts).
pub async fn list_dir(cwd: &str, rel: &str) -> Result<Vec<DirEntry>> {
    let root = resolve(cwd, ".");
    let dir = resolve(cwd, rel);
    if !dir.starts_with(&root) {
        bail!(t("Mapa je izvan radne mape"));
    }
    let mut rd = tokio::fs::read_dir(&dir).await?;
    let mut out = Vec::new();
    while let Some(e) = rd.next_entry().await? {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type().await else { continue };
        if name != ".git" && (ft.is_dir() || ft.is_file()) {
            out.push(DirEntry { name, dir: ft.is_dir() });
        }
    }
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| locale_cmp(&a.name, &b.name)));
    Ok(out)
}

/// Close to localeCompare: letters before case, so "a" < "b" < "B" < "c".
pub(crate) fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_writes_and_detects_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hej").unwrap();
        std::fs::write(dir.path().join("bin"), [1u8, 0, 2]).unwrap();
        let f = read_text_file(cwd, "a.txt").await.unwrap();
        assert_eq!(f.content, "hej");
        assert!(read_text_file(cwd, "bin").await.is_err());
        let m = write_text_file(&f.path, "novo", Some(f.mtime)).await.unwrap();
        assert_eq!(file_mtime(&f.path).await, Some(m));
        let err = write_text_file(&f.path, "x", Some(m - 5000)).await.unwrap_err();
        assert!(err.to_string().starts_with("CONFLICT"));
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), "novo");
    }

    #[tokio::test]
    async fn lists_folders_first_and_stays_inside() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        std::fs::create_dir_all(dir.path().join("zeta/sub")).unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join("B.md"), "").unwrap();
        std::fs::write(dir.path().join("a.md"), "").unwrap();
        let names: Vec<_> = list_dir(cwd, "").await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["zeta", "a.md", "B.md"]);
        assert_eq!(list_dir(cwd, "zeta").await.unwrap()[0].name, "sub");
        assert!(list_dir(cwd, "..").await.is_err());
    }

    #[tokio::test]
    async fn resolves_against_bases_and_searches() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        std::fs::create_dir_all(dir.path().join("src/node_modules")).unwrap();
        std::fs::write(dir.path().join("src/store.rs"), "").unwrap();
        std::fs::write(dir.path().join("src/node_modules/store.js"), "").unwrap();
        let other = tempfile::tempdir().unwrap();
        let (p, is_dir) = resolve_existing(cwd, &[other.path().to_string_lossy().into()], "src").await.unwrap();
        assert!(is_dir && p.ends_with("src"));
        assert!(resolve_existing(cwd, &[], "nope.txt").await.is_none());
        assert_eq!(search_files(cwd, "store").await.unwrap(), ["src/store.rs"]);
    }

    #[tokio::test]
    async fn saves_temp_blobs() {
        let p = save_temp_file("../x/slika.png", "aGVq").await.unwrap();
        assert!(p.ends_with("slika.png"));
        assert_eq!(std::fs::read(&p).unwrap(), b"hej");
        std::fs::remove_dir_all(Path::new(&p).parent().unwrap()).unwrap();
    }
}
