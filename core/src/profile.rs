//! Profiles (PLAN §5): shipped harness setups, chosen per session.
//!
//! - `telar` (default): every tool, skills, subagents and MCP servers.
//! - `minimal`: pi-style, four tools and a short prompt, for small local models.
//! - `claude-like`: Claude Code's tool names and argument shapes, CLAUDE.md first.
//! - `codex-like`: `apply_patch` instead of `edit` and `write`, AGENTS.md only.
//!
//! Tools keep Telar's names inside: the session log, permission rules, hooks and the
//! app see `edit`, never `Edit`. Only what the model sees is renamed, on the way out
//! and back in.
// ponytail: four built-in profiles; read user profiles from ~/.config/telar/profiles
// when someone wants their own.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::borrow::Cow;

use crate::providers::{Call, Msg, Tool};
use crate::tree::{claude_name, telar_name};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    #[default]
    Telar,
    Minimal,
    ClaudeLike,
    CodexLike,
}

pub const ALL: [Profile; 4] = [Profile::Telar, Profile::Minimal, Profile::ClaudeLike, Profile::CodexLike];

impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Profile::Telar => "telar",
            Profile::Minimal => "minimal",
            Profile::ClaudeLike => "claude-like",
            Profile::CodexLike => "codex-like",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match ALL.iter().find(|p| p.name() == s) {
            Some(p) => Ok(*p),
            None => bail!("no profile {s:?}; profiles: {}", ALL.map(|p| p.name()).join(", ")),
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Profile::Telar => "Every tool, skills, subagents and MCP servers",
            Profile::Minimal => "Four tools and a short prompt, for small local models",
            Profile::ClaudeLike => "Claude Code's tool names, CLAUDE.md first",
            Profile::CodexLike => "apply_patch for edits, AGENTS.md only",
        }
    }

    /// Replaces the built-in instructions (a tree's `system.md` still wins).
    pub fn system(self) -> Option<&'static str> {
        match self {
            Profile::Telar => None,
            Profile::Minimal => Some(include_str!("../profiles/minimal.md")),
            Profile::ClaudeLike => Some(include_str!("../profiles/claude-like.md")),
            Profile::CodexLike => Some(include_str!("../profiles/codex-like.md")),
        }
    }

    /// The only tools the session gets, or None for all of them.
    pub fn tools(self) -> Option<Vec<String>> {
        (self == Profile::Minimal).then(|| ["read", "write", "edit", "bash"].map(String::from).to_vec())
    }

    /// Skills, subagents and MCP servers. Their lists cost prompt tokens a small model can't spare.
    pub fn extras(self) -> bool {
        self != Profile::Minimal
    }

    /// `apply_patch` replaces `edit` and `write`.
    pub fn patch(self) -> bool {
        self == Profile::CodexLike
    }

    /// Project instruction files, first found wins.
    pub fn instructions(self) -> &'static [&'static str] {
        match self {
            Profile::ClaudeLike => &["CLAUDE.md", "AGENTS.md"],
            Profile::CodexLike => &["AGENTS.md"],
            _ => &["AGENTS.md", "CLAUDE.md"],
        }
    }

    /// The tools and conversation as the model sees them.
    pub fn outgoing<'a>(self, defs: &'a [Tool], msgs: &'a [Msg]) -> (Cow<'a, [Tool]>, Cow<'a, [Msg]>) {
        if self != Profile::ClaudeLike {
            return (Cow::Borrowed(defs), Cow::Borrowed(msgs));
        }
        let defs = defs.iter().map(claude_tool).collect();
        let msgs = msgs
            .iter()
            .map(|m| match m {
                Msg::Assistant { text, calls } => Msg::Assistant { text: text.clone(), calls: calls.iter().map(|c| rename(c, claude_name(&c.name), claude_args)).collect() },
                Msg::ToolResult { id, name, content, images } => Msg::ToolResult { id: id.clone(), name: claude_name(name).into(), content: content.clone(), images: images.clone() },
                m => m.clone(),
            })
            .collect();
        (Cow::Owned(defs), Cow::Owned(msgs))
    }

    /// A call from the model, in Telar's names.
    pub fn incoming(self, c: Call) -> Call {
        if self != Profile::ClaudeLike {
            return c;
        }
        rename(&c, telar_name(&c.name), telar_args)
    }
}

/// Argument names that differ: (Telar tool, Telar name, Claude Code name).
const ARGS: &[(&str, &str, &str)] = &[
    ("read", "path", "file_path"),
    ("write", "path", "file_path"),
    ("edit", "path", "file_path"),
    ("bash", "background", "run_in_background"),
    ("bash_output", "id", "bash_id"),
    ("grep", "ignore_case", "-i"),
    ("todo", "items", "todos"),
];

fn rename(c: &Call, name: &str, args: fn(&str, Value) -> Value) -> Call {
    let a = serde_json::from_str(&c.args_json).unwrap_or_else(|_| json!({}));
    Call { id: c.id.clone(), name: name.into(), args_json: args(telar_name(&c.name), a).to_string() }
}

