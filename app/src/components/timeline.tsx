// The timeline of the shown session: a slim bar over the composer with a mark for every step.
// Going along it scrolls the thread there. It opens on request and is a slider like any other.
import * as React from "react"
import { ArrowsInLineVertical, ClockCounterClockwise, PencilSimple, ShieldCheck, Terminal, User, WarningCircle, X, type Icon } from "@phosphor-icons/react"
import { IconButton } from "@/components/ui/action-button"
import { getState, subscribe, type Msg } from "@/lib/session"
import { known, nextTurn, timeline, type Kind, type Step } from "@/lib/timeline"
import { lang, t } from "@/lib/i18n"
import { cn } from "@/lib/utils"

/** Each kind has its own place and height in the bar, so its colour isn't all that tells it apart.
 *  In drawing order: what matters most comes last, over the others. */
const MARKS: Record<Kind, { icon: Icon; line: string; className: string }> = {
  tool: { icon: Terminal, line: "12V16", className: "stroke-muted-foreground/60" },
  note: { icon: ArrowsInLineVertical, line: "7V11M@ 17V21", className: "stroke-muted-foreground" },
  edit: { icon: PencilSimple, line: "9V19", className: "stroke-brand" },
  turn: { icon: User, line: "2V26", className: "stroke-foreground/70" },
  asked: { icon: ShieldCheck, line: "20V27", className: "stroke-warning" },
  error: { icon: WarningCircle, line: "1V8", className: "stroke-negative" },
}
const TONE: Partial<Record<Kind, string>> = { edit: "text-brand", asked: "text-warning", error: "text-negative" }

const locale = lang === "es" ? "es" : "en-US"
const count = new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 })
const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" })
const dayAndTime = new Intl.DateTimeFormat(locale, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })
const clock = (at: number) => (new Date(at).toDateString() === new Date().toDateString() ? time : dayAndTime).format(at)
function lasted(ms: number) {
  const s = Math.round(ms / 1000)
  return ms < 60_000 ? `${(ms / 1000).toFixed(1)}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`
}

const thread = () => document.querySelector<HTMLElement>("[data-thread]")
/** Where a step is in the thread. Tool runs are folded into one line, which is then the place of
 *  all of them. */
function placeOf(step: Step): HTMLElement | null {
  const msg = thread()?.querySelector<HTMLElement>(`[data-msg="${step.msg}"]`) ?? null
  if (!msg || step.part == null) return msg
  return [...msg.querySelectorAll<HTMLElement>("[data-part]")].findLast((el) => Number(el.dataset.part) <= step.part!) ?? msg
}

/** The step the reader is at, or null at the end of the thread. The steps are in the order of the
 *  thread, so it takes about ten looks to find it among thousands. */
function here(steps: Step[]): number | null {
  const view = thread()
  if (!view || !steps.length || view.scrollHeight - view.scrollTop - view.clientHeight < 2) return null
  const line = view.getBoundingClientRect().top + view.clientHeight / 3
  let low = 0, high = steps.length - 1
  while (low < high) {
    const mid = Math.ceil((low + high) / 2), at = placeOf(steps[mid])?.getBoundingClientRect()
    if (at && (steps[mid].kind === "error" && steps[mid].part == null ? at.bottom : at.top) <= line) low = mid
    else high = mid - 1
  }
  return low
}

/** Scrolls the thread to a step. At once: a smooth scroll would lag behind the slider. */
function scrollTo(el: HTMLElement, step: Step, last: boolean) {
  const view = thread()!
  const box = view.getBoundingClientRect(), at = el.getBoundingClientRect()
  // A failed run is told at the end of its message, which can be long.
  const to = step.kind === "error" && step.part == null ? at.bottom - box.bottom + 40 : at.top - box.top - Math.max(24, (box.height - at.height) / 3)
  // At its very end the thread follows a run, which would carry an earlier step away.
  const end = view.scrollHeight - view.clientHeight - (getState().running && !last ? 4 : 0)
  view.scrollTop = Math.min(view.scrollTop + to, end)
  // Told now and not with the next frame: text that comes in between would be followed.
  view.dispatchEvent(new Event("scroll"))
}

/** The steps, at most about three times a second: a run changes the messages with every frame. */
function useSteps() {
  const [steps, setSteps] = React.useState(() => timeline(getState().messages))
  React.useEffect(() => {
    let timer = 0
    const look = () => {
      timer ||= window.setTimeout(() => {
        timer = 0
        setSteps(timeline(getState().messages))
      }, 300)
    }
    look()
    const off = subscribe(look)
    return () => {
      off()
      clearTimeout(timer)
    }
  }, [])
  return steps
}

