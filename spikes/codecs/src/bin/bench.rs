//! Scripted 20-turn coding session against one provider; prints per-turn usage and a summary.
//! cargo run --release --bin bench -- --provider ollama|ollama-openai|ollama-anthropic|llamacpp|openrouter|cloudflare

use serde_json::{Value, json};
use std::time::Instant;
use telar_codecs_spike::*;

const SYSTEM: &str = include_str!("system_prompt.txt");

const USER: &[&str] = &[
    "What files are in the project root? Use list_dir.",
    "Read Cargo.toml and tell me the crate name and its dependencies.",
    "List the src directory.",
    "Read src/main.rs and explain the startup sequence briefly.",
    "Read src/router.rs. Is there a bug in how paths are matched?",
    "Read src/config.rs. Which settings have defaults?",
    "List src/handlers, then read src/handlers/users.rs. Any missing error handling?",
    "Read tests/router_test.rs. Which router cases are untested?",
    "Read src/handlers/health.rs and say whether it is safe to call without auth.",
    "Read README.md. Does it match what src/main.rs does?",
    "Read src/handlers/mod.rs and list the registered routes.",
    "Suggest a one-line fix for the router bug. Read src/router.rs again if you need to.",
    "List the tests directory and confirm how many test files exist.",
    "Summarize the project in three bullets.",
];

fn fake_tool(name: &str, args: &Value) -> Result<String, String> {
    let path = args["path"].as_str().ok_or("missing string arg `path`")?;
    let p = path.trim_start_matches("./").trim_end_matches('/');
    let p = if p.is_empty() { "." } else { p };
    let out = match (name, p) {
        ("list_dir", ".") => "Cargo.toml\nREADME.md\nsrc/\ntests/",
        ("list_dir", "src") => "main.rs\nrouter.rs\nconfig.rs\nhandlers/",
        ("list_dir", "src/handlers") => "mod.rs\nhealth.rs\nusers.rs",
        ("list_dir", "tests") => "router_test.rs",
        ("read_file", "Cargo.toml") => "[package]\nname = \"tinyhttp\"\nversion = \"0.3.1\"\nedition = \"2021\"\n\n[dependencies]\ntokio = { version = \"1\", features = [\"full\"] }\nhyper = \"0.14\"\nserde = { version = \"1\", features = [\"derive\"] }\ntoml = \"0.5\"\n",
        ("read_file", "README.md") => "# tinyhttp\n\nA tiny HTTP server. Reads `tinyhttp.toml`, binds to the configured port and serves `/health` and `/users`.\n\nRun: `cargo run -- --config tinyhttp.toml`\n",
        ("read_file", "src/main.rs") => "mod config;\nmod handlers;\nmod router;\n\n#[tokio::main]\nasync fn main() {\n    let cfg = config::load(std::env::args().nth(2).as_deref()).expect(\"config\");\n    let router = handlers::routes();\n    let addr = ([0, 0, 0, 0], cfg.port).into();\n    println!(\"listening on {addr}\");\n    hyper::Server::bind(&addr).serve(router.into_service()).await.unwrap();\n}\n",
        ("read_file", "src/router.rs") => "pub struct Route { pub prefix: &'static str, pub handler: Handler }\npub struct Router { routes: Vec<Route> }\n\nimpl Router {\n    pub fn find(&self, path: &str) -> Option<&Handler> {\n        // first match wins\n        self.routes.iter().find(|r| path.starts_with(r.prefix)).map(|r| &r.handler)\n    }\n}\n",
        ("read_file", "src/config.rs") => "#[derive(serde::Deserialize)]\npub struct Config {\n    #[serde(default = \"default_port\")]\n    pub port: u16,\n    pub db_url: String,\n    #[serde(default)]\n    pub log_level: Option<String>,\n}\nfn default_port() -> u16 { 8080 }\n\npub fn load(path: Option<&str>) -> Result<Config, Box<dyn std::error::Error>> {\n    let text = std::fs::read_to_string(path.unwrap_or(\"tinyhttp.toml\"))?;\n    Ok(toml::from_str(&text)?)\n}\n",
        ("read_file", "src/handlers/mod.rs") => "mod health;\nmod users;\nuse crate::router::{Route, Router};\n\npub fn routes() -> Router {\n    Router::new(vec![\n        Route { prefix: \"/health\", handler: health::get },\n        Route { prefix: \"/users\", handler: users::get },\n    ])\n}\n",
        ("read_file", "src/handlers/health.rs") => "pub async fn get(_req: Request) -> Response {\n    Response::new(\"ok\".into())\n}\n",
        ("read_file", "src/handlers/users.rs") => "pub async fn get(req: Request) -> Response {\n    let id: u64 = req.uri().path().trim_start_matches(\"/users/\").parse().unwrap();\n    let user = db::find_user(id).await.unwrap();\n    Response::new(serde_json::to_string(&user).unwrap().into())\n}\n",
        ("read_file", "tests/router_test.rs") => "#[test]\nfn health_matches() {\n    let r = tinyhttp::handlers::routes();\n    assert!(r.find(\"/health\").is_some());\n}\n\n#[test]\nfn unknown_is_none() {\n    let r = tinyhttp::handlers::routes();\n    assert!(r.find(\"/nope\").is_none());\n}\n",
        _ => return Err(format!("error: not found: {path}")),
    };
    Ok(out.to_string())
}

