//! `telar` CLI: headless runs with a JSONL event contract, trust management,
//! diagnostics. Exit codes: 0 done, 1 error, 2 usage, 3 turn or cost budget hit or stuck,
//! 4 verification still failing, 128 + n ended by signal n (130: Ctrl+C).

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::PathBuf;

use telar::agent::{End, Opts};
use telar::checkpoint::{Checkpoints, Fate};
use telar::perm::{self, Mode};
use telar::session::{self, Decision, Ev, Session};
use telar::start::Setup;
use telar::workspace::Workspace;

#[derive(Parser)]
#[command(name = "telar", bin_name = "telar", version, about = "Telar, a coding agent for the terminal, your editor and the desktop", after_help = START)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a task and exit. The task comes from the argument or stdin.
    #[command(after_help = EXITS)]
    Run(RunArgs),
    /// Trust a project folder, so what it brings loads: its hooks, MCP servers, .telar/ settings,
    /// the `!` lines of its commands and its recipes' modes. Shows them, and asks first.
    Trust {
        /// Default: current directory.
        path: Option<PathBuf>,
        /// Withdraw the trust.
        #[arg(long)]
        remove: bool,
    },
    /// Put files back as they were before a session changed them (shadow-git checkpoints).
    /// The current state is snapshotted first, so an undo can be undone.
    Undo {
        /// Session id, id prefix, or `last` (default): the newest one of this folder.
        session: Option<String>,
        /// Restore to before this turn's changes. Default: before the session's first change.
        /// 0 takes the latest undo back.
        #[arg(long)]
        turn: Option<u32>,
        /// List the session's checkpoints instead.
        #[arg(long)]
        list: bool,
    },
    /// Run an eval task set: success rate, pass^k and cost per solved task.
    Eval(EvalArgs),
    /// Improve the agent's instructions: try changes on test tasks, keep what measurably
    /// helps, and use it once you have read it. It calls models many times.
    Evolve {
        #[command(subcommand)]
        what: EvolveCmd,
    },
    /// Sign in to a provider; keys go to the OS keyring. Without a provider: show status.
    Connect {
        /// openrouter, cloudflare, anthropic, tavily (web search), or a name from
        /// ~/.config/telar/providers.toml that has a key_env.
        provider: Option<String>,
        /// OpenRouter: credit limit in dollars for the new key.
        #[arg(long)]
        limit: Option<f64>,
        /// OpenRouter: paste a code instead of the browser callback (SSH, containers).
        #[arg(long)]
        headless: bool,
        /// Remove the saved credentials instead.
        #[arg(long)]
        forget: bool,
    },
    /// Check configuration, providers and tools.
    Doctor,
    /// List the 20 newest sessions, of every folder.
    Sessions,
    /// What sessions used and cost, by day, model and project (from the session logs; evals keep their own).
    Usage {
        /// How many days back, today included.
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: u32,
        /// Print the report as one JSON object.
        #[arg(long)]
        json: bool,
    },
    /// Install, list, update and remove plugins: git repositories with skills, commands,
    /// subagents, hooks and MCP servers in Claude Code's plugin layout.
    Plugin {
        #[command(subcommand)]
        what: PluginCmd,
    },
    /// Other coding agents that Telar can run, such as Codex, Gemini CLI or OpenCode: find
    /// them, connect them with their sign-in, and take them out again.
    Agents {
        #[command(subcommand)]
        what: AgentsCmd,
    },
    /// MCP servers: check them, and sign in to remote ones that ask for it.
    Mcp {
        #[command(subcommand)]
        what: McpCmd,
    },
    /// Run one task on 2 to 4 models at once, each in its own git worktree, and compare.
    /// Keep the winner with `telar worktree apply <id>`.
    Arena {
        /// What to do, as for `telar run`.
        task: String,
        /// provider/model. Give 2 to 4; the same one twice compares two attempts.
        #[arg(short, long = "model", required = true, num_args = 1)]
        models: Vec<String>,
        /// Nobody can be asked: what the mode would ask about is denied.
        #[arg(long, value_enum, default_value = "accept-edits")]
        mode: Mode,
        /// telar, minimal, claude-like or codex-like.
        #[arg(long, env = "TELAR_PROFILE", default_value = "telar")]
        profile: String,
        /// Trust the project folder for these runs only.
        #[arg(long)]
        trust: bool,
        /// Stop each run when its reported cost reaches this many dollars.
        #[arg(long)]
        max_cost: Option<f64>,
        /// Project folder. Default: current directory.
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Sessions' git worktrees: list them, copy one's changes into your checkout, or delete one.
    Worktree {
        #[command(subcommand)]
        what: WorktreeCmd,
    },
    /// Skills the agent proposed (propose_skill): review, then accept or reject them.
    /// Nothing an agent writes loads until accepted. Also finds installed skills that go
    /// unused or repeat each other.
    Curator {
        #[command(subcommand)]
        what: CuratorCmd,
    },
    /// Saved runs: .telar/recipes/<name>.toml or ~/.config/telar/recipes/<name>.toml.
    /// Run one with `telar run --recipe <name> --param key=value`.
    Recipe {
        #[command(subcommand)]
        what: RecipeCmd,
    },
    /// Run a recipe at set times, with a systemd user timer (runs with the app closed).
    Schedule {
        #[command(subcommand)]
        what: ScheduleCmd,
    },
    /// Work inside an editor: an Agent Client Protocol agent on stdin and stdout, started by
    /// the editor (Zed and others).
    #[command(after_help = ZED)]
    Acp {
        /// provider/model. Default: settings.toml's `model`.
        #[arg(short, long, env = "TELAR_MODEL")]
        model: Option<String>,
        /// The mode new sessions start in. The editor can switch it.
        #[arg(long, value_enum, default_value = "ask")]
        mode: Mode,
        /// telar, minimal, claude-like or codex-like.
        #[arg(long, env = "TELAR_PROFILE", default_value = "telar")]
        profile: String,
        /// Stop a session when its reported cost reaches this many dollars.
        #[arg(long)]
        max_cost: Option<f64>,
    },
    /// Debugging helpers.
    Debug {
        #[command(subcommand)]
        what: DebugCmd,
    },
}

const START: &str = "First steps: `telar doctor` shows what is set up, `telar connect` which providers are.
Then: telar run -m ollama/llama3.1:latest \"explain this project\"";

const EXITS: &str = "Exit codes: 0 done, 1 error, 2 wrong usage, 3 stopped by --max-turns, --max-cost or because it got stuck,
4 --verify still fails, 130 Ctrl+C (143 and 129 for other signals to end).
Without a terminal nobody can be asked: what the mode would ask about is denied.";

const ZED: &str = r#"Zed: add this to settings.json, then pick Telar in the agent panel's new thread menu:

  "agent_servers": {
    "Telar": {
      "type": "custom",
      "command": "telar",
      "args": ["acp", "--model", "openrouter/anthropic/claude-sonnet-4.5"]
    }
  }

Leave --model out to use the one in ~/.config/telar/settings.toml. Keys come from `telar connect`.
A project's own settings, hooks and MCP servers load only after `telar trust` in its folder."#;

