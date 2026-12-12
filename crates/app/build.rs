//! On the GNU toolchain WebView2 is loaded from WebView2Loader.dll, which must sit next to the exe.
//! The DLL ships inside the webview2-com-sys crate; copy it into the profile directory
//! (target/<profile>, plus its examples/ and deps/ for `cargo run --example` and tests).

use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => return,
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // OUT_DIR is target/<profile>/build/mymux-<hash>/out (or .../build/mymux/<hash>/out).
    let Some(profile) = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).and_then(Path::parent) else {
        return;
    };
    let Some(dll) = find_dll(arch) else {
        println!("cargo:warning=WebView2Loader.dll not found; copy it next to mymux.exe by hand");
        return;
    };
    for dir in [profile.to_path_buf(), profile.join("examples"), profile.join("deps")] {
        let _ = fs::create_dir_all(&dir);
        let dest = dir.join("WebView2Loader.dll");
        if fs::metadata(&dest).map(|m| m.len()).ok() != fs::metadata(&dll).map(|m| m.len()).ok() {
            if let Err(e) = fs::copy(&dll, &dest) {
                println!("cargo:warning=copying WebView2Loader.dll to {}: {e}", dest.display());
            }
        }
    }
}

/// webview2-com-sys-<version>/<arch>/WebView2Loader.dll in the cargo registry, newest version first.
fn find_dll(arch: &str) -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".cargo")))?;
    let mut found = Vec::new();
    for index in fs::read_dir(home.join("registry").join("src")).ok()?.flatten() {
        for krate in fs::read_dir(index.path()).into_iter().flatten().flatten() {
            let name = krate.file_name().to_string_lossy().into_owned();
            if let Some(version) = name.strip_prefix("webview2-com-sys-") {
                let dll = krate.path().join(arch).join("WebView2Loader.dll");
                if dll.exists() {
                    let key: Vec<u32> = version.split('.').map(|p| p.parse().unwrap_or(0)).collect();
                    found.push((key, dll));
                }
            }
        }
    }
    found.sort();
    found.pop().map(|(_, dll)| dll)
}
