//! Models the user can pick: what runs locally (Ollama, llama.cpp), other agents over ACP,
//! the user's own servers (providers.toml), and each hosted provider once it is connected.
//! All are asked at once, each with its own short timeout: one that fails lists nothing
//! and leaves the others alone.

use crate::providers::custom::{self, Custom};
use crate::providers::price::{self, Price};
use crate::providers::{ANTHROPIC_VERSION, cloudflare_models, custom_models, get_json, list, model_window, number};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Serialize, Clone, Debug)]
pub struct Model {
    /// What `--model` takes, e.g. `ollama/llama3.1:latest`.
    pub spec: String,
    pub name: String,
    /// Where it runs, e.g. "Ollama · local", "OpenRouter · free".
    pub detail: String,
    pub free: bool,
    pub context: Option<u64>,
    /// USD per million input and output tokens (0 for local and free models).
    pub price: (f64, f64),
}

pub async fn models() -> Vec<Model> {
    let c = reqwest::Client::builder().timeout(Duration::from_secs(8)).build().expect("http client");
    let own: Vec<Custom> = custom::load().unwrap_or_default().into_iter().filter_map(|(_, p)| p.ok()).collect();
    let (local, llama, own, claude, workers, remote) = tokio::join!(ollama(&c), llamacpp(&c), customs(&c, &own), anthropic(&c), cloudflare(&c), openrouter(&c));
    // Other agents over ACP: they bring their own model and account, so no price here.
    let acp = crate::acp::available().into_iter().map(|(spec, name, cmd)| Model { spec, name, detail: format!("ACP · {cmd}"), free: false, context: None, price: (0.0, 0.0) });
    local.into_iter().chain(llama).chain(own).chain(acp).chain(claude).chain(workers).chain(remote).collect()
}

/// A model of a hosted provider. An unknown price is said in words, since 0 reads as free.
fn hosted(spec: String, name: &str, by: &str, context: Option<u64>, price: Option<Price>) -> Model {
    let detail = if price.is_some() { by.to_string() } else { format!("{by} · price unknown") };
    Model { spec, name: name.into(), detail, free: false, context, price: price.map_or((0.0, 0.0), |p| (p.input, p.output)) }
}

/// Only while llama-server runs; it lists the one model it has loaded.
async fn llamacpp(c: &reqwest::Client) -> Vec<Model> {
    let host = crate::providers::llama_host();
    let found = list(get_json(c, &format!("{host}/v1/models"), &[]).await, "data");
    found.iter().filter_map(|m| m["id"].as_str()).map(|id| Model { spec: format!("llamacpp/{id}"), name: id.rsplit('/').next().unwrap_or(id).into(), detail: "llama.cpp · local".into(), free: true, context: None, price: (0.0, 0.0) }).collect()
}

async fn customs(c: &reqwest::Client, all: &[Custom]) -> Vec<Model> {
    futures_util::future::join_all(all.iter().map(|p| custom_list(c, p))).await.concat()
}

async fn custom_list(c: &reqwest::Client, p: &Custom) -> Vec<Model> {
    let found: Vec<(String, Option<u64>)> = match p.models.as_slice() {
        // Servers list their embedding models too, which can't hold a conversation.
        [] => custom_models(c, p).await.iter().filter_map(|m| Some((m["id"].as_str().filter(|id| !id.contains("embed"))?.to_string(), model_window(m)))).collect(),
        named => named.iter().map(|m| (m.clone(), None)).collect(),
    };
    found
        .into_iter()
        .map(|(id, window)| {
            let (spec, context) = (format!("{}/{id}", p.name), p.context.or(window));
            match p.local {
                true => Model { spec, name: id, detail: format!("{} · local", p.name), free: true, context, price: (0.0, 0.0) },
                false => hosted(spec, &id, &p.name, context, None),
            }
        })
        .collect()
}

async fn anthropic(c: &reqwest::Client) -> Vec<Model> {
    let Some(key) = crate::creds::get("ANTHROPIC_API_KEY") else { return vec![] };
    let headers = [("x-api-key".to_string(), key), ("anthropic-version".to_string(), ANTHROPIC_VERSION.to_string())];
    claude_models(list(get_json(c, "https://api.anthropic.com/v1/models?limit=1000", &headers).await, "data"))
}

fn claude_models(found: Vec<Value>) -> Vec<Model> {
    let one = |m: &Value| {
        let id = m["id"].as_str()?;
        // The window Telar works in (`Provider::resolve`), not the model's largest.
        Some(hosted(format!("anthropic/{id}"), m["display_name"].as_str().unwrap_or(id), "Anthropic", Some(200_000), Price::anthropic(id)))
    };
    found.iter().filter_map(one).collect()
}

async fn cloudflare(c: &reqwest::Client) -> Vec<Model> {
    workers_models(cloudflare_models(c, "").await)
}

