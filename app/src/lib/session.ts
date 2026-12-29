// The live session: folds Telar core events (the same JSON `telar run --json` prints)
// into UI state. Commands go to the in-process core through Tauri (src-tauri/src/bridge.rs).
import { useSyncExternalStore } from "react"
import { Channel, invoke } from "@tauri-apps/api/core"
import type { ThreadMessageLike } from "@assistant-ui/react"
import type { FileChange, DiffLine } from "@/components/ui/file-changes"
import type { PlanStep } from "@/components/ui/plan-editor"
import { diffLines } from "@/lib/diff"
import { lang, t } from "@/lib/i18n"
import type { Picture } from "@/lib/pictures"
import { readable, shell } from "@/lib/shell"

export type ToolPart = {
  type: "tool-call"
  toolCallId: string
  toolName: string
  args: Record<string, unknown>
  result?: unknown
}
type TextPart = { type: "text"; text: string }
type Part = TextPart | ToolPart

export type Msg = { id: string; role: "user" | "assistant"; parts: Part[]; done: boolean; /** Files in the session's folder (`actions.image`). */ images?: string[]; /** Telar wrote this to the agent, not the user. */ note?: boolean; /** A run ended with this reply. */ ended?: boolean; /** The user stopped the reply before it began or in the middle of its text. */ stopped?: boolean; /** Why the run that ended here failed. */ error?: string } & MsgTimes
/** What the session had used so far. */
export type Used = { tokens: number; cost: number }
/** Of the user's messages, for the timeline. `at` and `ms`: when the agent read it and how long it
 *  worked on it, for one of this window. `after`: a loaded one came later than this. */
type MsgTimes = { at?: number; after?: number; ms?: number; used?: Used }

export type Model = { spec: string; name: string; detail: string; free: boolean; context?: number | null; price: [number, number] }
/** A search for better instructions, as core/src/evolve.rs keeps it. */
export type Versus = { before: [number, number]; after: [number, number]; success: number; success_p: number; cost: number; cost_p: number }
export type EvolveRun = {
  id: string
  started: number
  tasks: string
  holdout: string | null
  model: string
  editor: string
  search: string[]
  held: string[]
  rounds: number
  runs: number
  finals: number
  budget: number
  spent: number
  /** The first is what was in use at the start. */
  trees: { why: string; versus: Versus | null; kept: boolean }[]
  best: number
  verdicts: { tree: number; versus: Versus; chance: number; better: boolean }[]
  step: "baseline" | "propose" | "probe" | "decide" | "finished"
  done: number
  of: number
  error: string | null
}
export type EvolvePage = {
  runs: { run: EvolveRun; running: boolean; better: boolean | null; in_use: boolean }[]
  tasks: { name: string; prompt: string; check: string }[]
  applied: Record<string, string>
  /** Something is in use, which can also be a change that only takes files away. */
  can_undo: boolean
  /** Why the sandbox it needs doesn't work here. */
  sandbox: string | null
}
export type EvolveStart = Pick<EvolveRun, "model" | "rounds" | "runs" | "finals" | "budget" | "holdout"> & { tasks: string | null; editor: string | null; id: string | null }
export type SessionRow = { id: string; title: string; cwd: string; model: string; end: string; snippet?: string | null; pinned?: boolean; archived?: boolean; updated?: number }
/** Where a provider's key comes from; null when it isn't connected. */
export type KeySource = "environment" | "keyring" | null
export type Provider = "openrouter" | "cloudflare" | "anthropic" | "tavily"
/** The core's permission modes. */
export type Mode = "ask" | "accept-edits" | "plan" | "auto" | "full"
/** Harness profile (core/src/profile.rs); applies when a session starts. */
export type Profile = "telar" | "minimal" | "claude-like" | "codex-like"
export type MemoryPage = {
  project: { path: string; entries: string[] }
  user: { path: string; entries: string[] }
  limit: number
  /** `text` is the file that adding it writes, `replaces` the skill of its name that it would overwrite. */
  proposals: { name: string; description: string; project: string; instructions: string; text: string; like: { name: string; path: string; same_name: boolean } | null; replaces: Record<"project" | "user", { path: string; text: string } | null> }[]
  recipes: { name: string; description: string; params: Record<string, string>; model: string | null; project: boolean; ok: boolean }[]
  schedules: { name: string; at: string; recipe: string; cwd: string; next: string | null; max_cost: number }[]
}
/** `movable`: it is in one of Telar's own folders, so it can be archived. */
export type InstalledSkill = { name: string; path: string; movable: boolean }
/** Skills that went unused for `days`, and pairs that repeat each other. `covered`: the logs go
 *  back that far; otherwise `stale` is empty. Times are in milliseconds since 1970. */
export type SkillReport = {
  days: number
  sessions: number
  since: number | null
  covered: boolean
  stale: (InstalledSkill & { tokens: number; last: number | null })[]
  alike: [InstalledSkill, InstalledSkill][]
}
type RunOpts = { mode?: Mode | null; profile?: Profile | null; maxCost?: number | null; worktree?: boolean }
export type PermissionAsk = { seq: number; tool: string; arg: string; reason: string; rule: string }
/** A submitted plan waits; it can go on in one of `modes`. */
export type PlanReview = { seq: number; modes: Mode[] }
/** What became of a submitted plan: `plan` as it was answered, so with the user's changes. */
export type PlanAnswer = { plan: string; decision: "allow" | "deny" | "ask"; mode?: Mode | null; comment?: string | null }
export type Question = { seq?: number; question: string; options: string[] }

export type State = {
  /** Live session in this window (the core is running it). */
  id: string | null
  /** A past session shown read-only; sending continues it in a new linked session. */
  viewing: string | null
  /** The conversation was rewound: only what came before this user message of `viewing` (counted
   *  from 0) is shown, and sending goes on from there in a new session. */
  before: number | null
  messages: Msg[]
  /** Sent while the agent works, and not read by it yet. */
  queued: ({ id: string } & Draft)[]
  running: boolean
  permission: PermissionAsk | null
  question: Question | null
  review: PlanReview | null
  plan: PlanStep[]
  cost: number
  /** Input and output of all its requests. */
  tokens: number
  /** Prompt size of the latest turn, and the part of it read from cache. */
  context: number
  cachedPct: number
  error: string | null
  /** The model gave no complete reply (`error`) and is asked again at the time `until`. */
  retry: { error: string; until: number } | null
  /** The last run ended in an error, so sending its prompt again makes sense. */
  failed: boolean
  /** The past session being opened: still loading, or why it couldn't be read. */
  load: "loading" | { error: string } | null
  cwd: string
  model: string
  models: Model[]
  sessions: SessionRow[]
  connected: Record<Provider, KeySource>
  mode: Mode
  profile: Profile
  /** The model new sessions start with, from settings.toml; null keeps the last one picked. */
  defaultModel: string | null
  /** The only modes the managed policy allows; null for all of them. */
  allowedModes: string[] | null
  /** Sessions whose run ended in the background and that haven't been opened since. */
  unread: string[]
  /** Models and providers have loaded once. */
  ready: boolean
  /** MCP servers of the open session, as they connected at its start. */
  mcp: McpStatus[]
  /** The shown session's git worktree, when it runs in one. */
  worktree: Worktree | null
  /** Start new sessions in a git worktree of the project. */
  useWorktree: boolean
  /** Other live sessions of this window, by id: they keep running and folding here. */
  bg: Record<string, Slice>
  /** Counts the changes to `drafts` other than typing, so they are read again. */
  drafted: number
}

export type Draft = { text: string; images: Picture[] }
/** What isn't sent yet by session id, "new" for the new chat. Outside State, so typing renders the
 *  composer and nothing else. ponytail: in memory only; localStorage if drafts should outlive the window. */
export const drafts = new Map<string, Draft>()
const NONE: Draft = { text: "", images: [] }
export const draftOf = (key: string) => drafts.get(key) ?? NONE
export const draftKey = (s: State) => s.id ?? s.viewing ?? "new"

