//! The browser tools Claude uses on the session's visible browser panel (port of browserTools.ts)
//! and the saved-login tool (runLogin in credentials.ts), driven through `BrowserHost`.

use crate::mcp::{image_jpeg, object, text, ToolDef, ToolResult};
use anyhow::{anyhow, bail};
use async_trait::async_trait;
use mymux_core::debug_log::format_debug_log;
use mymux_core::types::{LoginAccount, LoginAnswer};
use mymux_core::{t, tv, BrowserHost};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_TEXT: usize = 12000;
/// `SessionBrowser.waitSettled` default.
const SETTLE_MS: u64 = 1500;

fn clip(s: &str, n: usize) -> String {
    let len = s.chars().count();
    if len <= n {
        return s.to_string();
    }
    let head: String = s.chars().take(n).collect();
    format!("{head}\n{}", tv("… (skraćeno, ukupno {n} znakova)", &[("n", &len)]))
}

fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn ref_selector(r: &str) -> String {
    format!("[data-mymux-ref=\"{}\"]", r.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Runs in the page: tags visible interactive elements with refs and lists them.
pub fn snapshot_script() -> String {
    let more = js(&t("… (više od 200 elemenata, prikazano prvih 200)"));
    r#"(() => {
  const sel = 'a[href], button, input, select, textarea, summary, [role="button"], [role="link"], [role="tab"], [role="menuitem"], [role="checkbox"], [role="radio"], [role="textbox"], [role="combobox"], [contenteditable="true"], [onclick]';
  const visible = (el) => { const r = el.getBoundingClientRect(); if (r.width < 2 || r.height < 2) return false; const s = getComputedStyle(el); return s.visibility !== 'hidden' && s.display !== 'none' && s.opacity !== '0'; };
  const label = (el) => (el.getAttribute('aria-label') || el.innerText || el.value || el.placeholder || el.alt || el.title || el.name || '').trim().replace(/\s+/g, ' ').slice(0, 80);
  document.querySelectorAll('[data-mymux-ref]').forEach((el) => el.removeAttribute('data-mymux-ref'));
  const out = []; let n = 0;
  for (const el of document.querySelectorAll(sel)) {
    if (!visible(el)) continue;
    n++; const ref = 'e' + n; el.setAttribute('data-mymux-ref', ref);
    const tag = el.tagName.toLowerCase();
    const role = el.getAttribute('role') || (tag === 'a' ? 'link' : tag === 'button' ? 'button' : tag === 'input' ? (el.type || 'text') : tag);
    let line = '[' + ref + '] ' + role + ' "' + label(el) + '"';
    if (tag === 'a' && el.href) line += ' -> ' + el.href.slice(0, 120);
    if ((tag === 'input' || tag === 'textarea') && el.value && el.type !== 'password') line += ' value="' + String(el.value).slice(0, 60) + '"';
    if (el.checked) line += ' [checked]';
    if (el.disabled) line += ' [disabled]';
    out.push(line);
    if (n >= 200) { out.push(MORE); break; }
  }
  return out.join('\n');
})()"#
        .replace("MORE", &more)
}

