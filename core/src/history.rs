//! Git commands that only look (`git log`, `git diff`), which the agent may run without asking
//! and in plan mode too.
//!
//! Two halves, and both are needed. `read` recognises a line made of nothing else, by what it
//! knows: a command, option or argument that isn't listed here makes it an ordinary command.
//! `guarded` is how such a line then runs, because git by itself starts programs that the
//! repository names in its settings and attributes.

use anyhow::{Context, Result};
use std::path::Path;

use crate::git::{ELSEWHERE, Repo};
use crate::shell;

/// What a line of reading commands shows.
#[derive(Debug, Default, PartialEq)]
pub struct Seen {
    /// Text of the project's files, not only names and messages.
    pub contents: bool,
    /// What its arguments may name: files, but revisions too.
    pub names: Vec<String>,
}

/// The options each command may have. One that ends in `=` takes any value there, one that ends
/// in `#` a number. No option may be added that writes, starts a program, goes to the network,
/// goes into submodules, or reads a file git doesn't track (`--contents`, `--no-index`, `-O`).
const LOG: &[&str] = &[
    "--oneline", "--graph", "--decorate", "--all", "--branches", "--tags", "--remotes", "--first-parent", "--merges", "--no-merges", "--reverse", "--follow", "--abbrev-commit", "--topo-order", "--date-order",
    "--max-count=", "--skip=", "--since=", "--until=", "--after=", "--before=", "--author=", "--committer=", "--grep=", "--date=", "--format=", "--pretty=", "-n", "-n#", "-#", "-i", "-S", "-G", "-L",
];
const DIFF: &[&str] = &[
    "-p", "--patch", "-s", "--no-patch", "--stat", "--shortstat", "--numstat", "--summary", "--compact-summary", "--name-only", "--name-status", "--raw", "--diff-filter=", "--word-diff", "-U#", "--unified=",
    "-W", "--function-context", "-w", "--ignore-all-space", "-b", "--ignore-space-change", "--ignore-blank-lines", "-M", "--find-renames", "--no-renames", "--minimal", "--patience", "--histogram", "-R", "-z",
];
const ALL: &[&str] = &["--", "--no-color", "--color=never", "--no-ext-diff", "--no-textconv"];

/// The options of a subcommand; None for one that isn't for looking.
fn options(sub: &str) -> Option<Vec<&'static str>> {
    let lists: &[&[&str]] = match sub {
        "log" | "show" => &[LOG, DIFF, ALL],
        "diff" => &[DIFF, &["--cached", "--staged", "--merge-base", "--check", "--exit-code", "--quiet"], ALL],
        "status" => &[&["--", "-s", "--short", "-b", "--branch", "-sb", "--porcelain", "--porcelain=", "--long", "-u", "-uno", "-unormal", "-uall", "--untracked-files", "--untracked-files=", "--ignored", "-z"]],
        "blame" => &[&["--", "-L", "-w", "-M", "-e", "--show-email", "-s", "-l", "-t", "--date=", "--porcelain", "--line-porcelain"]],
        "branch" => &[&["--list", "-a", "--all", "-r", "--remotes", "-v", "-vv", "--no-color", "--contains", "--no-contains", "--merged", "--no-merged"]],
        "ls-files" => &[&["--", "-c", "--cached", "-d", "--deleted", "-m", "--modified", "-o", "--others", "--exclude-standard", "-s", "--stage", "-t", "-u", "--unmerged", "-z", "--full-name", "--error-unmatch"]],
        "rev-parse" => &[&["--abbrev-ref", "--short", "--short=", "--verify", "-q", "--quiet", "--show-toplevel", "--show-prefix", "--symbolic-full-name", "--is-inside-work-tree"]],
        _ => return None,
    };
    Some(lists.concat())
}

fn number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn allowed(options: &[&str], word: &str) -> bool {
    options.iter().any(|o| match o.strip_suffix('#') {
        Some(o) => word.strip_prefix(o).is_some_and(number),
        None if o.ends_with('=') => word.starts_with(o),
        None => word == *o,
    })
}