export type Worktree = { id: string; repo: string; path: string; branch: string; base: string; cwd: string; model: string; task: string; arena?: string | null }
export type WorktreeStat = { files: number; added: number; removed: number }
/** What one live session owns; the rest of State is the window's. */
const SLICE = ["id", "messages", "queued", "running", "permission", "question", "review", "mode", "plan", "cost", "tokens", "context", "cachedPct", "error", "retry", "failed", "mcp", "worktree", "cwd", "model"] as const
export type Slice = Pick<State, (typeof SLICE)[number]>
const sliceOf = (s: State) => Object.fromEntries(SLICE.map((k) => [k, s[k]])) as Slice

export type Harness = {
  commands: { name: string; description: string; skill?: boolean }[]
  hooks: { event: string; matcher: string; command: string }[]
  agents: { name: string; description: string }[]
  /** `signed_in`: the keyring has a sign-in for this remote server. */
  mcp: { name: string; source: string; signed_in: boolean }[]
  /** `claude`: Claude Code's id for one it installed; then `hooks` and `servers` say what it runs once on. */
  plugins: { name: string; version: string; description: string; source: string; commit: string; claude: string | null; on: boolean; hooks: string[]; servers: string[] }[]
  sources: string[]
  trusted: boolean
}
export type McpStatus = { server: string; ok: boolean; tools: number; error?: string | null }
/** A `task` call's subagent, folded from its wrapped events. Several can run at once. The
 *  ids of `calls` start with the `task` call's, as the core's revert wants them. */
export type SubRun = {
  agent: string
  calls: ToolPart[]
  tokens: number
  /** When it began and how long it took, for one that ran in this window. */
  at?: number
  ms?: number
  /** It has asked the user something. */
  waiting?: boolean
  /** Set once it has ended, which can be before its call has a result; `error` says why it failed. */
  end?: "done" | "failed"
  error?: string
  /** Its model gave no complete reply and is asked again. */
  retry?: string
}

/** What going back to a message does to the files (src-tauri/src/rewind.rs). */
export type Change = { path: string; fate: "modified" | "added" | "deleted"; added: number; removed: number }
export type RewindPreview = { seen: string; files: Change[]; left_out: string[] }
export type RewindFiles = ({ state: "known" } & RewindPreview) | { state: "unchanged" } | { state: "unknown" }
type RewindOutcome = { done: { before: string; after: string; files: Change[] } } | { changed: RewindPreview }

/** Called with what there is to say, in passing, about a session that isn't shown. */
let note: (text: string) => void = () => {}
export const onNote = (f: typeof note) => void (note = f)

/** What new chats start with: the folder and the mode chosen for them, whatever the shown session has. */
let project = localStorage.getItem("telar.cwd") ?? ""
const newMode = () => (localStorage.getItem("telar.mode") as Mode | null) ?? "ask"

let state: State = {
  id: null,
  viewing: null,
  before: null,
  messages: [],
  queued: [],
  running: false,
  permission: null,
  question: null,
  review: null,
  plan: [],
  cost: 0,
  tokens: 0,
  context: 0,
  cachedPct: 0,
  error: null,
  retry: null,
  failed: false,
  load: null,
  cwd: project,
  model: localStorage.getItem("telar.model") ?? "",
  models: [],
  sessions: [],
  connected: { openrouter: null, cloudflare: null, anthropic: null, tavily: null },
  mode: newMode(),
  profile: (localStorage.getItem("telar.profile") as Profile | null) ?? "telar",
  defaultModel: null,
  allowedModes: null,
  unread: [],
  ready: false,
  mcp: [],
  worktree: null,
  useWorktree: localStorage.getItem("telar.worktree") === "1",
  bg: {},
  drafted: 0,
}

const listeners = new Set<() => void>()
export const subscribe = (l: () => void) => (listeners.add(l), () => void listeners.delete(l))
const set = (fn: (s: State) => Partial<State>) => {
  state = { ...state, ...fn(state) }
  listeners.forEach((l) => l())
}
const setShown = set
/** A setter for background session `sid`: folds see its slice as if it were shown. */
const setBg = (sid: string) => (fn: (s: State) => Partial<State>) =>
  set((s) => (s.bg[sid] ? { bg: { ...s.bg, [sid]: { ...s.bg[sid], ...pickSlice(fn({ ...s, ...s.bg[sid] })) } } } : {}))
/** The setter for session `sid`, shown or not; null means the shown one. */
const setOf = (sid: string | null) => (sid && sid !== state.id ? setBg(sid) : setShown)
const pickSlice = (p: Partial<State>) => Object.fromEntries(Object.entries(p).filter(([k]) => (SLICE as readonly string[]).includes(k))) as Partial<Slice>
export const useSession = () =>
  useSyncExternalStore(
    subscribe,
    () => state,
  )
export const getState = () => state

// ---------- folding events ----------

let n = 0
const uid = (p: string) => `${p}${++n}`
/** The first user message starts with the core's <env> note; the user typed what follows. */
// The env note and hook context are for the model, not the transcript.
// What the user typed: no env note, no hook context, and only the line of an expanded /command.
const userText = (t: string) => {
  const s = (t.includes("</env>") ? t.slice(t.lastIndexOf("</env>") + 6) : t).replace(/\s*<hook_context>[\s\S]*?<\/hook_context>/g, "").trim()
  return /^<command-name>([\s\S]*?)<\/command-name>/.exec(s)?.[1] ?? s
}

const withoutFirst = <T,>(xs: T[], hit: (x: T) => boolean) => {
  const i = xs.findIndex(hit)
  return i < 0 ? xs : xs.toSpliced(i, 1)
}
const lastAssistant = (ms: Msg[]) => (ms.length && ms[ms.length - 1].role === "assistant" ? ms[ms.length - 1] : null)
const withOpen = (ms: Msg[], fn: (m: Msg) => Msg): Msg[] => {
  const open = lastAssistant(ms)
  return open ? [...ms.slice(0, -1), fn(open)] : [...ms, fn({ id: uid("a"), role: "assistant", parts: [], done: false })]
}

/** Changes one tool call, in the latest message that has it (some providers reuse ids). The
 *  other messages stay the same objects, so their turns don't render again. */
const withCall = (ms: Msg[], id: unknown, fn: (p: ToolPart) => ToolPart): Msg[] => {
  const hit = (p: Part): p is ToolPart => p.type === "tool-call" && p.toolCallId === id
  const at = ms.findLastIndex((m) => m.parts.some(hit))
  return at < 0 ? ms : ms.with(at, { ...ms[at], parts: ms[at].parts.map((p) => (hit(p) ? fn(p) : p)) })
}
const isOpen = (p: Part): p is ToolPart => p.type === "tool-call" && p.args.__status === "running"
/** A call that is over, as `status`. Its subagent isn't waiting to try again any more. */
const over = (args: ToolPart["args"], status: string): ToolPart["args"] => ({ ...args, ...(args.__sub ? { __sub: { ...(args.__sub as SubRun), retry: undefined } } : {}), __status: status })
/** The turn is over: a call still without a result was stopped, and won't get one. */
const settle = (ms: Msg[]): Msg[] =>
  ms.map((m) => (m.done && !m.parts.some(isOpen) ? m : { ...m, done: true, parts: m.parts.map((p) => (isOpen(p) ? { ...p, args: over(p.args, "stopped") } : p)) }))

/** The run is over too, with the last reply. An empty one was stopped before it began, if the
 *  user did stop the run: it can also end at a limit, or because the model said nothing. */
const ended = (ms: Msg[], stopped = false, error?: string): Msg[] =>
  settle(ms).map((m, i, all) => (i === all.length - 1 && !m.ended ? { ...m, ended: true, ...(stopped && m.role === "assistant" && !m.parts.length ? { stopped: true } : {}), ...(error ? { error } : {}) } : m))

