//! Writes an exported conversation as .md, or .html rendered from it (port of saveExport in extras.ts, without the dialog).

use anyhow::Result;

/// Writes `markdown` to `path`; a path ending in .html gets a standalone rendered page.
pub fn write_export(path: &str, markdown: &str) -> Result<()> { let _ = (path, markdown); todo!() }
