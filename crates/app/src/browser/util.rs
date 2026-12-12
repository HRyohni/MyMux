//! Pure helpers of the browser panel: address bar input, Google search links, download names.

use std::path::{Path, PathBuf};

/// Google search for a piece of selected text (whitespace collapsed, kept to a sane length; port of src/shared/search.ts).
pub fn google_url(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = collapsed.chars().take(500).collect();
    format!("https://www.google.com/search?q={}", encode_uri_component(&cut))
}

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

/// What the address bar (or a browser tool) typed becomes: URLs as they are, bare domains over https
/// (http for localhost and IP addresses), Windows paths as file URLs, anything else a Google search.
/// None for empty input.
pub fn normalize_input(input: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    // C:\dir\file or C:/dir/file
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return Some(file_url(s));
    }
    if s.starts_with("\\\\") {
        return Some(format!("file:{}", s.replace('\\', "/")));
    }
    if has_scheme(s) && !is_host_port(s) {
        return Some(s.to_string());
    }
    if s.chars().any(char::is_whitespace) {
        return Some(google_url(s));
    }
    let host = host_part(s);
    let local = host.eq_ignore_ascii_case("localhost") || is_ipv4(host) || host.starts_with('[');
    if local {
        return Some(format!("http://{s}"));
    }
    if looks_like_domain(host) {
        return Some(format!("https://{s}"));
    }
    Some(google_url(s))
}

/// `scheme:` as in RFC 3986 (the same test the Electron app used).
fn has_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else { return false };
    let scheme = &s[..colon];
    let mut chars = scheme.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

/// `localhost:3000/x` or `example.com:8080`: a port, not a scheme.
fn is_host_port(s: &str) -> bool {
    let Some(colon) = s.find(':') else { return false };
    let rest = &s[colon + 1..];
    let port: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    !port.is_empty() && rest[port.len()..].chars().next().is_none_or(|c| "/?#".contains(c))
}

/// The host of `host[:port][/path...]`.
fn host_part(s: &str) -> &str {
    let end = s.find(['/', '?', '#']).unwrap_or(s.len());
    let hostport = &s[..end];
    let hostport = hostport.rsplit_once('@').map_or(hostport, |(_, h)| h);
    if hostport.starts_with('[') {
        return hostport.split_once(']').map_or(hostport, |(h, _)| h);
    }
    hostport.split(':').next().unwrap_or(hostport)
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<_> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
}

/// `example.com`, `sub.example.co.uk`, `xn--...`: dot-separated labels ending in an alphabetic TLD.
fn looks_like_domain(host: &str) -> bool {
    let labels: Vec<_> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let label_ok = |l: &&str| {
        !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    let tld = labels[labels.len() - 1];
    labels.iter().all(label_ok) && tld.chars().count() >= 2 && (tld.chars().all(char::is_alphabetic) || tld.starts_with("xn--"))
}

/// file:///C:/dir/file%20name.pdf for an absolute Windows path.
pub fn file_url(path: &str) -> String {
    let p = path.replace('\\', "/");
    let encoded: String = p
        .split('/')
        .map(|seg| {
            seg.bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-_.~:!$&'()*+,;=@".contains(&b) {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/");
    format!("file:///{encoded}")
}

/// A free path for a download in `dir`: `name.ext`, else `name (1).ext`, `name (2).ext`, ...
pub fn unique_download_path(dir: &Path, filename: &str) -> PathBuf {
    let base = Path::new(filename).file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()).unwrap_or("download");
    // Like node's path.parse: a leading dot is part of the name, not an extension.
    let (name, ext) = match base.rfind('.') {
        Some(i) if i > 0 => (&base[..i], &base[i..]),
        _ => (base, ""),
    };
    let mut path = dir.join(base);
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{name} ({n}){ext}"));
        n += 1;
    }
    path
}

/// The first `max` characters of `s`.
pub fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google() {
        assert_eq!(google_url("  hello\n  world "), "https://www.google.com/search?q=hello%20world");
        assert_eq!(google_url("a&b=č"), "https://www.google.com/search?q=a%26b%3D%C4%8D");
        assert_eq!(google_url(&"x".repeat(600)).len(), "https://www.google.com/search?q=".len() + 500);
    }

    #[test]
    fn urls_stay() {
        for u in ["https://example.com/a?b#c", "http://x", "about:blank", "file:///C:/a.pdf", "data:text/html,hi", "mailto:a@b.c"] {
            assert_eq!(normalize_input(u).as_deref(), Some(u));
        }
    }

    #[test]
    fn domains() {
        assert_eq!(normalize_input("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(normalize_input(" github.com/foo/bar?x=1 ").as_deref(), Some("https://github.com/foo/bar?x=1"));
        assert_eq!(normalize_input("example.com:8080/x").as_deref(), Some("https://example.com:8080/x"));
        assert_eq!(normalize_input("localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(normalize_input("localhost").as_deref(), Some("http://localhost"));
        assert_eq!(normalize_input("127.0.0.1:5173/app").as_deref(), Some("http://127.0.0.1:5173/app"));
        assert_eq!(normalize_input("hr.wikipedia.org").as_deref(), Some("https://hr.wikipedia.org"));
    }

    #[test]
    fn searches() {
        assert_eq!(normalize_input("rust lang").as_deref(), Some("https://www.google.com/search?q=rust%20lang"));
        assert_eq!(normalize_input("dioxus").as_deref(), Some("https://www.google.com/search?q=dioxus"));
        assert_eq!(normalize_input("v1.2").as_deref(), Some("https://www.google.com/search?q=v1.2"));
        assert_eq!(normalize_input("   "), None);
    }

    #[test]
    fn paths() {
        assert_eq!(normalize_input(r"C:\Users\me\My file.pdf").as_deref(), Some("file:///C:/Users/me/My%20file.pdf"));
        assert_eq!(normalize_input("D:/x/y.html").as_deref(), Some("file:///D:/x/y.html"));
    }

    #[test]
    fn download_names() {
        let dir = std::env::temp_dir().join(format!("mymux-dl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_download_path(&dir, "a.pdf"), dir.join("a.pdf"));
        std::fs::write(dir.join("a.pdf"), "").unwrap();
        assert_eq!(unique_download_path(&dir, "a.pdf"), dir.join("a (1).pdf"));
        std::fs::write(dir.join("a (1).pdf"), "").unwrap();
        assert_eq!(unique_download_path(&dir, "a.pdf"), dir.join("a (2).pdf"));
        std::fs::write(dir.join("x.tar.gz"), "").unwrap();
        assert_eq!(unique_download_path(&dir, "x.tar.gz"), dir.join("x.tar (1).gz"));
        std::fs::write(dir.join(".env"), "").unwrap();
        assert_eq!(unique_download_path(&dir, ".env"), dir.join(".env (1)"));
        std::fs::write(dir.join("README"), "").unwrap();
        assert_eq!(unique_download_path(&dir, "README"), dir.join("README (1)"));
        assert_eq!(unique_download_path(&dir, ""), dir.join("download"));
        assert_eq!(unique_download_path(&dir, r"..\evil.exe"), dir.join("evil.exe"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clip_chars() {
        assert_eq!(clip("čćž", 2), "čć");
    }
}