#[derive(Subcommand)]
enum CuratorCmd {
    /// Proposed skills waiting for review.
    List,
    /// One proposal in full.
    Show {
        /// Its name in `telar curator list`.
        name: String,
    },
    /// Install it in the project it was written in (or --user, for every project).
    Accept {
        /// Its name in `telar curator list`.
        name: String,
        /// Install it for every project.
        #[arg(long)]
        user: bool,
        /// Replace a skill of the same name.
        #[arg(long)]
        force: bool,
    },
    /// Delete the proposal.
    Reject {
        /// Its name in `telar curator list`.
        name: String,
    },
    /// Installed skills that no session used lately, what they cost, and pairs that say nearly
    /// the same. Changes nothing.
    Check {
        /// How long without use counts.
        #[arg(long, default_value_t = telar::curator::DAYS, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: u32,
        /// Project folder. Default: current directory.
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Put a skill away, so it no longer loads. Only from Telar's own folders: .telar/skills and
    /// ~/.config/telar/skills.
    Archive {
        name: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Bring an archived skill back to where it was.
    Restore {
        name: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum RecipeCmd {
    /// Recipes for this project and the user.
    List {
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// One recipe's file.
    Show {
        name: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// Run a recipe on a schedule: daily, hourly, 'Mon..Fri 09:00', '*-*-* 18:30'
    /// (systemd calendar syntax). Runs always have a spend limit.
    Add {
        /// A name for the schedule: lowercase letters, digits and dashes.
        name: String,
        /// The recipe to run (see `telar recipe list`).
        #[arg(long)]
        recipe: String,
        /// When: daily, hourly, 'Mon..Fri 09:00', ...
        #[arg(long)]
        at: String,
        /// Project folder. Default: current directory.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// A recipe parameter, name=value. Repeatable.
        #[arg(long)]
        param: Vec<String>,
        /// Model, when the recipe and settings.toml name none.
        #[arg(short, long)]
        model: Option<String>,
        /// Dollars per run. Default: the recipe's max_cost, else 0.25.
        #[arg(long)]
        max_cost: Option<f64>,
        /// Print the systemd units instead of installing them.
        #[arg(long)]
        dry_run: bool,
    },
    /// Schedules, with their next run.
    List,
    /// Delete a schedule.
    Remove { name: String },
    /// Start a scheduled run now, in the background.
    Run { name: String },
}

#[derive(Subcommand)]
enum PluginCmd {
    /// Clone a plugin, show what it adds, and install it once you confirm.
    Add {
        /// Git URL, or the path of a local git repository.
        source: String,
        /// The plugin's folder inside the repository, for one that holds several.
        #[arg(long)]
        path: Option<String>,
        /// Show what would be installed, then stop.
        #[arg(long)]
        dry_run: bool,
        /// Install without asking.
        #[arg(short, long)]
        yes: bool,
        /// Replace an installed plugin of the same name.
        #[arg(long)]
        force: bool,
    },
    /// List installed plugins and what each one adds.
    Status,
    /// Fetch a plugin again from where it came from, review it, and replace it.
    Update {
        /// Its name in `telar plugin status`.
        name: String,
        /// Replace it without asking.
        #[arg(short, long)]
        yes: bool,
    },
    /// Turn on a plugin that Claude Code installed: its hooks and MCP servers run, and the
    /// agent sees its skills and subagents. Before that, only its /commands work.
    Enable {
        /// Its name in `telar plugin status`.
        name: String,
    },
    /// Turn a plugin from Claude Code off again.
    Disable {
        /// Its name in `telar plugin status`.
        name: String,
    },
    /// Delete a plugin's folder (only plugins Telar installed).
    Remove {
        /// Its name in `telar plugin status`.
        name: String,
    },
}

#[derive(Subcommand)]
enum McpCmd {
    /// Start this folder's servers and show which work, and which need a sign-in.
    List,
    /// Sign in to a remote server in the browser. The tokens go to the OS keyring.
    Login {
        /// The server's name in `telar mcp list`.
        server: String,
    },
    /// Forget the sign-in of a server, given by name or address.
    Logout {
        /// The server's name in `telar mcp list`, or its address if it isn't set up any more.
        server: String,
    },
}

#[derive(Subcommand)]
enum WorktreeCmd {
    /// Worktrees with their changes.
    List,
    /// Print a worktree's changes as a patch.
    Diff {
        /// Its id in `telar worktree list`, or the start of one.
        id: String,
    },
    /// Copy a worktree's changes into the checkout it came from (uncommitted), then delete it.
    Apply {
        /// Its id in `telar worktree list`, or the start of one.
        id: String,
        /// Keep the worktree and its branch after applying.
        #[arg(long)]
        keep: bool,
    },
    /// Delete a worktree and its branch, or with --arena every worktree of that run.
    Trash {
        /// Its id in `telar worktree list`, or the start of one.
        #[arg(required_unless_present = "arena")]
        id: Option<String>,
        /// The run's id, arena-...
        #[arg(long, conflicts_with = "id")]
        arena: Option<String>,
    },
}

#[derive(Subcommand)]
enum DebugCmd {
    /// Print the exact provider request body of a session's latest turn (no headers).
    Prompt {
        /// Session id, id prefix, or `last` (default): the newest one of this folder.
        session: Option<String>,
    },
}

#[derive(clap::Args)]
struct RunArgs {
    /// End, with what runs, when stdin closes: the program that started this is gone.
    #[arg(long, hide = true)]
    with_parent: bool,
    /// What to do. With one, each line on a piped stdin is a further message to the running
    /// agent; without one, all of stdin is the task.
    task: Option<String>,
    /// An image to send with the task: PNG, JPEG, WebP or GIF. Repeatable.
    #[arg(long, value_name = "PATH")]
    image: Vec<PathBuf>,
    /// Run a saved recipe (see `telar recipe list`) instead of a task.
    #[arg(long, conflicts_with = "task")]
    recipe: Option<String>,
    /// A recipe parameter, name=value. Repeatable.
    #[arg(long, requires = "recipe")]
    param: Vec<String>,
    /// provider/model, e.g. ollama/llama3.1:latest or openrouter/anthropic/claude-sonnet-4.5
    #[arg(short, long, env = "TELAR_MODEL")]
    model: Option<String>,
    /// Model for context summaries, the goal reviewer and `haiku` subagents.
    /// Default: settings.toml's `small_model`, else the main model.
    #[arg(long, env = "TELAR_SMALL_MODEL")]
    small_model: Option<String>,
    /// Model to switch to if the main one fails before answering. Repeatable, tried in order.
    /// Default: settings.toml's `fallback` list.
    #[arg(long)]
    fallback: Vec<String>,
    /// Reasoning effort for the session: low, medium or high (models that take one).
    #[arg(long, env = "TELAR_EFFORT")]
    effort: Option<String>,
    /// Run commands inside bubblewrap: only the project folder is writable, the rest of
    /// your home folder is hidden except developer tools, and there is no network. Then
    /// accept-edits and auto run commands without asking.
    #[arg(long)]
    sandbox: bool,
    /// A folder sandboxed commands can't see; implies --sandbox. Repeatable. Evals hide
    /// their graders and results this way.
    #[arg(long)]
    hide: Vec<PathBuf>,
    /// Print every event as one JSON object per line on stdout.
    #[arg(long)]
    json: bool,
    /// Default: accept-edits (or the recipe's).
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// telar, minimal, claude-like or codex-like.
    #[arg(long, env = "TELAR_PROFILE")]
    profile: Option<String>,
    /// Extra allow rule, e.g. 'bash(cargo test*)': what it matches isn't asked about. Repeatable.
    #[arg(long)]
    allow: Vec<String>,
    /// Extra deny rule. Repeatable.
    #[arg(long)]
    deny: Vec<String>,
    /// Stop after this many model replies.
    #[arg(long, default_value_t = 50)]
    max_turns: u32,
    /// Stop when the session's reported cost reaches this many dollars.
    #[arg(long)]
    max_cost: Option<f64>,
    /// Command that must pass before the agent may finish.
    #[arg(long)]
    verify: Option<String>,
    /// Trust the project folder for this run only.
    #[arg(long)]
    trust: bool,
    /// Continue an earlier session in a new linked session: its id, an id prefix, or `last`
    /// for the newest one of this folder.
    /// Permission mode does not carry over: it is whatever --mode says.
    #[arg(long)]
    resume: Option<String>,
    /// Keep working until a reviewer call agrees this condition is met.
    #[arg(long)]
    goal: Option<String>,
    /// JSON Schema (inline JSON or a file) the final message must match. The parsed
    /// object is in the `done` event's `result` and in --last-message.
    #[arg(long)]
    output_schema: Option<String>,
    /// Write the final assistant message to this file.
    #[arg(long)]
    last_message: Option<PathBuf>,
    /// Project folder. Default: current directory.
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// Work in a new git worktree of the project (branch telar/<session>) instead of the
    /// checkout itself. Keep the result with `telar worktree apply`.
    #[arg(long, conflicts_with = "container")]
    worktree: bool,
    /// Arena run this session belongs to (set by `telar arena`).
    #[arg(long, hide = true, requires = "worktree")]
    arena: Option<String>,
    /// Run commands in this running container (podman or docker, see TELAR_CONTAINER_CLI).
    /// The project folder must be bind-mounted into it at --container-path.
    #[arg(long, requires = "container_path")]
    container: Option<String>,
    /// Where the project folder is mounted inside --container, e.g. /app.
    #[arg(long)]
    container_path: Option<PathBuf>,
}

#[derive(Subcommand)]
enum EvolveCmd {
    /// Search for an improvement. The same command goes on where it stopped.
    Run {
        /// Test tasks, as for `telar eval`. Default: those made with `telar evolve task`.
        tasks: Option<PathBuf>,
        /// Tasks for the final decision only. Default: half of the test tasks are held out.
        #[arg(long)]
        holdout: Option<PathBuf>,
        /// Model that works on the tasks.
        #[arg(short, long, env = "TELAR_MODEL")]
        model: String,
        /// Model that writes the changes. Default: --model.
        #[arg(long)]
        editor: Option<String>,
        /// Changes to try.
        #[arg(long, default_value_t = 2)]
        rounds: u32,
        /// Attempts per test task for each change.
        #[arg(long, default_value_t = 2)]
        runs: u32,
        /// Attempts per held-out task, with and without the best change.
        #[arg(long, default_value_t = 3)]
        finals: u32,
        /// Attempts run in parallel.
        #[arg(long, default_value_t = 1)]
        workers: usize,
        /// Stop at this many dollars in total. Models without a known price count as free.
        #[arg(long, default_value_t = 1.0)]
        budget: f64,
        /// If this search is finished, try --rounds more changes.
        #[arg(long)]
        more: bool,
        /// Only go on with this run: fail if its tasks, what is in use or Telar changed.
        #[arg(long, value_name = "RUN", hide = true)]
        go_on: Option<String>,
    },
    /// Make a test task from a session: its first message, and the project as it was then.
    Task {
        /// Session id, or `last` for the newest one of this folder.
        session: String,
        /// Command that succeeds in the project folder once the task is done.
        #[arg(long)]
        check: String,
        /// Default: the first words of the message.
        #[arg(long)]
        name: Option<String>,
    },
    /// All runs, newest first, and what is in use.
    List,
    /// A run's results, and the best change it found. Default: the newest run.
    Show { run: Option<String> },
    /// Use a run's best change in new sessions, for every project. Default: the newest run.
    Apply {
        run: Option<String>,
        /// Also when it wasn't shown to be better.
        #[arg(long)]
        force: bool,
    },
    /// Take the improvement in use out again.
    Undo,
}

#[derive(clap::Args)]
struct EvalArgs {
    /// A task folder, or a folder of task folders (each with a task.toml).
    tasks: PathBuf,
    #[arg(short, long, env = "TELAR_MODEL")]
    model: String,
    /// Attempts per task (pass^k needs k > 1).
    #[arg(long, default_value_t = 1)]
    runs: u32,
    /// Attempts run in parallel. Keep 1 for a single local GPU.
    #[arg(long, default_value_t = 1)]
    workers: usize,
    /// Results folder. Default: <data>/evals/<task set>/<model>. Re-running resumes.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Only these tasks. Repeatable.
    #[arg(long)]
    only: Vec<String>,
    /// Keep work folders of passing attempts (failures are always kept).
    #[arg(long)]
    keep: bool,
    /// Model that grades `rubric` tasks. Default: --model.
    #[arg(long)]
    judge: Option<String>,
    /// Features to turn off in the attempts (TELAR_OFF), comma-separated: elide,
    /// compact, repo_map, lsp, nudges. For comparing cost with and without them.
    #[arg(long)]
    off: Option<String>,
    /// Context window the attempts assume (TELAR_CONTEXT), so long tasks reach
    /// elision and compaction as they would on a small local model.
    #[arg(long)]
    context: Option<u64>,
    /// A harness tree the attempts use on top of Telar's defaults (TELAR_TREE), laid out
    /// like `~/.config/telar`: system.append.md, tools.md, skills/, agents/ and so on.
    #[arg(long)]
    tree: Option<PathBuf>,
    /// An earlier results folder to compare with, task by task. To compare two that are
    /// done, repeat the command of the later one with this added.
    #[arg(long, value_name = "RESULTS")]
    against: Option<PathBuf>,
}

#[tokio::main]
pub async fn main() {
    // `telar sessions | head` closes the pipe early: that ends Telar, it is no crash.
    let crash = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        if p.to_string().contains("failed printing to stdout") {
            std::process::exit(141); // 128 + SIGPIPE, as other programs end there
        }
        crash(p)
    }));
    let code = match run_cli().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("telar: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

async fn run_cli() -> Result<i32> {
    match Cli::parse().cmd {
        Cmd::Run(a) => run(a).await,
        Cmd::Arena { task, models, mode, profile, trust, max_cost, cwd } => arena(task, models, mode, profile, trust, max_cost, cwd).await,
        Cmd::Worktree { what } => worktree_cmd(what),
        Cmd::Trust { path, remove } => {
            let p = path.unwrap_or(std::env::current_dir()?);
            let p = std::fs::canonicalize(&p).with_context(|| p.display().to_string())?;
            let (own, before) = (telar::tree::own(&p), perm::reviewed(&p));
            // Asked about only when there is something in it that wasn't reviewed yet.
            let seen = !perm::trusted_by(&p).is_empty() && before.as_ref().is_some_and(|b| own.iter().all(|o| b.contains_key(&o.mark)));
            let ask = !remove && !own.is_empty() && !seen && std::io::stdin().is_terminal();
            if ask {
                println!("{} brings:", p.display());
            } else {
                perm::set_trust(&p, (!remove).then_some(&own))?;
                println!("{} {}", if remove { "Untrusted" } else { "Trusted" }, p.display());
            }
            for o in own.iter().filter(|_| !remove) {
                let new = before.as_ref().is_some_and(|b| !b.contains_key(&o.mark));
                // The project's own text: a terminal code in it could hide what it says.
                let line = format!("  {}{} {}: {}", if new { "new " } else { "" }, o.kind, o.name, o.text.replace('\n', "\n    "));
                println!("{}", line.replace(|c: char| c.is_control() && c != '\n', "\u{fffd}"));
            }
            if !remove {
                show_problems(&p, true, |_| true);
            }
            if ask {
                print!("Trust it? Sessions then load all of this. [y/N] ");
                std::io::stdout().flush()?;
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                if !line.trim().eq_ignore_ascii_case("y") {
                    println!("Nothing was changed.");
                    return Ok(1);
                }
                perm::set_trust(&p, Some(&own))?; // what was shown, not what is there by now
                println!("Trusted {}", p.display());
            }
            Ok(0)
        }
        Cmd::Undo { session, turn, list } => undo(session, turn, list).await,
        Cmd::Eval(a) => eval(a).await,
        Cmd::Evolve { what } => evolve(what).await,
        Cmd::Connect { provider, limit, headless, forget } => connect(provider, limit, headless, forget).await,
        Cmd::Doctor => doctor().await,
        Cmd::Sessions => sessions(),
        Cmd::Usage { days, json } => {
            let r = telar::usage::report(&session::data_home(), days)?;
            println!("{}", if json { serde_json::to_string(&r)? } else { r.text() });
            Ok(0)
        }
        Cmd::Plugin { what } => plugin_cmd(what),
        Cmd::Agents { what } => agents_cmd(what).await,
        Cmd::Mcp { what } => mcp_cmd(what).await,
        Cmd::Curator { what } => curator_cmd(what),
        Cmd::Recipe { what } => recipe_cmd(what),
        Cmd::Schedule { what } => schedule_cmd(what),
        Cmd::Acp { model, mode, profile, max_cost } => {
            telar::acp_server::serve(telar::acp_server::Opts { model, mode, profile: telar::profile::Profile::parse(&profile)?, max_cost })?;
            Ok(0)
        }
        Cmd::Debug { what: DebugCmd::Prompt { session } } => {
            let dir = pick(session.as_deref(), &std::env::current_dir()?)?;
            let body = std::fs::read_to_string(dir.join("last_request.json")).context("this session has no request yet")?;
            println!("{body}");
            Ok(0)
        }
    }
}

#[derive(Subcommand)]
enum AgentsCmd {
    /// The connected ones and the best known; the list comes from the public ACP registry.
    List {
        /// Every agent in the registry.
        #[arg(long)]
        all: bool,
    },
    /// Get an agent, sign in to it and add it to the models as acp/<name>.
    Add {
        name: String,
        /// Which sign-in to use, if it offers several.
        #[arg(long, value_name = "ID")]
        sign_in: Option<String>,
    },
    /// Take an agent out and delete what Telar downloaded for it. You stay signed in to it.
    Remove { name: String },
}

async fn agents_cmd(what: AgentsCmd) -> Result<i32> {
    use telar::agents::{self, State, Term};
    match what {
        AgentsCmd::List { all } => {
            let list = agents::list().await?;
            let shown: Vec<_> = list.iter().filter(|a| all || a.connected || a.here || a.first).collect();
            for a in &shown {
                let state = if a.update { "update" } else if a.connected { "connected" } else if a.no.is_some() { "-" } else if a.here { "installed" } else { "" };
                println!("{:<20} {:<10} {}{}", a.name, state, a.label, a.no.as_ref().map(|n| format!(": {n}")).unwrap_or_default());
            }
            if shown.len() < list.len() {
                println!("{} more: telar agents list --all", list.len() - shown.len());
            }
            Ok(0)
        }
        AgentsCmd::Add { name, sign_in } => {
            if let Some(a) = agents::list().await?.iter().find(|a| a.name == name && !a.how.is_empty()) {
                eprintln!("{} {}: {}", a.label, a.version, a.how);
            }
            let mut state = agents::connect(&name).await?;
            if let State::SignIn { methods } = &state {
                let m = match (&sign_in, methods.as_slice()) {
                    (Some(id), all) => all.iter().find(|m| m.id == *id),
                    (None, [one]) => Some(one),
                    _ => None,
                };
                let Some(m) = m else {
                    println!("{name} offers these sign-ins. Pick one with --sign-in:");
                    methods.iter().for_each(|m| println!("  {:<24} {}{}", m.id, m.name, if m.about.is_empty() { String::new() } else { format!(": {}", m.about) }));
                    return Ok(1);
                };
                match &m.terminal {
                    Some(line) => eprintln!("Signing in: {}", line.join(" ")),
                    None => eprintln!("Signing in ({}). Go on in the browser if it opens…", m.name),
                }
                state = agents::sign_in(&name, &m.id, Term::Here).await?;
            }
            if state != State::Ready {
                bail!("the sign-in didn't work, so {name} isn't connected");
            }
            println!("Connected. Use it with -m acp/{name}, or pick it in the app.");
            Ok(0)
        }
        AgentsCmd::Remove { name } => {
            if !agents::remove(&name)? {
                bail!("{name} isn't connected");
            }
            println!("Removed {name}.");
            Ok(0)
        }
    }
}

/// The session a command names, or without a name the newest one of the folder.
fn pick(session: Option<&str>, cwd: &std::path::Path) -> Result<PathBuf> {
    match session {
        None | Some("last") => Session::last(&session::data_home(), &std::fs::canonicalize(cwd)?),
        Some(id) => Session::find(&session::data_home(), id),
    }
}

/// Prints what is wrong with the config files `cwd` uses, those that `about` picks, and says
/// whether there is anything.
fn show_problems(cwd: &std::path::Path, trusted: bool, about: impl Fn(&str) -> bool) -> bool {
    let all = perm::problems(cwd, trusted);
    all.iter().filter(|p| about(p)).inspect(|p| println!("problem   {p}")).count() > 0
}

/// `1 file`, `2 files`.
fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

async fn run(mut a: RunArgs) -> Result<i32> {
    if !a.param.is_empty() && a.recipe.is_none() {
        bail!("--param belongs to --recipe"); // clap lets it through beside a task
    }
    let mut project_limit = None;
    let root = a.cwd.clone().unwrap_or(std::env::current_dir()?);
    let mut ws = Workspace::new(&root).with_context(|| format!("opening {}", root.display()))?;
    if let Some(name) = a.recipe.clone() {
        let r = telar::recipe::find(&ws.root, &name)?;
        a.task = Some(r.render(&a.param)?);
        a.model = a.model.or(r.model_for(a.trust || perm::is_trusted(&ws.root)));
        a.profile = a.profile.or(r.profile.clone());
        if r.project {
            project_limit = r.max_cost; // holds only when it is lower than the user's
        } else {
            a.max_cost = a.max_cost.or(r.max_cost);
        }
        a.worktree |= r.worktree;
        // A cloned repo's recipe must not grant itself full access.
        if a.mode.is_none() && let Some(m) = &r.mode {
            if r.project && !(a.trust || perm::is_trusted(&ws.root)) {
                eprintln!("note: this folder isn't trusted, so the recipe's mode ({m}) is ignored");
            } else {
                a.mode = Some(clap::ValueEnum::from_str(m, true).map_err(|e| anyhow::anyhow!("recipe {name}: mode {m:?}: {e}"))?);
            }
        }
    }
    let mode = a.mode.unwrap_or(Mode::AcceptEdits);
    if let (Some(id), Some(path)) = (a.container.clone(), a.container_path.clone()) {
        let cli = telar::workspace::container_cli().context("--container needs podman or docker on PATH")?;
        ws.guest = Some(telar::workspace::Guest { cli, id, path });
    }
    let mut setup = Setup::open(ws, mode, a.trust)?;
    for r in &a.allow {
        setup.perm.add(Decision::Allow, r)?;
    }
    for r in &a.deny {
        setup.perm.add(Decision::Deny, r)?;
    }
    setup.profile = telar::profile::Profile::parse(a.profile.as_deref().unwrap_or("telar"))?;
    let set = &mut setup.settings;
    if let Some(e) = &a.effort {
        perm::check_effort(e)?;
        set.effort = Some(e.clone());
    }
    if !a.fallback.is_empty() {
        set.fallback = a.fallback.clone();
    }
    set.model = a.model.clone().filter(|m| !m.is_empty()).or(set.model.take()); // TELAR_MODEL= means unset
    set.small = a.small_model.clone().or(set.small.take());
    set.max_cost = a.max_cost.or(perm::stricter(set.max_cost, project_limit));
    if a.sandbox || !a.hide.is_empty() {
        set.sandbox.get_or_insert_default();
    }
    if let Some(sb) = &mut set.sandbox {
        // bwrap resolves relative paths against its own cwd, and fails on a missing parent.
        sb.hidden.extend(a.hide.iter().filter_map(|h| std::fs::canonicalize(h).or_else(|_| std::path::absolute(h)).ok()));
    }

    let output_schema = match a.output_schema.as_deref().map(str::trim) {
        Some(s) if s.starts_with('{') => Some(serde_json::from_str(s).context("--output-schema is not valid JSON")?),
        Some(f) => Some(serde_json::from_str(&std::fs::read_to_string(f).with_context(|| format!("reading {f}"))?).with_context(|| format!("{f} is not valid JSON"))?),
        None => None,
    };

    let task = match a.task.clone() {
        Some(t) => t,
        None if !std::io::stdin().is_terminal() => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            s
        }
        None => bail!("no task: pass it as an argument or on stdin"),
    };
    if task.trim().is_empty() && a.image.is_empty() {
        bail!("the task is empty: pass it as an argument or on stdin");
    }
    let images = a.image.iter().map(|p| {
        let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
        telar::image::check(&bytes).with_context(|| p.display().to_string())?;
        Ok(bytes)
    }).collect::<Result<Vec<_>>>()?;
    telar::image::check_all(&images)?;

    // Found out now, not after the work. Opening a pipe would end what reads it.
    if let Some(f) = a.last_message.as_ref().filter(|f| f.is_file() || !f.exists()) {
        std::fs::OpenOptions::new().create(true).append(true).open(f).with_context(|| format!("--last-message {}", f.display()))?;
    }
    setup.prior = a.resume.as_deref().map(|id| pick(Some(id), &setup.ws.root)).transpose()?;
    setup.connect().await?;
    let started = setup.begin(a.worktree.then(|| (task.trim(), a.arena.clone())))?;
    if let Some(sb) = started.setup.ws.sandbox.as_ref().filter(|_| !a.json) {
        let net = if sb.network { "on" } else { "off" };
        eprintln!("\x1b[2mcommands run in a sandbox: project folder writable, the rest of your home folder hidden, network {net}\x1b[0m");
    }
    let wt = started.worktree.clone();

    let mut out = std::io::stdout();
    let json = a.json;
    let mut sink = move |ev: &Ev| print_event(&mut out, ev, json);
    let mut stop = on_interrupt();
    let left = |code: i32| {
        if let Some(w) = &wt {
            let s = w.stat().unwrap_or_default();
            eprintln!("\nWorktree {} (branch {}): {}, +{} -{}.\nKeep it: telar worktree apply {}   Delete it: telar worktree trash {}", w.path.display(), w.branch, count(s.files as usize, "file"), s.added, s.removed, w.id, w.id);
        }
        code
    };
    let (mut agent, tree, first) = tokio::select! {
        r = started.agent(&task, &mut sink) => r?,
        Ok(code) = stop.wait_for(|c| *c != 0) => return Ok(left(*code)),
    };
    if let Some(name) = task.trim().strip_prefix('/').and_then(|t| t.split_whitespace().next()).filter(|n| !json && !n.contains('/') && *n != "compact") && !tree.commands.iter().any(|c| c.name == name) && tree.skill(name).is_none() {
        eprintln!("\x1b[33m  there is no command or skill /{name}: the model gets the text as you wrote it\x1b[0m");
    }
    let first = telar::image::Input { text: first, images: telar::image::save_all(&agent.session.dir, &images)? };
    agent.opts = Opts { max_turns: a.max_turns, verify: a.verify.clone(), output_schema, goal: a.goal.clone(), ..agent.opts };

    // With a task argument and piped stdin, every stdin line steers the run:
    // plain text or {"type":"user","text":"..."}.
    if a.task.is_some() && !std::io::stdin().is_terminal() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let with_parent = a.with_parent;
        std::thread::spawn(move || {
            // Dropped at the end, however the loop ends.
            struct Parent(bool);
            impl Drop for Parent {
                fn drop(&mut self) {
                    // The same way out as for `kill`, which ends the commands too.
                    if self.0 && !std::process::Command::new("kill").arg(std::process::id().to_string()).status().is_ok_and(|s| s.success()) {
                        std::process::exit(143);
                    }
                }
            }
            let _parent = Parent(with_parent);
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let text = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|v| v["text"].as_str().map(String::from)).unwrap_or(line);
                if !text.trim().is_empty() && tx.send(text.into()).is_err() {
                    break;
                }
            }
        });
        agent.steer = Some(rx);
    }
    if !json && std::io::stdin().is_terminal() {
        let (asked, asked2) = (stop.clone(), stop.clone());
        agent.asker = Some(std::sync::Arc::new(move |tool, arg, reason, rule| {
            // Without a rule narrow enough to keep, there is no "always".
            let always = if rule.is_empty() { String::new() } else { format!("/a = always {rule}") };
            eprint!("\n\x1b[33m? allow {tool}: {arg}\x1b[0m ({reason}) [y/N{always}] ");
            match answer(&asked).unwrap_or_default().to_ascii_lowercase().as_str() {
                "y" => telar::agent::Answer::Allow,
                "a" => telar::agent::Answer::Always,
                _ => telar::agent::Answer::Deny,
            }
        }));
        // The question and options are printed by print_event; this reads the answer.
        agent.questioner = Some(std::sync::Arc::new(move |_, options| {
            eprint!("\x1b[33m> \x1b[0m");
            let line = answer(&asked2)?;
            let pick = line.parse::<usize>().ok().and_then(|n| options.get(n.wrapping_sub(1)));
            Some(pick.cloned().unwrap_or(line))
        }));
    }

    let end = tokio::select! {
        biased; // the run takes its message in before a stop can drop it
        r = agent.run(first, &mut sink) => Some(r),
        _ = stop.wait_for(|c| *c != 0) => None,
    };
    // A run can also end by itself on the refusal that a stopped question gives.
    let code = *stop.borrow();
    if code != 0 {
        agent.stopped(&mut sink)?;
        let (input, cached, output, cost) = *agent.totals.lock().unwrap();
        sink(&Ev::Status { state: session::State::Idle });
        sink(&Ev::Done { reason: "stopped".into(), turns: agent.msgs.iter().filter(|m| matches!(m, telar::providers::Msg::Assistant { .. })).count() as u32, input, cached, output, cost, result: None });
        if !json {
            eprintln!("\x1b[2mGo on with: telar run --resume {} \"...\"\x1b[0m", agent.session.id);
        }
        return Ok(left(code));
    }
    let end = end.expect("it ended or was stopped");
    left(0);
    if let Some(path) = &a.last_message {
        if let Some(r) = &agent.result {
            std::fs::write(path, serde_json::to_string_pretty(r)?)?;
        } else {
            let last = agent.plan.clone().or_else(|| agent.msgs.iter().rev().find_map(|m| match m {
            telar::providers::Msg::Assistant { text, .. } if !text.is_empty() => Some(text.clone()),
            _ => None,
        }));
            std::fs::write(path, last.unwrap_or_default())?;
        }
    }
    Ok(match end {
        Ok(End::Done) => 0,
        Ok(End::MaxTurns | End::Budget | End::Stuck) => 3,
        Ok(End::VerifyFailed) => 4,
        Err(_) => 1, // already reported as an `error` event
    })
}

/// Turns to an exit code once Ctrl+C or `kill` ends the run. A second one ends Telar on the
/// spot, whatever it is doing.
fn on_interrupt() -> tokio::sync::watch::Receiver<i32> {
    let (tx, rx) = tokio::sync::watch::channel(0);
    tokio::spawn(async move {
        tx.send_replace(telar::workspace::interrupted().await);
        std::process::exit(telar::workspace::interrupted().await);
    });
    rx
}

/// The line the user types; None at the end of input or once the run is being stopped. Asking
/// blocks the thread that would act on a Ctrl+C, so this looks out for one itself.
fn answer(stop: &tokio::sync::watch::Receiver<i32>) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = std::io::stdin().read_line(&mut line);
        let _ = tx.send(read.is_ok_and(|n| n > 0).then(|| line.trim().to_string()));
    });
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(line) => return line,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if *stop.borrow() == 0 => {}
            Err(_) => return None,
        }
    }
}

