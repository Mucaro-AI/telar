//! Provider layer: a model spec (`ollama/llama3.1:latest`) becomes a profile that
//! builds the request, and one async driver streams it through the right codec.
//! Keys come from the environment or the OS keyring (`creds`); header values are never
//! logged or printed.

pub mod codec;
pub mod custom;
pub mod price;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub use codec::{Call, Chunk, Msg, Tool};
use codec::{AnthropicDecoder, OllamaDecoder, OpenAiDecoder, Sse};
use price::Price;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    OpenAi,
    Anthropic,
    OllamaNative,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Ollama { host: String, num_ctx: u32 },
    LlamaCpp { host: String },
    OpenRouter,
    Cloudflare,
    Anthropic,
    /// An OpenAI-compatible server from `~/.config/telar/providers.toml`.
    Custom(custom::Custom),
    /// Scripted turns for tests and replay; builds an Anthropic-shaped body, needs no key.
    Script,
    /// Another agent runs the session over ACP (`acp/<agent>`); see `acp.rs`.
    Acp { command: Vec<String> },
}

/// A resolved model: which profile, which model id, how many output tokens.
pub struct Provider {
    pub spec: String,
    pub model: String,
    pub kind: Kind,
    pub max_tokens: u32,
    /// The model's context window in tokens (`TELAR_CONTEXT` overrides); compaction aims under it.
    pub context: u64,
    /// Also list tool schemas in the system prompt, for chat templates that show
    /// native tools only next to the last user message (llama3.1 on Ollama), so the
    /// model sees them on every turn and the prefix stays cacheable (PLAN §4.1).
    pub tools_in_system: bool,
    /// Takes a reasoning effort level (`set_effort`).
    pub reasoning: bool,
    /// Whether it takes pictures; None when the provider doesn't say, and then Telar tries.
    pub images: Option<bool>,
    /// It turned a request down over its pictures. The conversation keeps them, so without
    /// this every later request would fail as well.
    refused_images: AtomicBool,
    /// What tokens cost, where the provider doesn't say it itself; None when unknown.
    pub price: Option<Price>,
    /// The replies that thought and then called tools, by a hash of the conversation each
    /// followed: the ids of its calls, and Claude's whole reply or OpenRouter's
    /// `reasoning_details` (`put_back_thinking`). For DeepSeek every reply, by `reply_key`:
    /// its `reasoning_content` (`put_back_deepseek`).
    thoughts: Mutex<HashMap<u64, (Vec<String>, Vec<Value>)>>,
    /// Test double: each `stream` call pops one scripted turn instead of calling the network.
    pub(crate) script: Option<Mutex<VecDeque<Vec<Chunk>>>>,
    client: reqwest::Client,
}

/// A built request. `headers` may hold secrets: never print them.
pub struct Req {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    pub codec: Codec,
}

fn env(name: &str) -> Result<String> {
    let provider = crate::creds::PROVIDERS.iter().find(|(_, need, _)| need.contains(&name)).map_or("", |p| p.0);
    crate::creds::get(name).ok_or_else(|| anyhow!("{name} is not set: run `telar connect {provider}`, or export it in your shell"))
}

/// The Messages API version Telar is written for.
pub(crate) const ANTHROPIC_VERSION: &str = "2026-10-21";

/// Gives up on a connection that stays open but sends nothing for `silence`.
fn client(silence: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).read_timeout(silence).build()?)
}

fn bearer(k: &str) -> String {
    format!("Bearer {k}")
}

impl Provider {
    /// `ollama/<model>`, `llamacpp/<model>`, `openrouter/<vendor>/<model>`,
    /// `cloudflare/<model>`, `anthropic/<model>`, or `<name>/<model>` from providers.toml.
    pub async fn resolve(spec: &str) -> Result<Self> {
        let (profile, model) = spec.split_once('/').ok_or_else(|| anyhow!("model must look like provider/model, got {spec:?}"))?;
        // Hosted providers send keep-alive events while a model thinks, so long silence means a
        // dead stream (a laptop waking from sleep, say). Local servers are silent while they
        // read a long prompt or load a model, which can take many minutes on a CPU.
        let known = matches!(profile, "ollama" | "llamacpp" | "openrouter" | "cloudflare" | "anthropic" | "acp" | "script");
        let custom = if known { None } else { custom::find(profile)? };
        let local = matches!(profile, "ollama" | "llamacpp") || custom.as_ref().is_some_and(|c| c.local);
        let silence = if local { 3600 } else { 300 };
        let client = client(Duration::from_secs(silence))?;
        let (mut tools_in_system, mut reasoning, mut images) = (false, false, None);
        let mut price = local.then_some(Price::FREE);
        let kind = match profile {
            "ollama" => {
                let host = ollama_host();
                let (num_ctx, last_only);
                (num_ctx, last_only, images) = ollama_info(&client, &host, model).await;
                tools_in_system = last_only;
                Kind::Ollama { host, num_ctx }
            }
            "llamacpp" => Kind::LlamaCpp { host: llama_host() },
            "openrouter" => Kind::OpenRouter,
            "cloudflare" => Kind::Cloudflare,
            "anthropic" => Kind::Anthropic,
            "acp" => Kind::Acp { command: crate::acp::command(model)? },
            // A JSON file of scripted turns: CLI-level replay tests and eval-runner tests.
            "script" => {
                let turns: Vec<Vec<Chunk>> = serde_json::from_str(&std::fs::read_to_string(model).with_context(|| format!("reading script {model}"))?)?;
                return Ok(Self { script: Some(Mutex::new(turns.into())), ..Self::scripted(vec![]) });
            }
            p => match custom {
                Some(c) => Kind::Custom(c),
                None => bail!("unknown provider {p:?} (known: ollama, llamacpp, openrouter, cloudflare, anthropic, acp, and your own in {})", custom::file().display()),
            },
        };
        if let Ok(v) = std::env::var("TELAR_TOOLS_IN_SYSTEM") {
            tools_in_system = v == "1";
        }
        let context = match &kind {
            Kind::Ollama { num_ctx, .. } => *num_ctx as u64,
            Kind::LlamaCpp { host } => {
                let props = get_json(&client, &format!("{host}/props"), &[]).await.unwrap_or_default();
                images = props["modalities"]["vision"].as_bool();
                props["default_generation_settings"]["n_ctx"].as_u64().or(props["n_ctx"].as_u64()).unwrap_or(8192)
            }
            // The smallest window among the model's providers, since routing may pick any.
            Kind::OpenRouter => {
                let eps = get_json(&client, &format!("https://openrouter.ai/api/v1/models/{model}/endpoints"), &[]).await;
                images = eps.as_ref().and_then(|v| takes_images(&v["data"]));
                let eps = eps.as_ref().and_then(|v| v["data"]["endpoints"].as_array()).cloned().unwrap_or_default();
                // Only when every endpoint takes it: with `require_parameters` the rest would drop out of routing.
                reasoning = !eps.is_empty() && eps.iter().all(|e| e["supported_parameters"].as_array().is_some_and(|p| p.iter().any(|x| x == "reasoning")));
                price = Price::openrouter(&eps);
                eps.iter().filter_map(|e| e["context_length"].as_u64()).min().unwrap_or(128_000)
            }
            Kind::Anthropic => {
                reasoning = anthropic_effort(model);
                price = Price::anthropic(model);
                images = Some(true);
                200_000
            }
            Kind::Cloudflare => {
                let rec = cloudflare_models(&client, model.rsplit('/').next().unwrap_or(model)).await.into_iter().find(|r| r["name"] == model).unwrap_or_default();
                price = Price::cloudflare(&rec);
                price::cloudflare_property(&rec, "context_window").and_then(number).unwrap_or(128_000)
            }
            Kind::Custom(c) => match c.context {
                Some(n) => n,
                None => {
                    let rec = custom_models(&client, c).await.into_iter().find(|m| m["id"] == model).unwrap_or_default();
                    images = takes_images(&rec);
                    model_window(&rec).unwrap_or(if c.local { 32_768 } else { 128_000 })
                }
            },
            Kind::Script | Kind::Acp { .. } => 128_000,
        };
        let context = std::env::var("TELAR_CONTEXT").ok().and_then(|s| s.parse().ok()).unwrap_or(context);
        // Thinking counts toward Claude's limit, and a cut-off tool call is lost work.
        let max_tokens = if kind == Kind::Anthropic { 32_000 } else { 8192 };
        Ok(Self { spec: spec.into(), model: model.into(), kind, max_tokens, context, tools_in_system, reasoning, images, refused_images: Default::default(), price, thoughts: Default::default(), script: None, client })
    }

