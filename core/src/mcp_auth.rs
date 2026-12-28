//! Signing in to remote MCP servers: OAuth 2.1 with PKCE, as MCP's authorization spec has it.
//!
//! A server that answers 401 names its sign-in server (`discover`). `login` registers Telar
//! there, sends the user's browser to it and trades the code that comes back for tokens.
//! `Http` puts the access token on each request and renews it when it runs out.
//!
//! Tokens are kept in the OS keyring only, under the server's exact address, together with
//! the sign-in server that made them. A config that names another address finds none, and
//! they are never sent anywhere else. Their values are registered for redaction.

use anyhow::{Context, Result, anyhow, bail};
use futures_util::stream::BoxStream;
use reqwest::Url;
use reqwest::header::{HeaderName, HeaderValue};
use rmcp::model::ClientJsonRpcMessage;
use rmcp::transport::streamable_http_client::{SseError, StreamableHttpClient, StreamableHttpError, StreamableHttpPostResponse, StreamableHttpResponseLimits};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use crate::connect::{Pkce, enc, listen};
use crate::creds;
use crate::mcp::Config;
use crate::session::{add_secret, redact};

/// A server's status when the user has to sign in. The app looks for this text.
pub const NEEDED: &str = "needs sign-in";
/// How long the user has to finish in the browser.
const LOGIN_LIMIT: Duration = Duration::from_secs(300);
const REQUEST_LIMIT: Duration = Duration::from_secs(20);
/// Tokens are renewed this many seconds before they run out.
const EARLY: u64 = 30;
const MAX_BODY: usize = 256 << 10;

// ponytail: one keyring entry per server. Windows allows 2560 bytes in one, which very long
// tokens can pass; saving then fails with the keyring's error. Split the entry if that comes up.
#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    /// The MCP server's address, exactly as configured.
    server: String,
    issuer: String,
    resource: String,
    token_endpoint: String,
    client: Client,
    access: String,
    refresh: Option<String>,
    /// Unix seconds.
    expires: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Client {
    id: String,
    secret: Option<String>,
    /// How the token endpoint wants the secret (`token_endpoint_auth_method`).
    method: String,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Tokens {
    fn expired(&self) -> bool {
        self.expires.is_some_and(|e| e <= now() + EARLY)
    }

    fn hide(&self) {
        for s in [Some(&self.access), self.refresh.as_ref(), self.client.secret.as_ref()].into_iter().flatten() {
            add_secret("MCP sign-in", s);
        }
    }

    fn load(server: &str) -> Result<Option<Self>> {
        let t = creds::read(&key(server))?.and_then(|v| serde_json::from_str::<Self>(&v).ok()).filter(|t| t.server == server);
        Ok(t.inspect(Self::hide))
    }

    fn save(&self) -> Result<()> {
        self.hide();
        creds::set(&key(&self.server), &serde_json::to_string(self)?)
    }
}

fn hash(server: &str) -> String {
    sha2::Sha256::digest(server.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The keyring entry's name. A hash, since an address can hold a key of its own.
fn key(server: &str) -> String {
    format!("mcp-sign-in-{}", hash(server))
}

/// How often each server was signed in to or out of in this process, so running sessions notice.
static CHANGES: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

pub fn changes(server: &str) -> u64 {
    CHANGES.lock().unwrap().get(server).copied().unwrap_or(0)
}

fn changed(server: &str) {
    *CHANGES.lock().unwrap().entry(server.into()).or_default() += 1;
}

/// Whether there is a sign-in for this address. It may have run out.
pub fn signed_in(server: &str) -> bool {
    creds::get(&key(server)).is_some()
}

/// Forgets the tokens. False if there were none.
pub fn logout(server: &str) -> Result<bool> {
    let had = creds::remove(&key(server))?;
    changed(server);
    Ok(had)
}

/// One refresh at a time per server, in all of Telar's processes: a sign-in server that gives
/// a new refresh token each time treats a second use of the old one as theft.
async fn lock(server: &str) -> Result<std::fs::File> {
    let dir = crate::session::data_home();
    std::fs::create_dir_all(&dir)?;
    let f = std::fs::File::create(dir.join(format!("mcp-{}.lock", &hash(server)[..16])))?;
    for _ in 0..250 {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    bail!("another Telar is still renewing it")
}

// ---- Requests to addresses that the MCP server or its sign-in server names

/// Not on this computer, a private network or another special range.
fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_multicast() || ip.is_documentation())
                && !(a == 0 || a >= 240 || (a, b, c) == (192, 0, 0))
                && !(a == 100 && (64..128).contains(&b) || a == 198 && (18..20).contains(&b))
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            // NAT64 and 6to4 addresses hold an IPv4 one.
            let v4 = |hi: u16, lo: u16| public(IpAddr::V4(((hi as u32) << 16 | lo as u32).into()));
            match s {
                [0x64, 0xff9b, ..] => v4(s[6], s[7]),
                [0x2002, hi, lo, ..] => v4(hi, lo),
                _ => (s[0] & 0xe000) == 0x2000 && (s[0], s[1]) != (0x2001, 0xdb8),
            }
        }
    }
}

