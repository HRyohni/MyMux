//! What the browser panel remembers of a tab for debugging: console messages, uncaught errors and
//! failed requests, collected from DevTools protocol events into ring buffers, and the text that
//! goes to Claude (the `browser_console` tool and the panel's "send debug to chat" button).

use crate::{t, tv};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

/// Kept per kind; older entries are dropped (and counted).
pub const CAPACITY: usize = 200;
/// Requests in flight remembered for their method and URL.
const MAX_IN_FLIGHT: usize = 1000;
const MAX_LINE: usize = 600;

/// The DevTools protocol events the panel listens to, with the methods that switch them on.
pub const EVENTS: &[&str] = &[
    "Runtime.consoleAPICalled",
    "Runtime.exceptionThrown",
    "Log.entryAdded",
    "Network.requestWillBeSent",
    "Network.responseReceived",
    "Network.loadingFinished",
    "Network.loadingFailed",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsoleEntry {
    /// `log`, `info`, `debug`, `warn` or `error`.
    pub level: String,
    pub text: String,
    /// `url:line` of the call or the error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Local time as HH:MM:SS.
    pub time: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkFailure {
    pub method: String,
    pub url: String,
    /// HTTP status (400 and up); None when the request failed without a response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u32>,
    /// Status text or the network error (net::ERR_…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Resource type (Document, XHR, Fetch, Script, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub time: String,
}

/// What was collected for the active tab of a session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DebugLog {
    pub url: String,
    pub title: String,
    pub console: Vec<ConsoleEntry>,
    pub network: Vec<NetworkFailure>,
    /// Entries pushed out of the ring buffers.
    pub dropped_console: usize,
    pub dropped_network: usize,
}

/// Collects the events of one tab into ring buffers.
#[derive(Debug, Default)]
pub struct DebugCapture {
    console: VecDeque<ConsoleEntry>,
    network: VecDeque<NetworkFailure>,
    dropped_console: usize,
    dropped_network: usize,
    /// requestId -> (method, url, type) of requests that have not finished.
    in_flight: HashMap<String, (String, String, Option<String>)>,
    order: VecDeque<String>,
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n).collect();
    out.push('…');
    out
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// `url:line` (1-based) of a protocol location; None without a URL.
fn location(url: Option<&str>, line: Option<i64>) -> Option<String> {
    let url = url.filter(|u| !u.is_empty())?;
    Some(match line {
        Some(l) if l >= 0 => format!("{}:{}", clip(url, 200), l + 1),
        _ => clip(url, 200),
    })
}

fn first_frame(stack: Option<&Value>) -> Option<String> {
    let f = stack?.get("callFrames")?.as_array()?.iter().find(|f| str_of(f, "url").is_some())?;
    location(str_of(f, "url"), f.get("lineNumber").and_then(Value::as_i64))
}

/// A console argument (a Runtime.RemoteObject) the way DevTools prints it on one line.
pub fn remote_object(o: &Value) -> String {
    if let Some(u) = str_of(o, "unserializableValue") {
        return u.to_string();
    }
    match o.get("type").and_then(Value::as_str).unwrap_or_default() {
        "string" => o.get("value").and_then(Value::as_str).unwrap_or_default().to_string(),
        "undefined" => "undefined".into(),
        "number" | "boolean" | "bigint" => o.get("value").map(|v| v.to_string()).or_else(|| str_of(o, "description").map(String::from)).unwrap_or_default(),
        "object" if o.get("subtype").and_then(Value::as_str) == Some("null") => "null".into(),
        "function" => str_of(o, "description").and_then(|d| d.lines().next()).unwrap_or("function").to_string(),
        _ => {
            if let Some(p) = o.get("preview").filter(|p| p.get("properties").is_some()) {
                return preview(p);
            }
            match o.get("value") {
                Some(v) if !v.is_null() => v.to_string(),
                _ => str_of(o, "description").unwrap_or("Object").to_string(),
            }
        }
    }
}

/// Runtime.ObjectPreview: `{a: 1, b: "x"}` or `[1, 2]`.
fn preview(p: &Value) -> String {
    let array = p.get("subtype").and_then(Value::as_str) == Some("array");
    let props = p.get("properties").and_then(Value::as_array).cloned().unwrap_or_default();
    let parts: Vec<String> = props
        .iter()
        .map(|prop| {
            let v = prop.get("value").and_then(Value::as_str).unwrap_or_default();
            let v = if prop.get("type").and_then(Value::as_str) == Some("string") { format!("\"{v}\"") } else { v.to_string() };
            if array {
                v
            } else {
                format!("{}: {v}", prop.get("name").and_then(Value::as_str).unwrap_or_default())
            }
        })
        .collect();
    let more = if p.get("overflow").and_then(Value::as_bool) == Some(true) { ", …" } else { "" };
    if array {
        format!("[{}{more}]", parts.join(", "))
    } else {
        let name = str_of(p, "description").filter(|d| *d != "Object").map(|d| format!("{d} ")).unwrap_or_default();
        format!("{name}{{{}{more}}}", parts.join(", "))
    }
}

/// The arguments of a console call joined like the console shows them, with `%s`/`%d`/`%o`
/// substitutions applied and `%c` styles dropped.
pub fn console_text(args: &[Value]) -> String {
    let mut rest: VecDeque<&Value> = args.iter().collect();
    let mut out = String::new();
    if let Some(first) = rest.front().filter(|a| a.get("type").and_then(Value::as_str) == Some("string")) {
        let fmt = first.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
        rest.pop_front();
        let mut chars = fmt.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.peek().copied() {
                Some('%') => {
                    chars.next();
                    out.push('%');
                }
                Some(k @ ('s' | 'd' | 'i' | 'f' | 'o' | 'O' | 'j')) => {
                    chars.next();
                    match rest.pop_front() {
                        Some(a) => out.push_str(&remote_object(a)),
                        None => {
                            out.push('%');
                            out.push(k);
                        }
                    }
                }
                Some('c') => {
                    chars.next();
                    rest.pop_front();
                }
                _ => out.push('%'),
            }
        }
    }
    for a in rest {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&remote_object(a));
    }
    out
}