/** The latest message of the user, with how long the run that ends now worked on it. */
const timed = (ms: Msg[]): Msg[] => {
  const i = ms.findLastIndex((m) => m.role === "user" && !m.note), at = ms[i]?.at
  return at && ms[i].ms == null ? ms.with(i, { ...ms[i], ms: Date.now() - at }) : ms
}

/** The call that runs now: the first one of the latest reply without a result, of `tool` if one is.
 *  A script's own calls aren't in the thread, so they count as the script's. */
const withCurrent = (ms: Msg[], tool: unknown, args: ToolPart["args"]): Msg[] => {
  const open = lastAssistant(ms)?.parts.filter(isOpen) ?? []
  const now = open.find((p) => (p.args.__tool ?? p.toolName) === tool) ?? open[0]
  return now ? withOpen(ms, (m) => ({ ...m, parts: m.parts.map((p) => (p === now ? { ...now, args: { ...now.args, ...args } } : p)) })) : ms
}

/** What was used is known right after a reply, so its calls get it then. */
const withUsed = (ms: Msg[], used: Used): Msg[] => {
  const fresh = (p: Part): p is ToolPart => p.type === "tool-call" && !p.toolName.startsWith("__") && !p.args.__used
  return lastAssistant(ms)?.parts.some(fresh) ? withOpen(ms, (m) => ({ ...m, parts: m.parts.map((p) => (fresh(p) ? { ...p, args: { ...p.args, __used: used } } : p)) })) : ms
}

const lines = (t: string) => (t === "" ? [] : t.replace(/\n$/, "").split("\n"))
/** One edit call as one hunk (its id is the call id, so review can revert it). Where an edit
 *  lands isn't known before it ran, so its start is 0 until `placed` reads it from the result. */
function fileChange(name: string, a: Record<string, unknown>, id: string): FileChange[] {
  const full = String(a.path ?? a.file_path ?? a.filePath ?? "")
  const path = state.cwd && full.startsWith(`${state.cwd}/`) ? full.slice(state.cwd.length + 1) : full // models often send absolute paths
  const cap = (ls: DiffLine[]) => (ls.length > 400 ? [...ls.slice(0, 400), { type: "context" as const, text: `… ${ls.length - 400} more lines` }] : ls)
  const hunk = name === "write"
    ? cap(lines(String(a.content ?? "")).map((text) => ({ type: "add" as const, text })))
    : cap(diffLines(lines(String(a.old_string ?? "")), lines(String(a.new_string ?? ""))))
  const start = name === "write" ? 1 : 0
  return [{ id: path, path, status: name === "write" ? "added" : "modified", hunks: [{ id, oldStart: start, newStart: start, lines: hunk }] }]
}

/** What the tool's result adds to an edit: the line it landed on, and whether a written file
 *  was already there (core/src/tools.rs writes both). */
function placed(files: FileChange[], result: string): FileChange[] {
  const line = Number(/^Edited .*, near line (\d+)\)/.exec(result)?.[1])
  if (line) return files.map((f) => ({ ...f, hunks: f.hunks.map((h) => ({ ...h, oldStart: line, newStart: line })) }))
  return result.startsWith("Overwrote ") ? files.map((f) => ({ ...f, status: "modified" })) : files
}

/** An apply_patch call's files, one hunk each, with id `call#path` so review can revert a file.
 *  Its result says which line each `@@` section landed on, per file, in the patch's order. */
function patchChanges(input: string, id: string, result = ""): FileChange[] {
  const out: FileChange[] = []
  const names = [...new Set([...input.matchAll(/^\*\*\* (?:Add|Update|Delete) File: (.+)$/gm)].map((m) => m[1].trim()))]
  const landed = result.split("\n").slice(1, names.length + 1).map((l) => (/^M .* \(line ([\d, ]+)\)$/.exec(l)?.[1] ?? "").split(", ").map(Number))
  let starts: number[] = [], added = 0, inside = false // of the file being read; `added`: by its sections so far
  for (const l of input.split("\n")) {
    const m = /^\*\*\* (Add|Update|Delete) File: (.+)$/.exec(l)
    if (m) {
      const raw = m[2].trim()
      const path = state.cwd && raw.startsWith(`${state.cwd}/`) ? raw.slice(state.cwd.length + 1) : raw
      const start = m[1] === "Update" ? 0 : 1
      out.push({ id: path, path, status: m[1] === "Add" ? "added" : m[1] === "Delete" ? "deleted" : "modified", hunks: [{ id: `${id}#${raw}`, oldStart: start, newStart: start, lines: [] }] })
      starts = start ? [] : landed[names.indexOf(raw)] ?? []
      added = 0
      inside = start === 1
      continue
    }
    if (l.trim() === "*** End Patch") break
    const hunk = out[out.length - 1]?.hunks[0]
    if (!hunk || l.startsWith("***")) continue
    const head = l.startsWith("@@") // the first section may do without
    if (head || !inside) {
      const at = starts.shift() || 0
      if (hunk.lines.length) hunk.lines.push({ type: "context", text: "⋯", ...(at ? { jump: { old: at - added, new: at } } : {}) })
      else if (at) Object.assign(hunk, { oldStart: at - added, newStart: at })
      inside = true
    }
    if (head) continue
    const type = l[0] === "+" ? "add" : l[0] === "-" ? "remove" : "context"
    added += type === "add" ? 1 : type === "remove" ? -1 : 0
    hunk.lines.push({ type, text: l.slice(1) })
  }
  return out
}

type Call = { id: string; name: string; args_json: string }
/** A call as the transcript shows it, until its result comes. */
function toolPart(c: Call, live: boolean): ToolPart {
  let args: Record<string, unknown>
  try { args = JSON.parse(c.args_json) } catch { args = { raw: c.args_json } }
  const ui = { __status: "running", __at: live ? Date.now() : undefined }
  if (c.name === "edit" || c.name === "write" || c.name === "apply_patch") {
    const files = c.name === "apply_patch" ? patchChanges(String(args.input ?? ""), c.id) : fileChange(c.name, args, c.id)
    return { type: "tool-call", toolCallId: c.id, toolName: "edit", args: { ...args, files, __tool: c.name, ...ui } }
  }
  return { type: "tool-call", toolCallId: c.id, toolName: c.name, args: { ...args, ...ui } }
}
/** A line in the transcript about the session itself: its context, its model, a notice. */
const aside = (args: ToolPart["args"], live: boolean): ToolPart => ({ type: "tool-call", toolCallId: uid("k"), toolName: "__compact", args: { ...args, __at: live ? Date.now() : undefined }, result: "" })
/** The images an event brings, by their file in the session's folder. */
const filesIn = (e: Record<string, unknown>) => ((e.images as { file: string }[] | undefined) ?? []).map((i) => i.file)
/** The call with its result, which also says where an edit landed. */
function withResult(p: ToolPart, e: Record<string, unknown>, live: boolean): ToolPart {
  const at = p.args.__at as number | undefined, text = String(e.content)
  let files = p.args.files as FileChange[] | undefined
  if (files && e.ok) files = p.args.__tool === "apply_patch" ? patchChanges(String(p.args.input ?? ""), p.toolCallId, text) : placed(files, text)
  const images = filesIn(e)
  return { ...p, result: text, args: { ...over(p.args, e.ok ? "success" : "error"), ...(files ? { files } : {}), ...(images.length ? { __images: images } : {}), __ms: at && live ? Date.now() - at : undefined } }
}

function planFrom(a: Record<string, unknown>): PlanStep[] {
  const items = (a.items as { text: string; status: string }[] | undefined) ?? []
  return items.map((it, i) => ({
    id: `t${i}`,
    text: it.text,
    estimate: { seconds: 0, tokens: 0 },
    status: it.status === "done" ? "done" : it.status === "in_progress" ? "running" : "pending",
  }))
}

/** What a tool is given, for reading: an MCP tool's arguments come as JSON. */
function given(tool: string, arg: string): string {
  if (!tool.startsWith("mcp__")) return arg
  try {
    return Object.entries(JSON.parse(arg) as object).map(([key, v]) => `${key}: ${typeof v === "string" ? v : JSON.stringify(v, null, 2)}`).join("\n")
  } catch {
    return arg
  }
}