fn host(url: &Url) -> &str {
    url.host_str().unwrap_or_default().trim_matches(['[', ']'])
}

/// https, or plain http that stays on this computer.
fn secure(url: &Url) -> Result<()> {
    let h = host(url);
    let here = h == "localhost" || h.parse::<IpAddr>().is_ok_and(|ip| ip.to_canonical().is_loopback());
    if url.scheme() == "https" || url.scheme() == "http" && here { Ok(()) } else { Err(anyhow!("{} is not https", url.origin().ascii_serialization())) }
}

async fn resolve(url: &Url) -> Result<Vec<std::net::SocketAddr>> {
    let h = host(url);
    let found = tokio::time::timeout(REQUEST_LIMIT, tokio::net::lookup_host((h, url.port_or_known_default().unwrap_or(443)))).await;
    let found: Vec<_> = found.with_context(|| format!("looking up {h} took too long"))?.with_context(|| format!("looking up {h}"))?.collect();
    if found.is_empty() { Err(anyhow!("{h} has no address")) } else { Ok(found) }
}

/// Same-host redirects that keep method and body, as rmcp's own client follows them.
fn redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|a| {
        let same = a.previous().first().is_some_and(|f| f.origin() == a.url().origin());
        if same && a.previous().len() <= 5 && matches!(a.status().as_u16(), 307 | 308) { a.follow() } else { a.stop() }
    })
}

/// Reaches the addresses a sign-in names. `local`: the MCP server is on this computer or a
/// private network itself, so they may be there too. Otherwise a server on the internet could
/// make Telar call into the user's network.
#[derive(Clone, Copy)]
struct Net {
    local: bool,
}

impl Net {
    async fn of(server: &Url) -> Result<Self> {
        secure(server)?;
        Ok(Self { local: resolve(server).await?.iter().all(|a| !public(a.ip())) })
    }

    async fn client(self, url: &Url) -> Result<reqwest::Client> {
        secure(url)?;
        let found = resolve(url).await?;
        if !self.local && found.iter().any(|a| !public(a.ip())) {
            bail!("{} is on a private network, and the MCP server isn't", host(url));
        }
        // The addresses just checked are the ones used, whatever the name says next.
        Ok(reqwest::Client::builder().timeout(REQUEST_LIMIT).redirect(redirects()).resolve_to_addrs(host(url), &found).build()?)
    }

