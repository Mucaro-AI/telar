//! Phase 0 spike (b): OpenAI Chat Completions + Anthropic Messages streaming codecs
//! (plus Ollama native NDJSON), provider profiles, and one blocking stream driver.
//! Throwaway quality on purpose; see README.md.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};

// ---------------------------------------------------------------- events

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    TextDelta(String),
    ToolCall { id: String, name: String, args_json: String },
    /// `input` is the whole prompt (cached + uncached); `cached` is the part read from cache.
    /// `cost` is only filled by OpenRouter (`usage.cost`).
    Usage { input: u64, cached: u64, output: u64, cost: Option<f64> },
    Done { stop_reason: String },
}

// ---------------------------------------------------------------- SSE

/// Minimal SSE parser: feed it lines (without the trailing newline), get (event, data) on blank lines.
#[derive(Default)]
pub struct Sse {
    event: String,
    data: Option<String>,
}

impl Sse {
    pub fn line(&mut self, line: &str) -> Option<(String, String)> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            let data = self.data.take()?;
            return Some((std::mem::take(&mut self.event), data));
        }
        if line.starts_with(':') {
            return None; // comment / keep-alive (OpenRouter sends ": OPENROUTER PROCESSING")
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = value.to_string(),
            "data" => match &mut self.data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value)
                }
                None => self.data = Some(value.to_string()),
            },
            _ => {} // id, retry
        }
        None
    }
}

// ---------------------------------------------------------------- OpenAI chat decoder

#[derive(Default)]
pub struct OpenAiDecoder {
    calls: BTreeMap<u64, (String, String, String)>, // index -> (id, name, args)
    stop: Option<String>,
    done: bool,
}

impl OpenAiDecoder {
    pub fn data(&mut self, data: &str) -> Result<Vec<Event>, String> {
        if data.trim() == "[DONE]" {
            return Ok(self.finish());
        }
        let v: Value = serde_json::from_str(data).map_err(|e| format!("bad chunk json: {e}"))?;
        if let Some(err) = v.get("error") {
            return Err(format!("provider error: {err}"));
        }
        let mut out = vec![];
        if let Some(choice) = v["choices"].get(0) {
            let delta = &choice["delta"];
            if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                out.push(Event::TextDelta(t.to_string()));
            }
            for (pos, tc) in delta["tool_calls"].as_array().into_iter().flatten().enumerate() {
                let idx = tc["index"].as_u64().unwrap_or(pos as u64);
                let e = self.calls.entry(idx).or_default();
                if let Some(id) = tc["id"].as_str().filter(|s| !s.is_empty()) {
                    e.0 = id.to_string();
                }
                if let Some(n) = tc["function"]["name"].as_str().filter(|_| e.1.is_empty()) {
                    e.1 = n.to_string();
                }
                if let Some(a) = tc["function"]["arguments"].as_str() {
                    e.2.push_str(a);
                }
            }
            if let Some(r) = choice["finish_reason"].as_str() {
                self.stop = Some(r.to_string());
                out.extend(self.flush_calls());
            }
        }
        let u = &v["usage"];
        if u.is_object() {
            out.push(Event::Usage {
                input: u["prompt_tokens"].as_u64().unwrap_or(0),
                cached: u["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0),
                output: u["completion_tokens"].as_u64().unwrap_or(0),
                cost: u["cost"].as_f64(),
            });
        }
        Ok(out)
    }

    fn flush_calls(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.calls)
            .into_iter()
            .map(|(i, (id, name, args))| Event::ToolCall {
                id: if id.is_empty() { format!("call_{i}") } else { id },
                name,
                args_json: if args.trim().is_empty() { "{}".into() } else { args },
            })
            .collect()
    }

    /// Called on `[DONE]` or at end of stream (some servers omit `[DONE]`).
    pub fn finish(&mut self) -> Vec<Event> {
        if self.done {
            return vec![];
        }
        self.done = true;
        let mut out = self.flush_calls();
        out.push(Event::Done { stop_reason: self.stop.clone().unwrap_or_else(|| "unknown".into()) });
        out
    }
}

// ---------------------------------------------------------------- Anthropic messages decoder