    /// A provider that replays scripted turns. Used by tests and replay.
    pub fn scripted(turns: Vec<Vec<Chunk>>) -> Self {
        Self {
            spec: "script/test".into(),
            model: "test".into(),
            kind: Kind::Script,
            max_tokens: 1024,
            context: std::env::var("TELAR_CONTEXT").ok().and_then(|s| s.parse().ok()).unwrap_or(200_000),
            tools_in_system: false,
            reasoning: true,
            images: None,
            refused_images: Default::default(),
            price: None,
            thoughts: Default::default(),
            script: Some(Mutex::new(turns.into())),
            client: reqwest::Client::new(),
        }
    }

    /// Why it can't be sent pictures, when that is known.
    pub fn blind(&self) -> Option<String> {
        (self.images == Some(false) || self.refused_images.load(Ordering::Relaxed)).then(|| format!("{} can't see images. Pick a model that can, or send the message without them.", self.spec))
    }

    /// Fails when a key is missing, before anything is sent.
    pub fn ready(&self) -> Result<()> {
        if matches!(self.kind, Kind::Acp { .. }) {
            return Ok(());
        }
        self.request("", "", &[], &[]).map(drop)
    }

    /// Why no answer came at all, and what to do about it. A server on this computer that
    /// refuses the connection isn't running: that is said at once, not after more tries
    /// (`agent::transient`).
    fn unreachable(&self, url: &str, e: reqwest::Error) -> anyhow::Error {
        let what = match &self.kind {
            Kind::Ollama { .. } => "Is Ollama running? Start it with `ollama serve`; OLLAMA_HOST says where it is.",
            Kind::LlamaCpp { .. } => "Is llama-server running? LLAMA_HOST says where it is.",
            Kind::Custom(c) if c.local => "Is the server running? Its address is in providers.toml.",
            _ => return anyhow!("request to {} failed: {}. Check your connection.", host_of(url), reason(e)),
        };
        let begins = if e.is_connect() { "can't reach" } else { "request to" };
        anyhow!("{begins} {}: {}. {what}", host_of(url), reason(e))
    }

    /// The request for one turn. Layout is fixed: tools, system, append-only messages.
    pub fn request(&self, session: &str, system: &str, tools: &[Tool], msgs: &[Msg]) -> Result<Req> {
        let (m, mt) = (self.model.as_str(), self.max_tokens);
        let mut msgs = crate::image::sendable(msgs, self.blind().is_some());
        // Logs from older versions can hold empty replies, which the APIs reject.
        let empty = |m: &Msg| matches!(m, Msg::Assistant { text, calls } if calls.is_empty() && text.trim().is_empty());
        if msgs.iter().any(empty) {
            msgs.to_mut().retain(|m| !empty(m));
        }
        let msgs = &*msgs;
        let with_tools;
        let system = if self.tools_in_system && !tools.is_empty() {
            with_tools = system_with_tools(system, tools);
            with_tools.as_str()
        } else {
            system
        };
        let mut req = match &self.kind {
            Kind::Ollama { host, num_ctx } => Req {
                url: format!("{host}/api/chat"),
                headers: vec![],
                body: codec::ollama_body(m, system, tools, msgs, mt, *num_ctx),
                codec: Codec::OllamaNative,
            },
            Kind::LlamaCpp { host } => {
                let mut body = codec::openai_body(m, system, tools, msgs, mt);
                body["cache_prompt"] = true.into();
                body["id_slot"] = slot_for(session).into();
                Req { url: format!("{host}/v1/chat/completions"), headers: vec![], body, codec: Codec::OpenAi }
            }
            Kind::OpenRouter => {
                let mut body = codec::openai_body(m, system, tools, msgs, mt);
                // Sticky routing keeps the provider-side prompt cache warm. It is ignored
                // when `provider.order` is set, so Telar never sets an order (spike 0b).
                body["session_id"] = session.into();
                body["provider"] = json!({"data_collection": "deny", "require_parameters": true});
                Req {
                    url: "https://openrouter.ai/api/v1/chat/completions".into(),
                    headers: vec![("Authorization".into(), bearer(&env("OPENROUTER_API_KEY")?)), ("X-Title".into(), "Telar".into())],
                    body,
                    codec: Codec::OpenAi,
                }
            }
            Kind::Cloudflare => {
                let account = env("CF_ACCOUNT_ID")?;
                let mut headers = vec![
                    ("Authorization".into(), bearer(&env("CF_API_TOKEN")?)),
                    ("cf-aig-metadata".into(), json!({"session": session}).to_string()),
                ];
                if let Some(g) = crate::creds::get("CF_GATEWAY_ID") {
                    headers.push(("cf-aig-gateway-id".into(), g));
                }
                Req {
                    url: format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1/chat/completions"),
                    headers,
                    body: codec::openai_body(m, system, tools, msgs, mt),
                    codec: Codec::OpenAi,
                }
            }
            Kind::Custom(c) => Req { url: format!("{}/chat/completions", c.base), headers: c.headers()?, body: codec::openai_body(m, system, tools, msgs, mt), codec: Codec::OpenAi },
            Kind::Acp { .. } => bail!("an ACP agent has no provider requests"),
            Kind::Script => Req { url: "script://test".into(), headers: vec![], body: codec::anthropic_body(m, system, tools, msgs, mt), codec: Codec::Anthropic },
            Kind::Anthropic => Req {
                url: "https://api.anthropic.com/v1/messages".into(),
                headers: vec![("x-api-key".into(), env("ANTHROPIC_API_KEY")?), ("anthropic-version".into(), ANTHROPIC_VERSION.into())],
                body: codec::anthropic_body(m, system, tools, msgs, mt),
                codec: Codec::Anthropic,
            },
        };
        if req.codec == Codec::Anthropic || self.kind == Kind::OpenRouter {
            self.put_back_thinking(&mut req.body);
        }
        if self.deepseek() && !tools.is_empty() {
            self.put_back_deepseek(&mut req.body);
        }
        // Without this, 4.6 to 4.8 don't think at all, and later models think in silence. Not
        // for the short tool-less calls (summaries, judges), which nobody watches.
        if self.kind == Kind::Anthropic && !tools.is_empty() && anthropic_adaptive(m) {
            req.body["thinking"] = json!({"type": "adaptive", "display": "summarized"});
        }
        if tools.is_empty() {
            // OpenAI-style APIs reject `"tools": []` (the goal reviewer sends no tools).
            req.body.as_object_mut().map(|o| o.remove("tools"));
        }
        Ok(req)
    }