    /// The JSON object at `url`. None when there isn't one.
    async fn metadata(self, url: &Url) -> Result<Option<Value>> {
        let r = self.client(url).await?.get(url.clone()).header("accept", "application/json").send().await.with_context(|| format!("reading {url}"))?;
        if r.status().is_server_error() {
            bail!("{url} answered HTTP {}", r.status());
        }
        if !r.status().is_success() {
            return Ok(None);
        }
        Ok(serde_json::from_slice(&body(r).await?).ok().filter(Value::is_object))
    }
}

async fn body(mut r: reqwest::Response) -> Result<Vec<u8>> {
    let mut out = vec![];
    while let Some(c) = r.chunk().await? {
        out.extend_from_slice(&c);
        if out.len() > MAX_BODY {
            bail!("the answer is too long");
        }
    }
    Ok(out)
}

/// A server's own words, short and without tokens or control characters.
fn said(v: &Value) -> String {
    let texts = ["error", "error_description"].iter().filter_map(|k| v[*k].as_str()).collect::<Vec<_>>().join(": ");
    redact(&texts).chars().filter(|c| !c.is_control()).take(200).collect()
}

// ---- Discovery

/// The value of `name` in a `WWW-Authenticate` header.
fn param(headers: &[String], name: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r#"(?i)(?:^|[\s,]){name}\s*=\s*(?:"((?:[^"\\]|\\.)*)"|([^\s,"]+))"#)).unwrap();
    headers.iter().find_map(|h| re.captures(h)).map(|c| c.get(1).map_or_else(|| c[2].to_string(), |q| q.as_str().replace('\\', "")))
}

fn at(base: &Url, path: String) -> Url {
    let mut u = base.clone();
    u.set_path(&path);
    u.set_query(None);
    u.set_fragment(None);
    u
}

/// Whether tokens for `resource` are for the server at `url`: its address or one above it.
fn covers(resource: &str, url: &Url) -> bool {
    let Ok(r) = Url::parse(resource) else { return false };
    let (above, path) = (r.path().trim_end_matches('/'), url.path().trim_end_matches('/'));
    r.origin() == url.origin() && r.fragment().is_none() && (r.query().is_none() || r.query() == url.query()) && (path == above || path.starts_with(&format!("{above}/")))
}

fn same_issuer(a: &str, b: &str) -> bool {
    a.strip_suffix('/').unwrap_or(a) == b.strip_suffix('/').unwrap_or(b)
}

struct Found {
    resource: String,
    issuer: String,
    /// The sign-in server's metadata.
    meta: Value,
    scope: Option<String>,
}

/// Finds the sign-in server from the headers of the MCP server's 401.
async fn discover(net: Net, url: &Url, challenge: &[String]) -> Result<Found> {
    let path = url.path().trim_end_matches('/');
    let known = "/.well-known/oauth-protected-resource";
    let places = match param(challenge, "resource_metadata") {
        Some(u) => vec![Url::parse(&u).context("the server's resource_metadata is not an address")?],
        None if path.is_empty() => vec![at(url, known.into())],
        None => vec![at(url, format!("{known}{path}")), at(url, known.into())],
    };
    let mut about = None;
    for p in &places {
        about = net.metadata(p).await?;
        if about.is_some() {
            break;
        }
    }
    let (resource, issuer, scopes) = match &about {
        Some(v) => {
            let resource = v["resource"].as_str().unwrap_or_default();
            if !covers(resource, url) {
                bail!("the server's metadata is for {resource:?}, not for {}", at(url, url.path().into()));
            }
            (resource.to_string(), v["authorization_servers"][0].as_str().context("the server names no sign-in server")?.to_string(), list(&v["scopes_supported"]))
        }
        // Servers from before MCP had that metadata are their own sign-in server.
        None => (at(url, url.path().into()).into(), url.origin().ascii_serialization(), None),
    };

    let base = Url::parse(&issuer).ok().filter(|u| u.query().is_none() && u.fragment().is_none()).with_context(|| format!("the sign-in server {issuer:?} is not an address"))?;
    let tenant = base.path().trim_end_matches('/');
    let mut places = vec![format!("/.well-known/oauth-authorization-server{tenant}"), format!("/.well-known/openid-configuration{tenant}")];
    if !tenant.is_empty() {
        places.push(format!("{tenant}/.well-known/openid-configuration"));
    }
    for p in places {
        let Some(meta) = net.metadata(&at(&base, p)).await? else { continue };
        let says = meta["issuer"].as_str().unwrap_or_default();
        if !same_issuer(says, &issuer) {
            bail!("the sign-in server {issuer} says it is {says:?}");
        }
        if !meta["code_challenge_methods_supported"].as_array().is_some_and(|m| m.iter().any(|m| m == "S256")) {
            bail!("the sign-in server {issuer} doesn't support PKCE with S256, which Telar needs");
        }
        let mut scope = param(challenge, "scope").or(scopes);
        // What OpenID servers want before they give a refresh token.
        if let Some(s) = scope.as_mut().filter(|s| !s.split(' ').any(|x| x == "offline_access")) && meta["scopes_supported"].as_array().is_some_and(|x| x.iter().any(|x| x == "offline_access")) {
            s.push_str(" offline_access");
        }
        return Ok(Found { resource, issuer: says.into(), meta, scope });
    }
    bail!("{issuer} doesn't describe how to sign in (no OAuth or OpenID metadata)")
}

