# Extending Telar

| You want to | Use |
| --- | --- |
| Tell the agent how your project works | [Instructions](#instructions) |
| Have it remember facts and preferences | [Memory](#memory) |
| Give it a guide it opens when needed | [Skills](#skills) |
| Send the same prompt often | [Slash commands](#slash-commands) |
| Hand work to an agent with its own context | [Subagents](#subagents) |
| Run your own check at fixed moments | [Hooks](#hooks) |
| Connect it to other systems | [MCP servers](#mcp-servers) |
| Install a bundle of these | [Plugins](#plugins) |
| Save a whole run, or run it at set times | [Recipes and schedules](#recipes-and-schedules) |

Most of these are files in the formats Claude Code uses, so an existing setup works as it is. Telar looks in these folders:

| Folder | For |
| --- | --- |
| `~/.claude`, `~/.config/telar` | all your projects |
| `.claude`, `.agents`, `.telar` in the project | this project |

When two have the same name, the later one in the table wins; hooks all run. What a project's own files *run* is off until you [trust the folder](permissions.md#trust). Changes count from the next session. The app lists what was found under Skills & hooks, and `telar doctor` lists it too.

## Instructions

Put an `AGENTS.md` in the project folder. Its text is part of every session there:

```markdown
# hello

- Run the tests with `make test`.
- Python 3.12, no new dependencies.
- Don't edit files in `generated/`.
```

If there is no `AGENTS.md`, `CLAUDE.md` is used, never both. Only the one in the folder the session runs in counts: files in subfolders, in folders above, and in your home folder are not read. It is used also in a folder you don't trust.

For your own instructions in every project, use `~/.config/telar/system.append.md`. The same folder, or a project's `.telar`, can also hold `guardrails.md` and `tools.md`, which are added the same way under their own heading, and `system.md`, which *replaces* Telar's built-in instructions.

## Memory

The agent can save short facts for later sessions, such as "tests run with make test". It does so on its own when it learns something worth keeping, or when you ask: "Remember that ...". In Ask first mode you are asked before each save.

| File | For |
| --- | --- |
| `.telar/memory.md` in the project | this project |
| `~/.config/telar/memory.md` | all projects |

Each holds up to 3,000 characters. You see and remove entries under Memory in the app. You can edit the files, but keep every entry on one line that starts with `- `. Only those are entries: the agent changes nothing else in the file, and it doesn't count toward the limit. Put longer notes in `AGENTS.md`.

## Skills

A skill is a guide the agent opens when a task calls for it. It sees only the name and description until then, so say *when* to use it. As `.telar/skills/release-notes/SKILL.md`:

```markdown
---
name: release-notes
description: Use when writing release notes or a changelog entry
---
1. List the changes with `git log --oneline` since the last tag.
2. Group them as Added, Changed and Fixed. Leave out internal changes.
```

You can also start it yourself by typing `/release-notes`. With `disable-model-invocation: true` in the header, only you can. Descriptions are cut after 250 characters.

After a task that took trial and error, the agent may propose a skill. Nothing it writes is used until you accept it, under Memory in the app or with:

```sh
telar curator list
telar curator show release-notes
telar curator accept release-notes          # for this project; --user for all
telar curator reject release-notes
```

Read it first: it becomes instructions for later sessions. If it repeats a skill you have, `list`, `show` and the app say which one. When it has the same name, you see the difference between the two, and `accept --force` (Replace in the app) writes it over the old one.

### Skills you don't need

The description of every skill is in every request, so one that nobody uses still costs tokens.

```sh
telar curator check                         # --days 30 for another period
telar curator archive release-notes
telar curator restore release-notes
```

`check` lists the skills that no session loaded in the last 60 days, about how many tokens each one adds, and pairs that say nearly the same. The app shows the same below the list in Skills & hooks. It goes by Telar's own session logs: it doesn't know what Claude Code uses, and while the logs go back less than the period, it says so and lists nothing as unused.

Nothing is moved until you ask. `archive` moves a skill's folder to `archive` in [Telar's data folder](reference.md#where-things-are), and `restore` puts it back, unless something else is there by then. Both work only on `.telar/skills` in the project and `~/.config/telar/skills`, and not through links. Skills in `.claude` and in plugins belong to other programs: remove them there.

## Slash commands

A slash command is a prompt with a name. As `.telar/commands/review.md`:

```markdown
---
description: Review the uncommitted changes
allowed-tools: Bash(git status:*), Bash(git diff:*)
---
Review these changes. Focus on $ARGUMENTS.

!`git status --short`
!`git diff`
```

Send `/review naming`, in the app, in an editor or with `telar run "/review naming"`. `$ARGUMENTS` is what you typed after the name; `$1` to `$9` are its words. If the file has none of these, the text is added at the end. Files in subfolders of `commands` are not found. `/compact` is built in and can't be replaced.

**Lines with `!`** run a shell command first and put its output in the prompt. They follow the same permission rules as the agent's commands and may take up to 60 seconds. `allowed-tools` lets the named ones run without asking, in your own commands and those of a project you trust. In a folder you don't trust they don't run. A `!` line that contains typed arguments never runs, because the words could be a command.

## Subagents

The agent can hand part of a task to a subagent, which works in its own context and reports back. Two are built in: `general-purpose`, and `explore`, which only reads. Add your own as `.telar/agents/test-writer.md`:

```markdown
---
name: test-writer
description: Writes tests for one module. Use after changing code without tests.
tools: Read, Grep, Glob, Write, Edit, Bash
model: haiku
---
Write tests in the style of the ones next to the module. Run them.
```

`model` can be a full name such as `ollama/llama3.1`. `haiku` means your small model, and other short names mean the session's model. Without `tools` it has all of them.

Subagents have the session's permissions, ask through the same prompts, and count toward its spend limit. Each stops after 30 turns. Up to four that only read run at the same time. They can't start others.

## Hooks

A hook is a command of yours that Telar runs at a fixed moment, for example to refuse a call or to format a file. As `.telar/hooks.json`, or under `hooks` in a `settings.json`:

```json
{
  "hooks": {
    "PreToolUse": [
      { "matcher": "Bash", "hooks": [{ "type": "command", "command": "./scripts/check-command.sh" }] }
    ],
    "PostToolUse": [
      { "matcher": "Edit|Write", "hooks": [{ "type": "command", "command": "make format", "timeout": 30 }] }
    ]
  }
}
```

| Event | When |
| --- | --- |
| `SessionStart` | A session starts or is resumed. What the hook prints is added for the model. |
| `UserPromptSubmit` | You send a message. What the hook prints is added for the model. |
| `PreToolUse` | Before a call. The hook can block it. |
| `PostToolUse` | After a call that worked. |
| `Stop`, `SubagentStop` | The agent, or a subagent, wants to finish. The hook can send it back to work, at most three times. |
| `PreCompact` | Before the conversation is summarized. |

Other events of Claude Code, and hooks that aren't of type `command`, are ignored.

`matcher` is a regular expression for the whole tool name, Claude Code's (`Bash`) or Telar's (`bash`). The hook gets the event as JSON on standard input, runs in the project folder with `bash`, and may take 60 seconds unless `timeout` says otherwise. **Exit code 2 blocks**, and what it wrote to standard error is the reason the agent sees. Any other code, also a crash or a timeout, lets the call through. So write a hook that guards something with care: if it breaks, it guards nothing.

A hook can also answer in JSON, such as `{"hookSpecificOutput": {"permissionDecision": "allow"}}`. An allow takes the place of your yes, but never beats a deny rule.

Hooks run with your full rights: outside the sandbox, with all your environment variables.

## MCP servers

MCP servers give the agent more tools. For a project, in `.mcp.json`; for all of them, in `~/.config/telar/mcp.json`:

```json
{
  "mcpServers": {
    "files": {
      "command": "npx",
      "args": ["-y", "@example/files-server"],
      "env": { "ROOT": "${HOME}/notes" }
    },
    "tracker": { "type": "http", "url": "https://mcp.example.com/mcp" }
  }
}
```

Telar also uses the servers in Claude Code's `~/.claude.json`. If two files name the same server, the later one decides, also when it says `"disabled": true`: first `~/.claude.json`, then your `mcp.json`, plugins, `.mcp.json` and `.telar/mcp.json`. `${NAME}` is replaced by an environment variable, and `${NAME:-text}` gives a default; keep keys in variables, not in the file. Servers that offer only the older SSE transport don't work.

If an `.mcp.json` or hooks file isn't valid JSON, sessions run without what is in it. Telar says so when a session starts, and in `telar mcp list` and `telar doctor`.

```sh
telar mcp list               # starts them and shows which work
telar mcp login tracker      # opens the browser; finish within 5 minutes
telar mcp logout tracker
```

A server that needs you to sign in says so in the list, and in the app under Skills & hooks, MCP servers, which has a Sign in button. The sign-in is kept in your system's keyring, for that exact address.

Good to know:

- A tool is called `mcp__<server>__<tool>`; that is the name for [rules](permissions.md#rules). Tools the server marks as read-only run without asking, and that mark is the server's own word. A tool that asked at the start of a session goes on asking until it ends, whatever the server says later.
- Servers run outside the sandbox with all your environment variables, API keys included. Add only ones you trust.
- With more than 15 tools in all, the model first sees only their names and looks up the ones it needs.
- A server has 30 seconds to start and 5 minutes for a call. One that stops is started again up to three times.

## Plugins

A plugin is a git repository with skills, commands, subagents, hooks and MCP servers, in Claude Code's layout.

```sh
telar plugin add https://git.example.com/tools/tidy.git --dry-run   # only look
telar plugin add https://git.example.com/tools/tidy.git             # look, then confirm
telar plugin status
telar plugin update tidy
telar plugin remove tidy
```

Use `--path sub/folder` for a repository that holds several. A folder on your computer works too, if it is a git repository; what isn't committed is left out. Names get the plugin in front: `/tidy:sort`.

Telar shows what the plugin brings before it installs it, and again on update. Its hooks and MCP servers then run in every project, trusted or not.

**Plugins from Claude Code** are found on their own. At first only their commands and skills work, when you type them, and no `!` lines run. To turn the rest on, use the switch under Skills & hooks, Plugins, or:

```sh
telar plugin enable tidy
telar plugin disable tidy
```

Then their hooks and servers run, also those a later update by Claude Code brings: Telar doesn't ask again.

## Recipes and schedules

A recipe is a saved run. As `.telar/recipes/changelog.toml`, or in `~/.config/telar/recipes/` for all projects:

```toml
description = "Write the changelog for a version"
prompt = "Write CHANGELOG.md for version {{version}} from the git log since the last tag."
mode = "accept-edits"
max_cost = 0.50

[params]
version = ""          # empty: must be given
```

```sh
telar recipe list
telar run --recipe changelog --param version=1.2
```

In the app, recipes are under Memory. The keys are `description`, `prompt` (the only one you need), `model`, `mode`, `profile`, `max_cost`, `worktree` (`true` or `false`) and `[params]`. A key Telar doesn't know is an error. A project's recipe can lower your spend limit, not raise it. In a folder you don't trust, its `mode` is ignored, and so is a `model` that is another agent (`acp/...`).

A schedule runs a recipe at set times, on Linux with systemd, also when the app is closed:

```sh
telar schedule add weekly --recipe changelog --param version=next --at 'Fri 16:00' --dry-run
telar schedule add weekly --recipe changelog --param version=next --at 'Fri 16:00'
telar schedule list
telar schedule run weekly          # now
telar schedule remove weekly
```

`--at` takes systemd's calendar format: `daily`, `hourly`, `Mon..Fri 09:00`, `*-*-* 18:30`. `--dry-run` shows what would be installed and the next time.

- Nobody is there to answer, so whatever would ask is denied. Allow what the recipe needs with rules in `settings.toml`, or use the sandbox.
- Each run stops at `--max-cost`, else the recipe's `max_cost`, else 0.25 dollars.
- Keys must be in the keyring (`telar connect`): a schedule doesn't see variables from your shell.
- A run missed while the computer was off is made up once it is on again.
- The schedule stores the path of the `telar` you used. If you move or delete that file, add the schedule again.
