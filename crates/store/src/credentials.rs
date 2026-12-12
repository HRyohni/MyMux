//! Saved website logins, encrypted with Windows DPAPI (port of src/main/credentials.ts + src/shared/credentials.ts).
//! Passwords are only ever decrypted for the login tool. They never reach the UI, Claude or a tool result.
//!
//! The file is the one the Electron app wrote (`credentials.json` in the user data folder). Its
//! secrets are Chromium's `v10` format: AES-256-GCM with a key that DPAPI protects in `Local State`.
//! That format is kept while the key is there, so both apps read the same logins; without it
//! secrets are plain DPAPI blobs marked `dpapi:`.

use crate::util;
use anyhow::{anyhow, bail, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use mymux_core::types::LoginAccount;
use mymux_core::{t, tv};
use serde::{Deserialize, Serialize};
use std::path::Path;

const LOCAL_HOSTS: &[&str] = &["localhost", "127.0.0.1", "[::1]"];

/// Origin (scheme://host[:port]) of a login URL, None when it is not http(s).
/// Plain http is only allowed on this machine: a password must not travel unencrypted.
pub fn login_origin(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let local = u.host_str().is_some_and(|h| LOCAL_HOSTS.contains(&h));
    (u.scheme() == "https" || (u.scheme() == "http" && local)).then(|| u.origin().ascii_serialization())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    name: String,
    origin: String,
    username: String,
    secret: String,
}

impl Stored {
    fn account(&self) -> LoginAccount {
        LoginAccount { name: self.name.clone(), origin: self.origin.clone(), username: self.username.clone() }
    }
}

fn read(dir: &Path) -> Vec<Stored> {
    std::fs::read_to_string(dir.join("credentials.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write(dir: &Path, all: &[Stored]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("credentials.json"), serde_json::to_string_pretty(all)?)?;
    Ok(())
}

pub fn list_logins() -> Vec<LoginAccount> {
    read(&util::user_data_dir()).iter().map(Stored::account).collect()
}

/// Encrypts and stores a login; the same name replaces it.
pub fn save_login(name: &str, url: &str, username: &str, password: &str) -> Result<()> {
    save_in(&util::user_data_dir(), name, url, username, password)
}

fn save_in(dir: &Path, name: &str, url: &str, username: &str, password: &str) -> Result<()> {
    if !dpapi::available() {
        bail!(t("Šifriranje lozinki nije dostupno na ovom računalu"));
    }
    let Some(origin) = login_origin(url) else { bail!(t("Adresa mora biti https (http samo za localhost)")) };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-') {
        bail!(t("Naziv smije imati slova, brojke, točku, crticu i podvlaku"));
    }
    if username.is_empty() || password.is_empty() {
        bail!(t("Upiši korisničko ime i lozinku"));
    }
    let secret = encrypt(dir, password)?;
    let mut all: Vec<Stored> = read(dir).into_iter().filter(|a| a.name != name).collect();
    all.push(Stored { name: name.into(), origin, username: username.into(), secret });
    write(dir, &all)
}

/// Saves a login caught on a page under the site's name ("github.com"). An existing login of the
/// same site and user is replaced; another user of the site gets "github.com-2" and so on.
/// Returns the name used.
pub fn save_site_login(url: &str, username: &str, password: &str) -> Result<String> {
    let dir = util::user_data_dir();
    let Some(origin) = login_origin(url) else { bail!(t("Adresa mora biti https (http samo za localhost)")) };
    let name = site_login_name(&read(&dir), &origin, username);
    save_in(&dir, &name, url, username, password)?;
    Ok(name)
}

fn site_login_name(existing: &[Stored], origin: &str, username: &str) -> String {
    let host = url::Url::parse(origin).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let host = if host.starts_with('[') { "localhost" } else { host.strip_prefix("www.").unwrap_or(&host) };
    let base: String = host.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' }).collect();
    let base = if base.is_empty() { "login".to_string() } else { base };
    (1..)
        .map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
        .find(|name| match existing.iter().find(|a| &a.name == name) {
            None => true,
            Some(a) => a.origin == origin && a.username == username,
        })
        .unwrap_or(base)
}

pub fn delete_login(name: &str) -> Result<()> {
    let dir = util::user_data_dir();
    let all: Vec<Stored> = read(&dir).into_iter().filter(|a| a.name != name).collect();
    write(&dir, &all)
}

/// The decrypted password of a saved login, for the login tool only.
pub fn login_password(name: &str) -> Result<(LoginAccount, String)> {
    password_in(&util::user_data_dir(), name)
}

fn password_in(dir: &Path, name: &str) -> Result<(LoginAccount, String)> {
    let Some(a) = read(dir).into_iter().find(|a| a.name == name) else {
        bail!(tv("Račun \"{name}\" ne postoji. Pozovi browser_login bez računa za popis.", &[("name", &name)]))
    };
    let password = decrypt(dir, &a.secret)?;
    Ok((a.account(), password))
}

const DPAPI_PREFIX: &str = "dpapi:";
const V10: &[u8] = b"v10";

/// The AES key Chromium/Electron keeps in `Local State`, unwrapped with DPAPI.
fn chromium_key(dir: &Path) -> Option<Vec<u8>> {
    let state: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("Local State")).ok()?).ok()?;
    let wrapped = B64.decode(state.pointer("/os_crypt/encrypted_key")?.as_str()?).ok()?;
    let key = dpapi::unprotect(wrapped.strip_prefix(b"DPAPI")?).ok()?;
    (key.len() == 32).then_some(key)
}

