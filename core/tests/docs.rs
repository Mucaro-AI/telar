//! docs/reference.md lists what the code has: every settings key and every command, no more.

use std::collections::BTreeSet;
use telar::perm::SettingsFile;

/// The first cell of each table row under the heading `## <title>`.
fn listed(title: &str) -> BTreeSet<String> {
    let page = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/reference.md")).unwrap();
    let part = page.split("\n## ").find(|s| s.lines().next() == Some(title)).unwrap();
    part.lines().filter_map(|l| l.strip_prefix("| `")?.split('`').next()).map(String::from).collect()
}

fn keys(v: &serde_json::Value, at: &str, out: &mut BTreeSet<String>) {
    match v.as_object() {
        Some(o) => o.iter().for_each(|(k, v)| keys(v, &format!("{at}{}{k}", if at.is_empty() { "" } else { "." }), out)),
        None => drop(out.insert(at.into())),
    }
}

#[test]
fn the_reference_lists_every_settings_key() {
    // An unset key serializes as null, so all are there; only `projects` needs an entry.
    let s = SettingsFile { projects: [("<folder>".to_string(), Default::default())].into(), ..Default::default() };
    let mut accepted = BTreeSet::new();
    keys(&serde_json::to_value(s).unwrap(), "", &mut accepted);
    assert_eq!(listed("settings.toml"), accepted);
}

#[test]
fn the_reference_lists_every_command() {
    let help = std::process::Command::new(env!("CARGO_BIN_EXE_telar")).arg("--help").output().unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let commands = help.split("Commands:\n").nth(1).unwrap().lines().take_while(|l| !l.is_empty());
    let names: BTreeSet<String> = commands.filter_map(|l| l.split_whitespace().next()).filter(|c| *c != "help").map(|c| format!("telar {c}")).collect();
    assert_eq!(listed("Commands"), names);
}
