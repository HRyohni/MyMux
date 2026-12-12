//! Working-tree changes split into hunks, for reviewing them one at a time before a commit: a kept
//! hunk is staged with `git apply --cached`, a discarded one is taken out of the working tree with
//! `git apply -R`. Both get a patch built here from `git diff` (index against working tree), so a
//! hunk always applies to exactly the side it was read from.

use crate::util;
use anyhow::{anyhow, bail, Result};
use mymux_core::t;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;

/// Untracked files larger than this are offered whole, without their lines.
const MAX_UNTRACKED_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    /// Not known to git yet; kept with `git add`, discarded by deleting it.
    Untracked,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hunk {
    /// The whole `@@ -a,b +c,d @@ context` line.
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// Body lines with their ` `, `+`, `-` or `\` marker; a `\r` of CRLF files stays at the end.
    pub lines: Vec<String>,
}

impl Hunk {
    pub fn added(&self) -> usize {
        self.lines.iter().filter(|l| l.starts_with('+')).count()
    }
    pub fn removed(&self) -> usize {
        self.lines.iter().filter(|l| l.starts_with('-')).count()
    }
    /// Identifies the hunk by its content, so a decision about it survives a reload of the diff
    /// (its line numbers move when an earlier hunk is discarded).
    pub fn key(&self, path: &str) -> u64 {
        let mut h = DefaultHasher::new();
        path.hash(&mut h);
        self.lines.hash(&mut h);
        h.finish()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileDiff {
    /// Path relative to the repository root (the new one for renames).
    pub path: String,
    /// The path before a rename.
    pub old_path: Option<String>,
    pub kind: FileKind,
    /// Header lines from `diff --git` up to the first hunk; empty for untracked files.
    pub header: Vec<String>,
    pub hunks: Vec<Hunk>,
    /// No text hunks to pick from (binary, not UTF-8, or too large): the file is kept or discarded whole.
    pub whole: bool,
}

impl FileDiff {
    pub fn added(&self) -> usize {
        self.hunks.iter().map(Hunk::added).sum()
    }
    pub fn removed(&self) -> usize {
        self.hunks.iter().map(Hunk::removed).sum()
    }
}

/// Everything there is to review in one repository.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Review {
    /// Repository root; all paths are relative to it.
    pub root: String,
    /// Unstaged changes of tracked files, then untracked files.
    pub files: Vec<FileDiff>,
    /// Paths already staged; a commit includes them too.
    pub staged: Vec<String>,
}

/// Which side of the working tree a patch is applied to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apply {
    /// Onto the index (`git apply --cached`).
    Stage,
    /// Backwards onto the working tree (`git apply -R`).
    Revert,
}

// ---------------------------------------------------------------------------
// Parsing

