//! Git through the git CLI (port of src/main/git.ts).

use anyhow::Result;
use mymux_core::types::GitStatus;

pub async fn git_status(cwd: &str) -> Option<GitStatus> { let _ = cwd; todo!() }
pub async fn git_diff(cwd: &str, path: &str) -> Result<String> { let _ = (cwd, path); todo!() }
/// Commits everything; returns git's output.
pub async fn git_commit(cwd: &str, message: &str) -> Result<String> { let _ = (cwd, message); todo!() }
pub async fn git_stash(cwd: &str) -> Result<String> { let _ = cwd; todo!() }
/// Creates a worktree on a new branch next to the repository and returns its path.
pub async fn git_worktree(cwd: &str, branch: &str) -> Result<String> { let _ = (cwd, branch); todo!() }
