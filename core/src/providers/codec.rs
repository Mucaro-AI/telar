//! Wire codecs: SSE parsing, streaming decoders (OpenAI Chat, Anthropic Messages,
//! Ollama NDJSON) and request bodies. Promoted from spike 0b (`spikes/codecs`).

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use super::price::Price;
use crate::image::Image;

// ---------------------------------------------------------------- events

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Chunk {
    TextDelta(String),
    /// What a reasoning model thinks, or a summary of it. Empty: it started to think, and
    /// the text comes later or never. For showing only, never part of the reply.
    ReasoningDelta(String),
    ToolCall { id: String, name: String, args_json: String },
    /// `input` is the whole prompt (cached + uncached); `cached` is the part read from cache.
    /// `cost` is OpenRouter's own figure (`usage.cost`), or worked out from the model's
    /// price; None when that isn't known. A later one replaces an earlier one.
    Usage { input: u64, cached: u64, output: u64, cost: Option<f64> },
    Done { stop_reason: String },
    /// The request failed with `error` before a reply began, and is sent again after `wait` seconds.
    Retry { error: String, wait: u64 },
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
            // Not SSE, but llama-server has sent errors as `error: {...}` lines.
            "error" => self.data = Some(format!("{{\"error\":{value}}}")),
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

/// An id for a tool call that came without one. Unique across turns: results are matched to
/// calls by id, and Anthropic rejects a conversation that repeats one.
fn new_call_id() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!("call_{}_{}", crate::session::new_id(), N.fetch_add(1, Ordering::Relaxed))
}

/// The error in a chunk of a stream that began with 200. Some servers send `"error": null`.
fn error_in(v: &Value) -> Result<(), String> {
    match v.get("error").filter(|e| !e.is_null()) {
        Some(e) => Err(format!("provider error: {e}")),
        None => Ok(()),
    }
}

#[derive(Default)]
struct PartCall {
    index: Option<u64>,
    id: String,
    name: String,
    args: String,
}

#[derive(Default)]
pub struct OpenAiDecoder {
    pub price: Option<Price>,
    calls: Vec<PartCall>,
    /// OpenRouter's `reasoning_details` so far, and the ids of the calls that were sent on.
    details: Vec<Value>,
    called: Vec<String>,
    stop: Option<String>,
    /// Some part of a reply arrived.
    seen: bool,
    /// `[DONE]` arrived.
    marked: bool,
    done: bool,
}