    /// Puts the model's own replies back with their reasoning, so that it goes on from it after
    /// a tool call. Claude's API takes a thinking block only behind the exact conversation that
    /// produced it, and rejects the request otherwise; it does accept replies without any.
    /// OpenRouter passes the same blocks on, and other vendors' signed or encrypted ones. So a
    /// reply gets its reasoning back only while everything before it is as it was: after
    /// elided results, a summary or a tool change it is sent without. Other servers with
    /// OpenAI's format never get any, except DeepSeek: many reject fields they don't know.
    // ponytail: kept in memory for this provider, so a resumed session or a switched model
    // starts without the old reasoning. The event log would need it exempt from `redact`,
    // which breaks a signature; do that if a resumed session turns out to need it.
    fn put_back_thinking(&self, body: &mut Value) {
        let kept = self.thoughts.lock().unwrap();
        if kept.is_empty() {
            return;
        }
        let openrouter = self.kind == Kind::OpenRouter;
        let mut h = conversation_start(body);
        for m in body["messages"].as_array_mut().into_iter().flatten() {
            let kept = kept.get(&h.finish());
            if openrouter {
                let ids: Vec<&str> = m["tool_calls"].as_array().into_iter().flatten().filter_map(|c| c["id"].as_str()).collect();
                // `Agent::own_id` adds a number to an id that an earlier call had.
                let same = |(id, was): (&&str, &String)| id.strip_prefix(was.as_str()).is_some_and(|n| n.is_empty() || n.starts_with('_'));
                if let Some((was, details)) = kept.filter(|(was, _)| was.len() == ids.len() && ids.iter().zip(was).all(same)) {
                    let mut details = details.clone();
                    // Gemini's signatures name the call they belong to.
                    for d in &mut details {
                        if let Some(i) = was.iter().position(|w| d["id"] == w.as_str()) {
                            d["id"] = ids[i].into();
                        }
                    }
                    m["reasoning_details"] = details.into();
                }
            } else if let Some((_, blocks)) = kept.filter(|(was, _)| *was == call_ids(&m["content"])) {
                m["content"] = blocks.clone().into();
            }
            hash_message(&mut h, m);
        }
    }

    /// DeepSeek's own API, which says what it wants back. Other servers that run its models have
    /// rules of their own, and most say nothing.
    fn deepseek(&self) -> bool {
        matches!(&self.kind, Kind::Custom(c) if host_of(&c.base) == "api.deepseek.com")
    }

    /// In a request with tools DeepSeek wants the `reasoning_content` of every earlier reply,
    /// also of those without a call, and answers 400 when it is missing
    /// (api-docs.deepseek.com/guides/thinking_mode). Without tools it ignores it.
    // ponytail: where one isn't known any more (a resumed session, another model's reply, one
    // that was stopped) the model goes on without thinking, which its API can be asked for.
    // Keep the reasoning in the event log if that turns out to matter.
    fn put_back_deepseek(&self, body: &mut Value) {
        let kept = self.thoughts.lock().unwrap();
        let mut all = true;
        for m in body["messages"].as_array_mut().into_iter().flatten().filter(|m| m["role"] == "assistant") {
            let ids: Vec<&str> = m["tool_calls"].as_array().into_iter().flatten().filter_map(|c| c["id"].as_str()).collect();
            match kept.get(&reply_key(&ids, m["content"].as_str().unwrap_or_default())) {
                Some((_, r)) if r.is_empty() => {} // it had none
                Some((_, r)) => m["reasoning_content"] = r[0].clone(),
                None => all = false,
            }
        }
        if !all {
            body["thinking"] = json!({"type": "disabled"});
        }
    }

    /// Sets the reasoning effort (low, medium, high) where the model takes one. The main
    /// conversation keeps one level for the whole session: changing it between requests
    /// can invalidate the prompt cache (Anthropic's docs say so for `output_config`).
    // ponytail: Anthropic and OpenRouter only; Ollama's `think` and llama.cpp's
    // `reasoning_effort` when a local reasoning model needs it.
    pub fn set_effort(&self, body: &mut Value, effort: &str) {
        match (&self.kind, self.reasoning) {
            (Kind::Anthropic | Kind::Script, true) => body["output_config"] = json!({"effort": effort}),
            (Kind::OpenRouter, true) => body["reasoning"] = json!({"effort": effort}),
            _ => {}
        }
    }

    /// One tool-less request, collected: (text, usage as input, cached, output, cost).
    /// For summaries, judges and graders.
    pub async fn complete(&self, session: &str, system: &str, user: String, effort: Option<&str>) -> Result<(String, Option<(u64, u64, u64, Option<f64>)>)> {
        let mut req = self.request(session, system, &[], &[Msg::User(user, vec![])])?;
        if let Some(e) = effort {
            self.set_effort(&mut req.body, e);
        }
        let (mut text, mut usage) = (String::new(), None);
        self.stream(&req, |c| match c {
            Chunk::TextDelta(t) => text.push_str(&t),
            Chunk::Usage { input, cached, output, cost } => usage = Some((input, cached, output, cost)),
            _ => {}
        })
        .await?;
        Ok((text.trim().to_string(), usage))
    }

    /// Dollars for a side call, as the provider said or by its prices; 0 when neither is known.
    pub fn paid(&self, used: Option<(u64, u64, u64, Option<f64>)>) -> f64 {
        used.and_then(|(input, cached, output, cost)| cost.or(self.price.map(|p| p.cost(input, cached, 0, output)))).unwrap_or(0.0)
    }

