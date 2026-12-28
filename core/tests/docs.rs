//! docs/reference.md lists what the code has: every settings key and every command, no more.
//! docs/network.md does the same for the hosts.

use std::collections::BTreeSet;
use telar::perm::SettingsFile;

/// The first cell of each table row under the heading `## <title>`.
fn listed(title: &str) -> BTreeSet<String> {
    listed_in("reference.md", title)
}

fn listed_in(page: &str, title: &str) -> BTreeSet<String> {
    let page = std::fs::read_to_string(format!("{}/../docs/{page}", env!("CARGO_MANIFEST_DIR"))).unwrap();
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

/// docs/network.md names every address the program holds. Those it gets from the user or a
/// server aren't in the code, and the window may load nothing from the internet.
#[test]
fn the_network_page_lists_every_host_in_the_code() {
    let top = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let url = regex::Regex::new(r"https?://([a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,})").unwrap();
    let mut hosts = BTreeSet::new();
    for e in ["core/src", "app/src-tauri/src"].iter().flat_map(|d| ignore::Walk::new(format!("{top}/{d}"))).map(Result::unwrap).filter(|e| e.path().extension().is_some_and(|x| x == "rs")) {
        let text = std::fs::read_to_string(e.path()).unwrap();
        let code = text.split("#[cfg(test)]\nmod ").next().unwrap();
        for l in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
            hosts.extend(url.captures_iter(l).map(|c| c[1].to_string()));
        }
    }
    assert_eq!(listed_in("network.md", "Hosts in Telar's code"), hosts);

    let conf: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{top}/app/src-tauri/tauri.conf.json")).unwrap()).unwrap();
    let csp = conf["app"]["security"]["csp"].as_str().unwrap();
    assert!(!csp.contains("https:") && !csp.contains('*') && csp.replace("http://ipc.localhost", "").find("http:").is_none(), "{csp}");
}