/// Runs in the page: an accessibility outline in the style of Playwright's ariaSnapshot
/// (roles, accessible names, headings, states, text), standing in for "Struktura stranice".
pub fn aria_script() -> &'static str {
    r#"(() => {
  const out = []; const MAX = 800;
  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'SVG', 'HEAD', 'META', 'LINK']);
  const LEAF = new Set(['link', 'button', 'heading', 'checkbox', 'radio', 'textbox', 'searchbox', 'combobox', 'listbox', 'img', 'option', 'slider', 'spinbutton', 'separator', 'progressbar', 'tab', 'menuitem', 'switch']);
  const FROM_CONTENT = new Set(['link', 'button', 'heading', 'tab', 'menuitem', 'option', 'checkbox', 'radio', 'switch']);
  const clean = (s) => (s || '').replace(/\s+/g, ' ').trim();
  const pad = (d) => '  '.repeat(d);
  const q = (s) => JSON.stringify(s);
  const sectioned = (el) => el.parentElement && el.parentElement.closest('article,aside,main,nav,section');
  const implicit = (el) => {
    const tag = el.tagName.toLowerCase();
    switch (tag) {
      case 'a': return el.hasAttribute('href') ? 'link' : null;
      case 'button': case 'summary': return 'button';
      case 'h1': case 'h2': case 'h3': case 'h4': case 'h5': case 'h6': return 'heading';
      case 'nav': return 'navigation';
      case 'main': return 'main';
      case 'header': return sectioned(el) ? null : 'banner';
      case 'footer': return sectioned(el) ? null : 'contentinfo';
      case 'aside': return 'complementary';
      case 'form': return 'form';
      case 'section': return el.getAttribute('aria-label') || el.getAttribute('aria-labelledby') ? 'region' : null;
      case 'article': return 'article';
      case 'dialog': return 'dialog';
      case 'ul': case 'ol': case 'menu': return 'list';
      case 'li': return 'listitem';
      case 'table': return 'table';
      case 'tr': return 'row';
      case 'td': return 'cell';
      case 'th': return 'columnheader';
      case 'img': return el.getAttribute('alt') === '' ? null : 'img';
      case 'p': return 'paragraph';
      case 'blockquote': return 'blockquote';
      case 'textarea': return 'textbox';
      case 'select': return el.multiple || el.size > 1 ? 'listbox' : 'combobox';
      case 'option': return 'option';
      case 'hr': return 'separator';
      case 'progress': return 'progressbar';
      case 'input': {
        const t = (el.type || 'text').toLowerCase();
        if (t === 'hidden') return null;
        if (['button', 'submit', 'reset', 'image'].includes(t)) return 'button';
        if (t === 'checkbox') return 'checkbox';
        if (t === 'radio') return 'radio';
        if (t === 'range') return 'slider';
        if (t === 'search') return 'searchbox';
        if (t === 'number') return 'spinbutton';
        return 'textbox';
      }
    }
    return null;
  };
  const hidden = (el) => {
    if (el.getAttribute('aria-hidden') === 'true' || el.hidden) return true;
    const s = getComputedStyle(el);
    return s.display === 'none' || s.visibility === 'hidden';
  };
  const name = (el, role) => {
    const l = el.getAttribute('aria-label'); if (clean(l)) return clean(l);
    const lb = el.getAttribute('aria-labelledby');
    if (lb) { const t = clean(lb.split(/\s+/).map((id) => (document.getElementById(id) || {}).innerText || '').join(' ')); if (t) return t; }
    const tag = el.tagName;
    if (tag === 'IMG') return clean(el.alt || el.title);
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') {
      if (el.labels && el.labels[0]) return clean(el.labels[0].innerText);
      if (['button', 'submit', 'reset'].includes(el.type)) return clean(el.value);
      return clean(el.placeholder || el.title);
    }
    if (FROM_CONTENT.has(role)) return clean(el.innerText).slice(0, 100);
    return clean(el.title);
  };
  const flush = (buf, d) => { const t = clean(buf.t); buf.t = ''; if (t && out.length < MAX) out.push(pad(d) + '- text: ' + q(t.slice(0, 300))); };
  const emit = (el, role, d) => {
    const n = name(el, role);
    let line = pad(d) + '- ' + role + (n ? ' ' + q(n) : '');
    if (role === 'heading') line += ' [level=' + (el.getAttribute('aria-level') || el.tagName.slice(1)) + ']';
    if (el.checked || el.getAttribute('aria-checked') === 'true') line += ' [checked]';
    if (el.disabled || el.getAttribute('aria-disabled') === 'true') line += ' [disabled]';
    const ex = el.getAttribute('aria-expanded'); if (ex) line += ' [expanded=' + ex + ']';
    if (LEAF.has(role)) {
      if ((role === 'textbox' || role === 'searchbox' || role === 'combobox') && el.value && el.type !== 'password') line += ': ' + q(String(el.value).slice(0, 100));
      out.push(line);
      return;
    }
    const at = out.length; out.push(line);
    const buf = { t: '' };
    walk(el, d + 1, buf);
    if (out.length === at + 1) { const t = clean(buf.t); if (t) out[at] += ': ' + q(t.slice(0, 300)); }
    else { out[at] += ':'; flush(buf, d + 1); }
  };
  const walk = (el, d, buf) => {
    for (const c of el.childNodes) {
      if (out.length >= MAX) return;
      if (c.nodeType === 3) { buf.t += ' ' + c.textContent; continue; }
      if (c.nodeType !== 1 || SKIP.has(c.tagName.toUpperCase()) || hidden(c)) continue;
      const role = c.getAttribute('role') || implicit(c);
      if (!role || role === 'presentation' || role === 'none' || role === 'generic') { walk(c, d, buf); continue; }
      flush(buf, d);
      emit(c, role, d);
    }
  };
  if (!document.body) return '';
  const buf = { t: '' };
  walk(document.body, 0, buf);
  flush(buf, 0);
  if (out.length >= MAX) out.push('- …');
  return out.join('\n');
})()"#
}

/// A key as CDP's Input.dispatchKeyEvent wants it.
#[derive(Debug, Clone, PartialEq)]
pub struct KeySpec {
    pub key: String,
    pub code: String,
    pub vk: u32,
    pub text: Option<String>,
    /// CDP modifier bits: Alt 1, Control 2, Meta 4, Shift 8.
    pub modifiers: u32,
}

/// Parses Playwright-style key names: "Enter", "PageDown", "a", "Control+f", "Shift+Tab".
pub fn parse_key(spec: &str) -> KeySpec {
    let (mods, key) = match spec.strip_suffix("++") {
        Some(rest) => (rest.split('+').collect::<Vec<_>>(), "+"),
        None => {
            let mut parts: Vec<&str> = spec.split('+').collect();
            let key = parts.pop().unwrap_or("");
            (parts, key)
        }
    };
    let mut modifiers = 0;
    for m in mods {
        modifiers |= match m.to_ascii_lowercase().as_str() {
            "alt" => 1,
            "control" | "ctrl" | "controlormeta" => 2,
            "meta" | "cmd" | "command" => 4,
            "shift" => 8,
            _ => 0,
        };
    }
    let named = |k: &str, vk: u32, text: Option<&str>| (k.to_string(), k.to_string(), vk, text.map(String::from));
    let (key, code, vk, text) = match key {
        "Enter" => named("Enter", 13, Some("\r")),
        "Tab" => named("Tab", 9, None),
        "Escape" | "Esc" => named("Escape", 27, None),
        "Backspace" => named("Backspace", 8, None),
        "Delete" => named("Delete", 46, None),
        "Insert" => named("Insert", 45, None),
        "ArrowUp" => named("ArrowUp", 38, None),
        "ArrowDown" => named("ArrowDown", 40, None),
        "ArrowLeft" => named("ArrowLeft", 37, None),
        "ArrowRight" => named("ArrowRight", 39, None),
        "PageUp" => named("PageUp", 33, None),
        "PageDown" => named("PageDown", 34, None),
        "Home" => named("Home", 36, None),
        "End" => named("End", 35, None),
        "Space" | " " => (" ".into(), "Space".into(), 32, Some(" ".into())),
        k if k.len() > 1 && k.starts_with('F') && k[1..].parse::<u32>().is_ok_and(|n| (1..=24).contains(&n)) => {
            let n: u32 = k[1..].parse().unwrap_or(1);
            (k.to_string(), k.to_string(), 111 + n, None)
        }
        k => {
            let c = k.chars().next().unwrap_or(' ');
            let upper = c.to_ascii_uppercase();
            let code = if c.is_ascii_alphabetic() {
                format!("Key{upper}")
            } else if c.is_ascii_digit() {
                format!("Digit{c}")
            } else {
                k.to_string()
            };
            let vk = if c.is_ascii_alphanumeric() { upper as u32 } else { 0 };
            let key = if modifiers & 8 != 0 && c.is_ascii_alphabetic() { upper.to_string() } else { k.to_string() };
            (key.clone(), code, vk, Some(key))
        }
    };
    // Shortcuts with Control/Alt/Meta type nothing.
    let text = if modifiers & 7 != 0 { None } else { text };
    KeySpec { key, code, vk, text, modifiers }
}

