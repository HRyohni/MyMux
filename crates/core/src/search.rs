//! Port of src/shared/search.ts.

/// JavaScript's encodeURIComponent.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Google search for a piece of selected text (whitespace collapsed, kept to a sane length).
pub fn google_url(text: &str) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = collapsed.chars().take(500).collect();
    format!("https://www.google.com/search?q={}", encode_uri_component(&short))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapses_whitespace_and_encodes() {
        assert_eq!(google_url("  a\n b&c  "), "https://www.google.com/search?q=a%20b%26c");
        assert_eq!(google_url("čć (x)"), "https://www.google.com/search?q=%C4%8D%C4%87%20(x)");
        assert_eq!(google_url(&"x".repeat(600)).len(), "https://www.google.com/search?q=".len() + 500);
    }
}