#[derive(Default)]
pub struct AnthropicDecoder {
    tools: BTreeMap<u64, (String, String, String)>, // block index -> (id, name, partial json)
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    stop: Option<String>,
    done: bool,
}

impl AnthropicDecoder {
    fn read_usage(&mut self, u: &Value) {
        if let Some(n) = u["input_tokens"].as_u64() {
            self.input = n;
        }
        if let Some(n) = u["cache_read_input_tokens"].as_u64() {
            self.cache_read = n;
        }
        if let Some(n) = u["cache_creation_input_tokens"].as_u64() {
            self.cache_write = n;
        }
        if let Some(n) = u["output_tokens"].as_u64() {
            self.output = n;
        }
    }

    pub fn data(&mut self, data: &str) -> Result<Vec<Event>, String> {
        let v: Value = serde_json::from_str(data).map_err(|e| format!("bad event json: {e}"))?;
        let idx = v["index"].as_u64().unwrap_or(0);
        let mut out = vec![];
        match v["type"].as_str().unwrap_or("") {
            "message_start" => self.read_usage(&v["message"]["usage"]),
            "content_block_start" => {
                let b = &v["content_block"];
                match b["type"].as_str() {
                    Some("tool_use") => {
                        let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
                        self.tools.insert(idx, (s("id"), s("name"), String::new()));
                    }
                    Some("text") => {
                        if let Some(t) = b["text"].as_str().filter(|t| !t.is_empty()) {
                            out.push(Event::TextDelta(t.into()));
                        }
                    }
                    _ => {} // thinking etc.: ignored in the spike
                }
            }
            "content_block_delta" => {
                let d = &v["delta"];
                match d["type"].as_str() {
                    Some("text_delta") => out.push(Event::TextDelta(d["text"].as_str().unwrap_or("").into())),
                    Some("input_json_delta") => {
                        if let Some(t) = self.tools.get_mut(&idx) {
                            t.2.push_str(d["partial_json"].as_str().unwrap_or(""));
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let Some((id, name, args)) = self.tools.remove(&idx) {
                    let args_json = if args.trim().is_empty() { "{}".into() } else { args };
                    out.push(Event::ToolCall { id, name, args_json });
                }
            }
            "message_delta" => {
                if let Some(r) = v["delta"]["stop_reason"].as_str() {
                    self.stop = Some(r.into());
                }
                self.read_usage(&v["usage"]);
                out.push(Event::Usage {
                    // Anthropic's input_tokens excludes cache reads/writes; normalise to whole prompt.
                    input: self.input + self.cache_read + self.cache_write,
                    cached: self.cache_read,
                    output: self.output,
                    cost: None,
                });
            }
            "message_stop" => out.extend(self.finish()),
            "error" => return Err(format!("provider error: {}", v["error"])),
            _ => {} // ping
        }
        Ok(out)
    }

    pub fn finish(&mut self) -> Vec<Event> {
        if self.done {
            return vec![];
        }
        self.done = true;
        vec![Event::Done { stop_reason: self.stop.clone().unwrap_or_else(|| "unknown".into()) }]
    }
}

// ---------------------------------------------------------------- Ollama native NDJSON decoder

#[derive(Default)]
pub struct OllamaDecoder {
    n_calls: usize,
    done: bool,
}

impl OllamaDecoder {
    pub fn line(&mut self, line: &str) -> Result<Vec<Event>, String> {
        if line.trim().is_empty() {
            return Ok(vec![]);
        }
        let v: Value = serde_json::from_str(line).map_err(|e| format!("bad ndjson: {e}"))?;
        if let Some(err) = v.get("error") {
            return Err(format!("provider error: {err}"));
        }
        let mut out = vec![];
        let m = &v["message"];
        if let Some(t) = m["content"].as_str().filter(|t| !t.is_empty()) {
            out.push(Event::TextDelta(t.into()));
        }
        for tc in m["tool_calls"].as_array().into_iter().flatten() {
            self.n_calls += 1;
            let f = &tc["function"];
            out.push(Event::ToolCall {
                id: tc["id"].as_str().map(String::from).unwrap_or_else(|| format!("call_{}", self.n_calls)),
                name: f["name"].as_str().unwrap_or("").into(),
                // Ollama sends arguments as an object, not a string.
                args_json: match &f["arguments"] {
                    Value::String(s) => s.clone(),
                    Value::Null => "{}".into(),
                    o => o.to_string(),
                },
            });
        }
        if v["done"].as_bool() == Some(true) {
            self.done = true;
            out.push(Event::Usage {
                input: v["prompt_eval_count"].as_u64().unwrap_or(0),
                cached: v["prompt_eval_cached_count"].as_u64().unwrap_or(0),
                output: v["eval_count"].as_u64().unwrap_or(0),
                cost: None,
            });
            out.push(Event::Done { stop_reason: v["done_reason"].as_str().unwrap_or("stop").into() });
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- neutral conversation + request bodies

#[derive(Debug, Clone)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args_json: String,
}

#[derive(Debug, Clone)]
pub enum Msg {
    User(String),
    Assistant { text: String, calls: Vec<Call> },
    ToolResult { id: String, name: String, content: String },
}

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

fn args_value(a: &str) -> Value {
    serde_json::from_str(a).unwrap_or_else(|_| json!({}))
}

/// OpenAI chat body. Layout: tools, then system, then append-only messages.
pub fn openai_body(model: &str, system: &str, tools: &[Tool], msgs: &[Msg], max_tokens: u32) -> Value {
    let mut m = vec![json!({"role": "system", "content": system})];
    for msg in msgs {
        m.push(match msg {
            Msg::User(t) => json!({"role": "user", "content": t}),
            Msg::Assistant { text, calls } => {
                let mut a = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { text.clone().into() }});
                if !calls.is_empty() {
                    a["tool_calls"] = calls
                        .iter()
                        .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.args_json}}))
                        .collect();
                }
                a
            }
            Msg::ToolResult { id, content, .. } => json!({"role": "tool", "tool_call_id": id, "content": content}),
        });
    }
    json!({
        "model": model,
        "tools": tools.iter().map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.schema}})).collect::<Vec<_>>(),
        "messages": m,
        "max_tokens": max_tokens,
        "temperature": 0,
        "stream": true,
        "stream_options": {"include_usage": true},
    })
}

