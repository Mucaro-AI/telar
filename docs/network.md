# Network use

Telar has no server of its own. It sends no telemetry, usage statistics or crash reports, and it doesn't look for updates. What `telar usage` and the app show about tokens and cost comes from the sessions in your data folder.

It does contact the services you connect, the servers you set up, and the pages the agent opens. This page lists them all. If nothing is connected and nothing is set up, the only address it tries is your own computer, for [Ollama and llama.cpp](#servers-you-name).

## Hosts in Telar's code

These addresses are part of the program. A test compares this list with the source.

| Host | When | What is sent | To stop it |
| --- | --- | --- | --- |
| `openrouter.ai` | When you sign in. Once a key is there: the list of models, each time the app starts, at Check again and after you connect something. With an `openrouter/` model: its details when a session starts, then each step | Lists and details: no key and nothing of yours, except the model's name. Steps: your key, [what a model gets](#what-a-model-gets), the session's id and the name Telar | `telar connect openrouter --forget`, or Disconnect in the settings |
| `api.anthropic.com` | Once a key is there: the list of models, as above. With an `anthropic/` model: each step | Your key; at each step also what a model gets | `telar connect anthropic --forget` |
| `api.cloudflare.com` | When you connect: your accounts. Once a token is there: the list of models, as above. With a `cloudflare/` model: its details when a session starts, then each step | Your token and account id; at each step also what a model gets, the session's id and your gateway's id if you gave one | `telar connect cloudflare --forget` |
| `api.tavily.com` | When the agent searches the web and you connected Tavily | Your key and the search words | `telar connect tavily --forget` |
| `cdn.agentclientprotocol.com` | When you choose Find agents, connect one, or use `telar agents list` or `add` | Nothing of yours | Don't use them |
| `dash.cloudflare.com` | Your browser opens it when you connect Cloudflare | What your browser sends | |
| `console.anthropic.com` | The same, for `telar connect anthropic` | The same | |
| `app.tavily.com` | The same, for `telar connect tavily` | The same | |

`--forget` and Disconnect both remove the key from the keyring. A key in an environment variable counts as connected as well: unset it. Signing in to OpenRouter opens a page there in your browser too.

Telar asks OpenRouter to pass requests only to hosts that don't collect your prompts. What a provider itself keeps is in its own terms.

### What a model gets

- Telar's instructions and the list of tools, with the names of your MCP servers' tools, your skills and your memory.
- `AGENTS.md` or `CLAUDE.md` of the project.
- With your first message: the path of the project, your operating system, `git status`, the kinds of files, and a short map of the source files with names defined in them.
- Your messages and images, and everything the agent read or ran: file contents, command output, web pages.

With a hosted model, all of that leaves your computer; with one on your own computer, none of it does. (Ollama also offers models that run at its own service, with `cloud` in their names. Those don't count as local.) The main model isn't the only one: the [small model and the fallbacks](providers.md#defaults) get the parts they work on, a fallback the whole conversation. If something must not leave, choose local models for all of them. A deny rule such as `read(secrets/*)` keeps the reading tools out of a folder, with [limits](permissions.md#what-deny-rules-cant-catch).

## Servers you name

| Address | When | What is sent | To stop it |
| --- | --- | --- | --- |
| Ollama: `OLLAMA_HOST`, or port 11434 on this computer | The list of models when the app starts, and in `telar doctor`. With an `ollama/` model: its details, then each step; the app also sends the instructions ahead while you type your first message | Nothing for the list; else the model's name and what a model gets | Nothing leaves the computer unless `OLLAMA_HOST` names another one |
| llama.cpp: `LLAMA_HOST`, or port 8080 on this computer | The same, except `telar doctor` | The same | The same |
| `base_url` in [`providers.toml`](providers.md#your-own-openai-compatible-server) | The list of models when the app starts, unless the entry has `models`. With a model of it: each step, and its details when a session starts unless the entry has `context` | Its key if it has one; at each step also what a model gets | Remove the entry |
| SearXNG: `SEARXNG_URL` | When the agent searches the web | The search words | Unset the variable |
| [MCP servers](extending.md#mcp-servers) with a `url` | When a session starts, in `telar mcp list`, and when the agent calls one of their tools | The headers in the config, your sign-in if there is one, and what the agent gives the tool | `"disabled": true` in the config |
| Sign-in for an MCP server | When you choose Sign in or run `telar mcp login`, and later to renew the sign-in | The usual requests of OAuth, to the server and to the sign-in address it names. Your browser opens that one's page | `telar mcp logout <server>` |
| [Plugins](extending.md#plugins) | `telar plugin add` and `telar plugin update`: `git clone` from the address you gave | What git sends | Don't run them |
| The remote of your repository | When you push under Changes in the app | The commits, as `git push` sends them | Don't press it |
| GitHub | When you open a pull request under Changes: your own `gh` finds the address, and your browser opens it | What `gh` sends | Don't press it |

## Pages the agent opens

With `web_fetch` the agent reads any address on the web, or on your own network. The site sees your IP address, the address asked for, and `telar/` with the version as the program's name. In Ask first and Accept edits you are asked for each one, in Plan it is refused, in Auto another model decides, and in Full access it runs. A page can contain text that tries to make the agent fetch an address with your data in it; the question is there for that.

To turn the web tools off:

```toml
[permissions]
deny = ["web_fetch", "web_search"]
```

Links in an answer open in your browser, and only when you click them. The app's window loads nothing from the internet by itself, no fonts and no images either.

## Programs Telar starts

These have the network to themselves, and Telar can't list what they contact:

- **Commands the agent runs**: anything, such as `npm install` or `curl`. [The sandbox](permissions.md#the-sandbox) cuts them off from the network unless you set `network = true`. The checks of [test tasks](improving.md#test-tasks) run in it too, but with the network on.
- **Hooks and MCP servers** that run on your computer. They are outside the sandbox. A server started with `npx -y` downloads its package from npm.
- **Language servers**, if they are installed and you trust the folder. Some fetch a project's packages. They are outside the sandbox.
- **[Other agents](editors.md#other-agents-inside-telar)**, with a model such as `acp/claude`: they talk to their own provider. `npx` or `uvx` downloads most of them; for the others Telar does when you connect one, from the address in the registry.
- **git**, when a repository was cloned without all its files (`--filter`) and one is needed.
- **podman or docker**, in `telar eval` with tasks that name an image: it is downloaded the first time.

A [schedule](extending.md#recipes-and-schedules) and a [search for better instructions](improving.md) are ordinary sessions that run without you. They contact the same places.

## Going through a proxy

Telar's own requests use `HTTPS_PROXY` and `NO_PROXY`. Signing in to an MCP server also needs to look up names without the proxy. Certificates are checked against those of your system, so one your company installed there is accepted.

## Connections to your computer

Telar accepts none, except while you sign in to OpenRouter or an MCP server: then it waits on a random port of `127.0.0.1`, up to 5 minutes, for your browser to come back with the answer. Other computers can't reach it.
