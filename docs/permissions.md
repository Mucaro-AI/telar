# Permissions and safety

A language model can be wrong, and text it reads (a web page, an issue, a file in the project) can try to steer it. This page says what stands between the agent and your computer, and where that ends.

In short: **modes** set how often you are asked, **rules** make exceptions, the **sandbox** limits what a command can reach whatever it says, and **trust** decides whether a project's own files may run things. Only the sandbox holds against a command that hides what it does.

## Modes

| Mode | In the app | Reading | Editing files | Commands, web, MCP tools |
| --- | --- | --- | --- | --- |
| `ask` | Ask first | runs | asks | asks |
| `accept-edits` | Accept edits | runs | runs | asks |
| `plan` | Plan | runs | refused | refused, except reading git commands |
| `auto` | Auto | runs | runs | another model decides |
| `full` | Full access | runs | runs | runs |

The app starts in `ask`. `telar run` starts in `accept-edits`; change it with `--mode`. In the app you can switch at any time, also while the agent works.

Details that matter:

- "Reading" is the agent's own tools for reading and searching files in the project folder, plus MCP tools that their server marks as read-only from the start; one that asked goes on asking for that session. A command such as `cat` counts as a command, except for the git commands [below](#reading-the-git-history).
- In every mode the file tools stay inside the project folder. Commands don't, unless the sandbox is on.
- With the sandbox on, `accept-edits` and `auto` run commands without asking. Web and MCP tools still ask.
- In `auto`, a second model, the critic, sees your request, the agent's last message and the call, and allows or blocks it. The critic is your small model, or the main one if you have none. If it blocks a call or can't answer, you are asked. Ask rules still ask you, not the critic. The critic is a model too, and can be fooled.
- `full` still obeys deny rules, and still asks where an ask rule says so, except for reading.

When nobody can answer, asking means no. That is the case for `telar run` without a terminal, with `--json`, and in scheduled runs.

### Reading the git history

`git status`, `log`, `diff`, `show`, `blame`, `branch --list`, `ls-files` and `rev-parse` run without asking in every mode, plan mode included. This holds only when the whole line is made of them, with `head`, `tail`, `wc` or `grep` behind them if need be. A `cd` to the project folder itself may come first, by its full path or as `.`:

```sh
git log --oneline -20 -- src
git diff main..HEAD --stat | tail -5
```

Telar knows a list of harmless options. With any other option, a `>` or `<` (except `2>&1` and `>/dev/null`), a variable, a `*`, a path outside the project folder, or an option before the command such as `-c` or `-C`, the line is an ordinary command: it asks, and plan mode refuses it.

- Your deny and ask rules still win. `ask = ["bash(git log*)"]` brings the question back.
- Git can start programs that a repository names in its settings. For these commands Telar turns that off, whether you trust the folder or not: no hooks, file monitor, external diff, `textconv`, signature check or pager, no filters except your own in a folder you trust, and nothing is fetched or run inside a submodule. So a file that goes through a filter of the project may show as changed.
- A file that a rule for `read` protects (`.env` without any rule of yours) can't be named here. If you have `read` rules of your own, everything that shows the contents of files asks: `diff`, `show`, `blame` and `log -p`. Without such rules, a diff of the whole project does show a `.env` that was committed.
- Where Telar can't turn all of that off, for example with a `blame.ignoreRevsFile` outside the project, the line asks like any other.
- Another agent (`acp/...`) runs its commands itself, so this doesn't apply to it.

## Answering

The app offers Allow, Deny and Always. "Always" lasts until the session ends and covers more than the one call: for a command, everything that starts with the same program (`cargo test` gives `bash(cargo *)`); for a web page, that site; for other tools, every use of the tool. The arrow beside it saves the rule for this project or for all projects.

There is no "always" for a line that mixes programs, writes to a file with `>`, or starts something that runs other programs, such as `sudo` or `sh`. In the terminal the prompt still shows `a` then, but it allows only this one call.

