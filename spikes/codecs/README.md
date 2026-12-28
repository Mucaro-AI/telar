# Spike (b): wire codecs + prompt-cache measurement

Phase 0 spike (b) from `telar/PLAN.md`. Throwaway code: one standalone crate, not a workspace member.

- `src/lib.rs`: hand-written SSE line parser; streaming decoders for **OpenAI Chat Completions**
  (tool-call deltas assembled by `index`, usage-only final chunk, `[DONE]`) and **Anthropic Messages**
  (`content_block_*`, `input_json_delta`, `message_delta` usage incl. `cache_read_input_tokens` /
  `cache_creation_input_tokens`); an **Ollama native** NDJSON decoder; request builders (Anthropic body puts
  `cache_control` at system end and on the last block of the last user turn); profiles as plain functions
  (OpenRouter, Cloudflare AI Gateway, Ollama native / OpenAI layer / Anthropic layer, llama.cpp); one
  blocking `stream()` driver. All decoders emit one enum:
  `TextDelta | ToolCall{id,name,args_json} | Usage{input,cached,output,cost} | Done{stop_reason}`.
  `Usage.input` is always the whole prompt (Anthropic's `input_tokens` excludes cache reads/writes, so the
  decoder adds them back); `cost` is filled only from OpenRouter's `usage.cost`.
- `src/bin/bench.rs`: scripted coding session (14 user prompts about a fake `tinyhttp` crate, two fake
  tools `read_file` / `list_dir` with canned output), capped at 20 model calls ("turns"). Cache-stable
  layout: tools → fixed ~1.3k-token system prompt (`src/bin/system_prompt.txt`, no dates) → append-only
  messages; assistant turns are appended exactly as received. `temperature: 0`, `max_tokens: 256`.
- `results/*.md`: raw per-turn output of the runs below.

## Run

```sh
cargo test                                   # offline: SSE fixtures for both codecs + Ollama NDJSON + body layout
cargo run --release --bin bench -- --provider ollama|ollama-openai|ollama-anthropic|llamacpp|openrouter|cloudflare
#   optional: --model M  --turns 20  --num-ctx 8192  --max-tokens 256  --host URL
```

| Provider | Endpoint | Needs |
|---|---|---|
| `ollama` | `POST {host}/api/chat` NDJSON, `keep_alive: 30m`, `options.num_ctx`, tools | Ollama on `127.0.0.1:11434`, `llama3.1:latest` |
| `ollama-openai` | `POST {host}/v1/chat/completions` (sends `options.num_ctx`; ignored, see findings) | same |
| `ollama-anthropic` | `POST {host}/v1/messages` with `cache_control` breakpoints | same |
| `llamacpp` | `POST {host}/v1/chat/completions` + `cache_prompt: true`, `id_slot: 0` | `llama-server` on `127.0.0.1:8080` (skips if `/health` fails) |
| `openrouter` | `POST https://openrouter.ai/api/v1/chat/completions` + `session_id`, `provider{data_collection:deny, require_parameters}`, reads `usage.cost` | `OPENROUTER_API_KEY` |
| `cloudflare` | REST API `POST https://api.cloudflare.com/client/v4/accounts/{CF_ACCOUNT_ID}/ai/v1/chat/completions`, `Authorization: Bearer CF_API_TOKEN`, `cf-aig-gateway-id`, `cf-aig-metadata` (Unified Billing, no upstream key). Fallback if only `CF_AIG_TOKEN` is set: deprecated `https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/compat/chat/completions` with `cf-aig-authorization: Bearer CF_AIG_TOKEN` and the upstream key as `Authorization` | `CF_ACCOUNT_ID` + (`CF_API_TOKEN` or `CF_AIG_TOKEN` [+ `CF_UPSTREAM_KEY`, omit for BYOK stored keys]); `CF_GATEWAY_ID` defaults to `default` |

Hosted default model is `openai/gpt-4.1-mini` (auto-caches prompts ≥1024 tokens); override with `--model`.
Keys are read only from the environment, sent only as headers, and never printed; a missing key prints
`SKIP <provider>: ...` and exits 0. HTTP errors print status + the first 500 chars of the response body.

**Cache method.** `hit %` = cached / prompt per turn; the session figure is Σcached / Σprompt.
"Turns 2..N" excludes the unavoidably cold first call. `reuse of prev prompt %` = cached_N / prompt_N-1
(≈100 means everything sent last turn was reused). Sources of `cached`:
OpenAI layer `usage.prompt_tokens_details.cached_tokens`; Anthropic `cache_read_input_tokens`;
Ollama native `prompt_eval_cached_count`. Ollama 0.40 reports `prompt_eval_count` as the **full** prompt and
`prompt_eval_cached_count` as the reused prefix (verified: an identical repeat request gave 438 / 437), so
no estimation from first-turn eval + appended tokens was needed. TTFT = request start to first
`TextDelta` or `ToolCall`. Tool-call parse rate = structured calls whose name is known and whose args parse
to an object with a string `path`, divided by (all structured calls + replies that wrote a tool call as text).