impl OpenAiDecoder {
    pub fn data(&mut self, data: &str) -> Result<Vec<Chunk>, String> {
        if data.trim().is_empty() {
            return Ok(vec![]); // a keep-alive some servers send
        }
        if data.trim() == "[DONE]" {
            self.marked = true;
            return self.finish();
        }
        let v: Value = serde_json::from_str(data).map_err(|e| format!("bad chunk json: {e}"))?;
        error_in(&v)?;
        let mut out = vec![];
        if let Some(choice) = v["choices"].get(0) {
            self.seen = true;
            error_in(choice)?;
            let delta = &choice["delta"];
            // OpenRouter and Groq say `reasoning`; DeepSeek, vLLM, llama-server and LM Studio `reasoning_content`.
            if let Some(t) = ["reasoning", "reasoning_content"].iter().find_map(|k| delta[*k].as_str().filter(|t| !t.is_empty())) {
                out.push(Chunk::ReasoningDelta(t.to_string()));
            }
            for d in delta["reasoning_details"].as_array().into_iter().flatten() {
                self.detail(d);
            }
            if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                out.push(Chunk::TextDelta(t.to_string()));
            }
            for tc in delta["tool_calls"].as_array().into_iter().flatten() {
                let (id, name) = (tc["id"].as_str().unwrap_or(""), tc["function"]["name"].as_str().unwrap_or(""));
                let e = self.part(tc["index"].as_u64(), id, name);
                if !id.is_empty() {
                    e.id = id.to_string();
                }
                if e.name.is_empty() {
                    e.name = name.to_string();
                }
                match &tc["function"]["arguments"] {
                    Value::String(a) => e.args.push_str(a),
                    // An object instead of the documented string.
                    a @ Value::Object(_) => e.args = a.to_string(),
                    _ => {}
                }
            }
            if let Some(r) = choice["finish_reason"].as_str() {
                self.stop = Some(r.to_string());
                out.extend(self.flush_calls());
            }
        }
        let u = &v["usage"];
        if u.is_object() {
            let n = |v: &Value| v.as_u64().unwrap_or(0);
            let (input, cached, output) = (n(&u["prompt_tokens"]), n(&u["prompt_tokens_details"]["cached_tokens"]), n(&u["completion_tokens"]));
            out.push(Chunk::Usage { input, cached, output, cost: u["cost"].as_f64().or_else(|| self.price.map(|p| p.cost(input, cached, 0, output))) });
        }
        Ok(out)
    }

    /// The call a delta belongs to. Usually `index` says it, but some servers leave it out,
    /// and some give every parallel call index 0: there, a new id with a name is a new call.
    fn part(&mut self, index: Option<u64>, id: &str, name: &str) -> &mut PartCall {
        let at = match index {
            Some(_) => self.calls.iter().rposition(|c| c.index == index),
            None if !id.is_empty() => self.calls.iter().rposition(|c| c.id == id).or(self.calls.len().checked_sub(1)),
            None => self.calls.len().checked_sub(1),
        };
        let starts = |c: &PartCall| !name.is_empty() && !c.name.is_empty() && (index.is_none() || !id.is_empty()) && (id.is_empty() || c.id != id);
        let at = at.filter(|&i| !starts(&self.calls[i])).unwrap_or_else(|| {
            self.calls.push(PartCall { index, ..Default::default() });
            self.calls.len() - 1
        });
        &mut self.calls[at]
    }

    /// Adds a piece of `reasoning_details`. A block of text or summary comes in many pieces,
    /// its signature in the last one; the pieces of one block have the same type and index.
    fn detail(&mut self, d: &Value) {
        let key = match d["type"].as_str() {
            Some("reasoning.text") => "text",
            Some("reasoning.summary") => "summary",
            _ => return self.details.push(d.clone()),
        };
        let other_id = |a: &Value| !a["id"].is_null() && !d["id"].is_null() && a["id"] != d["id"];
        match self.details.last_mut().filter(|a| a["type"] == d["type"] && a["index"] == d["index"] && !other_id(a) && a["signature"].as_str().unwrap_or("").is_empty()) {
            Some(a) => {
                append(a, key, d[key].as_str().unwrap_or(""));
                for (k, v) in d.as_object().into_iter().flatten().filter(|(k, v)| *k != key && !v.is_null()) {
                    a[k] = v.clone();
                }
            }
            None => self.details.push(d.clone()),
        }
    }

    /// The ids of the reply's calls and the reasoning before them, which OpenRouter wants back
    /// unchanged with the results. None when a call was cut off: then it isn't the same reply.
    pub fn thought(&mut self) -> Option<(Vec<String>, Vec<Value>)> {
        let keep = !self.called.is_empty() && !self.details.is_empty() && self.stop.as_deref() != Some("length");
        keep.then(|| (std::mem::take(&mut self.called), std::mem::take(&mut self.details)))
    }

    fn flush_calls(&mut self) -> Vec<Chunk> {
        // A call the output limit cut in half can't run; the whole ones before it can.
        let cut = self.stop.as_deref() == Some("length");
        let whole: Vec<_> = std::mem::take(&mut self.calls)
            .into_iter()
            .map(|c| (if c.id.is_empty() { new_call_id() } else { c.id }, c.name, if c.args.trim().is_empty() { "{}".into() } else { c.args }))
            .filter(|(_, _, args)| !cut || serde_json::from_str::<Value>(args).is_ok())
            .collect();
        self.called.extend(whole.iter().map(|c| c.0.clone()));
        whole.into_iter().map(|(id, name, args_json)| Chunk::ToolCall { id, name, args_json }).collect()
    }

    /// Called on `[DONE]` or at end of stream (some servers omit `[DONE]`).
    pub fn finish(&mut self) -> Result<Vec<Chunk>, String> {
        if self.done {
            return Ok(vec![]);
        }
        self.done = true;
        match self.stop.as_deref() {
            Some("content_filter") => return Err("the provider's content filter stopped this reply".into()),
            Some("error") => return Err("stream interrupted: the provider ended the reply with an error".into()),
            None if !self.seen => return Err("stream interrupted: the provider sent an empty reply".into()),
            // Servers leave out one of the two, never both: half a reply is not an answer.
            None if !self.marked => return Err("stream interrupted: the reply broke off".into()),
            _ => {}
        }
        let mut out = self.flush_calls();
        out.push(Chunk::Done { stop_reason: self.stop.clone().unwrap_or_else(|| "unknown".into()) });
        Ok(out)
    }
}

// ---------------------------------------------------------------- Anthropic messages decoder

#[derive(Default)]
pub struct AnthropicDecoder {
    pub price: Option<Price>,
    /// The reply's content blocks as the API would return them, by index, and each tool
    /// call's input JSON as it arrives.
    blocks: BTreeMap<u64, (Value, String)>,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    stop: Option<String>,
    refusal: Option<String>,
    done: bool,
}

