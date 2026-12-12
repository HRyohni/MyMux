//! Helpers for making file paths in chat text clickable.

use regex::Regex;
use std::sync::LazyLock;

static ABS_WIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[A-Za-z]:[\\/]|\\\\[^\\]+\\)").unwrap());
static ABS_POSIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:~[\\/]|/)").unwrap());
static LINE_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":\d+(?::\d+)?$").unwrap());

/// Absolute Windows paths written as plain text (no spaces, which would make the end ambiguous).
pub static PROSE_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:[A-Za-z]:\\|\\\\)[^\s:*?"<>|`]*[^\s:*?"<>|`.,;:!)\]}'’]"#).unwrap());

/// Strips a trailing `:line[:col]`, which tools and Claude often append.
pub fn strip_line(path: &str) -> String {
    LINE_SUFFIX.replace(path, "").into_owned()
}

/// Whether inline code could name a file or folder; existence is checked separately.
pub fn looks_like_path(s: &str) -> bool {
    static BAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[\n\r\t<>|"*?{}`]"#).unwrap());
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").unwrap());
    static CODEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[()=;,]").unwrap());
    static EXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.[A-Za-z0-9]{1,6}$").unwrap());
    let t = s.trim();
    if t.is_empty() || t.chars().count() > 400 || BAD.is_match(t) || t.starts_with(['-', '$', '#', '@']) {
        return false;
    }
    if URL.is_match(t) {
        return false;
    }
    if ABS_WIN.is_match(t) || ABS_POSIX.is_match(t) {
        return true;
    }
    let p = strip_line(t);
    if CODEY.is_match(&p) && !EXT.is_match(&p) {
        return false;
    }
    p.contains(['\\', '/']) || EXT.is_match(&p)
}

/// Folders a relative name in the same message may live in: every absolute path the
/// message mentions, and the folder of each (a name often follows "u `C:\x\`:").
pub fn path_bases(text: &str) -> Vec<String> {
    static ABS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:[A-Za-z]:[\\/]|\\\\)[^`\n"<>|*?]*"#).unwrap());
    static TRAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.,;:)\]]+$").unwrap());
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    for m in ABS.find_iter(text) {
        let p = strip_line(&TRAIL.replace(m.as_str().trim(), ""));
        if p.is_empty() {
            continue;
        }
        let cut = p.rfind(['\\', '/']);
        push(p.clone());
        if let Some(cut) = cut.filter(|&c| c > 2) {
            push(p[..=cut].to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn treats_file_and_folder_names_as_candidates() {
        assert!(looks_like_path("C:\\Users\\Kulen\\Downloads\\"));
        assert!(looks_like_path("2026-10-08 mario.docx"));
        assert!(looks_like_path("src/main/agent.ts:42"));
        assert!(looks_like_path("~/projects/aimux"));
    }

    #[test]
    fn skips_code_that_is_not_a_path() {
        assert!(!looks_like_path("npm run dev"));
        assert!(!looks_like_path("foo(bar)"));
        assert!(!looks_like_path("https://example.com/a.pdf"));
        assert!(!looks_like_path("--replay-user-messages"));
        assert!(!looks_like_path("GREZAH32"));
    }

    #[test]
    fn strips_line_suffixes() {
        assert_eq!(strip_line("a/b.ts:12:3"), "a/b.ts");
        assert_eq!(strip_line("C:\\x\\y.ts"), "C:\\x\\y.ts");
    }

    #[test]
    fn collects_folders_mentioned_in_a_message() {
        let b = path_bases("Obje su u `C:\\Users\\Kulen\\Downloads\\`: `a.docx`, i C:\\tmp\\x.png.");
        assert!(b.contains(&"C:\\Users\\Kulen\\Downloads\\".to_string()));
        assert!(b.contains(&"C:\\tmp\\x.png".to_string()));
        assert!(b.contains(&"C:\\tmp\\".to_string()));
    }

    #[test]
    fn finds_absolute_paths_in_prose_without_trailing_punctuation() {
        let t = "Spremljeno u C:\\Users\\Kulen\\AppData\\Local\\Temp\\a.png. Gotovo";
        let found: Vec<&str> = PROSE_PATH.find_iter(t).map(|m| m.as_str()).collect();
        assert_eq!(found, ["C:\\Users\\Kulen\\AppData\\Local\\Temp\\a.png"]);
    }
}
