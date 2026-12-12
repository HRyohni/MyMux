//! Chat markdown (GFM: tables, task lists, strikethrough, bare links) with highlighted code blocks,
//! copy buttons, and file paths that become links once they are known to exist.

use super::common::{CopyButton, Icon};
use super::icons;
use crate::actions::open_file_in_panel;
use crate::state::paths::{looks_like_path, path_bases, strip_line, PROSE_PATH};
use dioxus::prelude::*;
use mymux_core::{t, tv};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use regex::Regex;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use syntect::html::{ClassStyle, ClassedHTMLGenerator};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

/// The session a piece of chat UI belongs to; absent in detached views (plan review).
#[derive(Clone, PartialEq)]
pub struct SessionCtx {
    pub session_id: String,
    pub cwd: String,
}

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// Loads the syntax definitions in the background so the first code block does not wait for them.
pub fn warm_up() {
    std::thread::spawn(|| LazyLock::force(&SYNTAXES));
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Highlighted HTML for a known language; plain escaped text otherwise (no guessing).
pub fn highlight(code: &str, lang: Option<&str>) -> String {
    let Some(syntax) = lang.filter(|l| !l.is_empty()).and_then(|l| SYNTAXES.find_syntax_by_token(l)) else { return escape_html(code) };
    let mut gen = ClassedHTMLGenerator::new_with_class_style(syntax, &SYNTAXES, ClassStyle::SpacedPrefixed { prefix: "hl-" });
    for line in LinesWithEndings::from(code) {
        if gen.parse_html_for_line_which_includes_newline(line).is_err() {
            return escape_html(code);
        }
    }
    gen.finalize()
}

#[component]
pub fn CodeBlock(code: String, lang: Option<String>) -> Element {
    let html = use_memo(use_reactive!(|(code, lang)| highlight(&code, lang.as_deref())));
    rsx! {
        div { class: "rounded-[10px] border border-border overflow-hidden bg-bg-code",
            div { class: "flex items-center h-7 pl-3 pr-1 border-b border-border text-[11px] text-fg-faint font-mono select-none",
                span { class: "flex-1", {lang.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| t("tekst"))} }
                CopyButton { text: code.clone(), title: t("Kopiraj kod") }
            }
            pre { code { dangerous_inner_html: html() } }
        }
    }
}

type Resolved = Option<(String, bool)>;

thread_local! {
    static RESOLVE_CACHE: RefCell<HashMap<String, (Instant, Resolved)>> = RefCell::new(HashMap::new());
}

/// Where a path mentioned in chat exists; remembered briefly so re-renders while streaming stay cheap.
async fn resolve_cached(cwd: String, bases: Vec<String>, path: String) -> Resolved {
    let key = format!("{cwd}\n{}\n{path}", bases.join("|"));
    if let Some(hit) = RESOLVE_CACHE.with(|c| c.borrow().get(&key).filter(|(at, _)| at.elapsed() < Duration::from_secs(30)).map(|(_, r)| r.clone())) {
        return hit;
    }
    let res = mymux_store::files::resolve_existing(&cwd, &bases, &path).await;
    RESOLVE_CACHE.with(|c| c.borrow_mut().insert(key, (Instant::now(), res.clone())));
    res
}

/// A path from the message: clickable once it is known to exist. Ctrl+click opens it in its own app.
#[component]
fn PathRef(path: String, bases: Rc<Vec<String>>, code: bool, children: Element) -> Element {
    let ctx = try_use_context::<SessionCtx>();
    let cwd = ctx.as_ref().map(|c| c.cwd.clone()).unwrap_or_default();
    let clean = strip_line(path.trim());
    let target = use_resource(use_reactive!(|(cwd, bases, clean)| resolve_cached(cwd, (*bases).clone(), clean)));
    let resolved = target.read().clone().flatten();
    let Some((abs, dir)) = resolved else {
        return if code { rsx! { code { {children} } } } else { rsx! { {children} } };
    };
    let title = if dir {
        tv("Otvori mapu {path}", &[("path", &abs)])
    } else {
        tv("Otvori {path} (Ctrl+klik: u zadanoj aplikaciji)", &[("path", &abs)])
    };
    rsx! {
        a {
            href: "#",
            class: "md-path",
            title,
            onclick: move |e| {
                e.prevent_default();
                e.stop_propagation();
                match &ctx {
                    Some(c) if !dir && !e.modifiers().ctrl() => open_file_in_panel(&c.session_id, &c.cwd, &abs),
                    _ => crate::browser::open_path(&abs),
                }
            },
            if code {
                code { {children} }
            } else {
                {children}
            }
        }
    }
}

