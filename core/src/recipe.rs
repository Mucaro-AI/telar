//! Recipes and scheduled runs.
//!
//! A recipe is a saved run: a prompt with `{{name}}` parameters, plus the model, mode,
//! profile, spend limit and worktree setting to run it with. Recipes live in
//! `.telar/recipes/<name>.toml` (project) and `~/.config/telar/recipes/<name>.toml`
//! (user); the project's wins by name. `telar run --recipe <name> --param k=v`.
//!
//! A schedule runs a recipe at set times with a systemd user timer, so it runs whether or
//! not the app is open, and `Persistent=true` catches up after the machine was off.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    #[serde(skip_deserializing)]
    pub name: String,
    /// Where it was found; a project recipe's mode applies only in a trusted folder.
    #[serde(skip_deserializing)]
    pub path: PathBuf,
    #[serde(skip_deserializing)]
    pub project: bool,
    #[serde(default)]
    pub description: String,
    pub prompt: String,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub profile: Option<String>,
    pub max_cost: Option<f64>,
    #[serde(default)]
    pub worktree: bool,
    /// Parameter name to default value; an empty default means the run must give one.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
}

/// Every recipe for this project, user ones first, the project's replacing them by name.
pub fn list(root: &Path) -> Vec<Recipe> {
    let mut all = BTreeMap::new();
    for (dir, project) in [(crate::perm::config_home().join("recipes"), false), (root.join(".telar/recipes"), true)] {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "toml") {
                continue;
            }
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            match std::fs::read_to_string(&p).map_err(anyhow::Error::from).and_then(|t| Ok(toml::from_str::<Recipe>(&t)?)) {
                Ok(r) => {
                    all.insert(name.clone(), Recipe { name, path: p, project, ..r });
                }
                // A broken recipe still shows, so its error is seen where it is listed.
                Err(e) => {
                    all.insert(name.clone(), Recipe { name, path: p, project, description: format!("invalid: {e:#}"), ..Default::default() });
                }
            }
        }
    }
    all.into_values().collect()
}

pub fn find(root: &Path, name: &str) -> Result<Recipe> {
    let r = list(root).into_iter().find(|r| r.name == name).with_context(|| format!("no recipe {name:?} in {} or {}", root.join(".telar/recipes").display(), crate::perm::config_home().join("recipes").display()))?;
    if r.prompt.is_empty() {
        bail!("recipe {name}: {}", r.description);
    }
    Ok(r)
}

impl Recipe {
    /// Its model. In a folder that isn't trusted, a project's can't be another agent
    /// (`acp/...`): that program may run the project's own hooks and servers.
    pub fn model_for(&self, trusted: bool) -> Option<String> {
        self.model.clone().filter(|m| trusted || !self.project || !m.starts_with("acp/"))
    }

    /// The prompt with `{{name}}` filled from `given` (`k=v`) or the defaults.
    pub fn render(&self, given: &[String]) -> Result<String> {
        let mut vals = self.params.clone();
        for kv in given {
            let (k, v) = kv.split_once('=').with_context(|| format!("--param {kv:?}: write it as name=value"))?;
            if !vals.contains_key(k) {
                bail!("recipe {} has no parameter {k:?} (it has: {})", self.name, self.params.keys().cloned().collect::<Vec<_>>().join(", "));
            }
            vals.insert(k.into(), v.into());
        }
        let mut out = self.prompt.clone();
        for (k, v) in &vals {
            if v.is_empty() {
                bail!("recipe {} needs --param {k}=…", self.name);
            }
            out = out.replace(&format!("{{{{{k}}}}}"), v);
        }
        Ok(out)
    }
}

/// A recipe run on a systemd calendar spec (`OnCalendar=`), e.g. `Mon..Fri 09:00`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schedule {
    pub name: String,
    pub at: String,
    pub recipe: String,
    pub cwd: PathBuf,
    #[serde(default)]
    pub params: Vec<String>,
    pub model: Option<String>,
    pub max_cost: f64,
    /// The next run, from `systemd-analyze calendar`; filled by `schedules()`.
    #[serde(default, skip_deserializing)]
    pub next: Option<String>,
}

