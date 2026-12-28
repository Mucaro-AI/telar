//! Agent-maintained memory and the skill curator.
//!
//! Memory is two short Markdown lists the agent keeps with the `memory` tool: one for the
//! project (`.telar/memory.md`) and one for every project (`~/.config/telar/memory.md`).
//! Both load into the system prompt of new sessions; a save mid-session does not change
//! the running session's prompt, so the cached prefix stays stable.
//!
//! Skills the agent writes with `propose_skill` wait in `<data>/curator/<name>/SKILL.md`
//! and do not load until the user accepts one (`telar curator accept`, or the app). That
//! keeps a prompt-injected session from planting instructions in later ones.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Characters per memory file. A full memory makes the agent consolidate.
pub const LIMIT: usize = 3000;

pub fn file(root: &Path, scope: &str) -> Result<PathBuf> {
    Ok(match scope {
        "project" => root.join(".telar/memory.md"),
        "user" => crate::perm::config_home().join("memory.md"),
        s => bail!("scope must be project or user, not {s:?}"),
    })
}

/// The entries of a memory file: its `- ` lines.
pub fn entries(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| l.strip_prefix("- ")).map(String::from).collect()
}

fn looks_secret(s: &str) -> bool {
    // ponytail: common key shapes only; a real scanner if memory ever syncs anywhere.
    regex::Regex::new(r"(sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY|eyJ[A-Za-z0-9_-]{20,}\.)").unwrap().is_match(s)
}

/// `add` a line, `replace` the one line containing `old`, or `remove` it. Everything else in
/// the file stays: people keep headings and notes of their own there.
pub fn update(path: &Path, action: &str, text: &str, old: &str) -> Result<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if looks_secret(&text) {
        bail!("that looks like a key or token; memory must never hold secrets");
    }
    let mut whole = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Writing now would replace what is in it.
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let lines = entries(path);
    let one = |lines: &[String]| -> Result<usize> {
        if old.trim().is_empty() {
            bail!("old: give part of the entry to change");
        }
        let hits: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains(old)).map(|(i, _)| i).collect();
        match hits[..] {
            [i] => Ok(i),
            [] => bail!("no entry contains {old:?}. Entries:\n- {}", lines.join("\n- ")),
            _ => bail!("{} entries contain {old:?}; give more of the one you mean", hits.len()),
        }
    };
    match action {
        "add" if text.is_empty() => bail!("text is empty"),
        "add" if lines.contains(&text) => return Ok("Already in memory.".into()),
        "add" => {
            if !whole.is_empty() && !whole.ends_with('\n') {
                whole.push('\n');
            }
            whole.push_str(&format!("- {text}\n"));
        }
        "replace" | "remove" => {
            let at = one(&lines)?;
            let mut n = 0;
            let new = if action == "replace" { format!("- {text}\n") } else { String::new() };
            whole = whole.split_inclusive('\n').map(|l| {
                n += l.starts_with("- ") as usize;
                if l.starts_with("- ") && n == at + 1 { new.as_str() } else { l }
            }).collect();
        }
        a => bail!("action must be add, replace or remove, not {a:?}"),
    }
    // Only the entries count: the agent can't make room in what others wrote.
    let size: usize = whole.lines().filter(|l| l.starts_with("- ")).map(|l| l.len() + 1).sum();
    if size > LIMIT && action != "remove" {
        bail!("memory is full ({size} of {LIMIT} characters). Merge or remove entries first (replace, remove).");
    }
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, &whole)?;
    Ok(format!("Saved ({size} of {LIMIT} characters). New sessions load it."))
}

/// A skill the agent proposed, waiting for review.
#[derive(Debug, serde::Serialize)]
pub struct Proposal {
    pub name: String,
    pub description: String,
    /// The project it was written in; `accept` puts it there unless told `--user`.
    pub project: String,
    pub instructions: String,
}

fn curator() -> PathBuf {
    crate::session::data_home().join("curator")
}