## Results (2026-12-21, llama3.1:latest 8B Q4_K_M, Ollama 0.40.19, CPU only, machine shared with a concurrent Tauri build)

| Provider | Cache hit % turns 2..20 (all 20) | Uncached tokens per turn | TTFT median | Tool-call parse | Notes |
|---|---|---|---|---|---|
| `ollama` (native `/api/chat`) | **92.7** (92.5) | 54–217 | 18.7 s | 11/11 (100%) | context 8192 as requested; turn 1 warm from an earlier smoke run |
| `ollama-openai` (`/v1/chat/completions`) | **92.7** (89.7) | same | 21.8 s | 11/11 (100%) | model reloaded at context **4096**: `options.num_ctx` ignored; turn 1 cold (1346 tok, 112 s) |
| `ollama-anthropic` (`/v1/messages`) | **92.7** (92.5) | same | 20.5 s | 11/11 (100%) | also 4096; reused the OpenAI run's KV cache on turn 1 |
| `llamacpp` | not run | | | | `llama-server` not installed |
| `openrouter` | not run | | | | no `OPENROUTER_API_KEY` |
| `cloudflare` | not run | | | | no `CF_ACCOUNT_ID` / tokens |

All three Ollama layers produced token-identical sessions (same template, `temperature: 0`): prompt grew
1346 → 3137 tokens over 20 calls, 11 tool calls, 967 output tokens. Per-turn tables are in `results/`.
TTFT is dominated by prefill on a loaded CPU (~10–35 tok/s), so treat it as relative, not absolute.

## Findings that should change PLAN.md

1. **The chat template, not our request order, decides the cache prefix on local models.** Ollama's
   llama3.1 template renders tool schemas *inside the last user message* (and only when it is the last
   message). Every new user turn therefore re-evaluates the whole schema block (~210 tokens for 2 tools;
   expect 1–2k with Telar's 7 tools), and the previous user message is re-rendered without it. Hit % still
   looks high (~93%) because the prefix is long, but on CPU that tail is 20–35 s of prefill per turn.
   "tools → system → messages" (section 4 item 1) holds only for providers that serialize that way.
   Proposal: record per-model "tool placement" in the catalog; for templates like this, inline tool
   docs in the system prompt (the gpt-oss path in section 3) or use llama.cpp `--jinja` with a template
   that keeps tools in the system turn; re-measure.
2. **Show uncached tokens (and prefill time) per turn, not only hit %.** Hit % hides the absolute cost
   that matters for local models; it also hides that hosted thresholds (≥1024 tokens) gate caching.
3. **Ollama row confirmed and extended.** The OpenAI layer ignores `options.num_ctx` (ran at the 4096
   default) and so does the Anthropic layer. Switching layer or `num_ctx` reloads the model and drops
   the KV cache (112 s cold turn here). Pin one endpoint and one `num_ctx` per model; native `/api/chat`
   stays preferred. Ollama 0.40 reports cache hits directly: native `prompt_eval_cached_count`
   (`prompt_eval_count` is the full prompt), OpenAI layer `usage.prompt_tokens_details.cached_tokens`,
   Anthropic layer `cache_read_input_tokens` with Anthropic semantics (`input_tokens` excludes cached).
   It also serves Anthropic Messages at `/v1/messages` (`cache_control` accepted, caching is automatic),
   which gives the Anthropic codec a free local test target.
4. **Ollama never streams tool calls**: the call arrives whole at the end, so TTFT = total time on
   tool turns and the UI can't stream arguments. Stop reasons differ per layer (native says `stop` even
   when it called a tool; OpenAI layer `tool_calls`; Anthropic layer `tool_use`): the loop must decide
   "has tool calls" from the events, never from `stop_reason`.
5. **Cloudflare AI Gateway URL shape changed** (docs checked 2026-12-21): `gateway.ai.cloudflare.com/v1/{account}/{gateway}/compat/chat/completions`
   is deprecated for single-model calls (kept for `dynamic/` routes). Current: REST API
   `https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1/chat/completions` (and `/ai/v1/messages`),
   `Authorization: Bearer <Cloudflare API token>`, gateway via `cf-aig-gateway-id` (default gateway if
   omitted), Unified Billing so no upstream key. `cf-aig-authorization` applies only to the old URLs.
   PLAN's `/ai/v1/...` paths are right; its auth column should say so. `prompt_cache_options` and
   `x-session-affinity` were not found on the pages read; unverified.
6. **OpenRouter**: `session_id` (body) or `x-session-id` (header) is the documented sticky-routing key;
   without it stickiness starts only after the first cache hit; it is ignored when `provider.order` is set.
   So Telar should not combine `session_id` with a manual provider order.

## Not measured

llama.cpp (`cache_prompt`, `id_slot`), OpenRouter, Cloudflare AI Gateway, and the Anthropic codec
against a real Anthropic-backed endpoint (only Ollama's `/v1/messages`) are **not run**. The profiles
exist and skip cleanly; set the env vars above and run the same command to fill in the table.