fn list(v: &Value) -> Option<String> {
    let s: Vec<&str> = v.as_array()?.iter().filter_map(|s| s.as_str()).collect();
    (!s.is_empty()).then(|| s.join(" "))
}

fn endpoint(meta: &Value, name: &str) -> Result<Url> {
    meta[name].as_str().and_then(|u| Url::parse(u).ok()).with_context(|| format!("the sign-in server gives no {name}"))
}

// ---- Signing in

/// The address of a remote server that Telar can sign in to: one whose config has no
/// `Authorization` header of its own.
pub fn remote(c: &Config) -> Option<String> {
    crate::mcp::http(c).filter(|(_, headers)| !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization"))).map(|(url, _)| url)
}

/// Signs in to `c`. `open` shows the user the page; dropping the future cancels it.
pub async fn login(c: &Config, open: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    let server = remote(c).with_context(|| format!("{} needs no sign-in: it is a local program, or its config has an Authorization header", c.name))?;
    // Before the browser: without a keyring there is nowhere to keep the result.
    creds::read(&key(&server))?;
    let url = Url::parse(&server).with_context(|| format!("the address of {}", c.name))?;
    let net = Net::of(&url).await.context("signing in needs a safe connection to the server")?;

    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "telar", "version": env!("CARGO_PKG_VERSION")}}});
    let mut ask = net.client(&url).await?.post(url.clone()).header("accept", "application/json, text/event-stream").json(&hello);
    for (k, v) in crate::mcp::http(c).unwrap_or_default().1 {
        ask = ask.header(k, v);
    }
    let r = ask.send().await.with_context(|| format!("reaching {}", c.name))?;
    if r.status() != reqwest::StatusCode::UNAUTHORIZED {
        bail!("{} doesn't ask for a sign-in (it answered HTTP {})", c.name, r.status());
    }
    let challenge: Vec<String> = r.headers().get_all("www-authenticate").iter().filter_map(|h| h.to_str().ok().map(String::from)).collect();
    let found = discover(net, &url, &challenge).await?;

    let (callback, answer) = listen("Telar has the answer. You can close this tab and go back to Telar.", "The sign-in was not finished. Go back to Telar.").await?;
    let client = match c.spec["oauth"]["clientId"].as_str() {
        Some(id) => Client { id: crate::mcp::expand(id), secret: None, method: "none".into() },
        None => register(net, &found, &callback).await.with_context(|| {
            format!("no client id for {}. If its provider lets you register an app, register one with the redirect address http://127.0.0.1/callback (any port), and put its id into the server's entry in {} as \"oauth\": {{\"clientId\": \"...\"}}", found.issuer, c.source.display())
        })?,
    };
    let pkce = Pkce::new();
    let mut page = endpoint(&found.meta, "authorization_endpoint")?;
    net.client(&page).await?; // the browser goes there, under the same rules
    page.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &client.id)
        .append_pair("redirect_uri", &callback)
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &pkce.state)
        .append_pair("resource", &found.resource)
        .extend_pairs(found.scope.iter().map(|s| ("scope", s)));
    open(page.as_str())?;

    let answer = tokio::time::timeout(LOGIN_LIMIT, answer).await.context("nobody finished the sign-in in the browser within 5 minutes")??;
    let get = |k: &str| answer.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if get("state") != Some(&pkce.state) {
        bail!("the browser's answer is not for this sign-in (wrong state); try again");
    }
    match get("iss") {
        Some(iss) if !same_issuer(iss, &found.issuer) => bail!("the answer came from another sign-in server than {}", found.issuer),
        None if found.meta["authorization_response_iss_parameter_supported"] == true => bail!("the answer doesn't say which sign-in server it is from"),
        _ => {}
    }
    match get("error") {
        Some("access_denied") => bail!("the sign-in was denied in the browser"),
        Some(e) => bail!("the sign-in failed: {}", said(&json!({"error": e, "error_description": get("error_description")}))),
        None => {}
    }
    let code = get("code").context("the browser's answer has no code")?;
    add_secret("MCP sign-in", code);
    add_secret("MCP sign-in", &pkce.verifier);

    let mut t = Tokens { server: server.clone(), issuer: found.issuer, resource: found.resource, token_endpoint: endpoint(&found.meta, "token_endpoint")?.into(), client, access: String::new(), refresh: None, expires: None };
    let grant = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &callback), ("code_verifier", &pkce.verifier)];
    grant_tokens(net, &mut t, &grant).await.map_err(|(e, _)| e)?;
    let _lock = lock(&server).await?;
    t.save()?;
    changed(&server);
    Ok(())
}

