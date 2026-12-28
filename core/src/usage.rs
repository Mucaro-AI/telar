//! What sessions used: tokens and cost by day, model and project, from the session logs.
//!
//! A resumed or forked session's log begins with a copy of the conversation it goes on
//! from. That copy comes before the log's first `status` event, and nothing a session
//! spends does, so everything earlier is skipped and each cost counts once.
// ponytail: events carry no time, so a session counts on the day it started, and what a
// subagent used counts under its session's model. Both need new fields in the log.

use anyhow::Result;
use jiff::civil::Date;
use jiff::{Span, Timestamp, tz::TimeZone};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;

use crate::session::Ev;

#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Sum {
    /// All input tokens, those read from the provider's cache included.
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// In dollars, as far as providers report it.
    pub cost: f64,
    /// Tokens (of `input` and `output`) whose provider named no price. Local models are free.
    pub unpriced: u64,
}

impl Sum {
    fn add(&mut self, o: &Sum) {
        self.input += o.input;
        self.cached += o.cached;
        self.output += o.output;
        self.cost += o.cost;
        self.unpriced += o.unpriced;
    }

    fn is_empty(&self) -> bool {
        self.input + self.output == 0 && self.cost == 0.0
    }
}

#[derive(Serialize, Debug, Default, PartialEq)]
pub struct Row {
    pub name: String,
    pub sessions: u32,
    #[serde(flatten)]
    pub sum: Sum,
}

#[derive(Serialize, Debug)]
pub struct Day {
    /// Local date, `2026-12-28`.
    pub date: String,
    pub models: BTreeMap<String, Sum>,
}

#[derive(Serialize, Debug, Default)]
pub struct Report {
    /// Every day of the period, oldest first, those without use included.
    pub days: Vec<Day>,
    /// Most expensive first, then by tokens.
    pub models: Vec<Row>,
    pub projects: Vec<Row>,
    pub total: Sum,
    pub sessions: u32,
}

/// Usage of the last `days` days, today included, from the sessions under `data`.
pub fn report(data: &Path, days: u32) -> Result<Report> {
    report_until(data, days, Timestamp::now(), &TimeZone::system())
}

fn report_until(data: &Path, days: u32, now: Timestamp, tz: &TimeZone) -> Result<Report> {
    let today = tz.to_datetime(now).date();
    let first = today.checked_sub(Span::new().try_days(days.max(1) - 1)?)?;
    let mut by_day: BTreeMap<Date, BTreeMap<String, Sum>> = first.series(Span::new().days(1)).take_while(|d| *d <= today).map(|d| (d, BTreeMap::new())).collect();
    let (mut models, mut projects) = (BTreeMap::<String, Row>::new(), BTreeMap::<String, Row>::new());
    let mut r = Report::default();
    // Deleted sessions too: what they used stays used.
    for e in ["sessions", "trash"].iter().filter_map(|d| std::fs::read_dir(data.join(d)).ok()).flatten().filter_map(|e| e.ok()) {
        let Some(day) = day_of(&e.file_name().to_string_lossy(), tz) else { continue };
        let Some(on) = by_day.get_mut(&day) else { continue };
        let Some((project, used)) = session(&e.path().join("events.jsonl")) else { continue };
        r.sessions += 1;
        let mut whole = Sum::default();
        for (model, sum) in used {
            on.entry(model.clone()).or_default().add(&sum);
            let m = models.entry(model).or_default();
            m.sessions += 1;
            m.sum.add(&sum);
            whole.add(&sum);
        }
        let p = projects.entry(project).or_default();
        p.sessions += 1;
        p.sum.add(&whole);
        r.total.add(&whole);
    }
    r.days = by_day.into_iter().map(|(d, models)| Day { date: d.to_string(), models }).collect();
    let rows = |m: BTreeMap<String, Row>| {
        let mut v: Vec<Row> = m.into_iter().map(|(name, r)| Row { name, ..r }).collect();
        v.sort_by(|a, b| b.sum.cost.total_cmp(&a.sum.cost).then((b.sum.input + b.sum.output).cmp(&(a.sum.input + a.sum.output))));
        v
    };
    (r.models, r.projects) = (rows(models), rows(projects));
    Ok(r)
}