/// Asks the user whether Claude may sign in with a saved account (the login card in the chat).
#[async_trait]
pub trait LoginApprover: Send + Sync {
    /// `url` is the page with the login form.
    async fn ask(&self, account: &LoginAccount, url: &str) -> LoginAnswer;
}

/// How many entries of each kind `browser_console` returns.
const CONSOLE_LIMIT: usize = 100;

/// The browser tools of one session, plus browser_login.
pub struct BrowserTools {
    session_id: String,
    host: Arc<dyn BrowserHost>,
    on_activity: Arc<dyn Fn() + Send + Sync>,
    approver: Arc<dyn LoginApprover>,
    /// A login is typing into the page; the other tools wait so they cannot read the form.
    login_running: AtomicBool,
    /// Accounts the user allowed for the whole conversation.
    approved: Mutex<HashSet<String>>,
}

impl BrowserTools {
    pub fn new(session_id: &str, host: Arc<dyn BrowserHost>, on_activity: Arc<dyn Fn() + Send + Sync>, approver: Arc<dyn LoginApprover>) -> Self {
        Self { session_id: session_id.into(), host, on_activity, approver, login_running: AtomicBool::new(false), approved: Mutex::default() }
    }

    pub fn defs() -> Vec<ToolDef> {
        let s = || json!({ "type": "string" });
        let d = |desc: &str| json!({ "type": "string", "description": t(desc) });
        vec![
            ToolDef { name: "browser_navigate", description: t("Otvori URL u browser panelu koji korisnik vidi. Vraća naslov i kratki snapshot."), input_schema: object(&[("url", d("Puni URL ili domena"), true)]) },
            ToolDef { name: "browser_open_file", description: t("Otvori lokalnu datoteku (PDF, slika, HTML, tekst) u browser panelu da je korisnik vidi."), input_schema: object(&[("path", d("Apsolutna putanja ili relativna prema radnoj mapi"), true)]) },
            ToolDef { name: "browser_snapshot", description: t("Trenutni URL, naslov i popis vidljivih interaktivnih elemenata s referencama (e1, e2…) za klik/upis, plus struktura stranice."), input_schema: object(&[]) },
            ToolDef { name: "browser_get_text", description: t("Vrati vidljivi tekst stranice (innerText), skraćen."), input_schema: object(&[("maxChars", json!({ "type": "integer", "minimum": 500, "maximum": 60000 }), false)]) },
            ToolDef { name: "browser_click", description: t("Klikni element po referenci iz snapshota (npr. \"e12\"). Nakon navigacije reference zastarijevaju, napravi novi snapshot."), input_schema: object(&[("ref", s(), true)]) },
            ToolDef { name: "browser_type", description: t("Upiši tekst u polje po referenci. Opcionalno pritisni Enter nakon upisa."), input_schema: object(&[("ref", s(), true), ("text", s(), true), ("submit", json!({ "type": "boolean" }), false)]) },
            ToolDef { name: "browser_select", description: t("Odaberi opciju u <select> elementu po referenci (vrijednost ili vidljivi tekst)."), input_schema: object(&[("ref", s(), true), ("value", s(), true)]) },
            ToolDef { name: "browser_press", description: t("Pritisni tipku na stranici (npr. \"Enter\", \"Escape\", \"PageDown\", \"Control+f\")."), input_schema: object(&[("key", s(), true)]) },
            ToolDef { name: "browser_scroll", description: t("Skrolaj stranicu gore ili dolje za zadani broj piksela (zadano 600)."), input_schema: object(&[("direction", json!({ "type": "string", "enum": ["up", "down"] }), true), ("pixels", json!({ "type": "integer", "exclusiveMinimum": 0 }), false)]) },
            ToolDef { name: "browser_screenshot", description: t("Snimi sliku browser panela i vrati je kao sliku (koristi kad raspored ili vizualni sadržaj nije jasan iz snapshota)."), input_schema: object(&[]) },
            ToolDef { name: "browser_eval", description: t("Izvrši JavaScript izraz u stranici i vrati rezultat (JSON)."), input_schema: object(&[("script", s(), true)]) },
            ToolDef {
                name: "browser_console",
                description: t("Nedavne poruke konzole aktivnog taba (log, upozorenja i greške s datotekom i linijom) i neuspjeli mrežni zahtjevi (status 400 i više ili prekinuti: metoda, URL, status). Koristi za otklanjanje grešaka na stranici. Zapis počinje iznova sa svakom novom stranicom."),
                input_schema: object(&[("clear", json!({ "type": "boolean", "description": t("Isprazni zapis nakon čitanja, da sljedeći poziv pokaže samo novo") }), false)]),
            },
            ToolDef { name: "browser_back", description: t("Vrati se na prethodnu stranicu."), input_schema: object(&[]) },
            ToolDef {
                name: "browser_tabs",
                description: t("Upravljaj tabovima browser panela: popis (list), novi tab (new, opcionalno s URL-om), prebaci (select) ili zatvori (close) tab. Tab biraš po id-u ili rednom broju. Korisnik tabove vidi numerirane 1, 2, 3… slijeva nadesno i u porukama ih zove @tab1, @tab2… ili \"drugi tab\". Ostali browser alati rade na aktivnom tabu, pa se prije čitanja prebaci na tab o kojem korisnik govori."),
                input_schema: object(&[
                    ("action", json!({ "type": "string", "enum": ["list", "new", "select", "close"] }), true),
                    ("id", d("Id taba (npr. \"t3\") ili redni broj kako ga korisnik vidi (npr. \"2\")"), false),
                    ("url", s(), false),
                ]),
            },
            ToolDef { name: "browser_wait", description: t("Pričekaj zadani broj milisekundi ili dok se ne pojavi CSS selektor."), input_schema: object(&[("ms", json!({ "type": "integer", "minimum": 50, "maximum": 30000 }), false), ("selector", s(), false)]) },
            ToolDef {
                name: "browser_login",
                description: t("Prijavi se na trenutnu stranicu računom koji je korisnik spremio u mymuxu. Bez argumenta vraća popis računa. Prvo otvori stranicu za prijavu. Korisnik odobrava prijavu, a lozinku nikad ne vidiš. Nikad ne traži lozinku u razgovoru."),
                input_schema: object(&[("account", d("Naziv spremljenog računa"), false)]),
            },
        ]
    }

