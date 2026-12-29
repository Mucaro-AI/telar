# Editors

Telar speaks the Agent Client Protocol (ACP) in both directions: an editor can use Telar as its agent, and Telar can use another agent as if it were a model.

## Telar in your editor

The editor starts `telar acp` and talks to it. For Zed, add this to its `settings.json`, then pick Telar in the agent panel's menu for new threads:

```json
{
  "agent_servers": {
    "Telar": {
      "type": "custom",
      "command": "telar",
      "args": ["acp", "--model", "openrouter/anthropic/claude-sonnet-4.5"]
    }
  }
}
```

Without `--model` it uses `model` from `~/.config/telar/settings.toml`. If the editor doesn't find `telar`, write the full path. For other editors that speak ACP, use the same command and arguments.

Connect the provider in a terminal first (`telar connect openrouter`). An editor started from a menu often doesn't see variables you export in your shell, so a key in the keyring is safer.

| Option | Meaning |
| --- | --- |
| `--model` | The model |
| `--mode` | The mode a thread starts in: `ask` unless you say otherwise. You can switch in the editor. |
| `--profile` | The set of tools and instructions: `telar`, `minimal`, `claude-like` or `codex-like` |
| `--max-cost` | Stop a thread at this many dollars |

Differences from the app:

- Telar reads files from disk. Changes you haven't saved in the editor are invisible to it, and saving over its edits loses them. Save before you send.
- Your [permission rules](permissions.md) and settings apply. The editor's own rules for its agent don't.
- To trust a project, run `telar trust` in its folder, then start a new thread.
- MCP servers set up in the editor are passed to Telar and used, also in a folder you don't trust.
- A plan can be approved or sent back. To say what should change, write a message.
- An open thread is an ordinary Telar session: it is in the app's list, and `telar undo` works on it.

## Other agents inside Telar

Telar can run Codex, Gemini CLI, GitHub Copilot, OpenCode, Goose and some 40 others. In the app, open Settings, Providers and choose Find agents, then Connect. In a terminal:

```sh
telar agents list          # the best known; --all for every one
telar agents add gemini
telar run -m acp/gemini "Explain how this project is laid out"
```

Connecting an agent gets it, starts it once in an empty folder, and signs you in if it asks for that: mostly in your browser, for some in a terminal window that Telar opens. If an agent offers several sign-ins, you pick. After that it is a model called `acp/<name>`. It uses its own account, and its cost is on that account.

The list comes from the [public registry](https://agentclientprotocol.com/get-started/registry) of the Agent Client Protocol. Telar runs exactly the version named there:

- Most agents are npm or Python packages, which `npx` (Node.js) or `uvx` (uv) fetches when the agent starts.
- For the others, Telar downloads the program into `~/.local/share/telar/agents` and checks it against the registry's checksum. If it is installed already, Telar uses that one.
- An agent with no checksum in the registry, such as Cursor, has to be installed by you first.

Being in the registry doesn't make an agent safe. Connect the ones whose maker you trust.

`telar agents add` again moves an agent to the registry's newest version; the app shows Update for that. `telar agents remove gemini`, or Disconnect, takes it out and deletes what Telar downloaded. You stay signed in to the agent itself.

Claude Code, Codex, Goose and pi also show up without connecting when they are installed, as `acp/claude`, `acp/codex`, `acp/goose` and `acp/pi`.

Connected agents are in `~/.config/telar/acp.toml`. You can add one that isn't in the registry there, in one line above the others:

```toml
example = "example-agent --acp"
```

That one is then `acp/example`.

The other agent does its own work with its own tools. Telar shows its steps, takes snapshots so you can undo, and answers its permission questions with your rules. But it only sees what the agent asks about: what the agent does without asking, no Telar rule stops, and Telar's sandbox doesn't apply. Claude Code is kept in the mode that asks about everything it changes or runs, in Full access too, where Telar says yes for you unless a deny or ask rule matches. Your MCP servers, skills and spend limit stay with Telar's own agent.