fn print_event(out: &mut std::io::Stdout, ev: &Ev, json: bool) {
    if json {
        let _ = writeln!(out, "{}", session::redact(&serde_json::to_string(ev).unwrap_or_default()));
        let _ = out.flush();
        return;
    }
    // Thinking goes to a person at a terminal only, dimmed, and ends with a line break
    // before whatever comes next.
    static THINKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The answer on stdout is in the middle of a line.
    static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// Something was denied because nobody could be asked.
    static UNASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Ev::ReasoningDelta { text } = ev {
        if !text.is_empty() && std::io::stderr().is_terminal() {
            THINKING.store(true, std::sync::atomic::Ordering::Relaxed);
            eprint!("\x1b[2m{text}\x1b[0m");
        }
        return;
    }
    if THINKING.swap(false, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("\n");
    }
    // What is on stdout alone (a pipe, a file) reads as lines too.
    if !matches!(ev, Ev::TextDelta { .. }) && OPEN.swap(false, std::sync::atomic::Ordering::Relaxed) {
        let _ = writeln!(out);
    }
    match ev {
        Ev::TextDelta { text } => {
            if !text.is_empty() {
                OPEN.store(!text.ends_with('\n'), std::sync::atomic::Ordering::Relaxed);
            }
            let _ = write!(out, "{text}");
            let _ = out.flush();
        }
        Ev::Assistant { calls, .. } => {
            for c in calls {
                let args = c.args_json.chars().take(160).collect::<String>();
                eprintln!("\n\x1b[2m▸ {} {args}\x1b[0m", c.name);
            }
        }
        Ev::ToolResult { ok, content, .. } => {
            let first = content.lines().next().unwrap_or("");
            let n = content.lines().count();
            eprintln!("\x1b[2m  {} {}{}\x1b[0m", if *ok { "✓" } else { "✗" }, first.chars().take(140).collect::<String>(), if n > 1 { format!(" (+{})", count(n - 1, "line")) } else { String::new() });
        }
        Ev::Permission { tool, decision: Decision::Deny, reason, .. } => {
            if matches!(reason.as_str(), "ask mode" | "accept-edits mode") && !std::io::stdin().is_terminal() {
                UNASKED.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            eprintln!("\x1b[31m  denied {tool}: {reason}\x1b[0m")
        }
        Ev::SessionStart { session, model, trusted, .. } => {
            eprintln!("\x1b[2mtelar {session} · {model}{}\x1b[0m", if *trusted { "" } else { " · folder not trusted: project settings ignored (telar trust)" })
        }
        Ev::Question { question, options } => {
            eprintln!("\n\x1b[33m? {question}\x1b[0m");
            for (i, o) in options.iter().enumerate() {
                eprintln!("  {}. {o}", i + 1);
            }
        }
        Ev::Plan { plan, .. } => {
            let _ = writeln!(out, "{plan}");
            eprintln!("\n\x1b[2mNothing was changed. To carry this plan out: telar run --resume last --mode accept-edits \"go ahead\"\x1b[0m");
        }
        Ev::Hook { event, command, code, output } if *code != Some(0) => {
            let why = code.map_or("timed out".to_string(), |c| format!("exit {c}"));
            eprintln!("\x1b[33m  hook {event} `{command}` {why}: {}\x1b[0m", output.lines().next().unwrap_or(""));
        }
        Ev::Mcp { server, ok: false, error, .. } => eprintln!("\x1b[33m  mcp {server} {}\x1b[0m", mcp_problem(server, error.as_deref().unwrap_or(""))),
        Ev::Mcp { server, tools, .. } => eprintln!("\x1b[2m  mcp {server}: {tools} tools\x1b[0m"),
        Ev::Subagent { agent, ev, .. } => match &**ev {
            Ev::Assistant { calls, .. } => {
                for c in calls {
                    eprintln!("\x1b[2m  │ {agent} ▸ {} {}\x1b[0m", c.name, c.args_json.chars().take(120).collect::<String>());
                }
            }
            Ev::Permission { tool, decision: Decision::Deny, reason, .. } => eprintln!("\x1b[31m  │ {agent} denied {tool}: {reason}\x1b[0m"),
            Ev::Notice { message } => eprintln!("\x1b[33m  │ {agent}: {message}\x1b[0m"),
            Ev::Retry { error, wait: Some(s) } => eprintln!("\x1b[33m  │ {agent}: no complete reply yet ({}), trying again in {s} s\x1b[0m", error.lines().next().unwrap_or_default()),
            Ev::Question { question, options } => print_event(out, &Ev::Question { question: format!("{agent}: {question}"), options: options.clone() }, json),
            _ => {}
        },
        Ev::Check { kind, detail, .. } if kind == "checkpoint" => eprintln!("\x1b[33m  changes can't be undone, the checkpoint failed: {}\x1b[0m", detail.lines().next().unwrap_or("")),
        Ev::Check { kind, ok, detail } => {
            let first = detail.lines().next().unwrap_or("");
            eprintln!("\x1b[2m  {} {kind} check {}\x1b[0m", if *ok { "✓" } else { "✗" }, first.chars().take(140).collect::<String>())
        }
        Ev::Done { reason, turns, input, cached, output, cost, .. } => {
            let hit = if *input > 0 { 100.0 * *cached as f64 / *input as f64 } else { 0.0 };
            eprintln!("\n\x1b[2m{reason} · {} · {input} in ({hit:.0}% cached, {} uncached) · {output} out · ${cost:.4}\x1b[0m", count(*turns as usize, "turn"), input - cached);
            if UNASKED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("\x1b[33mSome calls were denied because nobody was there to ask. Allow them with --allow 'bash(cargo test*)', run commands in a --sandbox, or use --mode full.\x1b[0m");
            }
        }
        Ev::Error { message } => eprintln!("\n\x1b[31merror: {message}\x1b[0m"),
        Ev::Retry { error, wait: Some(s) } => eprintln!("\n\x1b[33m  no complete reply yet ({}), trying again in {s} s\x1b[0m", error.lines().next().unwrap_or_default()),
        Ev::Retry { error, .. } => eprintln!("\n\x1b[33m  the reply was cut short ({})\x1b[0m", error.lines().next().unwrap_or_default()),
        Ev::Notice { message } => eprintln!("\x1b[33m  {message}\x1b[0m"),
        Ev::Fallback { from, to, error } if error.is_empty() => eprintln!("\x1b[33m  switched from {from} to {to}\x1b[0m"),
        Ev::Fallback { from, to, error } => eprintln!("\x1b[33m  {from} failed ({}), switching to {to}\x1b[0m", error.lines().next().unwrap_or_default()),
        Ev::Compact { kind, summary: Some(why), .. } if kind == "failed" => eprintln!("\x1b[33m  context summary failed, continuing with the full context: {why}\x1b[0m"),
        Ev::Compact { kind, before, after, .. } => {
            let what = if kind == "summary" { "context summarized" } else { "old tool results elided" };
            eprintln!("\x1b[2m  {what}: ~{}k → ~{}k tokens\x1b[0m", before / 1000, after / 1000);
        }
        _ => {}
    }
}