/// Dynamic client registration.
async fn register(net: Net, found: &Found, callback: &str) -> Result<Client> {
    let url = endpoint(&found.meta, "registration_endpoint").context("it doesn't let apps register themselves")?;
    let what = json!({
        "client_name": "Telar", "redirect_uris": [callback], "application_type": "native", "token_endpoint_auth_method": "none",
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
    });
    let r = net.client(&url).await?.post(url).json(&what).send().await.context("registering Telar")?;
    let status = r.status();
    let v: Value = serde_json::from_slice(&body(r).await?).unwrap_or_default();
    let id = v["client_id"].as_str().filter(|_| status.is_success()).with_context(|| format!("it refused to register Telar: HTTP {status} {}", said(&v)))?;
    let secret = v["client_secret"].as_str().filter(|s| !s.is_empty()).map(String::from);
    let method = v["token_endpoint_auth_method"].as_str().unwrap_or(if secret.is_some() { "client_secret_basic" } else { "none" });
    Ok(Client { id: id.into(), method: method.into(), secret })
}

/// Asks the token endpoint and puts what it gives into `t`. The error says whether the grant
/// itself was refused, so that trying it again is useless.
async fn grant_tokens(net: Net, t: &mut Tokens, grant: &[(&str, &str)]) -> Result<(), (anyhow::Error, bool)> {
    let run = async {
        let url = Url::parse(&t.token_endpoint)?;
        let mut form = grant.to_vec();
        form.push(("resource", &t.resource));
        let mut ask = net.client(&url).await?.post(url).header("accept", "application/json").header("content-type", "application/x-www-form-urlencoded");
        match &t.client.secret {
            Some(s) if t.client.method == "client_secret_basic" => ask = ask.basic_auth(enc(&t.client.id), Some(enc(s))),
            s => {
                form.push(("client_id", &t.client.id));
                form.extend(s.iter().map(|s| ("client_secret", s.as_str())));
            }
        }
        let form = form.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&");
        let r = ask.body(form).send().await.with_context(|| format!("reaching {}", t.issuer))?;
        let status = r.status();
        anyhow::Ok((status, serde_json::from_slice::<Value>(&body(r).await?).unwrap_or_default()))
    };
    let (status, v) = run.await.map_err(|e| (e, false))?;
    if !status.is_success() {
        let refused = matches!(v["error"].as_str(), Some("invalid_grant" | "invalid_client" | "unauthorized_client"));
        return Err((anyhow!("{} gave no token: HTTP {status} {}", t.issuer, said(&v)), refused));
    }
    // It goes into a header, and `redact` has to find it again in JSON.
    let access = v["access_token"].as_str().filter(|a| !a.is_empty() && a.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\'));
    let (Some(access), true) = (access, v["token_type"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("bearer"))) else {
        return Err((anyhow!("{} gave no usable token", t.issuer), false));
    };
    t.access = access.into();
    if let Some(r) = v["refresh_token"].as_str() {
        t.refresh = Some(r.into());
    }
    t.expires = v["expires_in"].as_u64().or_else(|| v["expires_in"].as_str()?.parse().ok()).map(|s| now().saturating_add(s));
    t.hide();
    Ok(())
}

// ---- Using the tokens

/// The sign-in of one server in one session.
#[derive(Default)]
pub struct Auth {
    /// None for a server that Telar can't sign in to.
    server: Option<String>,
    /// The tokens in use, and `changes` when they were read.
    held: Mutex<(u64, Option<Tokens>)>,
    problem: Mutex<Option<String>>,
}

impl Auth {
    pub fn new(c: &Config) -> Arc<Self> {
        Arc::new(Self { server: remote(c), ..Default::default() })
    }

    pub fn server(&self) -> Option<&str> {
        self.server.as_deref()
    }

    /// Why the last request was refused, if it was for want of a sign-in.
    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }

    /// The access token to send. None before the first 401: until then nobody asked for one,
    /// and the keyring may be locked.
    async fn token(&self) -> Option<String> {
        let server = self.server.as_deref()?;
        let held = {
            let (now, mut held) = (changes(server), self.held.lock().unwrap());
            if held.0 != now {
                *held = (now, None);
            }
            held.1.clone()?
        };
        if held.expired() && let Some(t) = self.renew(Some(held.access.clone())).await {
            return Some(t);
        }
        Some(held.access)
    }

    /// A token other than `used`, which was refused or ran out: one that another request or
    /// Telar process has got meanwhile, or a new one. None: the user has to sign in.
    async fn renew(&self, used: Option<String>) -> Option<String> {
        let server = self.server.clone()?;
        let at = changes(&server);
        // In a task of its own: stopped halfway, a new refresh token would be lost for good.
        let r = tokio::spawn(async move { renewed(&server, used.as_deref()).await }).await.unwrap_or_else(|e| Err(e.into()));
        let (t, problem) = match r {
            Ok(Some(t)) => (Some(t), None),
            Ok(None) => (None, Some(NEEDED.into())),
            Err(e) => (None, Some(format!("its sign-in could not be renewed: {}", redact(&format!("{e:#}"))))),
        };
        *self.problem.lock().unwrap() = problem;
        *self.held.lock().unwrap() = (at, t.clone());
        t.map(|t| t.access)
    }
}

