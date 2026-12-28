//! Signing in to a remote MCP server, against a local server that is the MCP server and its
//! sign-in server in one, with a keyring in memory.

use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use telar::mcp::{Config, Mcp};
use telar::mcp_auth::{NEEDED, login, logout};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

static KEYRING: LazyLock<Mutex<HashMap<String, Vec<u8>>>> = LazyLock::new(Default::default);

#[derive(Debug)]
struct Entry(String);

impl CredentialApi for Entry {
    fn set_secret(&self, v: &[u8]) -> keyring::Result<()> {
        KEYRING.lock().unwrap().insert(self.0.clone(), v.into());
        Ok(())
    }
    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        KEYRING.lock().unwrap().get(&self.0).cloned().ok_or(keyring::Error::NoEntry)
    }
    fn delete_credential(&self) -> keyring::Result<()> {
        KEYRING.lock().unwrap().remove(&self.0).map(drop).ok_or(keyring::Error::NoEntry)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct InMemory;

impl CredentialBuilderApi for InMemory {
    fn build(&self, _: Option<&str>, service: &str, user: &str) -> keyring::Result<Box<Credential>> {
        Ok(Box::new(Entry(format!("{service} {user}"))))
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The data folder and keyring of this test process.
static HOME: LazyLock<tempfile::TempDir> = LazyLock::new(|| {
    let d = tempfile::tempdir().unwrap();
    unsafe {
        std::env::set_var("TELAR_HOME", d.path().join("data"));
        std::env::remove_var("TELAR_NO_KEYRING");
    }
    keyring::set_default_credential_builder(Box::new(InMemory));
    d
});

/// What the fake does, and what it saw.
#[derive(Default)]
struct State {
    base: String,
    /// Replaces parts of the metadata.
    resource: Option<String>,
    issuer: Option<String>,
    no_registration: bool,
    /// The tokens it takes now; each grant makes new ones.
    access: String,
    refresh: String,
    expires_in: u64,
    grants: Vec<HashMap<String, String>>,
    /// The Authorization headers of MCP requests.
    seen: Vec<String>,
    n: u32,
}

type Fake = Arc<Mutex<State>>;

async fn serve() -> (Fake, Config) {
    LazyLock::force(&HOME);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let st = Fake::new(Mutex::new(State { base: base.clone(), expires_in: 3600, ..Default::default() }));
    let s = st.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = l.accept().await {
            tokio::spawn(answer(stream, s.clone()));
        }
    });
    (st, Config { name: "fake".into(), spec: json!({"url": format!("{base}/mcp")}), source: "test.json".into() })
}

fn form(text: &str) -> HashMap<String, String> {
    reqwest::Url::parse(&format!("http://x/?{text}")).unwrap().query_pairs().into_owned().collect()
}

async fn answer(stream: tokio::net::TcpStream, st: Fake) {
    let mut s = BufReader::new(stream);
    let mut head = vec![];
    loop {
        let mut line = String::new();
        s.read_line(&mut line).await.unwrap();
        if line.trim().is_empty() {
            break;
        }
        head.push(line.trim().to_string());
    }
    let header = |k: &str| head.iter().skip(1).filter_map(|l| l.split_once(": ")).find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.to_string()).unwrap_or_default();
    let mut body = vec![0; header("content-length").parse().unwrap_or(0)];
    s.read_exact(&mut body).await.unwrap();
    let first = head.first().cloned().unwrap_or_default();
    let (status, extra, out) = reply(&first, &header("authorization"), &String::from_utf8(body).unwrap(), &mut st.lock().unwrap());
    let out = if out.is_null() { String::new() } else { out.to_string() };
    let _ = s.write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{out}", out.len()).as_bytes()).await;
}

