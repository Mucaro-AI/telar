//! Starting a session: the one way `telar run`, the app and `telar acp` do it. It goes in
//! steps because each of them has something to do in between. `open` reads the folder's
//! trust and settings, which the caller then changes to what its user asked for; `connect`
//! finds the models; `begin` makes the session and its worktree; `agent` logs the start and
//! loads the rest, which can take a while.

use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::sync::Arc;

use crate::agent::Agent;
use crate::perm::{self, Mode, Perm, Settings};
use crate::profile::Profile;
use crate::providers::Provider;
use crate::session::{self, Ev, Session};
use crate::tree::Tree;
use crate::workspace::{Sandbox, Workspace, sandbox_ready};
use crate::worktree::Worktree;

#[derive(Clone)]
pub struct Setup {
    pub ws: Workspace,
    pub trusted: bool,
    /// Why what a trusted folder brings is off all the same, for the user.
    pub note: Option<String>,
    /// Trusted for this session only, whatever is in it.
    trust: bool,
    pub perm: Perm,
    /// From settings.toml, until the caller changes them for this session.
    pub settings: Settings,
    pub profile: Profile,
    /// The folder of the session this one continues.
    pub prior: Option<PathBuf>,
    /// Takes over only what came before the user's message with this number, from 0.
    pub rewind: Option<usize>,
    /// MCP servers besides the configured ones: an editor brings its own.
    pub servers: Vec<crate::mcp::Config>,
    models: Option<(Arc<Provider>, Option<Arc<Provider>>)>,
}

/// A session that exists, with its worktree and sandbox, but has no agent yet.
pub struct Started {
    pub session: Session,
    pub worktree: Option<Worktree>,
    pub setup: Setup,
    /// The conversation of the session it continues.
    before: Vec<Ev>,
}

impl Setup {
    /// `trust`: trust the folder for this session only.
    pub fn open(ws: Workspace, mode: Mode, trust: bool) -> Result<Self> {
        let trusted = trust || perm::is_trusted(&ws.root);
        let mut perm = Perm::new(mode);
        let settings = perm::load_settings(&mut perm, &ws.root, trusted)?;
        let note = if trusted { settings.note() } else { perm::changed_note(&ws.root) };
        Ok(Self { ws, trusted, note, trust, perm, settings, profile: Profile::default(), prior: None, rewind: None, servers: vec![], models: None })
    }

    /// Finds the models. Called before `begin`, a wrong name, a missing key or a missing sandbox
    /// leaves no session behind; `agent` does it for a caller that can't wait for the network
    /// first, and there a missing key shows in the conversation.
    pub async fn connect(&mut self) -> Result<()> {
        self.find_models().await?;
        match &self.models {
            Some((main, _)) if self.settings.fallback.is_empty() => main.ready(),
            _ => Ok(()),
        }
    }

    async fn find_models(&mut self) -> Result<()> {
        self.sandbox()?;
        let main = Arc::new(Provider::resolve(self.model()?).await?);
        let small = match &self.settings.small {
            Some(s) => Some(Arc::new(Provider::resolve(s).await.with_context(|| format!("small model {s}"))?)),
            None => None,
        };
        self.models = Some((main, small));
        Ok(())
    }

    fn model(&self) -> Result<&str> {
        self.settings.model.as_deref().context("no model: pass --model provider/model, set TELAR_MODEL, or set `model` in ~/.config/telar/settings.toml")
    }

    /// The sandbox to run commands in, once it is known to work. A container is one already.
    fn sandbox(&self) -> Result<Option<Sandbox>> {
        let sb = self.settings.sandbox.clone().filter(|_| self.ws.guest.is_none());
        if sb.is_some() {
            sandbox_ready()?;
        }
        Ok(sb)
    }

    /// The worktree the continued session ran in. The new one goes on there, where its work is.
    pub fn kept(&self) -> Option<Worktree> {
        self.prior.as_ref().and_then(|d| Worktree::of_session(d, &self.ws.root))
    }