    /// Streams one turn; `on` gets every chunk. Retries 429 (5 times) and 5xx (twice) before the first byte.
    pub async fn stream(&self, req: &Req, mut on: impl FnMut(Chunk)) -> Result<()> {
        if let Some(script) = &self.script {
            let turn = script.lock().unwrap().pop_front().ok_or_else(|| anyhow!("script exhausted"))?;
            turn.into_iter().for_each(on);
            return Ok(());
        }
        let mut attempt = 0;
        let mut sent = std::borrow::Cow::Borrowed(&req.body);
        let resp = loop {
            let mut rb = self.client.post(&req.url).header("content-type", "application/json");
            for (k, v) in &req.headers {
                rb = rb.header(k, v);
            }
            let resp = rb.body(sent.to_string()).send().await.map_err(|e| self.unreachable(&req.url, e))?;
            let s = resp.status();
            if s.is_success() {
                break resp;
            }
            // Free and shared-pool models throttle often: 429 gets more patience than 5xx,
            // and Retry-After when the server sends one.
            let limit = if s.as_u16() == 429 { 5 } else { 2 };
            let after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
            let text = resp.text().await.unwrap_or_default();
            if s.as_u16() == 429 && let Some(secs) = used_up(after, &text) {
                bail!("{USED_UP} at {}: it resets in {}. Until then, pick another model.", host_of(&req.url), in_words(secs));
            }
            if (s.as_u16() == 429 || s.is_server_error()) && attempt < limit {
                attempt += 1;
                let wait = after.map(|a| Duration::from_secs(a.min(60))).unwrap_or(Duration::from_millis((1000 * 2u64.pow(attempt)).min(30_000)));
                on(Chunk::Retry { error: refused(s, &req.url, &text), wait: wait.as_secs() });
                tokio::time::sleep(wait).await;
                continue;
            }
            // The conversation keeps the reasoning, so without this every later request would
            // fail as well (another upstream may not know the first one's signatures).
            if s.as_u16() == 400 && ["reasoning", "thinking", "signature", "encrypted"].iter().any(|w| text.to_lowercase().contains(w)) && let Some(plain) = without_reasoning(&sent) {
                self.thoughts.lock().unwrap().clear();
                sent = std::borrow::Cow::Owned(plain);
                continue;
            }
            if self.images.is_none() && s.is_client_error() && text.to_lowercase().contains("image") && codec::without_images(&req.body) != req.body {
                self.refused_images.store(true, Ordering::Relaxed);
            }
            let next = match (s.as_u16(), &self.kind) {
                (401, Kind::OpenRouter | Kind::Cloudflare | Kind::Anthropic | Kind::Custom(_)) => format!("\nIt didn't accept the key. Set another with `telar connect {}`.", self.spec.split('/').next().unwrap_or_default()),
                (404, Kind::Ollama { .. }) => format!("\nGet it with `ollama pull {}`, or see which models are there with `telar doctor`.", self.model),
                _ => String::new(),
            };
            bail!("{}{next}", refused(s, &req.url, &text));
        };

        let (mut sse, mut oa, mut an, mut ol) = (Sse::default(), OpenAiDecoder::default(), AnthropicDecoder::default(), OllamaDecoder::default());
        (oa.price, an.price, ol.price) = (self.price, self.price, self.price);
        let (deepseek, mut said, mut why, mut ids) = (self.deepseek(), String::new(), String::new(), vec![]);
        let mut on = |c: Chunk| {
            match &c {
                Chunk::TextDelta(t) if deepseek => said.push_str(t),
                Chunk::ReasoningDelta(t) if deepseek => why.push_str(t),
                Chunk::ToolCall { id, .. } if deepseek => ids.push(id.clone()),
                _ => {}
            }
            on(c)
        };
        let mut feed = |l: &str| -> Result<()> {
            let chunks = match req.codec {
                Codec::OllamaNative => ol.line(l),
                Codec::OpenAi => sse.line(l).map(|(_, d)| oa.data(&d)).unwrap_or(Ok(vec![])),
                Codec::Anthropic => sse.line(l).map(|(_, d)| an.data(&d)).unwrap_or(Ok(vec![])),
            }
            .map_err(|e| anyhow!(e))?;
            chunks.into_iter().for_each(&mut on);
            Ok(())
        };
        let mut body = resp.bytes_stream();
        let mut buf: Vec<u8> = vec![];
        while let Some(bytes) = body.next().await {
            buf.extend_from_slice(&bytes.context("stream interrupted")?);
            while let Some(i) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = buf.drain(..=i).collect();
                feed(String::from_utf8_lossy(&line[..line.len() - 1]).as_ref())?;
            }
        }
        // A final event may arrive without its trailing blank line.
        feed(String::from_utf8_lossy(&buf).as_ref())?;
        feed("")?;
        drop(feed);
        let tail = match req.codec {
            Codec::OpenAi => oa.finish(),
            Codec::Anthropic => an.finish(),
            Codec::OllamaNative if !ol.is_done() => Err("stream interrupted: it ended before done:true".into()),
            Codec::OllamaNative => Ok(vec![]),
        }
        .map_err(|e| anyhow!(e))?;
        tail.into_iter().for_each(on);
        let thought = match req.codec {
            Codec::Anthropic => an.thought().map(|blocks| (call_ids_of(&blocks), blocks)),
            _ if self.kind == Kind::OpenRouter => oa.thought(),
            _ => None,
        };
        if deepseek {
            let key = reply_key(&ids.iter().map(String::as_str).collect::<Vec<_>>(), &said);
            self.thoughts.lock().unwrap().insert(key, (ids, (!why.is_empty()).then(|| why.into()).into_iter().collect()));
        }
        if let Some(thought) = thought {
            let mut h = conversation_start(&sent);
            sent["messages"].as_array().into_iter().flatten().for_each(|m| hash_message(&mut h, m));
            self.thoughts.lock().unwrap().insert(h.finish(), thought);
        }
        Ok(())
    }
}

/// What a reply is known by: its calls, or its text when it made none.
fn reply_key(ids: &[&str], text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (ids, if ids.is_empty() { text.trim() } else { "" }).hash(&mut h);
    h.finish()
}

/// `body` without OpenRouter's `reasoning_details`; None when it has none.
fn without_reasoning(body: &Value) -> Option<Value> {
    let mut body = body.clone();
    let mut any = false;
    for m in body["messages"].as_array_mut().into_iter().flatten() {
        any |= m.as_object_mut().is_some_and(|m| m.remove("reasoning_details").is_some());
    }
    any.then_some(body)
}

/// Prefills a local model's prompt cache with the session's system prompt and tools
/// while the user is still typing: one request for a single token. CPU prefill of
/// the prefix took 20-35 s in spike 0b. Paid APIs are skipped: a warm-up there costs
/// a cache write whether or not the session starts.
pub async fn warm(p: &Provider, system: &str, tools: &[Tool]) -> Result<()> {
    if !matches!(p.kind, Kind::Ollama { .. } | Kind::LlamaCpp { .. }) {
        return Ok(());
    }
    let mut req = p.request("warm", system, tools, &[Msg::User("Hi".into(), vec![])])?;
    match req.codec {
        Codec::OllamaNative => req.body["options"]["num_predict"] = 1.into(),
        _ => req.body["max_tokens"] = 1.into(),
    }
    p.stream(&req, |_| {}).await
}

