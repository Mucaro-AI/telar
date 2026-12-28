# Telar gap review, 2026-12-21

Five research agents compared `PLAN.md` against 25 open-source projects plus Rex (Superlogical). This file merges their findings. Duplicates are folded together, and each item is ranked by how many independent scans raised it and by its value against its cost. Accepted items are folded into `PLAN.md` (sections 3, 5, 7 and 8). This file keeps the evidence.

**Scanned:**
- Terminal agents: Codex CLI 0.179, OpenCode 2.6.6, Crush 1.1, Gemini CLI 0.74, Qwen Code 0.30, Aider (dormant).
- Editor and desktop agents: Goose 1.64, Cline 4.1 / Desktop, Kilo Code 7.10, Zed 1.33 + ACP 1.26, Void 0.2.
- Agent platforms: OpenHands SDK / Agent Canvas 1.57, SWE-agent 1.0, mini-swe-agent v2, pi, Open Interpreter (Rust rewrite), Letta Code, Hermes Agent.
- Local-model apps: Jan 0.8.8, Cherry Studio 2.2.9, Open WebUI 0.14, AnythingLLM 1.21, LibreChat 0.8.9, LM Studio (open parts).
- Rex.

**Spot-checked by hand against the sources:** Rex's OSC 7501 spec, Jan issue #8673 (CachyOS/Wayland/NVIDIA crash), and Gemini CLI's trusted folders.

## What changed in the field

- **Dead or frozen:** Roo Code was archived in May 2026. Continue has been read-only since June. Aider has made no release since August 2025. SWE-agent has been superseded by mini-swe-agent.
- **Moved:** OpenHands is now `OpenHands/OpenHands`, with its core in `software-agent-sdk`. Goose is now `aaif-goose/goose`. pi is now `earendil-works/pi`. Gemini CLI is enterprise-only; free users moved to Antigravity CLI.
- **Licences:** Crush is FSL-1.1-MIT, which is source-available, not OSI open source. Rex is closed source under an EULA.
- **Closest neighbour:** OpenCode now ships a Rust CLI and a Rust desktop app, which puts it nearest to Telar. Kilo's CLI is an OpenCode fork.
- **Where the field has converged** (so these are table stakes now):
  - parallel sessions in git worktrees with a manager view;
  - mid-run steering and message queues;
  - workspace trust;
  - web fetch/search tools;
  - a long-lived core process that several clients attach to.

## Where Telar is already ahead (keep it that way)

Every scan agreed that none of the projects has all of these:
- Cache discipline across providers, with a visible cache-hit %.
- Rule-based trimming of old tool output before any summarising.
- A per-model edit format, chosen by evals.
- First-class tolerance for local models.
- Cost per solved task, measured by a built-in eval runner, plus the Evolve/harness2 loop.
- `.claude/` hooks, skills and agents that work unchanged.
- API keys in the OS keyring.
- Plugins that never run code inside the app.

## Accepted gaps, by phase

Each table's "Raised by" column uses these letters: R = Rex, T = terminal agents, I = editor/desktop agents, P = agent platforms, L = local-model apps.

### Phase 0 (spikes), added now
| # | Item | Raised by | Why |
|---|---|---|---|
| 0.1 | **WebKitGTK DMA-BUF guard.** In `main()`, set `WEBKIT_DISABLE_DMABUF_RENDERER=1` only when `/proc/driver/nvidia/version` exists and the user hasn't set it (Jan PR #9713). | L | Jan crashes on CachyOS + Wayland + NVIDIA (#8673). This dev machine is Intel (Meteor Lake) on Hyprland, so the guard is for users, not for us. |
| 0.2 | **Benchmark both render paths** (DMA-BUF and the fallback). The fallback is slower and breaks `backdrop-filter`. Border Beam's `filter` animation is the main suspect. | L | The go/no-go decision has to hold on the worst path. |
| 0.3 | **Spike app↔core over ACP + Telar extensions vs Tauri `invoke`/Channel.** Goose's desktop talks to its own backend over ACP. | I, T, P | Decides the daemon question below. Measure tokens/s and frame time over both. |
| 0.4 | **Packaging rules.** Ship AUR, .deb and Flatpak, and no AppImage (it bundles GPU loaders). Turn off the in-app updater on Flatpak. Turn on WebKitGTK spellcheck by hand. Don't let core startup wait on the webview. | L | Each one is a shipped Jan bug. |

