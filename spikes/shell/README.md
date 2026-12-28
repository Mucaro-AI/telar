# Spike 0a + 0c: Tauri shell on WebKitGTK, in-process core vs ACP core

Measured 2026-12-21 on the dev machine:
- **Hardware and display:** Intel Meteor Lake iGPU, Hyprland (Wayland), one 2560×1600 monitor at 60 Hz, scale 1.
- **Software:** WebKitGTK 2.54.5, release build. The window was tiled by Hyprland to 1269×1543.
- **Load:** the machine was otherwise idle; Ollama had a model loaded but was not running anything.

## What runs

`TELAR_BENCH=<label>` makes the app open `src/bench/Bench.tsx` instead of the main page. The scenarios, in order:

| Scenario | What it does |
|---|---|
| `idle`, `idle_beam*` | Ambient motion: a Thinking Orb, a meter ring and three subagent lanes, all animated with anime.js. The `idle_beam*` runs add Border Beam in five styles. |
| `scroll_2k` | Scrolls a virtualized transcript of 2,000 messages (`@tanstack/react-virtual`) from top to bottom in 8 s. |
| `stream_*` | 1,000 tokens at 100 tok/s, rendered into the last message with stick-to-bottom. |
| `flood_*` | 20,000 messages as fast as possible, not rendered: transport only. |

There are two transports. Both carry the same ACP `session/update` JSON string.
- `inproc` is the core inside the shell, pushing over a Tauri `Channel`.
- `acp` is the core as a child process (`telar --fake-acp-core`) speaking JSON-RPC over stdio. The shell relays each line to the same `Channel`.

Frame times come from `requestAnimationFrame` deltas, which WebKit rounds to 1 ms. A frame counts as "dropped" when it takes longer than 25 ms, i.e. at least one missed vsync.

## Run

```bash
cd telar/app && npx tauri build --no-bundle
```

```bash
cd telar && TELAR_BENCH=dmabuf TELAR_BENCH_EXIT=1 TELAR_BENCH_OUT=spikes/shell/out app/src-tauri/target/release/telar
```

```bash
cd telar && WEBKIT_DISABLE_DMABUF_RENDERER=1 TELAR_BENCH=fallback TELAR_BENCH_EXIT=1 TELAR_BENCH_OUT=spikes/shell/out app/src-tauri/target/release/telar
```

The window has to stay visible while it runs, because hidden webviews throttle `requestAnimationFrame`.

## Results (clean run)

Each cell is fps / dropped frames %, with latency or throughput where it applies.

| Scenario | DMA-BUF (default) | Fallback (NVIDIA path) |
|---|---|---|
| idle | 60 / 0 | 60 / 0 |
| idle + Beam `md` (working style) | 60 / 0 | **39.7 / 18.9** |
| idle + Beam `line` | 60 / 0 | **37.3 / 76.5** |
| idle + Beam `md`, static colours | 60 / 0 | 46.9 / 2.7 |
| idle + Beam `line`, static colours | 60 / 0 | **60 / 0** |
| idle + Beam `pulse-outside` (waiting style) | 60 / 0 | 53.6 / 0.5 |
| scroll 2k transcript | 60 / 0 | 59.3 / 1.7 |
| stream 100 tok/s, in-process | 60 / 0, p95 0.8 ms | 60 / 0, p95 3.6 ms |
| stream 100 tok/s, in-process + Beam | 60 / 0, p95 1.2 ms | **39.1 / 85.2**, p95 24.7 ms |
| stream 100 tok/s, ACP + Beam | 60 / 0, p95 1.7 ms | **38.6 / 88.0**, p95 25.5 ms |
| flood, in-process | 63.7k msg/s | 55.2k msg/s |
| flood, ACP stdio | 65.8k msg/s | 65.8k msg/s |

The latency columns can't be read as absolute values. They compare the Rust `SystemTime` with the webview's `performance.timeOrigin`, and those two clocks disagree by about 1 ms. That's why some medians come out negative. Compare paths against each other, not against zero.

An earlier run, made while the codec spike was running Ollama on the CPU, showed the same pattern but with more noise.

## Findings

1. **WebKitGTK is a go.** On the default path, every scenario holds 60 fps with no dropped frames, including a 2,000-message transcript and 100 tok/s streaming under Beam.
2. **Beam is the only thing that breaks on the fallback path.** It animates `filter` (blur plus hue-rotate), and without DMA-BUF that work runs on the CPU. Turning off the hue animation (`staticColors`) and using the `line` style brings it back to 60 fps with no drops. Rule: when the shell runs with `WEBKIT_DISABLE_DMABUF_RENDERER` set, the app uses Beam `line` with static colours in both the working and waiting states. On the waiting state, motion distinguishes it from working, so colour alone has to separate the two there.
3. **The ACP transport costs nothing measurable.** A child process over stdio matches the in-process `Channel` on throughput (about 65k msg/s against a need of about 100/s) and on latency at 100 tok/s. Transport cost is therefore not a reason against running the core as a separate process (`telar serve` / `telar acp`), so the decision rests on the product reasons in GAPS.md.
4. **Flood latency is the webview's main thread, not the transport.** Both paths queue 150–200 ms when 20k messages arrive in 0.3 s. The core should coalesce text deltas to one message per frame (about 16 ms) when it is producing faster than that.
