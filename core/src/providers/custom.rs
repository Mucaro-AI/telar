//! OpenAI-compatible servers the user adds: LM Studio, vLLM, llama-server, Groq and so on.
//! `~/.config/telar/providers.toml`, one table each:
//!
//! ```toml
//! [lmstudio]
//! base_url = "http://127.0.0.1:1234/v1"
//!
//! [groq]
//! base_url = "https://api.groq.com/openai/v1"
//! key_env = "GROQ_API_KEY"        # the name of the key, never the key
//! context = 131072                # optional, else what the server says
//! models = ["llama-3.3-70b"]      # optional, else GET {base_url}/models
//! ```
//!
//! Models are then `lmstudio/<model>`. Only this user file is read, never a project's: a
//! cloned repository must not decide where prompts and keys go.

use anyhow::{Context, Result, bail};
use std::net::IpAddr;
use std::path::PathBuf;

/// Names that already mean something in a model spec or in `telar connect`.
const TAKEN: &[&str] = &["ollama", "llamacpp", "openrouter", "cloudflare", "anthropic", "acp", "script", "tavily"];

#[derive(Clone, Debug, PartialEq)]
pub struct Custom {
    pub name: String,
    /// Without the trailing slash, e.g. `http://127.0.0.1:1234/v1`.
    pub base: String,
    pub key_env: Option<String>,
    pub context: Option<u64>,
    pub models: Vec<String>,
    /// On this computer or the local network: free, and silent while it reads a long prompt.
    pub local: bool,
}

/// Not `perm::config_home()`: evals leave out the user's setup (`TELAR_OFF=user`), but
/// where the model they were given runs isn't part of that.
pub fn file() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| crate::session::home().join(".config")).join("telar/providers.toml")
}

/// Every entry with its problem, if it has one, so a bad entry doesn't take the others along.
pub fn load() -> Result<Vec<(String, Result<Custom>)>> {
    match std::fs::read_to_string(file()) {
        Ok(text) => parse(&text).with_context(|| file().display().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e).with_context(|| format!("reading {}", file().display())),
    }
}

/// The provider called `name`; None when the file doesn't have it.
pub fn find(name: &str) -> Result<Option<Custom>> {
    load()?.into_iter().find(|(n, _)| n == name).map(|(_, c)| c).transpose()
}

/// `text`, the file as it is, with one more provider at its end, checked as `load` checks
/// it. `keyed`: the server takes a key, which is kept under the name in `key_env`.
pub fn with(text: &str, name: &str, base: &str, keyed: bool) -> Result<String> {
    let (name, base, key) = (name.trim(), base.trim(), key_name(name.trim()));
    let mut t = toml::Table::new();
    t.insert("base_url".into(), base.into());
    if keyed {
        t.insert("key_env".into(), key.clone().into());
    }
    let new = toml::Value::Table(t);
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        bail!("a provider name starts with a letter");
    }
    entry(name, &new)?;
    // Compared by the name of the key, or "OpenRouter" would get the key of "openrouter".
    if TAKEN.iter().any(|n| key_name(n) == key) {
        bail!("Telar already has a provider with this name; pick another");
    }
    if parse(text)?.iter().any(|(n, c)| key_name(n) == key || c.as_ref().is_ok_and(|c| c.key_env.as_ref() == Some(&key))) {
        bail!("there is already a provider with this name, or one that uses {key}; pick another");
    }
    let gap = if text.trim().is_empty() { "" } else if text.ends_with('\n') { "\n" } else { "\n\n" };
    Ok(format!("{text}{gap}{}", toml::to_string(&toml::Table::from_iter([(name.to_string(), new)]))?))
}

/// The environment variable a provider's key is looked up under, unless its entry names one.
fn key_name(provider: &str) -> String {
    format!("{}_API_KEY", provider.to_ascii_uppercase().replace('-', "_"))
}

