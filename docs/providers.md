# Providers and models

A model is always written `provider/model`, for example `ollama/llama3.1` or `openrouter/anthropic/claude-sonnet-4.5`. The model must support tool calls: that is how it reads files and runs commands. The lists from OpenRouter and Cloudflare show only models that do.

| Provider | Model name | Needs |
| --- | --- | --- |
| Ollama, on this computer | `ollama/<model>` | Ollama running |
| llama.cpp's server | `llamacpp/<model>` | `llama-server` running |
| OpenRouter | `openrouter/<vendor>/<model>` | `telar connect openrouter` |
| Anthropic | `anthropic/<model>` | `telar connect anthropic` |
| Cloudflare Workers AI and AI Gateway | `cloudflare/<model>` | `telar connect cloudflare` |
| Your own server | `<name>/<model>` | an entry in `providers.toml` |
| Another agent, such as Claude Code | `acp/<agent>` | see [Editors](editors.md#other-agents-inside-telar) |

## Connect

In the app: Settings, Providers. On the command line:

```sh
telar connect                # what is connected
telar connect openrouter     # opens the browser; finish there within 5 minutes
telar connect anthropic      # asks for an API key
telar connect cloudflare     # asks for an API token, then an account
telar connect tavily         # not a model: web search for the agent
telar connect anthropic --forget
```

Keys go to your system's keyring, never into a file. A key in an environment variable is used first, and never saved: `OPENROUTER_API_KEY`, `ANTHROPIC_API_KEY`, `TAVILY_API_KEY`, or `CF_API_TOKEN` together with `CF_ACCOUNT_ID`.

For OpenRouter, `--limit 5` gives the new key a credit limit of 5 dollars, which OpenRouter itself enforces. Over SSH or in a container, use `--headless`: you open the link elsewhere and paste the code back.

For Cloudflare, create a custom API token with the permission Account, Workers AI, Read. If you have an AI Gateway, you can give its id too.

Telar asks OpenRouter to use only hosts that don't collect your prompts. A model that has no such host fails with an error from OpenRouter, even though it is in the list.

## Ollama

Start Ollama and pull a model that supports tools. Then:

```sh
telar run -m ollama/llama3.1 "Explain how this project is laid out"
```

If Ollama runs elsewhere, set `OLLAMA_HOST`, for example `OLLAMA_HOST=192.168.1.20`. Port 11434 and `http://` are filled in if you leave them out.

Telar asks Ollama for a context of up to 32,768 tokens, or less if the model has less, and 8,192 if it can't tell. A larger one needs more memory; set it with `TELAR_NUM_CTX=65536`. Small models often do better with a shorter prompt and fewer tools: try `--profile minimal`, which gives them only read, write, edit and bash.

For llama.cpp, Telar looks at `http://127.0.0.1:8080`. Set `LLAMA_HOST` to change that; `http://` and port 8080 are filled in if you leave them out.

## Your own OpenAI-compatible server

LM Studio, vLLM, Groq and others speak the same API. In the app: Settings, Your own servers, Add a server. Or write `~/.config/telar/providers.toml`:

```toml
[lab]
base_url = "http://192.168.1.20:8000/v1"
context = 32768

[hosted]
base_url = "https://llm.example.com/v1"
key_env = "HOSTED_API_KEY"
models = ["example-coder"]
```

| Key | Meaning |
| --- | --- |
| `base_url` | Required. The address up to and including `/v1`. Plain `http://` is accepted only for this computer and private networks. |
| `key_env` | The *name* of the variable that holds the key, in capitals. Leave it out if the server takes no key. |
| `context` | The model's context size in tokens. Without it, and if the server doesn't say, Telar assumes 32,768 for a local server and 128,000 for a hosted one. |
| `models` | Names for the model picker, for a server that doesn't list its models. |

DeepSeek's own API (`base_url = "https://api.deepseek.com"`) wants the model's earlier reasoning back with every request, and Telar sends it. It isn't saved: in a session you resume, or after you switch to DeepSeek from another model, the model goes on without thinking.

Never put the key in this file. Save it with `telar connect hosted`, or export `HOSTED_API_KEY`. Then use the server as `hosted/example-coder`. A project can't bring its own `providers.toml`; only yours counts.

## Defaults

These go in `~/.config/telar/settings.toml`. In the app they are in Settings, New sessions, and apply to sessions you start from then on.

```toml
model = "openrouter/anthropic/claude-sonnet-4.5"
small_model = "ollama/llama3.1"
fallback = ["anthropic/claude-sonnet-5-6", "ollama/llama3.1"]
effort = "medium"
max_cost = 2.0
```

**Small model.** Used for side work: summaries when the conversation gets long, session titles, the review of commands in Auto mode, the reviewer of `--goal`, and subagents that ask for `haiku`. Without one the main model does this, except titles, which are then your first message. A weak small model makes a weak reviewer in Auto mode.

**Fallback.** When a request fails for a passing reason, such as a dropped connection or a busy server, Telar first tries the same model again a few times, and shows why and when; Stop works meanwhile. If it still can't answer, Telar goes on with the next model in the list and stays there for the rest of the session. It switches only when the model failed before it began to answer. A fallback may cost more than the model you picked, and it sees the whole conversation.

**Effort.** `low`, `medium` or `high`: how long the model thinks. It works for Anthropic and OpenRouter models that take such a setting and is ignored for the others.

## The spend limit

`max_cost`, `--max-cost` and, in the app, "Stop a session at" stop a session at an amount in dollars. Know its edges:

- It is checked before each step, not during one. The step that crosses the limit still finishes, so you can go over by the price of one step.
- It counts one session. A resumed session starts again at 0, and so does each model in an arena.
- It needs prices. Models on your own computer count as free. For a hosted server from `providers.toml` the price is unknown, so the limit can't stop the session; Telar tells you when that happens.

There is no limit unless you set one. On the command line a session that hits it ends with exit code 3. `telar usage` shows what was used, by day, model and project. For a hard limit, use one at the provider, such as `telar connect openrouter --limit 5`.