fn encrypt(dir: &Path, password: &str) -> Result<String> {
    use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
    if let Some(key) = chromium_key(dir) {
        let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow!("{e}"))?;
        let nonce = aes_gcm::Aes256Gcm::generate_nonce(&mut OsRng);
        let sealed = cipher.encrypt(&nonce, password.as_bytes()).map_err(|e| anyhow!("{e}"))?;
        return Ok(B64.encode([V10, nonce.as_slice(), &sealed].concat()));
    }
    Ok(format!("{DPAPI_PREFIX}{}", B64.encode(dpapi::protect(password.as_bytes())?)))
}

fn decrypt(dir: &Path, secret: &str) -> Result<String> {
    use aes_gcm::aead::{Aead, KeyInit};
    let plain = if let Some(blob) = secret.strip_prefix(DPAPI_PREFIX) {
        dpapi::unprotect(&B64.decode(blob)?)?
    } else {
        let raw = B64.decode(secret)?;
        let body = raw.strip_prefix(V10).filter(|b| b.len() > 12).ok_or_else(|| anyhow!("unknown secret format"))?;
        let key = chromium_key(dir).ok_or_else(|| anyhow!(t("Šifriranje lozinki nije dostupno na ovom računalu")))?;
        let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow!("{e}"))?;
        let (nonce, sealed) = body.split_at(12);
        cipher.decrypt(nonce.into(), sealed).map_err(|_| anyhow!("the password cannot be decrypted"))?
    };
    Ok(String::from_utf8(plain)?)
}

#[cfg(windows)]
mod dpapi {
    use anyhow::{bail, Result};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    pub fn available() -> bool {
        true
    }

    fn run(data: &[u8], protect: bool) -> Result<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: `input` points at `data`, which outlives the call; `out` is freed with LocalFree below.
        let ok = unsafe {
            use std::ptr::{null, null_mut};
            if protect {
                CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&input, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 || out.pbData.is_null() {
            bail!("DPAPI failed: {}", std::io::Error::last_os_error());
        }
        // SAFETY: on success DPAPI returns `cbData` bytes at `pbData`, allocated with LocalAlloc.
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Ok(v)
        }
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        run(data, true)
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
        run(data, false)
    }
}

#[cfg(not(windows))]
mod dpapi {
    use anyhow::{bail, Result};

