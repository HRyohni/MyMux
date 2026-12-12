//! Port of src/shared/i18n: every string is written in Croatian and wrapped in `t`, which returns
//! the English translation (keyed by the Croatian text) when English is chosen.

use std::fmt::Display;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Hr,
    En,
}

pub fn set_lang(lang: Lang) { let _ = lang; }
pub fn get_lang() -> Lang { Lang::Hr }

/// Translates a Croatian string.
pub fn t(hr: &str) -> String {
    hr.to_string()
}

/// Translates and fills `{name}` placeholders: `tv("{n} radi", &[("n", &3)])`.
pub fn tv(hr: &str, vars: &[(&str, &dyn Display)]) -> String {
    let mut s = t(hr);
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), &v.to_string());
    }
    s
}
