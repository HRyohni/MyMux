//! The window/app half of src/main/index.ts: native dialogs, toasts, the tray icon, taskbar flashing,
//! single instance, relaunch and the window screenshot of the dev hooks.

use crate::runtime::{post, UiMsg};
use dioxus::desktop::window;
use std::path::PathBuf;

const ICON_PNG: &[u8] = include_bytes!("../../../build/icon.png");

/// The app icon as RGBA pixels.
pub fn icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

pub fn window_icon() -> Option<dioxus::desktop::tao::window::Icon> {
    let (rgba, w, h) = icon_rgba()?;
    dioxus::desktop::tao::window::Icon::from_rgba(rgba, w, h).ok()
}

pub async fn pick_folder() -> Option<String> {
    let d = rfd::AsyncFileDialog::new().set_parent(window().window.as_ref()).pick_folder().await?;
    Some(d.path().to_string_lossy().into_owned())
}

pub async fn pick_files() -> Vec<PathBuf> {
    rfd::AsyncFileDialog::new().set_parent(window().window.as_ref()).pick_files().await.unwrap_or_default().into_iter().map(|f| f.path().to_path_buf()).collect()
}

/// Asks where to save an exported conversation (.md or .html).
pub async fn save_export_path(default_name: &str) -> Option<String> {
    let f = rfd::AsyncFileDialog::new()
        .set_parent(window().window.as_ref())
        .set_file_name(default_name)
        .add_filter("Markdown", &["md"])
        .add_filter("HTML", &["html"])
        .save_file()
        .await?;
    Some(f.path().to_string_lossy().into_owned())
}

/// A Windows toast; clicking it brings the window back and shows `session_id` if given.
pub fn toast(body: &str, session_id: Option<String>) {
    crate::notify::show(body, crate::notify::ToastAction::Open(session_id), vec![]);
}

/// Brings the window to the front.
pub fn reveal() {
    let w = window();
    w.set_visible(true);
    if w.is_minimized() {
        w.set_minimized(false);
    }
    w.set_focus();
}

/// The taskbar button flashes while something waits and the window is in the background.
pub fn flash(on: bool) {
    use dioxus::desktop::tao::window::UserAttentionType;
    let w = window();
    if on && !w.is_focused() {
        w.request_user_attention(Some(UserAttentionType::Informational));
    } else if !on {
        w.request_user_attention(None);
    }
}

/// Starts the app again (language switch) and ends this process.
pub fn relaunch() {
    if let Ok(exe) = std::env::current_exe() {
        release_instance_lock();
        let _ = std::process::Command::new(exe).args(std::env::args().skip(1)).env("MYMUX_RELAUNCH", "1").spawn();
    }
    post(UiMsg::Quit);
}

// ---------------------------------------------------------------------------
// Single instance: two instances sharing one profile would fight over it, so a second launch just
// brings the running window to the front. The named pipe of the profile is the lock.

fn pipe_name() -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::storage::data_dir().to_string_lossy().to_lowercase().hash(&mut h);
    format!(r"\\.\pipe\mymux-{:016x}", h.finish())
}

static RELEASED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn release_instance_lock() {
    RELEASED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// True when this is the first instance; otherwise the running one was asked to show itself.
pub fn claim_instance(rt: &tokio::runtime::Runtime) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
    let name = pipe_name();
    // A relaunch (language switch) waits for the old instance to let go of the profile.
    let relaunched = std::env::var_os("MYMUX_RELAUNCH").is_some();
    if relaunched {
        std::env::remove_var("MYMUX_RELAUNCH");
    }
    let first = rt.block_on(async {
        let mut tries = if relaunched { 100 } else { 1 };
        loop {
            match ServerOptions::new().first_pipe_instance(true).create(&name) {
                Ok(s) => return Ok(s),
                Err(e) if tries <= 1 => return Err(e),
                Err(_) => {
                    tries -= 1;
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
        }
    });
    match first {
        Ok(mut server) => {
            rt.spawn(async move {
                loop {
                    if server.connect().await.is_ok() {
                        let mut buf = [0u8; 16];
                        let _ = server.read(&mut buf).await;
                        if !RELEASED.load(std::sync::atomic::Ordering::SeqCst) {
                            post(UiMsg::Reveal(None));
                        }
                    }
                    match ServerOptions::new().create(&name) {
                        Ok(next) => server = next,
                        Err(_) => break,
                    }
                }
            });
            true
        }
        Err(_) => {
            // Let the running instance take the foreground.
            #[cfg(windows)]
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY);
            }
            rt.block_on(async {
                if let Ok(mut c) = ClientOptions::new().open(&name) {
                    let _ = c.write_all(b"show").await;
                }
            });
            false
        }
    }
}

// ---------------------------------------------------------------------------
// MYMUX_SCREENSHOT: the whole window, browser views included, via PrintWindow.

#[cfg(windows)]
pub fn capture_window(path: &str) -> anyhow::Result<()> {
    use dioxus::desktop::tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let hwnd = HWND(window().hwnd() as *mut _);
    unsafe {
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r)?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let screen = GetDC(Some(hwnd));
        let dc = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bmp.into());
        // PW_CLIENTONLY | PW_RENDERFULLCONTENT, so the WebView2 surfaces are drawn too.
        let ok = PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(1 | 2)).as_bool();
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        ReleaseDC(Some(hwnd), screen);
        anyhow::ensure!(ok, "PrintWindow failed");
        for p in px.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            p[3] = 255;
        }
        image::save_buffer(path, &px, w as u32, h as u32, image::ColorType::Rgba8)?;
    }
    Ok(())
}