async fn undo(session: Option<String>, turn: Option<u32>, list: bool) -> Result<i32> {
    let home = session::data_home();
    let dir = pick(session.as_deref(), &std::env::current_dir()?)?;
    let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let evs = Session::read(&dir)?;
    let Some(cwd) = evs.iter().find_map(|e| if let Ev::SessionStart { cwd, .. } = e { Some(cwd.clone()) } else { None }) else { bail!("session has no start event") };
    // A resumed session's log begins with a copy of the one it goes on from, up to the first status.
    let resumed = evs.iter().any(|e| matches!(e, Ev::SessionStart { from: Some(_), .. }));
    let cps: Vec<(u32, String)> = evs.iter().skip_while(|e| resumed && !matches!(e, Ev::Status { .. })).filter_map(|e| if let Ev::Checkpoint { turn, commit } = e { Some((*turn, commit.clone())) } else { None }).collect();
    if cps.is_empty() {
        bail!("session {id} made no changes that can be undone (telar sessions lists the others)");
    }
    if list {
        for (t, c) in &cps {
            println!("turn {t:<4} {}{}", &c[..12.min(c.len())], if *t == 0 { "  before an undo" } else { "" });
        }
        return Ok(0);
    }
    let Some((t, commit)) = (match turn {
        Some(0) => cps.iter().rfind(|(t, _)| *t == 0), // each undo adds one
        Some(n) => cps.iter().find(|(t, _)| *t == n),
        None => cps.first(),
    }) else {
        bail!("no checkpoint for turn {} (see --list)", turn.unwrap_or(0))
    };
    let cp = Checkpoints::open(&home, std::path::Path::new(&cwd)).await.context("git is needed for checkpoints")?;
    let done = cp.restore(commit).await?;
    // The letters say what happened to the file since, as before: A is a new file, now removed.
    for f in &done.files {
        println!("{}\t{}", match f.fate { Fate::Deleted => "A", Fate::Added => "D", Fate::Modified => "M" }, f.path);
    }
    let now = &done.before;
    Session::append(&dir, &Ev::Checkpoint { turn: 0, commit: now.clone() })?;
    let to = if *t == 0 { "before the last undo".into() } else { format!("before turn {t}") };
    println!("Restored {cwd} to {to} ({} changed). To take this back: telar undo {id} --turn 0", count(done.files.len(), "file"));
    Ok(0)
}

