// The steps of a session, for the timeline (components/timeline.tsx): what the user said, what
// was run and changed, where Telar asked, and what went wrong, in the order of the thread.
import type { Msg, ToolPart, Used } from "@/lib/session"

export type Kind = "turn" | "tool" | "edit" | "asked" | "note" | "error"
export type Step = {
  kind: Kind
  /** The message it is in. */
  msg: string
  /** Its place among the message's parts. Without one it is the message itself, or for an error, its end. */
  part?: number
  call?: ToolPart
  /** What the user wrote, or why the run failed. */
  text?: string
  /** When it began, in milliseconds; `after`: all that is known is that it began later than this. */
  at?: number
  after?: number
  /** How long it took. */
  ms?: number
  /** What the session had used by then. */
  used?: Used
}

function kindOf(p: ToolPart): Kind {
  const { __asked: asked, __status: status } = p.args
  if (p.toolName === "__compact") return "note"
  if (asked === "deny" || p.toolName === "submit_plan" || p.toolName === "ask_user") return "asked"
  if (status === "error") return "error"
  return asked ? "asked" : p.toolName === "edit" ? "edit" : "tool"
}

// Messages that don't change stay the same objects, so only the open one is read again.
const made = new WeakMap<Msg, Step[]>()
function stepsOf(m: Msg): Step[] {
  const had = made.get(m)
  if (had) return had
  const out: Step[] = []
  if (m.role === "user" && !m.note) out.push({ kind: "turn", msg: m.id, text: m.parts.map((p) => (p.type === "text" ? p.text : "")).join(""), at: m.at, after: m.after, ms: m.ms, used: m.used })
  m.parts.forEach((p, part) => {
    if (p.type !== "tool-call" || p.toolName === "__thinking") return
    out.push({ kind: kindOf(p), msg: m.id, part, call: p, at: p.args.__at as number | undefined, ms: p.args.__ms as number | undefined, used: p.args.__used as Used | undefined })
  })
  if (m.error) out.push({ kind: "error", msg: m.id, text: m.error })
  made.set(m, out)
  return out
}
export const timeline = (messages: Msg[]): Step[] => messages.flatMap(stepsOf)

/** The user's message before or after step `i`; the first or last step when there is none. */
export function nextTurn(steps: Step[], i: number, by: 1 | -1): number {
  for (let j = i + by; j >= 0 && j < steps.length; j += by) if (steps[j].kind === "turn") return j
  return by > 0 ? steps.length - 1 : 0
}

/** What is known at step `i`, also from the steps before it: a step without a time of its own came
 *  after the latest one that has one, and what was used only adds up. */
export function known(steps: Step[], i: number) {
  const before = (ok: (s: Step) => unknown) => {
    for (let j = i; j >= 0; j--) if (ok(steps[j])) return steps[j]
  }
  const timed = before((s) => s.at ?? s.after)
  return { at: steps[i].at, after: steps[i].at ? undefined : (timed?.at ?? timed?.after), used: before((s) => s.used)?.used }
}