/// Unattended runs always have a spend limit: the recipe's, or this.
pub const DEFAULT_MAX_COST: f64 = 0.25;

fn unit_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| crate::session::home().join(".config")).join("systemd/user")
}

/// One ExecStart argument, quoted for systemd (`%` and `$` are its specifiers).
fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$"))
}

/// The next time `at` fires, which also checks that systemd understands it.
pub fn next_run(at: &str) -> Result<String> {
    let out = Command::new("systemd-analyze").args(["calendar", at]).output().context("scheduled runs need systemd (systemd-analyze was not found)")?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        bail!("{at:?} is not a schedule systemd understands. Examples: daily, hourly, Mon..Fri 09:00, *-*-* 18:30. ({})", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(text.lines().find_map(|l| l.trim().strip_prefix("Next elapse: ")).unwrap_or("never").to_string())
}

impl Schedule {
    /// The `.service` and `.timer` files. `exe` can be the app, as in the packages: with
    /// TELAR_CLI it runs the recipe, without it opens a window. The plain command ignores it.
    pub fn units(&self, exe: &Path) -> (String, String) {
        let meta = serde_json::to_string(self).unwrap();
        let mut args = vec![exe.display().to_string(), "run".into(), "--recipe".into(), self.recipe.clone(), "--cwd".into(), self.cwd.display().to_string(), "--max-cost".into(), self.max_cost.to_string()];
        if let Some(m) = &self.model {
            args.extend(["--model".into(), m.clone()]);
        }
        for p in &self.params {
            args.extend(["--param".into(), p.clone()]);
        }
        // systemd takes no quotes around this one, and doesn't start a unit that has them.
        let cwd = self.cwd.display().to_string();
        let exec = args.iter().map(|a| q(a)).collect::<Vec<_>>().join(" ");
        let service = format!("[Unit]\nDescription=Telar scheduled run {} (recipe {})\n# telar-schedule: {meta}\n\n[Service]\nType=oneshot\nWorkingDirectory={}\nEnvironment=TELAR_CLI=1\nExecStart={exec}\n", self.name, self.recipe, cwd.replace('%', "%%"));
        let timer = format!("[Unit]\nDescription=Telar schedule {}\n\n[Timer]\nOnCalendar={}\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n", self.name, self.at);
        (service, timer)
    }

    fn unit(name: &str) -> String {
        format!("telar-{name}")
    }

    /// Writes the units and starts the timer. With `dry_run`, only returns what it would write.
    pub fn add(&self, dry_run: bool) -> Result<String> {
        if !regex::Regex::new("^[a-z0-9][a-z0-9-]{0,63}$").unwrap().is_match(&self.name) {
            bail!("schedule names are lowercase letters, digits and dashes, like morning-triage");
        }
        // A recipe's name is a project's file name, and a new line in a unit is a new setting.
        let cwd = self.cwd.display().to_string();
        if [&self.recipe, &self.at, &cwd].into_iter().chain(&self.params).chain(&self.model).any(|s| s.contains(char::is_control)) {
            bail!("a schedule's recipe, folder, model and parameters can't hold a line break or another control character");
        }
        let next = next_run(&self.at)?;
        let (service, timer) = self.units(&std::env::current_exe()?);
        let (sf, tf) = (unit_dir().join(format!("{}.service", Self::unit(&self.name))), unit_dir().join(format!("{}.timer", Self::unit(&self.name))));
        if dry_run {
            return Ok(format!("{}\n{service}\n{}\n{timer}\nNext run: {next}", sf.display(), tf.display()));
        }
        if tf.exists() {
            bail!("a schedule named {} exists; remove it first (telar schedule remove {})", self.name, self.name);
        }
        std::fs::create_dir_all(unit_dir())?;
        std::fs::write(&sf, service)?;
        std::fs::write(&tf, timer)?;
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", "--now", &format!("{}.timer", Self::unit(&self.name))])?;
        Ok(next)
    }
}

fn systemctl(args: &[&str]) -> Result<()> {
    let out = Command::new("systemctl").arg("--user").args(args).output().context("scheduled runs need systemd (systemctl was not found)")?;
    if !out.status.success() {
        bail!("systemctl --user {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Telar's schedules, read back from their unit files.
pub fn schedules() -> Vec<Schedule> {
    let mut out: Vec<Schedule> = std::fs::read_dir(unit_dir()).into_iter().flatten().flatten().filter_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        if !(n.starts_with("telar-") && n.ends_with(".service")) {
            return None;
        }
        let text = std::fs::read_to_string(e.path()).ok()?;
        let mut s: Schedule = serde_json::from_str(text.lines().find_map(|l| l.strip_prefix("# telar-schedule: "))?).ok()?;
        s.next = next_run(&s.at).ok();
        Some(s)
    }).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn remove(name: &str) -> Result<()> {
    if !schedules().iter().any(|s| s.name == name) {
        bail!("no schedule {name:?} (see telar schedule list)");
    }
    let unit = Schedule::unit(name);
    let _ = systemctl(&["disable", "--now", &format!("{unit}.timer")]);
    for ext in ["timer", "service"] {
        let _ = std::fs::remove_file(unit_dir().join(format!("{unit}.{ext}")));
    }
    systemctl(&["daemon-reload"])
}

/// Starts a scheduled run now, in the background, as the timer would.
pub fn run_now(name: &str) -> Result<()> {
    if !schedules().iter().any(|s| s.name == name) {
        bail!("no schedule {name:?} (see telar schedule list)");
    }
    systemctl(&["start", "--no-block", &format!("{}.service", Schedule::unit(name))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_fills_params_and_names_what_is_missing() {
        let r = Recipe { name: "triage".into(), prompt: "Look at {{area}} for {{kind}} bugs".into(), params: [("area".into(), "src".into()), ("kind".into(), String::new())].into(), ..Default::default() };
        assert_eq!(r.render(&["kind=flaky".into()]).unwrap(), "Look at src for flaky bugs");
        assert!(r.render(&[]).unwrap_err().to_string().contains("needs --param kind"));
        assert!(r.render(&["nope=1".into(), "kind=x".into()]).unwrap_err().to_string().contains("no parameter \"nope\""));
    }

    #[test]
    fn schedule_units_quote_arguments() {
        let s = Schedule { name: "n".into(), at: "daily".into(), recipe: "r".into(), cwd: "/p q".into(), params: vec!["area=50% of $HOME".into()], model: None, max_cost: 0.25, next: None };
        let (service, timer) = s.units(Path::new("/bin/telar"));
        assert!(service.contains(r#"ExecStart="/bin/telar" "run" "--recipe" "r" "--cwd" "/p q" "--max-cost" "0.25" "--param" "area=50%% of $$HOME""#), "{service}");
        assert!(service.contains("\nWorkingDirectory=/p q\n"), "{service}");
        assert!(service.contains("\nEnvironment=TELAR_CLI=1\n"), "{service}");
        assert!(timer.contains("OnCalendar=daily\nPersistent=true"));
        let meta = service.lines().find_map(|l| l.strip_prefix("# telar-schedule: ")).unwrap();
        assert_eq!(serde_json::from_str::<Schedule>(meta).unwrap().params, s.params);
    }

    /// A project names its recipes, and a line of its own in the unit could run anything.
    #[test]
    fn a_schedule_takes_no_line_breaks() {
        let s = Schedule { name: "n".into(), at: "daily".into(), recipe: "r\nExecStartPre=/bin/x".into(), cwd: "/p".into(), params: vec![], model: None, max_cost: 0.25, next: None };
        assert!(s.add(true).unwrap_err().to_string().contains("line break"));
    }
}