export const Timeline = React.memo(function Timeline({ describe, onRewind, onClose }: { describe: (step: Step) => string; onRewind?: (m: Msg) => void; onClose: () => void }) {
  const steps = useSteps()
  // Null until it is used: the latest step, also while more come.
  const [picked, setPicked] = React.useState(() => here(steps))
  const outlined = React.useRef<{ el?: HTMLElement; timer?: number }>({})
  const clear = () => {
    clearTimeout(outlined.current.timer)
    outlined.current.el?.removeAttribute("data-here")
  }
  React.useEffect(() => clear, [])
  const max = Math.max(steps.length - 1, 1)
  const marks = React.useMemo(
    () => (Object.keys(MARKS) as Kind[]).map((kind) => [kind, steps.map((s, i) => (s.kind === kind ? `M${i} ${MARKS[kind].line.replace("@", String(i))}` : "")).join("")] as const),
    [steps],
  )
  if (!steps.length) return null
  const i = Math.min(picked ?? steps.length - 1, steps.length - 1)
  const step = steps[i]
  const go = (to: number) => {
    setPicked(to)
    const el = placeOf(steps[to])
    clear()
    if (!el) return // it was rewound a moment ago
    scrollTo(el, steps[to], to === steps.length - 1)
    el.setAttribute("data-here", "")
    outlined.current = { el, timer: window.setTimeout(clear, 1500) }
  }
  const { at, after, used } = known(steps, i)
  const facts = [
    at ? clock(at) : after ? t("after {time}", { time: clock(after) }) : "",
    step.ms != null ? t("took {time}", { time: lasted(step.ms) }) : "",
    used ? t(used.cost ? "{n} tokens, {cost} so far" : "{n} tokens so far", { n: count.format(used.tokens), cost: `$${used.cost.toFixed(3)}` }) : "",
  ].filter(Boolean).join(" · ")
  // Read out on every step, and a message or a command can be pages long.
  const text = describe(step).slice(0, 300).replace(/\s+/g, " ")
  const mark = MARKS[step.kind]
  const rewind = step.kind === "turn" ? onRewind : undefined
  return (
    <section
      data-timeline
      aria-label={t("Timeline")}
      onKeyDown={(e) => {
        if (e.key !== "Escape") return
        e.preventDefault()
        onClose()
      }}
      className="flex flex-col gap-1.5 rounded-2xl bg-surface px-3 py-2"
    >
      <div className="flex items-center gap-1">
        <div className="relative h-7 min-w-0 flex-1 rounded-md has-[input:focus-visible]:ring-2 has-[input:focus-visible]:ring-brand">
          {/* One path for each kind, so two thousand steps are six elements. The slider's thumb is 6px wide. */}
          <svg viewBox={`0 0 ${max} 28`} preserveAspectRatio="none" aria-hidden="true" className="absolute inset-y-0 start-[3px] h-full w-[calc(100%-6px)] overflow-visible">
            {marks.map(([kind, d]) => d && <path key={kind} d={d} vectorEffect="non-scaling-stroke" strokeWidth={steps.length > 250 ? 1 : 2} className={MARKS[kind].className} />)}
          </svg>
          <input
            type="range"
            min={0}
            max={steps.length - 1}
            value={i}
            aria-label={t("Step of the session")}
            aria-valuetext={[text, facts].filter(Boolean).join(" · ")}
            onChange={(e) => go(e.target.valueAsNumber)}
            onKeyDown={(e) => {
              // The larger step of a slider: a message of the user instead of a tenth of the session.
              if (e.key !== "PageUp" && e.key !== "PageDown") return
              e.preventDefault()
              go(nextTurn(steps, i, e.key === "PageUp" ? 1 : -1))
            }}
            className="absolute inset-0 m-0 size-full cursor-pointer appearance-none bg-transparent outline-none [&::-moz-range-thumb]:h-7 [&::-moz-range-thumb]:w-1.5 [&::-moz-range-thumb]:rounded-full [&::-moz-range-thumb]:border-0 [&::-moz-range-thumb]:bg-foreground [&::-webkit-slider-runnable-track]:h-7 [&::-webkit-slider-thumb]:h-7 [&::-webkit-slider-thumb]:w-1.5 [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:rounded-full [&::-webkit-slider-thumb]:bg-foreground"
          />
        </div>
        <IconButton icon={X} iconWeight="bold" label={t("Close the timeline")} variant="quiet" size="sm" onClick={onClose} />
      </div>
      <div className="flex min-h-7 flex-wrap items-center gap-x-3 gap-y-0.5">
        <span className="flex min-w-0 flex-[1_1_14rem] items-center gap-2 text-[0.8125rem]">
          <mark.icon className={cn("size-4 shrink-0", TONE[step.kind] ?? "text-muted-foreground")} aria-hidden="true" />
          <span dir="auto" title={text} className="truncate">{text}</span>
        </span>
        {rewind && (
          <IconButton
            icon={ClockCounterClockwise}
            label={t("Rewind to here")}
            variant="quiet"
            size="sm"
            onClick={() => {
              const m = getState().messages.find((x) => x.id === step.msg)
              if (m) rewind(m)
            }}
          />
        )}
        <span className="text-xs text-muted-foreground tabular-nums">{facts}</span>
      </div>
    </section>
  )
})
