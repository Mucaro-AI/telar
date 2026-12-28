# Troubleshooting

Start with `telar doctor` in the project folder. It shows the folders Telar uses, whether the project is trusted, whether the sandbox works, and which providers, servers, hooks, commands and plugins it found.

## Starting a session

**"no model: pass --model provider/model..."** Add `-m`, or set `model` in `~/.config/telar/settings.toml`.

**"model must look like provider/model"** Write the provider too: `ollama/llama3.1`, not `llama3.1`.

**"OPENROUTER_API_KEY is not set: run `telar connect openrouter`..."** Do that. If you did connect, the keyring may be locked or missing, which is common over SSH and in containers. Export the variable there instead.

**"reading .../settings.toml: TOML parse error"** The message shows the line. Until it is fixed, no session starts. The app keeps the version before its last change as `settings.toml.bak`.

**A setting has no effect.** Check its spelling against the [reference](reference.md#settingstoml): Telar ignores keys it doesn't know. Keys such as `model` must come before the first `[table]`. A trusted project's own file wins over yours, except that it can't widen your limits. Open sessions keep the settings they started with.

**"... mode is not allowed by the managed policy"** The computer has a [policy](permissions.md#a-policy-for-a-whole-computer). Pick another mode.

## Models

**No Ollama models in the app.** Start Ollama, then choose Check again in Settings, Providers. If it isn't at the usual address, start Telar with `OLLAMA_HOST=http://<address>:11434`. An app started from a menu doesn't see variables from your shell.

**"can't reach 127.0.0.1:11434: Connection refused".** Ollama isn't running, or `OLLAMA_HOST` names another place. Start it with `ollama serve`.

**A local model answers but never calls a tool.** It may not support tools, or be too small for this many. Try `--profile minimal`, a larger model, or `TELAR_TOOLS_IN_SYSTEM=1`.

**A local model forgets the start of the conversation.** Its context may be too small. Raise it with `TELAR_NUM_CTX`, if you have the memory.

**OpenRouter refuses a model that is in the list.** Telar asks only for hosts that don't collect prompts and that support everything in the request. The model may have none. Pick another one.

**The session went past the spend limit, or never stops at it.** See [its edges](providers.md#the-spend-limit).

## Permissions

**"Permission denied" in `telar run`, and nothing asked.** Without a terminal, or with `--json`, there is nobody to ask, so the answer is no. Allow what the task needs: `--allow 'bash(make *)'`, or use `--sandbox`.

**An allow rule doesn't match.** The rule must cover every command in the line and any `> file`. Lines that Telar can't take apart with certainty, such as those with `eval`, a condition or a variable as the command, are covered only by a rule for all of `bash`. The reason beside the question names the rule or the mode that caused it.

**`rm -rf` on an absolute path is denied.** That is a [built-in rule](permissions.md#built-in-rules). Run it yourself, or let the agent use a path relative to the project.

**`git push` over SSH fails for the agent.** Commands don't get `SSH_AUTH_SOCK`, so your ssh-agent is out of reach. Push yourself, or from Changes in the app.

## The sandbox

**"bubblewrap" is missing or can't start.** Install the package `bubblewrap`. On Ubuntu, AppArmor may forbid it to make its own namespace; `telar doctor` shows the reason. Telar doesn't fall back to running without the sandbox: turn it off yourself if you accept that.

**A command can't download, or can't find a file.** The sandbox has no network and hides most of your home folder. Set `network = true`, or add the folder to `readable` or `writable` under `[sandbox]`.

**`git config` or `git remote add` fails with "Read-only file system".** On purpose: git settings can name programs that would later run outside the sandbox. Run it yourself.

## Project files

**The project's hooks, MCP servers or settings do nothing.** The folder isn't trusted, or you haven't reviewed them as they are now: they changed, or the project is new in a folder you trust. Run `telar trust`, or use Review under Skills & hooks in the app.

**Trust is asked again after `git pull`.** Something it turns on has changed; look for `new` in the list. See [Trust](permissions.md#trust).

**An MCP server or hook isn't listed at all.** Its file may not be valid JSON. `telar doctor` names the file and the line.

**An MCP server "needs sign-in".** Run `telar mcp login <server>` in the project folder, or use Sign in under Skills & hooks, MCP servers in the app.

**`AGENTS.md` seems ignored.** Only the one in the folder the session runs in is read, not in folders above or below.

**A slash command isn't found.** It must be directly in `commands`, not in a subfolder. On the command line, a name that doesn't exist is sent to the model as ordinary text.

## Undo

**"session ... made no changes that can be undone".** `telar undo` takes the newest session of this folder, which may be another one than you mean. Find yours with `telar sessions` and give its id.

**A file didn't come back.** Git ignores it, or it is outside the project. See [what snapshots leave out](undo.md#what-snapshots-leave-out).

**"changes can't be undone, the checkpoint failed".** The message says why; often git is missing or the disk is full.

**The changes of a worktree don't apply.** Your folder changed since. Commit or put away your own changes and try again, or merge the branch `telar/<id>`.

## The app

**The app ends at once on Linux with "Error 71 (Protocol error)".** Start it with `WEBKIT_DISABLE_DMABUF_RENDERER=1`. Telar does this by itself when it finds an NVIDIA driver.

**A key you export in your shell isn't seen.** An app started from a menu doesn't read your shell's files. Connect in Settings instead.

## Looking closer

Every session has a folder in `~/.local/share/telar/sessions`. `events.jsonl` in it lists everything that happened. `telar debug prompt <id>` prints the last request to the model, as does Inspect this session in the app's command palette. Both contain your code; read them before you share them.