## Rules

Rules go in `~/.config/telar/settings.toml`:

```toml
[permissions]
allow = ["bash(cargo test*)", "bash(git status*)", "web_fetch(https://docs.rs/*)"]
ask = ["edit(migrations/*)", "write(migrations/*)"]
deny = ["bash(docker *)", "read(secrets/*)"]

# only in this folder and what is in it
[projects."/home/you/code/hello".permissions]
allow = ["bash(make *)"]
```

For one run, use `--allow 'bash(make *)'` and `--deny`.

A deny rule beats everything. Then comes plan mode, then ask rules, then allow rules, then the mode. The order in the file doesn't matter, and a rule in one file can't cancel one in another.

A rule is a tool name, alone or with a pattern in brackets. `*` stands for any text, slashes included.

| Rule | Is compared with |
| --- | --- |
| `bash(...)` | each command in the line |
| `read(...)`, `write(...)`, `edit(...)` | the path, relative to the project folder |
| `glob(...)`, `grep(...)` | the search pattern. `read` rules also apply to the folder searched and to the files `grep` shows |
| `web_fetch(...)`, `web_search(...)` | the address; the search words. A page that redirects to another site is followed only if the rules allow that address too |
| `execute(...)` | the script |
| `memory(...)`, `skill(...)` | `project` or `user`; the skill's name |
| `mcp__server__tool` | an MCP tool. `mcp__server__*` covers the whole server |

**Changing a file has two tools.** `write` makes or replaces a file, `edit` changes part of one. A rule for one doesn't cover the other, so name both. Patches (the `codex-like` profile) are checked file by file as one or the other.

**Command lines are taken apart.** For `cd app && cargo test | tail -5`, an allow rule has to cover every command in the line, while a deny or ask rule needs to match only one. They also look behind `sudo`, `env`, `timeout`, `xargs`, `sh -c '...'`, `$(...)` and `find -exec`. Writing to a file with `>` needs a rule that contains the `>`. A line Telar can't read with certainty is asked about even if a rule seems to match. `bash(ls *)` also covers plain `ls`.

### Built-in rules

You can't remove these.

- Denied: changing anything in `.git` with the file tools; commands that contain `rm -rf /` or `rm -rf ~`. That includes harmless ones such as `rm -rf /tmp/build`, because the pattern is just text. The agent can use a relative path instead.
- Asked: reading `.env` files (not in `full`), `git push`, and changing the files that hold hooks, MCP servers and settings: `.mcp.json`, `.telar/settings.toml`, and `settings.json`, `settings.local.json`, `hooks.json` and `mcp.json` in `.claude`, `.agents` or `.telar`.

### What deny rules can't catch

A rule compares text. It stops an agent that does the obvious thing, not one that hides what it does or stumbles on another way:

- `read(secrets/*)` applies to the reading tools. `cat secrets/key` is a command, and only a `bash` rule or the sandbox stops it. The same goes for the built-in rule on `.env`.
- A script or program can do anything inside: with `bash(curl *)` denied, `python fetch.py` still reaches the network.
- Names built while the command runs, from a variable or encoded text, are not seen.
- Hooks, MCP servers and language servers run outside the rules once you turned them on.

If something must not happen, turn the sandbox on and leave its network off.

## The sandbox

Linux only; it needs bubblewrap. `telar doctor` says whether it works. Turn it on in Settings, for one run with `telar run --sandbox`, or in `settings.toml`:

```toml
[sandbox]
enabled = true
network = false
writable = ["~/code/shared-lib"]
readable = ["~/datasets"]
```

Inside it, a command:

