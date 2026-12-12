//! Saved website logins, encrypted with Windows DPAPI (port of src/main/credentials.ts + src/shared/credentials.ts).

use anyhow::Result;
use mymux_core::types::LoginAccount;

/// Origin (scheme://host[:port]) of a login URL, None when it is not http(s).
pub fn login_origin(url: &str) -> Option<String> { let _ = url; todo!() }
pub fn list_logins() -> Vec<LoginAccount> { todo!() }
/// Encrypts and stores a login; the same name replaces it.
pub fn save_login(name: &str, url: &str, username: &str, password: &str) -> Result<()> { let _ = (name, url, username, password); todo!() }
pub fn delete_login(name: &str) -> Result<()> { let _ = name; todo!() }
/// The decrypted password of a saved login, for the login tool only.
pub fn login_password(name: &str) -> Result<(LoginAccount, String)> { let _ = name; todo!() }