fn parse(text: &str) -> Result<Vec<(String, Result<Custom>)>> {
    // The message only: toml's full error quotes the line, which could hold a pasted key.
    let t: toml::Table = toml::from_str(text).map_err(|e: toml::de::Error| {
        let line = e.span().map_or(0, |s| text[..s.start.min(text.len())].matches('\n').count() + 1);
        anyhow::anyhow!("line {line}: {}", e.message().lines().next().unwrap_or_default())
    })?;
    Ok(t.into_iter().map(|(name, v)| (name.clone(), entry(&name, &v).with_context(|| format!("[{name}] in {}", file().display())))).collect())
}

// Error messages here never repeat a value: it may be a key in the wrong place.
fn entry(name: &str, v: &toml::Value) -> Result<Custom> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        bail!("a provider name is letters, digits, - and _");
    }
    if TAKEN.contains(&name) {
        bail!("Telar already has a provider with this name; pick another");
    }
    let Some(t) = v.as_table() else { bail!("write it as a table with a base_url") };
    for k in t.keys() {
        match k.as_str() {
            "base_url" | "key_env" | "context" | "models" => {}
            k if crate::workspace::secret(k) => bail!("{k}: keys don't go in this file. Set key_env to the name of an environment variable, then export it or run `telar connect {name}`"),
            k => bail!("unknown setting {k} (known: base_url, key_env, context, models)"),
        }
    }
    let base = t.get("base_url").and_then(|v| v.as_str()).context("base_url is missing or not a string")?.trim_end_matches('/').to_string();
    let local = check_url(&base)?;
    let key_env = match t.get("key_env") {
        None => None,
        Some(v) => {
            let k = v.as_str().unwrap_or_default();
            // Capitals only, so a pasted key (gsk_...) is refused; and a name Telar hides
            // from the commands the agent runs.
            let named = k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') && k.starts_with(|c: char| c.is_ascii_uppercase());
            if !named || !crate::workspace::secret(k) {
                bail!("key_env takes the name of an environment variable, like {}, not the key itself", key_name(name));
            }
            Some(k.to_string())
        }
    };
    let context = match t.get("context") {
        None => None,
        Some(v) => Some(v.as_integer().and_then(|n| u64::try_from(n).ok()).filter(|n| *n > 0).context("context is a number of tokens")?),
    };
    let models = match t.get("models") {
        None => vec![],
        Some(v) => v.as_array().and_then(|a| a.iter().map(|m| m.as_str().map(String::from)).collect()).context("models is a list of model names")?,
    };
    Ok(Custom { name: name.into(), base, key_env, context, models, local })
}

/// https anywhere, plain http only on this computer or a private network, where nobody on
/// the way can read prompts and keys. Returns whether the address is such a local one.
fn check_url(base: &str) -> Result<bool> {
    let u = reqwest::Url::parse(base).ok().context("base_url is not a URL")?;
    if !u.username().is_empty() || u.password().is_some() || u.query().is_some() || u.fragment().is_some() {
        bail!("base_url is only the address: no user, password, ? or #. For a key use key_env");
    }
    let host = u.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let local = match host.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private(),
        Ok(IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        Err(_) => host == "localhost" || host.ends_with(".localhost"),
    };
    match u.scheme() {
        "https" => Ok(local),
        "http" if local => Ok(true),
        "http" => bail!("plain http is only for this computer (127.0.0.1, localhost) or a private address (10.x, 172.16-31.x, 192.168.x); use https"),
        _ => bail!("base_url must start with https:// or http://"),
    }
}

