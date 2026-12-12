//! Manual check of the browser panel: a bare window with the panel on the right, driven by a script.
//! `cargo run -p mymux --example browser_demo` writes PNGs and a log to $MYMUX_DEMO_OUT (default: temp dir).

// The module is the app's own; the demo does not use all of it.
#[allow(dead_code, unused_imports)]
#[path = "../src/browser/mod.rs"]
mod browser;

use base64::Engine;
use browser::{Browser, BrowserEvent};
use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use dioxus::prelude::*;
use mymux_core::types::{LoginAccount, Rect};
use mymux_core::BrowserHost;
use serde_json::json;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const S: &str = "s1";

fn out_dir() -> PathBuf {
    std::env::var_os("MYMUX_DEMO_OUT").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("mymux-demo"))
}

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn log(line: String) {
    println!("{line}");
    let _ = std::io::stdout().flush();
    LOG.lock().unwrap().push(line);
}

fn save_png(name: &str, b64: &str) {
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap_or_default();
    let path = out_dir().join(name);
    std::fs::write(&path, &bytes).unwrap();
    log(format!("saved {} ({} bytes)", path.display(), bytes.len()));
}

fn main() {
    std::fs::create_dir_all(out_dir()).unwrap();
    dioxus::LaunchBuilder::desktop()
        .with_cfg(
            Config::new().with_window(WindowBuilder::new().with_title("mymux browser demo").with_inner_size(LogicalSize::new(1200.0, 760.0))),
        )
        .launch(App);
}

#[component]
fn App() -> Element {
    let lines = use_signal(Vec::<String>::new);
    let browser = use_hook(|| {
        let (b, host) = browser::init(dioxus::desktop::window(), move |ev| {
            let short = match &ev {
                BrowserEvent::State(s) => format!(
                    "State url={} title={:?} loading={} back={} tabs={:?} active={} zoom={} picking={}",
                    s.url, s.title, s.loading, s.can_go_back, s.tabs.iter().map(|t| &t.id).collect::<Vec<_>>(), s.active_tab, s.zoom, s.picking
                ),
                BrowserEvent::Element { element, quick_id, .. } => format!(
                    "Element tag={} selector={} text={:?} image={} quick={quick_id:?}",
                    element.tag,
                    element.selector,
                    element.text,
                    element.image.as_ref().map_or(0, |i| i.len())
                ),
                other => format!("{other:?}"),
            };
            log(format!("event: {short}"));
            if let BrowserEvent::Element { element: el, .. } = &ev {
                if let Some(img) = &el.image {
                    save_png("element.png", img);
                }
            }
            let mut l = lines;
            l.write().push(short);
        });
        b.set_quick_asks(vec![("explain".into(), "wtf is this".into()), ("where".into(), "where can i see/test".into())]);
        b.set_bounds(S, Rect { x: 400.0, y: 40.0, width: 780.0, height: 700.0 });
        b.set_visible(S, true);
        spawn(script(b.clone()));
        tokio::spawn(agent(host));
        b
    });
    let _ = browser;
    rsx! {
        div { style: "font: 12px monospace; padding: 8px; width: 380px; height: 740px; overflow: auto; background: #20232a; color: #ddd;",
            h3 { "browser demo" }
            for l in lines.read().iter().rev().take(40) {
                div { "{l}" }
            }
        }
    }
}