### Phase 1 (headless core)
| # | Item | Raised by | Why |
|---|---|---|---|
| 1.1 | **Workspace trust, on by default.** Don't load `.telar/` or `.claude/` hooks, MCP servers, scripts or settings until the folder (or a parent) is trusted. Ask again when a hook changes. In headless mode, `--trust` is an explicit flag. Gemini ships this off by default; Telar should ship it on. | R, T, I, P | Without it, cloning a repo and opening it runs that repo's code. This is the strongest finding: 4 of 5 scans raised it. |
| 1.2 | **Headless contract.** `telar run --json` emits a JSONL event stream, with `--output-schema`, `--last-message <file>`, `resume`/`fork` and documented exit codes. `telar events --json` tails a live session. | T, R | The eval runner, CI and harness2's `substrate/telar.py` all consume it, so it has to be fixed before they are written. |
| 1.3 | **`Workspace` trait:** local, bwrap, Docker, SSH and remote (Modal/Daytona later). All tools run through it. | P | The sandbox, the eval runner and Evolve's parallel probes all need it. Adding it later would mean touching every tool. |
| 1.4 | **Eval runner design.** One container per task with pre-built images, N workers, resume keyed on a fingerprint, and cost per solved task. Report pass^k and variance over `--num-runs`. Ship a grader library (exact, regex, rubric with weights, multi-turn). | P | Phase 1's "done when" can't be measured without it. |
| 1.5 | **Tool surface.** Add `web_fetch` (capped to the context window), `web_search`, `glob`, `grep` and `ask_user` (structured choices), all deferred behind `tool_search` so the default prompt stays small. Give `bash` an optional background mode plus `bash_output`, and the agent may stop only processes it started. | T, I, L, R | Without its own search tools the model routes search through `bash`, which weakens plan mode and permission rules. Every competitor ships web tools. |
| 1.6 | **SWE-agent ACI guards.** Reject edits that fail syntax or lint, with the error shown. Use a windowed file viewer, short structured search output, and an explicit "no output" message. | P | Cheap, backed by research, and helps local models most. |
| 1.7 | **Steering, queue and `/goal`.** Messages typed mid-run either steer at the next tool boundary or queue. `/goal` keeps working until an independent check accepts, within a token budget. | T, I, P | This has become the norm (Codex, Qwen, Zed, Goose, pi). It extends verify-before-exit. |
| 1.8 | **Shadow-git checkpoints.** Snapshots go to a separate git dir, so untracked files are captured and the user's history is untouched. Restore offers files only, conversation only, or both, plus Compare. | I, P | Safer than committing into the user's repo, and it gives the scrubber's "undo to here" real options. |
| 1.9 | **Safe resume.** A resumed or forked session drops back to `ask` permission mode unless the user pinned a mode. | R | Rex keeps the permission-skip flag across resume by default; don't copy that. |
| 1.10 | **Debuggability.** `telar doctor`; `telar debug prompt` dumps the exact provider payload. Log exact request bodies, which also makes replay exact. Redact secrets in logs and transcripts. | T, P | Cache stability is Telar's whole cost story, so you have to be able to see the prefix. |