/// Those that can call tools: without tools Telar can't work.
fn workers_models(found: Vec<Value>) -> Vec<Model> {
    let one = |m: &Value| {
        let id = m["name"].as_str()?;
        let property = |k| price::cloudflare_property(m, k);
        property("function_calling").filter(|v| **v == "true" || **v == true)?;
        Some(hosted(format!("cloudflare/{id}"), id.rsplit('/').next().unwrap_or(id), "Cloudflare", property("context_window").and_then(number), Price::cloudflare(m)))
    };
    found.iter().filter_map(one).collect()
}

async fn ollama(c: &reqwest::Client) -> Vec<Model> {
    let host = crate::providers::ollama_host();
    let Ok(r) = c.get(format!("{host}/api/tags")).timeout(Duration::from_secs(2)).send().await else { return vec![] };
    let v: Value = r.json().await.unwrap_or_default();
    v["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).map(|n| Model { spec: format!("ollama/{n}"), name: n.into(), detail: "Ollama · local".into(), free: true, context: None, price: (0.0, 0.0) }).collect()
}

async fn openrouter(c: &reqwest::Client) -> Vec<Model> {
    if crate::creds::get("OPENROUTER_API_KEY").is_none() {
        return vec![];
    }
    let Ok(r) = c.get("https://openrouter.ai/api/v1/models").send().await else { return vec![] };
    let v: Value = r.json().await.unwrap_or_default();
    let mut out: Vec<Model> = v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["supported_parameters"].as_array().is_some_and(|p| p.iter().any(|x| x == "tools")))
        .filter_map(|m| {
            let id = m["id"].as_str()?;
            let free = id.ends_with(":free");
            Some(Model {
                spec: format!("openrouter/{id}"),
                name: m["name"].as_str().unwrap_or(id).to_string(),
                detail: if free { "OpenRouter · free".into() } else { "OpenRouter".into() },
                free,
                context: m["context_length"].as_u64(),
                price: (per_million(&m["pricing"]["prompt"]), per_million(&m["pricing"]["completion"])),
            })
        })
        .collect();
    out.sort_by(|a, b| b.free.cmp(&a.free).then(a.name.cmp(&b.name)));
    out
}

/// OpenRouter prices are USD per token, as strings.
fn per_million(v: &Value) -> f64 {
    v.as_str().and_then(|s| s.parse::<f64>().ok()).map(|p| (p * 1e6 * 100.0).round() / 100.0).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A server that is down, one that never answers and one that answers nonsense must not
    /// hide the one that works, and all are asked at once.
    #[tokio::test]
    async fn one_failing_provider_never_hides_the_others() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        async fn server(body: Option<&'static str>) -> String {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/v1", l.local_addr().unwrap());
            tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let _ = s.read(&mut [0; 4096]).await;
                match body {
                    Some(b) => s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{b}", b.len()).as_bytes()).await.unwrap(),
                    None => std::future::pending().await,
                }
            });
            base
        }
        let own = |name: &str, base: String, models: &[&str]| Custom { name: name.into(), base, key_env: None, context: None, models: models.iter().map(|m| m.to_string()).collect(), local: name != "far" };
        let all = [
            own("down", "http://127.0.0.1:1/v1".into(), &[]),
            own("silent", server(None).await, &[]),
            own("silent2", server(None).await, &[]),
            own("odd", server(Some("<html>")).await, &[]),
            own("good", server(Some(r#"{"data":[{"id":"org/m1","max_model_len":40960},{"id":"text-embedding-x"}]}"#)).await, &[]),
            own("far", "https://127.0.0.1:1/v1".into(), &["named"]),
        ];
        let t = std::time::Instant::now();
        let got = customs(&reqwest::Client::new(), &all).await;
        assert!(t.elapsed() < Duration::from_millis(5500), "one after the other: {:?}", t.elapsed());
        let short: Vec<_> = got.iter().map(|m| (m.spec.as_str(), m.detail.as_str(), m.free, m.context)).collect();
        assert_eq!(short, [("good/org/m1", "good · local", true, Some(40960)), ("far/named", "far · price unknown", false, None)]);
    }

    #[test]
    fn lists_claude_and_workers_models_with_what_they_cost() {
        let got = claude_models(vec![json!({"id": "claude-opus-5-6", "display_name": "Claude Opus 5.6"}), json!({"id": "claude-next-9", "display_name": "Claude Next"})]);
        assert_eq!((got[0].spec.as_str(), got[0].price, got[0].detail.as_str()), ("anthropic/claude-opus-5-6", (4.0, 20.0), "Anthropic"));
        assert_eq!(got[1].detail, "Anthropic · price unknown");
        let model = |name: &str, props: Value| json!({"name": name, "properties": props});
        let got = workers_models(vec![
            model("@cf/meta/tools", json!([{"property_id": "context_window", "value": "24000"}, {"property_id": "function_calling", "value": "true"}])),
            model("@cf/meta/no-tools", json!([{"property_id": "context_window", "value": "24000"}])),
        ]);
        assert_eq!(got.iter().map(|m| (m.spec.as_str(), m.context)).collect::<Vec<_>>(), [("cloudflare/@cf/meta/tools", Some(24000))]);
    }
}
