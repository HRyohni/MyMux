//! Opening downloaded files and folders with the shell (browser:openPath / browser:showInFolder).

use std::path::Path;

/// Opens a file or folder with its default program.
pub fn open_path(path: &str) {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    unsafe {
        ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

/// Shows the file selected in Explorer. A file that is gone (moved or deleted after the download)
/// opens the nearest folder that still exists instead.
pub fn show_in_folder(path: &str) {
    let p = Path::new(path);
    if p.exists() {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.replace('/', "\\"))).spawn();
        return;
    }
    let mut dir = p.parent();
    while let Some(d) = dir {
        if d.exists() {
            open_path(&d.to_string_lossy());
            return;
        }
        dir = d.parent();
    }
}