impl DebugCapture {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets everything (the tab navigated to a new page).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn push_console(&mut self, e: ConsoleEntry) {
        if self.console.len() >= CAPACITY {
            self.console.pop_front();
            self.dropped_console += 1;
        }
        self.console.push_back(e);
    }

    fn push_network(&mut self, f: NetworkFailure) {
        if self.network.len() >= CAPACITY {
            self.network.pop_front();
            self.dropped_network += 1;
        }
        self.network.push_back(f);
    }

    /// Takes one protocol event (`method` with its `params`); `time` is when it arrived.
    pub fn on_event(&mut self, method: &str, p: &Value, time: &str) {
        let time = time.to_string();
        match method {
            "Runtime.consoleAPICalled" => {
                let kind = p.get("type").and_then(Value::as_str).unwrap_or("log");
                let level = match kind {
                    "error" | "assert" => "error",
                    "warning" => "warn",
                    "info" => "info",
                    "debug" => "debug",
                    "clear" | "endGroup" | "profile" | "profileEnd" => return,
                    _ => "log",
                };
                let args = p.get("args").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                let mut text = console_text(args);
                if kind == "assert" && text.is_empty() {
                    text = "Assertion failed".into();
                }
                self.push_console(ConsoleEntry { level: level.into(), text: clip(&text, MAX_LINE), source: first_frame(p.get("stackTrace")), time });
            }
            "Runtime.exceptionThrown" => {
                let d = p.get("exceptionDetails").cloned().unwrap_or_default();
                let described = d.get("exception").and_then(|e| str_of(e, "description")).map(|s| s.lines().next().unwrap_or(s).to_string());
                let text = match (str_of(&d, "text"), described) {
                    (Some(t), Some(desc)) if !desc.starts_with(t) => format!("{t} {desc}"),
                    (_, Some(desc)) => desc,
                    (Some(t), None) => t.to_string(),
                    (None, None) => "Uncaught error".into(),
                };
                let source = location(str_of(&d, "url"), d.get("lineNumber").and_then(Value::as_i64)).or_else(|| first_frame(d.get("stackTrace")));
                self.push_console(ConsoleEntry { level: "error".into(), text: clip(&text, MAX_LINE), source, time });
            }
            "Log.entryAdded" => {
                let e = p.get("entry").cloned().unwrap_or_default();
                let level = match e.get("level").and_then(Value::as_str) {
                    Some("error") => "error",
                    Some("warning") => "warn",
                    _ => return,
                };
                // Failed loads are listed with the requests already.
                if e.get("source").and_then(Value::as_str) == Some("network") {
                    return;
                }
                let text = e.get("text").and_then(Value::as_str).unwrap_or_default();
                let source = location(str_of(&e, "url"), e.get("lineNumber").and_then(Value::as_i64));
                self.push_console(ConsoleEntry { level: level.into(), text: clip(text, MAX_LINE), source, time });
            }
            "Network.requestWillBeSent" => {
                let (Some(id), Some(req)) = (str_of(p, "requestId"), p.get("request")) else { return };
                let url = str_of(req, "url").unwrap_or_default();
                if url.starts_with("data:") || url.starts_with("blob:") {
                    return;
                }
                let entry = (str_of(req, "method").unwrap_or("GET").to_string(), url.to_string(), str_of(p, "type").map(String::from));
                if self.in_flight.insert(id.to_string(), entry).is_none() {
                    self.order.push_back(id.to_string());
                }
                while self.order.len() > MAX_IN_FLIGHT {
                    if let Some(old) = self.order.pop_front() {
                        self.in_flight.remove(&old);
                    }
                }
            }
            "Network.responseReceived" => {
                let Some(id) = str_of(p, "requestId") else { return };
                let res = p.get("response").cloned().unwrap_or_default();
                let status = res.get("status").and_then(Value::as_f64).unwrap_or(0.0) as u32;
                if status < 400 {
                    return;
                }
                let known = self.forget(id);
                let (method, url, kind) = known.unwrap_or_else(|| ("GET".into(), str_of(&res, "url").unwrap_or_default().to_string(), None));
                let url = str_of(&res, "url").map(String::from).unwrap_or(url);
                self.push_network(NetworkFailure {
                    method,
                    url: clip(&url, MAX_LINE),
                    status: Some(status),
                    error: str_of(&res, "statusText").map(String::from),
                    kind: str_of(p, "type").map(String::from).or(kind),
                    time,
                });
            }
            "Network.loadingFinished" => {
                if let Some(id) = str_of(p, "requestId") {
                    self.forget(id);
                }
            }
            "Network.loadingFailed" => {
                let Some(id) = str_of(p, "requestId") else { return };
                // Already reported with its status, unknown (data: URL) or stopped on purpose.
                let Some((method, url, kind)) = self.forget(id) else { return };
                if p.get("canceled").and_then(Value::as_bool) == Some(true) {
                    return;
                }
                let mut error = str_of(p, "errorText").unwrap_or("failed").to_string();
                if let Some(b) = str_of(p, "blockedReason") {
                    error = format!("{error} ({b})");
                }
                self.push_network(NetworkFailure { method, url: clip(&url, MAX_LINE), status: None, error: Some(error), kind: str_of(p, "type").map(String::from).or(kind), time });
            }
            _ => {}
        }
    }