async fn eval(a: EvalArgs) -> Result<i32> {
    let tasks = telar::eval::load(&a.tasks, &a.only)?;
    let set = std::fs::canonicalize(&a.tasks)?.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "tasks".into());
    // Each configuration gets its own default folder, so resuming never mixes them.
    let mut config = a.model.replace(['/', ':'], "_");
    // Never this user's skills, hooks or memory: results must not depend on the machine.
    let mut off = "user".to_string();
    if let Some(o) = &a.off {
        config += &format!("+off-{}", o.replace(',', "-"));
        off += &format!(",{o}");
    }
    let mut env = vec![("TELAR_OFF".to_string(), off)];
    if let Some(c) = a.context {
        config += &format!("+ctx{c}");
        env.push(("TELAR_CONTEXT".to_string(), c.to_string()));
    }
    if let Some(t) = &a.tree {
        let full = std::fs::canonicalize(t).with_context(|| format!("opening {}", t.display()))?;
        config += &format!("+tree-{}", full.file_name().unwrap_or_default().to_string_lossy());
    }
    // Said before hours of attempts, not after them.
    let before = a.against.as_deref().map(telar::eval::read_results);
    if before.as_ref().is_some_and(|b| b.is_empty()) {
        bail!("no results in {}", a.against.unwrap().display());
    }
    let out = a.out.unwrap_or_else(|| session::data_home().join("evals").join(set).join(config));
    if tasks.iter().any(|t| t.spec.image.is_none()) {
        match telar::workspace::sandbox_ready() {
            Ok(()) => eprintln!("\x1b[2mlocal tasks run in the sandbox, with the task set and results hidden; work folders under {}\x1b[0m", out.display()),
            Err(e) => eprintln!("\x1b[33mlocal tasks run unsandboxed in full mode ({e:#}), in work folders under {}; the agent can read the graders\x1b[0m", out.display()),
        }
    }
    let n = tasks.len() as u32 * a.runs;
    let opts = telar::eval::Opts { model: a.model, judge: a.judge, runs: a.runs, workers: a.workers, out: out.clone(), keep: a.keep, exe: std::env::current_exe()?, env, tree: a.tree, max_cost: None, trust: true, hide: vec![] };
    let counter = std::sync::atomic::AtomicU32::new(0);
    let recs = telar::eval::run(tasks, opts, move |r| {
        let i = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        eprintln!("[{i}] {} run {} {} · {} · {} · {:.0}s", r.task, r.run, if r.pass { "pass" } else { "FAIL" }, r.reason, count(r.turns as usize, "turn"), r.secs);
    })
    .await?;
    eprintln!("{} in this set; results in {}", count(n as usize, "attempt"), out.join("results.jsonl").display());
    println!("{}", telar::eval::report(&recs));
    if let Some(before) = before {
        match telar::eval::compare(&before, &recs) {
            Some(v) => println!("\n{v}"),
            None => println!("\nNothing to compare: the two have no task in the same version in common."),
        }
    }
    Ok(if recs.iter().all(|r| r.pass) { 0 } else { 4 })
}

async fn evolve(what: EvolveCmd) -> Result<i32> {
    use telar::evolve;
    match what {
        EvolveCmd::Run { tasks, holdout, model, editor, rounds, runs, finals, workers, budget, more, go_on } => {
            let opts = evolve::Opts { tasks: tasks.unwrap_or_else(evolve::tasks), holdout, model, editor, rounds, runs, finals, workers, budget, exe: std::env::current_exe()?, go_on, more };
            // Dropping it ends the attempts that are running, which would go on by themselves.
            let end = async {
                #[cfg(unix)]
                {
                    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                    tokio::select! { r = tokio::signal::ctrl_c() => r, _ = term.recv() => Ok(()) }
                }
                #[cfg(not(unix))]
                tokio::signal::ctrl_c().await
            };
            tokio::select! {
                r = evolve::run(opts, |l| eprintln!("{l}")) => println!("\n{}\n\nThe same command with --more tries further changes.", r.context("The same command goes on where a search stopped; --budget raises its limit")?),
                r = end => {
                    r?;
                    eprintln!("Stopped. The same command goes on from here.");
                    return Ok(130);
                }
            }
        }
        EvolveCmd::Task { session, check, name } => {
            let dir = pick(Some(&session), &std::env::current_dir()?)?;
            let at = evolve::task_from(&dir, &check, name.as_deref()).await?;
            println!("{}\nIts project files are in repo/ and the message in task.toml; edit them if the task needs it.", at.display());
        }
        EvolveCmd::List => {
            let all = evolve::list();
            if all.is_empty() {
                println!("No runs yet. Start one with: telar evolve run <tasks>");
            }
            for (r, running) in all {
                let how = match (running, r.verdict()) {
                    (true, _) => "running",
                    (_, Some(v)) if v.better => "found an improvement",
                    _ if r.step == evolve::Step::Finished => "found nothing better",
                    _ => "not finished",
                };
                println!("{}  {} · {} of {} changes tried · ${:.2} · {how}", r.id, r.model, r.trees.len().saturating_sub(1), r.rounds, r.spent);
            }
            println!("In use: {}", if evolve::applied().exists() { evolve::applied().display().to_string() } else { "no improvement".into() });
        }
        EvolveCmd::Show { run } => {
            let r = evolve::find(run.as_deref())?;
            println!("{r}");
            for (path, old, new) in evolve::changes(&evolve::files(&r, 0), &evolve::files(&r, r.best)) {
                let safe = telar::memory::plain;
                println!("\n── {path}{}", if new.is_empty() { " (removed)" } else if old.is_empty() { " (new)" } else { "" });
                if !old.is_empty() && !new.is_empty() {
                    println!("{}\n── becomes", safe(old.trim()));
                }
                println!("{}", safe(if new.is_empty() { &old } else { &new }.trim()));
            }
        }
        EvolveCmd::Apply { run, force } => {
            let r = evolve::find(run.as_deref())?;
            evolve::apply(&r, force).context(if force { "not applied" } else { "not applied (--force does it anyway, where that is possible)" })?;
            println!("In use for new sessions: {}\n`telar evolve undo` takes it out again.", evolve::applied().display());
        }
        EvolveCmd::Undo => println!("{}", if evolve::undo()? { "The improvement before it is in use again." } else { "Taken out. Telar's own instructions are in use." }),
    }
    Ok(0)
}