    /// None when `name` is not one of these tools.
    pub async fn call(&self, name: &str, a: &Value) -> Option<ToolResult> {
        let str_arg = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        if name == "browser_login" {
            return Some(self.login_tool(a.get("account").and_then(Value::as_str)).await);
        }
        if !Self::defs().iter().any(|d| d.name == name) {
            return None;
        }
        if self.login_running.load(Ordering::SeqCst) {
            return Some(Err(anyhow!(t("Prijava je u tijeku, pokušaj ponovno za trenutak"))));
        }
        (self.on_activity)();
        let sid = self.session_id.as_str();
        let h = &self.host;
        Some(match name {
            "browser_navigate" => async {
                h.navigate(sid, &str_arg("url")).await?;
                h.wait_settled(sid, SETTLE_MS).await;
                Ok(text(self.snapshot().await))
            }
            .await,
            "browser_open_file" => async {
                h.open_file(sid, &str_arg("path")).await?;
                h.wait_settled(sid, SETTLE_MS).await;
                let (url, title) = h.state(sid).await.map(|s| (s.url, s.title)).unwrap_or_default();
                let title = if title.is_empty() { t("(bez naslova)") } else { title };
                Ok(text(format!("{}\n{}", tv("Otvoreno: {url}", &[("url", &url)]), tv("Naslov: {title}", &[("title", &title)]))))
            }
            .await,
            "browser_snapshot" => Ok(text(self.snapshot().await)),
            "browser_get_text" => async {
                let body = h.eval(sid, "document.body ? document.body.innerText : ''").await?;
                let max = a.get("maxChars").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(MAX_TEXT);
                Ok(text(clip(body.as_str().unwrap_or_default(), max)))
            }
            .await,
            "browser_click" => async {
                self.click(&ref_selector(&str_arg("ref"))).await?;
                h.wait_settled(sid, 1000).await;
                Ok(text(self.snapshot().await))
            }
            .await,
            "browser_type" => async {
                let r = str_arg("ref");
                let sel = ref_selector(&r);
                self.fill(&sel, &str_arg("text")).await?;
                let submit = a.get("submit").and_then(Value::as_bool).unwrap_or(false);
                if submit {
                    self.press_on(&sel, "Enter").await?;
                    h.wait_settled(sid, 1000).await;
                }
                Ok(text(if submit { tv("Upisano u {ref} i poslano.", &[("ref", &r)]) } else { tv("Upisano u {ref}.", &[("ref", &r)]) }))
            }
            .await,
            "browser_select" => async {
                let (r, v) = (str_arg("ref"), str_arg("value"));
                self.select(&ref_selector(&r), &v).await?;
                Ok(text(tv("Odabrano \"{value}\" u {ref}.", &[("value", &v), ("ref", &r)])))
            }
            .await,
            "browser_press" => async {
                let k = str_arg("key");
                self.press(&k).await?;
                Ok(text(tv("Pritisnuto {key}.", &[("key", &k)])))
            }
            .await,
            "browser_scroll" => async {
                let px = a.get("pixels").and_then(Value::as_i64).unwrap_or(600);
                let dy = if str_arg("direction") == "up" { -px } else { px };
                self.wheel(dy).await;
                tokio::time::sleep(Duration::from_millis(250)).await;
                let pos = h.eval(sid, "Math.round(scrollY) + \" / \" + Math.round(document.documentElement.scrollHeight - innerHeight)").await?;
                Ok(text(tv("Skrolano. Pozicija: {pos}px.", &[("pos", &pos.as_str().unwrap_or_default())])))
            }
            .await,
            "browser_screenshot" => async {
                let r = h.cdp(sid, "Page.captureScreenshot", json!({ "format": "jpeg", "quality": 60 })).await?;
                let data = r.get("data").and_then(Value::as_str).ok_or_else(|| anyhow!("Page.captureScreenshot returned no data"))?;
                Ok(image_jpeg(data.to_string()))
            }
            .await,
            "browser_eval" => async {
                let r = self.evaluate(&str_arg("script")).await?;
                let s = match &r {
                    None => "undefined".to_string(),
                    Some(Value::String(s)) => s.clone(),
                    Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
                };
                Ok(text(clip(&s, MAX_TEXT)))
            }
            .await,
            "browser_console" => async {
                let clear = a.get("clear").and_then(Value::as_bool).unwrap_or(false);
                let log = h.debug_log(sid, clear).await?;
                Ok(text(format_debug_log(&log, CONSOLE_LIMIT)))
            }
            .await,
            "browser_back" => async {
                h.back(sid).await?;
                h.wait_settled(sid, SETTLE_MS).await;
                Ok(text(self.snapshot().await))
            }
            .await,
            "browser_tabs" => self.tabs(&str_arg("action"), a.get("id").and_then(Value::as_str), a.get("url").and_then(Value::as_str)).await,
            "browser_wait" => async {
                let ms = a.get("ms").and_then(Value::as_u64);
                match a.get("selector").and_then(Value::as_str) {
                    Some(sel) => self.wait_for(sel, ms.unwrap_or(10000)).await?,
                    None => tokio::time::sleep(Duration::from_millis(ms.unwrap_or(1000))).await,
                }
                Ok(text(t("Gotovo.")))
            }
            .await,
            _ => return None,
        })
    }