/// The parsed markdown, built from pulldown-cmark events.
#[derive(Debug, Clone, PartialEq)]
enum Md {
    El(&'static str, Vec<Md>),
    OrderedList(u64, Vec<Md>),
    Cell(bool, Vec<Md>),
    Task(bool),
    Text(String),
    Code(String),
    CodeBlock(Option<String>, String),
    Link(String, Vec<Md>),
    Path(String, Vec<Md>, bool),
    Image(String, String),
    Break,
    Rule,
}

/// Bare URLs (GFM autolinks) and absolute Windows paths in plain text.
static BARE_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:https?://|www\.)[^\s<]*[^\s<.,:;"')\]!?]"#).unwrap());

fn split_text(text: &str, out: &mut Vec<Md>) {
    let mut marks: Vec<(usize, usize, bool)> = BARE_URL.find_iter(text).map(|m| (m.start(), m.end(), true)).collect();
    for m in PROSE_PATH.find_iter(text) {
        if !marks.iter().any(|(s, e, _)| m.start() < *e && m.end() > *s) {
            marks.push((m.start(), m.end(), false));
        }
    }
    marks.sort_by_key(|m| m.0);
    let mut last = 0;
    for (s, e, url) in marks {
        if s > last {
            out.push(Md::Text(text[last..s].to_string()));
        }
        let piece = text[s..e].to_string();
        if url {
            let href = if piece.starts_with("www.") { format!("http://{piece}") } else { piece.clone() };
            out.push(Md::Link(href, vec![Md::Text(piece)]));
        } else {
            out.push(Md::Path(piece.clone(), vec![Md::Text(piece)], false));
        }
        last = e;
    }
    if last < text.len() {
        out.push(Md::Text(text[last..].to_string()));
    }
}

fn parse(text: &str) -> Vec<Md> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    // A stack of open containers; the bottom one is the document.
    let mut stack: Vec<(Option<Tag>, Vec<Md>)> = vec![(None, vec![])];
    let mut code: Option<(Option<String>, String)> = None;
    let mut in_head = false;
    let mut link_depth = 0;
    for ev in Parser::new_ext(text, opts) {
        if let Some((_, buf)) = code.as_mut() {
            match ev {
                Event::Text(t) => buf.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let (lang, body) = code.take().unwrap();
                    let body = body.strip_suffix('\n').map(str::to_string).unwrap_or(body);
                    stack.last_mut().unwrap().1.push(Md::CodeBlock(lang, body));
                }
                _ => {}
            }
            continue;
        }
        let top = &mut stack.last_mut().unwrap().1;
        match ev {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().map(str::to_string),
                    CodeBlockKind::Indented => None,
                };
                code = Some((lang, String::new()));
            }
            Event::Start(tag) => {
                match &tag {
                    Tag::TableHead => in_head = true,
                    Tag::Link { .. } => link_depth += 1,
                    _ => {}
                }
                stack.push((Some(tag), vec![]));
            }
            Event::End(end) => {
                let (tag, children) = stack.pop().unwrap();
                let Some(tag) = tag else { continue };
                let node = match tag {
                    Tag::Paragraph => Md::El("p", children),
                    Tag::Heading { level, .. } => Md::El(
                        match level {
                            HeadingLevel::H1 => "h1",
                            HeadingLevel::H2 => "h2",
                            HeadingLevel::H3 => "h3",
                            HeadingLevel::H4 => "h4",
                            HeadingLevel::H5 => "h5",
                            HeadingLevel::H6 => "h6",
                        },
                        children,
                    ),
                    Tag::BlockQuote(_) => Md::El("blockquote", children),
                    Tag::List(Some(start)) => Md::OrderedList(start, children),
                    Tag::List(None) => Md::El("ul", children),
                    Tag::Item => {
                        if matches!(children.first(), Some(Md::Task(_))) {
                            Md::El("li.task", children)
                        } else {
                            Md::El("li", children)
                        }
                    }
                    Tag::Table(_) => {
                        // The head's cells come first; wrap them and the body rows.
                        let mut it = children.into_iter();
                        let head = it.next().map(|h| vec![h]).unwrap_or_default();
                        Md::El("table", vec![Md::El("thead", head), Md::El("tbody", it.collect())])
                    }
                    Tag::TableHead => {
                        in_head = false;
                        Md::El("tr", children)
                    }
                    Tag::TableRow => Md::El("tr", children),
                    Tag::TableCell => Md::Cell(in_head, children),
                    Tag::Emphasis => Md::El("em", children),
                    Tag::Strong => Md::El("strong", children),
                    Tag::Strikethrough => Md::El("del", children),
                    Tag::Superscript => Md::El("sup", children),
                    Tag::Subscript => Md::El("sub", children),
                    Tag::Link { dest_url, .. } => {
                        link_depth -= 1;
                        Md::Link(dest_url.to_string(), children)
                    }
                    Tag::Image { dest_url, .. } => {
                        let alt = children.iter().map(text_of).collect::<String>();
                        Md::Image(dest_url.to_string(), alt)
                    }
                    Tag::FootnoteDefinition(_) => Md::El("div", children),
                    _ => Md::El("span", children),
                };
                let _ = end;
                stack.last_mut().unwrap().1.push(node);
            }
            Event::Text(text) => {
                if link_depth > 0 {
                    top.push(Md::Text(text.to_string()));
                } else {
                    split_text(&text, top);
                }
            }
            Event::Code(c) => {
                if link_depth == 0 && looks_like_path(&c) {
                    top.push(Md::Path(c.to_string(), vec![Md::Text(c.to_string())], true));
                } else {
                    top.push(Md::Code(c.to_string()));
                }
            }
            Event::SoftBreak => top.push(Md::Text("\n".into())),
            Event::HardBreak => top.push(Md::Break),
            Event::Rule => top.push(Md::Rule),
            Event::TaskListMarker(done) => top.push(Md::Task(done)),
            Event::FootnoteReference(name) => top.push(Md::El("sup", vec![Md::Text(name.to_string())])),
            Event::InlineMath(m) | Event::DisplayMath(m) => top.push(Md::Code(m.to_string())),
            // Raw HTML is not rendered, like react-markdown without rehype-raw.
            Event::Html(_) | Event::InlineHtml(_) => {}
            Event::Start(_) => unreachable!(),
        }
    }
    while stack.len() > 1 {
        let (_, children) = stack.pop().unwrap();
        stack.last_mut().unwrap().1.extend(children);
    }
    stack.pop().unwrap().1
}

