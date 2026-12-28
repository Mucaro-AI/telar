//! Eval runner (PLAN §8 phase 1, GAPS 1.4). Two task layouts:
//!
//! ```text
//! <task>/task.toml   prompt, graders, max_turns, timeout_s (see Spec)
//! <task>/repo/       copied into a fresh work folder the agent runs in
//! <task>/hidden/     copied in after the run, before `check` (hidden tests)
//! ```
//!
//! or a Terminal-Bench 2 (Harbor) task: `instruction.md`, `task.toml` with
//! `[environment] docker_image`, and `tests/test.sh`, which writes 1 to
//! /logs/verifier/reward.txt on success. Those run in a container (podman or docker):
//! the image's working folder is copied out and bind-mounted back, so file tools work
//! on the host copy, and the tests run in the same container afterwards.
//!
//! Each attempt is one `telar run --json` subprocess per prompt (follow-ups resume the
//! session), so evals exercise the same headless contract CI and harness2 use. Results
//! append to `<out>/results.jsonl`, keyed by task, run, model and a fingerprint of the
//! task folder, so an interrupted eval resumes and an edited task runs again.
//!
//! Local tasks run in full mode inside the bubblewrap sandbox, with the task set and all
//! results hidden: unsandboxed, an agent went looking and read a task's hidden tests.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::AsyncBufReadExt;

use crate::providers::Provider;
use crate::session::Ev;
use crate::workspace::{Workspace, container_cli};

#[derive(Deserialize, Default)]
pub struct Spec {
    pub prompt: String,
    /// Command run in the work folder after the run; exit 0 passes.
    pub check: Option<String>,
    /// Regex the final assistant message must match.
    pub expect: Option<String>,
    /// LLM-graded criteria; the weighted share met must reach `rubric_pass` (default 0.7).
    #[serde(default)]
    pub rubric: Vec<Criterion>,
    pub rubric_pass: Option<f64>,
    /// More user messages, each sent after the previous run ends (multi-turn tasks).
    #[serde(default)]
    pub followups: Vec<String>,
    pub max_turns: Option<u32>,
    pub timeout_s: Option<u64>,
    #[serde(skip)]
    pub image: Option<Image>,
}

#[derive(Deserialize)]
pub struct Criterion {
    pub criterion: String,
    #[serde(default = "one")]
    pub weight: f64,
}

fn one() -> f64 {
    1.0
}

/// A container task: a prebuilt image, or None to build `environment/`.
pub struct Image {
    pub name: Option<String>,
    pub verify_timeout: u64,
}

