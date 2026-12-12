//! Port of src/shared/i18n: every string is written in Croatian and wrapped in `t`, which returns
//! the English translation (keyed by the Croatian text) when English is chosen.
//! A missing translation falls back to the Croatian text.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[path = "i18n_en.rs"]
mod en;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Hr,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Hr, Lang::En];

    pub fn code(self) -> &'static str {
        match self {
            Lang::Hr => "hr",
            Lang::En => "en",
        }
    }

    /// Anything but "en" is Croatian, like setLang.
    pub fn parse(s: &str) -> Lang {
        if s == "en" { Lang::En } else { Lang::Hr }
    }

    /// Name shown in the language picker.
    pub fn label(self) -> &'static str {
        match self {
            Lang::Hr => "Hrvatski",
            Lang::En => "English",
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn get_lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::En as u8 { Lang::En } else { Lang::Hr }
}

fn english() -> &'static HashMap<&'static str, &'static str> {
    static EN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    EN.get_or_init(|| en::MAIN.iter().chain(en::UI).chain(en::CHAT).chain(en::WORKBENCH).chain(en::NEW_APP).chain(en::TEAM).copied().collect())
}

/// Translates a Croatian string.
pub fn t(hr: &str) -> String {
    match get_lang() {
        Lang::En => english().get(hr).copied().unwrap_or(hr).to_string(),
        Lang::Hr => hr.to_string(),
    }
}

/// Translates and fills `{name}` placeholders: `tv("{n} radi", &[("n", &3)])`. Unknown placeholders stay as they are.
pub fn tv(hr: &str, vars: &[(&str, &dyn Display)]) -> String {
    let s = t(hr);
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}').filter(|&c| c > 0 && after[..c].chars().all(|ch| ch.is_alphanumeric() || ch == '_'));
        match close.and_then(|c| vars.iter().find(|(k, _)| *k == &after[..c]).map(|(_, v)| (c, v))) {
            Some((c, v)) => {
                out.push_str(&v.to_string());
                rest = &after[c + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Locale for dates and numbers in the chosen language.
pub fn date_locale() -> &'static str {
    match get_lang() {
        Lang::En => "en-GB",
        Lang::Hr => "hr-HR",
    }
}

/// Every Croatian key with an English translation (tests check coverage against it).
pub fn en_keys() -> Vec<&'static str> {
    english().keys().copied().collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The language is global, so tests that switch it take turns.
    pub(crate) static LOCK: Mutex<()> = Mutex::new(());

    fn placeholders(s: &str) -> Vec<String> {
        let re = regex::Regex::new(r"\{(\w+)\}").unwrap();
        let mut v: Vec<String> = re.captures_iter(s).map(|c| c[1].to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn falls_back_to_croatian_and_fills_placeholders() {
        let _g = LOCK.lock().unwrap();
        assert_eq!(tv("Nešto bez prijevoda {n}", &[("n", &3)]), "Nešto bez prijevoda 3");
        set_lang(Lang::En);
        assert_eq!(tv("Nešto bez prijevoda {n}", &[("n", &3)]), "Nešto bez prijevoda 3");
        assert_eq!(t("Novi razgovor"), "New conversation");
        assert_eq!(tv("{a} i {b}", &[("a", &1)]), "1 i {b}");
        set_lang(Lang::Hr);
        assert_eq!(t("Novi razgovor"), "Novi razgovor");
    }

    #[test]
    fn keeps_the_placeholders_of_each_translation() {
        let _g = LOCK.lock().unwrap();
        let bad: Vec<_> = en_keys().into_iter().filter(|k| placeholders(k) != placeholders(english()[k])).collect();
        assert!(bad.is_empty(), "{bad:?}");
    }

    /// Every first argument of t("…") / tv("…") written as a string literal in the Rust crates.
    #[test]
    fn has_an_english_translation_for_every_t_key_in_the_crates() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let re = regex::Regex::new(r#"\btv?\(\s*"((?:[^"\\]|\\.)*)""#).unwrap();
        let mut files = vec![crates];
        let mut missing = Vec::new();
        while let Some(p) = files.pop() {
            if p.is_dir() {
                for e in std::fs::read_dir(&p).unwrap().flatten() {
                    let name = e.file_name();
                    if name != "target" && !name.to_string_lossy().starts_with("i18n") {
                        files.push(e.path());
                    }
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                let src = std::fs::read_to_string(&p).unwrap();
                for c in re.captures_iter(&src) {
                    let key = c[1].replace("\\n", "\n").replace("\\\"", "\"").replace("\\\\", "\\");
                    if !english().contains_key(key.as_str()) {
                        missing.push(format!("{}: {key}", p.display()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }
}