### Phase 2 (app MVP)
| # | Item | Raised by | Why |
|---|---|---|---|
| 2.1 | **One status vocabulary:** idle / working / blocked(permission, question, auth) / done-unseen / error. It drives the sidebar dots, OS notifications, ACP and the CLI. The CLI emits **OSC 7501** (with subagents as child ids) and **OSC 7577** for resume. | R, T, I | Gives "done but not seen" an unread state, and Rex and other terminals show "Telar is waiting for you" for free. |
| 2.2 | **OS notifications** when blocked, failed, finished, or a command runs long. Clicking one opens the session. Rate-limited. | R, T, I | Agents run long. Tauri's notification plugin is enough. |
| 2.3 | **First-run onboarding.** Detect local servers, add a provider, test the connection, list its models, and recommend one that fits the hardware ("Run a local model" card). | L, I | Today the new-session screen has no path to a working model. |
| 2.4 | **Composer:** paste images and attach files/PDFs (auto-resized). Queue chips above the composer (edit / remove / send now). Images from MCP tools reach the model as images. | L, T, I | Screenshots are daily work, and queue chips fit the one-column layout. |
| 2.5 | **Review:** accept or reject per hunk, a "follow the agent" toggle, and inline review comments that steer. The approval `A` key gets **"Always for <pattern>"**, which writes a safe allow/deny rule from the actual command. Rule precedence: deny > confirm > allow > tool default. | I | The read-only diff sheet becomes a real review tool. |
| 2.6 | **Session search and export.** SQLite FTS over the JSONL logs, wired into ⌘K. Export to Markdown/JSON/HTML. Import Claude Code and Codex logs. | L, P, I | Cheap given the log design. |
| 2.7 | **MCP management depth:** per-server status, "Add to Telar" deeplinks, remote-MCP OAuth, per-server timeouts, and an elicitation form UI. **Customize → Installed:** one searchable inventory of tools, skills, rules, MCP servers, hooks and plugins, with toggles and their source scope. | L, I | Builds on the TuffUI MCP panel and §5's "show where each setting came from". |
| 2.8 | **Privacy and network:** no telemetry, plus a docs page listing every outbound host; HTTPS proxy with custom CA; movable data folder; temporary sessions. | L, R | Corporate users hit the proxy issue on day one. |
| 2.9 | **i18n wiring, starting with Spanish.** Strings go through a catalogue from the first screen. | L | Cheap now, expensive later. |
| 2.10 | **Spend limits:** warnings at 70% and 85% of a daily or monthly cap, with monthly spend shown in the context chip. | T | Extends the per-session budget. |

### Phase 3 (extensibility)
| # | Item | Raised by | Why |
|---|---|---|---|
| 3.1 | **Parallel sessions in git worktrees + agent-manager board.** One card per worktree with status, last output and +/-, and Apply / PR / Trash actions. **Arena mode** runs one prompt on 2–4 models and lets you pick the winner. | I, T | Every live competitor converged here. It keeps §3's one-writer rule (one writer per worktree), and the board is where the loom lanes live. |
| 3.2 | **ACP client mode.** Run Claude Code, Codex, Goose or pi as session backends inside Telar. These are also Evolve's external baselines. | I, P | Telar hosts other agents as well as serving ACP. |
| 3.3 | **Agent-maintained memory + skill curator.** `/remember` and auto-notes go to a git-backed memory folder. A background review every N turns proposes skills into quarantine. The curator tracks usage, archives stale skills, and supports pin/lock and an audit ledger with rollback. | P, T, I | The everyday learning loop users notice. Evolve validates what it proposes (see 5.x). |
| 3.4 | **Recipes:** parameterised, shareable workflows (params, required extensions, shell-check retries, JSON response schema, sub-recipes, deeplinks). Recipe "activities" fill the new-session chips. | I | The chips get real content. |
| 3.5 | **Installer discipline** for `telar plugin add` and any setup that writes into other agents' configs: `--dry-run`, `status`, remove only what Telar installed, and never overwrite foreign files without `--force`. | R | Rex does this well. |
| 3.6 | **Scheduled and recurring runs**, created from chat or the UI, running headless on the core. | I, L, T | Needs the daemon (below). |

### Phase 4 (cost and safety)
- **Prompt-cache warming** while you're idle, aware of each provider's TTL (OpenCode). (T)
- **Background compaction**, plus native provider compaction where offered. (T)
- **A cheap critic model** that scores trajectories and doubles as an AI reviewer for approvals in auto mode. (P, T)
- **A managed policy scope** that sits above every other scope and can only tighten them; an invalid file locks everything. (R, T, I)
- **Model fallback chains** on quota or errors, outside OpenRouter too. (T, P)
- **LSP diagnostics** fed back after edits, and a tree-sitter **repo map** for local models with small contexts. (T)