type Ev = { type: string; [k: string]: unknown }
const streamed: Record<string, boolean> = {} // text deltas arrived for a session's current model turn
const asked: Record<string, boolean> = {} // a session's next `permission` event is the user's answer

// Desktop notifications for these come from the bridge (src-tauri/src/bridge.rs).
const ENDS: Record<string, string> = {
  budget: t("Stopped at your spend limit."),
  max_turns: t("Stopped after the turn limit."),
  stuck: t("Stopped: the agent kept repeating a call that can't succeed."),
  verify_failed: t("Finished, but its own check still fails."),
}

/** What one of the events of `task`'s subagent changes. */
function subStep(sub: SubRun, e: Record<string, unknown>, task: string, live: boolean): Partial<SubRun> {
  const ms = sub.at && Date.now() - sub.at
  switch (e.type) {
    case "assistant":
      return { retry: undefined, calls: [...sub.calls, ...((e.calls as Call[]) ?? []).map((c) => toolPart({ ...c, id: `${task}/${c.id}` }, live))] }
    case "tool_result": {
      // The latest one: some local models use the same ids in every turn.
      const at = sub.calls.findLastIndex((c) => c.toolCallId === `${task}/${e.id}`)
      return at < 0 ? {} : { calls: sub.calls.with(at, withResult(sub.calls[at], e, live)) }
    }
    case "retry":
      return e.wait == null ? {} : { retry: t("No complete reply yet. Trying again in {n} s", { n: Number(e.wait) }) }
    case "status":
      return { waiting: String(e.state).startsWith("blocked") }
    case "done":
      return { ms, end: e.reason === "done" ? "done" : "failed", error: ENDS[String(e.reason)] }
    case "error":
      return { ms, end: "failed", error: String(e.message) }
  }
  return {}
}

/** Folds one event of session `sid` (null: the shown one, e.g. a replay). */
function fold(e: Ev, live: boolean, sid: string | null = null) {
  const key = sid ?? ""
  const set = setOf(sid)
  // Whatever comes next, from the model or a Stop, ends the wait. Not what goes on beside it.
  if (live && e.type !== "title" && e.type !== "mcp" && (sid && sid !== state.id ? state.bg[sid] : state)?.retry) set(() => ({ retry: null }))
  switch (e.type) {
    case "session_start":
      // A replayed session keeps the model and mode you picked, which continuing it would use.
      // A worktree session's project is the checkout it was made from.
      return set(() => ({ cwd: String(e.repo ?? e.cwd), ...(live && { model: String(e.model), mode: e.mode as Mode }), error: null, mcp: [] }))
    case "worktree": {
      // Not logged: the bridge says which worktree the session runs in.
      return set(() => ({ worktree: e.worktree as Worktree }))
    }
    case "mcp":
      return set((st) => ({ mcp: [...st.mcp.filter((m) => m.server !== e.server), { server: String(e.server), ok: Boolean(e.ok), tools: Number(e.tools), error: e.error as string | null }] }))
    case "subagent": {
      const inner = e.ev as Record<string, unknown>
      if (inner.type === "notice") return fold(inner as Ev, live, sid)
      if (["text_delta", "reasoning_delta", "hook", "permission", "check"].includes(String(inner.type))) return
      const usage = inner.type === "usage" ? Number(inner.input) + Number(inner.output) : 0
      return set((st) => {
        let who = String(e.agent)
        const messages = withCall(st.messages, e.id, (p) => {
          if (p.args.description) who += ` (${p.args.description})`
          const sub = (p.args.__sub as SubRun | undefined) ?? { agent: String(e.agent), calls: [], tokens: 0, at: live ? Date.now() : undefined }
          return { ...p, args: { ...p.args, __sub: { ...sub, tokens: sub.tokens + usage, ...subStep(sub, inner, String(e.id), live) } } }
        })
        return {
          messages,
          tokens: st.tokens + usage,
          cost: st.cost + (inner.type === "usage" || inner.type === "compact" ? Number(inner.cost) || 0 : 0),
          // `question_wait` follows with the number to answer it by.
          ...(inner.type === "question" ? { question: { question: `${who}: ${inner.question}`, options: (inner.options as string[]) ?? [] } } : {}),
        }
      })
    }
    case "user": {
      const text = userText(String(e.text))
      const images = filesIn(e)
      const when = live ? { at: Date.now() } : e.after ? { after: Number(e.after) } : {}
      asked[key] = false
      return set((s) => ({
        error: null,
        failed: false,
        queued: live && !e.note ? withoutFirst(s.queued, (q) => q.text.trim() === text.trim()) : s.queued,
        messages: [
          ...settle(s.messages),
          { id: uid("u"), role: "user", parts: [{ type: "text", text }], done: true, ...(images.length ? { images } : {}), ...(e.note ? { note: true } : {}), ...when, ...(s.tokens ? { used: { tokens: s.tokens, cost: s.cost } } : {}) },
          ...(live ? [{ id: uid("a"), role: "assistant" as const, parts: [], done: false }] : []),
        ],
      }))
    }
    case "text_delta":
      streamed[key] = true
      return set((s) => ({
        messages: withOpen(s.messages, (m) => {
          const parts = [...m.parts]
          const last = parts[parts.length - 1]
          if (last?.type === "text") parts[parts.length - 1] = { type: "text", text: last.text + String(e.text) }
          else parts.push({ type: "text", text: String(e.text) })
          return { ...m, parts }
        }),
      }))
    case "reasoning_delta":
      // One quiet line per stretch of thinking. The text may be empty: the model thinks, but shows nothing yet.
      return set((s) => ({
        messages: withOpen(s.messages, (m) => {
          const last = m.parts[m.parts.length - 1]
          if (last?.type !== "tool-call" || last.toolName !== "__thinking")
            return { ...m, parts: [...m.parts, { type: "tool-call", toolCallId: uid("k"), toolName: "__thinking", args: { text: String(e.text) }, result: "" }] }
          return { ...m, parts: [...m.parts.slice(0, -1), { ...last, args: { text: String(last.args.text) + String(e.text) } }] }
        }),
      }))
    case "notice": {
      const part = aside({ kind: "notice", text: e.message }, live)
      // Messages are read in the order they were sent, so the blocked one is the first.
      const blocked = live && String(e.message).startsWith("A UserPromptSubmit hook blocked your message")
      return set((s) => ({ queued: blocked ? s.queued.slice(1) : s.queued, messages: withOpen(s.messages, (m) => ({ ...m, parts: [...m.parts, part] })) }))
    }
    case "assistant": {
      const text = String(e.text ?? "")
      const calls = (e.calls as Call[]) ?? []
      const addText = !streamed[key] && text.trim() !== ""
      streamed[key] = false
      let plan: PlanStep[] | null = null
      const tools = calls.map((c) => toolPart(c, live))
      for (const p of tools) if (p.toolName === "todo") plan = planFrom(p.args)
      return set((s) => ({
        plan: plan ?? s.plan,
        messages: withOpen(s.messages, (m) => ({ ...m, parts: [...m.parts, ...(addText ? [{ type: "text" as const, text }] : []), ...tools], ...(e.stopped ? { stopped: true } : {}) })),
      }))
    }
    case "tool_result":
      return set((s) => {
        const messages = withCall(s.messages, e.id, (p) => withResult(p, e, live))
        // Calls of one reply run one after another, but for subagents, which can run together.
        const next = live && lastAssistant(messages)?.parts.find(isOpen)
        return { messages: next && next.toolName !== "task" ? withCurrent(messages, null, { __at: Date.now() }) : messages }
      })
    case "reverted": {
      const ids = (e.ids as string[]) ?? []
      return set((s) => ({
        messages: s.messages.map((m) => {
          // A patch counts as reverted once all of its files are.
          const gone = (p: Part): boolean => {
            if (p.type !== "tool-call") return false
            const files = (p.args.files as FileChange[] | undefined) ?? []
            return ids.includes(p.toolCallId) || (files.length > 0 && files.every((f) => f.hunks.every((h) => ids.includes(h.id))))
          }
          const mark = (p: Part): Part => {
            if (p.type !== "tool-call") return p
            if (gone(p)) return { ...p, args: { ...p.args, __reverted: true } }
            const sub = p.args.__sub as SubRun | undefined
            return sub?.calls.some(gone) ? { ...p, args: { ...p.args, __sub: { ...sub, calls: sub.calls.map(mark) } } } : p
          }
          const parts = m.parts.map(mark)
          return parts.some((p, i) => p !== m.parts[i]) ? { ...m, parts } : m
        }),
      }))
    }
    case "permission_request":
      return set(() => ({ permission: { seq: Number(e.seq), tool: String(e.tool), arg: given(String(e.tool), String(e.arg)), reason: String(e.reason), rule: String(e.rule) } }))
    case "permission": {
      // What was decided about the call that runs now. Most are settled by a rule; the ones the user
      // was asked about are marked.
      const mine = asked[key]
      asked[key] = false
      return mine ? set((s) => ({ messages: withCurrent(s.messages, e.tool, { __asked: e.decision }) })) : undefined
    }
    case "checkpoint": {
      // Made right before the call that runs now. The bridge adds the time when a session is loaded.
      // An undo makes one too (turn 0), and so do subagents, whose calls aren't told apart here.
      if (!e.at || e.turn === 0) return
      return set((s) => {
        const now = lastAssistant(s.messages)?.parts.find(isOpen)
        return now && now.toolName !== "task" && !now.args.__at ? { messages: withCurrent(s.messages, null, { __at: Number(e.at) }) } : {}
      })
    }
    case "question":
      return set(() => ({ question: { question: String(e.question), options: (e.options as string[]) ?? [] } }))
    case "question_wait":
      return set((s) => ({ question: s.question ? { ...s.question, seq: Number(e.seq) } : null }))
    case "plan_request":
      return set(() => ({ review: { seq: Number(e.seq), modes: e.modes as Mode[] } }))
    case "plan":
      asked[key] = false // that was the wait before it
      // An approved plan ends plan mode in the core, so the mode control follows.
      return set((s) => ({
        review: null,
        mode: live && e.mode ? (e.mode as Mode) : s.mode,
        messages: withCall(s.messages, e.id, (p) => ({ ...p, args: { ...p.args, __plan: { plan: e.plan, decision: e.decision, mode: e.mode, comment: e.comment } } })),
      }))
    case "usage": {
      const input = Number(e.input), cached = Number(e.cached)
      return set((s) => {
        // An outside agent reports the size of its context, with no output, and not what is new.
        const used = { tokens: Number(e.output) ? s.tokens + input + Number(e.output) : Math.max(s.tokens, input), cost: s.cost + (Number(e.cost) || 0) }
        return { ...used, context: input + Number(e.output), cachedPct: input ? Math.round((100 * cached) / input) : 0, messages: withUsed(s.messages, used) }
      })
    }
    case "compact": {
      // Shown as its own line; the context chip drops to the new size until the next turn reports.
      const part = aside({ kind: e.kind, before: e.before, after: e.after, summary: e.summary }, live)
      return set((s) => ({ context: Number(e.after), cost: s.cost + (Number(e.cost) || 0), messages: withOpen(s.messages, (m) => ({ ...m, parts: [...m.parts, part] })) }))
    }
    case "check": {
      // Only a failed checkpoint shows: from here on, changes can't be undone.
      if (e.kind !== "checkpoint" || e.ok) return
      const part = aside({ kind: "no-undo", summary: e.detail }, live)
      return set((s) => ({ messages: withOpen(s.messages, (m) => ({ ...m, parts: [...m.parts, part] })) }))
    }
    case "retry": {
      // The reply broke off and is asked for again: what it had streamed goes away.
      // Thinking at the end always belongs to it, text only when it was streamed.
      const text = streamed[key]
      streamed[key] = false
      const gone = (p?: Part) => (p?.type === "tool-call" ? p.toolName === "__thinking" : text && p?.type === "text")
      return set((s) => ({
        retry: live && e.wait != null ? { error: String(e.error), until: Date.now() + Number(e.wait) * 1000 } : null,
        messages: withOpen(s.messages, (m) => {
          const parts = [...m.parts]
          while (gone(parts[parts.length - 1])) parts.pop()
          return { ...m, parts }
        }),
      }))
    }
    case "title":
      // The small model named the session (the list has the name): its cost is the session's.
      if (live) actions.refreshSessions()
      return set((s) => ({ tokens: s.tokens + (Number(e.input) + Number(e.output) || 0), cost: s.cost + (Number(e.cost) || 0) }))
    case "fallback": {
      // The failed model and why, as a line in the transcript; the session runs on `to` from here.
      const part = aside({ kind: "fallback", from: e.from, to: e.to, summary: e.error }, live)
      return set((s) => ({ model: live ? String(e.to) : s.model, messages: withOpen(s.messages, (m) => ({ ...m, parts: [...m.parts, part] })) }))
    }
    case "status":
      asked[key] = e.state === "blocked_permission" || (e.state === "working" && asked[key])
      if (e.state === "working") return set(() => ({ running: true, error: null, failed: false }))
      return
    case "done":
      if (live) actions.refreshSessions()
      return set((s) => ({ running: false, error: ENDS[String(e.reason)] ?? s.error, permission: null, question: null, review: null, messages: ended(live ? timed(s.messages) : s.messages, e.reason === "stopped", ENDS[String(e.reason)]) }))
    case "error":
      return set((s) => ({ running: false, permission: null, question: null, review: null, error: String(e.message), failed: true, messages: ended(live ? timed(s.messages) : s.messages, false, String(e.message)) }))
  }
}