fn swap(a: &mut Value, from: &str, to: &str) {
    if let Some(v) = a.as_object_mut().and_then(|o| o.remove(from)) {
        a[to] = v;
    }
}

fn claude_args(tool: &str, mut a: Value) -> Value {
    for (t, ours, theirs) in ARGS {
        if *t == tool {
            swap(&mut a, ours, theirs);
        }
    }
    if let Some(s) = a.as_object_mut().and_then(|o| o.remove("timeout_s")) {
        a["timeout"] = json!(s.as_u64().unwrap_or(120) * 1000);
    }
    if let Some(items) = a.get_mut("todos").and_then(|v| v.as_array_mut()) {
        for it in items {
            let text = it["text"].take();
            it["activeForm"] = text.clone();
            it["content"] = text;
            it.as_object_mut().map(|o| o.remove("text"));
            if it["status"] == "done" {
                it["status"] = json!("completed");
            }
        }
    }
    a
}

fn telar_args(tool: &str, mut a: Value) -> Value {
    for (t, ours, theirs) in ARGS {
        if *t == tool {
            swap(&mut a, theirs, ours);
        }
    }
    if tool == "bash" {
        if let Some(ms) = a.as_object_mut().and_then(|o| o.remove("timeout")) {
            a["timeout_s"] = json!(ms.as_u64().unwrap_or(120_000).div_ceil(1000));
        }
    }
    if let Some(items) = a.get_mut("items").and_then(|v| v.as_array_mut()) {
        for it in items {
            if let Some(o) = it.as_object_mut() {
                let text = o.remove("content").unwrap_or_default();
                o.remove("activeForm");
                o.insert("text".into(), text);
                if o.get("status").is_some_and(|s| s == "completed") {
                    o.insert("status".into(), json!("done"));
                }
            }
        }
    }
    a
}

/// A tool definition with Claude Code's name and argument names.
fn claude_tool(t: &Tool) -> Tool {
    let mut schema = t.schema.clone();
    for (tool, ours, theirs) in ARGS {
        if *tool != t.name {
            continue;
        }
        swap(&mut schema["properties"], ours, theirs);
        if let Some(req) = schema["required"].as_array_mut() {
            for r in req.iter_mut().filter(|r| *r == ours) {
                *r = json!(theirs);
            }
        }
    }
    if t.name == "bash" {
        swap(&mut schema["properties"], "timeout_s", "timeout");
        schema["properties"]["timeout"] = json!({"type": "integer", "description": "Milliseconds. Default 120000, max 1800000."});
    }
    if t.name == "todo" {
        schema["properties"]["todos"]["items"] = json!({
            "type": "object", "required": ["content", "status", "activeForm"],
            "properties": {"content": {"type": "string"}, "activeForm": {"type": "string"}, "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}}
        });
    }
    Tool { name: claude_name(&t.name).into(), description: t.description.clone(), schema }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_like_renames_out_and_back() {
        let p = Profile::ClaudeLike;
        let defs = crate::tools::defs();
        let (out, _) = p.outgoing(&defs, &[]);
        let read = out.iter().find(|t| t.name == "Read").unwrap();
        assert_eq!(read.schema["required"], json!(["file_path"]));
        assert!(out.iter().any(|t| t.name == "TodoWrite" && t.schema["properties"]["todos"].is_object()));

        let back = p.incoming(Call { id: "1".into(), name: "TodoWrite".into(), args_json: r#"{"todos":[{"content":"a","activeForm":"doing a","status":"completed"}]}"#.into() });
        assert_eq!((back.name.as_str(), serde_json::from_str::<Value>(&back.args_json).unwrap()), ("todo", json!({"items": [{"text": "a", "status": "done"}]})));
        let bash = p.incoming(Call { id: "2".into(), name: "Bash".into(), args_json: r#"{"command":"ls","timeout":5000,"run_in_background":true}"#.into() });
        assert_eq!(serde_json::from_str::<Value>(&bash.args_json).unwrap(), json!({"command": "ls", "timeout_s": 5, "background": true}));

        // History goes out in Claude's shape again.
        let msgs = [Msg::Assistant { text: String::new(), calls: vec![Call { id: "3".into(), name: "edit".into(), args_json: r#"{"path":"a","old_string":"x","new_string":"y"}"#.into() }] }];
        let (_, out) = p.outgoing(&[], &msgs);
        let Msg::Assistant { calls, .. } = &out[0] else { panic!() };
        assert_eq!((calls[0].name.as_str(), serde_json::from_str::<Value>(&calls[0].args_json).unwrap()["file_path"].as_str()), ("Edit", Some("a")));
        assert!(matches!(Profile::Telar.outgoing(&defs, &msgs), (Cow::Borrowed(_), Cow::Borrowed(_))));
    }
}