    pub fn available() -> bool {
        false
    }

    pub fn protect(_: &[u8]) -> Result<Vec<u8>> {
        bail!("DPAPI is only available on Windows")
    }

    pub fn unprotect(_: &[u8]) -> Result<Vec<u8>> {
        bail!("DPAPI is only available on Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_https_and_plain_http_only_on_this_machine() {
        assert_eq!(login_origin("https://github.com/login?x=1").as_deref(), Some("https://github.com"));
        assert_eq!(login_origin("http://localhost:3000/a").as_deref(), Some("http://localhost:3000"));
        assert_eq!(login_origin("http://[::1]:8080/").as_deref(), Some("http://[::1]:8080"));
        assert_eq!(login_origin("http://github.com"), None);
        assert_eq!(login_origin("file:///C:/a.html"), None);
        assert_eq!(login_origin("data:text/html,x"), None);
        assert_eq!(login_origin("nonsense"), None);
    }

    #[test]
    fn tells_look_alike_sites_apart() {
        let gh = login_origin("https://github.com");
        assert_ne!(login_origin("https://github.com.evil.test"), gh);
        assert_ne!(login_origin("https://evil.test/github.com"), gh);
        assert_ne!(login_origin("https://github.com:8443"), gh);
        assert_eq!(login_origin("https://github.com:443/x"), gh);
    }

    #[test]
    fn names_site_logins_after_the_host() {
        let st = |name: &str, origin: &str, username: &str| Stored { name: name.into(), origin: origin.into(), username: username.into(), secret: String::new() };
        let gh = "https://github.com";
        assert_eq!(site_login_name(&[], "https://www.github.com", "ana"), "github.com");
        assert_eq!(site_login_name(&[], "http://[::1]:8080", "ana"), "localhost");
        assert_eq!(site_login_name(&[], "http://localhost:3000", "ana"), "localhost");
        let all = [st("github.com", gh, "ana"), st("github.com-2", gh, "ivo")];
        assert_eq!(site_login_name(&all, gh, "ana"), "github.com");
        assert_eq!(site_login_name(&all, gh, "ivo"), "github.com-2");
        assert_eq!(site_login_name(&all, gh, "eva"), "github.com-3");
        // A login of another site saved under the same name is not replaced.
        assert_eq!(site_login_name(&[st("github.com", "https://gitlab.com", "ana")], gh, "ana"), "github.com-2");
    }

    #[cfg(windows)]
    #[test]
    fn stores_and_decrypts_in_both_formats() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert!(save_in(d, "bad name", "https://x.test", "u", "p").is_err());
        assert!(save_in(d, "gh", "http://github.com", "u", "p").is_err());
        save_in(d, "gh", "https://github.com/login", "ana", "tajna").unwrap();
        assert!(read(d)[0].secret.starts_with(DPAPI_PREFIX));
        assert!(!std::fs::read_to_string(d.join("credentials.json")).unwrap().contains("tajna"));

        // A Chromium-style Local State switches new secrets to v10.
        let key = [7u8; 32];
        let wrapped = [b"DPAPI".as_slice(), &dpapi::protect(&key).unwrap()].concat();
        std::fs::write(d.join("Local State"), serde_json::json!({ "os_crypt": { "encrypted_key": B64.encode(wrapped) } }).to_string()).unwrap();
        save_in(d, "gl", "https://gitlab.com", "ivo", "druga").unwrap();
        assert!(B64.decode(&read(d)[1].secret).unwrap().starts_with(V10));

        let (acc, pw) = password_in(d, "gh").unwrap();
        assert_eq!((acc.origin.as_str(), acc.username.as_str(), pw.as_str()), ("https://github.com", "ana", "tajna"));
        assert_eq!(password_in(d, "gl").unwrap().1, "druga");
        save_in(d, "gh", "https://github.com", "ana2", "nova").unwrap();
        assert_eq!(read(d).len(), 2);
        assert!(password_in(d, "nema").is_err());
    }
}