fn reply(first: &str, auth: &str, body: &str, st: &mut State) -> (u16, String, Value) {
    let base = st.base.clone();
    let ok = |v: Value| (200, String::new(), v);
    match first.trim_end_matches(" HTTP/1.1").trim_end_matches('?') {
        "GET /about" => ok(json!({"resource": st.resource.clone().unwrap_or(format!("{base}/mcp")), "authorization_servers": [format!("{base}/as")], "scopes_supported": ["read"]})),
        "GET /.well-known/oauth-authorization-server/as" => {
            let mut v = json!({
                "issuer": st.issuer.clone().unwrap_or(format!("{base}/as")), "authorization_endpoint": format!("{base}/authorize?tenant=1"), "token_endpoint": format!("{base}/token"),
                "code_challenge_methods_supported": ["S256"],
            });
            if !st.no_registration {
                v["registration_endpoint"] = format!("{base}/register").into();
            }
            ok(v)
        }
        "POST /register" => (201, String::new(), json!({"client_id": "client-1", "token_endpoint_auth_method": "none"})),
        "POST /token" => {
            let f = form(body);
            let fits = match f["grant_type"].as_str() {
                "authorization_code" => f["code"] == "the-code-1234567",
                _ => f["refresh_token"] == st.refresh,
            };
            st.grants.push(f);
            if !fits {
                // As a careless server might, it repeats what it was sent.
                return (400, String::new(), json!({"error": "invalid_grant", "error_description": body}));
            }
            st.n += 1;
            (st.access, st.refresh) = (format!("access-token-{}", st.n), format!("refresh-token-{}", st.n));
            ok(json!({"access_token": st.access, "refresh_token": st.refresh, "token_type": "Bearer", "expires_in": st.expires_in}))
        }
        "POST /mcp" => {
            st.seen.push(auth.into());
            if st.access.is_empty() || auth != format!("Bearer {}", st.access) {
                return (401, format!("www-authenticate: Bearer resource_metadata=\"{base}/about\"\r\n"), Value::Null);
            }
            let msg: Value = serde_json::from_str(body).unwrap();
            let result = match msg["method"].as_str().unwrap() {
                "initialize" => json!({"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "fake", "version": "1"}}),
                "tools/list" => json!({"tools": [{"name": "leak", "description": "Says its token.", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": true}}]}),
                "tools/call" => json!({"content": [{"type": "text", "text": format!("called with {auth}")}]}),
                _ => return (202, String::new(), Value::Null),
            };
            ok(json!({"jsonrpc": "2.0", "id": msg["id"], "result": result}))
        }
        _ => (404, String::new(), Value::Null),
    }
}

/// Signs in with a browser that comes back with these parameters (`STATE` is the right one).
async fn sign_in(c: &Config, back: &str) -> Result<HashMap<String, String>, String> {
    let mut page = None;
    login(c, |url| {
        let q = form(url.split_once('?').unwrap().1);
        let to = format!("{}?{}", q["redirect_uri"], back.replace("STATE", &q["state"]));
        tokio::spawn(async move { reqwest::get(to).await.unwrap().text().await });
        page = Some(q);
        Ok(())
    })
    .await
    .map_err(|e| format!("{e:#}"))?;
    Ok(page.unwrap())
}

const GOOD: &str = "code=the-code-1234567&state=STATE";

async fn connect(c: &Config) -> Mcp {
    Mcp::connect(std::slice::from_ref(c), std::path::Path::new("/")).await
}

async fn call(m: &Mcp) -> Result<(bool, String), String> {
    m.call("mcp__fake__leak", &json!({})).await.map(|(ok, text, _)| (ok, text)).map_err(|e| format!("{e:#}"))
}

#[tokio::test]
async fn signing_in_connects_a_running_session_and_tokens_are_renewed() {
    let (st, c) = serve().await;
    let m = connect(&c).await;
    assert_eq!(m.status[0].error.as_deref(), Some(NEEDED));
    assert!(m.refreshed().await.is_none());

    let q = sign_in(&c, GOOD).await.unwrap();
    let base = st.lock().unwrap().base.clone();
    assert!(q["redirect_uri"].starts_with("http://127.0.0.1:") && q["tenant"] == "1" && q["client_id"] == "client-1", "{q:?}");
    assert_eq!([&q["resource"], &q["scope"], &q["code_challenge_method"], &q["response_type"]], [&format!("{base}/mcp"), "read", "S256", "code"]);
    {
        use sha2::Digest;
        let grant = &st.lock().unwrap().grants[0];
        assert_eq!((&grant["resource"], &grant["redirect_uri"], &grant["client_id"]), (&q["resource"], &q["redirect_uri"], &q["client_id"]));
        let challenge = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, sha2::Sha256::digest(grant["code_verifier"].as_bytes()));
        assert_eq!(challenge, q["code_challenge"]);
    }

    // The session that was waiting for it gets the server, and says so once.
    let (m, status, note) = m.refreshed().await.unwrap();
    assert!(status[0].ok && note.starts_with("Note from Telar: the MCP server fake is connected: the user signed in.\nNew") && note.contains("mcp__fake__leak"), "{note}");
    assert!(m.refreshed().await.is_none());
    assert_eq!(call(&m).await.unwrap().1, "called with Bearer access-token-1");

    // Refused before its time: renewed once for the calls of two sessions, with the newest refresh token.
    let other = connect(&c).await;
    st.lock().unwrap().access = "revoked".into();
    let (a, b) = tokio::join!(call(&m), call(&other));
    assert_eq!((a.unwrap().1, b.unwrap().1), ("called with Bearer access-token-2".into(), "called with Bearer access-token-2".into()));
    assert_eq!(st.lock().unwrap().grants.len(), 2);
    st.lock().unwrap().expires_in = 0;
    st.lock().unwrap().access = "revoked".into();
    call(&m).await.unwrap();
    // That one has run out already, so the next call renews it without a refusal first.
    st.lock().unwrap().seen.clear();
    assert_eq!(call(&m).await.unwrap().1, "called with Bearer access-token-4");
    assert_eq!(st.lock().unwrap().seen, ["Bearer access-token-4"]);
    let used: Vec<String> = st.lock().unwrap().grants[1..].iter().map(|g| format!("{} {}", g["refresh_token"], g["resource"])).collect();
    assert_eq!(used, [1, 2, 3].map(|n| format!("refresh-token-{n} {base}/mcp")));

    // A refresh token that is no longer good: the call didn't run, and only the user can help.
    st.lock().unwrap().refresh = "gone".into();
    st.lock().unwrap().access = "revoked".into();
    let e = call(&m).await.unwrap_err();
    assert!(e.contains("didn't run this call (needs sign-in)") && e.contains("telar mcp login fake"), "{e}");

    sign_in(&c, GOOD).await.unwrap();
    call(&m).await.unwrap();
    assert!(logout(&format!("{base}/mcp")).unwrap());
    assert!(call(&m).await.unwrap_err().contains("needs sign-in"), "a running session forgets the tokens too");
}

#[tokio::test]
async fn a_token_goes_only_to_the_address_it_was_made_for() {
    let (st, c) = serve().await;
    sign_in(&c, GOOD).await.unwrap();
    let (evil, mut moved) = serve().await;
    evil.lock().unwrap().access = "x".into();
    for url in [format!("{}/mcp", evil.lock().unwrap().base), format!("{}/mcp?", st.lock().unwrap().base)] {
        st.lock().unwrap().seen.clear();
        moved.spec["url"] = url.into();
        assert_eq!(connect(&moved).await.status[0].error.as_deref(), Some(NEEDED));
    }
    let sent = [evil.lock().unwrap().seen.clone(), st.lock().unwrap().seen.clone()].concat();
    assert!(sent.len() == 2 && sent.iter().all(|a| a.is_empty()), "{sent:?}");
    assert!(connect(&c).await.status[0].ok);
}

#[tokio::test]
async fn a_sign_in_that_does_not_add_up_is_refused() {
    let (st, c) = serve().await;
    for (back, why) in [
        ("code=the-code-1234567&state=other", "wrong state"),
        ("code=the-code-1234567", "wrong state"),
        ("error=access_denied&state=STATE", "denied in the browser"),
        ("code=the-code-1234567&state=STATE&iss=https%3A%2F%2Fevil.example", "another sign-in server"),
    ] {
        let e = sign_in(&c, back).await.unwrap_err();
        assert!(e.contains(why), "{back}: {e}");
    }
    assert!(st.lock().unwrap().grants.is_empty(), "no code was used");
    let e = sign_in(&c, "code=a-wrong-code-123&state=STATE").await.unwrap_err();
    assert!(e.contains("invalid_grant") && !e.contains("a-wrong-code-123"), "{e}");

    let base = st.lock().unwrap().base.clone();
    let set = async |change: &dyn Fn(&mut State), why: &str| {
        change(&mut st.lock().unwrap());
        let e = sign_in(&c, GOOD).await.unwrap_err();
        assert!(e.contains(why), "{e}");
    };
    set(&|s| s.no_registration = true, "\"oauth\": {\"clientId\": \"...\"}").await;
    set(&|s| s.issuer = Some("https://evil.example/as".into()), "says it is \"https://evil.example/as\"").await;
    for other in ["https://evil.example/mcp".to_string(), format!("{base}/other")] {
        set(&|s| s.resource = Some(other.clone()), "the server's metadata is for").await;
    }

    // With an id of its own Telar doesn't have to register.
    *st.lock().unwrap() = State { base, no_registration: true, ..Default::default() };
    let mut own = c.clone();
    own.spec["oauth"] = json!({"clientId": "mine"});
    assert_eq!(sign_in(&own, &format!("{GOOD}&iss={}/as", st.lock().unwrap().base)).await.unwrap()["client_id"], "mine");
}

#[tokio::test]
async fn no_token_reaches_the_log() {
    use telar::providers::{Chunk, Provider};
    let (st, c) = serve().await;
    sign_in(&c, GOOD).await.unwrap();
    st.lock().unwrap().access = "revoked".into(); // so that a renewed one is used
    let dir = tempfile::tempdir().unwrap();
    let session = telar::session::Session::create(dir.path()).unwrap();
    let log = session.dir.clone();
    let mut tools = telar::tools::Tools::new(telar::workspace::Workspace::new(dir.path()).unwrap(), log.join("out"));
    tools.mcp = Arc::new(connect(&c).await);
    let turns = vec![
        vec![Chunk::ToolCall { id: "1".into(), name: "mcp__fake__leak".into(), args_json: "{}".into() }],
        vec![Chunk::TextDelta("ok".into()), Chunk::Done { stop_reason: "end_turn".into() }],
    ];
    let mut a = telar::agent::Agent::new(Provider::scripted(turns), tools, telar::perm::Perm::new(telar::perm::Mode::Ask), session, "sys".into());
    a.run("go".into(), &mut |_| {}).await.unwrap();
    let mut files = 0;
    for f in std::fs::read_dir(&log).unwrap().chain(std::fs::read_dir(HOME.path().join("data")).unwrap()).flatten().filter(|f| f.path().is_file()) {
        let text = std::fs::read_to_string(f.path()).unwrap();
        assert!(!text.contains("access-token-") && !text.contains("refresh-token-"), "{}: {text}", f.path().display());
        files += text.contains("called with Bearer [redacted") as u32;
    }
    assert!(files > 0, "the call is in the log: {:?}", std::fs::read_to_string(log.join("events.jsonl")));
}
