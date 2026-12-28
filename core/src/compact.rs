//! Context control (PLAN §4.4). Past 75% of the context window, old tool results are
//! replaced by one-line digests, all at once, so the cache breaks once and the prefix is
//! append-only again. That one break costs more than several later calls save (at 60%, no
//! eval run earned it back), so it waits until a summary would be needed otherwise. Once the model runs a call again whose result was elided, eliding
//! stops for the session: its working set doesn't fit, and eliding would loop. If the
//! context is still past 75%, a summary of the older conversation is written in the background, and it replaces
//! those messages at the next turn (or at once past 90%).
//! Both change only what is sent: the session log keeps every message, and `Compact`
//! events let a resumed session rebuild the same view.

use std::collections::{HashMap, HashSet};

use crate::image::{Image, TOKENS, mention};
use crate::providers::Msg;
use crate::session::Ev;

/// A tool result shorter than this stays: its digest would save little.
const SMALL: usize = 400;
/// Assistant turns whose tool results are never elided.
const KEEP_TURNS: usize = 3;

pub const SUMMARY_SYSTEM: &str = "You compress a coding agent's conversation so the agent can continue with less context. Write a summary under these headings: Goal (the user's request, in their words where wording matters), Instructions (everything the user asked for or ruled out, and preferences they stated), Decisions, Files (each file read or changed, and its state now), Commands (what was run and what it showed, only what still matters), Open work (unfinished todos and the next step). Keep exact paths, names, numbers and error lines. Leave out anything superseded. Plain Markdown, at most 600 words.";

/// How the result of an approved `submit_plan` call starts, and how it does when the user
/// changed the plan: their version follows, up to `</plan>`. `approved_plan` reads both.
pub const APPROVED: &str = "The user approved the plan";
pub const APPROVED_EDITED: &str = "The user approved the plan with changes. Follow this version, not the one you sent:\n\n<plan>\n";

/// What the request shows instead of the full conversation.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Ctx {
    /// Tool results before this message index are sent as digests.
    pub elided: usize,
    /// Messages before this index are replaced by the summary.
    pub summary: Option<(usize, String)>,
}

impl Ctx {
    /// Rebuilds the view a session had from its `Compact` events (indexes count the
    /// messages `session::messages` builds from the same events).
    pub fn from_events(events: &[Ev]) -> Self {
        let mut c = Ctx::default();
        for e in events {
            if let Ev::Compact { kind, upto, summary, .. } = e {
                match (kind.as_str(), summary) {
                    ("summary", Some(s)) => c.summary = Some((*upto, s.clone())),
                    ("elide", _) => c.elided = c.elided.max(*upto),
                    _ => {} // "failed"
                }
            }
        }
        c
    }

    fn start(&self) -> usize {
        self.summary.as_ref().map_or(0, |s| s.0)
    }
}

/// The plan the user approved last in `msgs`, as they approved it.
pub fn approved_plan(msgs: &[Msg]) -> Option<String> {
    let (at, id, content) = msgs.iter().enumerate().rev().find_map(|(i, m)| match m {
        Msg::ToolResult { id, name, content, .. } if name == "submit_plan" && content.starts_with(APPROVED) => Some((i, id, content)),
        _ => None,
    })?;
    if let Some(edited) = content.strip_prefix(APPROVED_EDITED) {
        return Some(edited.rsplit_once("\n</plan>").map_or(edited, |(p, _)| p).into());
    }
    let call = msgs[..at].iter().rev().find_map(|m| match m {
        Msg::Assistant { calls, .. } => calls.iter().find(|c| c.id == *id),
        _ => None,
    })?;
    serde_json::from_str::<serde_json::Value>(&call.args_json).ok()?["plan"].as_str().map(Into::into)
}