    fn forget(&mut self, id: &str) -> Option<(String, String, Option<String>)> {
        let r = self.in_flight.remove(id);
        if r.is_some() {
            self.order.retain(|x| x != id);
        }
        r
    }

    pub fn snapshot(&self, url: &str, title: &str) -> DebugLog {
        DebugLog {
            url: url.to_string(),
            title: title.to_string(),
            console: self.console.iter().cloned().collect(),
            network: self.network.iter().cloned().collect(),
            dropped_console: self.dropped_console,
            dropped_network: self.dropped_network,
        }
    }
}

/// The log as text for Claude: a heading with the page, then the console and the failed requests,
/// oldest first. At most `limit` of the newest entries of each kind.
pub fn format_debug_log(log: &DebugLog, limit: usize) -> String {
    let page = match (log.title.trim(), log.url.trim()) {
        ("", "") => t("(prazno)"),
        ("", u) => u.to_string(),
        (t, "") => t.to_string(),
        (t, u) => format!("{t} ({u})"),
    };
    let mut out = vec![tv("Stranica: {page}", &[("page", &page)]), String::new()];
    let shown = |total: usize, dropped: usize| {
        let all = total + dropped;
        if total > limit || dropped > 0 {
            tv("{all}, prikazano zadnjih {n}", &[("all", &all), ("n", &total.min(limit))])
        } else {
            all.to_string()
        }
    };
    out.push(tv("## Konzola ({n})", &[("n", &shown(log.console.len(), log.dropped_console))]));
    if log.console.is_empty() {
        out.push(t("(nema poruka)"));
    }
    for e in log.console.iter().skip(log.console.len().saturating_sub(limit)) {
        let src = e.source.as_ref().map(|s| format!("  ({s})")).unwrap_or_default();
        out.push(format!("[{}] {:<5} {}{src}", e.time, e.level, e.text.replace('\n', " ⏎ ")));
    }
    out.push(String::new());
    out.push(tv("## Neuspjeli zahtjevi ({n})", &[("n", &shown(log.network.len(), log.dropped_network))]));
    if log.network.is_empty() {
        out.push(t("(nema neuspjelih zahtjeva)"));
    }
    for f in log.network.iter().skip(log.network.len().saturating_sub(limit)) {
        let status = match (f.status, &f.error) {
            (Some(s), Some(e)) => format!("{s} {e}"),
            (Some(s), None) => s.to_string(),
            (None, Some(e)) => e.clone(),
            (None, None) => "failed".into(),
        };
        let kind = f.kind.as_ref().map(|k| format!("  [{k}]")).unwrap_or_default();
        out.push(format!("[{}] {} {status} {}{kind}", f.time, f.method, f.url));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn s(v: &str) -> Value {
        json!({ "type": "string", "value": v })
    }

    #[test]
    fn console_arguments_read_like_devtools() {
        assert_eq!(console_text(&[s("a"), json!({ "type": "number", "value": 2, "description": "2" }), json!({ "type": "undefined" })]), "a 2 undefined");
        assert_eq!(console_text(&[s("%cHi %s!"), s("color: red"), s("Ana"), s("x")]), "Hi Ana! x");
        assert_eq!(console_text(&[s("100%% %d"), json!({ "type": "number", "value": 5 })]), "100% 5");
        assert_eq!(console_text(&[s("left %s")]), "left %s");
        let obj = json!({ "type": "object", "description": "Object", "preview": { "type": "object", "description": "Object", "overflow": false, "properties": [
            { "name": "a", "type": "number", "value": "1" }, { "name": "b", "type": "string", "value": "x" } ] } });
        assert_eq!(remote_object(&obj), "{a: 1, b: \"x\"}");
        let arr = json!({ "type": "object", "subtype": "array", "description": "Array(3)", "preview": { "type": "object", "subtype": "array", "overflow": true, "properties": [
            { "name": "0", "type": "number", "value": "1" } ] } });
        assert_eq!(remote_object(&arr), "[1, …]");
        assert_eq!(remote_object(&json!({ "type": "object", "subtype": "null", "value": null })), "null");
        assert_eq!(remote_object(&json!({ "type": "number", "unserializableValue": "NaN" })), "NaN");
        assert_eq!(remote_object(&json!({ "type": "function", "description": "function f() {\n}" })), "function f() {");
    }

    #[test]
    fn collects_console_and_errors_with_their_source() {
        let mut c = DebugCapture::new();
        c.on_event("Runtime.consoleAPICalled", &json!({ "type": "warning", "args": [s("careful")], "stackTrace": { "callFrames": [{ "url": "https://x.test/app.js", "lineNumber": 9 }] } }), "10:00:00");
        c.on_event("Runtime.consoleAPICalled", &json!({ "type": "endGroup", "args": [] }), "10:00:00");
        c.on_event(
            "Runtime.exceptionThrown",
            &json!({ "exceptionDetails": { "text": "Uncaught", "url": "https://x.test/app.js", "lineNumber": 41, "exception": { "description": "TypeError: x is not a function\n    at f (app.js:42)" } } }),
            "10:00:01",
        );
        c.on_event("Log.entryAdded", &json!({ "entry": { "source": "network", "level": "error", "text": "Failed to load resource" } }), "10:00:02");
        c.on_event("Log.entryAdded", &json!({ "entry": { "source": "security", "level": "error", "text": "Mixed content" } }), "10:00:02");
        let log = c.snapshot("https://x.test/", "X");
        assert_eq!(log.console.len(), 3);
        assert_eq!(log.console[0], ConsoleEntry { level: "warn".into(), text: "careful".into(), source: Some("https://x.test/app.js:10".into()), time: "10:00:00".into() });
        assert_eq!(log.console[1].text, "Uncaught TypeError: x is not a function");
        assert_eq!(log.console[1].source.as_deref(), Some("https://x.test/app.js:42"));
        assert_eq!(log.console[2].text, "Mixed content");
    }

    #[test]
    fn records_only_failed_requests() {
        let mut c = DebugCapture::new();
        let sent = |id: &str, method: &str, url: &str| json!({ "requestId": id, "type": "Fetch", "request": { "method": method, "url": url } });
        c.on_event("Network.requestWillBeSent", &sent("1", "GET", "https://x.test/ok"), "t");
        c.on_event("Network.responseReceived", &json!({ "requestId": "1", "response": { "url": "https://x.test/ok", "status": 200 } }), "t");
        c.on_event("Network.loadingFinished", &json!({ "requestId": "1" }), "t");
        c.on_event("Network.requestWillBeSent", &sent("2", "POST", "https://x.test/api"), "t");
        c.on_event("Network.responseReceived", &json!({ "requestId": "2", "type": "XHR", "response": { "url": "https://x.test/api", "status": 500, "statusText": "Internal Server Error" } }), "t");
        c.on_event("Network.loadingFailed", &json!({ "requestId": "2", "errorText": "net::ERR_FAILED" }), "t");
        c.on_event("Network.requestWillBeSent", &sent("3", "GET", "http://localhost:9/"), "t");
        c.on_event("Network.loadingFailed", &json!({ "requestId": "3", "errorText": "net::ERR_CONNECTION_REFUSED" }), "t");
        c.on_event("Network.requestWillBeSent", &sent("4", "GET", "https://x.test/slow"), "t");
        c.on_event("Network.loadingFailed", &json!({ "requestId": "4", "errorText": "net::ERR_ABORTED", "canceled": true }), "t");
        c.on_event("Network.requestWillBeSent", &sent("5", "GET", "data:image/png;base64,AA"), "t");
        c.on_event("Network.loadingFailed", &json!({ "requestId": "5", "errorText": "net::ERR_FAILED" }), "t");
        let log = c.snapshot("", "");
        assert_eq!(log.network.len(), 2, "{log:#?}");
        assert_eq!((log.network[0].method.as_str(), log.network[0].status, log.network[0].kind.as_deref()), ("POST", Some(500), Some("XHR")));
        assert_eq!((log.network[1].status, log.network[1].error.as_deref()), (None, Some("net::ERR_CONNECTION_REFUSED")));
        assert!(c.in_flight.is_empty() && c.order.is_empty());
    }

    #[test]
    fn ring_buffers_keep_the_newest() {
        let mut c = DebugCapture::new();
        for i in 0..(CAPACITY + 5) {
            c.on_event("Runtime.consoleAPICalled", &json!({ "type": "log", "args": [s(&format!("m{i}"))] }), "t");
            c.on_event("Network.requestWillBeSent", &json!({ "requestId": i.to_string(), "request": { "method": "GET", "url": format!("https://x.test/{i}") } }), "t");
            c.on_event("Network.responseReceived", &json!({ "requestId": i.to_string(), "response": { "status": 404 } }), "t");
        }
        let log = c.snapshot("", "");
        assert_eq!((log.console.len(), log.dropped_console), (CAPACITY, 5));
        assert_eq!(log.console[0].text, "m5");
        assert_eq!((log.network.len(), log.dropped_network), (CAPACITY, 5));
        assert_eq!(log.network.last().unwrap().url, format!("https://x.test/{}", CAPACITY + 4));
        // Requests that never finish are forgotten after a while.
        for i in 0..(MAX_IN_FLIGHT + 10) {
            c.on_event("Network.requestWillBeSent", &json!({ "requestId": format!("p{i}"), "request": { "url": "https://x.test/p" } }), "t");
        }
        assert_eq!(c.in_flight.len(), MAX_IN_FLIGHT);
        c.clear();
        assert_eq!(c.snapshot("", ""), DebugLog::default());
    }

    #[test]
    fn formats_for_claude() {
        // Croatian text; other tests switch the language.
        let _g = crate::i18n::tests::LOCK.lock().unwrap();
        let log = DebugLog {
            url: "https://x.test/".into(),
            title: "X".into(),
            console: vec![
                ConsoleEntry { level: "log".into(), text: "old".into(), source: None, time: "09:59:59".into() },
                ConsoleEntry { level: "error".into(), text: "a\nb".into(), source: Some("https://x.test/app.js:3".into()), time: "10:00:00".into() },
            ],
            network: vec![NetworkFailure { method: "GET".into(), url: "https://x.test/api".into(), status: Some(404), error: Some("Not Found".into()), kind: Some("Fetch".into()), time: "10:00:01".into() }],
            dropped_console: 0,
            dropped_network: 0,
        };
        let text = format_debug_log(&log, 1);
        assert_eq!(
            text,
            "Stranica: X (https://x.test/)\n\n## Konzola (2, prikazano zadnjih 1)\n[10:00:00] error a ⏎ b  (https://x.test/app.js:3)\n\n## Neuspjeli zahtjevi (1)\n[10:00:01] GET 404 Not Found https://x.test/api  [Fetch]"
        );
        let empty = format_debug_log(&DebugLog::default(), 50);
        assert!(empty.contains("(nema poruka)") && empty.contains("(nema neuspjelih zahtjeva)") && empty.starts_with("Stranica: (prazno)"), "{empty}");
    }
}