fn tools() -> Vec<Tool> {
    let path = |d: &str| json!({"type": "object", "properties": {"path": {"type": "string", "description": d}}, "required": ["path"]});
    vec![
        Tool { name: "read_file", description: "Read a UTF-8 text file from the project and return its full contents.", schema: path("File path relative to the project root, e.g. src/main.rs") },
        Tool { name: "list_dir", description: "List the entries of a directory in the project. Directories end with '/'.", schema: path("Directory path relative to the project root; use . for the root") },
    ]
}

struct Row {
    prompt: u64,
    cached: u64,
    output: u64,
    ttft_ms: Option<u128>,
    total_ms: u128,
    calls_ok: usize,
    calls_bad: usize,
    leaked: bool,
    stop: String,
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let provider = flag("--provider").unwrap_or_else(|| "ollama".into());
    let turns: usize = flag("--turns").and_then(|s| s.parse().ok()).unwrap_or(20);
    let num_ctx: u32 = flag("--num-ctx").and_then(|s| s.parse().ok()).unwrap_or(8192);
    let max_tokens: u32 = flag("--max-tokens").and_then(|s| s.parse().ok()).unwrap_or(256);
    let hosted = matches!(provider.as_str(), "openrouter" | "cloudflare");
    let model = flag("--model").unwrap_or_else(|| if hosted { "openai/gpt-4.1-mini" } else { "llama3.1:latest" }.into());
    let session_id = format!("telar-spike-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs());
    let ollama_host = flag("--host").unwrap_or_else(|| "http://127.0.0.1:11434".into());
    let llama_host = flag("--host").unwrap_or_else(|| "http://127.0.0.1:8080".into());

    // Keys come only from the environment; skip cleanly when absent. Values are never printed.
    let skip = |why: &str| -> ! {
        println!("SKIP {provider}: {why}");
        std::process::exit(0)
    };
    match provider.as_str() {
        "openrouter" if env("OPENROUTER_API_KEY").is_none() => skip("OPENROUTER_API_KEY not set"),
        "cloudflare" if env("CF_ACCOUNT_ID").is_none() => skip("CF_ACCOUNT_ID not set"),
        "cloudflare" if env("CF_API_TOKEN").is_none() && env("CF_AIG_TOKEN").is_none() => skip("neither CF_API_TOKEN (REST API) nor CF_AIG_TOKEN (compat) set"),
        "ollama" | "ollama-openai" | "ollama-anthropic" | "openrouter" | "cloudflare" | "llamacpp" => {}
        p => {
            eprintln!("unknown provider {p}");
            std::process::exit(2)
        }
    }
    let client = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(1800)).build().unwrap();
    if provider == "llamacpp" && client.get(format!("{llama_host}/health")).send().is_err() {
        skip(&format!("no llama-server at {llama_host}"));
    }

    let tools = tools();
    let build = |msgs: &[Msg]| -> Req {
        let oa = || openai_body(&model, SYSTEM, &tools, msgs, max_tokens);
        match provider.as_str() {
            "ollama" => ollama_native(ollama_body(&model, SYSTEM, &tools, msgs, max_tokens, num_ctx), &ollama_host),
            "ollama-openai" => ollama_openai(oa(), &ollama_host, num_ctx),
            "ollama-anthropic" => ollama_anthropic(anthropic_body(&model, SYSTEM, &tools, msgs, max_tokens), &ollama_host),
            "llamacpp" => llamacpp(oa(), &llama_host, 0),
            "openrouter" => openrouter(oa(), &env("OPENROUTER_API_KEY").unwrap(), &session_id),
            "cloudflare" => {
                let (api, aig, up) = (env("CF_API_TOKEN"), env("CF_AIG_TOKEN"), env("CF_UPSTREAM_KEY"));
                let auth = match &api {
                    Some(t) => CfAuth::Rest { api_token: t },
                    None => CfAuth::Compat { aig_token: aig.as_deref(), upstream_key: up.as_deref() },
                };
                let gw = env("CF_GATEWAY_ID").unwrap_or_else(|| "default".into());
                cloudflare(oa(), &env("CF_ACCOUNT_ID").unwrap(), &gw, auth, &json!({"session": session_id, "project": "telar-spike"}))
            }
            _ => unreachable!(),
        }
    };