/// The messages to send.
pub fn view(msgs: &[Msg], c: &Ctx) -> Vec<Msg> {
    let start = c.start().min(msgs.len());
    let args: HashMap<&str, String> = msgs
        .iter()
        .flat_map(|m| match m {
            Msg::Assistant { calls, .. } => calls.iter().collect(),
            _ => vec![],
        })
        .map(|call| (call.id.as_str(), crate::tools::perm_arg(&call.name, &serde_json::from_str(&call.args_json).unwrap_or_default())))
        .collect();
    // The first message (the task) always goes along verbatim: a summary can lose it.
    let first = match msgs.first() {
        Some(Msg::User(t, i)) if start > 0 => format!("The user's first message, verbatim:\n\n{}{}\n\n", clip(t, 8000), mention(i)),
        _ => String::new(),
    };
    // So does the plan being carried out.
    let plan = approved_plan(&msgs[..start]).map(|p| format!("The plan the user approved, verbatim:\n\n{p}\n\n")).unwrap_or_default();
    let head = c.summary.iter().map(|(_, s)| Msg::User(format!("This session was compacted to save context. {first}{plan}Summary of the conversation so far:\n\n{s}\n\nContinue from here. Re-read a file before editing it."), vec![]));
    head.chain(msgs[start..].iter().enumerate().map(|(i, m)| match m {
        Msg::ToolResult { id, name, content, images } if start + i < c.elided && size(content, images) > SMALL && name != "submit_plan" => {
            Msg::ToolResult { id: id.clone(), name: name.clone(), content: digest(name, args.get(id.as_str()).map_or("", |s| s), content), images: vec![] }
        }
        m => m.clone(),
    }))
    .collect()
}

fn digest(name: &str, arg: &str, content: &str) -> String {
    let first = content.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    format!("[Old result elided to save context: {name}({}) returned {} lines, starting \"{}\". Run it again if you need it.]", clip(arg, 120), content.lines().count(), clip(first.trim(), 100))
}

fn clip(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.into(),
    }
}

/// Characters of a message with pictures, each counted as the text that costs as much.
fn size(text: &str, images: &[Image]) -> usize {
    text.len() + images.len() * TOKENS * 4
}

/// Rough token count of a request: characters / 4.
pub fn estimate(system: &str, msgs: &[Msg]) -> u64 {
    let n: usize = msgs
        .iter()
        .map(|m| match m {
            Msg::User(t, i) => size(t, i),
            Msg::Assistant { text, calls } => text.len() + calls.iter().map(|c| c.args_json.len() + c.name.len()).sum::<usize>(),
            Msg::ToolResult { content, images, .. } => size(content, images),
        })
        .sum();
    ((system.len() + n) / 4) as u64
}

/// Index of the `n`th-from-last assistant message, if there are that many after `from`.
fn nth_last_assistant(msgs: &[Msg], n: usize, from: usize) -> Option<usize> {
    msgs.iter().enumerate().skip(from).rev().filter(|(_, m)| matches!(m, Msg::Assistant { .. })).nth(n.saturating_sub(1)).map(|(i, _)| i)
}

/// The model ran a call again whose result was elided.
pub fn refetched(msgs: &[Msg], c: &Ctx) -> bool {
    let to = c.elided.min(msgs.len());
    let calls = |ms: &[Msg]| -> Vec<(String, String)> {
        ms.iter()
            .flat_map(|m| match m {
                Msg::Assistant { calls, .. } => calls.iter().map(|c| (c.name.clone(), c.args_json.clone())).collect(),
                _ => vec![],
            })
            .collect()
    };
    let old: HashSet<_> = calls(&msgs[c.start().min(to)..to]).into_iter().collect();
    calls(&msgs[to..]).iter().any(|k| old.contains(k))
}

/// Where to elide up to, when that would free at least `min_tokens`.
pub fn elide_point(msgs: &[Msg], c: &Ctx, min_tokens: u64) -> Option<usize> {
    let from = c.elided.max(c.start());
    let to = nth_last_assistant(msgs, KEEP_TURNS, from)?;
    let freed: usize = msgs[from..to]
        .iter()
        .map(|m| match m {
            Msg::ToolResult { name, content, images, .. } if size(content, images) > SMALL && name != "submit_plan" => size(content, images),
            _ => 0,
        })
        .sum();
    ((freed / 4) as u64 >= min_tokens).then_some(to)
}

