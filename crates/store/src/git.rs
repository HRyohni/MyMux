//! Git through the git CLI (port of src/main/git.ts).

use crate::util;
use anyhow::{anyhow, bail, Result};
use mymux_core::t;
use mymux_core::types::{GitFile, GitStatus};
use std::path::Path;

async fn git(cwd: &str, args: &[&str]) -> Result<String> {
    let out = util::command("git").args(args).current_dir(cwd).output().await.map_err(|e| anyhow!("git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(if err.is_empty() { format!("git {} failed ({})", args.join(" "), out.status) } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Branch and changed files of the repository containing `cwd`, or None when it is not a repository.
pub async fn git_status(cwd: &str) -> Option<GitStatus> {
    let out = git(cwd, &["status", "--porcelain=v2", "--branch", "--untracked-files=all"]).await.ok()?;
    let mut status = parse_status(&out);
    // Line counts against HEAD cover staged and unstaged changes together.
    let numstat = git(cwd, &["diff", "HEAD", "--numstat"]).await.unwrap_or_default();
    apply_numstat(&mut status, &numstat);
    Some(status)
}

fn parse_status(out: &str) -> GitStatus {
    let mut status = GitStatus::default();
    let mut files: Vec<GitFile> = Vec::new();
    let mut set = |path: String, st: String| {
        let f = GitFile { path: path.clone(), status: st, added: 0, removed: 0 };
        match files.iter_mut().find(|x| x.path == path) {
            Some(x) => *x = f,
            None => files.push(f),
        }
    };
    for line in out.split('\n') {
        if let Some(b) = line.strip_prefix("# branch.head ") {
            status.branch = b.to_string();
        } else if let Some(u) = line.strip_prefix("# branch.upstream ") {
            status.upstream = Some(u.to_string());
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            let mut it = ab.split(' ');
            if let (Some(a), Some(b)) = (it.next().and_then(|s| s.strip_prefix('+')), it.next().and_then(|s| s.strip_prefix('-'))) {
                status.ahead = a.parse().unwrap_or(0);
                status.behind = b.parse().unwrap_or(0);
            }
        } else if line.starts_with("1 ") || line.starts_with("2 ") {
            // "1 XY sub mH mI mW hH hI path", renames ("2 ...") carry "path<TAB>origPath".
            let parts: Vec<&str> = line.split(' ').collect();
            let skip = if line.starts_with("2 ") { 9 } else { 8 };
            let path = parts.get(skip..).unwrap_or_default().join(" ");
            let path = path.split('\t').next().unwrap_or_default().to_string();
            let xy = parts.get(1).copied().unwrap_or_default().replace('.', "");
            set(path, if xy.is_empty() { "M".into() } else { xy });
        } else if let Some(p) = line.strip_prefix("? ") {
            set(p.to_string(), "?".into());
        } else if line.starts_with("u ") {
            let path = line.split(' ').skip(10).collect::<Vec<_>>().join(" ");
            set(path, "U".into());
        }
    }
    status.files = files;
    status
}

fn apply_numstat(status: &mut GitStatus, numstat: &str) {
    for line in numstat.split('\n') {
        let mut it = line.split('\t');
        let (Some(a), Some(r)) = (it.next(), it.next()) else { continue };
        let path = it.collect::<Vec<_>>().join("\t");
        if let Some(f) = status.files.iter_mut().find(|f| f.path == path) {
            f.added = a.parse().unwrap_or(0);
            f.removed = r.parse().unwrap_or(0);
        }
    }
}

/// Unified diff of one path against HEAD; untracked files are shown as all-new.
pub async fn git_diff(cwd: &str, path: &str) -> Result<String> {
    if git(cwd, &["ls-files", "--error-unmatch", "--", path]).await.is_ok() {
        return git(cwd, &["diff", "HEAD", "--", path]).await;
    }
    // --no-index exits with 1 when the files differ, which is the expected case here.
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = util::command("git").args(["diff", "--no-index", "--", null, path]).current_dir(cwd).output().await?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Commits everything; returns git's output.
pub async fn git_commit(cwd: &str, message: &str) -> Result<String> {
    if message.trim().is_empty() {
        bail!(t("Poruka commita je prazna"));
    }
    git(cwd, &["add", "-A"]).await?;
    Ok(git(cwd, &["commit", "-m", message]).await?.trim().split('\n').next().unwrap_or_default().to_string())
}

pub async fn git_stash(cwd: &str) -> Result<String> {
    Ok(git(cwd, &["stash", "push", "--include-untracked"]).await?.trim().to_string())
}

/// Creates a worktree on a new branch next to the repository and returns its path.
pub async fn git_worktree(cwd: &str, branch: &str) -> Result<String> {
    let name = branch.trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '/' || c == '-') {
        bail!(t("Ime grane smije sadržavati slova, brojke, točku, crticu i kosu crtu"));
    }
    let root = git(cwd, &["rev-parse", "--show-toplevel"]).await?.trim().to_string();
    let root_path = Path::new(&root);
    let base = root_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let target = root_path.parent().unwrap_or(root_path).join(format!("{base}-{}", name.replace(['/', '.'], "-")));
    let target = util::normalize(&target).to_string_lossy().into_owned();
    git(&root, &["worktree", "add", "-b", name, &target]).await?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_v2() {
        let out = "# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n\
            1 .M N... 100644 100644 100644 aaa bbb src/a b.rs\n\
            2 R. N... 100644 100644 100644 aaa bbb R100 new.rs\told.rs\n\
            ? notes.txt\n";
        let mut s = parse_status(out);
        apply_numstat(&mut s, "3\t1\tsrc/a b.rs\n-\t-\tnew.rs\n");
        assert_eq!((s.branch.as_str(), s.upstream.as_deref(), s.ahead, s.behind), ("main", Some("origin/main"), 2, 1));
        let f: Vec<_> = s.files.iter().map(|f| (f.path.as_str(), f.status.as_str(), f.added, f.removed)).collect();
        assert_eq!(f, [("src/a b.rs", "M", 3, 1), ("new.rs", "R", 0, 0), ("notes.txt", "?", 0, 0)]);
    }

    #[tokio::test]
    async fn status_of_a_real_repository() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        assert!(git_status(cwd).await.is_none());
        git(cwd, &["init", "-q", "-b", "main"]).await.unwrap();
        std::fs::write(dir.path().join("a.txt"), "x\n").unwrap();
        let s = git_status(cwd).await.unwrap();
        assert_eq!(s.files[0].status, "?");
        assert!(git_diff(cwd, "a.txt").await.unwrap().contains("+x"));
        assert!(git_commit(cwd, "  ").await.is_err());
    }
}
