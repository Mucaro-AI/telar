//! One-click provider setup. OpenRouter: OAuth PKCE with a localhost callback, which
//! mints a user-controlled key (optionally with a credit limit). Cloudflare has no
//! third-party OAuth, so the user creates a token on a dashboard page and pastes it;
//! Telar checks it and finds the account id. Keys go to the OS keyring (`creds`).
//! The CLI and the desktop app both drive these pieces.

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde_json::{Value, json};
use sha2::Digest;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("OS random source");
    b64(&b)
}

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl Pkce {
    pub fn new() -> Self {
        let verifier = random(32);
        let challenge = b64(&sha2::Sha256::digest(verifier.as_bytes()));
        Self { verifier, challenge, state: random(16) }
    }
}

pub(crate) fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            // `get`: what follows can be the middle of a character.
            b'%' if i + 2 < b.len() => {
                out.push(s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()).unwrap_or(b'?'));
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `callback` is None for headless use: OpenRouter then shows the code to paste back.
pub fn openrouter_auth_url(p: &Pkce, callback: Option<&str>, limit: Option<f64>) -> String {
    let mut u = format!("https://openrouter.ai/auth?code_challenge={}&code_challenge_method=S256&key_label=Telar", p.challenge);
    if let Some(cb) = callback {
        u.push_str(&format!("&callback_url={}&state={}", enc(cb), p.state));
    }
    if let Some(l) = limit {
        u.push_str(&format!("&limit={l:.2}"));
    }
    u
}

/// Listens on localhost (IPv4 and, when available, IPv6 on the same port) for the
/// browser's redirect. Returns the callback URL to send and a future for the code.
pub async fn callback_listener() -> Result<(String, impl Future<Output = Result<(String, String)>>)> {
    let (url, answer) = listen("Telar is connected to OpenRouter. You can close this tab.", "OpenRouter did not send a code. Go back to the terminal.").await?;
    let wait = async move {
        let q = answer.await?;
        let get = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        Ok((get("code").ok_or_else(|| anyhow!("authorization was denied or cancelled"))?, get("state").unwrap_or_default()))
    };
    Ok((url.replace("127.0.0.1", "localhost"), wait))
}

/// Waits for the browser to come back from a sign-in page. Returns the address to send it to
/// and a future for the parameters it brings. The browser shows `done` if there is a code
/// among them, else `failed`.
pub async fn listen(done: &'static str, failed: &'static str) -> Result<(String, impl Future<Output = Result<Vec<(String, String)>>>)> {
    let v4 = TcpListener::bind("127.0.0.1:0").await?;
    let port = v4.local_addr()?.port();
    let v6 = TcpListener::bind(("::1", port)).await.ok();
    let wait = async move {
        loop {
            let (stream, _) = match &v6 {
                Some(v6) => tokio::select! { r = v4.accept() => r?, r = v6.accept() => r? },
                None => v4.accept().await?,
            };
            let (r, mut w) = stream.into_split();
            let mut line = String::new();
            // Browsers also open connections they may never use.
            let read = tokio::time::timeout(Duration::from_secs(2), BufReader::new(r.take(16 << 10)).read_line(&mut line)).await;
            if !matches!(read, Ok(Ok(_))) {
                continue;
            }
            // GET /callback?code=...&state=... HTTP/1.1
            let target = line.split_whitespace().nth(1).unwrap_or("");
            let Some(query) = target.strip_prefix("/callback?") else {
                let _ = w.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                continue; // favicon and other noise
            };
            let q: Vec<(String, String)> = query.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (dec(k), dec(v))).collect();
            let body = if q.iter().any(|(k, _)| k == "code") { done } else { failed };
            let page = format!("<!doctype html><meta charset=utf-8><title>Telar</title><body style=\"font:16px system-ui;margin:20vh auto;max-width:32em\">{body}</body>");
            let _ = w.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}", page.len()).as_bytes()).await;
            return Ok(q);
        }
    };
    Ok((format!("http://127.0.0.1:{port}/callback"), wait))
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(30)).build().expect("http client")
}

async fn json_or_err(r: reqwest::Response, what: &str) -> Result<Value> {
    let s = r.status();
    let v: Value = r.json().await.unwrap_or_default();
    if !s.is_success() {
        let msg = v["error"]["message"].as_str().or(v["errors"][0]["message"].as_str()).or(v["error"].as_str()).unwrap_or("");
        bail!("{what}: HTTP {s} {msg}");
    }
    Ok(v)
}