/// Adds a delta's text to a field of the block it belongs to.
fn append(block: &mut Value, key: &str, text: &str) {
    match &mut block[key] {
        Value::String(s) => s.push_str(text),
        v => *v = text.into(),
    }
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

    fn usage(&self) -> Chunk {
        // Anthropic's input_tokens excludes cache reads/writes; normalise to whole prompt.
        let input = self.input + self.cache_read + self.cache_write;
        let cost = self.price.map(|p| p.cost(input, self.cache_read, self.cache_write, self.output));
        Chunk::Usage { input, cached: self.cache_read, output: self.output, cost }
    }

    pub fn data(&mut self, data: &str) -> Result<Vec<Chunk>, String> {
        if data.trim().is_empty() {
            return Ok(vec![]);
        }
        let v: Value = serde_json::from_str(data).map_err(|e| format!("bad event json: {e}"))?;
        error_in(&v)?;
        let idx = v["index"].as_u64().unwrap_or(0);
        let mut out = vec![];
        match v["type"].as_str().unwrap_or("") {
            // Sent on at once: a reply that is stopped has no other count.
            "message_start" => {
                self.read_usage(&v["message"]["usage"]);
                out.push(self.usage());
            }
            "content_block_start" => {
                let b = &v["content_block"];
                match b["type"].as_str() {
                    Some("text") => {
                        if let Some(t) = b["text"].as_str().filter(|t| !t.is_empty()) {
                            out.push(Chunk::TextDelta(t.into()));
                        }
                    }
                    // Newer models send the summary late or not at all: say now that it thinks.
                    Some("thinking") => {
                        let more = self.blocks.values().any(|(b, _)| b["thinking"].as_str().is_some_and(|t| !t.is_empty()));
                        out.push(Chunk::ReasoningDelta(if more { "\n\n".into() } else { String::new() }));
                    }
                    _ => {}
                }
                self.blocks.insert(idx, (b.clone(), String::new()));
            }
            "content_block_delta" => {
                let d = &v["delta"];
                let s = |k: &str| d[k].as_str().unwrap_or("");
                let Some((block, args)) = self.blocks.get_mut(&idx) else { return Ok(out) };
                match d["type"].as_str() {
                    Some("text_delta") => {
                        append(block, "text", s("text"));
                        out.push(Chunk::TextDelta(s("text").into()));
                    }
                    Some("thinking_delta") => {
                        append(block, "thinking", s("thinking"));
                        if !s("thinking").is_empty() {
                            out.push(Chunk::ReasoningDelta(s("thinking").into()));
                        }
                    }
                    Some("signature_delta") => append(block, "signature", s("signature")),
                    Some("input_json_delta") => args.push_str(s("partial_json")),
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(r) = v["delta"]["stop_reason"].as_str() {
                    self.stop = Some(r.into());
                    match r {
                        // Calls run only at this stop reason: at any other the input may be
                        // cut off, or the reply was withdrawn.
                        "tool_use" => out.extend(self.calls()),
                        "refusal" => {
                            let d = &v["delta"]["stop_details"];
                            let why: Vec<&str> = ["category", "explanation"].iter().filter_map(|k| d[*k].as_str()).collect();
                            self.refusal = Some(format!("the model declined this request{}{}", if why.is_empty() { "" } else { ": " }, why.join(": ")));
                        }
                        _ => {}
                    }
                }
                self.read_usage(&v["usage"]);
                out.push(self.usage());
            }
            "message_stop" => out.extend(self.finish()?),
            _ => {} // ping, content_block_stop, and event types added later
        }
        Ok(out)
    }

    /// The reply's tool calls, with each block's `input` filled in.
    fn calls(&mut self) -> Vec<Chunk> {
        let mut out = vec![];
        for (b, args) in self.blocks.values_mut().filter(|(b, _)| b["type"] == "tool_use") {
            let args_json = if args.trim().is_empty() { b["input"].as_object().filter(|o| !o.is_empty()).map_or("{}".into(), |_| b["input"].to_string()) } else { std::mem::take(args) };
            b["input"] = args_value(&args_json);
            let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
            out.push(Chunk::ToolCall { id: s("id"), name: s("name"), args_json });
        }
        out
    }

    /// The whole reply, when it called tools after thinking: it has to go back unchanged
    /// with the results, thinking and signatures included, for Claude to go on from it.
    pub fn thought(&mut self) -> Option<Vec<Value>> {
        let has = |t: &str| self.blocks.values().any(|(b, _)| b["type"] == t);
        let keep = self.stop.as_deref() == Some("tool_use") && has("tool_use") && (has("thinking") || has("redacted_thinking"));
        keep.then(|| std::mem::take(&mut self.blocks).into_values().map(|(b, _)| b).filter(|b| b["type"] != "text" || !blank(&b["text"])).collect())
    }

    pub fn finish(&mut self) -> Result<Vec<Chunk>, String> {
        if self.done {
            return Ok(vec![]);
        }
        self.done = true;
        if let Some(r) = self.refusal.take() {
            return Err(r);
        }
        let stop_reason = self.stop.clone().ok_or("stream interrupted: it ended before the reply did")?;
        Ok(vec![Chunk::Done { stop_reason }])
    }
}

fn blank(v: &Value) -> bool {
    v.as_str().unwrap_or("").trim().is_empty()
}

// ---------------------------------------------------------------- Ollama native NDJSON decoder

#[derive(Default)]
pub struct OllamaDecoder {
    pub price: Option<Price>,
    done: bool,
}

impl OllamaDecoder {
    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn line(&mut self, line: &str) -> Result<Vec<Chunk>, String> {
        if line.trim().is_empty() {
            return Ok(vec![]);
        }
        let v: Value = serde_json::from_str(line).map_err(|e| format!("bad ndjson: {e}"))?;
        error_in(&v)?;
        let mut out = vec![];
        let m = &v["message"];
        if let Some(t) = m["thinking"].as_str().filter(|t| !t.is_empty()) {
            out.push(Chunk::ReasoningDelta(t.into()));
        }
        if let Some(t) = m["content"].as_str().filter(|t| !t.is_empty()) {
            out.push(Chunk::TextDelta(t.into()));
        }
        for tc in m["tool_calls"].as_array().into_iter().flatten() {
            let f = &tc["function"];
            out.push(Chunk::ToolCall {
                id: tc["id"].as_str().filter(|s| !s.is_empty()).map_or_else(new_call_id, String::from),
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
            let n = |k: &str| v[k].as_u64().unwrap_or(0);
            let (input, cached, output) = (n("prompt_eval_count"), n("prompt_eval_cached_count"), n("eval_count"));
            out.push(Chunk::Usage { input, cached, output, cost: self.price.map(|p| p.cost(input, cached, 0, output)) });
            out.push(Chunk::Done { stop_reason: v["done_reason"].as_str().unwrap_or("stop").into() });
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- neutral conversation + request bodies

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args_json: String,
}

#[derive(Debug, Clone)]
pub enum Msg {
    User(String, Vec<Image>),
    Assistant { text: String, calls: Vec<Call> },
    ToolResult { id: String, name: String, content: String, images: Vec<Image> },
}

#[derive(Debug, Clone)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

fn args_value(a: &str) -> Value {
    serde_json::from_str(a).unwrap_or_else(|_| json!({}))
}

/// The user's message for pictures from tool results, where a tool's message can only have
/// text. It comes after all results of the turn: nothing may stand between them.
fn shown(images: &mut Vec<Image>) -> Option<Msg> {
    (!images.is_empty()).then(|| Msg::User("The images from the tool results above, in order:".into(), std::mem::take(images)))
}

/// `msgs` with the pictures of tool results in messages of their own.
fn apart(msgs: &[Msg]) -> Vec<Msg> {
    let (mut out, mut held) = (vec![], vec![]);
    for m in msgs {
        if let Msg::ToolResult { id, name, content, images } = m {
            held.extend(images.iter().cloned());
            out.push(Msg::ToolResult { id: id.clone(), name: name.clone(), content: content.clone(), images: vec![] });
        } else {
            out.extend(shown(&mut held));
            out.push(m.clone());
        }
    }
    out.extend(shown(&mut held));
    out
}

/// A request body for reading: a few words in place of each picture's data.
pub fn without_images(body: &Value) -> Value {
    let short = |v: &Value| Value::from(format!("[{} KB of image data]", v.as_str().unwrap_or("").len().div_ceil(1000)));
    match body {
        Value::Array(a) => a.iter().map(without_images).collect(),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| {
                let v = match (k.as_str(), v) {
                    ("data", Value::String(_)) if o.contains_key("media_type") => short(v),
                    ("url", Value::String(s)) if s.starts_with("data:image/") => short(v),
                    ("images", Value::Array(a)) if o.contains_key("role") => a.iter().map(short).collect(),
                    _ => without_images(v),
                };
                (k.clone(), v)
            })
            .collect(),
        v => v.clone(),
    }
}

/// OpenAI chat body. Layout: tools, then system, then append-only messages.
// No `temperature`, so each model runs at its own default. At 0 a model that starts to
// repeat itself never stops, and small changes to the prompt decide whether it starts
// (measured on Flint, 2026-12-28: 4 of 4 replies to one task looped at 0, none of 4 without).
// ponytail: Ollama still gets 0, which wasn't measured; the loop guard cuts repeats short.
pub fn openai_body(model: &str, system: &str, tools: &[Tool], msgs: &[Msg], max_tokens: u32) -> Value {
    let mut m = vec![json!({"role": "system", "content": system})];
    for msg in &apart(msgs) {
        m.push(match msg {
            Msg::User(t, images) if images.is_empty() => json!({"role": "user", "content": t}),
            Msg::User(t, images) => {
                let text = (!t.trim().is_empty()).then(|| json!({"type": "text", "text": t}));
                let images = images.iter().filter_map(Image::data_url).map(|u| json!({"type": "image_url", "image_url": {"url": u}}));
                json!({"role": "user", "content": text.into_iter().chain(images).collect::<Vec<_>>()})
            }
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
        "stream": true,
        "stream_options": {"include_usage": true},
    })
}

/// Anthropic's tool ids are letters, digits, _ and -. Ids from another model, carried over
/// when a session switches, can have more (Kimi's `functions.read:0`).
fn anthropic_id(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

fn image_blocks(images: &[Image]) -> Vec<Value> {
    images.iter().filter_map(|i| Some(json!({"type": "image", "source": {"type": "base64", "media_type": i.mime(), "data": i.data()?}}))).collect()
}

/// Anthropic Messages body with `cache_control` at the end of system and on the last user turn.
/// No `temperature`: API version 2026-10-21 rejects it for every model.
pub fn anthropic_body(model: &str, system: &str, tools: &[Tool], msgs: &[Msg], max_tokens: u32) -> Value {
    let mut out: Vec<Value> = vec![];
    for msg in msgs {
        let (role, block) = match msg {
            Msg::User(t, images) => {
                // Pictures first: Claude does better with the text after them.
                let mut b = image_blocks(images);
                if b.is_empty() || !t.trim().is_empty() {
                    b.push(json!({"type": "text", "text": t}));
                }
                ("user", b)
            }
            Msg::Assistant { text, calls } => {
                let mut b = vec![];
                // The API rejects a text block with only whitespace.
                if !text.trim().is_empty() {
                    b.push(json!({"type": "text", "text": text}));
                }
                b.extend(calls.iter().map(|c| json!({"type": "tool_use", "id": anthropic_id(&c.id), "name": c.name, "input": args_value(&c.args_json)})));
                ("assistant", b)
            }
            Msg::ToolResult { id, content, images, .. } => {
                let content = match image_blocks(images) {
                    b if b.is_empty() => json!(content),
                    b => [vec![json!({"type": "text", "text": content})], b].concat().into(),
                };
                ("user", vec![json!({"type": "tool_result", "tool_use_id": anthropic_id(id), "content": content})])
            }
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
        "stream": true,
        "tools": tools.iter().map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.schema})).collect::<Vec<_>>(),
        "system": [{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}],
        "messages": out,
    })
}

/// Ollama native `/api/chat` body (NDJSON stream).
pub fn ollama_body(model: &str, system: &str, tools: &[Tool], msgs: &[Msg], max_tokens: u32, num_ctx: u32) -> Value {
    let mut m = vec![json!({"role": "system", "content": system})];
    for msg in &apart(msgs) {
        m.push(match msg {
            Msg::User(t, images) if images.is_empty() => json!({"role": "user", "content": t}),
            Msg::User(t, images) => json!({"role": "user", "content": t, "images": images.iter().filter_map(Image::data).collect::<Vec<_>>()}),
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
// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn run_sse(fixture: &str, mut f: impl FnMut(&str) -> Result<Vec<Chunk>, String>) -> Vec<Chunk> {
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
    fn openai_leaves_the_temperature_to_the_model() {
        assert!(openai_body("m", "sys", &[], &[], 10).get("temperature").is_none());
    }

    #[test]
    fn openai_split_tool_calls_usage_done() {
        let mut d = OpenAiDecoder::default();
        let ev = run_sse(OPENAI, |x| d.data(x));
        assert_eq!(
            ev,
            vec![
                Chunk::TextDelta("Let me ".into()),
                Chunk::TextDelta("look.".into()),
                Chunk::ToolCall { id: "call_a".into(), name: "read_file".into(), args_json: r#"{"path": "src/main.rs"}"#.into() },
                Chunk::ToolCall { id: "call_b".into(), name: "list_dir".into(), args_json: r#"{"path": "src"}"#.into() },
                Chunk::Usage { input: 1200, cached: 1024, output: 40, cost: Some(0.00042) },
                Chunk::Done { stop_reason: "tool_calls".into() },
            ]
        );
        assert_eq!(d.finish(), Ok(vec![]), "Done must be emitted once");
    }

    #[test]
    fn openai_without_done_marker_flushes_on_finish() {
        let mut d = OpenAiDecoder::default();
        let mut ev = run_sse("data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"x\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n", |x| d.data(x));
        ev.extend(d.finish().unwrap());
        assert_eq!(ev[0], Chunk::ToolCall { id: "x".into(), name: "list_dir".into(), args_json: "{}".into() });
        assert_eq!(ev[1], Chunk::Done { stop_reason: "tool_calls".into() });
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
                Chunk::Usage { input: 1512, cached: 1500, output: 1, cost: None },
                Chunk::TextDelta("Checking.".into()),
                Chunk::ToolCall { id: "toolu_1".into(), name: "read_file".into(), args_json: r#"{"path": "Cargo.toml"}"#.into() },
                Chunk::ToolCall { id: "toolu_2".into(), name: "list_dir".into(), args_json: "{}".into() },
                Chunk::Usage { input: 1512, cached: 1500, output: 55, cost: None },
                Chunk::Done { stop_reason: "tool_use".into() },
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
        assert!(matches!(&ev[0], Chunk::ToolCall { name, args_json, .. } if name == "read_file" && args_json == r#"{"path":"src/main.rs"}"#), "{ev:?}");
        assert_eq!(ev[1], Chunk::Usage { input: 900, cached: 850, output: 20, cost: None });
        assert_eq!(ev[2], Chunk::Done { stop_reason: "stop".into() });
    }

    #[test]
    fn anthropic_body_breakpoints_and_merged_tool_results() {
        let msgs = vec![
            Msg::User("hi".into(), vec![]),
            Msg::Assistant { text: String::new(), calls: vec![
                Call { id: "t1".into(), name: "a".into(), args_json: "{}".into() },
                Call { id: "t2".into(), name: "b".into(), args_json: "{}".into() },
            ] },
            Msg::ToolResult { id: "t1".into(), name: "a".into(), content: "1".into(), images: vec![] },
            Msg::ToolResult { id: "t2".into(), name: "b".into(), content: "2".into(), images: vec![] },
        ];
        let b = anthropic_body("m", "sys", &[], &msgs, 10);
        assert_eq!(b["system"][0]["cache_control"]["type"], "ephemeral");
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(m[2]["content"][1]["cache_control"]["type"], "ephemeral");
        assert!(m[0]["content"][0].get("cache_control").is_none());
    }

    /// Servers differ from OpenAI in how they number, name and end their calls.
    #[test]
    fn openai_calls_from_servers_that_bend_the_format() {
        let calls = |deltas: &[Value]| {
            let mut d = OpenAiDecoder::default();
            let mut out = vec![];
            for t in deltas {
                out.extend(d.data(&json!({"error": null, "choices": [{"error": null, "delta": {"tool_calls": t}}]}).to_string()).unwrap());
            }
            out.extend(d.data(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#).unwrap());
            out.into_iter().map(|c| if let Chunk::ToolCall { id, name, args_json } = c { (id, name, args_json) } else { panic!("{c:?}") }).collect::<Vec<_>>()
        };
        let s = |id: &str, n: &str, a: &str| (id.to_string(), n.to_string(), a.to_string());
        // Every parallel call at index 0, or without an index at all.
        for index in [json!(0), Value::Null] {
            let got = calls(&[json!([{"index": index, "id": "x", "function": {"name": "a", "arguments": "{\"n\":"}}]), json!([{"index": index, "function": {"arguments": "1}"}}]), json!([{"index": index, "id": "y", "function": {"name": "b", "arguments": ""}}])]);
            assert_eq!(got, [s("x", "a", r#"{"n":1}"#), s("y", "b", "{}")]);
        }
        // The id and name repeated on every piece, and arguments as an object.
        let got = calls(&[json!([{"index": 0, "id": "x", "function": {"name": "a", "arguments": "{"}}]), json!([{"index": 0, "id": "x", "function": {"name": "a", "arguments": "}"}}]), json!([{"index": 1, "id": "y", "function": {"name": "b", "arguments": {"k": 2}}}])]);
        assert_eq!(got, [s("x", "a", "{}"), s("y", "b", r#"{"k":2}"#)]);
        // No ids: each call gets its own, in this turn and the next.
        let two = || calls(&[json!([{"index": 0, "function": {"name": "a"}}, {"index": 1, "id": "", "function": {"name": "b"}}])]);
        let ids: std::collections::HashSet<_> = two().into_iter().chain(two()).map(|c| c.0).collect();
        assert_eq!(ids.len(), 4, "{ids:?}");
    }

    #[test]
    fn a_call_cut_off_by_the_output_limit_never_runs() {
        let mut d = OpenAiDecoder::default();
        let mut out = d.data(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "x", "function": {"name": "a", "arguments": "{}"}}, {"index": 1, "id": "y", "function": {"name": "write", "arguments": "{\"content\": \"half"}}]}, "finish_reason": "length"}]}).to_string()).unwrap();
        out.extend(d.finish().unwrap());
        assert_eq!(out, [Chunk::ToolCall { id: "x".into(), name: "a".into(), args_json: "{}".into() }, Chunk::Done { stop_reason: "length".into() }]);
        let cut = ANTHROPIC.replace("\"stop_reason\":\"tool_use\"", "\"stop_reason\":\"max_tokens\"");
        let mut d = AnthropicDecoder::default();
        let ev = run_sse(&cut, |x| d.data(x));
        assert!(!ev.iter().any(|c| matches!(c, Chunk::ToolCall { .. })), "{ev:?}");
        assert_eq!(ev.last(), Some(&Chunk::Done { stop_reason: "max_tokens".into() }));
    }

    /// Errors that arrive after a 200, and replies that aren't there.
    #[test]
    fn half_a_reply_is_an_error_and_one_without_done_is_not() {
        let half = r#"{"choices":[{"delta":{"content":"half"}}]}"#;
        let mut d = OpenAiDecoder::default();
        d.data(half).unwrap();
        assert!(crate::agent::transient(&d.finish().unwrap_err()));
        for end in ["[DONE]", r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#] {
            let mut d = OpenAiDecoder::default();
            d.data(half).unwrap();
            d.data(end).unwrap();
            assert!(d.finish().is_ok(), "{end}");
        }
    }

    #[test]
    fn a_reply_that_failed_is_an_error() {
        let mut sse = Sse::default();
        sse.line(r#"error: {"code":500,"message":"slot unavailable"}"#);
        assert!(OpenAiDecoder::default().data(&sse.line("").unwrap().1).is_err());
        assert!(OpenAiDecoder::default().data(r#"{"choices":[{"delta":{},"error":{"code":502}}]}"#).is_err());
        assert!(OpenAiDecoder::default().finish().is_err(), "nothing arrived");
        for (stop, retry) in [("content_filter", false), ("error", true)] {
            let mut d = OpenAiDecoder::default();
            d.data(&json!({"choices": [{"delta": {}, "finish_reason": stop}]}).to_string()).unwrap();
            assert_eq!(crate::agent::transient(&d.data("[DONE]").unwrap_err()), retry, "{stop}");
        }
        let mut d = AnthropicDecoder::default();
        d.data(r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#).unwrap();
        assert!(crate::agent::transient(&d.finish().unwrap_err()), "cut before its stop reason");
    }

    #[test]
    fn a_refusal_says_why_and_counts_its_tokens() {
        let mut d = AnthropicDecoder { price: Price::anthropic("claude-opus-5-6"), ..Default::default() };
        d.data(r#"{"type":"message_start","message":{"usage":{"input_tokens":1000,"output_tokens":1}}}"#).unwrap();
        let ev = d.data(r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"cyber","explanation":"Not this."}},"usage":{"output_tokens":100}}"#).unwrap();
        assert!(matches!(ev[..], [Chunk::Usage { input: 1000, output: 100, cost: Some(c), .. }] if (c - 0.006).abs() < 1e-9), "{ev:?}");
        let e = d.data(r#"{"type":"message_stop"}"#).unwrap_err();
        assert_eq!(e, "the model declined this request: cyber: Not this.");
        assert!(!crate::agent::transient(&e), "the same model would refuse again");
        // Without details, as the API may send it.
        let mut d = AnthropicDecoder::default();
        d.data(r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":null},"usage":{"output_tokens":1}}"#).unwrap();
        assert_eq!(d.finish().unwrap_err(), "the model declined this request");
    }

    #[test]
    fn every_codec_streams_reasoning_apart_from_the_answer() {
        let think = |t: &str| Chunk::ReasoningDelta(t.into());
        for key in ["reasoning", "reasoning_content"] {
            let got = OpenAiDecoder::default().data(&json!({"choices": [{"delta": {key: "hm", "content": ""}}]}).to_string()).unwrap();
            assert_eq!(got, [think("hm")], "{key}");
        }
        let got = OllamaDecoder::default().line(r#"{"message":{"role":"assistant","content":"","thinking":"hm"},"done":false}"#).unwrap();
        assert_eq!(got, [think("hm")]);
        let mut d = AnthropicDecoder::default();
        let mut ev = vec![];
        for e in [
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "hm"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
        ] {
            ev.extend(d.data(&e.to_string()).unwrap());
        }
        assert_eq!(ev, [think(""), think("hm")], "an empty one first: later models send no text for a while");
    }

    /// The API rejects `temperature` and blank text blocks, and ids with other characters.
    #[test]
    fn anthropic_body_has_nothing_the_api_rejects() {
        let msgs = [
            Msg::User("hi".into(), vec![]),
            Msg::Assistant { text: "\n\n".into(), calls: vec![Call { id: "functions.read:0".into(), name: "read".into(), args_json: "{}".into() }] },
            Msg::ToolResult { id: "functions.read:0".into(), name: "read".into(), content: "x".into(), images: vec![] },
        ];
        let b = anthropic_body("m", "sys", &[], &msgs, 10);
        assert!(b.get("temperature").is_none());
        assert_eq!(b["messages"][1]["content"], json!([{"type": "tool_use", "id": "functions_read_0", "name": "read", "input": {}}]));
        assert_eq!(b["messages"][2]["content"][0]["tool_use_id"], "functions_read_0");
    }

    /// One picture from the user and one from a tool, in every format.
    #[test]
    fn each_format_sends_pictures_its_own_way_and_the_same_every_time() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (Image::save(d.path(), &crate::image::sample(1)).unwrap(), Image::save(d.path(), &crate::image::sample(2)).unwrap());
        let (x, y) = (a.data().unwrap(), b.data().unwrap());
        let call = |id: &str| Call { id: id.into(), name: "read".into(), args_json: "{}".into() };
        let result = |id: &str, images: Vec<Image>| Msg::ToolResult { id: id.into(), name: "read".into(), content: id.into(), images };
        let msgs = vec![
            Msg::User("look".into(), vec![a.clone()]),
            Msg::Assistant { text: String::new(), calls: vec![call("1"), call("2")] },
            result("1", vec![b.clone()]),
            result("2", vec![]),
        ];
        let block = |data: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": data}});
        let an = anthropic_body("m", "s", &[], &msgs, 10);
        assert_eq!(an["messages"][0]["content"], json!([block(x), {"type": "text", "text": "look"}]));
        assert_eq!(an["messages"][2]["content"][0]["content"], json!([{"type": "text", "text": "1"}, block(y)]));
        assert_eq!(an["messages"][2]["content"][1]["content"], "2");

        // A tool's message has only text here: its picture follows after the turn's last result.
        let part = |data: &str| json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{data}")}});
        let note = "The images from the tool results above, in order:";
        let oa = openai_body("m", "s", &[], &msgs, 10);
        assert_eq!(oa["messages"][1], json!({"role": "user", "content": [{"type": "text", "text": "look"}, part(x)]}));
        assert_eq!(oa["messages"].as_array().unwrap()[3..], [
            json!({"role": "tool", "tool_call_id": "1", "content": "1"}),
            json!({"role": "tool", "tool_call_id": "2", "content": "2"}),
            json!({"role": "user", "content": [{"type": "text", "text": note}, part(y)]}),
        ]);
        let ol = ollama_body("m", "s", &[], &msgs, 10, 10);
        assert_eq!(ol["messages"][1], json!({"role": "user", "content": "look", "images": [x]}));
        assert_eq!(ol["messages"][5], json!({"role": "user", "content": note, "images": [y]}));

        // The next turn starts with the same bytes, also from a log read again.
        let again = |i: &Image| Image::open(d.path(), &i.file);
        let more = vec![
            Msg::User("look".into(), vec![again(&a)]),
            msgs[1].clone(),
            result("1", vec![again(&b)]),
            msgs[3].clone(),
            Msg::Assistant { text: "ok".into(), calls: vec![] },
            Msg::User("and now?".into(), vec![]),
        ];
        let start = |b: Value, n: usize| b["messages"].as_array().unwrap()[..n].iter().map(|m| m.to_string()).collect::<String>();
        assert_eq!(start(openai_body("m", "s", &[], &more, 10), 6), start(oa.clone(), 6));
        assert_eq!(start(ollama_body("m", "s", &[], &more, 10, 10), 6), start(ol.clone(), 6));
        assert_eq!(start(anthropic_body("m", "s", &[], &more, 10), 2), start(an.clone(), 2));

        // No blank text block next to a picture, and none of the data in the saved request.
        let only = anthropic_body("m", "s", &[], &[Msg::User(String::new(), vec![a.clone()])], 10);
        assert_eq!(only["messages"][0]["content"].as_array().unwrap().len(), 1);
        for body in [an, oa, ol] {
            let shown = without_images(&body).to_string();
            assert!(!shown.contains(x) && !shown.contains(y) && shown.matches("KB of image data").count() == 2, "{shown}");
        }
    }
}
