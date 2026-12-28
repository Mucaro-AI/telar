// Phase 0 spike (a) + (c): frame times on WebKitGTK and transport cost of an
// in-process core (Tauri Channel) vs an out-of-process ACP core (stdio relay).
// Runs when the app starts with TELAR_BENCH=<label>; see spikes/shell/README.md.
import * as React from "react"
import { Channel, invoke } from "@tauri-apps/api/core"
import { useVirtualizer } from "@tanstack/react-virtual"
import { animate, stagger } from "animejs"
import { BorderBeam } from "border-beam"
import { ThinkingOrb } from "thinking-orbs"

type Msg = { role: "user" | "assistant"; text: string }
type Stats = Record<string, number>

const LOREM = "The agent read three files, ran the test suite and found the failing assertion in the parser. It then edited the tokenizer so quoted strings keep their escapes, re-ran the tests and they pass. "
const CODE = "\n```rust\nfn parse(s: &str) -> Result<Token, Error> {\n    let mut it = s.chars().peekable();\n    while let Some(c) = it.next() { /* … */ }\n}\n```\n"

function seed(n: number): Msg[] {
  return Array.from({ length: n }, (_, i) => ({
    role: i % 2 ? "assistant" : "user",
    text: i % 2 ? LOREM.repeat(1 + (i % 4)) + (i % 7 === 1 ? CODE : "") : `Question ${i}: why does the parser drop escapes?`,
  }))
}

const nowUs = () => (performance.timeOrigin + performance.now()) * 1000
const pct = (xs: number[], p: number) => {
  if (!xs.length) return NaN
  const s = [...xs].sort((a, b) => a - b)
  return +s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))].toFixed(2)
}
const frameStats = (d: number[]): Stats => ({
  frames: d.length,
  fps: +(1000 / (d.reduce((a, b) => a + b, 0) / d.length)).toFixed(1),
  p50: pct(d, 50), p95: pct(d, 95), p99: pct(d, 99), max: +Math.max(...d).toFixed(1),
  // A frame over 1.5x the 60 Hz budget means at least one vsync was missed.
  dropped_pct: +((100 * d.filter((x) => x > 25).length) / d.length).toFixed(2),
})

function sampleFrames(ms: number): Promise<number[]> {
  return new Promise((done) => {
    const d: number[] = []
    let last = performance.now()
    const end = last + ms
    const tick = (t: number) => {
      d.push(t - last)
      last = t
      t < end ? requestAnimationFrame(tick) : done(d.slice(1))
    }
    requestAnimationFrame(tick)
  })
}

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms))

