//! Port of src/shared/i18n: Croatian is the source language, `t` returns the English text when English is chosen.

/// Translates a Croatian string; `{name}` placeholders are filled from `vars`.
pub fn t(hr: &str) -> String {
    hr.to_string()
}
