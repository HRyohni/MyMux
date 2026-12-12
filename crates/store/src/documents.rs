//! Turns local files into something the browser panel can show (port of src/main/documents.ts):
//! PDFs, images, HTML and text open directly, Word/Excel/PowerPoint/Markdown are rendered to HTML first.

use crate::util::{self, esc_html as esc};
use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use mymux_core::t;
use regex::Regex;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Extensions offered by the "open file" dialog.
pub const VIEWABLE_EXTENSIONS: &[&str] = &[
    "pdf", "docx", "pptx", "ppsx", "xlsx", "xlsm", "xls", "ods", "csv", "tsv", "md", "markdown", "txt", "log", "json",
    "html", "htm", "png", "jpg", "jpeg", "gif", "svg", "webp", "ts", "js", "py", "xml", "yaml", "yml",
];

const STYLE: &str = r#"
  :root { color-scheme: light; }
  body { margin: 0; background: #f3f4f6; font-family: "Segoe UI", system-ui, sans-serif; color: #111827; }
  .page { max-width: 900px; margin: 24px auto; background: #fff; padding: 40px 48px; box-shadow: 0 1px 4px rgba(0,0,0,.12); border-radius: 6px; line-height: 1.55; }
  .page.wide { max-width: none; margin: 16px; padding: 20px; }
  h1, h2, h3 { line-height: 1.25; }
  table { border-collapse: collapse; font-size: 13px; }
  td, th { border: 1px solid #d1d5db; padding: 4px 8px; white-space: nowrap; }
  th { background: #f9fafb; }
  tr:first-child td { font-weight: 600; background: #f9fafb; }
  .sheet { margin-bottom: 32px; overflow-x: auto; }
  .sheet h2 { font-size: 15px; margin: 0 0 8px; color: #374151; }
  pre { background: #f3f4f6; padding: 12px; border-radius: 6px; overflow-x: auto; }
  code { font-family: Consolas, monospace; font-size: 0.92em; }
  img { max-width: 100%; }
  .src { font-size: 11px; color: #6b7280; margin: 0 auto 8px; max-width: 900px; }
  .slide { max-width: 960px; margin: 20px auto; background: #fff; padding: 36px 48px; box-shadow: 0 1px 4px rgba(0,0,0,.14); border-radius: 6px; line-height: 1.5; position: relative; min-height: 300px; }
  .slide .no { position: absolute; right: 14px; bottom: 10px; font-size: 11px; color: #9ca3af; }
  .slide h2 { font-size: 26px; margin: 0 0 16px; }
  .slide p { margin: 6px 0; font-size: 17px; }
  .slide table { margin: 12px 0; font-size: 14px; }
  .slide td { white-space: normal; }
  .slide .notes { margin-top: 24px; padding-top: 10px; border-top: 1px dashed #d1d5db; font-size: 13px; color: #6b7280; white-space: pre-wrap; }
"#;

fn wrap(title: &str, body: &str, wide: bool, src: &str) -> String {
    let src = if src.is_empty() { String::new() } else { format!(r#"<div class="src">{}</div>"#, esc(src)) };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>{STYLE}</style></head>\n<body>{src}<div class=\"page{}\">{body}</div></body></html>",
        esc(title),
        if wide { " wide" } else { "" }
    )
}

fn image_mime(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

/// Decodes the XML entities in text content.
fn xml_text(s: &str) -> String {
    static NUM: OnceLock<Regex> = OnceLock::new();
    let s = s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'");
    let s = NUM.get_or_init(|| re(r"(?i)&#(x[0-9a-f]+|\d+);")).replace_all(&s, |c: &regex::Captures| {
        let n = &c[1];
        let code = match n.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => n.parse().ok(),
        };
        code.and_then(char::from_u32).map(String::from).unwrap_or_default()
    });
    s.replace("&amp;", "&")
}

type Zip = zip::ZipArchive<std::fs::File>;

fn zip_text(zip: &mut Zip, name: &str) -> Option<String> {
    let mut f = zip.by_name(name).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

fn zip_bytes(zip: &mut Zip, name: &str) -> Option<Vec<u8>> {
    let mut f = zip.by_name(name).ok()?;
    let mut v = Vec::new();
    f.read_to_end(&mut v).ok()?;
    Some(v)
}

struct Rel {
    target: String,
    kind: String,
    external: bool,
}

/// Relationship id -> target path, resolved against the part that owns the .rels file.
fn read_rels(zip: &mut Zip, part: &str) -> HashMap<String, Rel> {
    static REL: OnceLock<Regex> = OnceLock::new();
    let dir = part.rsplit_once('/').map_or("", |(d, _)| d);
    let file = &part[if dir.is_empty() { 0 } else { dir.len() + 1 }..];
    let rels_path = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let xml = zip_text(zip, &rels_path).unwrap_or_default();
    let mut out = HashMap::new();
    for m in REL.get_or_init(|| re(r"<Relationship\b[^>]*>")).find_iter(&xml) {
        let tag = m.as_str();
        let attr = |k: &str| re(&format!(r#"\b{k}="([^"]*)""#)).captures(tag).map(|c| c[1].to_string()).unwrap_or_default();
        let raw = xml_text(&attr("Target"));
        let external = attr("TargetMode") == "External";
        let target = if external {
            raw
        } else {
            let joined = match raw.strip_prefix('/') {
                Some(r) => r.to_string(),
                None if dir.is_empty() => raw,
                None => format!("{dir}/{raw}"),
            };
            let mut path: Vec<&str> = Vec::new();
            for seg in joined.split('/') {
                match seg {
                    ".." => {
                        path.pop();
                    }
                    "." => {}
                    s => path.push(s),
                }
            }
            path.join("/")
        };
        out.insert(attr("Id"), Rel { target, kind: attr("Type"), external });
    }
    out
}

/// Paragraphs of a shape or table cell as HTML, indented by their outline level.
fn paragraphs(xml: &str) -> Vec<String> {
    static P: OnceLock<Regex> = OnceLock::new();
    static RUN: OnceLock<Regex> = OnceLock::new();
    static LVL: OnceLock<Regex> = OnceLock::new();
    let mut out = Vec::new();
    for p in P.get_or_init(|| re(r"(?s)<a:p\b[^>]*>(.*?)</a:p>")).captures_iter(xml) {
        let inner = &p[1];
        let text: String = RUN
            .get_or_init(|| re(r"(?s)<a:t\b[^>]*>(.*?)</a:t>|<a:br\b[^>]*/>"))
            .captures_iter(inner)
            .map(|r| r.get(1).map_or("\n".to_string(), |m| xml_text(m.as_str())))
            .collect();
        if text.trim().is_empty() {
            continue;
        }
        let lvl: usize = LVL.get_or_init(|| re(r#"<a:pPr\b[^>]*\blvl="(\d+)""#)).captures(inner).and_then(|c| c[1].parse().ok()).unwrap_or(0);
        out.push(format!(r#"<p style="margin-left:{}px">{}</p>"#, lvl * 24, esc(&text).replace('\n', "<br>")));
    }
    out
}

/// Simplified PPTX view: per slide the title, text, tables, pictures and speaker notes in reading order.
/// Exact positions, themes and animations are not reproduced.
fn render_pptx(abs: &Path) -> Result<String> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(abs)?)?;
    let pres_rels = read_rels(&mut zip, "ppt/presentation.xml");
    let pres = zip_text(&mut zip, "ppt/presentation.xml").unwrap_or_default();
    let names: Vec<String> = zip.file_names().filter_map(|n| n.ok().map(String::from)).collect();
    let mut slides: Vec<String> = re(r#"<p:sldId\b[^>]*\br:id="([^"]+)""#)
        .captures_iter(&pres)
        .filter_map(|m| pres_rels.get(&m[1]).map(|r| r.target.clone()))
        .filter(|t| names.contains(t))
        .collect();
    if slides.is_empty() {
        let num_re = re(r"^ppt/slides/slide(\d+)\.xml$");
        let num = |f: &str| num_re.captures(f).and_then(|c| c[1].parse::<u32>().ok());
        slides = names.iter().filter(|f| num(f).is_some()).cloned().collect();
        slides.sort_by_key(|f| num(f));
    }
    let el_re = re(r"(?s)<p:sp\b.*?</p:sp>|<p:pic\b.*?</p:pic>|<a:tbl\b.*?</a:tbl>");
    let blip_re = re(r#"<a:blip\b[^>]*\br:embed="([^"]+)""#);
    let tr_re = re(r"(?s)<a:tr\b.*?</a:tr>");
    let tc_re = re(r"(?s)<a:tc\b.*?</a:tc>");
    let title_re = re(r#"<p:ph\b[^>]*\btype="(title|ctrTitle)""#);
    let body_re = re(r#"<p:ph\b[^>]*\btype="body""#);
    let sp_re = re(r"(?s)<p:sp\b.*?</p:sp>");
    let tag_re = re(r"<[^>]+>");
    let mut parts = Vec::new();
    for (i, path) in slides.iter().enumerate() {
        let xml = zip_text(&mut zip, path).unwrap_or_default();
        let rels = read_rels(&mut zip, path);
        let mut title = String::new();
        let mut body: Vec<String> = Vec::new();
        for el in el_re.find_iter(&xml) {
            let s = el.as_str();
            if s.starts_with("<p:pic") {
                let Some(target) = blip_re.captures(s).and_then(|c| rels.get(&c[1])).map(|r| r.target.clone()) else { continue };
                let mime = image_mime(target.rsplit('.').next().unwrap_or_default());
                if let (Some(mime), Some(data)) = (mime, zip_bytes(&mut zip, &target)) {
                    body.push(format!(r#"<p><img src="data:{mime};base64,{}"></p>"#, B64.encode(data)));
                }
            } else if s.starts_with("<a:tbl") {
                let rows: String = tr_re
                    .find_iter(s)
                    .map(|r| format!("<tr>{}</tr>", tc_re.find_iter(r.as_str()).map(|c| format!("<td>{}</td>", paragraphs(c.as_str()).join(""))).collect::<String>()))
                    .collect();
                body.push(format!("<table>{rows}</table>"));
            } else {
                let ps = paragraphs(s);
                if title.is_empty() && title_re.is_match(s) {
                    title = tag_re.replace_all(&ps.join(" "), " ").trim().to_string();
                } else {
                    body.extend(ps);
                }
            }
        }
        let notes_path = rels.values().find(|r| r.kind.ends_with("/notesSlide")).map(|r| r.target.clone());
        let notes_xml = notes_path.and_then(|p| zip_text(&mut zip, &p)).unwrap_or_default();
        let notes = sp_re.find_iter(&notes_xml).find(|m| body_re.is_match(m.as_str())).map(|m| paragraphs(m.as_str()).join("")).unwrap_or_default();
        parts.push(format!(
            r#"<section class="slide">{}{}{}<span class="no">{} / {}</span></section>"#,
            if title.is_empty() { String::new() } else { format!("<h2>{title}</h2>") },
            body.join(""),
            if notes.is_empty() { String::new() } else { format!(r#"<div class="notes">{notes}</div>"#) },
            i + 1,
            slides.len()
        ));
    }
    let name = abs.file_name().unwrap_or_default().to_string_lossy();
    let content = if parts.is_empty() { format!(r#"<div class="page">{}</div>"#, esc(&t("Prezentacija nema slajdova."))) } else { parts.join("") };
    Ok(format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>{STYLE}</style></head>\n<body><div class=\"src\">{} · {}</div>{content}</body></html>",
        esc(&name),
        esc(&abs.to_string_lossy()),
        esc(&t("pojednostavljeni prikaz (tekst, tablice, slike, bilješke)"))
    ))
}

mod docx {
    //! A small Word reader in the spirit of mammoth: headings, paragraphs, bold/italic/underline/strike,
    //! sub/superscript, links, lists, tables, line breaks and embedded pictures. Layout is not kept.

    use super::{esc, image_mime, read_rels, zip_bytes, zip_text, Rel, Zip, B64};
    use base64::Engine;
    use quick_xml::events::{BytesStart, Event};
    use std::collections::HashMap;

    enum Block {
        Para { heading: Option<u8>, list: Option<(usize, bool)>, html: String },
        Table(String),
    }

    #[derive(Default)]
    struct Run {
        bold: bool,
        italic: bool,
        underline: bool,
        strike: bool,
        sup: bool,
        sub: bool,
        html: String,
    }

    #[derive(Default)]
    struct Para {
        style: Option<String>,
        ilvl: usize,
        num_id: Option<String>,
        html: String,
        has_image: bool,
    }

    struct Table {
        rows: Vec<Vec<String>>,
    }

    fn attr(e: &BytesStart, key: &str) -> Option<String> {
        e.attributes().flatten().find(|a| a.key.as_ref() == key).and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
    }

    fn on(e: &BytesStart) -> bool {
        !matches!(attr(e, "w:val").as_deref(), Some("0" | "false" | "off" | "none"))
    }

    /// Style id -> lowercased style name.
    fn styles(xml: &str) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let mut reader = quick_xml::Reader::from_str(xml);
        let mut id = None;
        loop {
            match reader.read_event() {
                Ok(Event::Start(e) | Event::Empty(e)) => match e.name().as_ref() {
                    "w:style" => id = attr(&e, "w:styleId"),
                    "w:name" => {
                        if let (Some(i), Some(n)) = (id.clone(), attr(&e, "w:val")) {
                            out.insert(i, n.to_lowercase());
                        }
                    }
                    _ => {}
                },
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        out
    }

    /// (numId, level) -> ordered list.
    fn numbering(xml: &str) -> HashMap<(String, usize), bool> {
        let mut abstracts: HashMap<String, HashMap<usize, bool>> = HashMap::new();
        let mut nums: Vec<(String, String)> = Vec::new();
        let mut reader = quick_xml::Reader::from_str(xml);
        let (mut abs_id, mut lvl, mut num_id) = (None::<String>, 0usize, None::<String>);
        loop {
            match reader.read_event() {
                Ok(Event::Start(e) | Event::Empty(e)) => match e.name().as_ref() {
                    "w:abstractNum" => abs_id = attr(&e, "w:abstractNumId"),
                    "w:lvl" => lvl = attr(&e, "w:ilvl").and_then(|v| v.parse().ok()).unwrap_or(0),
                    "w:numFmt" => {
                        if let Some(a) = &abs_id {
                            let ordered = attr(&e, "w:val").is_some_and(|v| v != "bullet" && v != "none");
                            abstracts.entry(a.clone()).or_default().insert(lvl, ordered);
                        }
                    }
                    "w:num" => num_id = attr(&e, "w:numId"),
                    "w:abstractNumId" => {
                        if let (Some(n), Some(a)) = (num_id.clone(), attr(&e, "w:val")) {
                            nums.push((n, a));
                        }
                    }
                    _ => {}
                },
                Ok(Event::End(e)) if e.name().as_ref() == "w:abstractNum" => abs_id = None,
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        let mut out = HashMap::new();
        for (n, a) in nums {
            for (l, ordered) in abstracts.get(&a).into_iter().flatten() {
                out.insert((n.clone(), *l), *ordered);
            }
        }
        out
    }

    fn heading_of(style: &str, names: &HashMap<String, String>) -> Option<u8> {
        let name = names.get(style).cloned().unwrap_or_else(|| style.to_lowercase());
        if name == "title" {
            return Some(1);
        }
        let n = name.strip_prefix("heading").map(str::trim)?;
        n.parse::<u8>().ok().filter(|n| (1..=6).contains(n))
    }

    fn render_blocks(blocks: Vec<Block>) -> String {
        let mut out = String::new();
        let mut stack: Vec<bool> = Vec::new();
        let close = |out: &mut String, ordered: bool| out.push_str(if ordered { "</li></ol>" } else { "</li></ul>" });
        for b in blocks {
            match b {
                Block::Para { list: Some((level, ordered)), html, .. } => {
                    while stack.len() > level + 1 {
                        let o = stack.pop().unwrap();
                        close(&mut out, o);
                    }
                    if stack.len() == level + 1 {
                        if stack[level] == ordered {
                            out.push_str("</li>");
                        } else {
                            let o = stack.pop().unwrap();
                            close(&mut out, o);
                        }
                    }
                    while stack.len() < level + 1 {
                        out.push_str(if ordered { "<ol>" } else { "<ul>" });
                        stack.push(ordered);
                    }
                    out.push_str("<li>");
                    out.push_str(&html);
                }
                other => {
                    while let Some(o) = stack.pop() {
                        close(&mut out, o);
                    }
                    match other {
                        Block::Para { heading: Some(h), html, .. } => out.push_str(&format!("<h{h}>{html}</h{h}>")),
                        Block::Para { html, .. } => out.push_str(&format!("<p>{html}</p>")),
                        Block::Table(html) => out.push_str(&html),
                    }
                }
            }
        }
        while let Some(o) = stack.pop() {
            close(&mut out, o);
        }
        out
    }

    struct Ctx<'a> {
        zip: &'a mut Zip,
        rels: HashMap<String, Rel>,
        styles: HashMap<String, String>,
        numbering: HashMap<(String, usize), bool>,
        /// Body, then one entry per open table cell.
        sinks: Vec<Vec<Block>>,
        tables: Vec<Table>,
        para: Option<Para>,
        run: Option<Run>,
        in_rpr: bool,
        in_text: bool,
        /// Inside deleted text, field instructions or a compatibility fallback: ignored.
        skip: usize,
        links: Vec<bool>,
    }

    impl Ctx<'_> {
        fn open(&mut self, e: &BytesStart, empty: bool) {
            let name = e.name();
            let name = name.as_ref();
            if self.skip > 0 {
                if !empty {
                    self.skip += 1;
                }
                return;
            }
            match name {
                "w:del" | "w:instrText" | "mc:Fallback" | "w:footnoteReference" | "w:endnoteReference" if !empty => self.skip = 1,
                "w:p" if !empty => self.para = Some(Para::default()),
                "w:pStyle" => {
                    if let Some(p) = &mut self.para {
                        p.style = attr(e, "w:val");
                    }
                }
                "w:ilvl" => {
                    if let Some(p) = &mut self.para {
                        p.ilvl = attr(e, "w:val").and_then(|v| v.parse().ok()).unwrap_or(0);
                    }
                }
                "w:numId" => {
                    if let Some(p) = &mut self.para {
                        p.num_id = attr(e, "w:val").filter(|v| v != "0");
                    }
                }
                "w:r" if !empty => self.run = Some(Run::default()),
                "w:rPr" if !empty => self.in_rpr = true,
                "w:b" | "w:i" | "w:u" | "w:strike" | "w:dstrike" | "w:vertAlign" if self.in_rpr => {
                    if let Some(r) = &mut self.run {
                        match name {
                            "w:b" => r.bold = on(e),
                            "w:i" => r.italic = on(e),
                            "w:u" => r.underline = on(e),
                            "w:vertAlign" => {
                                let v = attr(e, "w:val").unwrap_or_default();
                                r.sup = v == "superscript";
                                r.sub = v == "subscript";
                            }
                            _ => r.strike = on(e),
                        }
                    }
                }
                "w:t" if !empty => self.in_text = true,
                "w:tab" if self.run.is_some() && !self.in_rpr => self.push_run("\t"),
                "w:br" | "w:cr" if self.run.is_some() => self.push_run("<br>"),
                "w:hyperlink" if !empty => {
                    let href = attr(e, "r:id")
                        .and_then(|id| self.rels.get(&id).map(|r| r.target.clone()))
                        .or_else(|| attr(e, "w:anchor").map(|a| format!("#{a}")));
                    if let (Some(href), Some(p)) = (&href, &mut self.para) {
                        p.html.push_str(&format!(r#"<a href="{}">"#, esc(href)));
                    }
                    self.links.push(href.is_some());
                }
                "a:blip" | "v:imagedata" => {
                    let id = attr(e, "r:embed").or_else(|| attr(e, "r:id"));
                    let Some(rel) = id.and_then(|id| self.rels.get(&id)).filter(|r| !r.external) else { return };
                    let target = rel.target.clone();
                    let mime = image_mime(target.rsplit('.').next().unwrap_or_default());
                    if let (Some(mime), Some(data)) = (mime, zip_bytes(self.zip, &target)) {
                        let img = format!(r#"<img src="data:{mime};base64,{}">"#, B64.encode(data));
                        if let Some(p) = &mut self.para {
                            p.has_image = true;
                            match &mut self.run {
                                Some(r) => r.html.push_str(&img),
                                None => p.html.push_str(&img),
                            }
                        }
                    }
                }
                "w:tbl" if !empty => self.tables.push(Table { rows: Vec::new() }),
                "w:tr" if !empty => {
                    if let Some(tb) = self.tables.last_mut() {
                        tb.rows.push(Vec::new());
                    }
                }
                "w:tc" if !empty => self.sinks.push(Vec::new()),
                _ => {}
            }
        }

        fn push_run(&mut self, html: &str) {
            if let Some(r) = &mut self.run {
                r.html.push_str(html);
            } else if let Some(p) = &mut self.para {
                p.html.push_str(html);
            }
        }

        fn close(&mut self, name: &str) {
            if self.skip > 0 {
                self.skip -= 1;
                return;
            }
            match name {
                "w:t" => self.in_text = false,
                "w:rPr" => self.in_rpr = false,
                "w:r" => {
                    let (Some(r), Some(p)) = (self.run.take(), &mut self.para) else { return };
                    let mut html = r.html;
                    for (flag, tag) in [(r.sub, "sub"), (r.sup, "sup"), (r.strike, "s"), (r.underline, "u"), (r.italic, "em"), (r.bold, "strong")] {
                        if flag && !html.is_empty() {
                            html = format!("<{tag}>{html}</{tag}>");
                        }
                    }
                    p.html.push_str(&html);
                }
                "w:hyperlink" => {
                    if self.links.pop() == Some(true) {
                        if let Some(p) = &mut self.para {
                            p.html.push_str("</a>");
                        }
                    }
                }
                "w:p" => {
                    let Some(p) = self.para.take() else { return };
                    let text = p.html.replace("<br>", "");
                    if text.trim().is_empty() && !p.has_image {
                        return;
                    }
                    let heading = p.style.as_deref().and_then(|s| heading_of(s, &self.styles));
                    let list = p.num_id.as_ref().filter(|_| heading.is_none()).map(|n| (p.ilvl, self.numbering.get(&(n.clone(), p.ilvl)).copied().unwrap_or(false)));
                    if let Some(sink) = self.sinks.last_mut() {
                        sink.push(Block::Para { heading, list, html: p.html });
                    }
                }
                "w:tc" => {
                    if self.sinks.len() > 1 {
                        let cell = render_blocks(self.sinks.pop().unwrap_or_default());
                        if let Some(row) = self.tables.last_mut().and_then(|t| t.rows.last_mut()) {
                            row.push(cell);
                        }
                    }
                }
                "w:tbl" => {
                    let Some(tb) = self.tables.pop() else { return };
                    let rows: String = tb.rows.iter().map(|r| format!("<tr>{}</tr>", r.iter().map(|c| format!("<td>{c}</td>")).collect::<String>())).collect();
                    if let Some(sink) = self.sinks.last_mut() {
                        sink.push(Block::Table(format!("<table>{rows}</table>")));
                    }
                }
                _ => {}
            }
        }
    }

    pub fn to_html(zip: &mut Zip) -> anyhow::Result<String> {
        let doc = zip_text(zip, "word/document.xml").ok_or_else(|| anyhow::anyhow!("word/document.xml is missing"))?;
        let rels = read_rels(zip, "word/document.xml");
        let styles = styles(&zip_text(zip, "word/styles.xml").unwrap_or_default());
        let numbering = numbering(&zip_text(zip, "word/numbering.xml").unwrap_or_default());
        let mut ctx = Ctx {
            zip,
            rels,
            styles,
            numbering,
            sinks: vec![Vec::new()],
            tables: Vec::new(),
            para: None,
            run: None,
            in_rpr: false,
            in_text: false,
            skip: 0,
            links: Vec::new(),
        };
        let mut reader = quick_xml::Reader::from_str(&doc);
        loop {
            match reader.read_event()? {
                Event::Start(e) => ctx.open(&e, false),
                Event::Empty(e) => ctx.open(&e, true),
                Event::End(e) => ctx.close(e.name().as_ref()),
                Event::Text(txt) if ctx.in_text && ctx.skip == 0 => ctx.push_run(&esc(&txt.xml10_content())),
                Event::GeneralRef(r) if ctx.in_text && ctx.skip == 0 => {
                    let s = match r.resolve_char_ref() {
                        Ok(Some(c)) => c.to_string(),
                        _ => quick_xml::escape::resolve_predefined_entity(&r).unwrap_or_default().to_string(),
                    };
                    ctx.push_run(&esc(&s));
                }
                Event::Eof => break,
                _ => {}
            }
        }
        Ok(render_blocks(ctx.sinks.swap_remove(0)))
    }
}

fn cell_text(c: &calamine::Data) -> String {
    use calamine::Data;
    match c {
        Data::Empty => String::new(),
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::Float(f) => f.to_string(),
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Data::DateTime(d) => match d.as_datetime() {
            Some(dt) if dt.format("%H:%M:%S").to_string() == "00:00:00" => dt.format("%Y-%m-%d").to_string(),
            Some(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
            None => d.as_f64().to_string(),
        },
        Data::Error(e) => e.to_string(),
    }
}

fn table_html(rows: &[Vec<String>]) -> String {
    let body: String = rows.iter().map(|r| format!("<tr>{}</tr>", r.iter().map(|c| format!("<td>{}</td>", esc(c))).collect::<String>())).collect();
    format!("<table>{body}</table>")
}

/// Rows from the top-left cell, like the sheet's used range in Excel.
fn sheet_rows(range: &calamine::Range<calamine::Data>) -> Vec<Vec<String>> {
    let Some((r0, c0)) = range.start() else { return Vec::new() };
    let pad: Vec<String> = vec![String::new(); c0 as usize];
    let mut rows: Vec<Vec<String>> = vec![Vec::new(); r0 as usize];
    rows.extend(range.rows().map(|r| pad.iter().cloned().chain(r.iter().map(cell_text)).collect()));
    rows
}

/// CSV/TSV with quoted fields.
fn parse_delimited(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let (mut row, mut field, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == sep {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn sheet(name: &str, rows: &[Vec<String>]) -> String {
    format!(r#"<div class="sheet"><h2>{}</h2>{}</div>"#, esc(name), table_html(rows))
}

pub(crate) fn markdown_html(md: &str) -> String {
    use pulldown_cmark::{html, Options, Parser};
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    let mut out = String::new();
    html::push_html(&mut out, Parser::new_ext(md, opts));
    out
}

const TEXT_EXTENSIONS: &[&str] = &["txt", "log", "json", "yaml", "yml", "ts", "js", "py", "cs", "java", "xml", "ini", "toml"];

/// The HTML page for a file that cannot be shown as it is; None for PDFs, images, HTML and unknown types.
pub fn render_html(abs: &Path) -> Result<Option<String>> {
    let ext = abs.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = abs.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let src = abs.to_string_lossy();
    Ok(Some(match ext.as_str() {
        "pptx" | "ppsx" => render_pptx(abs)?,
        "docx" => {
            let mut zip = zip::ZipArchive::new(std::fs::File::open(abs)?)?;
            wrap(&name, &docx::to_html(&mut zip)?, false, &src)
        }
        "xlsx" | "xlsm" | "xls" | "ods" => {
            use calamine::Reader;
            let mut wb = calamine::open_workbook_auto(abs).context("spreadsheet")?;
            let mut parts = String::new();
            for sn in wb.sheet_names() {
                let rows = wb.worksheet_range(&sn).map(|r| sheet_rows(&r)).unwrap_or_default();
                parts.push_str(&sheet(&sn, &rows));
            }
            wrap(&name, &parts, true, &src)
        }
        "csv" | "tsv" => {
            let text = String::from_utf8_lossy(&std::fs::read(abs)?).into_owned();
            let rows = parse_delimited(&text, if ext == "tsv" { '\t' } else { ',' });
            wrap(&name, &sheet("Sheet1", &rows), true, &src)
        }
        "md" | "markdown" => wrap(&name, &markdown_html(&std::fs::read_to_string(abs)?), false, &src),
        e if TEXT_EXTENSIONS.contains(&e) => {
            let txt = String::from_utf8_lossy(&std::fs::read(abs)?).into_owned();
            wrap(&name, &format!("<pre><code>{}</code></pre>", esc(&txt)), false, &src)
        }
        _ => return Ok(None),
    }))
}

/// Converted temp page URL -> the file it shows, so a quote from it can name the real file.
fn sources() -> &'static Mutex<HashMap<String, String>> {
    static SOURCES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    SOURCES.get_or_init(Default::default)
}

/// A URL the webview can load for the absolute file path (file:// or a generated HTML file).
pub async fn to_viewable_url(abs: &str) -> Result<String> {
    let abs = abs.to_string();
    tokio::task::spawn_blocking(move || {
        let path = Path::new(&abs);
        let Some(html) = render_html(path)? else { return Ok(util::file_url(path)) };
        use sha1::{Digest, Sha1};
        let mtime = std::fs::metadata(path).map(|m| util::mtime_ms(&m)).unwrap_or(0);
        let digest = Sha1::digest(format!("{abs}{mtime}").as_bytes());
        let key: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        let dir = util::temp_dir("docs");
        std::fs::create_dir_all(&dir)?;
        let out = dir.join(format!("{key}.html"));
        std::fs::write(&out, html)?;
        let url = util::file_url(&out);
        sources().lock().unwrap().insert(url.clone(), abs.clone());
        Ok(url)
    })
    .await?
}

/// The original file path behind a URL made by `to_viewable_url`, so "ask" and element refs name the real file.
pub fn source_of_viewable_url(url: &str) -> Option<String> {
    sources().lock().unwrap().get(url).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_zip(path: &Path, parts: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, body) in parts {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

    #[test]
    fn renders_word_documents() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.docx");
        let doc = format!(
            r#"<?xml version="1.0"?><w:document {W}><w:body>
            <w:p><w:pPr><w:pStyle w:val="Naslov1"/></w:pPr><w:r><w:t>Naslov &amp; više</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>debelo</w:t></w:r><w:r><w:t xml:space="preserve"> i </w:t></w:r><w:r><w:rPr><w:i/><w:b w:val="0"/></w:rPr><w:t>koso</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>prvi</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>pod</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>drugi</w:t></w:r></w:p>
            <w:p/>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:hyperlink r:id="rId9"><w:r><w:t>link</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:del><w:r><w:delText>staro</w:delText></w:r></w:del><w:r><w:t>kraj</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles {W}><w:style w:type="paragraph" w:styleId="Naslov1"><w:name w:val="heading 1"/></w:style></w:styles>"#);
        let numbering = format!(
            r#"<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
        let rels = r#"<Relationships><Relationship Id="rId9" Type="http://x/hyperlink" Target="https://example.com/?a=1&amp;b=2" TargetMode="External"/></Relationships>"#;
        make_zip(&p, &[("word/document.xml", &doc), ("word/styles.xml", &styles), ("word/numbering.xml", &numbering), ("word/_rels/document.xml.rels", rels)]);
        let html = render_html(&p).unwrap().unwrap();
        let body = html.split("<div class=\"page\">").nth(1).unwrap();
        assert!(body.starts_with("<h1>Naslov &amp; više</h1><p><strong>debelo</strong> i <em>koso</em></p>"), "{body}");
        assert!(body.contains("<ol><li>prvi<ul><li>pod</li></ul></li><li>drugi</li></ol>"), "{body}");
        assert!(body.contains(r#"<table><tr><td><p>A1</p></td><td><p><a href="https://example.com/?a=1&amp;b=2">link</a></p></td></tr></table>"#), "{body}");
        assert!(body.contains("<p>kraj</p>") && !body.contains("staro"), "{body}");
    }

    #[test]
    fn renders_slides() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.pptx");
        let slide = r#"<p:sld><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><a:p><a:r><a:t>Naslov</a:t></a:r></a:p></p:sp><p:sp><a:p><a:pPr lvl="1"/><a:r><a:t>Točka &lt;1&gt;</a:t></a:r></a:p></p:sp></p:sld>"#;
        make_zip(&p, &[("ppt/presentation.xml", "<p:presentation/>"), ("ppt/slides/slide1.xml", slide)]);
        let html = render_html(&p).unwrap().unwrap();
        assert!(html.contains(r#"<section class="slide"><h2>Naslov</h2><p style="margin-left:24px">Točka &lt;1&gt;</p><span class="no">1 / 1</span></section>"#), "{html}");
    }

    #[test]
    fn renders_tables_markdown_and_text_and_passes_the_rest_through() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("a.csv");
        std::fs::write(&csv, "ime,opis\nAna,\"a, \"\"b\"\"\"\n").unwrap();
        assert!(render_html(&csv).unwrap().unwrap().contains("<tr><td>ime</td><td>opis</td></tr><tr><td>Ana</td><td>a, &quot;b&quot;</td></tr>"));
        let md = dir.path().join("a.md");
        std::fs::write(&md, "# Hej\n\n| a | b |\n|---|---|\n| 1 | 2 |\n").unwrap();
        let html = render_html(&md).unwrap().unwrap();
        assert!(html.contains("<h1>Hej</h1>") && html.contains("<table>"));
        let txt = dir.path().join("a.json");
        std::fs::write(&txt, "{\"a\": \"<b>\"}").unwrap();
        assert!(render_html(&txt).unwrap().unwrap().contains("<pre><code>{&quot;a&quot;: &quot;&lt;b&gt;&quot;}</code></pre>"));
        assert!(render_html(&dir.path().join("a.pdf")).unwrap().is_none());
    }

    /// Renders a real file for a look: `MYMUX_TEST_DOC=<path> cargo test -p mymux-store real_document -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn renders_a_real_document() {
        let p = std::env::var("MYMUX_TEST_DOC").unwrap();
        let html = render_html(Path::new(&p)).unwrap().unwrap();
        let body = re(r"data:[^\x22]+").replace_all(&html[html.find("<body>").unwrap_or(0)..], "data:…");
        println!("{} bytes\n{}", html.len(), body.chars().take(3000).collect::<String>());
    }

    #[tokio::test]
    async fn remembers_the_source_of_converted_pages() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("b.md");
        std::fs::write(&md, "x").unwrap();
        let abs = md.to_string_lossy().into_owned();
        let url = to_viewable_url(&abs).await.unwrap();
        assert!(url.starts_with("file:///") && url.ends_with(".html"));
        assert_eq!(source_of_viewable_url(&url), Some(abs));
        let pdf = dir.path().join("c.pdf").to_string_lossy().into_owned();
        assert!(to_viewable_url(&pdf).await.unwrap().ends_with("/c.pdf"));
    }
}