/// Anthropic Messages body with `cache_control` at the end of system and on the last user turn.
pub fn anthropic_body(model: &str, system: &str, tools: &[Tool], msgs: &[Msg], max_tokens: u32) -> Value {
    let mut out: Vec<Value> = vec![];
    for msg in msgs {
        let (role, block) = match msg {
            Msg::User(t) => ("user", vec![json!({"type": "text", "text": t})]),
            Msg::Assistant { text, calls } => {
                let mut b = vec![];
                if !text.is_empty() {
                    b.push(json!({"type": "text", "text": text}));
                }
                b.extend(calls.iter().map(|c| json!({"type": "tool_use", "id": c.id, "name": c.name, "input": args_value(&c.args_json)})));
                ("assistant", b)
            }
            Msg::ToolResult { id, content, .. } => ("user", vec![json!({"type": "tool_result", "tool_use_id": id, "content": content})]),
        };
        // Consecutive same-role turns (several tool_results) merge into one message.
        match out.last_mut() {
            Some(last) if last["role"] == role => last["content"].as_array_mut().unwrap().extend(block),
            _ => out.push(json!({"role": role, "content": block})),
        }
    }
    if let Some(last_user) = out.iter_mut().rev().find(|m| m["role"] == "user") {
        if let Some(b) = last_user["content"].as_array_mut().and_then(|c| c.last_mut()) {
            b["cache_control"] = json!({"type": "ephemeral"});
        }
    }
    json!({
        "model": model,
        "max_tokens": max_tokens,
        "temperature": 0,
        "stream": true,
        "tools": tools.iter().map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.schema})).collect::<Vec<_>>(),
        "system": [{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}],
        "messages": out,
    })
}

