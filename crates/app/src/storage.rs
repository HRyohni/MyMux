//! The app's own data folder and the key/value store that replaces the Electron app's localStorage.
//! Values keep the same keys and JSON, and a profile of the Electron app (whose localStorage lives in
//! LevelDB under `Local Storage/leveldb`) is imported once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// Where settings, the workspace and other app data live: MYMUX_USER_DATA, else %APPDATA%/mymux
/// (the Electron app's userData folder, so its profile is found in place).
pub fn data_dir() -> PathBuf {
    static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
        // Dev/test runs can use their own profile so they never touch a running instance's data.
        if let Some(dir) = std::env::var_os("MYMUX_USER_DATA").filter(|d| !d.is_empty()) {
            return PathBuf::from(dir);
        }
        let base = dirs::config_dir().unwrap_or_else(std::env::temp_dir);
        let dir = base.join("mymux");
        // The app used to be called aimux: carry its profile (settings, layouts, favourites) over once.
        let legacy = base.join("aimux");
        if !dir.exists() && legacy.exists() {
            let _ = copy_dir(&legacy.join("Local Storage"), &dir.join("Local Storage"));
        }
        dir
    });
    DIR.clone()
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &target)?;
        } else {
            std::fs::copy(e.path(), target)?;
        }
    }
    Ok(())
}

struct Kv {
    path: PathBuf,
    map: BTreeMap<String, String>,
}

static KV: LazyLock<Mutex<Kv>> = LazyLock::new(|| {
    let dir = data_dir();
    let path = dir.join("storage.json");
    let map = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => {
            let mut map = import_electron(&dir);
            rename_legacy_keys(&mut map);
            let _ = std::fs::create_dir_all(&dir);
            let _ = write_atomic(&path, &serde_json::to_string(&map).unwrap_or_default());
            map
        }
    };
    Mutex::new(Kv { path, map })
});

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

pub fn get(key: &str) -> Option<String> {
    KV.lock().ok()?.map.get(key).cloned()
}

pub fn set(key: &str, value: &str) {
    let Ok(mut kv) = KV.lock() else { return };
    if kv.map.get(key).map(String::as_str) == Some(value) {
        return;
    }
    kv.map.insert(key.to_string(), value.to_string());
    let text = serde_json::to_string(&kv.map).unwrap_or_default();
    if let Err(e) = write_atomic(&kv.path, &text) {
        tracing::warn!("storage not written: {e}");
    }
}

pub fn get_json<T: serde::de::DeserializeOwned>(key: &str) -> Option<T> {
    serde_json::from_str(&get(key)?).ok()
}

pub fn set_json<T: serde::Serialize>(key: &str, value: &T) {
    if let Ok(text) = serde_json::to_string(value) {
        set(key, &text);
    }
}

/// The app used to be called aimux; copy its keys to the new prefix once (migrate.ts).
fn rename_legacy_keys(map: &mut BTreeMap<String, String>) {
    let legacy: Vec<(String, String)> =
        map.iter().filter_map(|(k, v)| k.strip_prefix("aimux.").map(|rest| (format!("mymux.{rest}"), v.clone()))).collect();
    for (k, v) in legacy {
        map.entry(k).or_insert(v);
    }
}

/// localStorage of the Electron renderer: `_<origin>\0<enc><key>` -> `<enc><value>`, where `enc`
/// is 1 for Latin-1 and 0 for UTF-16LE. The packaged app's origin (file://) wins over dev servers.
fn import_electron(dir: &Path) -> BTreeMap<String, String> {
    let src = dir.join("Local Storage").join("leveldb");
    let mut out = BTreeMap::new();
    if !src.is_dir() {
        return out;
    }
    // LevelDB writes to the folder it opens (and a running Electron app holds its lock), so read a copy.
    let tmp = std::env::temp_dir().join(format!("mymux-leveldb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    if copy_dir(&src, &tmp).is_err() {
        return out;
    }
    let _ = std::fs::remove_file(tmp.join("LOCK"));
    let mut found: Vec<(bool, String, String)> = Vec::new();
    let opts = rusty_leveldb::Options { create_if_missing: false, ..Default::default() };
    if let Ok(mut db) = rusty_leveldb::DB::open(&tmp, opts) {
        if let Ok(mut it) = db.new_iter() {
            use rusty_leveldb::LdbIterator;
            while let Some((k, v)) = it.next() {
                if let Some((packaged, key, value)) = decode_entry(&k, &v) {
                    found.push((packaged, key, value));
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    // Dev-server origins first, so the packaged app's values overwrite them.
    found.sort_by_key(|(packaged, _, _)| *packaged);
    for (_, k, v) in found {
        out.insert(k, v);
    }
    out
}

fn decode_str(bytes: &[u8]) -> Option<String> {
    let (enc, rest) = bytes.split_first()?;
    match enc {
        1 => Some(rest.iter().map(|&b| b as char).collect()),
        0 => {
            let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

fn decode_entry(k: &[u8], v: &[u8]) -> Option<(bool, String, String)> {
    let rest = k.strip_prefix(b"_")?;
    let sep = rest.iter().position(|&b| b == 0)?;
    let origin = std::str::from_utf8(&rest[..sep]).ok()?;
    let key = decode_str(&rest[sep + 1..])?;
    if !(key.starts_with("mymux.") || key.starts_with("aimux.")) {
        return None;
    }
    Some((origin.starts_with("file:"), key, decode_str(v)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_chromium_local_storage_entries() {
        let mut k = b"_file://\x00\x01mymux.cwd".to_vec();
        let v: Vec<u8> = std::iter::once(0u8).chain("C:\\ž".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(decode_entry(&k, &v), Some((true, "mymux.cwd".into(), "C:\\ž".into())));
        k = b"_http://localhost:5173\x00\x01aimux.sound".to_vec();
        assert_eq!(decode_entry(&k, b"\x011"), Some((false, "aimux.sound".into(), "1".into())));
        assert_eq!(decode_entry(b"META:file://", b"x"), None);
    }

    #[test]
    fn renames_aimux_keys_without_overwriting() {
        let mut m = BTreeMap::from([("aimux.a".to_string(), "1".to_string()), ("aimux.b".into(), "2".into()), ("mymux.b".into(), "3".into())]);
        rename_legacy_keys(&mut m);
        assert_eq!(m.get("mymux.a").map(String::as_str), Some("1"));
        assert_eq!(m.get("mymux.b").map(String::as_str), Some("3"));
    }
}