/// Exchanges the authorization code for an API key.
pub async fn openrouter_exchange(code: &str, verifier: &str) -> Result<String> {
    let r = client().post("https://openrouter.ai/api/v1/auth/keys").json(&json!({"code": code, "code_verifier": verifier, "code_challenge_method": "S256"})).send().await.context("reaching openrouter.ai")?;
    let v = json_or_err(r, "OpenRouter key exchange").await?;
    v["key"].as_str().map(String::from).ok_or_else(|| anyhow!("OpenRouter returned no key"))
}

/// A short description of a key (label, limit, usage). Never the key itself.
pub async fn openrouter_check(key: &str) -> Result<String> {
    let r = client().get("https://openrouter.ai/api/v1/key").bearer_auth(key).send().await.context("reaching openrouter.ai")?;
    let d = json_or_err(r, "OpenRouter rejected the key").await?["data"].clone();
    let limit = d["limit"].as_f64().map(|l| format!("${l:.2} limit")).unwrap_or_else(|| "no credit limit".into());
    Ok(format!("key \"{}\", {limit}, ${:.2} used", d["label"].as_str().unwrap_or("?"), d["usage"].as_f64().unwrap_or(0.0)))
}

/// Cloudflare has no short template key for "Workers AI Read", so the user picks it.
pub const CLOUDFLARE_TOKEN_URL: &str = "https://dash.cloudflare.com/profile/api-tokens";
pub const CLOUDFLARE_STEPS: &str = "Create Token → Create Custom Token → name it Telar → Permissions: Account · Workers AI · Read → Continue to summary → Create Token, then copy it.";

/// Checks a Cloudflare API token and lists the accounts it can use: (id, name).
pub async fn cloudflare_accounts(token: &str) -> Result<Vec<(String, String)>> {
    let c = client();
    // Account-owned tokens (cfat_) are verified per account, so listing accounts is the check.
    let r = c.get("https://api.cloudflare.com/client/v4/accounts?per_page=50").bearer_auth(token).send().await.context("reaching api.cloudflare.com")?;
    let v = json_or_err(r, "Cloudflare rejected the token").await?;
    let accts: Vec<(String, String)> = v["result"].as_array().into_iter().flatten().filter_map(|a| Some((a["id"].as_str()?.to_string(), a["name"].as_str().unwrap_or("").to_string()))).collect();
    if accts.is_empty() {
        bail!("the token can't see any account: give it Account · Workers AI · Read");
    }
    Ok(accts)
}

/// Opens a URL in the user's browser. False if no opener worked (print the URL instead).
pub fn open_browser(url: &str) -> bool {
    let (cmd, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        // Not `cmd /c start`: cmd reads an address's "&" as the start of another command.
        ("rundll32", vec!["url.dll,FileProtocolHandler", url])
    } else {
        ("xdg-open", vec![url])
    };
    std::process::Command::new(cmd).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok()
}

/// No display to open a browser in (SSH, containers).
pub fn headless() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer comes from the browser, where any page can call the address.
    #[test]
    fn a_broken_escape_is_no_crash() {
        assert_eq!(dec("a%20b+c%€%zz"), "a b c?\u{fffd}?");
    }

    #[test]
    fn pkce_challenge_is_s256_of_verifier() {
        // RFC 7636 appendix B
        let c = b64(&sha2::Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"));
        assert_eq!(c, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let p = Pkce::new();
        assert_eq!(p.verifier.len(), 43);
        assert_ne!(p.verifier, Pkce::new().verifier);
        let u = openrouter_auth_url(&p, Some("http://localhost:5/callback"), Some(5.0));
        assert!(u.contains("callback_url=http%3A%2F%2Flocalhost%3A5%2Fcallback") && u.contains("&limit=5.00") && u.contains(&p.challenge));
        assert!(!openrouter_auth_url(&p, None, None).contains("callback_url"));
    }

    #[tokio::test]
    async fn callback_returns_code_and_state() {
        let (url, wait) = callback_listener().await.unwrap();
        let port = url.trim_end_matches("/callback").rsplit(':').next().unwrap().to_string();
        let task = tokio::spawn(wait);
        let base = format!("http://127.0.0.1:{port}");
        assert_eq!(reqwest::get(format!("{base}/favicon.ico")).await.unwrap().status(), 404);
        let page = reqwest::get(format!("{base}/callback?code=ab%2Bc&state=xyz")).await.unwrap().text().await.unwrap();
        assert!(page.contains("connected"));
        assert_eq!(task.await.unwrap().unwrap(), ("ab+c".to_string(), "xyz".to_string()));
    }
}