/// Ollama native `/api/chat` body (NDJSON stream).
pub fn ollama_body(model: &str, system: &str, tools: &[Tool], msgs: &[Msg], max_tokens: u32, num_ctx: u32) -> Value {
    let mut m = vec![json!({"role": "system", "content": system})];
    for msg in msgs {
        m.push(match msg {
            Msg::User(t) => json!({"role": "user", "content": t}),
            Msg::Assistant { text, calls } => json!({
                "role": "assistant", "content": text,
                "tool_calls": calls.iter().map(|c| json!({"function": {"name": c.name, "arguments": args_value(&c.args_json)}})).collect::<Vec<_>>(),
            }),
            Msg::ToolResult { name, content, .. } => json!({"role": "tool", "tool_name": name, "content": content}),
        });
    }
    json!({
        "model": model,
        "tools": tools.iter().map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.schema}})).collect::<Vec<_>>(),
        "messages": m,
        "stream": true,
        "keep_alive": "30m",
        "options": {"num_ctx": num_ctx, "num_predict": max_tokens, "temperature": 0},
    })
}

// ---------------------------------------------------------------- profiles

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    OpenAi,
    Anthropic,
    OllamaNative,
}

pub struct Req {
    pub url: String,
    /// Header values may hold secrets: never print them.
    pub headers: Vec<(String, String)>,
    pub body: Value,
    pub codec: Codec,
}

fn bearer(k: &str) -> String {
    format!("Bearer {k}")
}

/// OpenRouter: sticky routing via `session_id`, provider prefs, usage accounting (cost).
pub fn openrouter(mut body: Value, key: &str, session_id: &str) -> Req {
    body["session_id"] = session_id.into();
    body["provider"] = json!({"data_collection": "deny", "require_parameters": true});
    body["usage"] = json!({"include": true}); // legacy flag; cost is in usage.cost either way
    Req {
        url: "https://openrouter.ai/api/v1/chat/completions".into(),
        headers: vec![("Authorization".into(), bearer(key)), ("X-Title".into(), "telar-spike".into())],
        body,
        codec: Codec::OpenAi,
    }
}

pub enum CfAuth<'a> {
    /// Current REST API (Unified Billing): Cloudflare API token, gateway chosen by header.
    Rest { api_token: &'a str },
    /// Deprecated `/compat` endpoint: gateway token + optional upstream provider key (none = BYOK stored keys).
    Compat { aig_token: Option<&'a str>, upstream_key: Option<&'a str> },
}

/// Cloudflare AI Gateway, OpenAI-compatible chat. `metadata` goes into `cf-aig-metadata` (log tagging).
pub fn cloudflare(body: Value, account: &str, gateway: &str, auth: CfAuth, metadata: &Value) -> Req {
    let mut headers = vec![("cf-aig-metadata".to_string(), metadata.to_string())];
    let url = match auth {
        CfAuth::Rest { api_token } => {
            headers.push(("Authorization".into(), bearer(api_token)));
            headers.push(("cf-aig-gateway-id".into(), gateway.into()));
            format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1/chat/completions")
        }
        CfAuth::Compat { aig_token, upstream_key } => {
            if let Some(t) = aig_token {
                headers.push(("cf-aig-authorization".into(), bearer(t)));
            }
            if let Some(k) = upstream_key {
                headers.push(("Authorization".into(), bearer(k)));
            }
            format!("https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/compat/chat/completions")
        }
    };
    Req { url, headers, body, codec: Codec::OpenAi }
}

pub fn ollama_native(body: Value, host: &str) -> Req {
    Req { url: format!("{host}/api/chat"), headers: vec![], body, codec: Codec::OllamaNative }
}

/// Ollama's OpenAI layer. `num_ctx` is sent but ignored by the server (see README).
pub fn ollama_openai(mut body: Value, host: &str, num_ctx: u32) -> Req {
    body["options"] = json!({"num_ctx": num_ctx});
    Req { url: format!("{host}/v1/chat/completions"), headers: vec![], body, codec: Codec::OpenAi }
}

pub fn ollama_anthropic(body: Value, host: &str) -> Req {
    Req {
        url: format!("{host}/v1/messages"),
        headers: vec![("anthropic-version".into(), "2023-06-01".into())],
        body,
        codec: Codec::Anthropic,
    }
}