/// Unquotes a path git wrote in C style (`"a/t\303\244b\tx"`); other paths come back as they are.
fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) else { return s.to_string() };
    let mut out: Vec<u8> = Vec::new();
    let b = inner.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        i += 2;
        match c {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'0'..=b'7' => {
                let mut v = (c - b'0') as u32;
                for _ in 0..2 {
                    if i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                        v = v * 8 + (b[i] - b'0') as u32;
                        i += 1;
                    }
                }
                out.push(v as u8);
            }
            other => out.push(other),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a/path` or `b/path` (possibly quoted) without its prefix; None for /dev/null.
fn side_path(s: &str) -> Option<String> {
    let s = s.trim_end_matches('\r');
    // Git appends a tab after names with spaces on ---/+++ lines.
    let s = s.strip_suffix('\t').unwrap_or(s);
    if s == "/dev/null" {
        return None;
    }
    let p = unquote(s);
    Some(p.strip_prefix("a/").or_else(|| p.strip_prefix("b/")).unwrap_or(&p).to_string())
}

/// The path of `diff --git a/x b/x` when nothing better is known (binary files, mode changes).
fn path_from_git_line(rest: &str) -> String {
    if let Some(quoted) = rest.strip_prefix('"') {
        // Quoted names: the second one starts after the closing quote.
        if let Some(end) = quoted.find("\" ") {
            return side_path(quoted[end + 2..].trim()).unwrap_or_default();
        }
    }
    // Unquoted "a/X b/X": both halves are the same length when the name did not change.
    let n = rest.len();
    if n % 2 == 1 {
        let (a, b) = (&rest[..n / 2], &rest[n / 2 + 1..]);
        if a.strip_prefix("a/").is_some() && b.strip_prefix("b/") == a.strip_prefix("a/") {
            return b[2..].to_string();
        }
    }
    rest.rsplit_once(" b/").map(|(_, b)| b.to_string()).unwrap_or_else(|| rest.to_string())
}

fn parse_range(s: &str) -> Option<(u32, u32)> {
    let mut it = s.splitn(2, ',');
    let start = it.next()?.parse().ok()?;
    let len = match it.next() {
        Some(l) => l.parse().ok()?,
        None => 1,
    };
    Some((start, len))
}

fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let (old_start, old_lines) = parse_range(old)?;
    let (new_start, new_lines) = parse_range(new)?;
    Some(Hunk { header: line.to_string(), old_start, old_lines, new_start, new_lines, lines: Vec::new() })
}

/// Splits `git diff` output into files and hunks.
pub fn parse_diff(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    // Lines of the hunk being read that are still expected on each side.
    let (mut old_left, mut new_left) = (0u32, 0u32);
    for line in text.split('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = path_from_git_line(rest.trim_end_matches('\r'));
            files.push(FileDiff { path, old_path: None, kind: FileKind::Modified, header: vec![line.to_string()], hunks: Vec::new(), whole: false });
            (old_left, new_left) = (0, 0);
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if old_left > 0 || new_left > 0 {
            let hunk = f.hunks.last_mut().expect("counts are only set inside a hunk");
            match line.as_bytes().first() {
                Some(b' ') => (old_left, new_left) = (old_left.saturating_sub(1), new_left.saturating_sub(1)),
                Some(b'-') => old_left = old_left.saturating_sub(1),
                Some(b'+') => new_left = new_left.saturating_sub(1),
                Some(b'\\') => {}
                // An empty context line some tools write without its space.
                None => (old_left, new_left) = (old_left.saturating_sub(1), new_left.saturating_sub(1)),
                _ => {}
            }
            hunk.lines.push(if line.is_empty() { " ".to_string() } else { line.to_string() });
            continue;
        }
        if line.starts_with('\\') {
            // "\ No newline at end of file" after the last line of a hunk.
            if let Some(h) = f.hunks.last_mut() {
                h.lines.push(line.to_string());
            }
            continue;
        }
        if line.starts_with("@@ ") {
            if let Some(h) = parse_hunk_header(line) {
                (old_left, new_left) = (h.old_lines, h.new_lines);
                f.hunks.push(h);
            }
            continue;
        }
        if !f.hunks.is_empty() {
            continue;
        }
        let l = line.trim_end_matches('\r');
        if l.starts_with("new file mode") {
            f.kind = FileKind::Added;
        } else if l.starts_with("deleted file mode") {
            f.kind = FileKind::Deleted;
        } else if let Some(p) = l.strip_prefix("rename from ") {
            f.kind = FileKind::Renamed;
            f.old_path = Some(unquote(p));
        } else if let Some(p) = l.strip_prefix("rename to ") {
            f.path = unquote(p);
        } else if l.starts_with("Binary files ") || l == "GIT binary patch" {
            f.whole = true;
        } else if let Some(p) = l.strip_prefix("+++ ") {
            if let Some(p) = side_path(p) {
                f.path = p;
            }
        } else if let Some(p) = l.strip_prefix("--- ") {
            if let (Some(p), FileKind::Deleted) = (side_path(p), f.kind) {
                f.path = p;
            }
        }
        if !line.is_empty() {
            f.header.push(line.to_string());
        }
    }
    files
}

// ---------------------------------------------------------------------------
// Patches

/// A patch of `file` holding only the hunks at `picked` (indices into `file.hunks`), ready for
/// `git apply`. For staging, the new-side line numbers are recounted as if the hunks left out did
/// not exist; for reverting, they stay as they are, since the working tree has all of them.
pub fn build_patch(file: &FileDiff, picked: &[usize], how: Apply) -> String {
    let mut out = String::new();
    for l in &file.header {
        out.push_str(l);
        out.push('\n');
    }
    let mut delta: i64 = 0;
    for (i, h) in file.hunks.iter().enumerate() {
        if !picked.contains(&i) {
            continue;
        }
        let header = match how {
            Apply::Revert => h.header.clone(),
            Apply::Stage => {
                let mut start = h.old_start as i64 + delta;
                if h.old_lines == 0 {
                    start += 1;
                }
                if h.new_lines == 0 {
                    start -= 1;
                }
                let tail = h.header.split_once(" @@").map(|(_, t)| t).unwrap_or("");
                format!("@@ -{},{} +{},{} @@{tail}", h.old_start, h.old_lines, start.max(0), h.new_lines)
            }
        };
        delta += h.new_lines as i64 - h.old_lines as i64;
        out.push_str(&header);
        out.push('\n');
        for l in &h.lines {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Git

async fn git_bytes(cwd: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut cmd = util::command("git");
    cmd.args(["-c", "core.quotepath=false"]).args(args).current_dir(cwd).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().map_err(|e| anyhow!("git: {e}"))?;
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(data).await?;
        drop(pipe);
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(if err.is_empty() { format!("git {} failed ({})", args.join(" "), out.status) } else { err });
    }
    Ok(out.stdout)
}

async fn git(cwd: &str, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(cwd, args, None).await?).into_owned())
}

/// The root of the repository containing `cwd`.
pub async fn repo_root(cwd: &str) -> Result<String> {
    Ok(git(cwd, &["rev-parse", "--show-toplevel"]).await?.trim().to_string())
}

/// Parses raw diff bytes per file, so one file that is not UTF-8 does not spoil the others.
fn parse_bytes(out: &[u8]) -> Vec<FileDiff> {
    let mut starts = Vec::new();
    for (i, w) in out.windows(11).enumerate() {
        if w == b"diff --git " && (i == 0 || out[i - 1] == b'\n') {
            starts.push(i);
        }
    }
    starts.push(out.len());
    let mut files = Vec::new();
    for pair in starts.windows(2) {
        let chunk = &out[pair[0]..pair[1]];
        match std::str::from_utf8(chunk) {
            Ok(text) => files.extend(parse_diff(text)),
            Err(_) => {
                for mut f in parse_diff(&String::from_utf8_lossy(chunk)) {
                    f.whole = true;
                    f.hunks.clear();
                    f.header.truncate(1);
                    files.push(f);
                }
            }
        }
    }
    files
}

/// An untracked file as one all-added hunk.
fn untracked(root: &str, path: &str) -> FileDiff {
    let mut f = FileDiff { path: path.to_string(), old_path: None, kind: FileKind::Untracked, header: Vec::new(), hunks: Vec::new(), whole: true };
    let full = Path::new(root).join(path);
    if std::fs::metadata(&full).map(|m| m.len()).unwrap_or(u64::MAX) > MAX_UNTRACKED_BYTES {
        return f;
    }
    let Ok(bytes) = std::fs::read(&full) else { return f };
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return f;
    }
    let Ok(text) = String::from_utf8(bytes) else { return f };
    if text.is_empty() {
        return f;
    }
    let body = text.strip_suffix('\n').unwrap_or(&text);
    let mut lines: Vec<String> = body.split('\n').map(|l| format!("+{l}")).collect();
    let n = lines.len() as u32;
    if !text.ends_with('\n') {
        lines.push("\\ No newline at end of file".into());
    }
    f.hunks.push(Hunk { header: format!("@@ -0,0 +1,{n} @@"), old_start: 0, old_lines: 0, new_start: 1, new_lines: n, lines });
    f
}

/// Unstaged and untracked changes of the repository containing `cwd`, hunk by hunk.
pub async fn review(cwd: &str) -> Result<Review> {
    let root = repo_root(cwd).await?;
    let out = git_bytes(&root, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-U3", "--src-prefix=a/", "--dst-prefix=b/", "--ignore-submodules"], None).await?;
    let mut files = parse_bytes(&out);
    let others = git_bytes(&root, &["ls-files", "--others", "--exclude-standard", "-z"], None).await?;
    for p in others.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        files.push(untracked(&root, &String::from_utf8_lossy(p)));
    }
    let staged = git(&root, &["diff", "--cached", "--name-only", "-z"]).await?;
    let staged = staged.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect();
    Ok(Review { root, files, staged })
}

/// What to keep or discard of one file: the hunks by index, all of them for a whole file.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub file: FileDiff,
    pub hunks: Vec<usize>,
}

impl Pick {
    pub fn whole(file: &FileDiff) -> Self {
        Self { file: file.clone(), hunks: (0..file.hunks.len()).collect() }
    }
    /// Every hunk (or the whole file) is picked, so it can be handled with plain git commands.
    fn complete(&self) -> bool {
        self.hunks.len() == self.file.hunks.len()
    }
}

/// Stages the picked hunks (and whole files) in the index, leaving the working tree as it is.
pub async fn stage(root: &str, picks: &[Pick]) -> Result<()> {
    let mut patch = String::new();
    let mut add: Vec<String> = Vec::new();
    for p in picks.iter().filter(|p| !p.hunks.is_empty() || p.file.whole || p.file.hunks.is_empty()) {
        if p.file.kind == FileKind::Untracked || p.file.whole {
            if !p.complete() {
                bail!(t("Ova se datoteka može zadržati samo cijela"));
            }
            add.push(p.file.path.clone());
            add.extend(p.file.old_path.clone());
        } else {
            patch.push_str(&build_patch(&p.file, &p.hunks, Apply::Stage));
        }
    }
    if !patch.is_empty() {
        git_bytes(root, &["apply", "--cached", "--whitespace=nowarn", "-"], Some(patch.as_bytes())).await?;
    }
    if !add.is_empty() {
        let mut args = vec!["add", "-A", "--"];
        args.extend(add.iter().map(String::as_str));
        git(root, &args).await?;
    }
    Ok(())
}

/// Takes the picked hunks out of the working tree; an untracked file is deleted.
pub async fn revert(root: &str, pick: &Pick) -> Result<()> {
    let f = &pick.file;
    if f.kind == FileKind::Untracked {
        if !pick.complete() {
            bail!(t("Nova datoteka može se odbaciti samo cijela"));
        }
        let full = Path::new(root).join(&f.path);
        return std::fs::remove_file(&full).map_err(|e| anyhow!("{}: {e}", full.display()));
    }
    if f.whole {
        if !pick.complete() {
            bail!(t("Ova se datoteka može odbaciti samo cijela"));
        }
        git(root, &["checkout", "--", &f.path]).await?;
        return Ok(());
    }
    if pick.hunks.is_empty() && !f.hunks.is_empty() {
        return Ok(());
    }
    let patch = build_patch(f, &pick.hunks, Apply::Revert);
    git_bytes(root, &["apply", "-R", "--whitespace=nowarn", "-"], Some(patch.as_bytes())).await?;
    Ok(())
}

/// Commits what is staged; returns git's summary line.
pub async fn commit_staged(root: &str, message: &str) -> Result<String> {
    if message.trim().is_empty() {
        bail!(t("Poruka commita je prazna"));
    }
    Ok(git(root, &["commit", "-m", message]).await?.trim().split('\n').next().unwrap_or_default().to_string())
}

/// Stages the picks and commits them together with whatever was staged before.
pub async fn commit_picks(root: &str, picks: &[Pick], message: &str) -> Result<String> {
    if message.trim().is_empty() {
        bail!(t("Poruka commita je prazna"));
    }
    stage(root, picks).await?;
    commit_staged(root, message).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "diff --git a/src/a.rs b/src/a.rs\n\
index 1111111..2222222 100644\n\
--- a/src/a.rs\n\
+++ b/src/a.rs\n\
@@ -1,4 +1,4 @@ fn main()\n\
\x20one\n\
-two\n\
+TWO\n\
\x20three\n\
\x20four\n\
@@ -10,3 +10,5 @@\n\
\x20ten\n\
+ten and a half\n\
+ten and three quarters\n\
\x20eleven\n\
\x20twelve\n\
\\ No newline at end of file\n\
diff --git a/gone.txt b/gone.txt\n\
deleted file mode 100644\n\
index 3333333..0000000\n\
--- a/gone.txt\n\
+++ /dev/null\n\
@@ -1 +0,0 @@\n\
-bye\n\
diff --git a/img.png b/img.png\n\
index 4444444..5555555 100644\n\
Binary files a/img.png and b/img.png differ\n\
diff --git a/old name.txt b/new name.txt\n\
similarity index 90%\n\
rename from old name.txt\n\
rename to new name.txt\n\
index 6666666..7777777 100644\n\
--- a/old name.txt\t\n\
+++ b/new name.txt\t\n\
@@ -1,2 +1,2 @@\n\
\x20same\n\
-before\n\
+after\n\
diff --git \"a/t\\303\\244b\" \"b/t\\303\\244b\"\n\
old mode 100644\n\
new mode 100755\n";

    #[test]
    fn parses_files_and_hunks() {
        let files = parse_diff(SAMPLE);
        let summary: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.kind, f.hunks.len(), f.whole)).collect();
        assert_eq!(
            summary,
            [
                ("src/a.rs", FileKind::Modified, 2, false),
                ("gone.txt", FileKind::Deleted, 1, false),
                ("img.png", FileKind::Modified, 0, true),
                ("new name.txt", FileKind::Renamed, 1, false),
                ("täb", FileKind::Modified, 0, false),
            ]
        );
        let a = &files[0];
        assert_eq!((a.added(), a.removed()), (3, 1));
        assert_eq!((a.hunks[1].old_start, a.hunks[1].old_lines, a.hunks[1].new_start, a.hunks[1].new_lines), (10, 3, 10, 5));
        assert_eq!(a.hunks[1].lines.last().map(String::as_str), Some("\\ No newline at end of file"));
        assert_eq!(a.header.len(), 4);
        assert_eq!(files[3].old_path.as_deref(), Some("old name.txt"));
        assert_ne!(a.hunks[0].key("src/a.rs"), a.hunks[1].key("src/a.rs"));
    }

    #[test]
    fn staging_a_later_hunk_alone_recounts_its_new_side() {
        let files = parse_diff(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,5 @@\n a\n+x\n+y\n b\n c\n@@ -20,3 +22,2 @@\n t\n-u\n v\n@@ -30,0 +31,1 @@\n+z\n",
        );
        let f = &files[0];
        let only_second = build_patch(f, &[1], Apply::Stage);
        assert!(only_second.contains("@@ -20,3 +20,2 @@\n t\n-u\n v\n"), "{only_second}");
        let second_and_third = build_patch(f, &[1, 2], Apply::Stage);
        assert!(second_and_third.contains("@@ -30,0 +30,1 @@\n+z\n"), "{second_and_third}");
        // Reverting works on the working tree, where every hunk is present: headers stay.
        assert!(build_patch(f, &[2], Apply::Revert).contains("@@ -30,0 +31,1 @@\n"));
    }

    #[test]
    fn crlf_lines_keep_their_carriage_return() {
        let f = &parse_diff("diff --git a/w.txt b/w.txt\r\n--- a/w.txt\r\n+++ b/w.txt\r\n@@ -1,2 +1,2 @@\r\n a\r\n-b\r\n+B\r\n")[0];
        assert_eq!(f.path, "w.txt");
        assert_eq!(f.hunks[0].lines, [" a\r", "-b\r", "+B\r"]);
        assert!(build_patch(f, &[0], Apply::Revert).ends_with("+B\r\n"));
    }

    // ---- against real repositories

    async fn repo(autocrlf: bool) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_string();
        git(&cwd, &["init", "-q", "-b", "main"]).await.unwrap();
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "t"), ("commit.gpgsign", "false"), ("core.autocrlf", if autocrlf { "true" } else { "false" }), ("core.safecrlf", "false")] {
            git(&cwd, &["config", k, v]).await.unwrap();
        }
        (dir, cwd)
    }
    fn write(cwd: &str, name: &str, text: &str) {
        let p = Path::new(cwd).join(name);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(p, text).unwrap();
    }
    fn read(cwd: &str, name: &str) -> String {
        std::fs::read_to_string(Path::new(cwd).join(name)).unwrap()
    }
    async fn commit_all(cwd: &str) {
        git(cwd, &["add", "-A"]).await.unwrap();
        git(cwd, &["commit", "-q", "-m", "base"]).await.unwrap();
    }
    async fn index_text(cwd: &str, name: &str) -> String {
        git(cwd, &["show", &format!(":{name}")]).await.unwrap()
    }
    fn numbered(n: usize, eol: &str) -> String {
        (1..=n).map(|i| format!("line {i}{eol}")).collect()
    }
    fn file<'a>(r: &'a Review, path: &str) -> &'a FileDiff {
        r.files.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} not in review: {:?}", r.files.iter().map(|f| &f.path).collect::<Vec<_>>()))
    }

    #[tokio::test]
    async fn stage_one_hunk_and_revert_another() {
        let (_d, cwd) = repo(false).await;
        write(&cwd, "a.txt", &numbered(30, "\n"));
        commit_all(&cwd).await;
        let changed = numbered(30, "\n").replace("line 2\n", "line two\n").replace("line 15\n", "line fifteen\n").replace("line 28\n", "line 28\nextra\n");
        write(&cwd, "a.txt", &changed);

        let r = review(&cwd).await.unwrap();
        let f = file(&r, "a.txt");
        assert_eq!(f.hunks.len(), 3);
        // Keep the last hunk only.
        stage(&r.root, &[Pick { file: f.clone(), hunks: vec![2] }]).await.unwrap();
        assert_eq!(index_text(&cwd, "a.txt").await, numbered(30, "\n").replace("line 28\n", "line 28\nextra\n"));
        // Discard the first of the two still unstaged.
        let r = review(&cwd).await.unwrap();
        let f = file(&r, "a.txt");
        assert_eq!(f.hunks.len(), 2);
        assert_eq!(r.staged, ["a.txt"]);
        revert(&r.root, &Pick { file: f.clone(), hunks: vec![0] }).await.unwrap();
        assert_eq!(read(&cwd, "a.txt"), numbered(30, "\n").replace("line 15\n", "line fifteen\n").replace("line 28\n", "line 28\nextra\n"));
        let r = review(&cwd).await.unwrap();
        assert_eq!(file(&r, "a.txt").hunks.len(), 1);
        let summary = commit_staged(&r.root, "keep extra").await.unwrap();
        assert!(summary.contains("keep extra"), "{summary}");
        assert_eq!(git(&cwd, &["show", "HEAD:a.txt"]).await.unwrap(), numbered(30, "\n").replace("line 28\n", "line 28\nextra\n"));
    }

    #[tokio::test]
    async fn new_deleted_and_untracked_files() {
        let (_d, cwd) = repo(false).await;
        write(&cwd, "keep.txt", "k\n");
        write(&cwd, "doomed.txt", "d1\nd2\n");
        commit_all(&cwd).await;
        std::fs::remove_file(Path::new(&cwd).join("doomed.txt")).unwrap();
        write(&cwd, "sub/fresh.txt", "f1\nf2");
        write(&cwd, "bin.dat", "a\0b");

        let r = review(&cwd).await.unwrap();
        let doomed = file(&r, "doomed.txt");
        assert_eq!((doomed.kind, doomed.removed()), (FileKind::Deleted, 2));
        let fresh = file(&r, "sub/fresh.txt");
        assert_eq!((fresh.kind, fresh.added(), fresh.whole), (FileKind::Untracked, 2, true));
        assert_eq!(fresh.hunks[0].lines.last().map(String::as_str), Some("\\ No newline at end of file"));
        assert!(file(&r, "bin.dat").hunks.is_empty());

        // Discarding the deletion brings the file back; discarding an untracked file deletes it.
        revert(&r.root, &Pick::whole(doomed)).await.unwrap();
        assert_eq!(read(&cwd, "doomed.txt"), "d1\nd2\n");
        revert(&r.root, &Pick::whole(file(&r, "bin.dat"))).await.unwrap();
        assert!(!Path::new(&cwd).join("bin.dat").exists());
        assert!(revert(&r.root, &Pick { file: fresh.clone(), hunks: vec![] }).await.is_err());

        // Keeping the untracked file stages it whole; the commit takes it.
        commit_picks(&r.root, &[Pick::whole(fresh)], "add fresh").await.unwrap();
        assert_eq!(git(&cwd, &["show", "HEAD:sub/fresh.txt"]).await.unwrap(), "f1\nf2");
        let r = review(&cwd).await.unwrap();
        assert!(r.files.is_empty() && r.staged.is_empty(), "{r:?}");
    }

    #[tokio::test]
    async fn deletion_staged_from_review() {
        let (_d, cwd) = repo(false).await;
        write(&cwd, "x.txt", "1\n2\n");
        commit_all(&cwd).await;
        std::fs::remove_file(Path::new(&cwd).join("x.txt")).unwrap();
        let r = review(&cwd).await.unwrap();
        commit_picks(&r.root, &[Pick::whole(file(&r, "x.txt"))], "drop x").await.unwrap();
        assert!(git(&cwd, &["show", "HEAD:x.txt"]).await.is_err());
    }

    #[tokio::test]
    async fn renamed_file_with_edits() {
        let (_d, cwd) = repo(false).await;
        write(&cwd, "old name.txt", &numbered(20, "\n"));
        commit_all(&cwd).await;
        git(&cwd, &["mv", "old name.txt", "new name.txt"]).await.unwrap();
        write(&cwd, "new name.txt", &numbered(20, "\n").replace("line 1\n", "LINE 1\n").replace("line 20\n", "LINE 20\n"));

        // The rename is staged, the edits are not: they show under the new name.
        let r = review(&cwd).await.unwrap();
        let f = file(&r, "new name.txt");
        assert_eq!((f.kind, f.hunks.len()), (FileKind::Modified, 2));
        assert!(r.staged.iter().any(|p| p == "new name.txt"));
        stage(&r.root, &[Pick { file: f.clone(), hunks: vec![1] }]).await.unwrap();
        assert_eq!(index_text(&cwd, "new name.txt").await, numbered(20, "\n").replace("line 20\n", "LINE 20\n"));

        // A staged rename diff (index against HEAD, -M) parses with both names and applies backwards.
        let cached = git(&cwd, &["diff", "--cached", "-M", "--no-color", "--src-prefix=a/", "--dst-prefix=b/"]).await.unwrap();
        let files = parse_diff(&cached);
        assert_eq!((files[0].kind, files[0].old_path.as_deref(), files[0].path.as_str()), (FileKind::Renamed, Some("old name.txt"), "new name.txt"));
        let patch = build_patch(&files[0], &[0], Apply::Revert);
        git_bytes(&cwd, &["apply", "-R", "--cached", "-"], Some(patch.as_bytes())).await.unwrap();
        assert_eq!(index_text(&cwd, "old name.txt").await, numbered(20, "\n"));
    }

    #[tokio::test]
    async fn crlf_files_without_autocrlf() {
        let (_d, cwd) = repo(false).await;
        write(&cwd, "w.txt", &numbered(20, "\r\n"));
        commit_all(&cwd).await;
        write(&cwd, "w.txt", &numbered(20, "\r\n").replace("line 2\r\n", "line II\r\n").replace("line 19\r\n", "line XIX\r\n"));
        let r = review(&cwd).await.unwrap();
        let f = file(&r, "w.txt");
        assert!(f.hunks[0].lines.iter().all(|l| l.ends_with('\r')));
        stage(&r.root, &[Pick { file: f.clone(), hunks: vec![1] }]).await.unwrap();
        assert_eq!(index_text(&cwd, "w.txt").await, numbered(20, "\r\n").replace("line 19\r\n", "line XIX\r\n"));
        revert(&r.root, &Pick { file: file(&review(&cwd).await.unwrap(), "w.txt").clone(), hunks: vec![0] }).await.unwrap();
        assert_eq!(read(&cwd, "w.txt"), numbered(20, "\r\n").replace("line 19\r\n", "line XIX\r\n"));
    }

    #[tokio::test]
    async fn crlf_working_tree_with_autocrlf() {
        // Git for Windows' default: LF in the repository, CRLF on disk.
        let (_d, cwd) = repo(true).await;
        write(&cwd, "w.txt", &numbered(20, "\r\n"));
        commit_all(&cwd).await;
        write(&cwd, "w.txt", &numbered(20, "\r\n").replace("line 2\r\n", "line II\r\n").replace("line 19\r\n", "line XIX\r\n"));
        let r = review(&cwd).await.unwrap();
        let f = file(&r, "w.txt");
        assert_eq!(f.hunks.len(), 2);
        stage(&r.root, &[Pick { file: f.clone(), hunks: vec![0] }]).await.unwrap();
        assert_eq!(index_text(&cwd, "w.txt").await, numbered(20, "\n").replace("line 2\n", "line II\n"));
        let r = review(&cwd).await.unwrap();
        revert(&r.root, &Pick::whole(file(&r, "w.txt"))).await.unwrap();
        assert_eq!(read(&cwd, "w.txt"), numbered(20, "\r\n").replace("line 2\r\n", "line II\r\n"));
    }

    #[tokio::test]
    async fn missing_trailing_newline() {
        let (_d, cwd) = repo(false).await;
        write(&cwd, "n.txt", &format!("{}last", numbered(12, "\n")));
        commit_all(&cwd).await;
        write(&cwd, "n.txt", &format!("{}LAST", numbered(12, "\n").replace("line 1\n", "line one\n")));
        let r = review(&cwd).await.unwrap();
        let f = file(&r, "n.txt");
        assert_eq!(f.hunks.len(), 2);
        assert!(f.hunks[1].lines.iter().any(|l| l.starts_with('\\')));
        stage(&r.root, &[Pick { file: f.clone(), hunks: vec![1] }]).await.unwrap();
        assert_eq!(index_text(&cwd, "n.txt").await, format!("{}LAST", numbered(12, "\n")));
        let r = review(&cwd).await.unwrap();
        // Adding the newline back is a change of its own.
        write(&cwd, "n.txt", &format!("{}LAST\n", numbered(12, "\n").replace("line 1\n", "line one\n")));
        let r2 = review(&cwd).await.unwrap();
        let last = file(&r2, "n.txt").hunks.last().unwrap().clone();
        assert!(last.lines.contains(&"+LAST".to_string()) && last.lines.contains(&"-LAST".to_string()));
        revert(&r2.root, &Pick { file: file(&r2, "n.txt").clone(), hunks: vec![1] }).await.unwrap();
        assert_eq!(read(&cwd, "n.txt"), format!("{}LAST", numbered(12, "\n").replace("line 1\n", "line one\n")));
        drop(r);
    }

    #[tokio::test]
    async fn not_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert!(review(dir.path().to_str().unwrap()).await.is_err());
    }
}