// ---------- actions ----------

const fresh = (): Partial<State> => ({ id: null, queued: [], viewing: null, before: null, messages: [], running: false, permission: null, question: null, review: null, plan: [], cost: 0, tokens: 0, context: 0, cachedPct: 0, error: null, retry: null, failed: false, load: null, mcp: [], worktree: null, cwd: project, mode: newMode() })

const without = <T,>(o: Record<string, T>, k: string) => Object.fromEntries(Object.entries(o).filter(([x]) => x !== k))

/** Puts the shown live session in the background, where it keeps running. */
const stash = () => set((s) => (s.id ? { bg: { ...s.bg, [s.id]: sliceOf(s) } } : {}))

/** Counts changes of the shown session, so an answer that arrives after one is recognized as stale. */
let view = 0
/** Shows something else: a live session keeps running in the background. */
const go = (to: Partial<State> = {}) => {
  view++
  streamed[""] = false
  stash()
  set(() => ({ ...fresh(), ...to }))
}
/** The load `actions.open` started last. */
let opening: Promise<void> = Promise.resolve()

/** The start the shown view waits for. Its session has no id yet: `id` gives it once there is
 *  one, or null when it couldn't start. `queued` is what was typed for it, its prompt first. */
type Start = { view: number; id: Promise<string | null>; queued: State["queued"]; stopped: boolean }
let starting: Start | null = null
const waitsFor = () => (starting?.view === view ? starting : null)
/** The shown live session, also while it starts, so what is sent to it meanwhile arrives in order. */
const shownId = () => waitsFor()?.id ?? Promise.resolve(state.id)

/** Changes a draft from outside the composer. */
export const editDraft = (key: string, to: (d: Draft) => Draft) => {
  drafts.set(key, to(draftOf(key)))
  set((s) => ({ drafted: s.drafted + 1 }))
}
/** Puts unsent messages back in the draft they came from, before what was typed since. */
export const returnDraft = (key: string, ...lost: Draft[]) =>
  editDraft(key, (d) => {
    const all = [...lost, d]
    return { text: all.map((x) => x.text).filter((x) => x.trim()).join("\n\n"), images: all.flatMap((x) => x.images) }
  })