async fn renewed(server: &str, used: Option<&str>) -> Result<Option<Tokens>> {
    let _lock = lock(server).await?;
    // `login` tells the user what is wrong with the keyring.
    let Some(mut t) = Tokens::load(server).unwrap_or_default() else { return Ok(None) };
    if used != Some(&t.access) && !t.expired() {
        return Ok(Some(t));
    }
    let Some(refresh) = t.refresh.clone() else { return Ok(None) };
    let net = Net::of(&Url::parse(server)?).await?;
    match grant_tokens(net, &mut t, &[("grant_type", "refresh_token"), ("refresh_token", &refresh)]).await {
        Ok(()) => {
            if let Err(e) = t.save() {
                eprintln!("telar: a renewed MCP sign-in works for this session only: {e:#}");
            }
            Ok(Some(t))
        }
        Err((_, true)) => {
            creds::remove(&key(server))?;
            Ok(None)
        }
        Err((e, false)) => Err(e),
    }
}

type Refused = StreamableHttpError<reqwest::Error>;

/// Whether the server wants a (new) token.
fn unauthorized(e: &Refused) -> bool {
    match e {
        StreamableHttpError::AuthRequired(_) => true,
        // A 401 without a WWW-Authenticate header.
        StreamableHttpError::UnexpectedServerResponse(t) => t.starts_with("HTTP 401"),
        StreamableHttpError::Client(e) => e.status() == Some(reqwest::StatusCode::UNAUTHORIZED),
        _ => false,
    }
}

