//! OpenAI API key storage in the macOS Keychain.
//!
//! The key previously lived in webview `localStorage` in plaintext. It now never
//! reaches the frontend after being saved: `analyze_clips` reads it directly from
//! the Keychain, and `load_api_key` returns only whether one is present.

use keyring::Entry;
use tauri::command;

const SERVICE: &str = "com.ollayor.onionclip";
const ACCOUNT: &str = "openai_api_key";

fn entry() -> Result<Entry, String> {
    Entry::new(SERVICE, ACCOUNT).map_err(|e| format!("Failed to open keychain entry: {e}"))
}

/// Read the stored key. Returns `None` when nothing has been saved yet.
///
/// Internal helper — not exposed to the webview, so the secret cannot be
/// exfiltrated by injected script.
pub fn read_api_key() -> Result<Option<String>, String> {
    match entry()?.get_password() {
        Ok(k) => Ok(Some(k)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("Failed to read key from keychain: {e}")),
    }
}

#[command]
pub fn save_api_key(key: String) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("API key is empty.".to_string());
    }
    entry()?
        .set_password(key)
        .map_err(|e| format!("Failed to save key to keychain: {e}"))
}

/// Report whether a key is stored, without returning the key itself.
#[command]
pub fn load_api_key() -> Result<bool, String> {
    Ok(read_api_key()?.is_some())
}

#[command]
pub fn delete_api_key() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Failed to delete key from keychain: {e}")),
    }
}