    async fn snapshot(&self) -> String {
        let sid = self.session_id.as_str();
        let (url, title) = self.host.state(sid).await.map(|s| (s.url, s.title)).unwrap_or_default();
        let refs = match self.host.eval(sid, &snapshot_script()).await {
            Ok(v) => v.as_str().unwrap_or_default().to_string(),
            Err(e) => tv("(snapshot elemenata nije uspio: {error})", &[("error", &e)]),
        };
        let aria = self.host.eval(sid, aria_script()).await.ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        let or = |s: String, empty: &str| if s.is_empty() { t(empty) } else { s };
        [
            format!("URL: {}", or(url, "(prazno)")),
            tv("Naslov: {title}", &[("title", &or(title, "(bez naslova)"))]),
            String::new(),
            t("## Interaktivni elementi"),
            or(refs, "(nema)"),
            String::new(),
            t("## Struktura stranice"),
            or(clip(&aria, 9000), "(nema)"),
        ]
        .join("\n")
    }

    async fn eval_str(&self, js: &str) -> anyhow::Result<String> {
        Ok(self.host.eval(&self.session_id, js).await?.as_str().unwrap_or_default().to_string())
    }

    /// Scrolls the element into view and returns its centre, waiting briefly for it to appear.
    async fn locate(&self, sel: &str) -> anyhow::Result<(f64, f64)> {
        let script = format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return null; el.scrollIntoView({{ block: 'center', inline: 'center' }}); const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; }})()",
            js(sel)
        );
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let v = self.host.eval(&self.session_id, &script).await?;
            if let (Some(x), Some(y)) = (v.get(0).and_then(Value::as_f64), v.get(1).and_then(Value::as_f64)) {
                return Ok((x, y));
            }
            if Instant::now() > until {
                bail!("Element {sel} not found");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn click(&self, sel: &str) -> anyhow::Result<()> {
        let (x, y) = self.locate(sel).await?;
        let sid = self.session_id.as_str();
        let mouse = |kind: &str, buttons: u32| json!({ "type": kind, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1 });
        let real = async {
            self.host.cdp(sid, "Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y })).await?;
            self.host.cdp(sid, "Input.dispatchMouseEvent", mouse("mousePressed", 1)).await?;
            self.host.cdp(sid, "Input.dispatchMouseEvent", mouse("mouseReleased", 0)).await
        };
        if real.await.is_err() {
            self.host.eval(sid, &format!("document.querySelector({}).click()", js(sel))).await?;
        }
        Ok(())
    }

    /// Focuses the element and empties it; Err when it is missing.
    async fn focus_clear(&self, sel: &str, frames_origin: Option<&str>) -> anyhow::Result<()> {
        let script = format!(
            r#"(() => {{
  {FIND}
  const el = find({sel}, {origin});
  if (!el) return 'missing';
  el.focus();
  if (el.isContentEditable) {{ el.ownerDocument.execCommand('selectAll'); el.ownerDocument.execCommand('delete'); return 'ok'; }}
  const w = el.ownerDocument.defaultView;
  const proto = el instanceof w.HTMLTextAreaElement ? w.HTMLTextAreaElement.prototype : w.HTMLInputElement.prototype;
  const set = Object.getOwnPropertyDescriptor(proto, 'value').set;
  set.call(el, '');
  el.dispatchEvent(new w.Event('input', {{ bubbles: true }}));
  return 'ok';
}})()"#,
            FIND = FIND_JS,
            sel = js(sel),
            origin = frames_origin.map(js).unwrap_or_else(|| "null".into()),
        );
        match self.eval_str(&script).await?.as_str() {
            "ok" => Ok(()),
            _ => bail!("Element {sel} not found"),
        }
    }

    /// Like Playwright's fill: focus, clear, then insert the text as typed input.
    async fn fill_in(&self, sel: &str, value: &str, frames_origin: Option<&str>) -> anyhow::Result<()> {
        self.focus_clear(sel, frames_origin).await?;
        if value.is_empty() {
            return Ok(());
        }
        if self.host.cdp(&self.session_id, "Input.insertText", json!({ "text": value })).await.is_ok() {
            return Ok(());
        }
        let script = format!(
            r#"(() => {{
  {FIND}
  const el = find({sel}, {origin});
  if (!el) return;
  const w = el.ownerDocument.defaultView;
  if (el.isContentEditable) {{ el.textContent = {value}; }} else {{
    const proto = el instanceof w.HTMLTextAreaElement ? w.HTMLTextAreaElement.prototype : w.HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, {value});
  }}
  el.dispatchEvent(new w.Event('input', {{ bubbles: true }}));
  el.dispatchEvent(new w.Event('change', {{ bubbles: true }}));
}})()"#,
            FIND = FIND_JS,
            sel = js(sel),
            origin = frames_origin.map(js).unwrap_or_else(|| "null".into()),
            value = js(value),
        );
        self.host.eval(&self.session_id, &script).await?;
        Ok(())
    }

    async fn fill(&self, sel: &str, value: &str) -> anyhow::Result<()> {
        self.fill_in(sel, value, None).await
    }

    async fn select(&self, sel: &str, value: &str) -> anyhow::Result<()> {
        let script = format!(
            r#"(() => {{
  const el = document.querySelector({sel});
  if (!el) return 'missing';
  if (el.tagName !== 'SELECT') return 'notselect';
  const want = {value};
  const opts = [...el.options];
  const o = opts.find((x) => x.label.trim() === want || x.text.trim() === want) || opts.find((x) => x.value === want);
  if (!o) return 'nooption';
  el.value = o.value; o.selected = true;
  el.dispatchEvent(new Event('input', {{ bubbles: true }}));
  el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  return 'ok';
}})()"#,
            sel = js(sel),
            value = js(value),
        );
        match self.eval_str(&script).await?.as_str() {
            "ok" => Ok(()),
            "notselect" => bail!("Element is not a <select> element"),
            "nooption" => bail!("No option matching \"{value}\""),
            _ => bail!("Element {sel} not found"),
        }
    }

    async fn press_on(&self, sel: &str, key: &str) -> anyhow::Result<()> {
        self.host.eval(&self.session_id, &format!("(() => {{ const el = document.querySelector({}); if (el) el.focus(); }})()", js(sel))).await?;
        self.press(key).await
    }

    /// Presses a key on the focused element through CDP, modifiers held down around it.
    async fn press(&self, spec: &str) -> anyhow::Result<()> {
        let k = parse_key(spec);
        let sid = self.session_id.as_str();
        let mods: Vec<(&str, &str, u32, u32)> = [("Alt", "AltLeft", 18, 1), ("Control", "ControlLeft", 17, 2), ("Meta", "MetaLeft", 91, 4), ("Shift", "ShiftLeft", 16, 8)]
            .into_iter()
            .filter(|m| k.modifiers & m.3 != 0)
            .collect();
        let real = async {
            let mut held = 0;
            for (key, code, vk, bit) in &mods {
                held |= bit;
                self.host.cdp(sid, "Input.dispatchKeyEvent", json!({ "type": "rawKeyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": held })).await?;
            }
            let mut down = json!({
                "type": if k.text.is_some() { "keyDown" } else { "rawKeyDown" },
                "key": k.key, "code": k.code, "windowsVirtualKeyCode": k.vk, "nativeVirtualKeyCode": k.vk, "modifiers": k.modifiers,
            });
            if let Some(tx) = &k.text {
                down["text"] = json!(tx);
                down["unmodifiedText"] = json!(tx);
            }
            self.host.cdp(sid, "Input.dispatchKeyEvent", down).await?;
            self.host.cdp(sid, "Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": k.key, "code": k.code, "windowsVirtualKeyCode": k.vk, "modifiers": k.modifiers })).await?;
            for (key, code, vk, bit) in mods.iter().rev() {
                held &= !bit;
                self.host.cdp(sid, "Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": held })).await?;
            }
            anyhow::Ok(())
        };
        if real.await.is_err() {
            let init = json!({ "key": k.key, "code": k.code, "bubbles": true, "cancelable": true, "ctrlKey": k.modifiers & 2 != 0, "altKey": k.modifiers & 1 != 0, "metaKey": k.modifiers & 4 != 0, "shiftKey": k.modifiers & 8 != 0 });
            self.host
                .eval(sid, &format!("(() => {{ const el = document.activeElement || document.body; const i = {init}; el.dispatchEvent(new KeyboardEvent('keydown', i)); el.dispatchEvent(new KeyboardEvent('keyup', i)); }})()"))
                .await?;
        }
        Ok(())
    }

    async fn wheel(&self, dy: i64) {
        let sid = self.session_id.as_str();
        let size = self.host.eval(sid, "[innerWidth, innerHeight]").await.unwrap_or(Value::Null);
        let x = size.get(0).and_then(Value::as_f64).unwrap_or(400.0) / 2.0;
        let y = size.get(1).and_then(Value::as_f64).unwrap_or(300.0) / 2.0;
        let ev = json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": dy });
        if self.host.cdp(sid, "Input.dispatchMouseEvent", ev).await.is_err() {
            let _ = self.host.eval(sid, &format!("scrollBy(0, {dy})")).await;
        }
    }

    /// Evaluates `src` as an expression (awaiting promises when the DevTools protocol is available).
    async fn evaluate(&self, src: &str) -> anyhow::Result<Option<Value>> {
        let expr = format!("(() => {{ const v = (new Function({}))(); return v; }})()", js(&format!("return ({src})")));
        let sid = self.session_id.as_str();
        match self.host.cdp(sid, "Runtime.evaluate", json!({ "expression": expr, "awaitPromise": true, "returnByValue": true })).await {
            Ok(r) => {
                if let Some(ex) = r.get("exceptionDetails") {
                    let msg = ex.pointer("/exception/description").or_else(|| ex.get("text")).and_then(Value::as_str).unwrap_or("Error");
                    bail!("{msg}");
                }
                Ok(r.pointer("/result/value").cloned())
            }
            Err(_) => Ok(Some(self.host.eval(sid, &expr).await?)),
        }
    }

    async fn tabs(&self, action: &str, id: Option<&str>, url: Option<&str>) -> ToolResult {
        let sid = self.session_id.as_str();
        let list = self.host.tab_list(sid).await;
        let resolve = |key: &str| -> anyhow::Result<String> {
            if list.iter().any(|tab| tab.id == key) {
                return Ok(key.to_string());
            }
            let k = key.trim();
            let k = k.strip_prefix('@').unwrap_or(k);
            let k = if k.len() >= 3 && k[..3].eq_ignore_ascii_case("tab") { &k[3..] } else { k };
            if let Ok(n) = k.parse::<usize>() {
                if n >= 1 && n <= list.len() {
                    return Ok(list[n - 1].id.clone());
                }
            }
            bail!("{}", tv("Nema taba \"{key}\"", &[("key", &key)]))
        };
        match (action, id) {
            ("new", _) => {
                self.host.new_tab(sid, url).await?;
                if url.is_some() {
                    self.host.wait_settled(sid, SETTLE_MS).await;
                }
            }
            ("select", Some(id)) => self.host.select_tab(sid, &resolve(id)?).await?,
            ("close", Some(id)) => self.host.close_tab(sid, &resolve(id)?).await?,
            _ => {}
        }
        let rows: Vec<String> = self
            .host
            .tab_list(sid)
            .await
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let title = if tab.title.is_empty() { t("(prazno)") } else { tab.title.clone() };
                let url = if tab.url.starts_with("data:") { "" } else { tab.url.as_str() };
                format!("{} {}. [{}] {} {}", if tab.active { '*' } else { ' ' }, i + 1, tab.id, title, url)
            })
            .collect();
        Ok(text(format!("{}\n{}", t("Tabovi (broj = kako ih korisnik vidi, * = aktivni):"), rows.join("\n"))))
    }

    async fn wait_for(&self, sel: &str, ms: u64) -> anyhow::Result<()> {
        let script = format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.visibility !== 'hidden'; }})()",
            js(sel)
        );
        let until = Instant::now() + Duration::from_millis(ms);
        loop {
            if self.host.eval(&self.session_id, &script).await?.as_bool() == Some(true) {
                return Ok(());
            }
            if Instant::now() >= until {
                bail!("Timeout {ms}ms exceeded waiting for selector \"{sel}\"");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn login_tool(&self, account: Option<&str>) -> ToolResult {
        let Some(account) = account else {
            let rows: Vec<String> = tokio::task::spawn_blocking(mymux_store::credentials::list_logins)
                .await
                .unwrap_or_default()
                .iter()
                .map(|l| format!("{} · {}", l.name, l.origin))
                .collect();
            return Ok(text(if rows.is_empty() { t("Korisnik nema spremljenih računa (Postavke → Prijave).") } else { rows.join("\n") }));
        };
        if self.host.state(&self.session_id).await.is_none() {
            return Ok(text(t("Browser nije dostupan.")));
        }
        (self.on_activity)();
        Ok(text(self.run_login(account).await))
    }

    async fn current_url(&self) -> String {
        self.host.state(&self.session_id).await.map(|s| s.url).unwrap_or_default()
    }

    /// Tags the first visible field matching `selector` in the account's own frames; false when there is none.
    async fn find_field(&self, selector: &str, tag: &str, origin: &str) -> bool {
        if login_origin(&self.current_url().await).as_deref() != Some(origin) {
            return false;
        }
        let script = format!(
            r#"(() => {{
  {FIND}
  for (const d of docs({origin})) d.querySelectorAll('[data-mymux-login="{tag}"]').forEach((e) => e.removeAttribute('data-mymux-login'));
  for (const d of docs({origin})) {{
    for (const el of d.querySelectorAll({sel})) {{
      const r = el.getBoundingClientRect(); const s = d.defaultView.getComputedStyle(el);
      if (r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none') {{ el.setAttribute('data-mymux-login', '{tag}'); return true; }}
    }}
  }}
  return false;
}})()"#,
            FIND = FIND_JS,
            origin = js(origin),
            sel = js(selector),
        );
        self.host.eval(&self.session_id, &script).await.ok().and_then(|v| v.as_bool()).unwrap_or(false)
    }

    async fn press_field(&self, sel: &str, origin: &str, key: &str) -> anyhow::Result<()> {
        let script = format!("(() => {{ {FIND_JS} const el = find({}, {}); if (el) el.focus(); }})()", js(sel), js(origin));
        self.host.eval(&self.session_id, &script).await?;
        self.press(key).await
    }

    /// Types a saved login into the page and submits it. The result says only what happened; errors
    /// become a fixed text, so nothing the page reports can carry the password.
    pub async fn run_login(&self, name: &str) -> String {
        let all = tokio::task::spawn_blocking(mymux_store::credentials::list_logins).await.unwrap_or_default();
        let Some(account) = all.into_iter().find(|a| a.name == name) else {
            return tv("Račun \"{name}\" ne postoji. Pozovi browser_login bez računa za popis.", &[("name", &name)]);
        };
        let origin = account.origin.clone();
        let url = self.current_url().await;
        if login_origin(&url).as_deref() != Some(origin.as_str()) {
            return tv(
                "Račun \"{name}\" vrijedi samo za {origin}. Trenutna stranica je druga, pa ništa nije upisano. Prvo otvori stranicu za prijavu tog računa.",
                &[("name", &name), ("origin", &origin)],
            );
        }
        if !self.approve(&account, &url).await {
            return t("Korisnik nije dopustio prijavu.");
        }
        self.login_running.store(true, Ordering::SeqCst);
        let r = self.login_steps(&account, &origin).await;
        if self.find_field(PASSWORD, "p", &origin).await {
            let _ = self.focus_clear(LOGIN_P, Some(&origin)).await;
        }
        self.login_running.store(false, Ordering::SeqCst);
        r.unwrap_or_else(|_| t("Prijava nije dovršena zbog greške na stranici."))
    }

    async fn approve(&self, account: &LoginAccount, url: &str) -> bool {
        if self.approved.lock().unwrap().contains(&account.name) {
            return true;
        }
        if cfg!(debug_assertions) && std::env::var("MYMUX_AUTOANSWER").as_deref() == Ok("allow") {
            return true;
        }
        match self.approver.ask(account, url).await {
            LoginAnswer::Once => true,
            LoginAnswer::Session => {
                self.approve_for_session(&account.name);
                true
            }
            LoginAnswer::Deny => false,
        }
    }

    /// Allows `name` for the rest of the conversation without asking again.
    pub fn approve_for_session(&self, name: &str) {
        self.approved.lock().unwrap().insert(name.to_string());
    }

    async fn login_steps(&self, account: &LoginAccount, origin: &str) -> anyhow::Result<String> {
        let mut password = self.find_field(PASSWORD, "p", origin).await;
        let user = self.find_field(USERNAME, "u", origin).await;
        if !password && !user {
            return Ok(t("Na stranici nema polja za prijavu."));
        }
        if user {
            self.fill_in(LOGIN_U, &account.username, Some(origin)).await?;
        }
        // Sites that ask for the e-mail first show the password on the next step.
        if !password && user {
            self.press_field(LOGIN_U, origin, "Enter").await?;
            for _ in 0..16 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if login_origin(&self.current_url().await).as_deref() != Some(origin) {
                    return Ok(t("Stranica je preusmjerila prijavu na drugu domenu, pa lozinka nije upisana."));
                }
                password = self.find_field(PASSWORD, "p", origin).await;
                if password {
                    break;
                }
            }
            if !password {
                return Ok(t("Polje za lozinku se nije pojavilo, pa lozinka nije upisana."));
            }
        }
        let name = account.name.clone();
        let (_, secret) = tokio::task::spawn_blocking(move || mymux_store::credentials::login_password(&name)).await??;
        self.fill_in(LOGIN_P, &secret, Some(origin)).await?;
        drop(secret);
        self.press_field(LOGIN_P, origin, "Enter").await?;
        self.host.wait_settled(&self.session_id, 2000).await;
        let url = self.current_url().await;
        if !self.find_field(PASSWORD, "p", origin).await {
            return Ok(tv("Prijava je poslana. Stranica: {url}", &[("url", &url)]));
        }
        self.focus_clear(LOGIN_P, Some(origin)).await?;
        Ok(tv(
            "Polje za lozinku je i dalje na stranici, pa prijava vjerojatno nije uspjela (kriva lozinka, 2FA ili captcha). Stranica: {url}",
            &[("url", &url)],
        ))
    }
}