/// The day a session started: its id begins with the time in hexadecimal milliseconds.
fn day_of(id: &str, tz: &TimeZone) -> Option<Date> {
    let ms = i64::from_str_radix(id.get(..id.len().checked_sub(4)?)?, 16).ok()?;
    Some(tz.to_datetime(Timestamp::from_millisecond(ms).ok()?).date())
}

/// One session's project and use by model; None if it used nothing. Most of a log is
/// messages and tool output, so lines are read one at a time and only those that can hold
/// a number are parsed. A quote inside a string is escaped, so text can't look like one.
fn session(log: &Path) -> Option<(String, BTreeMap<String, Sum>)> {
    let mut f = BufReader::with_capacity(1 << 16, std::fs::File::open(log).ok()?);
    let (mut project, mut model) = (String::new(), String::new());
    let mut used = BTreeMap::<String, Sum>::new();
    // What the events so far add up to, to compare with the totals in `done`.
    let mut seen = Sum::default();
    let (mut own, mut context) = (false, 0);
    let mut buf = vec![];
    loop {
        buf.clear();
        if f.read_until(b'\n', &mut buf).ok()? == 0 {
            break;
        }
        let line = buf.as_slice();
        let is = |kind: &str| line.strip_prefix(b"{\"type\":\"").is_some_and(|r| r.starts_with(kind.as_bytes()) && r.get(kind.len()) == Some(&b'"'));
        own |= is("status");
        let nested = is("subagent") && ["usage", "compact"].iter().any(|k| {
            let k = format!("\"ev\":{{\"type\":\"{k}\"");
            line.windows(k.len()).any(|w| w == k.as_bytes())
        });
        if !(is("session_start") || own && (nested || ["usage", "compact", "done", "fallback", "title"].iter().any(|k| is(k)))) {
            continue;
        }
        let Ok(ev) = serde_json::from_slice::<Ev>(line) else { continue };
        let ev = if let Ev::Subagent { ev, .. } = ev { *ev } else { ev };
        // Local models cost nothing, so a missing price is not a gap.
        let is_local = |m: &str| ["ollama/", "llamacpp/"].iter().any(|p| m.starts_with(p));
        let local = is_local(&model);
        let sum = match ev {
            Ev::SessionStart { model: m, cwd, repo, .. } => {
                (model, project) = (m, repo.unwrap_or(cwd)); // a worktree counts under its project
                continue;
            }
            Ev::Fallback { to, .. } => {
                model = to;
                continue;
            }
            Ev::Usage { mut input, cached, output, cost } => {
                // An outside agent reports its context's size, not new tokens; as in the
                // session's own totals, only its growth counts.
                if model.starts_with("acp/") {
                    let size = input;
                    input = size.saturating_sub(context);
                    context = context.max(size);
                }
                Sum { input, cached, output, cost: cost.unwrap_or(0.0), unpriced: if cost.is_none() && !local { input + output } else { 0 } }
            }
            // The small model named the session: counted under that model.
            Ev::Title { model: small, input, cached, output, cost, .. } => {
                let sum = Sum { input, cached, output, cost: cost.unwrap_or(0.0), unpriced: if cost.is_none() && !is_local(&small) { input + output } else { 0 } };
                seen.add(&sum);
                used.entry(small).or_default().add(&sum);
                continue;
            }
            // A summary's tokens are only in the totals; its cost is here too.
            Ev::Compact { cost: Some(cost), .. } => Sum { cost, ..Default::default() },
            // The totals also hold calls without an event of their own (auto mode's critic).
            Ev::Done { input, cached, output, cost, .. } => {
                let (input, output) = (input.saturating_sub(seen.input), output.saturating_sub(seen.output));
                let rest = cost - seen.cost;
                Sum { input, cached: cached.saturating_sub(seen.cached), output, cost: if rest > 1e-9 { rest } else { 0.0 }, unpriced: if seen.unpriced > 0 { input + output } else { 0 } }
            }
            _ => continue,
        };
        seen.add(&sum);
        used.entry(model.clone()).or_default().add(&sum);
    }
    used.retain(|_, s| !s.is_empty());
    (!used.is_empty()).then_some((project, used))
}

