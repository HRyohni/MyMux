//! LOCAL SHIM: `mymux_core::pie` and `mymux_core::search` are still empty in this branch, so the
//! parts of src/shared/pie.ts and src/shared/search.ts the UI needs are ported here. Replace with
//! the core versions once they land.

use serde::{Deserialize, Serialize};

/// A question sent straight away from the pie menu. `name` is the wedge label, `text` what is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAsk {
    pub id: String,
    pub name: String,
    pub text: String,
}

pub fn default_quick_asks() -> Vec<QuickAsk> {
    vec![
        QuickAsk { id: "explain".into(), name: "wtf is this".into(), text: "WTF is this? Explain it to me in short.".into() },
        QuickAsk { id: "where".into(), name: "where can i see/test".into(), text: "Where can I see or test this?".into() },
    ]
}

pub const MAX_QUICK_ASKS: usize = 8;
/// How long Ask mymux must be held before the pie opens; a shorter press is a normal click.
pub const HOLD_MS: u64 = 280;

/// Google search for a piece of selected text (whitespace collapsed, kept to a sane length).
pub fn google_url(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = flat.chars().take(500).collect();
    format!("https://www.google.com/search?q={}", encode_uri_component(&cut))
}

/// JavaScript's encodeURIComponent.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_google_search_url() {
        assert_eq!(google_url("  a  b\nč "), "https://www.google.com/search?q=a%20b%20%C4%8D");
    }
}