### Phase 5 (Evolve)
- **Acceptance gate:** split tasks into train, validation and holdout (turns from one session stay together). Accept a change only if a paired permutation test gives p < 0.05 on holdout. A failed evaluation never counts as a win.
- **Pareto front of success vs cost per solved task,** with hard regression checks on prompt tokens, cache-hit % and output size.
- **GEPA (DSPy) as a cheap mode** for single-slot edits. The full Propose–Probe–Compose handles changes across slots.
- **Online proposes, offline verifies:** candidates from 3.3 wait in quarantine until Evolve promotes them. User-locked files are off-limits. Every accepted change can be rolled back on its own.
- **Critic triage of probes,** and **remote parallel probes** through the `Workspace` trait.
- **External baselines** (Claude Code, Codex, mini-swe-agent) run through ACP client mode on the same tasks.
- **Toolset ablation per model family**, to find the smallest tool set that works.
- **Opt-in mining of the user's own sessions** into task sets.

## Open decision: make the core a daemon?

Four scans independently pointed the same way: one long-lived `telar serve` process that owns sessions, the permission queue, and MCP/LSP processes. The app, the CLI, ACP and later a phone or web client all attach to it. Examples: Crush and Qwen `serve`, Codex app-server, OpenCode's service, Goose (desktop over ACP), and the OpenHands Agent Server.
- **Gain:** a session survives closing the app; `telar` CLI and app share live sessions; scheduled runs and remote/SSH cores come free; `telar acp` gets used every day.
- **Cost:** the app no longer embeds the core in-process. That means a local socket with auth from day one and some per-token overhead, which spike 0.3 will measure.
- **Spike result (2026-12-21):** an out-of-process core over stdio JSON-RPC matched the in-process `Channel`: about 65k msg/s, with the same frame times and latency at 100 tok/s (`spikes/shell/README.md`). Transport is not a reason to stay in-process.
- **Recommendation:** build Phase 1's core so it can run as `telar serve`. The app attaches over ACP plus Telar extensions on a local socket, with auth from day one. The CLI embeds the same core when no daemon is running.

## Considered and not adopted (for now)

- **An in-process extension API** (pi's ~30 lifecycle events): it contradicts §5's "hooks are subprocesses, no in-process plugins in v1". Revisit after v1.
- **Lua or another embedded scripting language** (Rex): files plus subprocess hooks are cheaper and fit harness2.
- **Becoming a terminal or multiplexer** (Rex): integrate through OSC 7501/7577 instead.
- **A semantic codebase index** (Kilo): §4 deliberately prefers grep plus a repo map.
- **A bundled inference engine, RAG/knowledge bases, voice, sync, OpenTelemetry, A2A, chat-app channels and a browser tool:** low value for a coding agent, or one MCP preset away. A Playwright MCP preset can come in Phase 3.
- **A local model manager** (quant picker, fit hint, GPU layers): medium value. Do the thin version by driving Ollama pull and LM Studio `lms get` after Phase 2, not by downloading weights ourselves.

## Sources

The agents' full reports with links are in this session's history. Key links:
- Rex: superlogical.com/rex/docs/build/program-status, /program-resume, /customize/resume-rules, /automate/agent-skill.
- Jan: github.com/janhq/jan issues #8673, #9432, PR #9713.
- Gemini CLI: geminicli.com/docs/cli/trusted-folders.
- pi: github.com/earendil-works/pi (project_trust, extensions).
- Codex: learn.chatgpt.com/docs/non-interactive-mode.
- Qwen: qwenlm.github.io/qwen-code-docs (goals, arena, serve).
- OpenCode: opencode.ai/docs (warming, snapshots, compaction).
- Goose: goose-docs.ai (recipes, elicitation).
- Cline: docs.cline.bot (checkpoints, kanban).
- Kilo: kilo.ai/docs/automate/agent-manager.
- OpenHands: github.com/OpenHands/benchmarks, software-agent-sdk.
- Hermes: hermesagent.com/docs (curator).
- Letta: docs.letta.com/letta-code/memory.
- SWE-agent ACI paper.
