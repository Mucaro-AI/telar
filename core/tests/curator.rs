//! Accepting what the app showed. The only test here, since it sets this process's folders.

use telar::memory::{accept_shown, find, propose};

#[test]
fn what_is_accepted_is_what_was_shown_and_stays_in_the_project() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    for (k, d) in [("HOME", ""), ("TELAR_HOME", "data"), ("XDG_CONFIG_HOME", "config")] {
        // No other thread reads the environment.
        unsafe { std::env::set_var(k, home.join(d)) };
    }
    let proj = home.join("proj");
    std::fs::create_dir(&proj).unwrap();
    let file = proj.join(".telar/skills/fix/SKILL.md");

    propose(&proj, "fix", "Fix it", "First.").unwrap();
    let shown = find("fix").unwrap().text();
    propose(&proj, "fix", "Fix it", "Second.").unwrap();
    assert!(accept_shown("fix", false, &shown, None).unwrap_err().to_string().contains("changed since"));
    let shown = find("fix").unwrap().text();
    accept_shown("fix", false, &shown, None).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), shown);

    propose(&proj, "fix", "Fix it", "Third.").unwrap();
    let p = find("fix").unwrap();
    let (new, old) = (p.text(), p.replaces(false).unwrap());
    assert_eq!((old.text.as_str(), p.replaces(true)), (shown.as_str(), None));
    std::fs::write(&file, "The user's own change").unwrap();
    assert!(accept_shown("fix", false, &new, Some(&old.text)).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "The user's own change");
    accept_shown("fix", false, &new, Some("The user's own change")).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), new);

    // A project's folder that leads out of it is not written to, and a project that is gone is
    // not made again.
    propose(&proj, "out", "Leaves", "Out.").unwrap();
    std::fs::create_dir(home.join("away")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(home.join("away"), proj.join(".telar/skills/out")).unwrap();
        assert!(telar::memory::accept("out", false, true).is_err());
        assert_eq!(std::fs::read_dir(home.join("away")).unwrap().count(), 0);
    }
    std::fs::remove_dir_all(&proj).unwrap();
    assert!(telar::memory::accept("out", false, true).is_err() && !proj.exists());
    telar::memory::accept("out", true, false).unwrap();
    assert!(home.join("config/telar/skills/out/SKILL.md").exists());
}