- can write in the project folder, in a private `/tmp`, and in the `writable` folders. The rest of the computer, outside your home folder, it can read but not change;
- doesn't see your home folder, except the project, common developer tools and package caches, and the `readable` folders. What it writes to the rest of the home folder is thrown away;
- never sees common places for credentials, such as `~/.ssh`, `~/.aws`, `~/.netrc` and `~/.npmrc`;
- has no network unless `network = true`. So `npm install` or a first `cargo build` fails until you allow it;
- can't change `.git/config`, git hooks, `.claude`, `.agents`, `.telar` or `.mcp.json` in the project.

It covers the agent's commands, its `execute` scripts and `--verify`. It doesn't cover hooks, MCP servers, language servers and the web tools. **Files inside the project are visible to commands, `.env` included.** With the network on, a command can send out whatever it can read.

If the sandbox is on and can't start, the session refuses to run rather than going on without it.

With or without the sandbox, commands don't get environment variables whose name looks like a secret (containing `KEY`, `TOKEN`, `SECRET`, `PASSWORD`, `CREDENTIAL` or `AUTH`, or starting with `AWS_`, `GITHUB_` and similar). `SSH_AUTH_SOCK` is one of them, so commands can't use your ssh-agent. Hooks and MCP servers do get your full environment.

## Trust

A project can bring its own hooks, MCP servers and settings, and these run programs on your computer. In a folder you just cloned, they are off until you trust the folder:

```sh
telar trust                 # the current folder
telar trust --remove
```

In the app: open Installed from the command palette (Ctrl+K) and choose Review. Both show the list first and then ask. Without a terminal, in a script, the command trusts at once and prints the list.

| In a folder you don't trust | |
| --- | --- |
| Off | the project's hooks, MCP servers, `.telar/settings.toml`, the `!` lines in its slash commands, the mode its recipes ask for, and language servers |
| Still used | `AGENTS.md` or `CLAUDE.md`, skills, slash commands and subagents. They are text for the model: they can't run anything themselves, but they can influence it. A subagent or recipe that names another agent (`acp/...`) as its model gets the session's model instead |

Trusting a folder includes the folders in it, but a project in there that brings hooks, MCP servers or settings of its own waits for its own review: you were never shown them. Your home folder and `/` can't be trusted.

**When it asks again.** Telar remembers what it showed you. If a hook, an MCP server, the settings file, a `!` line or a recipe's mode changes, for example after `git pull`, all of it goes off until you review it again; `telar trust` marks what is `new`. It compares the *command* of a hook, not the script the command starts: if a hook runs `./check.sh` and the script changes, you are not asked.

**What a trusted project can change.** Its settings win over yours, but it can only make your limits stricter: a lower `max_cost`, the sandbox on, its network off, fewer extra folders. Anything wider is ignored, and the session says which setting that was. A project's recipe can't raise your spend limit either. It can still pick the models, more expensive ones or another provider's included, and add allow rules. It can't remove your ask and deny rules. Read `.telar/settings.toml` before you trust.

`telar run --trust` trusts for one run and records nothing.

## Plan mode

In plan mode the agent can only read, the [git history](#reading-the-git-history) included. It works out a plan and shows it to you. In the app you can approve it, edit it first, or say what should be different. After you approve, the session goes on in Accept edits or Ask first, whichever you choose; a plan never leads to Auto or Full access.

On the command line the plan is printed and nothing else happens. To carry it out:

```sh
telar run --mode plan "Plan how to split the config module"
telar run --resume last --mode accept-edits "go ahead"
```

## A policy for a whole computer

An administrator can put limits in `/etc/telar/managed.toml` that no one's settings can loosen:

```toml
modes = ["ask", "accept-edits", "plan"]

[permissions]
deny = ["bash(curl *)"]
ask = ["write(*.lock)"]

[sandbox]
enabled = true
network = false
```

Only these keys count, and the sandbox can only be forced on and its network off. If the file has a mistake or can't be read, agents can only read, and are told why. So make it readable for everyone.

This helps people keep to a policy; it isn't a barrier against someone who controls their own account, since the variable `TELAR_MANAGED` names another file.