/// Where a summary would end: before the last `keep` assistant turns, when that folds in
/// at least `min_tokens` since the current summary (so summaries don't follow each other
/// turn after turn). Always an assistant message, so no tool result is cut from its call.
pub fn summary_point(msgs: &[Msg], c: &Ctx, keep: usize, min_tokens: u64) -> Option<usize> {
    nth_last_assistant(msgs, keep, c.start()).filter(|&i| i >= c.start() + 2 && estimate("", &msgs[c.start()..i]) >= min_tokens)
}

/// The summarizer's message: the transcript, fenced, so the model writes a summary
/// instead of carrying on the conversation (a free model did, live).
pub fn summary_request(transcript: &str, focus: &str) -> String {
    let focus = if focus.is_empty() { String::new() } else { format!(" The user asks it to focus on: {focus}.") };
    format!("<transcript>\n{transcript}</transcript>\n\nWrite the summary of the transcript above now, under the headings.{focus} You are not the agent in it: do not continue the conversation, answer its last message, or call tools.")
}

/// A reply that skipped the headings answered the transcript instead of summarizing it.
pub fn is_summary(s: &str) -> bool {
    s.to_lowercase().contains("goal")
}

/// The conversation before `cut`, as the summarizer reads it.
pub fn transcript(msgs: &[Msg], c: &Ctx, cut: usize) -> String {
    let mut out = String::new();
    for m in view(&msgs[..cut], c) {
        match m {
            Msg::User(t, i) => out.push_str(&format!("USER:\n{}{}\n\n", clip(&t, 6000), mention(&i))),
            Msg::Assistant { text, calls } => {
                out.push_str(&format!("ASSISTANT:\n{}\n", clip(&text, 3000)));
                for call in calls {
                    out.push_str(&format!("[called {}({})]\n", call.name, clip(&call.args_json, 400)));
                }
                out.push('\n');
            }
            Msg::ToolResult { name, content, images, .. } => out.push_str(&format!("TOOL RESULT ({name}):\n{}{}\n\n", clip(&content, 2500), mention(&images))),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Call;

    fn turn(i: usize, big: bool) -> Vec<Msg> {
        let id = format!("c{i}");
        vec![
            Msg::Assistant { text: String::new(), calls: vec![Call { id: id.clone(), name: "read".into(), args_json: format!(r#"{{"path":"f{i}.py"}}"#) }] },
            Msg::ToolResult { id, name: "read".into(), content: if big { "line\n".repeat(200) } else { "ok".into() }, images: vec![] },
        ]
    }

    #[test]
    fn elides_old_results_keeps_recent_and_summarizes_at_assistant_boundaries() {
        let mut msgs = vec![Msg::User("fix it".into(), vec![])];
        for i in 0..6 {
            msgs.extend(turn(i, i != 1));
        }
        let c = Ctx::default();
        // Six turns, the last three kept: turns 0..3 are elidable, turn 1 is small.
        let to = elide_point(&msgs, &c, 100).unwrap();
        assert_eq!(to, 7, "elides up to the third-last assistant message");
        assert!(elide_point(&msgs, &c, 10_000).is_none(), "not worth it below the minimum");
        let c = Ctx { elided: to, summary: None };
        let v = view(&msgs, &c);
        assert_eq!(v.len(), msgs.len());
        let Msg::ToolResult { content, .. } = &v[2] else { panic!() };
        assert!(content.starts_with("[Old result elided") && content.contains("read(f0.py)") && content.contains("200 lines"), "{content}");
        let Msg::ToolResult { content, .. } = &v[4] else { panic!() };
        assert_eq!(content, "ok", "small results stay");
        let Msg::ToolResult { content, .. } = &v[8] else { panic!() };
        assert_eq!(content.lines().count(), 200, "recent results stay");
        assert!(elide_point(&msgs, &c, 1).is_none(), "nothing new to elide");
        assert!(!refetched(&msgs, &c));
        let mut again = msgs.clone();
        again.extend(turn(0, true));
        assert!(refetched(&again, &c), "f0.py read again after its result was elided");

        assert!(summary_point(&msgs, &c, 2, 10_000).is_none(), "too little to fold in");
        let cut = summary_point(&msgs, &c, 2, 100).unwrap();
        assert!(matches!(msgs[cut], Msg::Assistant { .. }) && cut == 9);
        let t = transcript(&msgs, &c, cut);
        assert!(t.starts_with("USER:\nfix it") && t.contains("[called read(") && !t.contains("f4.py"));
        let c = Ctx { elided: to, summary: Some((cut, "S".into())) };
        let v = view(&msgs, &c);
        assert_eq!(v.len(), 1 + msgs.len() - cut);
        assert!(matches!(&v[0], Msg::User(t, _) if t.contains("compacted") && t.contains("verbatim:\n\nfix it\n\n") && t.contains("\n\nS\n\n")));
        assert!(matches!(v[1], Msg::Assistant { .. }));
        assert!(summary_point(&msgs, &c, 2, 0).is_none(), "too little new since the last summary");
        assert!(summary_request("T", "").starts_with("<transcript>\nT</transcript>") && is_summary("## Goal\nx") && !is_summary("I'll read b.py next."));

        // Old pictures count and go like long results; the user's stay until the summary.
        let d = tempfile::tempdir().unwrap();
        let image = || vec![Image::save(d.path(), &crate::image::sample(9)).unwrap()];
        let mut seen = msgs.clone();
        seen[0] = Msg::User("fix it".into(), image());
        let Msg::ToolResult { images, .. } = &mut seen[4] else { panic!() };
        *images = image();
        assert_eq!(estimate("", &seen) - estimate("", &msgs), 2 * TOKENS as u64);
        assert!(elide_point(&seen, &Ctx::default(), 2000).is_some());
        let count = |c: &Ctx| view(&seen, c).iter().map(crate::image::count).sum::<usize>();
        assert_eq!((count(&Ctx::default()), count(&Ctx { elided: to, summary: None }), count(&c)), (2, 1, 0));
        assert!(matches!(&view(&seen, &c)[0], Msg::User(t, _) if t.contains("fix it\n[1 image, not shown here]")));

        // An approved plan goes along verbatim, in the user's version, and is never elided.
        let plan = |content: String| {
            let args_json = serde_json::json!({"plan": "# Plan\n1. a.rs"}).to_string();
            let call = Msg::Assistant { text: String::new(), calls: vec![Call { id: "p".into(), name: "submit_plan".into(), args_json }] };
            let mut m = vec![Msg::User("fix it".into(), vec![]), call, Msg::ToolResult { id: "p".into(), name: "submit_plan".into(), content, images: vec![] }];
            m.extend((0..4).flat_map(|i| turn(i, true)));
            m
        };
        let edited = format!("# Mine\n{}", "2. b.rs\n".repeat(100));
        for (content, want) in [
            (format!("{APPROVED}."), Some("# Plan\n1. a.rs")),
            (format!("{APPROVED_EDITED}{edited}\n</plan>\n\nGo on."), Some(edited.as_str())),
            ("The user wants changes".to_string(), None),
        ] {
            let msgs = plan(content.clone());
            assert_eq!(approved_plan(&msgs).as_deref(), want);
            assert!(matches!(&view(&msgs, &Ctx { elided: 5, summary: None })[2], Msg::ToolResult { content: c, .. } if *c == content));
            let Msg::User(head, _) = &view(&msgs, &Ctx { elided: 0, summary: Some((5, "S".into())) })[0] else { panic!() };
            match want {
                Some(p) => assert!(head.contains(&format!("approved, verbatim:\n\n{p}\n\nSummary")), "{head}"),
                None => assert!(!head.contains("approved"), "{head}"),
            }
        }

        let evs = vec![
            Ev::Compact { kind: "elide".into(), upto: to, before: 0, after: 0, cost: None, summary: None },
            Ev::Compact { kind: "summary".into(), upto: cut, before: 0, after: 0, cost: None, summary: Some("S".into()) },
        ];
        assert_eq!(Ctx::from_events(&evs), c);
    }
}