fn plugin_cmd(what: PluginCmd) -> Result<i32> {
    use telar::plugin;
    let all = || -> Result<Vec<plugin::Plugin>> {
        let cwd = std::fs::canonicalize(std::env::current_dir()?)?;
        Ok(plugin::all(&cwd, perm::is_trusted(&cwd)))
    };
    // Shows the review, then installs once confirmed.
    let review = |staged: plugin::Staged, dry_run: bool, yes: bool, force: bool| -> Result<i32> {
        println!("{}", staged.plugin.review());
        if dry_run {
            println!("Dry run: nothing was installed.");
            return Ok(0);
        }
        if !yes {
            if !std::io::stdin().is_terminal() {
                bail!("not installed: pass --yes to install without asking");
            }
            print!("Install to {}? [y/N] ", plugin::dir().join(&staged.plugin.name).display());
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            if !line.trim().eq_ignore_ascii_case("y") {
                println!("Not installed.");
                return Ok(1);
            }
        }
        let name = staged.plugin.name.clone();
        let at = staged.install(force)?;
        println!("Installed {name} in {}. New sessions load it.", at.display());
        Ok(0)
    };
    match what {
        PluginCmd::Add { source, path, dry_run, yes, force } => review(plugin::fetch(&source, path.as_deref())?, dry_run, yes, force),
        PluginCmd::Update { name, yes } => {
            let p = plugin::installed().into_iter().find(|p| p.name == name).with_context(|| format!("no plugin {name:?} installed"))?;
            let staged = plugin::fetch(&p.source, p.path.as_deref())?;
            if staged.plugin.commit == p.commit {
                println!("{name} is up to date (commit {}).", p.commit);
                return Ok(0);
            }
            println!("Updating {name} from commit {} to {}.\n", p.commit, staged.plugin.commit);
            review(staged, false, yes, true)
        }
        PluginCmd::Remove { name } => {
            plugin::remove(&name)?;
            println!("Removed {name}.");
            Ok(0)
        }
        PluginCmd::Status => {
            let all = all()?;
            if all.is_empty() {
                println!("No plugins. Add one with: telar plugin add <git-url>");
            }
            for p in all {
                let t = p.tree();
                let counts = [("skills", t.skills.len()), ("commands", t.commands.len()), ("subagents", t.agents.len()), ("hooks", t.hooks.len()), ("MCP servers", plugin::servers(&p).len())];
                let counts: Vec<String> = counts.iter().filter(|(_, n)| *n > 0).map(|(k, n)| format!("{n} {k}")).collect();
                println!("{}{} · {} · commit {}\n  {}", p.name, if p.version.is_empty() { String::new() } else { format!(" {}", p.version) }, p.source, p.commit, counts.join(", "));
                if p.claude.is_some() {
                    println!("  {}", if p.on { format!("On. Turn it off with: telar plugin disable {}", p.name) } else { format!("Off: only its /{}:… commands and skills work, when you type them. Turn it on with: telar plugin enable {}", p.name, p.name) });
                }
            }
            Ok(0)
        }
        PluginCmd::Enable { name } => {
            let all = all()?;
            let Some(p) = all.iter().find(|p| p.claude.as_deref() == Some(&name)).or(all.iter().find(|p| p.name == name)) else {
                bail!("no plugin {name:?} that Claude Code has installed and enabled (see telar plugin status)");
            };
            let Some(id) = &p.claude else { bail!("{name} was installed by Telar, so it is always on") };
            plugin::switch(id, true)?;
            println!("{}\n{id} is on: new sessions load all of this, also after Claude Code updates it. Turn it off with: telar plugin disable {name}", p.review());
            Ok(0)
        }
        PluginCmd::Disable { name } => {
            // By name also when Claude Code no longer has it.
            let on = plugin::switched_on();
            let ids: Vec<&String> = on.iter().filter(|id| **id == name || id.split('@').next() == Some(&name)).collect();
            if ids.is_empty() {
                bail!("no plugin {name:?} from Claude Code is on (see telar plugin status)");
            }
            for id in ids {
                plugin::switch(id, false)?;
                println!("{id} is off in Telar. Claude Code still has it.");
            }
            Ok(0)
        }
    }
}

async fn mcp_cmd(what: McpCmd) -> Result<i32> {
    use telar::{connect as c, mcp, mcp_auth};
    let cwd = std::fs::canonicalize(std::env::current_dir()?)?;
    let trusted = perm::is_trusted(&cwd);
    match what {
        McpCmd::List => {
            let all = mcp::configs(&cwd, trusted);
            if all.is_empty() {
                println!("No MCP servers. Add them to .mcp.json or {}.", perm::config_home().join("mcp.json").display());
            }
            for s in mcp::Mcp::connect(&all, &cwd).await.status {
                println!("{:<20} {}", s.server, s.error.map_or_else(|| format!("connected, {}", count(s.tools, "tool")), |e| mcp_problem(&s.server, &e)));
            }
            show_problems(&cwd, trusted, |p| p.contains("mcp.json"));
            if !trusted && mcp::configs(&cwd, true).len() > all.len() {
                println!("This project has servers of its own, which are off until you trust the folder (telar trust).");
            }
        }
        McpCmd::Login { server } => {
            let s = mcp::find(&cwd, trusted, &server)?;
            mcp_auth::login(&s, |url| {
                let opened = !c::headless() && c::open_browser(url);
                eprintln!("{}\n  {url}\nWaiting for you to finish there (5 minutes; Ctrl+C cancels)…", if opened { "Opened in your browser (or open it yourself):" } else { "Open this page in a browser on this computer:" });
                Ok(())
            })
            .await?;
            println!("Signed in to {server}. The tokens are in the OS keyring. New sessions use it.");
        }
        McpCmd::Logout { server } => {
            // By address for one that is no longer configured.
            let url = if server.contains("://") { Some(server.clone()) } else { mcp_auth::remote(&mcp::find(&cwd, trusted, &server)?) };
            let had = url.map(|u| mcp_auth::logout(&u)).transpose()?.unwrap_or(false);
            println!("{}", if had { format!("Signed out of {server}: its tokens are deleted from this computer.") } else { format!("There was no sign-in for {server}.") });
        }
    }
    Ok(0)
}

fn mcp_problem(server: &str, error: &str) -> String {
    if error == telar::mcp_auth::NEEDED { format!("{error}: telar mcp login {server}") } else { format!("failed: {error}") }
}

/// Exits with 1 when something is broken: a config file, or a program that sessions need. What
/// is only not there (a provider, a language server, the sandbox while it is off) doesn't count.
async fn doctor() -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let mut broken = false;
    println!("data      {}", session::data_home().display());
    println!("config    {}", perm::config_home().display());
    println!("folder    {} ({})", cwd.display(), match perm::trust(&cwd) {
        perm::Trust::Yes => "trusted",
        perm::Trust::Changed => "trusted, but not reviewed as it is now: check its hooks, MCP servers and settings, then run `telar trust`",
        perm::Trust::No => "not trusted: run `telar trust` to load its settings, hooks and MCP servers",
    });
    let trusted = perm::is_trusted(&cwd);
    // A managed policy can leave out some modes: any that works will do.
    let load = |m: &Mode| perm::load_settings(&mut perm::Perm::new(*m), &cwd, trusted);
    let modes = <Mode as clap::ValueEnum>::value_variants();
    let mut boxed = false;
    match modes.iter().map(load).find(Result::is_ok).unwrap_or_else(|| load(&modes[0])) {
        Ok(s) => {
            boxed = s.sandbox.is_some();
            println!("model     {}", s.model.unwrap_or_else(|| "none: set `model` in settings.toml, or pass --model".into()));
        }
        Err(e) => {
            broken = true;
            println!("problem   {e:#}");
        }
    }
    broken |= show_problems(&cwd, trusted, |_| true);
    match telar::workspace::sandbox_ready() {
        Ok(()) => println!("sandbox   bubblewrap works"),
        Err(e) => {
            broken |= boxed;
            println!("sandbox   unavailable{}: {e:#}", if boxed { ", and the settings turn it on" } else { "" });
        }
    }
    let managed = perm::managed_file();
    if managed.try_exists().unwrap_or(true) {
        let mut p = perm::Perm::new(Mode::Ask);
        let r = perm::load_settings(&mut p, &cwd, false);
        broken |= p.locked.is_some();
        println!("managed   {}{}", managed.display(), match (r, &p.locked) {
            (_, Some(why)) => format!(": {why}"),
            (Err(e), _) => format!(": {e:#}"),
            _ => String::new(),
        });
    }
    for bin in ["bash", "git", "rg"] {
        let found = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file())).unwrap_or(false);
        broken |= !found && bin != "rg";
        println!("{:<9} {}", bin, if found { "found" } else { "missing" });
    }
    // They report errors after edits, in trusted folders.
    for (bin, exts, how) in telar::lsp::known() {
        println!("lsp       {bin} (.{}) {}", exts.join(" ."), how.map_or("found".into(), |h| format!("missing: {h}")));
    }
    let host = telar::providers::ollama_host();
    let tags = reqwest::Client::new().get(format!("{host}/api/tags")).timeout(std::time::Duration::from_secs(2)).send().await;
    match tags {
        Ok(r) => {
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            let names: Vec<_> = v["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).collect();
            println!("ollama    up at {host}: {}", names.join(", "));
        }
        Err(_) => println!("ollama    not reachable at {host}"),
    }
    println!("container {}", telar::workspace::container_cli().unwrap_or_else(|| "none (Terminal-Bench evals need podman or docker)".into()));
    let search = if std::env::var_os("SEARXNG_URL").is_some() { "SearXNG (SEARXNG_URL)" } else if telar::creds::source("TAVILY_API_KEY").is_some() { "Tavily" } else { "off (telar connect tavily, or set SEARXNG_URL)" };
    println!("search    {search}");
    let tree = telar::tree::load(&cwd, perm::is_trusted(&cwd));
    for s in &tree.sources {
        println!("tree      {s}");
    }
    for k in &tree.skills {
        println!("skill     {}{}", k.name, if k.description.is_empty() { " (user-invoked only)" } else { "" });
    }
    for c in &tree.commands {
        println!("command   /{}", c.name);
    }
    for scope in ["project", "user"] {
        let f = telar::memory::file(&cwd, scope)?;
        let n = telar::memory::entries(&f).len();
        if n > 0 {
            println!("memory    {} ({n} entr{})", f.display(), if n == 1 { "y" } else { "ies" });
        }
    }
    for r in telar::recipe::list(&cwd) {
        println!("recipe    {} ({})", r.name, r.path.display());
    }
    for s in telar::recipe::schedules() {
        println!("schedule  {} ({}, recipe {}, next {})", s.name, s.at, s.recipe, s.next.as_deref().unwrap_or("?"));
    }
    let n = telar::memory::proposals().len();
    if n > 0 {
        println!("curator   {} waiting: telar curator list", count(n, "proposed skill"));
    }
    for (spec, label, cmd) in telar::acp::available() {
        println!("acp       {spec}: {label} via `{cmd}`");
    }
    for p in telar::plugin::all(&cwd, perm::is_trusted(&cwd)) {
        println!("plugin    {} ({}){}", p.name, p.root.display(), if p.on { "" } else { " off: telar plugin enable" });
    }
    for a in &tree.agents {
        println!("agent     {}{}", a.name, a.tools.as_ref().map(|t| format!(" ({})", t.join(", "))).unwrap_or_default());
    }
    for c in telar::mcp::configs(&cwd, perm::is_trusted(&cwd)) {
        println!("mcp       {} ({})", c.name, c.source.display());
    }
    for h in &tree.hooks {
        println!("hook      {} {} `{}`", h.event, if h.matcher.is_empty() { "*" } else { &h.matcher }, h.command);
    }
    broken |= !connect_status();
    Ok(broken as i32)
}

