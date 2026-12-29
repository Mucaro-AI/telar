# Reference

- [Where things are](#where-things-are)
- [settings.toml](#settingstoml)
- [Environment variables](#environment-variables)
- [Commands](#commands)
- [Limits](#limits)

## Where things are

| Path | What |
| --- | --- |
| `~/.config/telar/settings.toml` | Your settings |
| `~/.config/telar/providers.toml` | [Your own model servers](providers.md#your-own-openai-compatible-server) |
| `~/.config/telar/acp.toml` | [Other agents](editors.md#other-agents-inside-telar) |
| `~/.config/telar/mcp.json`, `hooks.json`, `memory.md`, `skills/`, `commands/`, `agents/`, `recipes/`, `plugins/` | [Your extensions](extending.md) |
| `~/.config/telar/evolved/` | The [improvement](improving.md) in use |
| `~/.config/telar/trusted.txt`, `reviewed/` | The folders you trust, and what you reviewed in them |
| `.telar/settings.toml` in a project | The project's settings, once you trust it |
| `/etc/telar/managed.toml` | [A policy for the whole computer](permissions.md#a-policy-for-a-whole-computer) |
| `~/.local/share/telar` | Telar's data folder: `sessions`, `checkpoints`, `worktrees`, `curator` (proposed skills), `archive` (skills you put away), `trash` |

`telar doctor` prints both folders. Keys are not in either; they are in your system's keyring. Session logs hold everything the agent read and wrote, file contents included. Telar removes the keys it knows and text that looks like one, but don't share a log without reading it.

## settings.toml

Telar reads your file, then the project's if you trust the folder, then the options on the command line. The later one wins, with two exceptions: permission rules add up, and a project can only make your limits stricter. What would widen them is ignored, and the session says so. Changes count from the next session. The app edits the same file, keeps your comments, and saves the version before as `settings.toml.bak`.

A key Telar doesn't know, or one that doesn't count in that file, does nothing; a line at the start of a session and `telar doctor` name it. A wrong value, a file that isn't valid TOML or one that can't be read stops every session with an error that names the file.

"Project" says whether the project's own `.telar/settings.toml` can set the key.

| Key | Type | Default | Project | What it does |
| --- | --- | --- | --- | --- |
| `model` | text, `provider/model` | none | yes | The model for new sessions. Without it, the command line needs `-m`, and the app starts with the model you picked last. |
| `small_model` | text, `provider/model` | none: the main model | yes | [Side work](providers.md#defaults): summaries, titles, the critic in Auto, subagents with `model: haiku`. |
| `fallback` | list of `provider/model` | empty | yes, replaces yours | Models to try, in order, when the main one can't answer. |
| `effort` | `"low"`, `"medium"` or `"high"` | the model's own | yes | How long the model thinks, for models that take such a setting. |
| `max_cost` | number, 0 or more | no limit | only a lower one | Dollars after which a session stops. `0` means no limit. See [its edges](providers.md#the-spend-limit). |
| `permissions.allow` | list of [rules](permissions.md#rules) | empty | yes, adds to yours | Calls that run without asking. |
| `permissions.ask` | list of rules | [built-in rules](permissions.md#built-in-rules) | yes, adds to yours | Calls that always ask. |
| `permissions.deny` | list of rules | [built-in rules](permissions.md#built-in-rules) | yes, adds to yours | Calls that never run. |
| `sandbox.enabled` | `true` or `false` | `false` | only on | Run commands in [the sandbox](permissions.md#the-sandbox). |
| `sandbox.network` | `true` or `false` | `false` | only off | Give sandboxed commands the network. |
| `sandbox.writable` | list of folders | empty | only folders inside yours | Folders sandboxed commands can also change. `~` works. |
| `sandbox.readable` | list of folders | empty | only folders inside yours | Folders in your home that sandboxed commands can also read. `~` works. |
| `plugins.enabled` | list of plugin ids | empty | no, ignored | Claude Code's plugins that are fully on. `telar plugin enable` writes it. |
| `projects.<folder>.permissions.allow` | list of rules | empty | yes | Like `permissions.allow`, only in that folder and below. |
| `projects.<folder>.permissions.ask` | list of rules | empty | yes | Like `permissions.ask`, only there. |
| `projects.<folder>.permissions.deny` | list of rules | empty | yes | Like `permissions.deny`, only there. |
| `modes` | list of modes | all | no, ignored | Only in `managed.toml`, ignored in your file too: the modes sessions may use. |

`<folder>` is a full path in quotes, without `~`. In TOML, single keys come before the first `[table]`:

```toml
model = "openrouter/anthropic/claude-sonnet-4.5"
small_model = "ollama/llama3.1"
fallback = ["ollama/llama3.1"]
effort = "medium"
max_cost = 2.0

[permissions]
allow = ["bash(cargo test*)"]
deny = ["read(secrets/*)"]

[sandbox]
enabled = true
readable = ["~/datasets"]

[projects."/home/you/code/hello".permissions]
allow = ["bash(make *)"]
```

## Environment variables

Keys. One that is set here is used before the keyring:

| Variable | For |
| --- | --- |
| `OPENROUTER_API_KEY` | OpenRouter |
| `ANTHROPIC_API_KEY` | Anthropic |
| `CF_API_TOKEN`, `CF_ACCOUNT_ID`, `CF_GATEWAY_ID` | Cloudflare; the gateway is optional |
| `TAVILY_API_KEY` | Web search with Tavily |
| the name in `key_env` | A server from `providers.toml` |

Servers:

| Variable | Default | What |
| --- | --- | --- |
| `OLLAMA_HOST` | `http://127.0.0.1:11434` | Where Ollama is |
| `LLAMA_HOST` | `http://127.0.0.1:8080` | Where llama.cpp's server is |
| `LLAMA_SLOTS` | `1` | How many slots that server has (its `--parallel`) |
| `SEARXNG_URL` | none | A SearXNG server for web search, used before Tavily. Without either, the agent has no web search. |
| `HTTPS_PROXY`, `NO_PROXY` | none | A proxy for Telar's own requests. [Network use](network.md) lists them. |

For `telar` on the command line, the same as the option; not read by the app:

| Variable | Option |
| --- | --- |
| `TELAR_MODEL` | `--model` (`run`, `acp`) |
| `TELAR_SMALL_MODEL` | `--small-model` (`run`) |
| `TELAR_EFFORT` | `--effort` (`run`) |
| `TELAR_PROFILE` | `--profile` (`run`, `arena`, `acp`) |

Folders and special cases:

| Variable | What |
| --- | --- |
| `TELAR_HOME` | The data folder itself, in place of `~/.local/share/telar` |
| `XDG_DATA_HOME`, `XDG_CONFIG_HOME` | In place of `~/.local/share` and `~/.config` |
| `TELAR_NO_KEYRING` | Set to anything: don't look for keys in the keyring. `telar connect` still saves there. |
| `TELAR_MANAGED` | Another file in place of `/etc/telar/managed.toml` |
| `TELAR_NUM_CTX` | The context to ask Ollama for, in tokens |
| `TELAR_CONTEXT` | The context size to assume for any model, in tokens. A smaller one makes Telar summarize sooner. |
| `TELAR_TOOLS_IN_SYSTEM` | `1` or `0`: put the tool list in the instructions or not, for a local model that misses its tools. By default Telar decides from the model's template. |
| `TELAR_CONTAINER_CLI` | The program for `telar run --container`. Otherwise `podman`, then `docker`. |
| `TELAR_OFF` | For measurements: features to turn off, with commas between them: `elide`, `compact`, `repo_map`, `lsp`, `nudges`, `user` (your own setup) |
| `TELAR_ACP_REGISTRY` | A file to read in place of the public [list of agents](editors.md#other-agents-inside-telar), in the same format |
| `TELAR_TREE` | For measurements: a folder laid out like `~/.config/telar` whose instructions, skills, agents and hooks are used on top of the others, in place of `evolved/`. `telar eval --tree` sets it. |
| `TELAR_CLI` | Set to anything: the app's program runs as the command `telar`. The `telar` of the [packages](install.md#a-package) sets it. |
| `WEBKIT_DISABLE_DMABUF_RENDERER` | For the app on Linux. Telar sets it to `1` when it finds an NVIDIA driver, unless you set it. |

Telar gives the agent's commands `TELAR=1`, and hooks `CLAUDE_PROJECT_DIR` and `TELAR_PROJECT_DIR`.

## Commands

`telar <command> --help` lists every option.

| Command | What it does |
| --- | --- |
| `telar run` | Runs a task in the terminal. See [Sessions](sessions.md#on-the-command-line). |
| `telar trust` | [Trusts](permissions.md#trust) a folder, or stops trusting it with `--remove`. |
| `telar undo` | [Puts files back](undo.md#telar-undo) as they were before a session changed them. |
| `telar connect` | [Signs in](providers.md#connect) to a provider; without one, shows what is connected. |
| `telar doctor` | Shows what Telar found on this computer and for this folder. Exits with 1 if a config file or a program that sessions need is broken, not if something optional is missing. |
| `telar sessions` | Lists the latest 20 sessions. |
| `telar usage` | Tokens and cost by day, model and project. `--days` from 1 to 3650, 30 by default. |
| `telar plugin` | [Plugins](extending.md#plugins): `add`, `status`, `update`, `enable`, `disable`, `remove`. |
| `telar agents` | [Other coding agents](editors.md#other-agents-inside-telar): `list`, `add`, `remove`. |
| `telar mcp` | [MCP servers](extending.md#mcp-servers): `list`, `login`, `logout`. |
| `telar arena` | [One task on 2 to 4 models](sessions.md#the-board-and-the-arena). |
| `telar worktree` | [Worktrees](sessions.md#worktrees): `list`, `diff`, `apply`, `trash`. |
| `telar curator` | [Skills the agent proposed](extending.md#skills): `list`, `show`, `accept`, `reject`. [Skills you don't need](extending.md#skills-you-dont-need): `check`, `archive`, `restore`. |
| `telar recipe` | [Recipes](extending.md#recipes-and-schedules): `list`, `show`. |
| `telar schedule` | [Schedules](extending.md#recipes-and-schedules): `add`, `list`, `remove`, `run`. |
| `telar acp` | The [agent for editors](editors.md#telar-in-your-editor). An editor starts it, not you. |
| `telar eval` | For Telar's own development: runs a set of test tasks and measures the results. It calls models many times. |
| `telar evolve` | [Improves the agent's instructions](improving.md): `run`, `task`, `list`, `show`, `apply`, `undo`. It calls models many times. |
| `telar debug` | `telar debug prompt` prints the last request a session sent to its model. |

## Limits

| What | Limit |
| --- | --- |
| Steps in one `telar run` | 50, or `--max-turns` |
| Steps in one subagent | 30 |
| A command the agent runs | 2 minutes, or up to 30 if the agent asks for it. Servers and watchers it starts in the background end with the session. |
| The `--verify` command | 30 minutes, 3 tries |
| A hook | 60 seconds, or its `timeout` |
| A `!` line in a slash command | 60 seconds |
| Output of one tool that the model sees | 200 lines or 30 KB. The whole output is saved, and the agent can read it. |
| Images in a message, or in the result of an MCP tool | 20 images, 7.5 MB each, 20 MB together, 8000 pixels on a side; PNG, JPEG, WebP or GIF |
| A memory file | 3,000 characters |
| A project's own skill, command, agent or prompt file | 256 KB, and it may not be a link to outside the project |