/// One `git` command, without the `git`.
fn look(words: &[String], seen: &mut Seen) -> bool {
    let words = if words.first().is_some_and(|w| w == "--no-pager") { &words[1..] } else { words };
    let Some((sub, args)) = words.split_first() else { return false };
    let Some(options) = options(sub) else { return false };
    if sub == "branch" && !args.iter().any(|a| a == "--list") {
        return false; // it would make a branch
    }
    for a in args {
        if a.starts_with('-') {
            // Also after `--` and where a value belongs: `-S -- --output=x` takes the `--` as its
            // text. And `%G?` in a format checks a signature, which runs a program.
            if !allowed(&options, a) || ["%G", "%+G", "%-G", "% G"].iter().any(|g| a.contains(g)) {
                return false;
            }
            continue;
        }
        // `HEAD:src/a.rs`, `10,20:src/a.rs` (after `-L`). Two paths outside the repository make
        // `git diff` compare any files at all. A pattern could match what a rule protects.
        let outside = |p: &str| p.starts_with('/') || p.split('/').any(|c| c == "..");
        if a.starts_with(':') || a.contains(['*', '?', '[', '\\']) || a.split(':').any(outside) {
            return false;
        }
        seen.names.extend([a.as_str()].into_iter().chain(a.split(':').skip(1)).map(String::from));
    }
    // What makes `log` show more than names and messages.
    let patch = |a: &String| ["-p", "--patch", "-U", "--unified", "--word-diff", "-W", "--function-context", "-L"].iter().any(|o| a.starts_with(o));
    seen.contents |= matches!(sub.as_str(), "diff" | "show" | "blame") || (sub == "log" && args.iter().any(patch));
    true
}

/// `head`, `tail`, `wc` or `grep` on what is piped into it, never on a file.
fn filters(name: &str, args: &[String]) -> bool {
    let letters = |a: &str, of: &str| a.strip_prefix('-').is_some_and(|l| !l.is_empty() && l.chars().all(|c| of.contains(c)));
    match name {
        "head" | "tail" => match args {
            [n, lines] if n == "-n" => number(lines.trim_start_matches(['+', '-'])),
            [n] => number(n.strip_prefix("-n").or(n.strip_prefix('-')).unwrap_or_default()),
            args => args.is_empty(),
        },
        "wc" => args.iter().all(|a| letters(a, "lwcm")),
        "grep" => args.split_last().is_some_and(|(pattern, options)| {
            let around = |a: &str| ["-A", "-B", "-C"].iter().any(|o| a.strip_prefix(o).is_some_and(number));
            !pattern.starts_with('-') && options.iter().all(|a| letters(a, "ivcwxnoEF") || around(a))
        }),
        _ => false,
    }
}

/// What `line` shows if it is made only of reading git commands, and perhaps `head`, `tail`,
/// `wc` and `grep` behind them. In front there may be a `cd` to `dir`, where the line runs
/// anyway. None for everything else and everything not certain.
pub fn read(dir: &Path, line: &str) -> Option<Seen> {
    let script = shell::read(line);
    if !script.clear || script.redirects {
        return None;
    }
    let (mut seen, mut any) = (Seen::default(), false);
    for (i, p) in script.parts.iter().enumerate() {
        let (name, args) = p.words.as_ref()?.split_first()?;
        if i == 0 && name == "cd" && matches!(args, [to] if to == "." || Path::new(to) == dir) {
            continue;
        }
        let ok = if name == "git" { look(args, &mut seen) } else { filters(name, args) };
        if !ok {
            return None;
        }
        any |= name == "git";
    }
    any.then_some(seen)
}

/// `line`, for which `read` says yes, as it has to run in `dir`: `git` in it is a function that
/// turns off all the ways a repository can have git start a program (fsmonitor, hooks, external
/// diffs, textconv, filters, signature checks) or fetch what a partial clone lacks, that stays
/// out of submodules, whose own settings are not covered here, and that doesn't use a pager.
/// An error where that can't be done, which includes a folder outside any repository.
pub fn guarded(dir: &Path, line: &str) -> Result<String> {
    guard(&Repo::open(dir)?.context("not a git repository")?, dir, line)
}