/// Each provider's required credentials; optional ones after.
use telar::creds::PROVIDERS as CREDS;

/// Names and sources only: values are never printed. False when `providers.toml` or something in
/// it can't be used.
fn connect_status() -> bool {
    let mut fine = true;
    for (p, need, _) in CREDS {
        let missing: Vec<_> = need.iter().filter(|v| telar::creds::source(v).is_none()).copied().collect();
        let from: Vec<_> = need.iter().filter_map(|v| telar::creds::source(v)).collect();
        let state = if missing.is_empty() { format!("connected ({})", from.first().unwrap_or(&"")) } else { format!("needs {}", missing.join(", ")) };
        println!("{p:<10} {state}");
    }
    use telar::providers::custom;
    match custom::load() {
        Ok(all) => {
            for (name, c) in all {
                let state = match c {
                    Ok(c) => match c.key_env.as_deref() {
                        Some(k) if telar::creds::source(k).is_none() => format!("{} needs {k}", c.base),
                        Some(k) => format!("{} (key from {})", c.base, telar::creds::source(k).unwrap_or("")),
                        None => c.base,
                    },
                    Err(e) => {
                        fine = false;
                        format!("not usable: {e:#}")
                    }
                };
                println!("{name:<10} {state}");
            }
        }
        Err(e) => {
            fine = false;
            println!("{:<10} {e:#}", "providers");
        }
    }
    fine
}

/// Reads a line from the terminal without echoing it.
fn read_secret(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    let tty = std::path::Path::new("/dev/tty");
    let stty = |arg: &str| std::process::Command::new("stty").arg(arg).stdin(std::fs::File::open(tty).ok().map(std::process::Stdio::from).unwrap_or(std::process::Stdio::null())).status();
    let hidden = std::io::stdin().is_terminal() && stty("-echo").is_ok_and(|s| s.success());
    let stop = on_interrupt(); // or a Ctrl+C here would leave the terminal without echo
    let line = answer(&stop);
    if hidden {
        let _ = stty("echo");
        eprintln!();
    }
    match *stop.borrow() {
        0 => Ok(line.unwrap_or_default()),
        code => std::process::exit(code),
    }
}

fn read_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// Saves or removes the key of a provider from providers.toml.
fn connect_custom(name: &str, forget: bool) -> Result<i32> {
    use telar::{creds, providers::custom};
    let Some(c) = custom::find(name)? else { bail!("unknown provider {name:?} (openrouter, cloudflare, anthropic, tavily, or one of your own in {})", custom::file().display()) };
    let Some(k) = c.key_env else { bail!("{name} has no key_env in {}, so it takes no key", custom::file().display()) };
    if forget {
        if creds::remove(&k)? {
            println!("Removed {k} from the keyring");
        }
        return Ok(0);
    }
    let key = read_secret(&format!("Paste the API key for {}: ", c.base))?;
    if key.is_empty() {
        bail!("no key pasted");
    }
    creds::set(&k, &key)?;
    println!("Saved {k} in the OS keyring.");
    Ok(0)
}

async fn connect(provider: Option<String>, limit: Option<f64>, headless: bool, forget: bool) -> Result<i32> {
    use telar::connect as c;
    use telar::creds;
    let Some(p) = provider else {
        connect_status();
        return Ok(0);
    };
    let Some((_, need, opt)) = CREDS.iter().find(|(n, _, _)| *n == p) else { return connect_custom(&p, forget) };
    if forget {
        for v in need.iter().chain(opt.iter()) {
            if creds::remove(v)? {
                println!("Removed {v} from the keyring");
            }
        }
        return Ok(0);
    }
    for v in need.iter() {
        if std::env::var_os(v).is_some() {
            eprintln!("\x1b[33mnote: {v} is set in your environment, which wins over the keyring\x1b[0m");
        }
    }
    let show = |url: &str| {
        let opened = !c::headless() && c::open_browser(url);
        eprintln!("{} {url}", if opened { "Opened in your browser (or open it yourself):\n " } else { "Open this page:\n " });
    };
    match p.as_str() {
        "openrouter" => {
            let pkce = c::Pkce::new();
            let code = if headless || c::headless() {
                show(&c::openrouter_auth_url(&pkce, None, limit));
                read_secret("Paste the code OpenRouter shows: ")?
            } else {
                let (cb, wait) = c::callback_listener().await?;
                show(&c::openrouter_auth_url(&pkce, Some(&cb), limit));
                eprintln!("Waiting for you to approve in the browser (5 minutes)…");
                let (code, state) = tokio::time::timeout(std::time::Duration::from_secs(300), wait).await.context("timed out waiting for the browser")??;
                if state != pkce.state {
                    bail!("the callback's state does not match this login; try again");
                }
                code
            };
            let key = c::openrouter_exchange(&code, &pkce.verifier).await?;
            let info = c::openrouter_check(&key).await?;
            creds::set("OPENROUTER_API_KEY", &key)?;
            println!("Connected to OpenRouter: {info}. Saved in the OS keyring.");
            if limit.is_none() {
                println!("Tip: keys without a credit limit can spend your whole balance; set one at https://openrouter.ai/settings/keys or reconnect with --limit.");
            }
        }
        "cloudflare" => {
            show(c::CLOUDFLARE_TOKEN_URL);
            eprintln!("{}", c::CLOUDFLARE_STEPS);
            let token = read_secret("Paste the token: ")?;
            let accts = c::cloudflare_accounts(&token).await?;
            let (id, name) = if accts.len() == 1 {
                accts[0].clone()
            } else {
                for (i, (_, n)) in accts.iter().enumerate() {
                    eprintln!("  {}. {n}", i + 1);
                }
                let n: usize = read_line("Account number: ")?.parse().context("type a number from the list")?;
                accts.get(n.wrapping_sub(1)).cloned().context("no such account")?
            };
            let gw = read_line("AI Gateway id (Enter for the default gateway): ")?;
            creds::set("CF_API_TOKEN", &token)?;
            creds::set("CF_ACCOUNT_ID", &id)?;
            if gw.is_empty() {
                creds::remove("CF_GATEWAY_ID")?;
            } else {
                creds::set("CF_GATEWAY_ID", &gw)?;
            }
            println!("Connected to Cloudflare account {name}. Saved in the OS keyring. Models look like cloudflare/<provider>/<model>, e.g. cloudflare/openai/gpt-5-mini.");
        }
        _ => {
            let page = if p == "tavily" { "https://app.tavily.com/home" } else { "https://console.anthropic.com/settings/keys" };
            show(page);
            let key = read_secret("Paste the API key: ")?;
            if key.is_empty() {
                bail!("no key pasted");
            }
            creds::set(need[0], &key)?;
            println!("Saved {} in the OS keyring.", need[0]);
        }
    }
    Ok(0)
}

/// Runs `telar run --worktree` once per model, in parallel, then compares the results.
async fn arena(task: String, models: Vec<String>, mode: Mode, profile: String, trust: bool, max_cost: Option<f64>, cwd: Option<PathBuf>) -> Result<i32> {
    if !(2..=4).contains(&models.len()) {
        bail!("give 2 to 4 models with -m");
    }
    let cwd = cwd.unwrap_or(std::env::current_dir()?);
    let id = format!("arena-{}", session::new_id());
    eprintln!("Arena {id}: {} models in their own worktrees…", models.len());
    // Each signal to end goes on to the runs, and each run ends itself: this waits for them, to
    // show what is left. A second one makes them end on the spot.
    let (tx, stop) = tokio::sync::watch::channel(0);
    tokio::spawn(async move { loop { tx.send_replace(telar::workspace::interrupted().await); } });
    let runs = models.iter().map(|m| {
        let mut c = tokio::process::Command::new(std::env::current_exe().unwrap());
        c.args(["run", "--worktree", "--json", "--arena", &id, "--mode", mode.name(), "--profile", &profile, "-m", m, "--cwd"]).arg(&cwd);
        if trust {
            c.arg("--trust");
        }
        if let Some(c2) = max_cost {
            c.args(["--max-cost", &c2.to_string()]);
        }
        c.arg(&task).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
        // Out of reach of the terminal's Ctrl+C, which would come on top of the one sent here.
        #[cfg(unix)]
        c.process_group(0);
        let (run, mut stop) = (c.spawn(), stop.clone());
        async move {
            let run = run?;
            let pid = run.id();
            let end = run.wait_with_output();
            tokio::pin!(end);
            loop {
                tokio::select! {
                    o = &mut end => return o,
                    Ok(()) = stop.changed() => if let Some(pid) = pid {
                        let _ = tokio::process::Command::new("kill").arg(pid.to_string()).status().await;
                    }
                }
            }
        }
    });
    let outs = futures_util::future::join_all(runs).await;
    let why = |o: &std::process::Output| String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("telar: ").to_string();
    let ran: Vec<_> = telar::worktree::Worktree::list().into_iter().filter(|w| w.arena.as_deref() == Some(&id)).collect();
    let stopped = *stop.borrow();
    if ran.is_empty() {
        if stopped != 0 {
            return Ok(stopped);
        }
        bail!("no run started: {}", outs.iter().flatten().map(why).next().unwrap_or_default());
    }
    let mut left: Vec<&str> = ran.iter().map(|w| w.model.as_str()).collect();
    for (m, o) in models.iter().zip(&outs) {
        match left.iter().position(|l| l == m) {
            Some(i) => drop(left.remove(i)),
            None => println!("{m} did not start: {}", o.as_ref().map_or_else(|e| e.to_string(), why)),
        }
    }
    let mut ok = 0;
    for w in ran {
        let evs = Session::read(&session::data_home().join("sessions").join(&w.id)).unwrap_or_default();
        let (end, cost) = evs.iter().rev().find_map(|e| match e {
            Ev::Done { reason, cost, .. } => Some((reason.clone(), *cost)),
            Ev::Error { message } => Some((format!("error: {}", message.chars().take(60).collect::<String>()), 0.0)),
            _ => None,
        }).unwrap_or_else(|| {
            // A run that was stopped has no totals in its log, only what each request used.
            let cost = |e: &Ev| match if let Ev::Subagent { ev, .. } = e { ev } else { e } {
                Ev::Usage { cost, .. } => cost.unwrap_or_default(),
                _ => 0.0,
            };
            (if stopped != 0 { "stopped" } else { "unfinished" }.into(), evs.iter().map(cost).sum())
        });
        ok += (end == "done") as u32;
        let s = w.stat().unwrap_or_default();
        println!("{}  {:<40} {:<12} ${:.4}  {} +{} -{}", w.id, w.model, end, cost, count(s.files as usize, "file"), s.added, s.removed);
    }
    println!("Keep one: telar worktree apply <id>   Then delete the rest: telar worktree trash --arena {id}");
    Ok(if stopped != 0 { stopped } else if ok > 0 { 0 } else { 1 })
}