/** Starts a session; its events fold into the shown view if `shown`, else into its own slice.
 *  `read` settles when the agent has read the prompt, or fails when the session dies before. */
async function start(text: string, model: string, shown: boolean, arena?: string, o: RunOpts = {}, images: Picture[] = []) {
  const s = state
  const on = new Channel<string>()
  const mine = view
  const prompt = { id: uid("q"), text, images }
  let named!: (id: string | null) => void
  const me: Start = { view, id: new Promise((ok) => (named = ok)), queued: [prompt], stopped: false }
  if (shown) {
    starting = me
    set(() => ({ queued: me.queued }))
  }
  const settled = (id: string | null) => {
    if (starting === me) starting = null
    named(id)
  }
  let sid: string | null = null
  let begun!: () => void, died!: (why: string) => void
  const read = new Promise<void>((ok, no) => ((begun = ok), (died = no)))
  // A session has a row in the list from its first message on. The arena doesn't wait for this; its card shows the error.
  read.then(() => actions.refreshSessions(), () => {})
  // Calm streaming: text deltas are joined and applied once per frame. Any other event
  // flushes them first, so the order of text and tool calls holds.
  let pending: Ev | null = null, frame = 0
  const flush = () => {
    cancelAnimationFrame(frame)
    frame = 0
    if (pending) fold(pending, true, sid)
    pending = null
  }
  on.onmessage = (line) => {
    const e = JSON.parse(line) as Ev
    if (e.type === "session_start") {
      sid = String(e.session)
      if (shown && view === mine && state.id == null) {
        // What was typed while it started is a draft of this session now.
        const key = draftKey(state)
        drafts.set(sid, draftOf(key))
        drafts.delete(key)
        set(() => ({ id: sid }))
      } else set((st) => ({ bg: { ...st.bg, [sid!]: { ...sliceOf({ ...st, ...(fresh() as State) }), id: sid, running: true, queued: me.queued, cwd: String(e.cwd), model: String(e.model) } } }))
    }
    if ((e.type === "user" && !e.note) || e.type === "done") begun()
    if (e.type === "error") settled(null) // it died before it had an id; after that this does nothing
    if (e.type === "error") died(String(e.message))
    if ((e.type === "done" || e.type === "error") && sid && sid !== state.id) set((st) => ({ unread: [...st.unread, sid!] }))
    if (!sid) return // nothing to fold it into: `died` tells whoever waits
    if (e.type !== "text_delta" && e.type !== "reasoning_delta") {
      flush()
      fold(e, true, sid)
      // The core has read the prompt, also when it words it differently.
      if (e.type === "user" && !e.note) setOf(sid)((st) => ({ queued: st.queued.filter((q) => q !== prompt) }))
      if (e.type === "session_start") settled(sid)
      return
    }
    if (pending && pending.type !== e.type) flush()
    pending = { type: e.type, text: String(pending?.text ?? "") + String(e.text) }
    frame ||= requestAnimationFrame(flush)
  }
  const id = await invoke<string>("start_session", { cwd: s.cwd, model, mode: o.mode ?? s.mode, profile: o.profile ?? s.profile, task: text, images: images.map((p) => p.url), resume: shown ? s.viewing : null, before: shown ? s.before : null, maxCost: o.maxCost ?? null, worktree: Boolean(arena) || o.worktree || s.useWorktree, arena: arena ?? null, on }).catch((e) => {
    settled(null)
    throw e
  })
  return { id, read }
}

/** Starts a session in the shown view. When it can't start, or dies before it reads the prompt,
 *  the view goes back to what it was, without the dead id, so the next try starts afresh, and what
 *  was typed goes back to its draft (`o` is a recipe's: its prompt wasn't typed). */
async function begin(text: string, model: string, o?: RunOpts, images: Picture[] = []): Promise<boolean> {
  const mine = view, { viewing: from, before, mode } = state
  let id: string | null = null
  set((s) => ({ running: true, error: null, failed: false, mode: o?.mode ?? s.mode, ...(from ? {} : { messages: [] }) }))
  const run = start(text, model, true, undefined, o, images)
  const me = starting!
  try {
    const started = await run
    id = started.id
    if (view === mine) set(() => ({ viewing: null, before: null }))
    // The session that was rewound ended in the core; it opens again from its log.
    if (from && before != null) set((s) => ({ bg: without(s.bg, from), ...(s.id === from ? { id: null, viewing: from } : {}) }))
    await started.read
    return true
  } catch (e) {
    const here = id ? state.id === id : view === mine
    const dead = id ? (here ? state : state.bg[id]) : null
    const typed: Draft[] = (dead?.queued ?? me.queued).filter((q) => !o || q !== me.queued[0])
    if (!here) note(t(typed.length ? "Your message is a draft again, because its session couldn't start: {error}" : "The session couldn't start: {error}", { error: String(e) }))
    set((s) => ({
      bg: id ? without(s.bg, id) : s.bg,
      ...(here && { error: String(e), failed: false, id: null, viewing: from, before, running: false, queued: [], mode }),
    }))
    returnDraft(from ?? "new", ...typed, ...(id ? [draftOf(id)] : []))
    if (id) drafts.delete(id)
    return false
  }
}

/** How many sessions the sidebar lists; "Show more" raises it. */
let listed = 60

