//! mymux: a chat UI for Claude Code with a browser panel Claude and the user share.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
// The panel's API is wider than what the UI calls (cdp is for the agent's host).
#[allow(dead_code)]
mod browser;
mod bug_report;
mod notify;
mod platform;
mod quick_ask;
mod runtime;
mod state;
mod storage;
mod ui;
mod updater;

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use mymux_core::i18n::{set_lang, Lang};

pub(crate) const APP_CSS: &str = include_str!("../assets/app.css");
const BRIDGE_JS: &str = include_str!("../assets/bridge.js");

fn main() {
    // `--user-data=<dir>` gives an install its own profile (a shortcut can't set env vars), so it
    // runs next to another one; it becomes MYMUX_USER_DATA before any thread reads it.
    if let Some(dir) = std::env::args().find_map(|a| a.strip_prefix("--user-data=").map(str::to_string)).filter(|d| !d.is_empty()) {
        std::env::set_var("MYMUX_USER_DATA", dir);
    }
    install_crash_log();
    bug_report::init_log();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    let _guard = rt.enter();
    if !platform::claim_instance(&rt) {
        return;
    }
    runtime::init_channel();
    notify::init();

    let settings = state::settings::load();
    // The language is fixed for the life of the window, so everything rendered agrees.
    set_lang(Lang::parse(&settings.language));
    let theme = settings.theme.clone();
    let _ = runtime::INITIAL_SETTINGS.set(settings);

    let mut window = WindowBuilder::new()
        .with_title("mymux")
        .with_inner_size(LogicalSize::new(1400.0, 900.0))
        .with_min_inner_size(LogicalSize::new(900.0, 600.0))
        .with_decorations(false);
    if let Some(icon) = platform::window_icon() {
        window = window.with_window_icon(Some(icon));
    }
    let head = format!("<style>{APP_CSS}</style><script>{BRIDGE_JS}</script>");
    let index = format!(
        r#"<!doctype html><html lang="hr" data-theme="{theme}"><head><meta charset="UTF-8"><title>mymux</title>{head}</head><body><div id="main"></div></body></html>"#
    );
    let cfg = Config::new()
        .with_window(window)
        .with_menu(None)
        .with_background_color((15, 17, 21, 255))
        .with_custom_index(index)
        .with_disable_context_menu(!cfg!(debug_assertions));
    dioxus::LaunchBuilder::desktop().with_cfg(cfg).launch(ui::app::App);
}

/// A release build has no console, so a panic would vanish: append it, with a backtrace, to
/// `crash.log` in the profile folder.
fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let line = format!("--- {} [{thread}] {info}
{bt}
", chrono::Local::now().format("%d.%m.%Y %H:%M:%S"));
        let path = storage::data_dir().join("crash.log");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            use std::io::Write;
            let _ = f.write_all(line.as_bytes());
        }
        default(info);
    }));
}
