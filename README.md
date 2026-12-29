# Telar

Telar is a coding agent that runs on your computer. You give it a task in a project folder; a language model reads the code, edits files and runs commands there, and Telar decides which of those steps need your permission. It comes as a desktop app and as a command, `telar`, which share their settings, sessions and keys.

What it does:

- Works with models from OpenRouter, Anthropic and Cloudflare, with Ollama and llama.cpp on your own computer, and with any server that speaks the OpenAI API. You can switch model in the middle of a session.
- Asks before it changes files or runs commands, as strictly as the mode you pick. On Linux it can run the agent's commands in a sandbox without network.
- Takes a snapshot of the project before each turn's first change, so you can put the files back.
- Runs several sessions side by side, each in its own git worktree if you want, or the same task on 2 to 4 models to compare the results.
- Reads `AGENTS.md` and `CLAUDE.md`, and skills, commands, subagents, hooks, MCP servers and plugins in Claude Code's formats.
- Works inside editors that speak the Agent Client Protocol, and runs other agents that do, such as Codex, Gemini CLI and OpenCode, each connected with a click.

## Build it

There are no ready-made downloads; you build Telar from this repository:

```sh
git clone https://github.com/Mucaro-AI/telar
cd telar
```

This is the short way. [Installing Telar](docs/install.md) has the packages for Debian, Fedora and Arch, with a menu entry, and how to update and remove Telar. You need:

- Rust 1.92 or newer, a C compiler, and git.
- For the app: Node.js 22.13 or newer in the 22 series, or 24 and newer, with npm. On Linux also the development files of D-Bus and WebKitGTK 4.1. `pkg-config --modversion dbus-1 webkit2gtk-4.1` prints two versions when they are there.
- For the sandbox, which is optional: Linux with bubblewrap (`bwrap`).

The command:

```sh
cargo build --release -p telar
./target/release/telar --help
```

Put `target/release/telar` in a folder on your `PATH`. The rest of these pages write just `telar`.

The app, from the `app` folder:

```sh
cd app
npm ci
npx tauri dev                 # build and start it for a look around
npx tauri build --no-bundle   # or build the finished program
```

The finished program is `target/release/telar-app`.

## Connect a model

With Ollama running, there is nothing to connect: its models are in the app's model picker, and on the command line they are called `ollama/<model>`.

For OpenRouter, this opens your browser and saves the key in your system's keyring:

```sh
telar connect openrouter
```

In the app, the same is under Settings, Providers. [Providers and models](docs/providers.md) covers the others.

Then check what Telar found:

```sh
telar doctor
```

## A first task

Go to a project, best one that is in git, and ask something that changes nothing:

```sh
cd ~/code/hello
telar run -m ollama/llama3.1 --mode plan "Explain how this project is laid out"
```

Now let it work. In the terminal, file edits go through by default, and each command asks you first (`y` for yes, `a` for always in this session, anything else for no):

```sh
telar run -m openrouter/anthropic/claude-sonnet-4.5 "Add a test for the greet function and run it"
```

If you don't like the result, put the files back as they were before that session's first change. This also takes back edits you made yourself since then:

```sh
telar undo
```

To leave out `-m`, set a default model in `~/.config/telar/settings.toml`:

```toml
model = "openrouter/anthropic/claude-sonnet-4.5"
max_cost = 2.0   # stop a session at about 2 dollars
```

In the app, choose the project folder at the top, pick a model, and type the task. The app asks before edits as well, until you choose another mode.

## Read on

- [Installing Telar](docs/install.md): packages, from source, updating, removing, where your data is
- [Providers and models](docs/providers.md): connecting, local models, your own servers, fallback, spend limit
- [Permissions and safety](docs/permissions.md): modes, rules, the sandbox, trust, plan mode, and what none of them catch
- [Undoing things](docs/undo.md): Revert, Rewind, `telar undo`, and what snapshots leave out
- [Sessions, worktrees and the Board](docs/sessions.md): resuming, working side by side, comparing models, committing
- [Extending Telar](docs/extending.md): instructions, memory, skills, commands, subagents, hooks, MCP servers, plugins, recipes, schedules
- [Improving Telar](docs/improving.md): test tasks, searching for better instructions, using and removing them
- [Editors](docs/editors.md): Telar inside Zed and others, and other agents inside Telar
- [Reference](docs/reference.md): every setting, environment variable and command
- [Network use](docs/network.md): every host Telar contacts, when, and how to stop it. There is no telemetry.
- [Troubleshooting](docs/troubleshooting.md)

## Licence

Telar is under the [Apache License 2.0](LICENSE). It doesn't cover the names Telar and Mucaro. Parts of the interface were copied from MIT-licensed projects, which [NOTICE](NOTICE) names. The packages list the licences of the libraries they contain.