impl Custom {
    /// The Authorization header, when the server takes a key.
    pub fn headers(&self) -> Result<Vec<(String, String)>> {
        let Some(k) = &self.key_env else { return Ok(vec![]) };
        let key = crate::creds::get(k).with_context(|| format!("{k} is not set: run `telar connect {}`, or export it in your shell", self.name))?;
        crate::session::add_secret(k, &key);
        Ok(vec![("Authorization".into(), format!("Bearer {key}"))])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(body: &str) -> Result<Custom> {
        parse(&format!("[x]\n{body}")).unwrap().remove(0).1
    }

    #[test]
    fn reads_providers_and_keeps_the_good_ones() {
        let all = parse("[lmstudio]\nbase_url = \"http://127.0.0.1:1234/v1/\"\n\n[groq]\nbase_url = \"https://api.groq.com/openai/v1\"\nkey_env = \"GROQ_API_KEY\"\ncontext = 131072\nmodels = [\"a\", \"b/c\"]\n\n[ollama]\nbase_url = \"http://localhost\"\n").unwrap();
        let get = |n: &str| all.iter().find(|(k, _)| k == n).unwrap().1.as_ref();
        assert_eq!(get("lmstudio").unwrap(), &Custom { name: "lmstudio".into(), base: "http://127.0.0.1:1234/v1".into(), key_env: None, context: None, models: vec![], local: true });
        let g = get("groq").unwrap();
        assert_eq!((g.key_env.as_deref(), g.context, g.models.len(), g.local), (Some("GROQ_API_KEY"), Some(131_072), 2, false));
        assert!(get("ollama").is_err(), "a built-in name can't be taken over");
    }

    #[test]
    fn plain_http_only_on_local_addresses() {
        for (url, local) in [("http://localhost:1234/v1", true), ("http://[::1]:8000/v1", true), ("http://192.168.1.9:8000/v1", true), ("http://10.0.0.2/v1", true), ("https://api.example.com/v1", false)] {
            assert_eq!(check_url(url).unwrap(), local, "{url}");
        }
        for url in ["http://api.example.com/v1", "http://8.8.8.8/v1", "http://169.254.169.254/v1", "http://172.32.0.1/v1", "http://localhost.evil.com/v1", "http://127.0.0.1@evil.com/v1", "ftp://localhost/v1", "nonsense", "https://u:p@api.example.com/v1", "https://api.example.com/v1?key=1"] {
            assert!(check_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn a_provider_is_added_only_when_it_would_load() {
        let old = "# mine\n[lm-studio]\nbase_url = \"http://127.0.0.1:1234/v1\"\n\n[far]\nbase_url = \"https://far.example/v1\"\nkey_env = \"GROQ_API_KEY\"";
        let new = with(old, " acme ", "https://api.acme.example/v1/ ", true).unwrap();
        assert_eq!(new, format!("{old}\n\n[acme]\nbase_url = \"https://api.acme.example/v1/\"\nkey_env = \"ACME_API_KEY\"\n"));
        assert_eq!(parse(&new).unwrap().into_iter().filter(|(_, c)| c.is_ok()).count(), 3);
        assert_eq!(with("", "acme", "http://localhost:1/v1", false).unwrap(), "[acme]\nbase_url = \"http://localhost:1/v1\"\n");
        for name in ["", "a b", "x]\n[y", "-x", "3x", "openrouter", "OpenRouter", "lm-studio", "LM_Studio", "groq"] {
            assert!(with(old, name, "https://x.example/v1", true).is_err(), "{name}");
        }
        for base in ["", "x.example/v1", "http://x.example/v1", "https://u:p@x.example/v1", "file:///etc/passwd"] {
            assert!(with(old, "acme", base, false).is_err(), "{base}");
        }
        assert!(with("[broken", "acme", "https://x.example/v1", false).is_err());
    }

    /// A key in the file is refused, and never repeated in the message.
    #[test]
    fn refuses_a_literal_key() {
        const KEY: &str = "gsk_abcdef0123456789";
        let url = "base_url = \"https://api.example.com/v1\"\n";
        for bad in [format!("{url}key = \"{KEY}\""), format!("{url}api_key = \"{KEY}\""), format!("{url}key_env = \"{KEY}\""), format!("{url}key_env = \"{}\"", KEY.to_uppercase().replace("GSK_", "GSK-")), format!("base_url = \"https://{KEY}@api.example.com/v1\"")] {
            let e = format!("{:#}", one(&bad).unwrap_err());
            assert!(e.contains("key_env") && !e.to_lowercase().contains("abcdef"), "{e}");
        }
        let e = format!("{:#}", parse(&format!("[x]\nkey_env = {KEY}\n")).unwrap_err());
        assert!(e.contains("line 2") && !e.contains(KEY), "{e}");
    }
}