    println!("provider={provider} model={model} turns={turns} num_ctx={num_ctx} max_tokens={max_tokens}");
    println!("| turn | prompt | cached | hit % | reuse of prev prompt % | output | TTFT ms | total ms | calls ok/bad | stop |");
    println!("|---|---|---|---|---|---|---|---|---|---|");
    let mut msgs: Vec<Msg> = vec![];
    let mut user = USER.iter();
    let mut rows: Vec<Row> = vec![];
    for turn in 1..=turns {
        if !matches!(msgs.last(), Some(Msg::ToolResult { .. })) {
            match user.next() {
                Some(u) => msgs.push(Msg::User(u.to_string())),
                None => break,
            }
        }
        let req = build(&msgs);
        let t0 = Instant::now();
        let (mut text, mut calls, mut usage, mut stop, mut ttft) = (String::new(), vec![], (0, 0, 0), String::new(), None);
        let res = stream(&client, &req, |e| {
            if ttft.is_none() && matches!(e, Event::TextDelta(_) | Event::ToolCall { .. }) {
                ttft = Some(t0.elapsed().as_millis());
            }
            match e {
                Event::TextDelta(t) => text.push_str(&t),
                Event::ToolCall { id, name, args_json } => calls.push(Call { id, name, args_json }),
                Event::Usage { input, cached, output, cost } => {
                    usage = (input, cached, output);
                    if let Some(c) = cost {
                        eprintln!("  turn {turn} cost ${c:.6}");
                    }
                }
                Event::Done { stop_reason } => stop = stop_reason,
            }
        });
        if let Err(e) = res {
            println!("ERROR on turn {turn}: {e}");
            break;
        }
        let total_ms = t0.elapsed().as_millis();
        // A tool call written as plain text instead of a structured call counts as a parse failure.
        let leaked = calls.is_empty() && (text.contains("\"read_file\"") || text.contains("\"list_dir\"")) && text.contains("\"name\"");
        let (mut ok, mut bad) = (0, 0);
        let mut results = vec![];
        for c in &calls {
            let parsed: Result<Value, _> = serde_json::from_str(&c.args_json);
            let content = match parsed {
                Ok(v) if v.is_object() => match fake_tool(&c.name, &v) {
                    Ok(s) => {
                        ok += 1;
                        s
                    }
                    Err(s) if s.starts_with("error: not found") => {
                        ok += 1; // well-formed call, just a wrong path
                        s
                    }
                    Err(s) => {
                        bad += 1;
                        format!("error: {s}")
                    }
                },
                _ => {
                    bad += 1;
                    format!("error: arguments are not a JSON object: {}", c.args_json)
                }
            };
            results.push(Msg::ToolResult { id: c.id.clone(), name: c.name.clone(), content });
        }
        msgs.push(Msg::Assistant { text: text.clone(), calls: calls.clone() });
        msgs.extend(results);
        let r = Row { prompt: usage.0, cached: usage.1, output: usage.2, ttft_ms: ttft, total_ms, calls_ok: ok, calls_bad: bad, leaked, stop };
        let prev = rows.last().map(|p| p.prompt).unwrap_or(0);
        println!(
            "| {turn} | {} | {} | {:.1} | {} | {} | {} | {} | {}/{}{} | {} |",
            r.prompt, r.cached, pct(r.cached, r.prompt),
            if prev > 0 { format!("{:.1}", pct(r.cached, prev)) } else { "-".into() },
            r.output, r.ttft_ms.map(|t| t.to_string()).unwrap_or("-".into()), r.total_ms,
            r.calls_ok, r.calls_bad, if r.leaked { " (leaked as text)" } else { "" }, r.stop
        );
        rows.push(r);
    }
    summary(&rows);
}

fn pct(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 }
}

fn summary(rows: &[Row]) {
    if rows.is_empty() {
        return;
    }
    let sum = |f: fn(&Row) -> u64, rs: &[Row]| rs.iter().map(f).sum::<u64>();
    let warm = &rows[1..];
    let mut ttft: Vec<u128> = rows.iter().filter_map(|r| r.ttft_ms).collect();
    ttft.sort();
    let calls_ok: usize = rows.iter().map(|r| r.calls_ok).sum();
    let attempts: usize = rows.iter().map(|r| r.calls_ok + r.calls_bad + r.leaked as usize).sum();
    println!("\nturns: {}", rows.len());
    println!("cache hit % (all turns, sum cached / sum prompt): {:.1}", pct(sum(|r| r.cached, rows), sum(|r| r.prompt, rows)));
    println!("cache hit % (turns 2..N):                         {:.1}", pct(sum(|r| r.cached, warm), sum(|r| r.prompt, warm)));
    println!("prompt tokens total {} / cached {} / output {}", sum(|r| r.prompt, rows), sum(|r| r.cached, rows), sum(|r| r.output, rows));
    println!("TTFT median ms: {}", ttft.get(ttft.len() / 2).map(|t| t.to_string()).unwrap_or("-".into()));
    println!("tool calls parsed: {calls_ok}/{attempts} ({:.0}%)", if attempts == 0 { 0.0 } else { 100.0 * calls_ok as f64 / attempts as f64 });
}