/// `12345` as `12.3k`.
fn short(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

impl Report {
    /// The report as `telar usage` prints it.
    pub fn text(&self) -> String {
        let n = self.days.len();
        let period = if n == 1 { "today".into() } else { format!("in the last {n} days") };
        if self.sessions == 0 {
            return format!("No usage {period}.");
        }
        let top = format!("{} session{} {period}", self.sessions, if self.sessions == 1 { "" } else { "s" });
        let wide = self.models.iter().chain(&self.projects).map(|r| r.name.chars().count()).max().unwrap_or(0).max(44);
        let line = |name: &str, s: &Sum| {
            let share = if s.input > 0 { 100.0 * s.cached as f64 / s.input as f64 } else { 0.0 };
            // Nothing priced: a cost of zero would read as free.
            let cost = if s.unpriced > 0 && s.cost == 0.0 { "?".into() } else { format!("${:.4}{}", s.cost, if s.unpriced > 0 { "+" } else { "" }) };
            format!("{name:<wide$} {cost:>11} {:>8} in {share:>4.0}% cached {:>8} out\n", short(s.input), short(s.output))
        };
        let mut out = line(&top, &self.total);
        out.push_str("\nBy day\n");
        for d in self.days.iter().filter(|d| !d.models.is_empty()) {
            let mut s = Sum::default();
            d.models.values().for_each(|m| s.add(m));
            out.push_str(&line(&d.date, &s));
        }
        for (title, rows) in [("By model", &self.models), ("By project", &self.projects)] {
            out.push_str(&format!("\n{title}\n"));
            rows.iter().for_each(|r| out.push_str(&line(&r.name, &r.sum)));
        }
        if self.total.unpriced > 0 {
            out.push_str(&format!("\n? and +: the provider named no price for {} tokens, so the real cost is higher.\n", short(self.total.unpriced)));
        }
        out.trim_end().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn log(data: &Path, at: &str, events: &[Value]) {
        let ms = at.parse::<Timestamp>().unwrap().as_millisecond();
        let dir = (0..).map(|n| data.join(format!("sessions/{ms:x}{n:04x}"))).find(|d| !d.exists()).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        // As sessions write them, with `type` first.
        let lines: Vec<String> = events.iter().map(|e| serde_json::to_string(&serde_json::from_value::<Ev>(e.clone()).unwrap()).unwrap()).collect();
        std::fs::write(dir.join("events.jsonl"), lines.join("\n") + "\n").unwrap();
    }

    fn start(model: &str, cwd: &str) -> Value {
        json!({"type": "session_start", "session": "s", "model": model, "cwd": cwd, "mode": "ask", "trusted": false, "from": null})
    }

    fn usage(input: u64, cached: u64, output: u64, cost: Option<f64>) -> Value {
        json!({"type": "usage", "input": input, "cached": cached, "output": output, "cost": cost})
    }

    fn done(input: u64, cached: u64, output: u64, cost: f64) -> Value {
        json!({"type": "done", "reason": "done", "turns": 1, "input": input, "cached": cached, "output": output, "cost": cost})
    }

    #[test]
    fn each_cost_counts_once_on_its_day_model_and_project() {
        let d = tempfile::tempdir().unwrap();
        let working = json!({"type": "status", "state": "working"});
        let compact = json!({"type": "compact", "kind": "summary", "upto": 2, "before": 9, "after": 1, "cost": 0.25, "summary": "s"});
        let sub = |id: &str, ev: &Value| json!({"type": "subagent", "id": id, "agent": "a", "ev": ev});
        // Two subagents at once (whose own `done`s are part of the session's), a summary of 40 + 5 tokens and a
        // critic call for 0.5 that only the totals show. Text that looks like an event isn't one.
        log(d.path(), "2026-03-02T12:00:00Z", &[
            start("openrouter/a", "/w/one"), working.clone(),
            usage(100, 60, 10, Some(1.0)),
            json!({"type": "user", "text": "{\"type\":\"usage\",\"input\":7}"}),
            sub("1", &usage(20, 0, 2, Some(0.25))), sub("2", &usage(20, 0, 2, Some(0.125))), sub("1", &usage(10, 0, 1, Some(0.125))),
            sub("2", &done(20, 0, 2, 0.125)), sub("1", &done(30, 0, 3, 0.375)),
            compact.clone(),
            done(200, 60, 20, 2.25),
        ]);
        // Resumed the next day: the copied summary doesn't cost again. Then the model failed over.
        log(d.path(), "2026-03-03T12:00:00Z", &[
            start("openrouter/a", "/w/one"), compact, working.clone(),
            usage(10, 0, 1, Some(0.125)), done(10, 0, 1, 0.125),
            json!({"type": "fallback", "from": "openrouter/a", "to": "anthropic/b", "error": "down"}),
            usage(20, 0, 2, None), done(30, 0, 3, 0.125),
        ]);
        // An outside agent reports its context size; a local model has no price and is free.
        log(d.path(), "2026-03-03T13:00:00Z", &[start("acp/x", "/w/two"), working.clone(), usage(100, 0, 0, Some(0.5)), usage(130, 0, 0, Some(0.5)), done(130, 0, 0, 1.0)]);
        log(d.path(), "2026-03-03T14:00:00Z", &[start("ollama/q", "/w/two"), working.clone(), usage(5, 0, 1, None),
            // Named by a small model, which the next run's totals hold too.
            json!({"type": "title", "title": "T", "model": "openrouter/s", "input": 30, "cached": 0, "output": 3, "cost": 0.25}), done(35, 0, 4, 0.25)]);
        // Outside the period, and one that never called a model.
        log(d.path(), "2026-02-20T12:00:00Z", &[start("openrouter/a", "/w/one"), working.clone(), usage(1, 0, 1, Some(9.0))]);
        log(d.path(), "2026-03-03T15:00:00Z", &[start("openrouter/a", "/w/three")]);

        let now = "2026-03-03T18:00:00Z".parse::<Timestamp>().unwrap();
        let r = report_until(d.path(), 3, now, &TimeZone::UTC).unwrap();
        // Deleting sessions, here one that was resumed and stays, changes nothing.
        std::fs::create_dir(d.path().join("trash")).unwrap();
        let first = std::fs::read_dir(d.path().join("sessions")).unwrap().map(|e| e.unwrap().path()).filter(|p| day_of(&p.file_name().unwrap().to_string_lossy(), &TimeZone::UTC).unwrap().day() == 2).next().unwrap();
        std::fs::rename(&first, d.path().join("trash").join(first.file_name().unwrap())).unwrap();
        assert_eq!(format!("{:?}", report_until(d.path(), 3, now, &TimeZone::UTC).unwrap()), format!("{r:?}"));
        assert_eq!(r.days.iter().map(|d| d.date.as_str()).collect::<Vec<_>>(), ["2026-03-01", "2026-03-02", "2026-03-03"]);
        assert!(r.days[0].models.is_empty());
        assert_eq!(r.days[1].models["openrouter/a"], Sum { input: 200, cached: 60, output: 20, cost: 2.25, unpriced: 0 });
        assert_eq!(r.days[2].models["openrouter/a"], Sum { input: 10, cached: 0, output: 1, cost: 0.125, unpriced: 0 });
        assert_eq!(r.days[2].models["anthropic/b"], Sum { input: 20, cached: 0, output: 2, cost: 0.0, unpriced: 22 });
        assert_eq!(r.days[2].models["acp/x"], Sum { input: 130, cost: 1.0, ..Default::default() });
        assert_eq!(r.days[2].models["openrouter/s"], Sum { input: 30, output: 3, cost: 0.25, ..Default::default() });
        assert_eq!(r.days[2].models["ollama/q"], Sum { input: 5, output: 1, ..Default::default() });
        assert_eq!(r.models.iter().map(|m| (m.name.as_str(), m.sessions)).collect::<Vec<_>>(), [("openrouter/a", 2), ("acp/x", 1), ("openrouter/s", 1), ("anthropic/b", 1), ("ollama/q", 1)]);
        assert_eq!(r.projects.iter().map(|p| (p.name.as_str(), p.sessions, p.sum.cost)).collect::<Vec<_>>(), [("/w/one", 2, 2.375), ("/w/two", 2, 1.25)]);
        assert_eq!((r.sessions, r.total.cost, r.total.unpriced), (4, 3.625, 22));
        let text = r.text();
        assert!(text.contains("4 sessions in the last 3 days") && text.contains("no price for 22 tokens"), "{text}");
        let mut long = report_until(d.path(), 3, now, &TimeZone::UTC).unwrap();
        long.models[0].name = "openrouter/".to_string() + &"x".repeat(60);
        let ends: std::collections::HashSet<usize> = long.text().lines().filter(|l| l.ends_with(" out")).map(|l| l.chars().count()).collect();
        assert_eq!(ends.len(), 1, "{}", long.text());
        assert_eq!(report_until(&d.path().join("none"), 1, now, &TimeZone::UTC).unwrap().text(), "No usage today.");
    }
}