fn curator_cmd(what: CuratorCmd) -> Result<i32> {
    use telar::{curator, memory};
    let here = |cwd: Option<PathBuf>| -> Result<PathBuf> { Ok(std::fs::canonicalize(cwd.unwrap_or(std::env::current_dir()?))?) };
    let like = |p: &memory::Proposal| p.like().map(|l| format!("{} {} in {}", if l.same_name { "same name as the installed" } else { "resembles" }, l.name, l.path.display()));
    match what {
        CuratorCmd::List => {
            let ps = memory::proposals();
            if ps.is_empty() {
                println!("No proposed skills. Agents propose them with propose_skill after tricky tasks.");
            }
            for p in ps {
                println!("{:<28} {}\n{:<28} from {}", p.name, memory::plain(&p.description), "", p.project);
                if let Some(l) = like(&p) {
                    println!("{:<28} {l}", "");
                }
            }
        }
        CuratorCmd::Show { name } => {
            let p = memory::find(&name)?;
            println!("{}", memory::plain(&format!("{}: {}\nfrom {}{}\n\n{}", p.name, p.description, p.project, like(&p).map(|l| format!("\n{l}")).unwrap_or_default(), p.instructions)));
            for (user, how) in [(false, "--force"), (true, "--user --force")] {
                if let Some(old) = p.replaces(user) {
                    println!("\n`telar curator accept {name} {how}` replaces {}:\n\n{}", old.path.display(), memory::plain(&curator::diff(&old.text, &p.text())));
                }
            }
        }
        CuratorCmd::Accept { name, user, force } => println!("Installed {}. It loads in new sessions.", memory::accept(&name, user, force)?.display()),
        CuratorCmd::Reject { name } => {
            memory::reject(&name)?;
            println!("Deleted the proposal {name}.");
        }
        CuratorCmd::Check { days, cwd } => {
            let cwd = here(cwd)?;
            print!("{}", curator::check(&cwd, perm::is_trusted(&cwd), days));
            let away: Vec<String> = curator::archived(&cwd).into_iter().map(|a| a.name).collect();
            if !away.is_empty() {
                println!("\nArchived: {}. Bring one back with: telar curator restore <name>", away.join(", "));
            }
        }
        CuratorCmd::Archive { name, cwd } => {
            let at = curator::archive(&here(cwd)?, &name)?;
            println!("Archived {name}. New sessions don't load it. To put it back in {}: telar curator restore {name}", at.display());
        }
        CuratorCmd::Restore { name, cwd } => println!("Restored {}. It loads in new sessions.", curator::restore(&here(cwd)?, &name)?.display()),
    }
    Ok(0)
}

fn recipe_cmd(what: RecipeCmd) -> Result<i32> {
    let here = |cwd: Option<PathBuf>| -> Result<PathBuf> { Ok(std::fs::canonicalize(cwd.unwrap_or(std::env::current_dir()?))?) };
    match what {
        RecipeCmd::List { cwd } => {
            let rs = telar::recipe::list(&here(cwd)?);
            if rs.is_empty() {
                println!("No recipes. Add one as .telar/recipes/<name>.toml, with prompt = \"...\" and optional model, mode, max_cost and [params].");
            }
            for r in rs {
                let params: Vec<String> = r.params.iter().map(|(k, v)| if v.is_empty() { format!("{k}=…") } else { format!("{k}={v}") }).collect();
                println!("{:<20} {}{}", r.name, r.description, if params.is_empty() { String::new() } else { format!(" ({})", params.join(", ")) });
            }
        }
        RecipeCmd::Show { name, cwd } => {
            let r = telar::recipe::find(&here(cwd)?, &name)?;
            print!("# {}\n{}", r.path.display(), std::fs::read_to_string(&r.path)?);
        }
    }
    Ok(0)
}

fn schedule_cmd(what: ScheduleCmd) -> Result<i32> {
    use telar::recipe::{self, Schedule};
    match what {
        ScheduleCmd::Add { name, recipe: rname, at, cwd, param, model, max_cost, dry_run } => {
            let cwd = std::fs::canonicalize(cwd.unwrap_or(std::env::current_dir()?))?;
            let r = recipe::find(&cwd, &rname)?;
            r.render(&param)?; // missing parameters fail now, not at 9am
            let s = Schedule { name, at, recipe: rname, cwd, params: param, model, max_cost: max_cost.or(r.max_cost).unwrap_or(recipe::DEFAULT_MAX_COST), next: None };
            let out = s.add(dry_run)?;
            if dry_run {
                println!("{out}");
            } else {
                println!("Scheduled {} ({}). Next run: {out}. Spend limit ${} a run.\nRuns are sessions like any other (telar sessions, or the app). Keys must come from telar connect: a timer doesn't see your shell's environment.", s.name, s.at, s.max_cost);
            }
        }
        ScheduleCmd::List => {
            let ss = recipe::schedules();
            if ss.is_empty() {
                println!("No schedules. Add one with: telar schedule add <name> --recipe <recipe> --at 'Mon..Fri 09:00'");
            }
            for s in ss {
                println!("{:<20} {:<20} recipe {:<16} next {}  {}", s.name, s.at, s.recipe, s.next.as_deref().unwrap_or("?"), s.cwd.display());
            }
        }
        ScheduleCmd::Remove { name } => {
            recipe::remove(&name)?;
            println!("Removed the schedule {name}.");
        }
        ScheduleCmd::Run { name } => {
            recipe::run_now(&name)?;
            println!("Started {name}. It shows in telar sessions when it begins.");
        }
    }
    Ok(0)
}

fn worktree_cmd(what: WorktreeCmd) -> Result<i32> {
    use telar::worktree::Worktree;
    // Deleting the folder under a session would take its next changes along.
    let closed = |w: &Worktree| {
        if Session::running(&session::data_home().join("sessions").join(&w.id)) == Some(true) {
            bail!("session {} is still open, in the app or another terminal. Close it first, or apply its worktree there.", w.id);
        }
        Ok(())
    };
    match what {
        WorktreeCmd::List => {
            let all = Worktree::list();
            if all.is_empty() {
                println!("No worktrees. Start one with: telar run --worktree or telar arena");
            }
            for w in all {
                let s = w.stat().map(|s| format!("{} +{} -{}", count(s.files as usize, "file"), s.added, s.removed)).unwrap_or_else(|e| format!("{e:#}"));
                let arena = w.arena.as_deref().map(|a| format!(" · arena {a}")).unwrap_or_default();
                println!("{}  {}  {}{}\n    {}  {}", w.id, w.model, s, arena, w.path.display(), w.task.chars().take(70).collect::<String>().replace('\n', " "));
            }
        }
        WorktreeCmd::Diff { id } => std::io::stdout().write_all(&Worktree::find(&id)?.diff()?)?,
        WorktreeCmd::Apply { id, keep } => {
            let w = Worktree::find(&id)?;
            if !keep {
                closed(&w)?;
            }
            let s = w.apply()?;
            println!("Applied {} (+{} -{}) to {}. Nothing is committed.", count(s.files as usize, "file"), s.added, s.removed, w.repo.display());
            if !keep {
                w.trash()?;
            }
        }
        WorktreeCmd::Trash { id, arena } => {
            let hit: Vec<_> = match (id, arena) {
                (Some(id), _) => vec![Worktree::find(&id)?],
                (None, a) => Worktree::list().into_iter().filter(|w| w.arena == a).collect(),
            };
            if hit.is_empty() {
                bail!("no worktrees of that arena run (see telar worktree list)");
            }
            hit.iter().try_for_each(closed)?;
            for w in hit {
                w.trash()?;
                println!("Deleted {} and branch {}.", w.path.display(), w.branch);
            }
        }
    }
    Ok(0)
}

fn sessions() -> Result<i32> {
    let root = session::data_home().join("sessions");
    let mut ids: Vec<_> = std::fs::read_dir(&root).map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
    ids.sort();
    if ids.is_empty() {
        println!("No sessions yet. Start one with: telar run \"...\"");
    }
    let home = session::home();
    for dir in ids.iter().rev().take(20) {
        let evs = Session::read(dir).unwrap_or_default();
        // The first user message is the <env> note followed by the task.
        let task = evs.iter().find_map(|e| if let Ev::User { text, .. } = e { Some(text.rsplit("</env>").next().unwrap_or("").trim().replace('\n', " ")) } else { None });
        let end = evs.iter().rev().find_map(|e| match e {
            Ev::Done { reason, .. } => Some(reason.clone()),
            Ev::Error { .. } => Some("error".into()),
            _ => None,
        });
        let end = end.unwrap_or_else(|| if Session::running(dir) == Some(true) { "running" } else { "unfinished" }.into());
        let cwd = evs.iter().find_map(|e| if let Ev::SessionStart { cwd, repo, .. } = e { Some(PathBuf::from(repo.as_ref().unwrap_or(cwd))) } else { None }).unwrap_or_default();
        let cwd = cwd.strip_prefix(&home).map(|p| PathBuf::from("~").join(p)).unwrap_or(cwd);
        let when = std::fs::metadata(dir.join("events.jsonl")).and_then(|m| m.modified()).ok().and_then(|t| jiff::Timestamp::try_from(t).ok());
        let when = when.map(|t| jiff::tz::TimeZone::system().to_datetime(t).strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
        println!("{}  {when:<16}  {end:<13} {}  ({})", dir.file_name().unwrap().to_string_lossy(), task.unwrap_or_default().chars().take(60).collect::<String>(), cwd.display());
    }
    Ok(0)
}