export default function Bench({ label }: { label: string }) {
  const [msgs, setMsgs] = React.useState(() => seed(2000))
  const [beam, setBeam] = React.useState(false)
  const [variant, setVariant] = React.useState<{ size: "md" | "line" | "pulse-outside"; staticColors?: boolean }>({ size: "md" })
  const [log, setLog] = React.useState<string[]>([])
  const scroller = React.useRef<HTMLDivElement>(null)
  const stick = React.useRef(false)
  const anim = React.useRef<HTMLDivElement>(null)

  const v = useVirtualizer({
    count: msgs.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => 120,
    overscan: 6,
  })

  // Ambient motion that is always on in a real run: meter ring + subagent lanes.
  React.useEffect(() => {
    const root = anim.current!
    const a = animate(root.querySelectorAll("[data-lane]"), { scaleX: [0.1, 1], duration: 1800, delay: stagger(300), loop: true, alternate: true, ease: "inOut(2)" })
    const b = animate(root.querySelector("[data-ring]")!, { strokeDashoffset: [44, 4], duration: 2400, loop: true, alternate: true, ease: "inOut(2)" })
    return () => void (a.revert(), b.revert())
  }, [])

  React.useLayoutEffect(() => {
    if (stick.current) v.scrollToIndex(msgs.length - 1, { align: "end" })
  }, [msgs, v])

  React.useEffect(() => {
    const results: Record<string, unknown> = { label, ua: navigator.userAgent, dpr: devicePixelRatio, viewport: [innerWidth, innerHeight] }
    const note = (s: string) => setLog((l) => [...l, s])

    async function stream(path: "inproc" | "acp", rate: number, count: number, render: boolean) {
      const lat: number[] = []
      let got = 0
      const t0 = performance.now()
      const all = new Promise<void>((done) => {
        const ch = new Channel<string>()
        ch.onmessage = (raw) => {
          const m = JSON.parse(raw)
          lat.push((nowUs() - m.params._meta.t) / 1000)
          if (render) {
            const text: string = m.params.update.content.text
            setMsgs((ms) => {
              const next = ms.slice()
              next[next.length - 1] = { ...next[next.length - 1], text: next[next.length - 1].text + text }
              return next
            })
          }
          if (++got === count) done()
        }
        invoke(path === "inproc" ? "stream_inproc" : "stream_acp", { rate, count, on: ch })
      })
      return { all, lat, t0, got: () => got }
    }

    async function streamScenario(name: string, path: "inproc" | "acp", withBeam: boolean) {
      setBeam(withBeam)
      setMsgs((ms) => [...ms, { role: "assistant", text: "" }])
      stick.current = true
      await wait(300)
      const s = await stream(path, 100, 1000, true)
      const frames = await sampleFrames(9500)
      await Promise.race([s.all, wait(3000)])
      stick.current = false
      results[name] = { ...frameStats(frames), received: s.got(), lat_ms_p50: pct(s.lat, 50), lat_ms_p95: pct(s.lat, 95), lat_ms_p99: pct(s.lat, 99) }
      note(`${name}: ${JSON.stringify(results[name])}`)
    }

    async function flood(name: string, path: "inproc" | "acp", count: number) {
      const s = await stream(path, 0, count, false)
      await Promise.race([s.all, wait(30000)])
      const secs = (performance.now() - s.t0) / 1000
      results[name] = { received: s.got(), secs: +secs.toFixed(3), msgs_per_s: Math.round(s.got() / secs), lat_ms_p50: pct(s.lat, 50), lat_ms_p95: pct(s.lat, 95) }
      note(`${name}: ${JSON.stringify(results[name])}`)
    }

    ;(async () => {
      await wait(1500) // let fonts, canvas orbs and the first layout settle
      setBeam(false)
      results.idle = frameStats(await sampleFrames(4000))
      note(`idle: ${JSON.stringify(results.idle)}`)
      setBeam(true)
      await wait(500)
      results.idle_beam = frameStats(await sampleFrames(4000))
      note(`idle_beam: ${JSON.stringify(results.idle_beam)}`)
      // Which Beam styles survive the non-DMA-BUF (NVIDIA) render path?
      for (const vr of [{ size: "line" }, { size: "md", staticColors: true }, { size: "line", staticColors: true }, { size: "pulse-outside" }] as const) {
        setVariant(vr)
        await wait(500)
        const k = `idle_beam_${vr.size}${"staticColors" in vr ? "_static" : ""}`
        results[k] = frameStats(await sampleFrames(4000))
        note(`${k}: ${JSON.stringify(results[k])}`)
      }
      setVariant({ size: "md" })
      setBeam(false)

      // Scroll the whole 2k-message transcript top to bottom in 8 s.
      const el = scroller.current!
      el.scrollTop = 0
      await wait(300)
      const t0 = performance.now()
      const scroll = (t: number) => {
        el.scrollTop = ((t - t0) / 8000) * (el.scrollHeight - el.clientHeight)
        if (t - t0 < 8000) requestAnimationFrame(scroll)
      }
      requestAnimationFrame(scroll)
      results.scroll_2k = frameStats(await sampleFrames(8000))
      note(`scroll_2k: ${JSON.stringify(results.scroll_2k)}`)

      await streamScenario("stream_inproc", "inproc", false)
      await streamScenario("stream_inproc_beam", "inproc", true)
      await streamScenario("stream_acp_beam", "acp", true)
      setBeam(false)
      await flood("flood_inproc", "inproc", 20000)
      await flood("flood_acp", "acp", 20000)

      const path = await invoke<string>("bench_report", { name: label, json: JSON.stringify(results, null, 2) })
      note(`wrote ${path}`)
    })()
    // Runs once per launch by design.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  return (
    <div className="flex h-svh flex-col bg-background text-foreground">
      <div ref={scroller} className="flex-1 overflow-y-auto">
        <div className="relative mx-auto w-full max-w-[44rem]" style={{ height: v.getTotalSize() }}>
          {v.getVirtualItems().map((it) => (
            <div key={it.key} data-index={it.index} ref={v.measureElement} className="absolute inset-x-0 px-4 py-3" style={{ transform: `translateY(${it.start}px)` }}>
              <div className={msgs[it.index].role === "user" ? "ml-auto w-fit max-w-[80%] rounded-2xl bg-muted px-4 py-2" : "whitespace-pre-wrap leading-7"}>
                {msgs[it.index].text}
              </div>
            </div>
          ))}
        </div>
      </div>
      <div ref={anim} className="mx-auto w-full max-w-[44rem] px-4 pb-6">
        <div className="mb-2 flex items-center gap-3 text-sm text-muted-foreground">
          <ThinkingOrb state="working" size={20} color="#5a8bff" />
          <svg width="18" height="18" viewBox="0 0 18 18"><circle data-ring cx="9" cy="9" r="7" fill="none" stroke="var(--brand)" strokeWidth="2" strokeDasharray="44" /></svg>
          {[0, 1, 2].map((i) => <div key={i} className="h-1 w-24 overflow-hidden rounded bg-muted"><div data-lane className="h-full origin-left bg-[var(--brand)]" /></div>)}
          <span className="ml-auto font-mono text-xs">{label} · {log.length} done</span>
        </div>
        <BorderBeam active={beam} size={variant.size} staticColors={variant.staticColors} colorVariant="ocean" theme="dark" borderRadius={22} duration={2.4}>
          <div className="rounded-[22px] bg-card px-4 py-4 text-sm text-muted-foreground">Bench composer</div>
        </BorderBeam>
        <pre className="mt-2 max-h-40 overflow-auto text-[11px] leading-4 text-muted-foreground">{log.join("\n")}</pre>
      </div>
    </div>
  )
}