const PASSWORD: &str = r#"input[type="password"]"#;
const USERNAME: &str = r#"input[autocomplete="username"], input[autocomplete="email"], input[type="email"], input[name*="user" i], input[name*="mail" i], input[name*="login" i], input[id*="user" i], input[id*="mail" i], input[id*="login" i]"#;
const LOGIN_P: &str = r#"[data-mymux-login="p"]"#;
const LOGIN_U: &str = r#"[data-mymux-login="u"]"#;

/// Page helpers: `docs(origin)` lists the top document and reachable iframe documents of that
/// origin (all when null); `find(sel, origin)` searches them.
const FIND_JS: &str = r#"const docs = (origin) => { const out = []; const visit = (w) => { try { const d = w.document; if (origin === null || w.location.origin === origin) out.push(d); for (const f of d.querySelectorAll('iframe, frame')) { if (f.contentWindow) visit(f.contentWindow); } } catch (e) {} }; visit(window); return out; };
  const find = (sel, origin) => { for (const d of docs(origin)) { const el = d.querySelector(sel); if (el) return el; } return null; };"#;

/// Origin of an http(s) URL; plain http only for local hosts (loginOrigin in shared/credentials.ts).
pub fn login_origin(url: &str) -> Option<String> {
    mymux_store::credentials::login_origin(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys() {
        let k = parse_key("Enter");
        assert_eq!((k.key.as_str(), k.vk, k.text.as_deref(), k.modifiers), ("Enter", 13, Some("\r"), 0));
        let k = parse_key("Control+f");
        assert_eq!((k.key.as_str(), k.code.as_str(), k.vk, k.text, k.modifiers), ("f", "KeyF", 70, None, 2));
        let k = parse_key("Shift+a");
        assert_eq!((k.key.as_str(), k.text.as_deref(), k.modifiers), ("A", Some("A"), 8));
        assert_eq!(parse_key("PageDown").vk, 34);
        assert_eq!(parse_key("F5").vk, 116);
        assert_eq!(parse_key("Control++").key, "+");
        assert_eq!(parse_key("1").code, "Digit1");
    }

    #[test]
    fn clips_long_text() {
        assert_eq!(clip("abc", 5), "abc");
        let c = clip("abcdef", 3);
        assert!(c.starts_with("abc\n"));
        assert!(c.contains('6'));
    }

    #[test]
    fn tool_list_matches_the_typescript_names() {
        let names: Vec<_> = BrowserTools::defs().iter().map(|d| d.name).collect();
        assert_eq!(
            names,
            [
                "browser_navigate", "browser_open_file", "browser_snapshot", "browser_get_text", "browser_click", "browser_type", "browser_select", "browser_press",
                "browser_scroll", "browser_screenshot", "browser_eval", "browser_console", "browser_back", "browser_tabs", "browser_wait", "browser_login",
            ]
        );
        let scroll = BrowserTools::defs().into_iter().find(|d| d.name == "browser_scroll").unwrap();
        assert_eq!(scroll.input_schema["required"], json!(["direction"]));
        assert!(snapshot_script().contains("više od 200"));
    }

    #[test]
    fn ref_selectors_are_quoted() {
        assert_eq!(ref_selector("e1"), "[data-mymux-ref=\"e1\"]");
        assert_eq!(ref_selector("a\"b"), "[data-mymux-ref=\"a\\\"b\"]");
    }
}