/** A local model prefills the session's prompt while the user types the first message (bridge `warm`). */
function warm() {
  const s = state
  if (!s.messages.length && s.cwd && /^(ollama|llamacpp)\//.test(s.model)) invoke("warm", { cwd: s.cwd, model: s.model, profile: s.profile }).catch(() => {})
}

export const actions = {
  async init() {
    invoke("set_lang", { lang }) // desktop notifications come from the bridge
    // Folder, providers and history are local and fast; the model catalog waits on the network.
    const defaults = invoke<string>("home_dir").then((home) => (project ||= home, set((s) => ({ cwd: s.cwd || home })), actions.loadDefaults())).catch(() => {})
    actions.refreshKeys()
    actions.refreshSessions()
    const models = await invoke<Model[]>("list_models")
    await defaults
    // The default from the settings counts once, as the window opens: then the picker does.
    const model = [state.ready || state.id ? null : state.defaultModel, state.model].find((spec) => models.some((m) => m.spec === spec))
      ?? (models.find((m) => m.spec === "openrouter/recursive/flint-v1.1:free") ?? models.find((m) => m.free) ?? models[0])?.spec ?? ""
    set(() => ({ models, model, ready: true }))
    warm()
  },
  /** What settings.toml says new sessions start with, here. */
  async loadDefaults() {
    const { cwd } = state
    let page = await shell.settings(cwd)
    // The spend limit used to be kept in the window's own storage.
    const old = Number(localStorage.getItem("telar.maxCost"))
    if (old > 0 && readable(page.user) && readable(page.user)!.max_cost == null) {
      await shell.set("max_cost", old)
      page = await shell.settings(cwd)
    }
    if (readable(page.user)) localStorage.removeItem("telar.maxCost")
    // New chats start in the chosen project, which a shown session may not be from.
    const own = project === cwd ? page : await shell.settings(project)
    const defaultModel = readable(own.project)?.model ?? readable(own.user)?.model ?? null
    set((s) => ({
      defaultModel,
      allowedModes: readable(page.managed)?.modes ?? null,
      // A new default is for the chat that is open and still empty too.
      ...(defaultModel !== s.defaultModel && !s.id && !s.viewing && !s.running && s.models.some((m) => m.spec === defaultModel) ? { model: defaultModel! } : {}),
    }))
    return page
  },
  async refreshKeys() {
    const connected = await invoke<State["connected"]>("connect_status")
    set(() => ({ connected }))
  },
  /** After a key changes: providers, then the model list they unlock. */
  async keysChanged() {
    await actions.refreshKeys()
    await actions.init()
  },
  async refreshSessions() {
    const sessions = await invoke<SessionRow[]>("list_sessions", { limit: listed })
    set(() => ({ sessions }))
  },
  /** There may be older sessions than the ones listed. */
  hasMore: () => state.sessions.length >= listed,
  showMore() {
    listed += 100
    return actions.refreshSessions()
  },
  /** Forgets sessions that were deleted, open or in the background. */
  /** Moves several to the trash. One that can't go stays, and doesn't keep the others. */
  async removeSessions(ids: string[]) {
    const gone: string[] = []
    const kept: string[] = []
    for (const id of ids) {
      if (gone.includes(id)) continue // went with the conversation it belongs to
      await shell.remove(id).then((all) => gone.push(...all), (e) => kept.push(String(e)))
    }
    actions.dropSessions(gone)
    return { gone, kept }
  },
  dropSessions(ids: string[]) {
    if (ids.includes(state.id ?? state.viewing ?? "")) go() // also one still loading: its answer is stale now
    ids.forEach((id) => drafts.delete(id))
    set((s) => ({
      bg: Object.fromEntries(Object.entries(s.bg).filter(([id]) => !ids.includes(id))),
      unread: s.unread.filter((id) => !ids.includes(id)),
    }))
  },
  /** A live session's mode is its own; without one this is what new chats start with. */
  async setMode(mode: Mode) {
    if (!state.id && !waitsFor()) {
      localStorage.setItem("telar.mode", mode)
      return set(() => ({ mode }))
    }
    const id = await shownId()
    if (!id) return
    const show = (m: Mode, error?: string) => setOf(id)(() => ({ mode: m, ...(error ? { error } : {}) }))
    const prev = (state.id === id ? state : state.bg[id])?.mode ?? mode
    // Full access never shows as something milder: on before the core has it, off only after.
    // A managed policy can refuse the mode: then the switch goes back.
    if (prev !== "full") show(mode)
    await invoke("set_mode", { id, mode }).then(() => show(mode), (e) => show(prev, String(e)))
  },
  setProfile(profile: Profile) {
    localStorage.setItem("telar.profile", profile)
    set(() => ({ profile }))
  },
  search: (q: string) => invoke<SessionRow[]>("search_sessions", { q }),
  /** Saves the shown session as Markdown; resolves to the path, or null if cancelled. */
  exportSession() {
    const id = state.id ?? state.viewing
    return id ? invoke<string | null>("export_session", { id }) : Promise.resolve(null)
  },
  /** Per-hunk review: reverts edit calls; resolves to the ones that couldn't be. */
  async revertEdits(calls: string[]) {
    const id = state.id ?? state.viewing
    if (!id) return [{ id: "", error: t("No session") }]
    const failed = await invoke<{ id: string; error: string }[]>("revert_edits", { id, calls })
    fold({ type: "reverted", ids: calls.filter((c) => !failed.some((f) => f.id === c)) }, false) // the bridge logged the same event
    return failed
  },
  /** What going back to the user's message `n` (counted from 0) does to the files. */
  rewindPreview: (n: number) => invoke<RewindFiles>("rewind_preview", { id: state.id ?? state.viewing, message: n }),
  /** Puts the files back as they were at message `n`, unless they changed since the preview `seen`. */
  rewindFiles: (n: number, seen: string) => invoke<RewindOutcome>("rewind_files", { id: state.id ?? state.viewing, message: n, seen }),
  undoRewind: (id: string, before: string, seen: string) => invoke<RewindOutcome>("rewind_undo", { id, before, seen }),
  /** Shows the conversation up to the user's message `n`. The session itself stays whole: the
   *  next message goes on from here in a new one, and `open` shows all of it again. */
  rewindTo(n: number) {
    const s = state, id = s.id ?? s.viewing
    if (!id || s.running) return
    const at = s.messages.flatMap((m, i) => (m.role === "user" ? [i] : []))[n]
    const messages = s.messages.slice(0, at)
    const used = messages.flatMap((m) => [m.used, ...m.parts.map((p) => (p.type === "tool-call" ? (p.args.__used as Used | undefined) : undefined))]).findLast((u) => u)
    go({ viewing: id, before: n, messages, ...used, worktree: s.worktree, cwd: s.cwd, mode: s.mode })
  },
  /** The inspector: every logged event, and the provider body of the latest turn. */
  async inspect() {
    const id = state.id ?? state.viewing
    if (!id) return null
    const [events, request] = await Promise.all([invoke<Ev[]>("session_events", { id }), invoke<string | null>("last_request", { id })])
    return { id, events, request }
  },
  /** What fills the context, in characters, from the latest request. */
  /** The project's commands and skills (for the `/` menu) and hooks. */
  harness(cwd: string) {
    return invoke<Harness>("harness", { cwd })
  },
  contextParts() {
    const id = state.id ?? state.viewing
    return id ? invoke<{ system: number; memory: number; tools: number; history: number } | null>("context_parts", { id }) : Promise.resolve(null)
  },
  async setModel(model: string) {
    const starts = waitsFor()
    let prev = state.model
    localStorage.setItem("telar.model", model)
    set(() => ({ model }))
    warm()
    // A live session switches too, or the picker goes back when it can't.
    const id = await shownId()
    if (!id) return
    if (starts) {
      // It began with the model it was started with, and said so when it got its id.
      prev = (state.id === id ? state : state.bg[id])?.model ?? prev
      setOf(id)(() => ({ model }))
    }
    await invoke("set_model", { id, model }).catch((e) => {
      if (localStorage.getItem("telar.model") === model) localStorage.setItem("telar.model", prev)
      setOf(id)((s) => ({ error: String(e), ...(s.model === model && { model: prev }) }))
    })
  },
  async pickFolder() {
    const cwd = await invoke<string | null>("pick_folder")
    if (cwd) await actions.openProject(cwd)
  },
  /** A new session in `cwd`; the shown one goes on in the background. */
  async openProject(cwd: string) {
    localStorage.setItem("telar.cwd", cwd)
    project = cwd
    go()
    const mine = view
    await actions.loadDefaults().catch(() => {}) // a trusted project can have its own model
    if (view === mine && !state.running) actions.reset() // unless a session is starting there already
  },
  /** Sends a message; false when it couldn't be sent: then it is back in its draft. */
  async send(text: string, images: Picture[] = []): Promise<boolean> {
    const key = draftKey(state)
    const unsent = async () => {
      await null // the composer empties itself right after it calls this
      returnDraft(key, { text, images })
      return false
    }
    if (state.load) {
      // The session it continues is still loading.
      const mine = view
      await opening
      if (state.load || view !== mine) return unsent()
    }
    const s = state
    const q = { id: uid("q"), text, images }
    const wait = waitsFor()
    if (wait) {
      // For the session that is starting. If it can't, `begin` gives this back with its prompt.
      wait.queued = [...wait.queued, q]
      set(() => ({ queued: wait.queued }))
      wait.id.then((id) => id && invoke("send_message", { id, text, images: images.map((p) => p.url) }).catch((e) => {
        setOf(id)((st) => ({ error: String(e), queued: st.queued.filter((x) => x !== q) }))
        returnDraft(id, { text, images })
      }))
      return true
    }
    if (s.id) {
      // Shown above the composer until the agent reads it, at its next step.
      set((st) => ({ error: null, failed: false, queued: st.running ? [...st.queued, q] : st.queued }))
      return invoke("send_message", { id: s.id, text, images: images.map((p) => p.url) }).then(
        () => true,
        (e) => (set((st) => ({ error: String(e), queued: st.queued.filter((x) => x !== q) })), unsent()),
      )
    }
    if (!s.model) return (set(() => ({ error: t("Pick a model first: connect OpenRouter or start Ollama.") })), unsent())
    return begin(text, s.model, undefined, images)
  },
  /** Sends the latest prompt again, in the same session. */
  async again() {
    const m = state.messages.findLast((m) => m.role === "user" && !m.note)
    const text = m?.parts.map((p) => (p.type === "text" ? p.text : "")).join("") ?? ""
    const images = await actions.pictures(m?.images)
    return text || images.length ? actions.send(text, images) : false
  },
  /** An image of the shown session, as a `data:` URL. */
  image(file: string): Promise<string> {
    return invoke<string>("session_image", { id: state.id ?? state.viewing, file })
  },
  /** Sent images as the composer has them, to send or edit them again. One that is gone is left out. */
  async pictures(files: string[] = []): Promise<Picture[]> {
    const urls = await Promise.all(files.map((f) => actions.image(f).catch(() => null)))
    return urls.flatMap((url, i) => (url ? [{ id: uid("i"), name: t("Image {n}", { n: i + 1 }), url }] : []))
  },
  /** The project's files, for the composer's @ menu. */
  files: () => invoke<string[]>("project_files", { cwd: state.worktree?.cwd ?? state.cwd }),
  /** Arena: one task on 2 to 4 models at once, each in its own worktree, in the background. */
  async arena(text: string, models: string[]) {
    const id = `arena-${Date.now().toString(36)}`
    const failed = (await Promise.allSettled(models.map((m) => start(text, m, false, id)))).filter((r) => r.status === "rejected")
    if (failed.length) throw new Error(String((failed[0] as PromiseRejectedResult).reason))
    return id
  },
  /** Starts a new session from a recipe, with the recipe's model and settings. Resolves once it
   *  is starting: from there on the view shows how it goes. */
  async runRecipe(name: string, params: string[]) {
    const r = await invoke<{ prompt: string; model: string | null; mode: Mode | null; profile: Profile | null; max_cost: number | null; worktree: boolean }>("recipe_prompt", { cwd: state.cwd, name, params })
    const model = r.model ?? state.model
    if (!model) throw new Error(t("Pick a model first: connect OpenRouter or start Ollama."))
    actions.reset()
    void begin(r.prompt, model, { mode: r.mode, profile: r.profile, maxCost: r.max_cost, worktree: r.worktree })
  },
  memoryPage: () => invoke<MemoryPage>("memory_page", { cwd: state.cwd }),
  forgetMemory: (scope: "project" | "user", entry: string) => invoke("memory_remove", { cwd: state.cwd, scope, entry }),
  /** Adds the proposal as it was shown, over the skill that was shown with it. */
  acceptSkill: (p: MemoryPage["proposals"][number], user: boolean) => invoke<string>("curator_accept", { name: p.name, user, text: p.text, old: p.replaces[user ? "user" : "project"]?.text ?? null }),
  rejectSkill: (name: string) => invoke("curator_reject", { name }),
  checkSkills: (cwd: string) => invoke<SkillReport>("curator_check", { cwd }),
  archiveSkill: (cwd: string, name: string) => invoke("curator_archive", { cwd, name }),
  restoreSkill: (cwd: string, name: string) => invoke("curator_restore", { cwd, name }),
  evolvePage: () => invoke<EvolvePage>("evolve_state"),
  evolveChanges: (id: string) => invoke<[string, string, string][]>("evolve_changes", { id }),
  evolveStart: (start: EvolveStart) => invoke("evolve_start", { start }),
  evolveStop: (id: string) => invoke("evolve_stop", { id }),
  evolveApply: (id: string) => invoke("evolve_apply", { id }),
  evolveUndo: () => invoke("evolve_undo"),
  evolveTask: (session: string, check: string) => invoke<string>("evolve_task", { session, check }),
  evolveTaskRemove: (name: string) => invoke("evolve_task_remove", { name }),
  /** Asks for a folder; null when none was picked. */
  folder: () => invoke<string | null>("pick_folder"),
  removeSchedule: (name: string) => invoke("schedule_remove", { name }),
  runSchedule: (name: string) => invoke("schedule_run", { name }),
  setUseWorktree(on: boolean) {
    localStorage.setItem("telar.worktree", on ? "1" : "")
    set(() => ({ useWorktree: on }))
  },
  /** Shows a live background session. */
  show(id: string) {
    const sl = state.bg[id]
    if (!sl) return
    view++
    stash()
    set((s) => ({ ...fresh(), ...sl, bg: without(s.bg, id), unread: s.unread.filter((x) => x !== id) }))
  },
  /** Applies or trashes a worktree session's changes; its live session ends with it. */
  async closeWorktree(id: string, apply: boolean) {
    const stat = await invoke<WorktreeStat | null>("worktree_close", { id, apply })
    if (state.id === id) go()
    set((s) => ({ bg: without(s.bg, id) }))
    return stat
  },
  worktrees: () => invoke<{ worktree: Worktree; stat: WorktreeStat | null }[]>("list_worktrees"),
  worktreeStat: (id: string) => invoke<WorktreeStat>("worktree_stat", { id }),
  /** Answers the shown approval, or only `p` when the answer took a while and another may show now. */
  decide(kind: "allow" | "always" | "deny", p = state.permission) {
    if (!p || p !== state.permission || !state.id) return
    set(() => ({ permission: null }))
    invoke("reply", { id: state.id, seq: p.seq, kind })
  },
  answer(text: string | null) {
    const q = state.question
    if (!q || q.seq == null || !state.id) return
    set(() => ({ question: null }))
    invoke("reply", { id: state.id, seq: q.seq, kind: "answer", text })
  },
  /** Answers the submitted plan: carry it out in `mode`, as `edited` if the user changed it, or what to change. */
  reviewPlan(a: { mode: Mode; edited?: string } | { comment: string }) {
    const r = state.review
    if (!r || !state.id) return
    set(() => ({ review: null }))
    invoke("reply", { id: state.id, seq: r.seq, ...("mode" in a ? { kind: "approve", mode: a.mode, text: a.edited ?? null } : { kind: "revise", text: a.comment }) })
  },
  stop() {
    const wait = waitsFor()
    if (!wait) return void (state.id && invoke("stop_session", { id: state.id }))
    // Not started yet: once is enough, as soon as there is something to stop.
    if (!wait.stopped) wait.id.then((id) => id && invoke("stop_session", { id }))
    wait.stopped = true
  },
  stopSession: (id: string) => invoke("stop_session", { id }),
  reset() {
    go({ model: state.models.some((m) => m.spec === state.defaultModel) ? state.defaultModel! : state.model })
    warm()
  },
  async open(id: string) {
    if (state.id === id) return
    if (state.bg[id]) return actions.show(id)
    go({ viewing: id, load: "loading" })
    const mine = view
    opening = invoke<Ev[]>("session_events", { id }).then((evs) => {
      if (view !== mine) return // another session was picked meanwhile
      for (const e of evs) fold(e, false)
      set((s) => ({ running: false, load: null, permission: null, question: null, review: null, messages: ended(s.messages) }))
    }).catch((e) => {
      if (view === mine) set(() => ({ load: { error: String(e) } }))
    })
    return opening
  },
  async connectOpenRouter() {
    const info = await invoke<string>("connect_openrouter")
    await actions.keysChanged()
    return info
  },
  /** For Anthropic, Tavily, or a provider of the user's own that takes a key. */
  async saveKey(provider: string, key: string) {
    await invoke("save_key", { provider, key })
    await actions.keysChanged()
  },
  /** Resolves to the connected account name, or the accounts to choose from. */
  async connectCloudflare(token: string, account: string | null, gateway: string) {
    const r = await invoke<{ connected?: string; accounts?: [string, string][] }>("connect_cloudflare", { token, account, gateway })
    if (r.connected) await actions.keysChanged()
    return r
  },
  async forget(provider: Provider) {
    await invoke("forget_provider", { provider })
    await actions.keysChanged()
  },
}

// Convert to assistant-ui's message shape. Status lives on the message; ui details ride in args.
export const toThreadMessage = (m: Msg): ThreadMessageLike => ({
  id: m.id,
  role: m.role,
  content: m.parts.map((p) =>
    p.type === "text"
      ? p
      : { type: "tool-call" as const, toolCallId: p.toolCallId, toolName: p.toolName, args: p.args as never, result: p.result },
  ),
  status: m.role === "assistant" ? (m.done ? { type: "complete", reason: "stop" } : { type: "running" }) : undefined,
})