/// llama.cpp server: keep the prompt cache and pin the session to one slot.
pub fn llamacpp(mut body: Value, host: &str, slot: i64) -> Req {
    body["cache_prompt"] = true.into();
    body["id_slot"] = slot.into();
    Req { url: format!("{host}/v1/chat/completions"), headers: vec![], body, codec: Codec::OpenAi }
}

// ---------------------------------------------------------------- driver

/// POST and stream; `on` gets every event. Errors never include header values.
pub fn stream(client: &reqwest::blocking::Client, req: &Req, mut on: impl FnMut(Event)) -> Result<(), String> {
    let mut rb = client.post(&req.url).header("content-type", "application/json");
    for (k, v) in &req.headers {
        rb = rb.header(k, v);
    }
    let resp = rb.body(req.body.to_string()).send().map_err(|e| format!("send failed: {}", e.without_url()))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().unwrap_or_default();
        return Err(format!("HTTP {status}: {}", body.chars().take(500).collect::<String>()));
    }
    let mut reader = BufReader::new(resp);
    let (mut sse, mut oa, mut an, mut ol) = (Sse::default(), OpenAiDecoder::default(), AnthropicDecoder::default(), OllamaDecoder::default());
    let mut line = String::new();
    loop {
        line.clear();
        let eof = reader.read_line(&mut line).map_err(|e| format!("read failed: {e}"))? == 0;
        let l = line.trim_end_matches('\n');
        // At EOF also feed a blank line so a final event without its trailing blank line still dispatches.
        let feed: &[&str] = if eof { &[l, ""] } else { &[l] };
        for &l in feed {
            let events = match req.codec {
                Codec::OllamaNative => ol.line(l)?,
                _ => match sse.line(l) {
                    Some((_, data)) if req.codec == Codec::OpenAi => oa.data(&data)?,
                    Some((_, data)) => an.data(&data)?,
                    None => vec![],
                },
            };
            events.into_iter().for_each(&mut on);
        }
        if eof {
            break;
        }
    }
    let tail = match req.codec {
        Codec::OpenAi => oa.finish(),
        Codec::Anthropic => an.finish(),
        Codec::OllamaNative if !ol.done => return Err("stream ended before done:true".into()),
        Codec::OllamaNative => vec![],
    };
    tail.into_iter().for_each(on);
    Ok(())
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn run_sse(fixture: &str, mut f: impl FnMut(&str) -> Result<Vec<Event>, String>) -> Vec<Event> {
        let mut sse = Sse::default();
        let mut out = vec![];
        for l in fixture.split('\n') {
            if let Some((_, d)) = sse.line(l) {
                out.extend(f(&d).unwrap());
            }
        }
        out
    }

    const OPENAI: &str = concat!(
        ": OPENROUTER PROCESSING\r\n\r\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Let me \"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"look.\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"pa\"}}]}}]}\n\n",
        // second call starts while the first is still open
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"th\\\": \\\"src/ma\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"arguments\":\" \\\"src\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"in.rs\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1200,\"completion_tokens\":40,\"prompt_tokens_details\":{\"cached_tokens\":1024},\"cost\":0.00042}}\n\n",
        "data: [DONE]\n\n",
    );

    #[test]
    fn openai_split_tool_calls_usage_done() {
        let mut d = OpenAiDecoder::default();
        let ev = run_sse(OPENAI, |x| d.data(x));
        assert_eq!(
            ev,
            vec![
                Event::TextDelta("Let me ".into()),
                Event::TextDelta("look.".into()),
                Event::ToolCall { id: "call_a".into(), name: "read_file".into(), args_json: r#"{"path": "src/main.rs"}"#.into() },
                Event::ToolCall { id: "call_b".into(), name: "list_dir".into(), args_json: r#"{"path": "src"}"#.into() },
                Event::Usage { input: 1200, cached: 1024, output: 40, cost: Some(0.00042) },
                Event::Done { stop_reason: "tool_calls".into() },
            ]
        );
        assert!(d.finish().is_empty(), "Done must be emitted once");
    }

    #[test]
    fn openai_without_done_marker_flushes_on_finish() {
        let mut d = OpenAiDecoder::default();
        let mut ev = run_sse("data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"x\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{}\"}}]}}]}\n\n", |x| d.data(x));
        ev.extend(d.finish());
        assert_eq!(ev[0], Event::ToolCall { id: "x".into(), name: "list_dir".into(), args_json: "{}".into() });
        assert_eq!(ev[1], Event::Done { stop_reason: "unknown".into() });
    }

    #[test]
    fn openai_error_chunk_is_err() {
        assert!(OpenAiDecoder::default().data(r#"{"error":{"message":"rate limited","code":429}}"#).is_err());
    }

    const ANTHROPIC: &str = "\
event: message_start
data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":12,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":1500,\"output_tokens\":1}}}

event: ping
data: {\"type\":\"ping\"}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Checking.\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":0}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"read_file\",\"input\":{}}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\": \\\"Carg\"}}

event: content_block_delta
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"o.toml\\\"}\"}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":1}

event: content_block_start
data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_2\",\"name\":\"list_dir\",\"input\":{}}}

event: content_block_stop
data: {\"type\":\"content_block_stop\",\"index\":2}

event: message_delta
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":55}}

event: message_stop
data: {\"type\":\"message_stop\"}

";

    #[test]
    fn anthropic_tool_use_split_json_and_cache_usage() {
        let mut d = AnthropicDecoder::default();
        let ev = run_sse(ANTHROPIC, |x| d.data(x));
        assert_eq!(
            ev,
            vec![
                Event::TextDelta("Checking.".into()),
                Event::ToolCall { id: "toolu_1".into(), name: "read_file".into(), args_json: r#"{"path": "Cargo.toml"}"#.into() },
                Event::ToolCall { id: "toolu_2".into(), name: "list_dir".into(), args_json: "{}".into() },
                Event::Usage { input: 1512, cached: 1500, output: 55, cost: None },
                Event::Done { stop_reason: "tool_use".into() },
            ]
        );
    }

    #[test]
    fn anthropic_error_event_is_err() {
        let mut d = AnthropicDecoder::default();
        assert!(d.data(r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#).is_err());
    }

    #[test]
    fn sse_multiline_data_joined() {
        let mut s = Sse::default();
        assert_eq!(s.line("event: x"), None);
        assert_eq!(s.line("data: a"), None);
        assert_eq!(s.line("data:b"), None);
        assert_eq!(s.line(""), Some(("x".into(), "a\nb".into())));
        assert_eq!(s.line(""), None);
    }

    #[test]
    fn ollama_ndjson_tool_call_and_usage() {
        let mut d = OllamaDecoder::default();
        let mut ev = vec![];
        for l in [
            r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"read_file","arguments":{"path":"src/main.rs"}}}]},"done":false}"#,
            r#"{"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","prompt_eval_count":900,"prompt_eval_cached_count":850,"eval_count":20}"#,
        ] {
            ev.extend(d.line(l).unwrap());
        }
        assert_eq!(ev[0], Event::ToolCall { id: "call_1".into(), name: "read_file".into(), args_json: r#"{"path":"src/main.rs"}"#.into() });
        assert_eq!(ev[1], Event::Usage { input: 900, cached: 850, output: 20, cost: None });
        assert_eq!(ev[2], Event::Done { stop_reason: "stop".into() });
    }

    #[test]
    fn anthropic_body_breakpoints_and_merged_tool_results() {
        let msgs = vec![
            Msg::User("hi".into()),
            Msg::Assistant { text: String::new(), calls: vec![
                Call { id: "t1".into(), name: "a".into(), args_json: "{}".into() },
                Call { id: "t2".into(), name: "b".into(), args_json: "{}".into() },
            ] },
            Msg::ToolResult { id: "t1".into(), name: "a".into(), content: "1".into() },
            Msg::ToolResult { id: "t2".into(), name: "b".into(), content: "2".into() },
        ];
        let b = anthropic_body("m", "sys", &[], &msgs, 10);
        assert_eq!(b["system"][0]["cache_control"]["type"], "ephemeral");
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(m[2]["content"][1]["cache_control"]["type"], "ephemeral");
        assert!(m[0]["content"][0].get("cache_control").is_none());
    }
}