/// Claude models that take `output_config.effort`: Opus 4.5 and later, Sonnet 4.6 and
/// later, Haiku 5.5 and later, and the Fable and Mythos families (Anthropic's effort docs).
fn anthropic_effort(model: &str) -> bool {
    let parts: Vec<&str> = model.trim_start_matches("claude-").split('-').collect();
    let n = |i: usize| parts.get(i).and_then(|p| p.parse::<u32>().ok()).filter(|v| *v < 100).unwrap_or(0);
    let v = (n(1), n(2));
    match parts.first().copied().unwrap_or("") {
        "fable" | "mythos" => true,
        "opus" => v >= (4, 5),
        "sonnet" => v >= (4, 6),
        "haiku" => v >= (5, 5),
        _ => false,
    }
}

/// Claude models that take `thinking: {"type": "adaptive"}`: those with an effort level,
/// except Opus 4.5, which rejects it (Anthropic's adaptive thinking docs).
fn anthropic_adaptive(model: &str) -> bool {
    anthropic_effort(model) && !model.starts_with("claude-opus-4-5")
}

/// The ids of the tool calls in an Anthropic message's content.
fn call_ids(content: &Value) -> Vec<String> {
    content.as_array().map(|b| call_ids_of(b)).unwrap_or_default()
}

fn call_ids_of(blocks: &[Value]) -> Vec<String> {
    blocks.iter().filter(|b| b["type"] == "tool_use").filter_map(|b| b["id"].as_str().map(String::from)).collect()
}

/// A hash of what a conversation starts with; `hash_message` adds each message to it.
/// Cache marks move from turn to turn and don't count as a change.
fn conversation_start(body: &Value) -> DefaultHasher {
    let mut h = DefaultHasher::new();
    body["tools"].to_string().hash(&mut h);
    body["system"].to_string().hash(&mut h);
    h
}

fn hash_message(h: &mut DefaultHasher, m: &Value) {
    for (k, v) in m.as_object().into_iter().flatten() {
        k.hash(h);
        for b in v.as_array().map_or(std::slice::from_ref(v), |a| a) {
            let mut b = b.clone();
            b.as_object_mut().map(|o| o.remove("cache_control"));
            b.to_string().hash(h);
        }
    }
}

/// The cause at the bottom of a request error ("Connection refused"), without the address:
/// it can hold a key.
pub(crate) fn reason(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut last: &dyn std::error::Error = &e;
    while let Some(s) = last.source() {
        last = s;
    }
    last.to_string()
}

/// Where Ollama listens: OLLAMA_HOST, or its default.
pub fn ollama_host() -> String {
    server_url(&std::env::var("OLLAMA_HOST").unwrap_or_default(), 11434)
}

/// Where llama-server listens: LLAMA_HOST, or its default.
pub fn llama_host() -> String {
    server_url(&std::env::var("LLAMA_HOST").unwrap_or_default(), 8080)
}

/// A server's address from what the user set, as Ollama reads it: `host`, `host:port` or a URL.
fn server_url(set: &str, port: u16) -> String {
    match set.trim().trim_end_matches('/') {
        "" => format!("http://127.0.0.1:{port}"),
        h if h.contains("://") => h.into(),
        h if h.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) => format!("http://{h}"),
        h => format!("http://{h}:{port}"),
    }
}

fn refused(status: reqwest::StatusCode, url: &str, body: &str) -> String {
    format!("HTTP {status} from {}: {}", host_of(url), body.trim().chars().take(400).collect::<String>())
}

fn host_of(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or(url)
}

/// llama.cpp slots are small integers; pin each session to one so its KV cache survives.
fn slot_for(session: &str) -> i64 {
    let n = std::env::var("LLAMA_SLOTS").ok().and_then(|s| s.parse().ok()).unwrap_or(1i64);
    (session.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)) % n as u64) as i64
}

pub fn system_with_tools(system: &str, tools: &[Tool]) -> String {
    let mut s = format!("{system}\n\n# Tools\nCall tools with the tool-call format. Argument names must match these schemas exactly.\n");
    for t in tools {
        s.push_str(&json!({"name": t.name, "description": t.description, "parameters": t.schema}).to_string());
        s.push('\n');
    }
    s
}

/// A catalog or info request: short timeout, None on any failure.
pub(crate) async fn get_json(client: &reqwest::Client, url: &str, headers: &[(String, String)]) -> Option<Value> {
    let mut rb = client.get(url).timeout(Duration::from_secs(3));
    for (k, v) in headers {
        rb = rb.header(k, v);
    }
    rb.send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

/// Workers AI's text models whose name contains `search`, as Cloudflare's catalog has them.
/// Models of other companies, reached through AI Gateway, aren't in it.
pub(crate) async fn cloudflare_models(client: &reqwest::Client, search: &str) -> Vec<Value> {
    let (Some(account), Some(token)) = (crate::creds::get("CF_ACCOUNT_ID"), crate::creds::get("CF_API_TOKEN")) else { return vec![] };
    let base = format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/models/search");
    let search = (!search.is_empty()).then_some(("search", search));
    let Ok(url) = reqwest::Url::parse_with_params(&base, [("per_page", "100"), ("task", "Text Generation")].into_iter().chain(search)) else { return vec![] };
    list(get_json(client, url.as_str(), &[("Authorization".into(), bearer(&token))]).await, "result")
}

/// What an OpenAI-compatible server lists at `/models`.
pub(crate) async fn custom_models(client: &reqwest::Client, c: &custom::Custom) -> Vec<Value> {
    let Ok(headers) = c.headers() else { return vec![] };
    list(get_json(client, &format!("{}/models", c.base), &headers).await, "data")
}

/// The array at `key` of an answer, if there is one.
pub(crate) fn list(v: Option<Value>, key: &str) -> Vec<Value> {
    match v {
        Some(mut v) => match v[key].take() {
            Value::Array(a) => a,
            _ => vec![],
        },
        None => vec![],
    }
}

/// A model's window in a `/models` list: vLLM, Groq and OpenRouter-like servers each have
/// their own name for it, and most servers leave it out.
pub(crate) fn model_window(m: &Value) -> Option<u64> {
    ["max_model_len", "context_window", "context_length"].iter().find_map(|k| m[*k].as_u64())
}

/// Whether a model takes pictures, from OpenRouter's record of it or one in the same shape.
fn takes_images(m: &Value) -> Option<bool> {
    m["architecture"]["input_modalities"].as_array().map(|a| a.iter().any(|x| x == "image"))
}

/// A count that some catalogs write as a string.
pub(crate) fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

/// From Ollama's /api/show: the context length, capped at 32k so the KV cache stays
/// in RAM (one value per model for the whole session: changing it reloads the model,
/// spike 0b), whether the chat template shows tools only in the last user turn, and whether
/// the model takes pictures (older servers don't say).
async fn ollama_info(client: &reqwest::Client, host: &str, model: &str) -> (u32, bool, Option<bool>) {
    let show = client.post(format!("{host}/api/show")).json(&json!({"model": model})).send().await;
    let info: Value = match show {
        Ok(r) => r.json().await.unwrap_or_default(),
        Err(_) => Value::Null,
    };
    let ctx = info["model_info"].as_object().and_then(|m| m.iter().find(|(k, _)| k.ends_with(".context_length")).and_then(|(_, v)| v.as_u64()));
    let ctx = std::env::var("TELAR_NUM_CTX").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| ctx.map(|c| c.min(32_768) as u32).unwrap_or(8192));
    let images = info["capabilities"].as_array().map(|c| c.iter().any(|x| x == "vision"));
    (ctx, info["template"].as_str().is_some_and(tools_last_turn_only), images)
}

