//! Writes an exported conversation as .md, or .html rendered from it (port of saveExport in extras.ts, without the dialog).

use anyhow::Result;
use std::path::Path;

const EXPORT_STYLE: &str = r#"body{font-family:"Segoe UI",system-ui,sans-serif;max-width:860px;margin:32px auto;padding:0 20px;line-height:1.6;color:#111827}
pre{background:#f3f4f6;padding:12px;border-radius:8px;overflow-x:auto}code{font-family:Consolas,monospace;font-size:.92em}
blockquote{border-left:3px solid #d1d5db;margin-left:0;padding-left:14px;color:#374151}
table{border-collapse:collapse}td,th{border:1px solid #d1d5db;padding:4px 10px}h2{margin-top:2em;font-size:1.05em;color:#6b7280}"#;

/// The standalone page for an exported conversation; `title` is the file name.
pub fn export_html(title: &str, markdown: &str) -> String {
    let title: String = title.chars().filter(|c| *c != '<' && *c != '&').collect();
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>{title}</title><style>{EXPORT_STYLE}</style></head><body>{}</body></html>"#,
        crate::documents::markdown_html(markdown)
    )
}

/// Writes `markdown` to `path`; a path ending in .html gets a standalone rendered page.
pub fn write_export(path: &str, markdown: &str) -> Result<()> {
    let p = Path::new(path);
    let html = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("html"));
    let body = if html { export_html(&p.file_name().unwrap_or_default().to_string_lossy(), markdown) } else { markdown.to_string() };
    std::fs::write(p, body)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_markdown_or_a_rendered_page() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("a.md");
        write_export(md.to_str().unwrap(), "# Hej\n\n**x**").unwrap();
        assert_eq!(std::fs::read_to_string(&md).unwrap(), "# Hej\n\n**x**");
        let html = dir.path().join("a&b.HTML");
        write_export(html.to_str().unwrap(), "# Hej\n\n**x**").unwrap();
        let page = std::fs::read_to_string(&html).unwrap();
        assert!(page.starts_with("<!doctype html>") && page.contains("<title>ab.HTML</title>") && page.contains("<strong>x</strong>"));
    }
}