/// Whether a request failed because the server wanted a (new) token, so nothing was done.
pub fn refused(e: &rmcp::transport::DynamicTransportError) -> bool {
    e.error.downcast_ref::<Refused>().is_some_and(unauthorized)
}

/// rmcp's HTTP client with the server's access token on each request.
#[derive(Clone)]
pub struct Http {
    http: reqwest::Client,
    auth: Arc<Auth>,
}

impl Http {
    pub fn new(auth: Arc<Auth>) -> Result<Self> {
        // As rmcp's default: a pooled connection can stall on Linux.
        Ok(Self { http: reqwest::Client::builder().pool_max_idle_per_host(0).redirect(redirects()).build()?, auth })
    }

    /// Sends a request, and again with a new token if this one is refused: a 401 means that
    /// the server did nothing yet. `own` is the config's Authorization header.
    async fn send<T, F: Future<Output = Result<T, Refused>>>(&self, own: Option<String>, request: impl Fn(Option<String>) -> F) -> Result<T, Refused> {
        let mut used = if own.is_some() { own.clone() } else { self.auth.token().await };
        // Without one the first try may only find that the keyring's was withdrawn.
        let tries = if own.is_some() { 0 } else if used.is_some() { 1 } else { 2 };
        let mut r = request(used.clone()).await;
        for _ in 0..tries {
            if !r.as_ref().is_err_and(unauthorized) {
                break;
            }
            let Some(t) = self.auth.renew(used).await else { break };
            used = Some(t);
            r = request(used.clone()).await;
            if r.as_ref().is_err_and(unauthorized) {
                *self.auth.problem.lock().unwrap() = Some(NEEDED.into());
            }
        }
        if own.is_some() && r.as_ref().is_err_and(unauthorized) {
            *self.auth.problem.lock().unwrap() = Some("the server refused the Authorization header in its config".into());
        }
        if !r.as_ref().is_err_and(unauthorized) {
            *self.auth.problem.lock().unwrap() = None;
        }
        r
    }
}

type Headers = HashMap<HeaderName, HeaderValue>;
type Events = BoxStream<'static, Result<sse_stream::Sse, SseError>>;

impl StreamableHttpClient for Http {
    type Error = reqwest::Error;

    async fn post_message(&self, uri: Arc<str>, message: ClientJsonRpcMessage, session: Option<Arc<str>>, own: Option<String>, headers: Headers) -> Result<StreamableHttpPostResponse, Refused> {
        self.post_message_with_response_limits(uri, message, session, own, headers, Default::default()).await
    }

    async fn post_message_with_response_limits(&self, uri: Arc<str>, message: ClientJsonRpcMessage, session: Option<Arc<str>>, own: Option<String>, headers: Headers, limits: StreamableHttpResponseLimits) -> Result<StreamableHttpPostResponse, Refused> {
        self.send(own, |t| self.http.post_message_with_response_limits(uri.clone(), message.clone(), session.clone(), t, headers.clone(), limits.clone())).await
    }