async fn sleep(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// The agent side, on a tokio worker thread.
async fn agent(host: Arc<dyn BrowserHost>) {
    log(format!("agent thread {:?}", std::thread::current().id()));
    sleep(1500).await;
    log(format!("navigate: {:?}", host.navigate(S, "example.com").await));
    host.wait_settled(S, 8000).await;
    log(format!("state: {:?}", host.state(S).await.map(|s| (s.url, s.title, s.loading))));
    log(format!("eval title: {:?}", host.eval(S, "document.title").await));
    log(format!("eval promise: {:?}", host.eval(S, "new Promise(r => setTimeout(() => r({ n: 6 * 7 }), 200))").await));
    log(format!("eval throw: {:?}", host.eval(S, "(() => { throw new Error('boom') })()").await));
    log(format!("eval undefined: {:?}", host.eval(S, "undefined").await));
    match host.cdp(S, "Page.captureScreenshot", json!({ "format": "png" })).await {
        Ok(v) => save_png("agent-capture.png", v["data"].as_str().unwrap_or("")),
        Err(e) => log(format!("cdp err {e}")),
    }
    log(format!("cdp bad: {:?}", host.cdp(S, "No.suchMethod", json!({})).await));
    let t2 = host.new_tab(S, Some("https://www.rust-lang.org")).await;
    log(format!("new tab: {t2:?}"));
    host.wait_settled(S, 10000).await;
    log(format!("tabs: {:?}", host.tab_list(S).await));
    log(format!("eval in tab 2: {:?}", host.eval(S, "location.host").await));
    log(format!("select t1: {:?}", host.select_tab(S, "t1").await));
    log(format!("eval in tab 1: {:?}", host.eval(S, "location.host").await));
    log(format!("select bad: {:?}", host.select_tab(S, "t9").await));
    // A popup becomes a tab.
    let _ = host.eval(S, "window.open('https://example.org/', '_blank'); 1").await;
    sleep(1500).await;
    log(format!("tabs after window.open: {:?}", host.tab_list(S).await));
    if let Ok(t2) = &t2 {
        log(format!("close {t2}: {:?}", host.close_tab(S, t2).await));
    }
    log(format!("tabs after close: {:?}", host.tab_list(S).await));
    log(format!("select t1: {:?}", host.select_tab(S, "t1").await));
    // Download.
    let _ = host
        .eval(S, "(() => { const a = document.createElement('a'); a.href = 'data:text/plain,hello%20mymux'; a.download = 'mymux-demo.txt'; document.body.append(a); a.click(); return 1 })()")
        .await;
    sleep(1500).await;
    if let Some(dl) = dirs::download_dir() {
        log(format!("downloaded file removed: {:?}", std::fs::remove_file(dl.join("mymux-demo.txt"))));
    }
    log(format!("back: {:?}", host.back(S).await));
    if std::env::var("MYMUX_DEMO_LOGIN").is_ok() {
        let acc = LoginAccount { name: "test".into(), origin: "https://example.com".into(), username: "me@example.com".into() };
        log(format!("confirm_login: {}", host.confirm_login(S, &acc, "https://example.com").await));
    }
    log("agent done".into());
    *AGENT_DONE.lock().unwrap() = true;
}

static AGENT_DONE: Mutex<bool> = Mutex::new(false);

/// The UI side: find, zoom, selection bubble, pie and picker driven with real (CDP) input.
async fn script(b: Browser) {
    while !*AGENT_DONE.lock().unwrap() {
        sleep(200).await;
    }
    sleep(1500).await;
    b.navigate(S, "https://example.com");
    sleep(2500).await;
    log(format!("ui state: {:?}", b.state(S).map(|s| (s.url, s.can_go_back, s.tabs.len()))));

    b.find(S, "domain", true, false);
    sleep(600).await;
    b.find(S, "domain", true, true);
    sleep(600).await;
    match b.capture(S).await {
        Ok(png) => save_png("find.png", &png),
        Err(e) => log(format!("capture err {e}")),
    }
    b.stop_find(S);

    b.set_zoom(S, 1.5);
    sleep(600).await;
    match b.capture(S).await {
        Ok(png) => save_png("zoom.png", &png),
        Err(e) => log(format!("capture err {e}")),
    }
    b.set_zoom(S, 1.0);
    sleep(400).await;

    // Select the heading by double click, then see the bubble.
    let mouse = |kind: &str, x: f64, y: f64, clicks: u32| {
        json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": clicks, "buttons": if kind == "mouseReleased" { 0 } else { 1 } })
    };
    let r = b.cdp(S, "Runtime.evaluate", json!({ "expression": "JSON.stringify(document.querySelector('p').getBoundingClientRect())", "returnByValue": true })).await;
    let rect: serde_json::Value = r.ok().and_then(|v| v.pointer("/result/value").and_then(|s| s.as_str()).and_then(|s| serde_json::from_str(s).ok())).unwrap_or_default();
    log(format!("p rect {rect}"));
    let (hx, hy) = (rect["x"].as_f64().unwrap_or(20.0) + 20.0, rect["y"].as_f64().unwrap_or(20.0) + 10.0);
    for (kind, clicks) in [("mousePressed", 1), ("mouseReleased", 1), ("mousePressed", 2), ("mouseReleased", 2)] {
        let _ = b.cdp(S, "Input.dispatchMouseEvent", mouse(kind, hx, hy, clicks)).await;
    }
    sleep(500).await;
    match b.capture(S).await {
        Ok(png) => save_png("bubble.png", &png),
        Err(e) => log(format!("capture err {e}")),
    }
    // Ask mymux sits above the selection, centred; hold it for the pie.
    let bub = b.cdp(S, "Runtime.evaluate", json!({ "expression": "(() => { const r = getSelection().getRangeAt(0).getBoundingClientRect(); return JSON.stringify(r) })()", "returnByValue": true })).await;
    let sel: serde_json::Value = bub.ok().and_then(|v| v.pointer("/result/value").and_then(|s| s.as_str()).and_then(|s| serde_json::from_str(s).ok())).unwrap_or_default();
    let (sx, sy) = (sel["x"].as_f64().unwrap_or(0.0) + sel["width"].as_f64().unwrap_or(0.0) / 2.0 - 50.0, sel["y"].as_f64().unwrap_or(0.0) - 22.0);
    log(format!("selection {sel}; pressing Ask at {sx},{sy}"));
    let _ = b.cdp(S, "Input.dispatchMouseEvent", mouse("mousePressed", sx, sy, 1)).await;
    sleep(500).await;
    match b.capture(S).await {
        Ok(png) => save_png("pie.png", &png),
        Err(e) => log(format!("capture err {e}")),
    }
    // Two wedges side by side: the first is on the left.
    let _ = b.cdp(S, "Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": sx - 55.0, "y": sy, "buttons": 1, "button": "left" })).await;
    sleep(150).await;
    let _ = b.cdp(S, "Input.dispatchMouseEvent", mouse("mouseReleased", sx - 55.0, sy, 1)).await;
    sleep(800).await;

    // A plain click on Ask mymux.
    for (kind, clicks) in [("mousePressed", 2), ("mouseReleased", 2)] {
        let _ = b.cdp(S, "Input.dispatchMouseEvent", mouse(kind, hx, hy, clicks)).await;
    }
    sleep(400).await;
    for kind in ["mousePressed", "mouseReleased"] {
        let _ = b.cdp(S, "Input.dispatchMouseEvent", mouse(kind, sx, sy, 1)).await;
    }
    sleep(800).await;

    // Element picker, on a scrolled page (the capture clip is in document coordinates).
    let _ = b.cdp(S, "Runtime.evaluate", json!({ "expression": "document.body.style.minHeight = '3000px'; scrollTo(0, 120); scrollY" })).await;
    let r = b.cdp(S, "Runtime.evaluate", json!({ "expression": "JSON.stringify(document.querySelector('p').getBoundingClientRect())", "returnByValue": true })).await;
    let rect: serde_json::Value = r.ok().and_then(|v| v.pointer("/result/value").and_then(|s| s.as_str()).and_then(|s| serde_json::from_str(s).ok())).unwrap_or_default();
    log(format!("p rect after scroll {rect}"));
    b.pick(S, true);
    sleep(400).await;
    let (px, p) = (
        rect["x"].as_f64().unwrap_or(0.0) + rect["width"].as_f64().unwrap_or(0.0) / 2.0,
        rect["y"].as_f64().unwrap_or(0.0) + rect["height"].as_f64().unwrap_or(0.0) / 2.0,
    );
    let _ = b.cdp(S, "Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": px, "y": p, "buttons": 0 })).await;
    sleep(300).await;
    match b.capture(S).await {
        Ok(png) => save_png("picker.png", &png),
        Err(e) => log(format!("capture err {e}")),
    }
    for kind in ["mousePressed", "mouseReleased"] {
        let _ = b.cdp(S, "Input.dispatchMouseEvent", mouse(kind, px, p, 1)).await;
    }
    sleep(1500).await;

    // Hidden / shown again, then a second session's panel.
    b.set_visible(S, false);
    sleep(300).await;
    b.set_visible("s2", true);
    b.set_bounds("s2", Rect { x: 400.0, y: 40.0, width: 780.0, height: 700.0 });
    b.navigate("s2", "rust lang");
    sleep(3000).await;
    log(format!("s2 state: {:?}", b.state("s2").map(|s| s.url)));
    log("ui done".into());
    if std::env::var("MYMUX_DEMO_STAY").is_err() {
        sleep(1500).await;
        std::process::exit(0);
    }
}
