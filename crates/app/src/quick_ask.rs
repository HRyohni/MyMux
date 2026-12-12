//! The system-wide "quick ask" hotkey: copies the selection of the app in front (Ctrl+C, then the
//! clipboard is put back as it was) and opens a small always-on-top window near the cursor that sends
//! the text with a question to a conversation.

use crate::runtime::{post, UiMsg};
use crate::state::keys::is_shortcut_combo;
use global_hotkey::hotkey::HotKey;

pub const DEFAULT_HOTKEY: &str = "Ctrl+Shift+Space";

/// A combo as the settings store it ("Ctrl+Shift+Space"); it needs Ctrl or Alt.
pub fn parse_hotkey(combo: &str) -> Option<HotKey> {
    if !is_shortcut_combo(combo) {
        return None;
    }
    combo.parse().ok()
}

/// What the hotkey picked up: the selected text (may be empty) and the cursor in screen pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub text: String,
    pub cursor: (i32, i32),
}

/// What the popup sends: `target` None starts a new conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickSend {
    pub target: Option<String>,
    pub text: String,
    pub prompt: String,
    pub quick_id: Option<String>,
}

/// Where the popup goes: below and right of the cursor, flipped or shifted to stay on the monitor.
pub fn place_popup(cursor: (i32, i32), size: (i32, i32), monitor: (i32, i32, i32, i32)) -> (i32, i32) {
    const OFF: i32 = 12;
    let (l, t, r, b) = monitor;
    let mut x = cursor.0 + OFF;
    let mut y = cursor.1 + OFF;
    if x + size.0 > r {
        x = cursor.0 - OFF - size.0;
    }
    if y + size.1 > b {
        y = cursor.1 - OFF - size.1;
    }
    (x.clamp(l, (r - size.0).max(l)), y.clamp(t, (b - size.1).max(t)))
}

/// Runs on the hotkey: the copy waits for the keys to be let go, so it happens off the UI thread.
pub fn trigger() {
    std::thread::spawn(|| {
        #[cfg(windows)]
        let cap = win::capture();
        #[cfg(not(windows))]
        let cap = Capture { text: String::new(), cursor: (0, 0) };
        post(UiMsg::QuickAsk(cap));
    });
}

#[cfg(windows)]
mod win {
    use super::Capture;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HANDLE, HGLOBAL, POINT};
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    const CF_UNICODETEXT: u32 = 13;
    /// Formats that hold GDI handles, not memory; Windows synthesizes most of them from the others.
    const HANDLE_FORMATS: [u32; 8] = [2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];

    fn down(vk: VIRTUAL_KEY) -> bool {
        unsafe { GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0 }
    }

    fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } },
        }
    }

    fn open() -> bool {
        for _ in 0..20 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        false
    }

    /// Every memory-backed format on the clipboard.
    fn snapshot() -> Vec<(u32, Vec<u8>)> {
        let mut out = Vec::new();
        if !open() {
            return out;
        }
        unsafe {
            let mut f = EnumClipboardFormats(0);
            while f != 0 {
                if !HANDLE_FORMATS.contains(&f) {
                    if let Ok(h) = GetClipboardData(f) {
                        let g = HGLOBAL(h.0);
                        let p = GlobalLock(g);
                        if !p.is_null() {
                            out.push((f, std::slice::from_raw_parts(p as *const u8, GlobalSize(g)).to_vec()));
                            let _ = GlobalUnlock(g);
                        }
                    }
                }
                f = EnumClipboardFormats(f);
            }
            let _ = CloseClipboard();
        }
        out
    }

    fn restore(items: &[(u32, Vec<u8>)]) {
        if !open() {
            return;
        }
        unsafe {
            let _ = EmptyClipboard();
            for (f, bytes) in items {
                let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { continue };
                let p = GlobalLock(g);
                if p.is_null() {
                    continue;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
                let _ = GlobalUnlock(g);
                // On success the clipboard owns the memory.
                let _ = SetClipboardData(*f, Some(HANDLE(g.0)));
            }
            let _ = CloseClipboard();
        }
    }

    fn text_of(items: &[(u32, Vec<u8>)]) -> String {
        let Some((_, b)) = items.iter().find(|(f, _)| *f == CF_UNICODETEXT) else { return String::new() };
        let wide: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&c| c != 0).collect();
        String::from_utf16_lossy(&wide)
    }

    pub fn capture() -> Capture {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        Capture { text: copy_selection(), cursor: (p.x, p.y) }
    }

    /// Ctrl+C into the window in front, read back only if the clipboard changed.
    fn copy_selection() -> String {
        // Shift or Alt still held would turn Ctrl+C into another shortcut (Ctrl+Shift+C opens devtools).
        let mods = [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_SPACE];
        let start = Instant::now();
        while mods.iter().any(|&k| down(k)) && start.elapsed() < Duration::from_millis(700) {
            std::thread::sleep(Duration::from_millis(15));
        }
        // Still held after that: let the app see them released (not Win, which would open the Start menu).
        let mut inputs: Vec<INPUT> = [VK_SHIFT, VK_MENU].into_iter().filter(|&k| down(k)).map(|k| key(k, true)).collect();
        let ctrl_held = down(VK_CONTROL);
        let before = snapshot();
        let seq = unsafe { GetClipboardSequenceNumber() };
        if !ctrl_held {
            inputs.push(key(VK_CONTROL, false));
        }
        inputs.extend([key(VK_C, false), key(VK_C, true)]);
        if !ctrl_held {
            inputs.push(key(VK_CONTROL, true));
        }
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
        let start = Instant::now();
        while unsafe { GetClipboardSequenceNumber() } == seq && start.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(15));
        }
        if unsafe { GetClipboardSequenceNumber() } == seq {
            return String::new();
        }
        // Some apps write the clipboard in several steps.
        std::thread::sleep(Duration::from_millis(40));
        let text = text_of(&snapshot());
        restore(&before);
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hotkeys_from_settings_combos() {
        use global_hotkey::hotkey::{Code, Modifiers};
        let hk = parse_hotkey(DEFAULT_HOTKEY).unwrap();
        assert_eq!(hk, HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space));
        assert_eq!(parse_hotkey("Alt+Q"), Some(HotKey::new(Some(Modifiers::ALT), Code::KeyQ)));
        assert_eq!(parse_hotkey("Ctrl+Shift+\\"), Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Backslash)));
        assert_eq!(parse_hotkey("Shift+A"), None);
        assert_eq!(parse_hotkey(""), None);
        assert_eq!(parse_hotkey("Ctrl+NoSuchKey"), None);
    }

    #[test]
    fn keeps_the_popup_on_the_monitor() {
        let mon = (0, 0, 1920, 1080);
        assert_eq!(place_popup((100, 100), (400, 300), mon), (112, 112));
        assert_eq!(place_popup((1900, 1000), (400, 300), mon), (1488, 688));
        // A second monitor to the left, with negative coordinates.
        assert_eq!(place_popup((-1910, 5), (400, 300), (-1920, 0, 0, 1080)), (-1898, 17));
        assert_eq!(place_popup((10, 10), (4000, 300), mon), (0, 22));
    }
}