/// `{{- if and $.Tools $last }}` in a user-role branch: tools vanish after the first tool result.
fn tools_last_turn_only(template: &str) -> bool {
    template.contains("$.Tools $last") || template.contains("$last $.Tools")
}

/// How the error of a limit that lasts begins. The agent doesn't try such a model again.
pub(crate) const USED_UP: &str = "The request limit is used up";

/// Seconds until a 429's limit resets, if that is too long to wait for, like a day's quota.
/// From `Retry-After`, or OpenRouter's reset time (Unix milliseconds) in the error's body.
fn used_up(after: Option<u64>, body: &str) -> Option<u64> {
    let reset = || {
        let v: serde_json::Value = serde_json::from_str(body).ok()?;
        let at = &v["error"]["metadata"]["headers"]["X-RateLimit-Reset"];
        let at = at.as_u64().or_else(|| at.as_str()?.parse().ok())? / 1000;
        at.checked_sub(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs())
    };
    after.or_else(reset).filter(|s| *s > 300)
}

fn in_words(secs: u64) -> String {
    match (secs / 3600, secs % 3600 / 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_that_lasts_is_told_from_a_short_one() {
        let at = |secs: u64| (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + secs) * 1000;
        let body = |secs| format!(r#"{{"error":{{"code":429,"metadata":{{"headers":{{"X-RateLimit-Reset":"{}"}}}}}}}}"#, at(secs));
        assert!(used_up(None, &body(28_000)).is_some_and(|s| s.abs_diff(28_000) < 5));
        assert_eq!((used_up(None, &body(30)), used_up(None, "busy"), used_up(Some(20), &body(28_000))), (None, None, None));
        assert_eq!(used_up(Some(7200), "").map(in_words).unwrap(), "2 h 0 min");
        assert!(!crate::agent::transient(USED_UP));
    }

    #[test]
    fn a_local_servers_address_needs_no_scheme_or_port() {
        for (set, want) in [("", "http://127.0.0.1:11434"), ("0.0.0.0", "http://0.0.0.0:11434"), ("pi.local:8000", "http://pi.local:8000"), ("https://x.example/", "https://x.example")] {
            assert_eq!(server_url(set, 11434), want);
        }
    }

    /// A local server that is down is told at once; the cause and what to do are in it.
    #[tokio::test]
    async fn an_unreachable_server_says_why_and_what_to_do() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // free again
        let mut p = Provider { kind: Kind::Ollama { host: format!("http://127.0.0.1:{port}"), num_ctx: 8192 }, script: None, ..Provider::scripted(vec![]) };
        let e = p.stream(&p.request("s", "", &[], &[]).unwrap(), |_| {}).await.unwrap_err().to_string();
        assert!(e.starts_with("can't reach 127.0.0.1:") && e.contains("refused") && e.contains("ollama serve") && !crate::agent::transient(&e), "{e}");
        p.kind = Kind::Ollama { host: serve(vec![vec![b"{}".to_vec()]]).await.0.trim_end_matches('/').into(), num_ctx: 8192 };
        assert!(p.ready().is_ok());
    }

    #[test]
    fn knows_which_claude_models_take_effort() {
        for m in ["claude-opus-4-5-20251101", "claude-sonnet-4-6", "claude-haiku-5-5", "claude-fable-5-2", "claude-opus-5"] {
            assert!(super::anthropic_effort(m), "{m}");
        }
        for m in ["claude-sonnet-4-5", "claude-haiku-4-5-20251001", "claude-opus-4-1", "claude-3-7-sonnet-latest"] {
            assert!(!super::anthropic_effort(m), "{m}");
        }
    }

    #[tokio::test]
    async fn knows_which_models_take_pictures() {
        let of = |m: Value| takes_images(&json!({"architecture": {"input_modalities": m}}));
        assert_eq!((of(json!(["text", "image"])), of(json!(["text"])), takes_images(&json!({"id": "x"}))), (Some(true), Some(false), None));
        for (caps, want) in [(json!({"capabilities": ["completion", "vision"]}), Some(true)), (json!({"capabilities": ["completion"]}), Some(false)), (json!({}), None)] {
            let (url, _) = serve(vec![vec![caps.to_string().into_bytes()]]).await;
            assert_eq!(ollama_info(&client(Duration::from_secs(5)).unwrap(), url.trim_end_matches('/'), "m").await.2, want);
        }
    }

    /// Nobody said whether the model takes pictures, and it doesn't: the session can go on.
    #[tokio::test]
    async fn a_refused_picture_is_left_out_from_then_on() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        tokio::spawn(async move {
            for _ in 0..2 {
                let (mut s, _) = l.accept().await.unwrap();
                let _ = s.read(&mut [0; 65536]).await;
                let body = "No endpoints found that support image input";
                s.write_all(format!("HTTP/1.1 404 Not Found\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        let d = tempfile::tempdir().unwrap();
        let p = live();
        for (images, refused) in [(vec![], false), (vec![crate::image::Image::save(d.path(), &crate::image::sample(9)).unwrap()], true)] {
            let msgs = [Msg::User("look".into(), images)];
            let mut req = p.request("s", "sys", &[], &msgs).unwrap();
            req.url = url.clone();
            assert!(p.stream(&req, |_| {}).await.unwrap_err().to_string().contains("404"));
            assert_eq!(p.blind().is_some(), refused);
            let next = p.request("s", "sys", &[], &msgs).unwrap().body.to_string();
            assert_eq!(next.contains("1 image left out"), refused, "{next}");
        }
    }

    #[test]
    fn detects_last_turn_only_tool_templates() {
        assert!(super::tools_last_turn_only(r#"{{- if eq .Role "user" }}{{- if and $.Tools $last }}Given the following functions"#));
        assert!(!super::tools_last_turn_only(r#"{{- if .Tools }}<tools>{{ range .Tools }}{{ . }}{{ end }}</tools>{{ end }}"#));
    }

    /// Both before the response starts and in the middle of it.
    #[tokio::test]
    async fn a_silent_connection_fails_as_a_transient_error() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for head in ["", "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n: processing\n\n"] {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", l.local_addr().unwrap());
            tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let _ = s.read(&mut [0; 4096]).await;
                s.write_all(head.as_bytes()).await.unwrap();
                std::future::pending::<()>().await;
            });
            let mut p = super::Provider::scripted(vec![]);
            (p.script, p.client) = (None, super::client(std::time::Duration::from_millis(200)).unwrap());
            let req = super::Req { url, headers: vec![], body: serde_json::json!({}), codec: super::Codec::OpenAi };
            let r = tokio::time::timeout(std::time::Duration::from_secs(10), p.stream(&req, |_| {})).await.expect("the call hung");
            let e = format!("{:#}", r.unwrap_err());
            assert!(crate::agent::transient(&e), "{e}");
        }
    }

    /// Serves each response to one connection, in order, and returns its address and the
    /// request bodies it got.
    async fn serve(responses: Vec<Vec<Vec<u8>>>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        let got = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let bodies = got.clone();
        tokio::spawn(async move {
            for parts in responses {
                let (mut s, _) = l.accept().await.unwrap();
                let (mut raw, mut buf) = (vec![], [0; 4096]);
                let body = loop {
                    let n = s.read(&mut buf).await.unwrap();
                    assert!(n > 0, "the request ended early");
                    raw.extend_from_slice(&buf[..n]);
                    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                    if let Some(v) = at.and_then(|i| serde_json::from_slice(&raw[i..]).ok()) {
                        break v;
                    }
                };
                bodies.lock().unwrap().push(body);
                s.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-type: text/event-stream\r\n\r\n").await.unwrap();
                for p in parts {
                    s.write_all(&p).await.unwrap();
                    s.flush().await.unwrap();
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        });
        (url, got)
    }

    fn live() -> Provider {
        let mut p = Provider::scripted(vec![]);
        (p.script, p.client) = (None, client(Duration::from_secs(5)).unwrap());
        p
    }

    #[tokio::test]
    async fn characters_and_events_split_across_packets_arrive_whole() {
        let text = ": keep-alive\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"¿Qué tal? 🦀\"}}]}\n\ndata: [DONE]\n\n".as_bytes();
        // One cut inside "é", one inside the crab.
        let (a, b) = (text.windows(2).position(|w| w == "é".as_bytes()).unwrap() + 1, text.windows(4).position(|w| w == "🦀".as_bytes()).unwrap() + 2);
        let (url, _) = serve(vec![vec![text[..a].to_vec(), text[a..b].to_vec(), text[b..].to_vec()]]).await;
        let mut got = String::new();
        live().stream(&Req { url, headers: vec![], body: json!({}), codec: Codec::OpenAi }, |c| if let Chunk::TextDelta(t) = c { got.push_str(&t) }).await.unwrap();
        assert_eq!(got, "¿Qué tal? 🦀");
    }

    /// Claude's thinking goes back unchanged with the tool result, and is left out once
    /// anything before it changed, where the API would reject it.
    #[tokio::test]
    async fn thinking_goes_back_with_the_tool_result_until_the_history_changes() {
        let blocks = json!([
            {"type": "thinking", "thinking": "", "signature": "sig=="},
            {"type": "redacted_thinking", "data": "xyz"},
            {"type": "text", "text": "Looking."},
            {"type": "tool_use", "id": "toolu_1", "name": "read", "input": {"path": "a"}},
        ]);
        let mut sse = String::new();
        let mut push = |v: Value| sse.push_str(&format!("event: x\ndata: {v}\n\n"));
        for (i, b) in blocks.as_array().unwrap().iter().enumerate() {
            let (mut start, delta) = (b.clone(), match b["type"].as_str().unwrap() {
                "thinking" => json!({"type": "signature_delta", "signature": "sig=="}),
                "text" => json!({"type": "text_delta", "text": "Looking."}),
                "tool_use" => json!({"type": "input_json_delta", "partial_json": "{\"path\": \"a\"}"}),
                _ => Value::Null,
            });
            for (k, empty) in [("signature", json!("")), ("text", json!("")), ("input", json!({}))] {
                if start.get(k).is_some() {
                    start[k] = empty;
                }
            }
            push(json!({"type": "content_block_start", "index": i, "content_block": start}));
            if !delta.is_null() {
                push(json!({"type": "content_block_delta", "index": i, "delta": delta}));
            }
            push(json!({"type": "content_block_stop", "index": i}));
        }
        push(json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 5}}));
        push(json!({"type": "message_stop"}));
        let (url, sent) = serve(vec![vec![sse.into_bytes()]]).await;

        let p = live();
        let tools = [Tool { name: "read".into(), description: "d".into(), schema: json!({}) }];
        let mut msgs = vec![Msg::User("hi".into(), vec![])];
        let mut req = p.request("s", "sys", &tools, &msgs).unwrap();
        req.url = url;
        let mut calls = vec![];
        p.stream(&req, |c| if let Chunk::ToolCall { id, name, args_json } = c { calls.push(Call { id, name, args_json }) }).await.unwrap();
        assert_eq!(sent.lock().unwrap().len(), 1);
        msgs.push(Msg::Assistant { text: "Looking.".into(), calls });
        msgs.push(Msg::ToolResult { id: "toolu_1".into(), name: "read".into(), content: "x".into(), images: vec![] });

        let reply = |system: &str, tools: &[Tool], msgs: &[Msg]| p.request("s", system, tools, msgs).unwrap().body["messages"][1]["content"].clone();
        assert_eq!(reply("sys", &tools, &msgs), blocks);
        let plain = json!([blocks[2], blocks[3]]);
        assert_eq!(reply("other", &tools, &msgs), plain, "the system prompt changed");
        assert_eq!(reply("sys", &[], &msgs), plain, "the tools changed");
        msgs[0] = Msg::User("a summary instead".into(), vec![]);
        assert_eq!(reply("sys", &tools, &msgs), plain, "an earlier message changed");
    }

    /// DeepSeek gets the reasoning of every reply back while there are tools, whatever became of
    /// the messages before it; where one is missing it is asked not to think.
    #[tokio::test]
    async fn deepseek_gets_all_its_reasoning_back() {
        let at = |base: &str| {
            let c = custom::Custom { name: "ds".into(), base: base.into(), key_env: None, context: None, models: vec![], local: false };
            Provider { kind: Kind::Custom(c), ..live() }
        };
        let sse = |deltas: &[Value], end: &str| {
            let mut s: String = deltas.iter().map(|d| format!("data: {}\n\n", json!({"choices": [{"delta": d}]}))).collect();
            s.push_str(&format!("data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"{end}\"}}]}}\n\ndata: [DONE]\n\n"));
            vec![s.into_bytes()]
        };
        let call = sse(&[json!({"reasoning_content": "Let me "}), json!({"reasoning_content": "look."}), json!({"tool_calls": [{"index": 0, "id": "c0", "function": {"name": "read", "arguments": "{}"}}]})], "tool_calls");
        let text = sse(&[json!({"reasoning_content": "Easy."}), json!({"content": "It is "}), json!({"content": "a list."})], "stop");
        let tools = [Tool { name: "read".into(), description: "d".into(), schema: json!({}) }];
        let msgs = [
            Msg::User("hi".into(), vec![]),
            Msg::Assistant { text: String::new(), calls: vec![Call { id: "c0".into(), name: "read".into(), args_json: "{}".into() }] },
            Msg::ToolResult { id: "c0".into(), name: "read".into(), content: "x".into(), images: vec![] },
            Msg::Assistant { text: "It is a list.".into(), calls: vec![] },
            Msg::User("and now?".into(), vec![]),
        ];
        for (base, asks) in [("https://api.deepseek.com", true), ("https://api.deepseek.com.example.org/v1", false)] {
            let (url, _) = serve(vec![call.clone(), text.clone()]).await;
            let p = at(base);
            for n in [1, 3] {
                let mut req = p.request("s", "sys", &tools, &msgs[..n]).unwrap();
                assert!(req.body.get("thinking").is_none());
                req.url = url.clone();
                p.stream(&req, |_| {}).await.unwrap();
            }
            let mut msgs = msgs.to_vec();
            msgs[0] = Msg::User("a summary instead".into(), vec![]);
            let body = p.request("s", "sys", &tools, &msgs).unwrap().body;
            if !asks {
                assert!(!body.to_string().contains("reasoning") && body.get("thinking").is_none(), "{body}");
                continue;
            }
            assert_eq!((&body["messages"][2]["reasoning_content"], &body["messages"][4]["reasoning_content"]), (&json!("Let me look."), &json!("Easy.")));
            assert!(body.get("thinking").is_none());
            assert!(!p.request("s", "sys", &[], &msgs).unwrap().body.to_string().contains("reasoning"), "without tools it is ignored");
            msgs.push(Msg::Assistant { text: "Another model said this.".into(), calls: vec![] });
            assert_eq!(p.request("s", "sys", &tools, &msgs).unwrap().body["thinking"], json!({"type": "disabled"}));
        }
    }

    /// OpenRouter's `reasoning_details` go back as they came, joined from their pieces, and to
    /// no other server; once anything before them changed, or a provider refuses them, not at all.
    #[tokio::test]
    async fn openrouter_gets_its_reasoning_back_with_the_tool_result() {
        // Only this process sees the value; the request goes to the test's own server.
        unsafe { std::env::set_var("OPENROUTER_API_KEY", "not-a-key") };
        let openrouter = || Provider { kind: Kind::OpenRouter, spec: "openrouter/a/b".into(), ..live() };
        let reply = |id: &str| {
            let text = |t: &str| json!({"type": "reasoning.text", "text": t, "format": "anthropic-claude-v1", "index": 0});
            let deltas = [
                json!({"reasoning": "Let me ", "reasoning_details": [text("Let me ")]}),
                json!({"reasoning": "look.", "reasoning_details": [text("look.")]}),
                json!({"reasoning_details": [{"type": "reasoning.text", "signature": "sig==", "format": "anthropic-claude-v1", "index": 0}]}),
                json!({"reasoning_details": [{"type": "reasoning.encrypted", "data": "xyz", "id": id, "index": 1}]}),
                json!({"tool_calls": [{"index": 0, "id": id, "function": {"name": "read", "arguments": "{}"}}]}),
            ];
            let mut sse: String = deltas.iter().map(|d| format!("data: {}\n\n", json!({"choices": [{"delta": d}]}))).collect();
            sse.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n");
            vec![sse.into_bytes()]
        };
        let details = |id: &str| json!([
            {"type": "reasoning.text", "text": "Let me look.", "signature": "sig==", "format": "anthropic-claude-v1", "index": 0},
            {"type": "reasoning.encrypted", "data": "xyz", "id": id, "index": 1},
        ]);
        let tools = [Tool { name: "read".into(), description: "d".into(), schema: json!({}) }];
        let turn = |id: &str| [
            Msg::Assistant { text: String::new(), calls: vec![Call { id: id.into(), name: "read".into(), args_json: "{}".into() }] },
            Msg::ToolResult { id: id.into(), name: "read".into(), content: "x".into(), images: vec![] },
        ];
        // Two turns whose calls have the same id, which the second one gets a number for.
        let (url, sent) = serve(vec![reply("c0"), reply("c0")]).await;
        let p = openrouter();
        let mut msgs = vec![Msg::User("hi".into(), vec![])];
        for id in ["c0", "c0_2"] {
            let mut req = p.request("s", "sys", &tools, &msgs).unwrap();
            req.url = url.clone();
            p.stream(&req, |_| {}).await.unwrap();
            msgs.extend(turn(id));
        }
        let body = |p: &Provider, msgs: &[Msg]| p.request("s", "sys", &tools, msgs).unwrap().body["messages"].clone();
        let now = body(&p, &msgs);
        assert_eq!((&now[2]["reasoning_details"], &now[4]["reasoning_details"]), (&details("c0"), &details("c0_2")));
        // What was sent before is the start of what is sent now, for the prompt cache.
        let before = sent.lock().unwrap()[1]["messages"].clone();
        assert_eq!(before.as_array().unwrap()[..], now.as_array().unwrap()[..4]);

        let without = |b: Value| !b.to_string().contains("reasoning");
        let mut changed = msgs.clone();
        changed[0] = Msg::User("a summary instead".into(), vec![]);
        assert!(without(body(&p, &changed)), "an earlier message changed");
        assert!(without(body(&openrouter(), &msgs)), "another model, or a resumed session");

        // Another server with the same format: what it sent is not sent back.
        let (url, _) = serve(vec![reply("c0")]).await;
        let other = Provider { kind: Kind::LlamaCpp { host: String::new() }, ..live() };
        let mut req = other.request("s", "sys", &tools, &msgs[..1]).unwrap();
        req.url = url;
        other.stream(&req, |_| {}).await.unwrap();
        assert!(without(body(&other, &msgs)));

        // Refused: the same request goes out again without them, and so do later ones.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut req = p.request("s", "sys", &tools, &msgs).unwrap();
        req.url = format!("http://{}/", l.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut got = vec![];
            let bad = "Invalid `signature` in `thinking` block";
            for answer in [format!("HTTP/1.1 400 Bad Request\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{bad}", bad.len()), "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into()] {
                let (mut s, _) = l.accept().await.unwrap();
                let mut raw = String::new();
                while !raw.ends_with("}") || raw.matches('{').count() != raw.matches('}').count() {
                    let mut buf = [0; 4096];
                    let n = s.read(&mut buf).await.unwrap();
                    raw.push_str(std::str::from_utf8(&buf[..n]).unwrap());
                }
                got.push(raw.contains("reasoning_details"));
                s.write_all(answer.as_bytes()).await.unwrap();
            }
            got
        });
        p.stream(&req, |_| {}).await.unwrap();
        assert_eq!(server.await.unwrap(), [true, false]);
        assert!(without(body(&p, &msgs)));
    }

    #[test]
    fn asks_only_the_models_that_can_for_adaptive_thinking() {
        // Only this process sees the value; the request goes nowhere.
        unsafe { std::env::set_var("ANTHROPIC_API_KEY", "not-a-key") };
        let tools = [Tool { name: "read".into(), description: "d".into(), schema: json!({}) }];
        for (model, thinks) in [("claude-opus-5-6", true), ("claude-sonnet-4-6", true), ("claude-haiku-5-5", true), ("claude-opus-4-5-20251101", false), ("claude-haiku-4-5", false)] {
            let p = Provider { kind: Kind::Anthropic, model: model.into(), ..live() };
            let r = p.request("s", "sys", &tools, &[Msg::User("hi".into(), vec![])]).unwrap();
            assert_eq!(r.body["thinking"]["type"] == "adaptive", thinks, "{model}");
            assert!(r.headers.contains(&("anthropic-version".into(), "2026-10-21".into())));
        }
    }
}
