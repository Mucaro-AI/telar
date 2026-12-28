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

Pick one of these as the model, in the app or with `-m`:

| Model | Agent | Started with |
| --- | --- | --- |
| `acp/claude` | Claude Code | `npx -y @agentclientprotocol/claude-agent-acp` |
| `acp/codex` | Codex | `npx -y @agentclientprotocol/codex-acp` |
| `acp/goose` | Goose | `goose acp` |
| `acp/pi` | pi | `npx -y pi-acp` |

`npx` downloads the adapter the first time. Install the agent itself and sign in to it first; it uses its own account, and its cost is on that account.

Add others in `~/.config/telar/acp.toml`, one per line:

```toml
example = "example-agent --acp"
```

That one is then `acp/example`.

The other agent does its own work with its own tools. Telar shows its steps, takes snapshots so you can undo, and answers its permission questions with your rules. But it only sees what the agent asks about: what the agent does without asking, no Telar rule stops, and Telar's sandbox doesn't apply. Claude Code is kept in the mode that asks about everything it changes or runs, in Full access too, where Telar says yes for you unless a deny or ask rule matches. Your MCP servers, skills and spend limit stay with Telar's own agent.