    /// Makes the session. `worktree` gives it a new git worktree: its task, and the arena run
    /// it belongs to. Trust and settings stay those of the folder it was started from.
    pub fn begin(mut self, worktree: Option<(&str, Option<String>)>) -> Result<Started> {
        let sandbox = self.sandbox()?;
        let kept = self.kept();
        if self.ws.guest.is_some() && (kept.is_some() || worktree.is_some()) {
            bail!("a session in a git worktree can't run in a container: only the project folder is mounted there");
        }
        let model = self.model()?;
        let (before, bad) = self.prior.as_deref().map(Session::load).transpose().context("reading the session to continue")?.unwrap_or_default();
        let session = Session::create(&session::data_home())?;
        let worktree = match (kept, worktree) {
            (Some(w), _) => w.hand_to(&session.id).map(Some),
            (None, Some((task, arena))) => Worktree::create(&self.ws.root, &session.id, model, task, arena).map(Some),
            (None, None) => Ok(None),
        };
        // An empty session would be the one `--resume last` picks.
        let worktree = worktree.inspect_err(|_| drop(std::fs::remove_dir_all(&session.dir)))?;
        if let Some(w) = &worktree {
            let from = std::mem::replace(&mut self.ws, Workspace::new(&w.cwd)?);
            // It can hold other files: those of an older commit, or what an earlier session wrote.
            if self.trusted && !self.trust && !perm::trusts_copy(&from.root, &self.ws.root) {
                self.trusted = false;
                self.note = Some(format!("The hooks, MCP servers or settings in this session's worktree aren't the ones you trusted, so they are off. Check them, then run `telar trust {}` to turn them on.", self.ws.root.display()));
            }
        }
        if let Some(sb) = sandbox {
            self.ws.set_sandbox(sb)?;
            self.perm.sandboxed = true;
        }
        let mut before = session::carried(before, self.rewind, &self.ws.root);
        before.extend(session::skipped(bad));
        Ok(Started { session, worktree, setup: self, before })
    }
}

impl Started {
    /// The agent, its harness tree, and `task` as the model gets it. `on` sees the events
    /// that belong at the start of the log, as they are written.
    pub async fn agent(self, task: &str, on: &mut dyn FnMut(&Ev)) -> Result<(Agent, Tree, String)> {
        let Self { mut session, worktree, setup: mut s, before } = self;
        let start = Ev::SessionStart {
            session: session.id.clone(),
            model: s.model()?.into(),
            cwd: s.ws.root.display().to_string(),
            mode: s.perm.mode.name().into(),
            trusted: s.trusted,
            from: s.prior.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()),
            profile: s.profile.name().into(),
            repo: worktree.map(|w| w.repo.display().to_string()),
        };
        session.log(&start)?;
        on(&start);
        if let Some(message) = s.note.take() {
            let note = Ev::Notice { message };
            session.log(&note)?;
            on(&note);
        }
        for message in perm::problems(&s.ws.root, s.trusted) {
            let note = Ev::Notice { message };
            session.log(&note)?;
            on(&note);
        }
        before.iter().try_for_each(|ev| session.log(ev))?;
        before.iter().filter(|ev| matches!(ev, Ev::Notice { .. })).for_each(&mut *on);
        if s.prior.is_some() {
            session.log(&Ev::Status { state: session::State::Idle })?; // the copy ends here
        }
        let evs = Session::read(&session.dir)?; // read back, since the log hides secrets
        let (msgs, ctx) = (session::messages(&evs), crate::compact::Ctx::from_events(&evs));
        if s.models.is_none() {
            s.find_models().await?;
        }
        let (provider, small) = s.models.context("no model")?;
        let crate::context::Harness { tools, tree, system } = crate::context::harness(s.ws, session.dir.join("out"), s.trusted, s.profile, s.servers).await;
        for st in &tools.mcp.status {
            let ev = Ev::Mcp { server: st.server.clone(), ok: st.ok, tools: st.tools, error: st.error.clone() };
            session.log(&ev)?;
            on(&ev);
        }
        let (text, shell) = tree.expand(task.trim());
        let first = crate::context::first_message(&tools, &msgs, text.trim());
        let checkpoints = crate::checkpoint::Checkpoints::new(&session::data_home(), &tools.ws.root);
        let mut agent = Agent::new(provider, tools, s.perm, session, system);
        agent.msgs = msgs;
        agent.ctx = ctx;
        agent.checkpoints = Some(checkpoints);
        agent.hooks = tree.hooks.clone();
        agent.shell = shell;
        agent.tree = tree.clone();
        agent.profile = s.profile;
        agent.small = small;
        agent.fallback = s.settings.fallback;
        agent.opts.effort = s.settings.effort;
        agent.opts.max_cost = s.settings.max_cost;
        Ok((agent, tree, first))
    }
}