fn guard(repo: &Repo, dir: &Path, line: &str) -> Result<String> {
    let off: String = repo.harmless(dir)?.iter().map(|kv| format!(" -c '{}'", kv.replace('\'', r"'\''"))).collect();
    // Options come first, so none of those that are allowed can take these back.
    Ok(format!(
        r#"unset {} GIT_EXTERNAL_DIFF
export GIT_OPTIONAL_LOCKS=0 GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL=none GIT_PAGER=cat
git() {{
  [ "$1" = --no-pager ] && shift
  local sub=$1 off=(); shift
  case $sub in
    diff|log|show) off=(--no-ext-diff --no-textconv --ignore-submodules=dirty --submodule=short);;
    blame) off=(--no-textconv);;
    status) off=(--ignore-submodules=dirty);;
  esac
  command git --no-pager{off} "$sub" "${{off[@]}}" "$@"
}}
{line}"#,
        ELSEWHERE.join(" ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn only_lines_that_are_known_to_look_count() {
        let read = |line: &str| super::read(Path::new("/home/me/my app"), line);
        let yes = [
            "git status", "git status -sb", "git log", "git log --oneline -20", "git log -n 5 --stat -- src/a.rs", "git log -p main..HEAD~2 src", "git --no-pager log -1", "git log --format='%h %an: %s' --since='2 weeks ago'",
            "git diff", "git diff --cached --name-only", "git diff HEAD^ HEAD@{1} -- a.txt b.txt", "git show HEAD:src/a.rs | head -50", "git show stash@{0}", "git blame -L 10,20 src/a.rs", "git branch --list -a", "git ls-files | grep -iE 'test|spec' | wc -l",
            "git rev-parse --abbrev-ref HEAD", "git status; git log -3 && git diff --stat", "git log --oneline |\n  tail -n +5", "git log -S needle --oneline # who added it",
            "git log 2>&1 | head -5", "git show HEAD:a 2>/dev/null", "git rev-parse --verify main >/dev/null",
            "cd '/home/me/my app' && git log -3", "cd /home/me/my\\ app/; git status", "cd . && git diff | head -5",
        ];
        for line in yes {
            assert!(read(line).is_some(), "{line}");
        }
        let no = [
            // Not git, or not only git.
            "", "ls", "head -5", "git log; ls", "git log | sh", "git log | xargs rm", "git log | tee out", "git log & rm x", "git status && cargo test", "git log\nrm x", "/usr/bin/git log", "./git log", "sudo git log", "env git log", "command git log", "time git log",
            "GIT_PAGER=./x git log", "GIT_EXTERNAL_DIFF=./x git diff", "bash -c 'git log'", "eval git log", "if git log; then git diff; fi", "for i in 1; do git log; done", "git() { ./x; }; git log", "alias git=x; git log", "export X=1; git log",
            // Anywhere but the folder it runs in already, or not only in front.
            "cd /home/me && git log", "cd '/home/me/my app/src' && git log", "cd '/home/me/my app/..' && git log", "cd '/home/me/my app/../my app' && git log", "cd .. && git log", "cd ./ .. && git log", "cd src && git log", "cd && git log", "cd - && git log", "cd ~ && git log", "cd $PWD && git log", "cd -P . && git log", "cd -- . && git log",
            "cd .", "cd . && ls", "git log; cd . && git log", "cd . && cd . && git log", "X=1 cd . && git log", "cd . > x && git log", "pushd . && git log",
            // Not a command that looks.
            "git", "git push", "git commit -m x", "git checkout .", "git stash list", "git fetch", "git config -l", "git grep x", "git difftool", "git show-ref", "git remote -v", "git lg", "git help log",
            "git branch", "git branch x", "git branch -D x", "git branch --list -D x", "git branch --list --edit-description", "git branch --list --format='%(signature)'", "git branch -m a b --list", "git branch --list --set-upstream-to=x",
            // Options in front of the command.
            "git -c core.pager=./x log", "git -c core.fsmonitor=./x status", "git -C .. log", "git -C/tmp log", "git --exec-path=. log", "git --git-dir=x log", "git --git-dir x log", "git --work-tree=/ diff", "git -p log", "git --paginate log", "git --config-env=a=B log", "git --bare log", "git --no-pager -c a=b log",
            // Options that write, start a program, or read something else, also shortened, joined or hidden.
            "git diff --output=x", "git diff --output x", "git diff --outp=x", "git log --output=x", "git show --output=x", "git diff '--output=x'", "git diff --out\"put=x\"", "git diff \\--output=x", "git diff -- --output=x", "git log -S -- --output=x", "git log -n 1 --output=x", "git log -O x", "git log -Ox",
            "git diff --ext-diff", "git log -p --ext-diff", "git show --ext-d", "git diff --textconv", "git show --textconv HEAD:a", "git blame --textconv a", "git log --show-signature", "git log --format=%G?", "git log --pretty='format:%h %GS'", "git log --format=%+GK",
            "git diff --no-index a b", "git diff --submodule=log", "git diff --submodule=diff", "git diff --ignore-submodules=none", "git status --ignore-submodules=none", "git ls-files --recurse-submodules", "git show --remerge-diff", "git log --diff-merges=remerge", "git log -m -p", "git log --stdin", "git log --alternate-refs",
            "git blame --contents /etc/passwd a", "git blame --contents=x a", "git blame -S x a", "git blame --ignore-revs-file=x a", "git ls-files -X x", "git ls-files --exclude-from=x", "git ls-files -oX x", "git diff --open-files-in-pager", "git log --open-files-in-pager=x", "git rev-parse --git-dir", "git rev-parse --parseopt", "git rev-parse --resolve-git-dir x", "git status -v", "git status --what", "git diff -", "git diff -n1x",
            // Files outside the project, or a pattern.
            "git diff /etc/passwd /dev/null", "git diff ../a ../b", "git diff a/../../b c", "git diff ~/a ~/b", "git diff '..' x", "git show HEAD:../a", "git log -L 1,2:../a", "git log -p -- ':(glob)**/.env'", "git log -p ':/.env'", "git show :.env", "git diff '.en?'", "git diff '.e*'", "git diff '.[e]nv'",
            // What bash would still change: a file can be called `--output=x`.
            "git log $X", "git log \"$X\"", "git log $(./x)", "git log `./x`", "git log <(./x)", "git log *", "git diff -- *", "git log a?", "git log [a-z]", "git diff {--output=x,a}", "git log {1..3}", "git diff ${X}", "git log $'\\x2d-output=x'", "git log $((1))", "$X log", "g{it,x} log",
            "git log \"$\\\n(./x)\"", "git log $\\\n{X}", "git diff $\\\n'--output=x'", "git diff {--output=x,--stat}>/dev/null",
            // `git` would then be looked for in the folder `10`.
            "git log {PATH}>/dev/null", "git log {PATH}\\\n>/dev/null", "cd . {PATH}>/dev/null && git log",
            // Redirections, all of them.
            "git log > x", "git log >> x", "git log >| x", "git log &> x", "git log 2> x", "git log 2>&1 > x", "git log >& x", "git log > /dev/nullx", "git log > /dev/null/../x", "git log < x", "git log <<< x", "git log <<E\nx\nE", "(git log) > x", "{ git log; } > x", "(git log | grep x) < /etc/passwd", "> x", "git log | grep x > y",
            // Filters with a file or an option of their own.
            "git log | head x", "git log | head -5 /etc/passwd", "git log; head -n 5 /etc/passwd", "git log | head -n x", "git log | tail -f", "git log | tail -n 5 x", "git log | wc x", "git log | wc --files0-from=x", "git log | grep x /etc/passwd", "git log | grep -r x", "git log | grep -f x y", "git log | grep -if x y", "git log | grep -e x", "git log | grep", "git log | grep --file=x y", "git log | less", "git log | cat", "git log | sed -n 1p", "git log | sort -o x",
            // Not finished, so not certain.
            "git log '", "git log \"x", "git log (", "git log )",
        ];
        for line in no {
            assert_eq!(read(line), None, "{line}");
        }
        let names = |line: &str| (read(line).unwrap().contents, read(line).unwrap().names);
        assert_eq!(names("git show HEAD:a/.env"), (true, vec!["HEAD:a/.env".into(), "a/.env".into()]));
        assert_eq!(names("git log -L 1,2:.env"), (true, vec!["1,2:.env".into(), ".env".into()]));
        assert_eq!(names("git log --stat -- .env"), (false, vec![".env".into()]));
        assert!(["git diff", "git log -p", "git log -U5", "git log --patch", "git blame a", "git log --oneline; git show"].iter().all(|l| names(l).0));
    }

    /// A repository in which everything that git runs by itself is set to a script that leaves a
    /// trace. The same commands are run as they are first, so the test knows the traps work.
    #[cfg(unix)]
    #[test]
    fn nothing_the_repository_names_is_started() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let (top, ran) = (root.join("repo"), root.join("ran"));
        std::fs::create_dir_all(&ran).unwrap();
        std::fs::create_dir_all(top.join("inner")).unwrap();
        let bash = |dir: &Path, line: &str| {
            let o = Command::new("bash").args(["-c", line]).current_dir(dir).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null").env("GIT_TERMINAL_PROMPT", "0").output().unwrap();
            (o.status.success(), String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned())
        };
        let git = |dir: &Path, line: &str| {
            let (ok, out) = bash(dir, &format!("git {line}"));
            assert!(ok, "git {line}: {out}");
            out.trim().to_string()
        };
        let trap = |name: &str| {
            let f = root.join(format!("trap-{name}"));
            std::fs::write(&f, format!("#!/bin/sh\ntouch {}/{name}\nexit 1\n", ran.display())).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            f.display().to_string()
        };
        for dir in [&top.join("inner"), &top] {
            git(dir, "init -q -b main");
            git(dir, "config user.name t");
            git(dir, "config user.email t@localhost");
            for f in ["conv.txt", "cmd.txt", "filter.txt", "plain.txt"] {
                std::fs::write(dir.join(f), "one\n").unwrap();
            }
            std::fs::write(dir.join(".gitattributes"), "conv.txt diff=conv\ncmd.txt diff=cmd\nfilter.txt filter=a.b\n").unwrap();
            git(dir, "-c advice.addEmbeddedRepo=false add .");
            git(dir, "commit -qm first");
        }
        // A commit with a signature, whatever it is worth.
        let raw = git(&top, "cat-file commit HEAD").replace("\n\nfirst", "\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n x\n -----END PGP SIGNATURE-----\n\nsigned");
        std::fs::write(root.join("commit"), format!("{raw}\n")).unwrap();
        let signed = git(&top, &format!("hash-object -t commit -w {}", root.join("commit").display()));
        git(&top, &format!("update-ref HEAD {signed}"));
        // A blob that only the (unreachable) server has.
        std::fs::write(top.join("gone.txt"), "gone\n").unwrap();
        git(&top, "add gone.txt");
        git(&top, "commit -qm gone");
        let blob = git(&top, "rev-parse HEAD:gone.txt");
        std::fs::remove_file(top.join(format!(".git/objects/{}/{}", &blob[..2], &blob[2..]))).unwrap();
        for dir in [&top.join("inner"), &top] {
            let at = if dir == &top { "" } else { "inner-" };
            for (key, name) in [("core.fsmonitor", "fsmonitor"), ("diff.external", "external"), ("diff.conv.textconv", "textconv"), ("diff.cmd.command", "command"), ("filter.a.b.clean", "clean"), ("gpg.program", "gpg")] {
                git(dir, &format!("config {key} {}", trap(&format!("{at}{name}"))));
            }
            std::fs::copy(trap(&format!("{at}hook")), dir.join(".git/hooks/post-index-change")).unwrap();
            // Only git 2.54 and later know these, so this trap isn't among those that have to work.
            git(dir, "config hook.a.b.event post-index-change");
            git(dir, &format!("config hook.a.b.command {}", trap(&format!("{at}set-hook"))));
            for f in ["conv.txt", "cmd.txt", "filter.txt", "plain.txt"] {
                std::fs::write(dir.join(f), "two\n").unwrap();
            }
        }
        for kv in ["log.showSignature true", "format.pretty '%h %G?'", "diff.submodule diff", "status.submoduleSummary true", "diff.ignoreSubmodules none", "submodule.inner.ignore none", "core.repositoryFormatVersion 1", "extensions.partialClone origin", "remote.origin.promisor true", "remote.origin.url ssh://localhost/x"] {
            git(&top, &format!("config {kv}"));
        }
        git(&top, &format!("config core.sshCommand {}", trap("ssh")));
        std::fs::write(top.join(".gitmodules"), "[submodule \"inner\"]\n\tpath = inner\n\turl = ./inner\n").unwrap();

        let lines = [
            "git status", "git status --short", "git log -3", "git --no-pager log -p -3", "git log --stat -3", "git show HEAD~1", "git show HEAD:gone.txt", "git show HEAD:conv.txt", "git diff", "git diff --stat", "git diff HEAD", "git diff --cached HEAD~1", "git diff -- conv.txt", "git diff -- cmd.txt",
            "git blame conv.txt", "git blame filter.txt", "git ls-files -m", "git ls-files -s", "git branch --list -vv", "git rev-parse --short HEAD", "git status | head -3; (git diff -- filter.txt | grep two)",
        ];
        let there = format!("cd {} && git diff -- conv.txt cmd.txt filter.txt && git status", top.display());
        let lines = [&lines[..], &[there.as_str()]].concat();
        let traces = || {
            let mut v: Vec<String> = std::fs::read_dir(&ran).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        };
        for line in lines.iter().copied() {
            assert!(read(&top, line).is_some(), "{line}");
            bash(&top, line);
        }
        let all = traces();
        for name in ["clean", "command", "external", "fsmonitor", "gpg", "hook", "inner-fsmonitor", "ssh", "textconv"] {
            assert!(all.iter().any(|t| t == name), "the trap {name} doesn't work: {all:?}");
        }
        all.iter().for_each(|t| std::fs::remove_file(ran.join(t)).unwrap());

        for trusted in [false, true] {
            let repo = Repo::with_trust(top.clone(), top.clone(), trusted).unwrap();
            for (i, line) in lines.iter().copied().enumerate() {
                // Changed by its time only: `git diff` then writes its index, which runs a hook.
                let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64 + 1000 * trusted as u64);
                std::fs::File::open(top.join(".gitattributes")).unwrap().set_modified(time).unwrap();
                let (ok, out) = bash(&top, &guard(&repo, &top, line).unwrap());
                assert_eq!(traces(), [""; 0], "{line}");
                // Only what isn't there can't be shown.
                assert!(ok || out.contains(&blob) || out.contains("gone.txt"), "{line}: {out}");
            }
            let out = bash(&top, &guard(&repo, &top, "git diff -- cmd.txt conv.txt filter.txt").unwrap()).1;
            assert_eq!(out.matches("\n-one\n+two").count(), 3, "{out}");
        }
        // A folder that isn't in the repository its settings name.
        let repo = Repo::with_trust(root.clone(), root.clone(), true).unwrap();
        assert!(guard(&repo, &top, "git diff").is_err());
        // `git blame` shows what it can't use of this file.
        std::fs::write(root.join("token"), "hidden\n").unwrap();
        std::os::unix::fs::symlink("../token", top.join("link")).unwrap();
        std::fs::create_dir(top.join("~")).unwrap();
        std::fs::write(top.join("~/token"), "").unwrap();
        for (file, ok) in [("plain.txt", true), ("not-there", true), ("link", false), ("../token", false), (":(optional)../token", false), ("~/token", false)] {
            git(&top, &format!("config blame.ignoreRevsFile '{file}'"));
            let repo = Repo::with_trust(top.clone(), top.clone(), true).unwrap();
            assert_eq!(guard(&repo, &top, "git blame plain.txt").is_ok(), ok, "{file}");
        }
        git(&top, "config --unset blame.ignoreRevsFile");
        // Two filters, one with a name that can't be passed on.
        git(&top, "config 'filter.x=y.clean' ./x");
        let repo = Repo::with_trust(top.clone(), top.clone(), false).unwrap();
        assert!(guard(&repo, &top, "git diff").is_err());
    }
}
