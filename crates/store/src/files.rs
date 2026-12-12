//! Project files: fuzzy search, text read/write with conflict checks, path resolution, temp blobs (port of src/main/files.ts).

use anyhow::Result;
use mymux_core::types::{DirEntry, TextFile};

/// Paths relative to `cwd` that best match `query` (git ls-files when possible, else a walk; cached briefly).
pub async fn search_files(cwd: &str, query: &str) -> Result<Vec<String>> { let _ = (cwd, query); todo!() }

/// Errors for binary or very large files, which the browser panel shows instead.
pub async fn read_text_file(cwd: &str, path: &str) -> Result<TextFile> { let _ = (cwd, path); todo!() }

/// Returns the new mtime. Errors with a message starting `CONFLICT` if the file changed since `expected_mtime`; None overwrites.
pub async fn write_text_file(path: &str, content: &str, expected_mtime: Option<i64>) -> Result<i64> { let _ = (path, content, expected_mtime); todo!() }

/// None when the file is gone.
pub async fn file_mtime(path: &str) -> Option<i64> { let _ = path; todo!() }

/// Where `path` exists: as given if absolute, else under one of `bases` or `cwd`. Returns (absolute path, is_dir).
pub async fn resolve_existing(cwd: &str, bases: &[String], path: &str) -> Option<(String, bool)> { let _ = (cwd, bases, path); todo!() }

/// Stores a pasted/dropped blob that has no path on disk and returns where it was written.
pub async fn save_temp_file(name: &str, base64: &str) -> Result<String> { let _ = (name, base64); todo!() }

/// Entries of `cwd/rel`, directories first (port of listDir in extras.ts).
pub async fn list_dir(cwd: &str, rel: &str) -> Result<Vec<DirEntry>> { let _ = (cwd, rel); todo!() }
