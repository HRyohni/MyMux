//! Turns local files into something the browser panel can show (port of src/main/documents.ts):
//! PDFs, images, HTML and text open directly, Word/Excel/Markdown are rendered to HTML first.

use anyhow::Result;

/// Extensions offered by the "open file" dialog.
pub const VIEWABLE_EXTENSIONS: &[&str] = &[];

/// A URL the webview can load for the absolute file path (file:// or a generated HTML file).
pub async fn to_viewable_url(abs: &str) -> Result<String> { let _ = abs; todo!() }

/// The original file path behind a URL made by `to_viewable_url`, so "ask" and element refs name the real file.
pub fn source_of_viewable_url(url: &str) -> Option<String> { let _ = url; todo!() }