fn text_of(n: &Md) -> String {
    match n {
        Md::Text(t) | Md::Code(t) => t.clone(),
        Md::El(_, c) | Md::OrderedList(_, c) | Md::Cell(_, c) | Md::Link(_, c) | Md::Path(_, c, _) => c.iter().map(text_of).collect(),
        _ => String::new(),
    }
}

fn open_link(href: &str) {
    let lower = href.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
        crate::browser::open_path(href);
    }
}

fn render_all(nodes: &[Md], bases: &Rc<Vec<String>>) -> Element {
    rsx! {
        for n in nodes.iter() {
            {render(n, bases)}
        }
    }
}

fn render(n: &Md, bases: &Rc<Vec<String>>) -> Element {
    match n {
        Md::Text(t) => rsx! { "{t}" },
        Md::Code(c) => rsx! { code { "{c}" } },
        Md::Break => rsx! { br {} },
        Md::Rule => rsx! { hr {} },
        Md::Task(done) => rsx! { input { r#type: "checkbox", checked: *done, disabled: true } },
        Md::CodeBlock(lang, code) => rsx! { CodeBlock { code: code.clone(), lang: lang.clone() } },
        Md::Image(src, alt) => rsx! { img { src: "{src}", alt: "{alt}", class: "max-w-full rounded-lg" } },
        Md::Link(href, children) => {
            let h = href.clone();
            rsx! {
                a {
                    href: "{href}",
                    onclick: move |e| {
                        e.prevent_default();
                        open_link(&h);
                    },
                    {render_all(children, bases)}
                }
            }
        }
        Md::Path(path, children, code) => rsx! {
            PathRef { path: path.clone(), bases: bases.clone(), code: *code, {render_all(children, bases)} }
        },
        Md::OrderedList(start, children) => rsx! { ol { start: "{start}", {render_all(children, bases)} } },
        Md::Cell(true, children) => rsx! { th { {render_all(children, bases)} } },
        Md::Cell(false, children) => rsx! { td { {render_all(children, bases)} } },
        Md::El(tag, children) => {
            let c = render_all(children, bases);
            match *tag {
                "p" => rsx! { p { {c} } },
                "h1" => rsx! { h1 { {c} } },
                "h2" => rsx! { h2 { {c} } },
                "h3" => rsx! { h3 { {c} } },
                "h4" => rsx! { h4 { {c} } },
                "h5" => rsx! { h5 { {c} } },
                "h6" => rsx! { h6 { {c} } },
                "blockquote" => rsx! { blockquote { {c} } },
                "ul" => rsx! { ul { {c} } },
                "li" => rsx! { li { {c} } },
                "li.task" => rsx! { li { class: "task", {c} } },
                "table" => rsx! { table { {c} } },
                "thead" => rsx! { thead { {c} } },
                "tbody" => rsx! { tbody { {c} } },
                "tr" => rsx! { tr { {c} } },
                "em" => rsx! { em { {c} } },
                "strong" => rsx! { strong { {c} } },
                "del" => rsx! { del { {c} } },
                "sup" => rsx! { sup { {c} } },
                "sub" => rsx! { sub { {c} } },
                "div" => rsx! { div { {c} } },
                _ => rsx! { span { {c} } },
            }
        }
    }
}

#[component]
pub fn Markdown(text: String) -> Element {
    let parsed = use_memo(use_reactive!(|text| (Rc::new(parse(&text)), Rc::new(path_bases(&text)))));
    let (nodes, bases) = parsed();
    rsx! {
        div { class: "md text-[14.5px]", {render_all(&nodes, &bases)} }
    }
}

/// The icon that stands for "open externally", reused by the tool cards.
pub fn external_icon() -> Element {
    rsx! { Icon { svg: icons::EXTERNAL_LINK, size: 13 } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gfm_tables_tasks_and_code() {
        let md = parse("| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] gotovo\n\n```rust\nfn x() {}\n```\n");
        assert!(matches!(&md[0], Md::El("table", c) if c.len() == 2));
        assert!(matches!(&md[1], Md::El("ul", items) if matches!(&items[0], Md::El("li.task", _))));
        assert_eq!(md[2], Md::CodeBlock(Some("rust".into()), "fn x() {}".into()));
    }

    #[test]
    fn links_bare_urls_and_prose_paths_but_not_inside_links() {
        let md = parse("vidi https://x.hr/a. i C:\\tmp\\a.png, te [C:\\b\\c.txt](https://y.hr)");
        let Md::El("p", c) = &md[0] else { panic!() };
        assert!(c.iter().any(|n| matches!(n, Md::Link(h, _) if h == "https://x.hr/a")));
        assert!(c.iter().any(|n| matches!(n, Md::Path(p, _, false) if p == "C:\\tmp\\a.png")));
        assert!(!c.iter().any(|n| matches!(n, Md::Path(p, _, _) if p.contains("c.txt"))));
    }

    #[test]
    fn makes_path_like_inline_code_a_path() {
        let md = parse("u `src/main.rs:3` i `npm run dev`");
        let Md::El("p", c) = &md[0] else { panic!() };
        assert!(c.iter().any(|n| matches!(n, Md::Path(p, _, true) if p == "src/main.rs:3")));
        assert!(c.iter().any(|n| matches!(n, Md::Code(p) if p == "npm run dev")));
    }

    #[test]
    fn highlights_known_languages_only() {
        assert!(highlight("let x = 1;", Some("rust")).contains("hl-"));
        assert!(highlight("fn main() {}", Some("ts")).contains("hl-"));
        assert_eq!(highlight("<a>", Some("nepoznat")), "&lt;a&gt;");
    }
}