    async fn delete_session(&self, uri: Arc<str>, session: Arc<str>, own: Option<String>, headers: Headers) -> Result<(), Refused> {
        self.send(own, |t| self.http.delete_session(uri.clone(), session.clone(), t, headers.clone())).await
    }

    async fn get_stream(&self, uri: Arc<str>, session: Option<Arc<str>>, last: Option<String>, own: Option<String>, headers: Headers) -> Result<Events, Refused> {
        self.send(own, |t| self.http.get_stream(uri.clone(), session.clone(), last.clone(), t, headers.clone())).await
    }

    async fn get_stream_with_max_sse_event_size(&self, uri: Arc<str>, session: Option<Arc<str>>, last: Option<String>, own: Option<String>, headers: Headers, max: usize) -> Result<Events, Refused> {
        self.send(own, |t| self.http.get_stream_with_max_sse_event_size(uri.clone(), session.clone(), last.clone(), t, headers.clone(), max)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_checked() {
        for (ip, yes) in [
            ("1.1.1.1", true), ("2606:4700::1111", true), ("127.0.0.1", false), ("10.1.2.3", false), ("169.254.169.254", false), ("100.64.0.1", false),
            ("0.0.0.0", false), ("::1", false), ("::ffff:10.0.0.1", false), ("fd00::1", false), ("fe80::1", false), ("64:ff9b::a00:1", false), ("2002:7f00:1::", false),
        ] {
            assert_eq!(public(ip.parse().unwrap()), yes, "{ip}");
        }
        for (url, yes) in [("https://a.example", true), ("http://localhost:1", true), ("http://[::1]:1", true), ("http://127.0.0.2", true), ("http://a.example", false), ("http://192.168.1.2", false), ("http://localhost.a.example", false), ("file:///etc", false)] {
            assert_eq!(secure(&Url::parse(url).unwrap()).is_ok(), yes, "{url}");
        }
        let server = Url::parse("https://a.example/team/mcp").unwrap();
        for (r, yes) in [
            ("https://a.example/team/mcp", true), ("https://a.example/team/mcp/", true), ("https://a.example", true), ("https://a.example/team", true),
            ("https://a.example/te", false), ("https://a.example/team/mcp/x", false), ("https://b.example/team/mcp", false), ("http://a.example/team/mcp", false), ("https://a.example:444/", false), ("", false),
        ] {
            assert_eq!(covers(r, &server), yes, "{r}");
        }
    }

    #[tokio::test]
    async fn a_public_server_cannot_send_telar_into_the_private_network() {
        let url = |u| Url::parse(u).unwrap();
        for u in ["https://127.0.0.1/x", "https://192.168.1.1/x", "https://169.254.169.254/x", "https://localhost/x"] {
            assert!(Net { local: false }.client(&url(u)).await.unwrap_err().to_string().contains("private network"), "{u}");
            assert!(Net { local: true }.client(&url(u)).await.is_ok(), "{u}");
        }
        assert!(Net { local: true }.client(&url("http://192.168.1.1/x")).await.is_err());
    }

    #[test]
    fn reads_the_challenge() {
        let h = [r#"Basic realm="x""#.to_string(), r#"Bearer error="invalid_token", resource_metadata="https://a.example/m?x=1,2", scope="a b""#.to_string()];
        assert_eq!(param(&h, "resource_metadata").as_deref(), Some("https://a.example/m?x=1,2"));
        assert_eq!(param(&h, "scope").as_deref(), Some("a b"));
        assert_eq!(param(&h, "error_description"), None);
        assert_eq!(param(&["Bearer scope=one, realm=x".into()], "scope").as_deref(), Some("one"));
    }
}
