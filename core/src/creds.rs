//! Credentials: the environment first, then the OS keyring (Secret Service, macOS
//! Keychain, Windows Credential Manager), one entry per variable name under the
//! service "telar". `telar connect` writes the keyring; nothing goes to config files.
//! Every value read is registered for redaction in session logs.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

const SERVICE: &str = "telar";

/// Each provider's required and optional variables.
pub const PROVIDERS: [(&str, &[&str], &[&str]); 4] = [
    ("openrouter", &["OPENROUTER_API_KEY"], &[]),
    ("cloudflare", &["CF_API_TOKEN", "CF_ACCOUNT_ID"], &["CF_GATEWAY_ID"]),
    ("anthropic", &["ANTHROPIC_API_KEY"], &[]),
    ("tavily", &["TAVILY_API_KEY"], &[]),
];

static CACHE: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Default::default);

fn keyring_off() -> bool {
    std::env::var_os("TELAR_NO_KEYRING").is_some()
}

fn entry(name: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, name)
}

/// Where a credential comes from, for `doctor` and `connect` status. Never the value.
pub fn source(name: &str) -> Option<&'static str> {
    if std::env::var_os(name).is_some() {
        Some("environment")
    } else if get(name).is_some() {
        Some("keyring")
    } else {
        None
    }
}

/// The value of `name` from the environment or the keyring. Cached per process.
pub fn get(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        return Some(v);
    }
    if keyring_off() {
        return None;
    }
    let mut cache = CACHE.lock().unwrap();
    let v = cache.entry(name.to_string()).or_insert_with(|| entry(name).and_then(|e| e.get_password()).ok()).clone();
    if let Some(v) = &v {
        crate::session::add_secret(name, v);
    }
    v
}

/// The keyring's value now, for one that another Telar process may have changed. An error
/// means that there is no keyring to use.
pub fn read(name: &str) -> Result<Option<String>> {
    if keyring_off() {
        bail!("the OS keyring is turned off (TELAR_NO_KEYRING)");
    }
    let v = match entry(name).and_then(|e| e.get_password()) {
        Ok(v) => Some(v),
        Err(keyring::Error::NoEntry) => None,
        Err(e) => return Err(e).context("reading the OS keyring"),
    };
    CACHE.lock().unwrap().insert(name.into(), v.clone());
    Ok(v.inspect(|v| crate::session::add_secret(name, v)))
}

pub fn set(name: &str, value: &str) -> Result<()> {
    entry(name).and_then(|e| e.set_password(value)).with_context(|| format!("saving {name} to the OS keyring (no keyring? export {name} in your shell instead)"))?;
    CACHE.lock().unwrap().insert(name.into(), Some(value.into()));
    crate::session::add_secret(name, value);
    Ok(())
}

pub fn remove(name: &str) -> Result<bool> {
    CACHE.lock().unwrap().remove(name);
    match entry(name).and_then(|e| e.delete_credential()) {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(e) => Err(e).with_context(|| format!("removing {name} from the OS keyring")),
    }
}

#[cfg(test)]
mod tests {
    /// Touches the real OS keyring: `cargo test -- --ignored keyring_round_trip`.
    #[test]
    #[ignore]
    fn keyring_round_trip() {
        super::set("TELAR_SELFTEST_TOKEN", "value-for-the-self-test").unwrap();
        super::CACHE.lock().unwrap().clear();
        assert_eq!(super::get("TELAR_SELFTEST_TOKEN").as_deref(), Some("value-for-the-self-test"));
        assert_eq!(crate::session::redact("x value-for-the-self-test y"), "x [redacted:TELAR_SELFTEST_TOKEN] y");
        assert!(super::remove("TELAR_SELFTEST_TOKEN").unwrap());
        assert_eq!(super::get("TELAR_SELFTEST_TOKEN"), None);
    }
}
