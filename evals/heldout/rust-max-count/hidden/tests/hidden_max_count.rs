use std::path::PathBuf;
use std::process::Command;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A folder with two files (and settings, if any); the tests run side by side, so each has its own.
fn dir(name: &str, settings: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("finder-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.txt"), "one x\ntwo\nthree x\nfour\nfive x\n6 X\nseven\n").unwrap();
    std::fs::write(d.join("b.txt"), "x1\nx2\nx3\n").unwrap();
    if !settings.is_empty() {
        std::fs::write(d.join(".finder"), settings).unwrap();
    }
    Dir(d)
}

/// Exit status, standard output and standard error.
fn run(d: &Dir, env: &[(&str, &str)], args: &str) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_finder"));
    for name in ["IGNORE_CASE", "COUNT", "CONTEXT", "WIDTH", "MAX_COUNT", "SETTINGS"] {
        c.env_remove(format!("FINDER_{name}"));
    }
    let out = c.args(args.split(' ')).envs(env.iter().copied()).current_dir(&d.0).output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
}

fn shown(d: &Dir, env: &[(&str, &str)], args: &str) -> String {
    let (code, out, err) = run(d, env, args);
    assert_eq!((code, err.as_str()), (0, ""), "{args}");
    out
}

#[test]
fn limits_every_file_by_itself() {
    let d = dir("files", "");
    assert_eq!(shown(&d, &[], "--max-count 2 x a.txt b.txt"), "a.txt:one x\na.txt:three x\nb.txt:x1\nb.txt:x2\n");
    assert_eq!(shown(&d, &[], "x b.txt --max-count=1"), "x1\n");
    assert_eq!(shown(&d, &[], "--max-count 9 x b.txt"), "x1\nx2\nx3\n");
    assert_eq!(shown(&d, &[], "--max-count 1 --max-count 2 x b.txt"), "x1\nx2\n");
}

#[test]
fn zero_is_no_limit() {
    let d = dir("zero", "max_count = 1\n");
    assert_eq!(shown(&d, &[], "x b.txt"), "x1\n");
    assert_eq!(shown(&d, &[], "--max-count 0 x b.txt"), "x1\nx2\nx3\n");
    assert_eq!(shown(&d, &[("FINDER_MAX_COUNT", "0")], "x b.txt"), "x1\nx2\nx3\n");
}

#[test]
fn the_first_place_that_has_it_wins() {
    let d = dir("places", "# mine\nmax_count = 1\n");
    assert_eq!(shown(&d, &[("FINDER_MAX_COUNT", "2")], "x b.txt"), "x1\nx2\n");
    assert_eq!(shown(&d, &[("FINDER_MAX_COUNT", "2")], "--max-count 3 x b.txt"), "x1\nx2\nx3\n");
}

#[test]
fn counts_stop_at_the_limit() {
    let d = dir("count", "");
    assert_eq!(shown(&d, &[], "--count --max-count 2 x a.txt b.txt"), "a.txt:2\nb.txt:2\n");
    assert_eq!(shown(&d, &[], "--count --max-count 4 --ignore-case x a.txt b.txt"), "a.txt:4\nb.txt:3\n");
    assert_eq!(shown(&d, &[], "--count x a.txt b.txt"), "a.txt:3\nb.txt:3\n");
}

#[test]
fn context_after_the_last_match() {
    let d = dir("context", "");
    assert_eq!(shown(&d, &[], "--context 1 --max-count 1 x a.txt"), "one x\ntwo\n");
    assert_eq!(shown(&d, &[], "--context 1 --max-count 2 x b.txt"), "x1\nx2\nx3\n");
    assert_eq!(shown(&d, &[], "--context 1 --max-count 1 five a.txt"), "four\nfive x\n6 X\n");
    assert_eq!(shown(&d, &[], "--context 1 --max-count 1 x b.txt"), "x1\nx2\n");
}

#[test]
fn wrong_values_are_reported_like_the_others() {
    let d = dir("wrong", "");
    for wrong in ["many", "-1", "1.5"] {
        let (code, out, err) = run(&d, &[], &format!("--max-count {wrong} x b.txt"));
        assert_eq!((code, out.as_str(), err), (2, "", format!("finder: --max-count: expected a whole number, got \"{wrong}\"\n")));
    }
    assert_eq!(run(&d, &[], "x b.txt --max-count").2, "finder: --max-count needs a value\n");
    assert_eq!(run(&d, &[("FINDER_MAX_COUNT", "")], "x b.txt").2, "finder: FINDER_MAX_COUNT: expected a whole number, got \"\"\n");
    let d = dir("wrong-file", "count = no\nmax_count = few\n");
    assert_eq!(run(&d, &[], "x b.txt").2, "finder: .finder line 2: expected a whole number, got \"few\"\n");
}

#[test]
fn help_and_the_rest() {
    let d = dir("help", "");
    let help = shown(&d, &[], "--help");
    assert!(help.contains("--max-count"), "{help}");
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
    let row = readme.lines().find(|l| l.starts_with('|') && l.contains("--max-count")).expect("a row in the README's table");
    assert!(row.contains("FINDER_MAX_COUNT") && row.contains("max_count"), "{row}");
    assert_eq!(run(&d, &[], "nothing b.txt").0, 1);
    assert_eq!(run(&d, &[], "--nope x b.txt").2, "finder: unknown option --nope\n");
    assert_eq!(shown(&d, &[], "--context 1 --width 3 three a.txt"), "two\nthr…\nfou…\n");
}