pub struct Task {
    pub name: String,
    pub dir: PathBuf,
    pub spec: Spec,
    pub fp: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Record {
    pub task: String,
    pub run: u32,
    pub model: String,
    pub fp: String,
    pub pass: bool,
    pub reason: String,
    pub turns: u32,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub cost: f64,
    pub secs: f64,
    pub session: String,
    /// Why it failed: grader output tail or the run's error.
    pub note: String,
}

pub struct Opts {
    pub model: String,
    /// Model for rubric grading. Default: `model`.
    pub judge: Option<String>,
    pub runs: u32,
    pub workers: usize,
    pub out: PathBuf,
    /// Keep work folders of passing attempts too (failures are always kept).
    pub keep: bool,
    /// The `telar` binary to run attempts with.
    pub exe: PathBuf,
    /// Environment for the attempts (TELAR_OFF, TELAR_CONTEXT).
    pub env: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct Harbor {
    #[serde(default)]
    environment: HarborEnv,
    #[serde(default)]
    agent: HarborTimeout,
    #[serde(default)]
    verifier: HarborTimeout,
}

#[derive(Deserialize, Default)]
struct HarborEnv {
    docker_image: Option<String>,
}

#[derive(Deserialize, Default)]
struct HarborTimeout {
    timeout_sec: Option<f64>,
}

fn load_spec(d: &Path, name: &str) -> Result<Spec> {
    let toml_text = std::fs::read_to_string(d.join("task.toml"))?;
    if d.join("instruction.md").exists() {
        let h: Harbor = toml::from_str(&toml_text).with_context(|| format!("{name}/task.toml"))?;
        if !d.join("tests/test.sh").exists() {
            bail!("{name}: Terminal-Bench task without tests/test.sh");
        }
        return Ok(Spec {
            prompt: std::fs::read_to_string(d.join("instruction.md"))?,
            max_turns: Some(100),
            timeout_s: h.agent.timeout_sec.map(|s| s as u64),
            image: Some(Image { name: h.environment.docker_image, verify_timeout: h.verifier.timeout_sec.unwrap_or(900.0) as u64 }),
            ..Default::default()
        });
    }
    let spec: Spec = toml::from_str(&toml_text).with_context(|| format!("{name}/task.toml"))?;
    if spec.check.is_none() && spec.expect.is_none() && spec.rubric.is_empty() {
        bail!("{name}/task.toml needs a grader: `check` (command), `expect` (regex) or `rubric`");
    }
    Ok(spec)
}

/// Loads every task folder under `dir` (or `dir` itself if it holds a task.toml).
pub fn load(dir: &Path, only: &[String]) -> Result<Vec<Task>> {
    let mut dirs: Vec<PathBuf> = if dir.join("task.toml").exists() {
        vec![dir.to_path_buf()]
    } else {
        std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.join("task.toml").exists()).collect()
    };
    dirs.sort();
    let mut tasks = vec![];
    for d in dirs {
        let name = d.file_name().unwrap().to_string_lossy().into_owned();
        if !only.is_empty() && !only.contains(&name) {
            continue;
        }
        let spec = load_spec(&d, &name)?;
        tasks.push(Task { name, fp: fingerprint(&d)?, dir: d, spec });
    }
    if tasks.is_empty() {
        bail!("no tasks (folders with a task.toml) in {}", dir.display());
    }
    Ok(tasks)
}

/// FNV-1a over every file's relative path and bytes: changes when the task changes.
fn fingerprint(dir: &Path) -> Result<String> {
    let mut files: Vec<PathBuf> = ignore::WalkBuilder::new(dir).standard_filters(false).build().filter_map(|e| e.ok()).filter(|e| e.file_type().is_some_and(|t| t.is_file())).map(|e| e.into_path()).collect();
    files.sort();
    let mut h: u64 = 0xcbf29ce484222325;
    for f in files {
        for b in f.strip_prefix(dir)?.to_string_lossy().bytes().chain([0]).chain(std::fs::read(&f)?) {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    Ok(format!("{h:016x}"))
}

pub fn read_results(out: &Path) -> Vec<Record> {
    std::fs::read_to_string(out.join("results.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Runs every (task, run) not already in the results file. Returns this model's
/// records for the current task versions, old and new.
pub async fn run(tasks: Vec<Task>, o: Opts, progress: impl Fn(&Record) + Send + Sync + 'static) -> Result<Vec<Record>> {
    std::fs::create_dir_all(&o.out)?;
    let key = |r: &Record| (r.task.clone(), r.run, r.model.clone(), r.fp.clone());
    // Attempts that ended on a provider or harness error run again on resume.
    let done: HashSet<_> = read_results(&o.out).iter().filter(|r| !infra_error(r)).map(key).collect();
    let file = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(o.out.join("results.jsonl"))?));
    let sem = Arc::new(tokio::sync::Semaphore::new(o.workers.max(1)));
    let (o, progress) = (Arc::new(o), Arc::new(progress));
    let mut set = tokio::task::JoinSet::new();
    let tasks: Vec<Arc<Task>> = tasks.into_iter().map(Arc::new).collect();
    for t in &tasks {
        for run in 1..=o.runs {
            if done.contains(&(t.name.clone(), run, o.model.clone(), t.fp.clone())) {
                continue;
            }
            let (t, o, sem, file, progress) = (t.clone(), o.clone(), sem.clone(), file.clone(), progress.clone());
            set.spawn(async move {
                let _permit = sem.acquire().await;
                let r = attempt(&t, run, &o).await;
                writeln!(file.lock().unwrap(), "{}", serde_json::to_string(&r).unwrap())?;
                progress(&r);
                anyhow::Ok(())
            });
        }
    }
    while let Some(r) = set.join_next().await {
        r??;
    }
    let current: HashSet<_> = tasks.iter().flat_map(|t| (1..=o.runs).map(|run| (t.name.clone(), run, o.model.clone(), t.fp.clone()))).collect();
    // The latest record per attempt: a rerun replaces the error it retried.
    let mut latest: BTreeMap<_, Record> = BTreeMap::new();
    for r in read_results(&o.out).into_iter().filter(|r| current.contains(&key(r))) {
        latest.insert(key(&r), r);
    }
    Ok(latest.into_values().collect())
}

/// The attempt says nothing about the agent: the provider or the harness failed. Other
/// errors count, such as a request the provider refused because the context overflowed.
fn infra_error(r: &Record) -> bool {
    r.reason == "harness_error" || (r.reason == "error" && (crate::agent::transient(r.note.lines().next().unwrap_or("")) || r.note.starts_with(crate::providers::USED_UP)))
}

async fn attempt(t: &Task, run: u32, o: &Opts) -> Record {
    let mut r = Record { task: t.name.clone(), run, model: o.model.clone(), fp: t.fp.clone(), pass: false, reason: String::new(), turns: 0, input: 0, cached: 0, output: 0, cost: 0.0, secs: 0.0, session: String::new(), note: String::new() };
    if let Err(e) = attempt_inner(t, run, o, &mut r).await {
        r.reason = "harness_error".into();
        r.note = format!("{e:#}");
    }
    r
}

async fn attempt_inner(t: &Task, run: u32, o: &Opts, r: &mut Record) -> Result<()> {
    let work = o.out.join("work").join(format!("{}-r{run}", t.name));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let start = Instant::now();
    let res = match &t.spec.image {
        None => {
            copy_into(&t.dir.join("repo"), &work).await?;
            let last = drive(t, o, r, &work, None).await?;
            r.secs = start.elapsed().as_secs_f64();
            grade_local(t, o, r, &work, &last).await
        }
        Some(img) => {
            let c = Container::start(t, img, &work, run).await?;
            let res = async {
                drive(t, o, r, &c.host_cwd, Some(&c)).await?;
                r.secs = start.elapsed().as_secs_f64();
                c.grade(t, img, r).await
            }
            .await;
            c.stop().await;
            res
        }
    };
    res?;
    if r.pass && !o.keep {
        let _ = std::fs::remove_dir_all(&work);
    }
    Ok(())
}

/// Sends the prompt, then each follow-up resuming the previous session. Returns the
/// last assistant message. Turns, tokens and cost add up across the runs.
async fn drive(t: &Task, o: &Opts, r: &mut Record, cwd: &Path, c: Option<&Container>) -> Result<String> {
    let mut last_text = String::new();
    for (i, prompt) in std::iter::once(&t.spec.prompt).chain(&t.spec.followups).enumerate() {
        let mut cmd = tokio::process::Command::new(&o.exe);
        cmd.args(["run", "--json", "--mode", "full", "--trust", "--model", &o.model, "--max-turns"]).arg(t.spec.max_turns.unwrap_or(30).to_string());
        cmd.arg("--cwd").arg(cwd);
        if let Some(c) = c {
            cmd.args(["--container", &c.id, "--container-path", &c.workdir]);
        }
        if i > 0 {
            cmd.args(["--resume", &r.session]);
        }
        // Local tasks: the agent's commands see nothing of the home folder but the project
        // and the Rust toolchain. Models do go looking for the answers, and one found them in
        // another agent's transcript, so a list of folders to hide isn't enough. The graders,
        // the results and the data home are listed too, as they may be outside the home folder.
        // Without bubblewrap the commands run unsandboxed.
        if c.is_none() && crate::workspace::sandbox_ready().is_ok() {
            for h in [&crate::session::home(), t.dir.parent().unwrap_or(&t.dir), &o.out, &crate::session::data_home()] {
                cmd.arg("--hide").arg(std::path::absolute(h).unwrap_or_else(|_| h.to_path_buf()));
            }
        }
        cmd.arg(prompt);
        cmd.envs(o.env.iter().cloned()).env("TELAR_HOME", o.out.join("home")).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        // ponytail: on timeout only the `telar run` process dies; its tool commands have
        // their own timeouts (and container commands end with the container).
        let mut child = cmd.stdout(std::process::Stdio::piped()).spawn()?;
        let mut lines = tokio::io::BufReader::new(child.stdout.take().expect("piped")).lines();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(t.spec.timeout_s.unwrap_or(1800));
        // What the calls so far used, for a run that never gets to report its totals.
        let mut so_far = (0, 0, 0, 0.0);
        r.reason.clear();
        loop {
            let Ok(line) = tokio::time::timeout_at(deadline, lines.next_line()).await else {
                r.reason = "timeout".into();
                break;
            };
            let Some(line) = line? else { break };
            // What a subagent used counts, its messages and its end are not the run's.
            let ev = serde_json::from_str::<Ev>(&line).map(|e| match e {
                Ev::Subagent { ev, .. } if matches!(*ev, Ev::Usage { .. }) => *ev,
                e => e,
            });
            match ev {
                Ok(Ev::SessionStart { session, .. }) => r.session = session,
                Ok(Ev::Assistant { text, .. }) if !text.trim().is_empty() => last_text = text,
                Ok(Ev::Usage { input, cached, output, cost }) => so_far = (so_far.0 + input, so_far.1 + cached, so_far.2 + output, so_far.3 + cost.unwrap_or(0.0)),
                Ok(Ev::Done { reason, turns, input, cached, output, cost, .. }) => {
                    // `turns` counts the whole conversation (resumed ones too); usage is per run.
                    (r.reason, r.turns) = (reason, turns);
                    so_far = (input, cached, output, cost);
                }
                Ok(Ev::Error { message }) => (r.reason, r.note) = ("error".into(), message),
                _ => {}
            }
        }
        (r.input, r.cached, r.output, r.cost) = (r.input + so_far.0, r.cached + so_far.1, r.output + so_far.2, r.cost + so_far.3);
        if r.reason == "timeout" {
            break;
        }
        child.wait().await?;
        if matches!(r.reason.as_str(), "error" | "") {
            break;
        }
    }
    Ok(last_text)
}

fn finish(r: &mut Record, fails: Vec<String>) {
    r.pass = fails.is_empty() && !matches!(r.reason.as_str(), "error" | "timeout" | "");
    if !fails.is_empty() {
        r.note = if r.note.is_empty() { fails.join("\n") } else { format!("{}\n{}", r.note, fails.join("\n")) };
    }
}

fn tail(s: &str, n: usize) -> String {
    let t: Vec<&str> = s.lines().rev().take(n).collect();
    t.into_iter().rev().collect::<Vec<_>>().join("\n")
}

/// Graders judge the end state, whatever the reason the run stopped.
async fn grade_local(t: &Task, o: &Opts, r: &mut Record, work: &Path, last: &str) -> Result<()> {
    let mut fails = vec![];
    if !t.spec.rubric.is_empty() {
        // Before hidden/ is copied in, so the diff is the agent's own work.
        let diff = tokio::process::Command::new("git").args(["diff", "--no-index", "--no-color", "--stat", "-p", "--"]).arg(t.dir.join("repo")).arg(work).output().await?;
        let diff = String::from_utf8_lossy(&diff.stdout).into_owned();
        let judge = Provider::resolve(o.judge.as_deref().unwrap_or(&o.model)).await?;
        let (text, _) = judge.complete(&format!("eval-{}-r{}-rubric", t.name, r.run), RUBRIC_SYSTEM, rubric_prompt(&t.spec, last, &diff), None).await?;
        let need = t.spec.rubric_pass.unwrap_or(0.7);
        match rubric_score(&t.spec.rubric, &text) {
            Some((score, _)) if score >= need => {}
            Some((score, missed)) => fails.push(format!("rubric {score:.2} < {need:.2}; not met: {}", missed.join("; "))),
            None => fails.push(format!("rubric judge gave no usable verdict: {}", text.chars().take(200).collect::<String>())),
        }
    }
    copy_into(&t.dir.join("hidden"), work).await?;
    if let Some(check) = &t.spec.check {
        let res = Workspace::new(work)?.exec(check, Duration::from_secs(600)).await?;
        if res.code != Some(0) {
            fails.push(format!("check `{check}` exited {:?}:\n{}", res.code, tail(&res.output, 15)));
        }
    }
    if let Some(expect) = &t.spec.expect {
        if !regex::Regex::new(expect)?.is_match(last) {
            fails.push(format!("final message does not match /{expect}/"));
        }
    }
    finish(r, fails);
    Ok(())
}

const RUBRIC_SYSTEM: &str = "You grade a coding agent's work against a rubric. A criterion is met only when the final message or the changes show it; do not give credit for intentions. Reply with JSON only.";

fn rubric_prompt(spec: &Spec, last: &str, diff: &str) -> String {
    let clip = |t: &str, n: usize| if t.len() > n { format!("{}\n…(cut)", &t[..t.floor_char_boundary(n)]) } else { t.to_string() };
    let crit: Vec<String> = spec.rubric.iter().enumerate().map(|(i, c)| format!("{}. {}", i + 1, c.criterion)).collect();
    let mut convo = spec.prompt.trim().to_string();
    for f in &spec.followups {
        convo.push_str(&format!("\n\n(then the user said) {}", f.trim()));
    }
    format!(
        "Task given to the agent:\n{convo}\n\nAgent's final message:\n{}\n\nChanges to the project (diff against the starting files):\n{}\n\nCriteria:\n{}\n\nReply with only {{\"met\": [..]}}: one true or false per criterion, in order.",
        clip(last, 6000),
        if diff.trim().is_empty() { "(no changes)".to_string() } else { clip(diff, 30_000) },
        crit.join("\n")
    )
}

/// Weighted share of criteria met, and the ones missed. None if the reply is unusable.
fn rubric_score(rubric: &[Criterion], reply: &str) -> Option<(f64, Vec<String>)> {
    let (a, b) = (reply.find('{')?, reply.rfind('}')?);
    let v: serde_json::Value = serde_json::from_str(reply.get(a..=b)?).ok()?;
    let met: Vec<bool> = v["met"].as_array()?.iter().map(|m| m.as_bool()).collect::<Option<_>>()?;
    if met.len() != rubric.len() {
        return None;
    }
    let total: f64 = rubric.iter().map(|c| c.weight).sum();
    let got: f64 = rubric.iter().zip(&met).filter(|(_, m)| **m).map(|(c, _)| c.weight).sum();
    let missed = rubric.iter().zip(&met).filter(|(_, m)| !**m).map(|(c, _)| c.criterion.clone()).collect();
    Some((if total > 0.0 { got / total } else { 0.0 }, missed))
}

/// Podman refuses short names like `alexgshaw/fix-git` without a TTY to ask on;
/// Docker Hub is what Terminal-Bench images mean.
fn qualify(cli: &str, image: &str) -> String {
    let first = image.split('/').next().unwrap_or("");
    let has_registry = image.contains('/') && (first.contains('.') || first.contains(':') || first == "localhost");
    if cli.ends_with("podman") && !has_registry { format!("docker.io/{image}") } else { image.to_string() }
}

/// A task container: the image's working folder copied out to `work` and mounted back.
struct Container {
    cli: String,
    id: String,
    /// The image's WORKDIR, e.g. /app/personal-site.
    workdir: String,
    /// Its top folder, e.g. /app: what is copied out and mounted.
    mount: String,
    host_cwd: PathBuf,
}

async fn sh(cli: &str, args: &[&str]) -> Result<String> {
    let o = tokio::process::Command::new(cli).args(args).stdin(std::process::Stdio::null()).output().await.with_context(|| format!("running {cli}"))?;
    if !o.status.success() {
        bail!("`{cli} {}` failed: {}", args.join(" "), tail(&String::from_utf8_lossy(&o.stderr), 5));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

impl Container {
    async fn start(t: &Task, img: &Image, work: &Path, run: u32) -> Result<Self> {
        let cli = container_cli().context("Terminal-Bench tasks need podman or docker on PATH")?;
        let image = match img.name.as_deref().map(|n| qualify(&cli, n)) {
            Some(n) => {
                if sh(&cli, &["image", "inspect", &n]).await.is_err() {
                    sh(&cli, &["pull", "-q", &n]).await?;
                }
                n
            }
            None => {
                let tag = format!("telar-eval/{}:{}", t.name, t.fp);
                sh(&cli, &["build", "-q", "-t", &tag, &t.dir.join("environment").to_string_lossy()]).await?;
                tag
            }
        };
        let workdir = sh(&cli, &["image", "inspect", "-f", "{{.Config.WorkingDir}}", &image]).await?;
        let Some(top) = workdir.split('/').find(|s| !s.is_empty()) else { bail!("{image} has no WORKDIR to work in") };
        let mount = format!("/{top}");
        let host_mount = work.join(top);
        std::fs::create_dir_all(&host_mount)?;
        let tmp = sh(&cli, &["create", &image]).await?;
        let copied = sh(&cli, &["cp", &format!("{tmp}:{mount}/."), &host_mount.to_string_lossy()]).await;
        let _ = sh(&cli, &["rm", "-f", &tmp]).await;
        copied?;
        let name = format!("telar-eval-{}-r{run}-{}", t.name, std::process::id());
        let vol = format!("{}:{mount}", host_mount.canonicalize()?.display());
        let id = sh(&cli, &["run", "-d", "--name", &name, "-v", &vol, "-w", &workdir, "--entrypoint", "sleep", &image, "infinity"]).await?;
        let host_cwd = host_mount.join(workdir.trim_start_matches(&mount).trim_start_matches('/'));
        Ok(Self { cli, id, workdir, mount, host_cwd })
    }

    /// Runs the task's tests in the container; the reward file decides.
    async fn grade(&self, t: &Task, img: &Image, r: &mut Record) -> Result<()> {
        let (cli, id) = (self.cli.as_str(), self.id.as_str());
        sh(cli, &["exec", id, "rm", "-rf", "/tests"]).await?;
        sh(cli, &["cp", &t.dir.join("tests").to_string_lossy(), &format!("{id}:/tests")]).await?;
        sh(cli, &["exec", id, "mkdir", "-p", "/logs/verifier"]).await?;
        let test = tokio::process::Command::new(cli).args(["exec", "-w", &self.workdir, id, "bash", "/tests/test.sh"]).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
        let out = match tokio::time::timeout(Duration::from_secs(img.verify_timeout), test).await {
            Ok(o) => {
                let o = o?;
                format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
            }
            Err(_) => "tests timed out".into(),
        };
        let reward = sh(cli, &["exec", id, "cat", "/logs/verifier/reward.txt"]).await.ok().and_then(|s| s.trim().parse::<f64>().ok());
        let fails = if reward.is_some_and(|x| x >= 1.0) { vec![] } else { vec![format!("tests failed (reward {reward:?}):\n{}", tail(&out, 15))] };
        finish(r, fails);
        Ok(())
    }

    /// Removes the container. Under rootful docker, files the agent made as root in the
    /// mount are handed back to the user first so the work folder can be deleted.
    async fn stop(self) {
        if self.cli.ends_with("docker") && !sh(&self.cli, &["info", "-f", "{{.SecurityOptions}}"]).await.unwrap_or_default().contains("rootless") {
            if let (Ok(u), Ok(g)) = (sh("id", &["-u"]).await, sh("id", &["-g"]).await) {
                let _ = sh(&self.cli, &["exec", &self.id, "chown", "-R", &format!("{u}:{g}"), &self.mount]).await;
            }
        }
        let _ = sh(&self.cli, &["rm", "-f", &self.id]).await;
    }
}

async fn copy_into(from: &Path, to: &Path) -> Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    let s = tokio::process::Command::new("cp").arg("-a").arg(from.join(".")).arg(to).status().await?;
    if !s.success() {
        bail!("copying {} failed", from.display());
    }
    Ok(())
}

/// Per-task pass counts and pass^k, then success rate and cost per solved task.
pub fn report(recs: &[Record]) -> String {
    let mut by: BTreeMap<&str, Vec<&Record>> = BTreeMap::new();
    for r in recs {
        by.entry(&r.task).or_default().push(r);
    }
    let mut s = format!("{:<24} {:>6} {:>7} {:>6} {:>9} {:>9}  {}\n", "task", "pass", "pass^k", "turns", "uncached", "cost", "last failure");
    let mut all_k = 0;
    for (task, rs) in &by {
        let p = rs.iter().filter(|r| r.pass).count();
        all_k += (p == rs.len()) as usize;
        let turns = rs.iter().map(|r| r.turns as f64).sum::<f64>() / rs.len() as f64;
        let cost: f64 = rs.iter().map(|r| r.cost).sum();
        let unc = rs.iter().map(|r| r.input - r.cached.min(r.input)).sum::<u64>() as f64 / rs.len() as f64;
        let why = rs.iter().rev().find(|r| !r.pass).map(|r| format!("{}: {}", r.reason, r.note.lines().next().unwrap_or(""))).unwrap_or_default();
        s += &format!("{task:<24} {:>6} {:>7} {turns:>6.1} {:>9} {:>9}  {}\n", format!("{p}/{}", rs.len()), if p == rs.len() { "yes" } else { "no" }, format!("{:.1}k", unc / 1000.0), format!("${cost:.4}"), why.chars().take(60).collect::<String>());
    }
    let (n, solved) = (recs.len(), recs.iter().filter(|r| r.pass).count());
    let cost: f64 = recs.iter().map(|r| r.cost).sum();
    let uncached: u64 = recs.iter().map(|r| r.input - r.cached.min(r.input)).sum();
    let per_solved = if solved > 0 { format!("${:.4} and {:.0} uncached input tokens per solved task", cost / solved as f64, uncached as f64 / solved as f64) } else { "nothing solved".into() };
    s += &format!("\nsuccess {solved}/{n} ({:.0}%) · pass^k {all_k}/{} tasks · cost ${cost:.4} · {per_solved}", 100.0 * solved as f64 / n.max(1) as f64, by.len());
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_connection_reruns_but_a_refused_request_counts() {
        let rec = |reason: &str, note: &str| infra_error(&serde_json::from_value(serde_json::json!({"task": "t", "run": 1, "model": "m", "fp": "f", "pass": false, "reason": reason, "turns": 15, "input": 0, "cached": 0, "output": 0, "cost": 0.0, "secs": 1.0, "session": "", "note": note})).unwrap());
        assert!(rec("error", "stream interrupted: connection reset\ncheck failed") && rec("harness_error", ""));
        assert!(!rec("error", "HTTP 400: context too long\nrequest to x") && !rec("done", "check failed") && !rec("timeout", ""));
    }

    #[test]
    fn rubric_is_weighted_and_strict_about_shape() {
        let rubric = vec![Criterion { criterion: "adds a test".into(), weight: 2.0 }, Criterion { criterion: "updates README".into(), weight: 1.0 }];
        let (score, missed) = rubric_score(&rubric, "Sure:\n```json\n{\"met\": [true, false]}\n```").unwrap();
        assert!((score - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(missed, ["updates README"]);
        assert!(rubric_score(&rubric, r#"{"met": [true]}"#).is_none());
        assert!(rubric_score(&rubric, "MET").is_none());
        let spec = Spec { prompt: "do x".into(), followups: vec!["now y".into()], rubric, ..Default::default() };
        let p = rubric_prompt(&spec, "done", "");
        assert!(p.contains("(then the user said) now y") && p.contains("(no changes)") && p.contains("2. updates README"));
    }

    #[test]
    fn podman_gets_qualified_image_names() {
        assert_eq!(qualify("podman", "alexgshaw/fix-git:20251031"), "docker.io/alexgshaw/fix-git:20251031");
        assert_eq!(qualify("podman", "ghcr.io/a/b:1"), "ghcr.io/a/b:1");
        assert_eq!(qualify("/usr/bin/docker", "alexgshaw/fix-git:1"), "alexgshaw/fix-git:1");
    }

    #[test]
    fn loads_terminal_bench_tasks() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("fix-git");
        std::fs::create_dir_all(t.join("tests")).unwrap();
        std::fs::write(t.join("instruction.md"), "Find my lost commit.").unwrap();
        std::fs::write(t.join("tests/test.sh"), "exit 0").unwrap();
        std::fs::write(t.join("task.toml"), "schema_version = \"1.1\"\n[agent]\ntimeout_sec = 900.0\n[verifier]\ntimeout_sec = 300.0\n[environment]\ndocker_image = \"example/fix-git:1\"\ncpus = 1\n").unwrap();
        let tasks = load(d.path(), &[]).unwrap();
        let img = tasks[0].spec.image.as_ref().unwrap();
        assert_eq!((img.name.as_deref(), img.verify_timeout, tasks[0].spec.timeout_s), (Some("example/fix-git:1"), 300, Some(900)));
        assert_eq!(tasks[0].spec.prompt, "Find my lost commit.");
    }
}