fn valid(name: &str) -> Result<()> {
    if !regex::Regex::new("^[a-z0-9][a-z0-9-]{0,63}$").unwrap().is_match(name) {
        bail!("skill names are lowercase letters, digits and dashes (up to 64), like fix-flaky-tests");
    }
    Ok(())
}

pub fn propose(project: &Path, name: &str, description: &str, instructions: &str) -> Result<String> {
    valid(name)?;
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if description.is_empty() || instructions.trim().is_empty() {
        bail!("a skill needs a description (when to use it) and instructions");
    }
    if looks_secret(instructions) || looks_secret(&description) {
        bail!("that looks like a key or token; skills must never hold secrets");
    }
    let dir = curator().join(name);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: {description}\nproject: {}\n---\n\n{}\n", project.display(), instructions.trim()))?;
    Ok(format!("Proposed skill {name}. The user reviews it (telar curator, or Memory in the app) before it loads; it is not available yet."))
}

pub fn proposals() -> Vec<Proposal> {
    let mut out: Vec<Proposal> = std::fs::read_dir(curator()).into_iter().flatten().flatten().filter_map(|e| {
        let text = std::fs::read_to_string(e.path().join("SKILL.md")).ok()?;
        let (meta, body) = crate::tree::front_matter(&text);
        Some(Proposal {
            name: e.file_name().to_string_lossy().into_owned(),
            description: meta.get("description").cloned().unwrap_or_default(),
            project: meta.get("project").cloned().unwrap_or_default(),
            instructions: body.trim().to_string(),
        })
    }).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn find(name: &str) -> Result<Proposal> {
    proposals().into_iter().find(|p| p.name == name).with_context(|| format!("no proposed skill {name:?} (see telar curator list)"))
}

/// Moves a proposal into the project's `.telar/skills` (or the user's), where it loads.
pub fn accept(name: &str, user: bool, force: bool) -> Result<PathBuf> {
    let p = find(name)?;
    let base = if user { crate::perm::config_home() } else if p.project.is_empty() { bail!("{name} has no project; accept it with --user") } else { PathBuf::from(&p.project).join(".telar") };
    let dir = base.join("skills").join(name);
    if dir.exists() && !force {
        bail!("{} already exists; pass --force to replace it", dir.display());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: {}\n---\n\n{}\n", p.description, p.instructions))?;
    reject(name)?;
    Ok(dir)
}

pub fn reject(name: &str) -> Result<()> {
    valid(name)?;
    std::fs::remove_dir_all(curator().join(name)).with_context(|| format!("no proposed skill {name:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_adds_replaces_removes_and_refuses_secrets() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(".telar/memory.md");
        update(&f, "add", "Tests run with  cargo test -p core", "").unwrap();
        update(&f, "add", "User prefers short replies", "").unwrap();
        assert_eq!(update(&f, "add", "User prefers short replies", "").unwrap(), "Already in memory.");
        update(&f, "replace", "Tests run with cargo nextest", "cargo test").unwrap();
        assert!(update(&f, "remove", "", "nothing like this").unwrap_err().to_string().contains("no entry contains"));
        update(&f, "remove", "", "short replies").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "- Tests run with cargo nextest\n");
        std::fs::write(&f, "# Mine\n\nRead this first.\n- Tests run with cargo nextest\n- old one\n\n## Later\n* not an entry").unwrap();
        update(&f, "add", "new one", "").unwrap();
        update(&f, "remove", "", "old one").unwrap();
        update(&f, "replace", "Tests run with make", "nextest").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "# Mine\n\nRead this first.\n- Tests run with make\n\n## Later\n* not an entry\n- new one\n");
        assert!(update(&f, "add", "key is sk-or-v1-0123456789abcdef0123", "").unwrap_err().to_string().contains("secret"));
        assert!(update(&f, "add", &"x".repeat(LIMIT), "").unwrap_err().to_string().contains("memory is full"));
    }
}
