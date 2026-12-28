import * as React from "react"
import { animate, createScope, stagger, type Scope } from "animejs"
import { AssistantRuntimeProvider, ThreadPrimitive, useAuiState, useExternalStoreRuntime, useThreadViewport } from "@assistant-ui/react"
import {
  ArrowCounterClockwise,
  ArrowDown,
  ArrowsInLineVertical,
  Robot,
  Swap,
  ArrowsSplit,
  ClockCounterClockwise,
  BookOpen,
  Bug,
  FolderOpen,
  ListChecks,
  WarningCircle,
  ShieldCheck,
  Eye,
  PencilSimple,
  Lightning,
  Prohibit,
  CaretDown,
  CaretRight,
  Check,
  Command,
  FileText,
  GitBranch,
  GitDiff,
  Image as ImageIcon,
  Info,
  Terminal,
  X,
} from "@phosphor-icons/react"

import { actions, draftKey, draftOf, drafts, editDraft, getState, onNote, returnDraft, toThreadMessage, useSession, type Draft, type SubRun, type Mode, type Profile, type Msg, type State, type ToolPart } from "@/lib/session"
import { Settings, type SettingsTab } from "@/components/settings"
import { Board } from "@/components/board"
import { Installed } from "@/components/installed"
import { Improve } from "@/components/improve"
import { Memory } from "@/components/memory"
import { Usage } from "@/components/usage"
import { Changes } from "@/components/changes"
import { DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu"
import { ModelPicker, type PickerModel } from "@/components/ui/model-picker"
import { AppSidebar, type SessionRow } from "@/components/app-sidebar"
import { Palette } from "@/components/palette"
import { Shortcuts } from "@/components/shortcuts"
import { Confirm, type Question as Ask } from "@/components/confirm"
import { FileList, Rewind, type Rewound, type Target } from "@/components/rewind"
import { Timeline } from "@/components/timeline"
import type { Step } from "@/lib/timeline"
import { shell } from "@/lib/shell"
import { KEYS, pressed } from "@/lib/shortcuts"
import { THEMES, applyTheme, beamColour, isDark, themeById } from "@/lib/themes"
import { listen } from "@tauri-apps/api/event"
import { invoke } from "@tauri-apps/api/core"
import { BorderBeam } from "border-beam"
import { ThinkingOrb, type OrbState } from "thinking-orbs"
import { SidebarInset, SidebarProvider, SidebarTrigger } from "@/components/ui/sidebar"
import { UserMessage } from "@/components/ui/user-message"
import { Pictures, SentPictures } from "@/components/pictures"
import { FORMATS, pasted, pickable, toPicture, type Picture } from "@/lib/pictures"
import { StreamingMessage } from "@/components/ui/streaming-message"
import { Markdown, MarkdownLine } from "@/components/markdown"
import { ToolCallBlock, type ToolCall } from "@/components/ui/tool-call-block"
import { SubagentSplit, type SubagentLane, type MergePoint, type MergeStatus } from "@/components/ui/subagent-split"
import { FileChanges, type FileChange, type FileChangesLabels } from "@/components/ui/file-changes"
import { AgentComposer } from "@/components/ui/agent-composer"
import { PlanEditor } from "@/components/ui/plan-editor"
import { Popover } from "@/components/ui/popover-panel"
import { ContextWindowMeter } from "@/components/ui/context-window-meter"
import { Collapsible } from "@/components/ui/disclosure"
import { Sheet } from "@/components/ui/modal-sheet"
import { Button, IconButton } from "@/components/ui/action-button"
import { Kbd, KeyCombo } from "@/components/ui/key-hint"
import { PlanCard } from "@/components/plan-card"
import { Guard } from "@/components/guard"
import { focusComposer, useApprovalKeys, useFocusBack } from "@/hooks/use-approval-keys"
import { t, ui } from "@/lib/i18n"

const SUGGESTIONS = [
  { icon: Bug, text: t("Find and fix the failing tests") },
  { icon: BookOpen, text: t("Explain how this project is laid out") },
  { icon: ListChecks, text: t("Plan the next feature with me") },
  { icon: GitDiff, text: t("Review my uncommitted changes") },
]

const base = (p: string) => p.split("/").filter(Boolean).pop() ?? p

const greet = () => {
  const h = new Date().getHours()
  return t(h < 12 ? "Good morning" : h < 18 ? "Good afternoon" : "Good evening")
}

/* Thinking Orbs (libraries.dev): one orb per kind of activity, inked in the theme's brand colour. */
const Ink = React.createContext("#5a8bff")
function Orb({ state, size = 20, tone }: { state: OrbState; size?: 20 | 32 | 64; tone?: string }) {
  const ink = React.useContext(Ink)
  // It names itself "Thinking…" whatever it is given, so what is around it is hidden.
  return <span aria-hidden="true" className="flex shrink-0"><ThinkingOrb state={state} size={size} color={tone ?? ink} /></span>
}
const ORB_FOR: Record<string, OrbState> = { read: "searching", task: "working", bash: "solving", edit: "composing" }

const reduceMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches
const k = (n: number) => (n >= 1000 ? `${(n / 1000).toFixed(1)}k` : `${n}`)

export default function App() {
  const s = useSession()
  const [palette, setPalette] = React.useState(false)
  /** Covers the thread, which stays as it is underneath. */
  const [page, setPage] = React.useState<"board" | "installed" | "memory" | "improve" | "settings" | null>(null)
  const [settingsTab, setSettingsTab] = React.useState<SettingsTab>("general")
  const settings = (tab: SettingsTab = settingsTab) => (setSettingsTab(tab), setPage("settings"))
  const [inspector, setInspector] = React.useState(false)
  const [usage, setUsage] = React.useState(false)
  const [changes, setChanges] = React.useState(false)
  const [shortcuts, setShortcuts] = React.useState(false)
  /** The first message of the session the timeline was opened for: it isn't for the next one. A
   *  session's own id changes when it goes on. */
  const [timeline, setTimeline] = React.useState<string | null>(null)
  const [ask, setAsk] = React.useState<Ask | null>(null)
  const [rewind, setRewind] = React.useState<Target | null>(null)
  const [toast, setToast] = React.useState<{ text: string; undo?: () => void } | null>(null)
  const toastTimer = React.useRef(0)
  const pickerRef = React.useRef<HTMLSpanElement>(null)
  const [theme, setTheme] = React.useState(() => localStorage.getItem("telar.theme") ?? "night")
  const root = React.useRef<HTMLDivElement>(null)
  const scope = React.useRef<Scope | null>(null)

  React.useEffect(() => void actions.init(), [])

  const flash = React.useCallback((text: string, undo?: () => void) => {
    clearTimeout(toastTimer.current)
    setToast({ text, undo })
    toastTimer.current = window.setTimeout(() => setToast(null), undo ? 10_000 : 3500)
  }, [])
  React.useEffect(() => onNote((text) => flash(text)), [flash])
  const undoToast = () => (setToast(null), toast?.undo?.())
  // Clicked rather than opened by its prop, so the picker puts the focus in its search field.
  const openModels = () =>
    s.models.length ? (setPage(null), setTimeout(() => pickerRef.current?.querySelector<HTMLElement>("[aria-haspopup=listbox]")?.click(), 50)) : settings("providers")
  // Full access runs every command without asking, so it takes a second answer.
  const setMode = (mode: Mode) =>
    mode !== "full" || s.mode === "full"
      ? actions.setMode(mode)
      : setAsk({
          title: t("Give the agent full access?"),
          body: s.id || s.running
            ? t("Every edit and command runs without asking you, in this session, until you pick another mode. Only deny rules and rules that always ask still hold.")
            : t("Every edit and command runs without asking you, in this session and in new ones, until you pick another mode. Only deny rules and rules that always ask still hold."),
          yes: t("Give full access"),
          no: t("Keep asking"),
          onYes: () => actions.setMode("full"),
        })
  const runtime = useExternalStoreRuntime<Msg>({
    messages: s.messages,
    isRunning: s.running,
    convertMessage: toThreadMessage,
    onNew: async (m) => {
      const part = m.content.find((p) => p.type === "text")
      if (part && "text" in part) actions.send(part.text)
    },
    onCancel: async () => actions.stop(),
  })

  React.useEffect(() => {
    scope.current = createScope({ root }).add(() => {
      if (reduceMotion()) return
      animate("[data-intro]", { opacity: [0, 1], y: [10, 0], delay: stagger(90), duration: 600, ease: "out(4)" })
    })
    return () => scope.current?.revert()
  }, [])

  // The window asks before it closes on working agents (src-tauri/src/sessions.rs).
  const onClose = React.useEffectEvent((busy: number) => {
    invoke("close_seen")
    for (const close of [setPalette, setInspector, setUsage, setChanges, setShortcuts]) close(false)
    setRewind(null)
    setAsk({
      title: t(busy === 1 ? "An agent is still working" : "{n} agents are still working", { n: busy }),
      body: t("Closing the window stops the work where it is. What was done so far stays, and you can continue from there later."),
      yes: t("Stop and quit"),
      no: t("Keep working"),
      onYes: () => void shell.quit(),
    })
  })
  React.useEffect(() => {
    const off = listen<number>("close_requested", (e) => onClose(e.payload))
    return () => void off.then((f) => f(), () => {})
  }, [])

  // Portals (menus, dialogs) live under <html>, so the theme goes there too.
  React.useEffect(() => {
    applyTheme(theme)
    localStorage.setItem("telar.theme", theme)
  }, [theme])

  const empty = s.messages.length === 0 && !s.load && !s.running

  /* New chat <-> thread. The composer is measured before the layout flips and slides from its old
     spot to its new one (FLIP), so only transform animates. The greeting leaves first; the thread fades in. */
  const auraRef = React.useRef<HTMLDivElement>(null)
  const fromTop = React.useRef<number | null>(null)
  const measure = () => void (fromTop.current = auraRef.current?.getBoundingClientRect().top ?? null)

  React.useEffect(focusComposer, [])
  /** Puts a sent message in the draft of the session it is from. */
  const edit = React.useCallback((text: string, files?: string[]) => {
    const key = draftKey(getState())
    void actions.pictures(files).then((images) => (returnDraft(key, { text, images }), focusComposer()))
  }, [])
  const askRewind = React.useCallback((m: Msg) => {
    const { id, viewing, messages } = getState(), session = id ?? viewing
    const n = messages.filter((x) => x.role === "user").findIndex((x) => x.id === m.id)
    if (session && n >= 0) setRewind({ session, n, text: textOf(m), images: m.images })
  }, [])
  const rewound = ({ conversation, files }: Rewound) => {
    if (!rewind) return
    const { session, n, text } = rewind
    const images = conversation ? actions.pictures(rewind.images) : Promise.resolve([])
    if (conversation) {
      actions.rewindTo(n)
      void images.then((ps) => (returnDraft(session, { text, images: ps }), focusComposer()))
    }
    /** Files first: when they can't go back, the conversation stays where it is too. */
    const undo = async (seen = files?.after ?? "") => {
      if (files) {
        const r = await actions.undoRewind(session, files.before, seen)
        if ("changed" in r)
          return setAsk({
            title: t("Files changed since the rewind"),
            body: <span className="flex flex-col gap-2.5">{t("Undoing it overwrites these files as they are now:")}<FileList files={r.changed.files} /></span>,
            yes: t("Undo anyway"),
            no: t("Keep the files"),
            onYes: () => void undo(r.changed.seen).catch((e) => flash(String(e))),
          })
      }
      if (!conversation) return
      const given = await images
      editDraft(session, (d) => ({
        text: d.text === text ? "" : d.text.startsWith(`${text}\n\n`) ? d.text.slice(text.length + 2) : d.text,
        images: d.images.filter((p) => !given.includes(p)),
      }))
      await actions.open(session)
    }
    flash(t(conversation ? files ? "Files and conversation rewound" : "Conversation rewound" : "Files rewound"), () => void undo().catch((e) => flash(String(e))))
  }
  const addPictures = React.useCallback(async (files: File[]) => {
    const key = draftKey(getState())
    const { ok, error } = pickable(files, draftOf(key).images.length)
    if (error) flash(error)
    const added = await Promise.all(ok.map((f) => toPicture(f).catch(() => null)))
    editDraft(key, (d) => ({ ...d, images: [...d.images, ...added.filter((p) => p !== null)] }))
  }, [flash])
  // Files can land anywhere in the window. Left alone, the webview would open them in its place.
  const [dragging, setDragging] = React.useState(false)
  const onDrag = React.useEffectEvent((e: DragEvent) => {
    if (!e.dataTransfer?.types.includes("Files")) return
    e.preventDefault()
    if (e.type === "dragleave" && e.relatedTarget) return // still over the window
    setDragging(e.type === "dragover")
    if (e.type === "drop") void addPictures(Array.from(e.dataTransfer.files))
  })
  React.useEffect(() => {
    const on = (e: DragEvent) => onDrag(e)
    for (const type of ["dragover", "dragleave", "drop"] as const) window.addEventListener(type, on)
    return () => {
      for (const type of ["dragover", "dragleave", "drop"] as const) window.removeEventListener(type, on)
    }
  }, [])
  const submit = React.useCallback((text: string, images: Picture[] = []) => {
    // A message that couldn't be sent is in the composer again, and the greeting comes back too.
    const send = async () => {
      if (await actions.send(text, images)) return
      focusComposer()
      if (root.current) animate(root.current.querySelectorAll("[data-hero]"), { opacity: 1, y: 0, duration: reduceMotion() ? 0 : 300, ease: "out(3)" })
    }
    const now = getState()
    if (now.messages.length || now.load || now.running || reduceMotion() || !root.current) return void send()
    animate(root.current.querySelectorAll("[data-hero]"), {
      opacity: 0,
      y: -12,
      duration: 200,
      delay: stagger(20),
      ease: "out(2)",
      onComplete: () => (measure(), void send()),
    })
  }, [])

  React.useLayoutEffect(() => {
    const el = auraRef.current, from = fromTop.current
    fromTop.current = null
    if (!el || from == null || reduceMotion()) return
    const dy = from - el.getBoundingClientRect().top
    animate(el, { y: [dy, 0], duration: 720, ease: "out(4)" })
    const thread = root.current?.querySelector("[data-thread]")
    if (thread) animate(thread, { opacity: [0, 1], y: [16, 0], duration: 500, delay: 260, ease: "out(3)" })
  }, [empty])
  React.useEffect(() => {
    if (!empty || reduceMotion() || !root.current) return
    const a = animate(root.current.querySelectorAll("[data-hero]"), { opacity: [0, 1], y: [14, 0], delay: stagger(80), duration: 650, ease: "out(4)" })
    return () => void a.revert()
  }, [empty])

  const pending = s.permission ?? s.question ?? s.review
  const aura = pending ? "waiting" : s.running ? "working" : "idle"
  const th = themeById(theme)
  const beam = beamColour(th.brand ?? "#5a8bff")
  const rowState = pending ? "waiting" : s.running ? "running" : "idle"
  const asked = s.messages.find((m) => m.role === "user")
  const firstAsk = asked?.parts.map((p) => (p.type === "text" ? p.text : "")).join("")
  // After the frame: a dialog that closes with this gives the focus back first.
  const newSession = () => (setPage(null), measure(), actions.reset(), void requestAnimationFrame(focusComposer))
  const openSession = (id: string) => (setPage(null), void (id !== s.id && actions.open(id)))
  const closePage = () => (setPage(null), void requestAnimationFrame(focusComposer))
  /** After what is already written there, which must not be lost. */
  const draft = (text: string) => (editDraft(draftKey(getState()), (d) => ({ ...d, text: d.text.trim() ? `${d.text.trimEnd()}\n\n${text}` : text })), closePage())
  const listed = s.sessions.find((r) => r.id === (s.id ?? s.viewing))
  const title = listed?.title || firstAsk || t("New session")
  const project = base(s.cwd)
  const under = { behind: { title, waiting: pending != null }, onClose: closePage }
  const [commands, setCommands] = React.useState<{ name: string; description: string }[]>([])
  React.useEffect(() => {
    if (s.cwd) actions.harness(s.cwd).then(
      // The menu shows the description beside the name on one line, so keep it short.
      (h) => setCommands([
        { name: "compact", description: t("Summarize to free up context") },
        ...h.commands.filter((c) => c.name !== "compact").map((c) => ({ name: c.name, description: c.description.length > 48 ? `${c.description.slice(0, 47).trimEnd()}…` : c.description })),
      ]),
      () => setCommands([]),
    )
  }, [s.cwd])
  const activeId = draftKey(s), first = s.messages[0]?.id ?? ""
  const closeTimeline = React.useCallback(() => (setTimeline(null), focusComposer()), [])
  const openTimeline = () => {
    setPage(null)
    setTimeline(first)
    // After the frame, as above: the palette gives the focus back first.
    requestAnimationFrame(() => document.querySelector<HTMLElement>("[data-timeline] input")?.focus())
  }
  // Background sessions keep their live state in the list.
  const bgState = (id: string): SessionRow["state"] => {
    const b = s.bg[id]
    return b ? (b.permission || b.question || b.review ? "waiting" : b.running ? "running" : "idle") : undefined
  }
  const rows: SessionRow[] = s.sessions.map((r) => ({ id: r.id, title: r.title, project: r.cwd === s.cwd ? undefined : base(r.cwd), pinned: r.pinned, updated: r.updated, unread: s.unread.includes(r.id), state: r.id === s.id ? rowState : bgState(r.id) }))
  const busy = [s.id && (s.running || pending) ? s.id : null, ...Object.values(s.bg).filter((b) => b.running || b.permission || b.question || b.review)].filter(Boolean).length
  const sessions: SessionRow[] = s.id && !rows.some((r) => r.id === s.id) ? [{ id: s.id, title, state: rowState }, ...rows] : rows
  const picker: PickerModel[] = s.models.map((m) => ({ id: m.spec, name: m.name, provider: m.detail, speed: 0, price: { input: m.price[0], output: m.price[1] }, context: m.context ?? 0, capabilities: ["tools"] }))

  const again = React.useCallback(() => void actions.again(), [])
  // Palette pages are shown translated, so they are matched translated too.
  const pick = (page: string) => {
    if (page === t("New session")) return newSession()
    if (page === t("Settings")) return settings()
    if (page === t("Inspect this session")) return setInspector(true)
    if (page === t("Skills & hooks")) return setPage("installed")
    if (page === t("Board")) return setPage("board")
    if (page === t("Memory")) return setPage("memory")
    if (page === t("Improve")) return setPage("improve")
    if (page === t("Changes")) return (setPage(null), setChanges(true))
    if (page === t("Timeline")) return openTimeline()
    if (page === t("Usage")) return setUsage(true)
    if (page === t("Stop the agent")) return actions.stop()
    if (page === t("Compact context")) return void actions.send("/compact")
    if (page === t("Switch model")) return openModels()
    if (page === t("Keyboard shortcuts")) return setShortcuts(true)
    const theme = THEMES.find((x) => page === themePage(x.name))
    if (theme) return setTheme(theme.id)
    if (page === t("Choose project folder")) return void actions.pickFolder()
    if (page === t("Export this session"))
      return void actions.exportSession().then((p) => p && flash(t("Saved {path}", { path: p })), (e) => flash(String(e)))
    const mode = (Object.keys(MODES) as Mode[]).find((m) => page === modePage(m))
    if (mode && s.allowedModes && !s.allowedModes.includes(mode)) return flash(t("Not allowed by the managed policy"))
    if (mode) setMode(mode)
    const profile = (Object.keys(PROFILES) as Profile[]).find((p) => page === profilePage(p))
    if (profile) actions.setProfile(profile)
  }

  /** "Always", kept: saved to settings.toml for this project or for all, then answered. */
  const saveRule = (rule: string, here: boolean) =>
    shell.add("permissions.allow", rule, here ? s.cwd : undefined).then(
      () => (actions.decide("always", s.permission), flash(t(here ? "Always allowed in {project}: {rule}" : "Always allowed everywhere: {rule}", { project, rule }))),
      (e) => flash(String(e)),
    )

  const covered = palette || inspector || usage || changes || shortcuts || ask != null || rewind != null
  const onKey = React.useEffectEvent((e: KeyboardEvent) => {
    const hit = (Object.keys(KEYS) as (keyof typeof KEYS)[]).find((k) => pressed(e, KEYS[k]))
    // Under a dialog only the palette's own key works, to close it.
    if (!hit || hit === "sidebar" || (covered && !(hit === "palette" && palette))) return
    if (hit === "undo" && (!toast?.undo || (e.target as HTMLElement).closest?.("input, textarea"))) return
    e.preventDefault()
    if (hit === "undo") undoToast()
    if (hit === "palette") setPalette(!palette)
    if (hit === "settings") settings()
    if (hit === "changes") {
      setPage(null) // it opens from the header, which a page covers
      setChanges(true)
    }
    if (hit === "timeline" && !empty) (timeline === first && !page ? closeTimeline : openTimeline)()
    if (hit === "shortcuts") setShortcuts(true)
    if (hit === "new") newSession()
    if (hit === "stop") actions.stop()
    if (hit === "next" || hit === "previous") {
      const order = [...sessions.filter((r) => r.pinned), ...sessions.filter((r) => !r.pinned)]
      const at = order.findIndex((r) => r.id === activeId)
      const to = order[hit === "next" ? at + 1 : at - 1]
      if (to) openSession(to.id)
    }
  })
  React.useEffect(() => {
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])

  const composer = (
    // Border Beam (libraries.dev): a beam rides the border while the agent works, and rests while it
    // waits on you. Colours follow the theme.
    <div ref={auraRef} data-composer data-state={aura} style={{ "--beam-hue-base": `${beam.hueBase}deg` } as React.CSSProperties}>
     <BorderBeam
      active={aura === "working"}
      size="md"
      colorVariant={beam.family}
      theme={isDark(th) ? "dark" : "light"}
      staticColors={beam.family === "mono"}
      hueRange={18}
      borderRadius={22}
      // Beam's light preset is very faint on pale pages; push colour so it still reads.
      saturation={isDark(th) ? undefined : 2.2}
      brightness={isDark(th) ? undefined : 0.85}
      glowSize={isDark(th) ? undefined : 1.3}
      duration={2.4}
     >
      <Composer
        at={activeId}
        drafted={s.drafted}
        commands={commands}
        running={s.running}
        waiting={pending != null}
        queue={s.queued}
        onSend={submit}
        onFiles={addPictures}
        dragging={dragging}
        placeholder={t(empty ? "Describe a task" : pending ? "Add a message: the agent reads it after your answer" : s.running ? "Steer the agent: it reads this at the next step" : "Ask a follow-up")}
      />
     </BorderBeam>
    </div>
  )

  return (
    <AssistantRuntimeProvider runtime={runtime}>
     <Ink.Provider value={th.brand ?? "#5a8bff"}>
      <SidebarProvider className="h-svh overflow-clip bg-sidebar text-foreground">
        <AppSidebar
          sessions={sessions}
          activeId={page ? "" : activeId}
          page={page}
          onNew={newSession}
          onSelect={openSession}
          connected={s.connected}
          localModels={s.models.filter((m) => m.spec.startsWith("ollama/")).length}
          onSettings={settings}
          onPage={setPage}
          onModels={openModels}
          onShortcuts={() => setShortcuts(true)}
          cwd={s.cwd}
          hasMore={actions.hasMore()}
          flash={flash}
          live={busy}
          onSearch={() => setPalette(true)}
          theme={theme}
          onTheme={setTheme}
        />
        <SidebarInset ref={root} className="flex h-svh min-w-0 flex-col overflow-clip bg-background md:my-2 md:me-2 md:h-[calc(100svh-1rem)] md:rounded-2xl">
        {/* The chips drop their words as the header narrows, so the title keeps its room. */}
        {/* Above the thread: the entrance leaves a transform on both, so the menus in here can't rise over it by themselves. */}
        <header data-intro inert={page != null} className="@container/header relative z-10 shrink-0">
         <div className="flex h-14 items-center gap-2 px-4">
          <SidebarTrigger aria-label={t("Fold or open the sidebar")} className="-ms-1.5 text-muted-foreground md:hidden" />
          <div className="flex min-w-0 flex-1 items-center gap-2 text-sm">
            <button type="button" onClick={actions.pickFolder} title={s.cwd} className="flex max-w-[40%] shrink-0 items-center gap-1.5 rounded-md text-muted-foreground transition-colors hover:text-foreground">
              <FolderOpen className="size-4 shrink-0" />
              <span className={project ? "truncate @max-lg/header:sr-only" : "truncate"}>{project || t("Choose folder")}</span>
            </button>
            <span className="text-muted-foreground/50">/</span>
            <span title={title} className="min-w-0 flex-[0_1_auto] truncate">{title}</span>
            {s.worktree && (
              <span title={`${s.worktree.branch} · ${s.worktree.path}`} className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground">
                <GitBranch className="size-3.5" />
                <span className="hidden @5xl/header:inline">{s.worktree.branch}</span>
              </span>
            )}
          </div>
          <div className="ms-auto flex shrink-0 items-center gap-1.5">
            {s.plan.length > 0 && <PlanChip s={s} />}
            <Changes key={s.worktree?.cwd ?? s.cwd} s={s} open={changes} onOpenChange={setChanges} flash={flash} />
            <ModeChip onMode={setMode} allowed={s.allowedModes} mode={s.mode} profile={s.profile} worktree={s.useWorktree} />
            {picker.length > 0 && (
              <span ref={pickerRef} className="contents">
                <ModelPicker models={picker} value={s.model} onValueChange={actions.setModel} side="bottom" className="w-auto min-w-0 @max-4xl/header:max-w-32 @max-xl/header:max-w-12" labels={ui.picker} />
              </span>
            )}
            <ContextChip s={s} />
            <IconButton icon={Command} label={t("Commands")} tooltip={<>{t("Commands")} <KeyCombo keys={KEYS.palette} labels={ui.keys} /></>} tooltipAlign="end" tooltipSide="bottom" variant="quiet" onClick={() => setPalette(true)} />
          </div>
         </div>
        </header>

        {/* One tree for both states: the dock (and the composer in it) never remounts, so it can glide. */}
        <ThreadPrimitive.Root inert={page != null} className={empty ? "flex min-h-0 flex-1 flex-col justify-center pb-[12vh]" : "flex min-h-0 flex-1 flex-col"}>
          {empty ? (
            <div className="mx-auto w-full max-w-[44rem] px-4 pb-7">
              <h1 className="flex flex-col gap-1 text-[2.5rem] font-medium leading-[1.15] tracking-tight">
                <span data-hero className="flex items-center gap-3">
                  <Orb state="breathing" size={32} />
                  <span className="greeting">{greet()}</span>
                </span>
                <span data-hero className="text-muted-foreground/60">{t("What should we weave in {project}?", { project: project || t("your project") })}</span>
              </h1>
              {s.ready && s.models.length === 0 && <Onboarding s={s} onSettings={() => settings("providers")} />}
            </div>
          ) : (
            <Thread at={activeId} messages={s.messages} running={s.running} retry={s.retry} review={s.review} load={s.load} onEdit={edit} onRewind={s.running ? undefined : askRewind} onAgain={again} onReload={() => s.viewing && actions.open(s.viewing)} />
          )}

          <div data-intro className={empty ? "mx-auto flex w-full max-w-[44rem] flex-col gap-3 px-4" : "mx-auto flex w-full max-w-[44rem] flex-col gap-3 px-4 pb-5"}>
            {/* The thread's one live region: what waits for you, and when a reply is done. */}
            <p role="status" className="sr-only">
              {s.permission
                ? `${t("Approval needed")}: ${plainName(s.permission.tool)} ${s.permission.arg.slice(0, 200)}`
                : s.question
                  ? `${t("The agent has a question")}: ${s.question.question}`
                  : s.review
                    ? t("Plan to approve")
                    : s.load === "loading"
                      ? t("Opening the session…")
                      : s.retry
                      ? t("No complete reply yet. Trying again…")
                      : s.id && !s.running && !s.error && (s.messages.at(-1)?.stopped ? t("Stopped") : t("Response complete"))}
            </p>
            {timeline === first && !empty && <Guard inline><Timeline describe={stepText} onRewind={s.running ? undefined : askRewind} onClose={closeTimeline} /></Guard>}
            {s.error && (
              <p role="alert" className="flex items-start gap-2 rounded-xl bg-surface-raised px-3.5 py-2.5 text-sm">
                <WarningCircle className="mt-0.5 size-4 shrink-0 text-negative" />
                <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{s.error}</span>
                {s.failed && asked && <Button variant="secondary" size="sm" className="-my-1 h-7 px-3 text-xs" onClick={again}>{t("Try again")}</Button>}
              </p>
            )}
            {s.permission && (
              <ApprovalBar key={s.permission.seq} ask={s.permission} cwd={project} onDecide={actions.decide} onSave={saveRule} tone={th.warning ?? (isDark(th) ? "#f5b75b" : "#b8651a")} />
            )}
            {s.question && <QuestionCard key={s.question.question} q={s.question} tone={th.warning ?? "#f5b75b"} />}
            {composer}
            {empty && (
              <div className="flex flex-wrap gap-2 pt-4">
                {SUGGESTIONS.map(({ icon: Icon, text }) => (
                  <button
                    key={text}
                    data-hero
                    type="button"
                    onClick={() => (editDraft(activeId, (d) => ({ ...d, text })), focusComposer())}
                    className="flex items-center gap-2 rounded-full bg-surface px-3.5 py-2 text-[0.8125rem] text-muted-foreground transition-colors hover:bg-surface-raised hover:text-foreground"
                  >
                    <Icon className="size-4 text-brand" />
                    {text}
                  </button>
                ))}
              </div>
            )}
          </div>
        </ThreadPrimitive.Root>

        {page === "board" && <Board {...under} onNew={newSession} flash={flash} />}
        {page === "installed" && <Installed {...under} cwd={s.cwd} live={s.id ? s.mcp : null} onDraft={draft} />}
        {page === "memory" && <Memory {...under} onDraft={draft} flash={flash} />}
        {page === "improve" && <Improve {...under} flash={flash} />}
        {page === "settings" && <Settings {...under} s={s} tab={settingsTab} onTab={setSettingsTab} theme={theme} onTheme={setTheme} flash={flash} />}
        </SidebarInset>

        <Palette
          open={palette}
          onOpenChange={setPalette}
          pages={[...(s.running || pending ? [t("Stop the agent")] : []), ...(s.id && !s.running ? [t("Compact context")] : []), ...(empty ? [] : [t("Timeline")]), ...PAGES]}
          pinned={[t("New session"), ...(s.running || pending ? [t("Stop the agent")] : []), ...(s.id && !s.running ? [t("Compact context")] : []), t("Switch model"), t("Board"), t("Memory"), t("Settings")]}
          recent={s.sessions.filter((r) => r.id !== activeId).sort((a, b) => (b.updated ?? 0) - (a.updated ?? 0)).slice(0, 6)}
          onPick={pick}
          onSession={(id) => (measure(), openSession(id))}
          onAsk={submit}
        />
        <Inspector open={inspector} onOpenChange={setInspector} />
        <Usage open={usage} onOpenChange={setUsage} />
        <Shortcuts open={shortcuts} onOpenChange={setShortcuts} />
        <Confirm ask={ask} onClose={() => setAsk(null)} />
        <Rewind target={rewind} onClose={() => setRewind(null)} onDone={rewound} />
        {toast && (
          <div className="fixed top-16 left-1/2 z-[60] flex max-w-[calc(100vw-2rem)] -translate-x-1/2 items-center gap-3 rounded-full bg-surface-raised px-4 py-2 text-sm shadow-lg">
            <p role="status" className="min-w-0 truncate">{toast.text}</p>
            {toast.undo && <Button variant="quiet" className="-my-1 -me-2 text-foreground" onClick={undoToast}>{t("Undo")} <KeyCombo keys={KEYS.undo} labels={ui.keys} /></Button>}
          </div>
        )}
      </SidebarProvider>
     </Ink.Provider>
    </AssistantRuntimeProvider>
  )
}

/** Shows the draft of session `at`: a key press renders the composer and nothing else. When a draft
 *  is changed from elsewhere, the store counts `drafted` up. */
const Composer = React.memo(function Composer({ at, commands, running, waiting, queue, onSend, onFiles, dragging, placeholder }: { at: string; drafted: number; commands: { name: string; description: string }[]; running: boolean; waiting: boolean; queue: State["queued"]; onSend: (text: string, images: Picture[]) => void; onFiles: (files: File[]) => void; dragging: boolean; placeholder: string }) {
  const box = React.useRef<HTMLDivElement>(null)
  const input = React.useRef<HTMLInputElement>(null)
  const [, render] = React.useReducer((n: number) => n + 1, 0)
  const { text: draft, images: pictures } = draftOf(at)
  const write = (to: Partial<Draft>) => {
    drafts.set(at, { ...draftOf(at), ...to })
    render()
  }
  // Listed again each time an @ is typed, so files the agent just made are there.
  const mentioning = /(?:^|\s)@\S*$/.test(draft)
  const [files, setFiles] = React.useState<{ id: string; path: string }[]>([])
  React.useEffect(() => {
    if (!mentioning) return
    let stale = false
    actions.files().then((ps) => stale || setFiles(ps.map((path) => ({ id: path, path }))), () => stale || setFiles([]))
    return () => void (stale = true)
  }, [mentioning])
  const queued = React.useMemo(() => queue.map((q) => ({ id: q.id, text: [q.text, q.images.length > 0 && t(q.images.length === 1 ? "1 image" : "{n} images", { n: q.images.length })].filter(Boolean).join(" · ") })), [queue])
  return (
   <div
    ref={box}
    className={dragging ? "rounded-[1.375rem] ring-2 ring-brand" : undefined}
    onPaste={(e) => {
      const files = pasted(e.clipboardData)
      if (!files.length) return
      e.preventDefault()
      onFiles(files)
    }}
   >
    <AgentComposer
      value={draft}
      onValueChange={(text) => write({ text })}
      showModes={false}
      allowAttachments={false}
      commands={commands}
      files={files}
      insertFiles
      status={running ? "streaming" : "idle"}
      waiting={waiting ? t("Waiting for your answer above") : undefined}
      queue={queued}
      onStop={actions.stop}
      onSubmit={(msg) => (write({ text: "", images: [] }), onSend(msg.text, pictures))}
      allowEmpty={pictures.length > 0}
      attachments={
        pictures.length > 0 && (
          <Pictures
            items={pictures}
            label={t("Images to send")}
            className="px-4 pt-3.5"
            onRemove={(id) => {
              write({ images: pictures.filter((p) => p.id !== id) })
              box.current?.querySelector("textarea")?.focus() // the button that had the focus is gone
            }}
          />
        )
      }
      tools={
        <>
          <input ref={input} type="file" accept={FORMATS} multiple hidden onChange={(e) => (onFiles(Array.from(e.target.files ?? [])), (e.target.value = ""))} />
          <IconButton icon={ImageIcon} label={t("Add images")} onClick={() => input.current?.click()} />
        </>
      }
      placeholder={placeholder}
      labels={ui.composer}
      className="w-full max-w-none"
    />
   </div>
  )
})

/* ---------------- header chips: the inspector, folded into two glances ---------------- */

function Ring({ value, tone = "var(--brand)" }: { value: number; tone?: string }) {
  const r = 7, c = 2 * Math.PI * r
  return (
    <svg width="18" height="18" viewBox="0 0 18 18" aria-hidden="true">
      <circle cx="9" cy="9" r={r} fill="none" stroke="currentColor" strokeOpacity="0.15" strokeWidth="2" />
      <circle
        cx="9" cy="9" r={r} fill="none" style={{ stroke: tone, transition: "stroke-dashoffset .5s var(--ease)" }} strokeWidth="2" strokeLinecap="round"
        strokeDasharray={c} strokeDashoffset={c * (1 - value)} transform="rotate(-90 9 9)"
      />
    </svg>
  )
}

const chip = "flex h-8 items-center gap-2 rounded-full bg-surface px-3 text-[0.8125rem] text-muted-foreground transition-colors hover:bg-surface-raised hover:text-foreground"

function PlanChip({ s }: { s: State }) {
  const done = s.plan.filter((p) => p.status === "done").length
  const current = s.plan.find((p) => p.status === "running" || p.status === "waiting")
  const waiting = current?.status === "waiting"
  return (
    <Popover
      side="bottom" align="end" className="w-[380px] p-0" labels={ui.popover}
      trigger={
        <button type="button" className={chip}>
          {done === s.plan.length ? <Check weight="bold" className="size-4 text-positive" /> : <Ring value={done / s.plan.length} tone={waiting ? "var(--warning)" : "var(--brand)"} />}
          <span className="tabular-nums">{done}/{s.plan.length}</span>
          {current && <span className="hidden max-w-[16rem] truncate text-foreground @5xl/header:inline">{waiting ? t("Waiting for you") : current.text}</span>}
        </button>
      }
    >
      <PlanEditor steps={s.plan} phase={s.running ? "running" : "done"} title={t("Plan")} subtitle={t(s.running ? "Running" : "All steps finished")} className="bg-transparent" labels={ui.plan} />
    </Popover>
  )
}

function ContextChip({ s }: { s: State }) {
  const limit = s.models.find((m) => m.spec === s.model)?.context || 128_000
  const ratio = s.context / limit
  const [parts, setParts] = React.useState<Awaited<ReturnType<typeof actions.contextParts>>>(null)
  React.useEffect(() => void actions.contextParts().then(setParts, () => setParts(null)), [s.context, s.id, s.viewing])
  // The provider reports one token count; the latest request's characters split it.
  const chars = parts ? parts.system + parts.memory + parts.tools + parts.history : 0
  const share = (n: number) => (chars ? Math.round((n / chars) * s.context) : 0)
  const segments = parts
    ? [
        { id: "system", label: t("Instructions"), tokens: share(parts.system), pinned: true },
        { id: "memory", label: t("Project notes"), detail: "AGENTS.md", tokens: share(parts.memory), pinned: true },
        { id: "tools", label: t("Tools"), tokens: share(parts.tools), pinned: true },
        { id: "history", label: t("Conversation"), tokens: share(parts.history) },
      ].filter((x) => x.tokens > 0)
    : [{ id: "all", label: t("Used"), tokens: s.context }]
  return (
    <Popover
      side="bottom" align="end" className="w-[360px] p-0" labels={ui.popover}
      trigger={
        <button type="button" aria-label={t("Context: {pct}% used", { pct: Math.round(ratio * 100) })} className={chip}>
          <Ring value={Math.max(ratio, 0.02)} tone={ratio > 0.8 ? "var(--warning)" : "var(--aura-3)"} />
          <span className="tabular-nums @max-lg/header:hidden">{Math.round(ratio * 100)}%</span>
          <span className="hidden tabular-nums text-muted-foreground/70 @3xl/header:inline">${s.cost.toFixed(3)}</span>
        </button>
      }
    >
      <ContextWindowMeter data={{ limit, segments }} className="bg-transparent" labels={ui.meter} locale={document.documentElement.lang} />
      <dl className="grid grid-cols-2 gap-2 px-3 pb-3 text-sm">
        {[[t("Cached"), t("{pct}% of input", { pct: s.cachedPct })], [t("Cost"), `$${s.cost.toFixed(3)}`]].map(([l, v]) => (
          <div key={l} className="rounded-xl bg-surface-inset px-3 py-2">
            <dt className="text-xs text-muted-foreground">{l}</dt>
            <dd className="font-mono tabular-nums">{v}</dd>
          </div>
        ))}
      </dl>
    </Popover>
  )
}

/** Raw view for when something looks wrong: every logged event, and the exact provider
 *  body of the latest turn (both already redacted by the core). */
function Inspector({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const [data, setData] = React.useState<Awaited<ReturnType<typeof actions.inspect>>>(null)
  const [tab, setTab] = React.useState<"events" | "request">("events")
  React.useEffect(() => {
    if (open) actions.inspect().then(setData, (e) => setData({ id: "", events: [{ type: "error", message: String(e) }], request: null }))
  }, [open])
  const tabs = [["events", `${t("Events")}${data ? ` (${data.events.length})` : ""}`], ["request", t("Last request")]] as const
  return (
    <Sheet open={open} onOpenChange={onOpenChange} side="right" title={t("Inspector")} description={data?.id ? t("Session {id}", { id: data.id }) : t("No session open")} labels={ui.modal} className="w-[min(56rem,calc(100vw-1rem))]">
      <div className="flex gap-1 px-4 pb-3">
        {tabs.map(([id, label]) => (
          <button key={id} type="button" onClick={() => setTab(id)} className={tab === id ? `${chip} bg-surface-raised text-foreground` : chip}>{label}</button>
        ))}
      </div>
      <pre className="mx-4 mb-4 min-h-0 flex-1 overflow-auto rounded-xl bg-surface-inset p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap break-all">
        {tab === "events" ? data?.events.map((e) => JSON.stringify(e)).join("\n") : (data?.request ?? t("No request yet."))}
      </pre>
    </Sheet>
  )
}

const MODES: Record<Mode, { label: string; hint: string; icon: typeof Eye }> = {
  ask: { label: t("Ask first"), hint: t("Asks before edits and commands"), icon: ShieldCheck },
  "accept-edits": { label: t("Accept edits"), hint: t("Edits run; commands still ask"), icon: PencilSimple },
  plan: { label: t("Plan"), hint: t("Read-only, until you approve its plan"), icon: Eye },
  auto: { label: t("Auto"), hint: t("Edits run; a reviewer model approves each command"), icon: Robot },
  full: { label: t("Full access"), hint: t("Everything runs, except what deny and ask rules hold back"), icon: Lightning },
}

const PROFILES: Record<Profile, { label: string; hint: string }> = {
  telar: { label: "Telar", hint: t("Every tool, skills, subagents and MCP servers") },
  minimal: { label: t("Minimal"), hint: t("Four tools and a short prompt, for small local models") },
  "claude-like": { label: t("Claude-like"), hint: t("Claude Code's tool names, CLAUDE.md first") },
  "codex-like": { label: t("Codex-like"), hint: t("apply_patch for edits, AGENTS.md only") },
}

const modePage = (m: Mode) => t("Mode: {mode}", { mode: MODES[m].label })
const profilePage = (p: Profile) => t("Profile: {profile}", { profile: PROFILES[p].label })
const themePage = (name: string) => t("Theme: {name}", { name })
const PAGES = [t("New session"), t("Switch model"), t("Settings"), t("Keyboard shortcuts"), t("Board"), t("Changes"), t("Memory"), t("Improve"), t("Usage"), t("Skills & hooks"), t("Export this session"), t("Inspect this session"), t("Choose project folder"), ...(Object.keys(MODES) as Mode[]).map(modePage), ...(Object.keys(PROFILES) as Profile[]).map(profilePage), ...THEMES.map((x) => themePage(x.name))]

/** Permission mode, which a running session switches at its next tool call, and the
 * harness profile, which applies to the next session. */
function ModeChip({ mode, onMode, allowed, profile, worktree }: { mode: Mode; onMode: (m: Mode) => void; allowed: string[] | null; profile: Profile; worktree: boolean }) {
  const m = MODES[mode]
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={<button type="button" className={chip} aria-label={t("Permission mode: {mode}. {hint}", { mode: m.label, hint: m.hint })} />}>
        <m.icon className={mode === "full" ? "size-4 text-warning" : "size-4"} />
        <span className="hidden whitespace-nowrap @3xl/header:inline">{m.label}</span>
        {profile !== "telar" && <span className="hidden whitespace-nowrap text-muted-foreground @4xl/header:inline">· {PROFILES[profile].label}</span>}
        {worktree && <GitBranch className="size-3.5 text-muted-foreground" aria-label={t("New sessions in a git worktree")} />}
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-72">
        <DropdownMenuRadioGroup value={mode} onValueChange={(v) => onMode(v as Mode)}>
          <DropdownMenuLabel>{t("Permissions")}</DropdownMenuLabel>
          {(Object.keys(MODES) as Mode[]).map((id) => {
            const x = MODES[id]
            const locked = allowed != null && !allowed.includes(id)
            return (
              <DropdownMenuRadioItem key={id} value={id} closeOnClick disabled={locked}>
                <x.icon className="size-4" />
                <span className="grid leading-tight">
                  <span>{x.label}</span>
                  <span className="text-xs text-muted-foreground">{locked ? t("Not allowed by the managed policy") : x.hint}</span>
                </span>
              </DropdownMenuRadioItem>
            )
          })}
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <DropdownMenuRadioGroup value={profile} onValueChange={(v) => actions.setProfile(v as Profile)}>
          <DropdownMenuLabel>{t("Profile, for new sessions")}</DropdownMenuLabel>
          {(Object.keys(PROFILES) as Profile[]).map((id) => (
            <DropdownMenuRadioItem key={id} value={id} closeOnClick>
              <span className="grid leading-tight">
                <span>{PROFILES[id].label}</span>
                <span className="text-xs text-muted-foreground">{PROFILES[id].hint}</span>
              </span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <DropdownMenuCheckboxItem checked={worktree} onCheckedChange={(v) => actions.setUseWorktree(Boolean(v))}>
          <GitBranch className="size-4" />
          <span className="grid leading-tight">
            <span>{t("New sessions in a git worktree")}</span>
            <span className="text-xs text-muted-foreground">{t("Own copy and branch; apply the result from the Board")}</span>
          </span>
        </DropdownMenuCheckboxItem>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

function Onboarding({ s, onSettings }: { s: State; onSettings: () => void }) {
  const [busy, setBusy] = React.useState(false)
  const [msg, setMsg] = React.useState<string | null>(null)
  const connect = () => {
    setBusy(true)
    setMsg(t("Approve Telar in the browser window that just opened…"))
    actions.connectOpenRouter().then((info) => setMsg(t("Connected: {name}", { name: info })), (e) => setMsg(String(e))).finally(() => setBusy(false))
  }
  return (
    <div data-hero className="mt-6 flex flex-col gap-3 rounded-2xl bg-surface p-4 text-sm">
      <p className="text-foreground">{t("No model yet. Connect a provider, or start Ollama for local models.")}</p>
      <div className="flex flex-wrap items-center gap-2">
        <Button variant="primary" size="sm" disabled={busy} onClick={connect}>{t(s.connected.openrouter ? "Sign in to OpenRouter again" : "Sign in with OpenRouter")}</Button>
        <Button variant="quiet" size="sm" onClick={onSettings}>{t("Other providers")}</Button>
        <Button variant="quiet" size="sm" onClick={() => actions.init()}>{t("Check again")}</Button>
      </div>
      {msg && <p className="text-muted-foreground">{msg}</p>}
    </div>
  )
}

/* ---------------- thread: prose first, work folded into one line per burst ---------------- */

type Part = Msg["parts"][number]
type Block = { kind: "text"; text: string; i: number } | { kind: "work"; tools: ToolPart[]; i: number }

const textOf = (m: Msg) => m.parts.map((p) => (p.type === "text" ? p.text : "")).join("")

function blocks(parts: Part[]): Block[] {
  const out: Block[] = []
  parts.forEach((p, i) => {
    if (p.type === "text") return void out.push({ kind: "text", text: p.text, i })
    const last = out[out.length - 1]
    if (last?.kind === "work") last.tools.push(p)
    else out.push({ kind: "work", tools: [p], i })
  })
  return out
}

/** The transcript. The viewport follows new text only while it is at the end (assistant-ui),
 *  so scrolling up to read stays put, and a button leads back. */
const Thread = React.memo(function Thread({ at, messages, running, retry, review, load, onEdit, onRewind, onAgain, onReload }: { at: string; messages: Msg[]; running: boolean; retry: State["retry"]; review: State["review"]; load: State["load"]; onEdit: (text: string, images?: string[]) => void; onRewind?: (m: Msg) => void; onAgain: () => void; onReload: () => void }) {
  const last = messages[messages.length - 1]
  return (
    <ThreadPrimitive.Viewport data-intro data-thread className="min-h-0 flex-1 overflow-y-auto px-4">
      {!load && last && <KeepPlace at={at} last={last.id} />}
      {load && (
        <div role={load === "loading" ? undefined : "alert"} className="mx-auto w-full max-w-[44rem] pt-6 text-sm text-muted-foreground">
          {load === "loading" ? (
            // Most sessions open at once, so this waits a moment before it shows.
            <span className="flex animate-in items-center gap-2.5 delay-200 duration-300 fill-mode-both fade-in">
              <Orb state="breathing" />
              {t("Opening the session…")}
            </span>
          ) : (
            <span className="flex items-start gap-3">
              <WarningCircle className="mt-0.5 size-4 shrink-0 text-negative" />
              <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{t("This session couldn't be opened: {error}", { error: load.error })}</span>
              <Button variant="secondary" size="sm" className="-my-1.5" onClick={onReload}>{t("Try again")}</Button>
            </span>
          )}
        </div>
      )}
      <div className="mx-auto flex w-full max-w-[44rem] flex-col gap-8 pb-10 pt-6">
        <ThreadPrimitive.Messages>
          {({ message }) => {
            const m = messages.find((x) => x.id === message.id)
            // The timeline finds a message by `data-msg`, and a step in it by `data-part`.
            return m ? <div data-msg={m.id} className="flex flex-col"><Guard inline><Turn m={m} retry={m === last ? retry : null} review={m === last ? review : null} onEdit={onEdit} onRewind={m.role === "user" ? onRewind : undefined} onAgain={m === last && !running ? onAgain : undefined} /></Guard></div> : null
          }}
        </ThreadPrimitive.Messages>
      </div>
      <div className="pointer-events-none sticky bottom-3 flex h-0 items-end justify-center">
        <ThreadPrimitive.ScrollToBottom asChild>
          <button type="button" className="pointer-events-auto flex h-8 items-center gap-1.5 rounded-full bg-surface-raised px-3.5 text-[0.8125rem] text-foreground shadow-lg transition-opacity duration-150 disabled:invisible disabled:opacity-0">
            <ArrowDown weight="bold" className="size-3.5" />
            {t("Jump to latest")}
          </button>
        </ThreadPrimitive.ScrollToBottom>
      </div>
    </ThreadPrimitive.Viewport>
  )
})

/** Where the reader was in each session, unless that was the end. In memory, like the drafts. */
const places = new Map<string, number>()

/** Puts the reader back where they were in session `at`, or at its end, which a run keeps following. */
function KeepPlace({ at, last }: { at: string; last: string }) {
  const ref = React.useRef<HTMLSpanElement>(null)
  const toEnd = useThreadViewport((v) => v.scrollToBottom)
  // assistant-ui draws a session's messages a render later than it gets them.
  const drawn = useAuiState((a) => a.thread.messages.at(-1)?.id === last)
  const [ready, setReady] = React.useState("")
  if (drawn && ready !== at) setReady(at)
  React.useLayoutEffect(() => {
    const el = ref.current?.closest("[data-thread]")
    if (!el || ready !== at) return
    const place = places.get(at)
    // From the end up, as a reader would: that is what stops assistant-ui from following.
    const put = () => {
      toEnd({ behavior: "instant" })
      if (place != null) el.scrollTop = place
    }
    const save = () => (el.scrollHeight - el.scrollTop - el.clientHeight < 2 ? places.delete(at) : places.set(at, el.scrollTop))
    put()
    // assistant-ui goes to the end by itself a frame after a session shows, so once more after that.
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        if (place != null) put()
        el.addEventListener("scroll", save, { passive: true })
      })
    })
    return () => {
      cancelAnimationFrame(frame)
      el.removeEventListener("scroll", save)
    }
  }, [at, ready, toEnd])
  return <span ref={ref} hidden />
}

/** Memoised, and folds keep untouched messages as they are, so streaming renders the open turn only. */
const Turn = React.memo(function Turn({ m, retry, review, onEdit, onRewind, onAgain }: { m: Msg; retry: State["retry"]; review: State["review"]; onEdit: (text: string, images?: string[]) => void; onRewind?: (m: Msg) => void; onAgain?: () => void }) {
  if (m.note) return <NoteLine text={textOf(m)} />
  if (m.role === "user") {
    const text = textOf(m)
    const rewind = onRewind && <IconButton icon={ClockCounterClockwise} label={t("Rewind to here")} variant="quiet" size="sm" onClick={() => onRewind(m)} />
    const bubble = <UserMessage announce={false} data={{ id: m.id, content: text }} onEditStart={(text) => onEdit(text, m.images)} actions={rewind} labels={{ ...ui.user, sent: "", edit: t("Edit in the composer") }} />
    if (!m.images) return bubble
    return (
      <div className="group/sent flex flex-col items-end gap-1.5">
        <SentPictures files={m.images} />
        {text ? bubble : <span className="opacity-0 transition-opacity group-focus-within/sent:opacity-100 group-hover/sent:opacity-100">{rewind}</span>}
      </div>
    )
  }
  const bs = blocks(m.parts)
  const end = bs.findLastIndex((b) => b.kind === "text")
  return (
    <div className="flex flex-col gap-3">
      {bs.map((b, j) => {
        const live = !m.done && j === bs.length - 1
        if (b.kind === "text")
          return <StreamingMessage key={b.i} announce={false} className="max-w-none" showHeader={false} showActions={m.ended === true && j === end} data={{ content: b.text, status: live ? "streaming" : "done" }} renderContent={(text, caret) => <Markdown text={text} caret={caret} />} onRetry={j === bs.length - 1 ? onAgain : undefined} labels={{ ...ui.streaming, regenerate: t("Send the prompt again") }} />
        // Keep order: runs of tools fold into one line, edits get their own line.
        const runs: ToolPart[][] = []
        b.tools.forEach((t) => {
          const last = runs[runs.length - 1]
          const alone = (x: ToolPart) => x.toolName === "edit" || x.toolName === "submit_plan" || x.toolName.startsWith("__")
          if (!alone(t) && last && !alone(last[0])) last.push(t)
          else runs.push([t])
        })
        return (
          <div key={b.i} className="flex flex-col gap-2">
            {runs.map((r, n) =>
              r[0].toolName === "__thinking" ? (
                <ThinkingLine key={r[0].toolCallId} text={String(r[0].args.text)} live={live && n === runs.length - 1} />
              ) : (
                <div key={r[0].toolCallId} data-part={b.i + b.tools.indexOf(r[0])} className="flex flex-col gap-2">
                  {r[0].toolName === "__compact" ? (
                    <CompactLine part={r[0]} />
                  ) : r[0].toolName === "edit" ? (
                    <EditLine part={r[0]} turn={m.parts} />
                  ) : r[0].toolName === "submit_plan" ? (
                    <PlanCard part={r[0]} review={review} />
                  ) : (
                    <>
                      <WorkLine tools={r} live={live && n === runs.length - 1} />
                      {r.map(subEdits).map((p) => p && <EditLine key={p.toolCallId} part={p} turn={m.parts} />)}
                    </>
                  )}
                </div>
              ),
            )}
          </div>
        )
      })}
      {!m.done && retry && <RetryLine {...retry} />}
      {!m.done && !retry && bs.length === 0 && (
        <span className="flex items-center gap-2.5 text-sm text-muted-foreground">
          <Orb state="breathing" />
          {t("Thinking…")}
        </span>
      )}
      {m.stopped && (
        <span className="flex items-center gap-2 text-xs text-muted-foreground">
          <Prohibit className="size-3.5" aria-hidden="true" />
          {t("Stopped")}
        </span>
      )}
      {/* A turn that stopped on a tool line, or before any text, has no message to carry the button. */}
      {m.done && onAgain && bs[bs.length - 1]?.kind !== "text" && (
        <IconButton icon={ArrowCounterClockwise} iconWeight="bold" label={t("Send the prompt again")} onClick={onAgain} className="-ms-2 size-7" />
      )}
    </div>
  )
})

/** Why the model is asked again, and when. */
function RetryLine({ error, until }: { error: string; until: number }) {
  const n = Math.round((until - useNow(true)) / 1000)
  return (
    <div className="flex items-start gap-2.5 text-sm text-muted-foreground">
      <Orb state="breathing" />
      <div className="min-w-0 flex-1">
        <p className="tabular-nums">{n > 0 ? t("No complete reply yet. Trying again in {n} s", { n }) : t("No complete reply yet. Trying again…")}</p>
        <p className="line-clamp-3 text-xs [overflow-wrap:anywhere]" title={error}>{error}</p>
      </div>
    </div>
  )
}

const status = (t: ToolPart) => ((t.args as Record<string, unknown>).__status as string) ?? "success"
const subOf = (t: ToolPart) => t.args.__sub as SubRun | undefined

type Lane = SubagentLane & { calls: ToolPart[] }

/** Each `task` call is one lane: its subagent, its job, its state and its steps. */
const lanesOf = (tasks: ToolPart[], now?: number): Lane[] =>
  tasks.map((x) => {
    const a = x.args as Record<string, unknown>
    const sub = subOf(x)
    const st = status(x)
    // Of several that run together, one can end long before the calls get their results.
    // A stopped one didn't fail: `Work` calls "queued" Stopped once nothing runs. One that had ended keeps how it ended.
    const stopped = st === "stopped" && !sub?.end
    const state = stopped ? "queued" : st === "stopped" ? sub!.end! : st !== "running" ? (st === "success" ? "done" : "failed") : !sub ? "queued" : (sub.end ?? (sub.waiting ? "needs-input" : "running"))
    const over = stopped || state === "done" || state === "failed"
    const calls = sub?.calls ?? []
    const last = calls[calls.length - 1]
    return {
      id: x.toolCallId,
      role: sub?.agent ?? (a.subagent_type as string | undefined) ?? "general-purpose",
      task: String(a.description ?? a.prompt ?? ""),
      status: state,
      step: stopped ? t("Stopped") : sub?.error ?? sub?.retry ?? (last && describeCall(last.toolName, last.args)),
      progress: over && !stopped ? 1 : Math.min(calls.length / 12, 0.9),
      tokens: sub?.tokens ?? 0,
      elapsedMs: sub?.ms ?? (!over && now && sub?.at ? Math.max(0, now - sub.at) : undefined),
      calls: over ? calls.map((c) => (status(c) === "running" ? { ...c, args: { ...c.args, __status: "stopped" } } : c)) : calls,
    }
  })

/** "3 subagents · 1 done · 1 failed" */
function tally(lanes: Lane[]) {
  const n = (s: Lane["status"]) => lanes.filter((l) => l.status === s).length
  const [done, failed] = [n("done"), n("failed")]
  return [t(lanes.length === 1 ? "{n} subagent" : "{n} subagents", { n: lanes.length }), done && t("{n} done", { n: done }), failed && t("{n} failed", { n: failed })].filter(Boolean).join(" · ")
}

const describe = (tool: ToolPart) => (tool.toolName === "task" ? describeTask(tool) : describeCall(tool.toolName, tool.args as Record<string, unknown>))

function describeTask(tool: ToolPart) {
  const [lane] = lanesOf([tool])
  return lane.step ? `${lane.role}: ${lane.step}` : t("Starting {agent}", { agent: lane.role })
}

/** `mcp__browser__take_shot` is called "browser: take_shot". */
const plainName = (tool: string) => tool.replace(/^mcp__(.+?)__/, "$1: ")

function describeCall(name: string, a: Record<string, unknown>, over = false) {
  if (over) {
    if (name === "read") return t("Read {path}", { path: String(a.path) })
    if (name === "bash") return t("Ran {command}", { command: String(a.command) })
    if (name === "glob" || name === "grep") return t("Searched {pattern}", { pattern: String(a.pattern) })
    if (name === "web_fetch") return t("Fetched {url}", { url: String(a.url) })
    if (name === "web_search") return t("Searched the web for {query}", { query: String(a.query) })
    if (name === "todo") return t("Updated the plan")
  }
  if (name === "read") return t("Reading {path}", { path: String(a.path) })
  if (name === "bash") return t("Running {command}", { command: String(a.command) })
  if (name === "glob" || name === "grep") return t("Searching {pattern}", { pattern: String(a.pattern) })
  if (name === "web_fetch") return t("Fetching {url}", { url: String(a.url) })
  if (name === "web_search") return t("Searching the web for {query}", { query: String(a.query) })
  if (name === "todo") return t("Updating the plan")
  return plainName(name)
}

/** What a step of the timeline was, and how it went. */
function stepText({ kind, call, text }: Step): string {
  if (kind === "turn") return text?.trim() || t("Images in this message")
  if (!call) return t("The run failed: {error}", { error: text ?? "" })
  const a = call.args as Record<string, unknown>
  if (call.toolName === "__compact") return compactText(a)
  if (call.toolName === "submit_plan") {
    const plan = (a.__plan as { decision?: string } | undefined)?.decision
    return plan === "allow" ? t("Plan approved") : plan === "deny" ? t("Plan sent back with a comment") : t("Plan to approve")
  }
  const over = status(call) === "success" || status(call) === "error"
  const what = call.toolName === "edit" ? t(over ? "Edited {files}" : "Editing {files}", { files: filesOf(call).map((f) => base(f.path)).join(", ") }) : call.toolName === "ask_user" ? t("Asked you: {question}", { question: String(a.question) }) : over && call.toolName !== "task" ? describeCall(call.toolName, a, true) : describe(call)
  const end = a.__asked === "deny" ? t("Denied") : a.__reverted ? t("Reverted") : a.__status === "error" ? t("Failed") : a.__status === "stopped" ? t("Stopped") : a.__asked ? t("Allowed") : ""
  return end ? `${what} · ${end}` : what
}

function summary(tools: ToolPart[]) {
  const reads = tools.filter((t) => t.toolName === "read").length
  const bash = tools.filter((t) => t.toolName === "bash")
  const subs = tools.filter((t) => t.toolName === "task")
  const bits: string[] = []
  if (reads) bits.push(t(reads === 1 ? "Read {n} file" : "Read {n} files", { n: reads }))
  const searches = tools.filter((t) => t.toolName === "glob" || t.toolName === "grep").length
  if (searches) bits.push(t(searches === 1 ? "{n} search" : "{n} searches", { n: searches }))
  const web = tools.filter((t) => t.toolName.startsWith("web_")).length
  if (web) bits.push(t(web === 1 ? "{n} web lookup" : "{n} web lookups", { n: web }))
  if (tools.some((x) => x.toolName === "todo")) bits.push(t("Updated the plan"))
  const other = tools.filter((t) => !["read", "bash", "task", "glob", "grep", "web_fetch", "web_search", "todo"].includes(t.toolName))
  bits.push(...new Set(other.map((x) => plainName(x.toolName))))
  if (subs.some((x) => status(x) !== "success")) bits.push(tally(lanesOf(subs)))
  else if (subs.length) bits.push(t(subs.length === 1 ? "{n} subagent reported back" : "{n} subagents reported back", { n: subs.length }))
  bash.forEach((b) => bits.push(t("Ran {command}", { command: (b.args as { command: string }).command })))
  return bits.join(" · ")
}

function WorkLine({ tools, live }: { tools: ToolPart[]; live: boolean }) {
  const running = tools.find((t) => status(t) === "running")
  const failed = tools.some((t) => status(t) === "error")
  const stopped = tools.some((t) => status(t) === "stopped")
  const tasks = tools.filter((t) => t.toolName === "task")
  const now = useNow(running?.toolName === "task")
  const lanes = lanesOf(tasks, now)
  const [opened, setOpened] = React.useState<string | null>(null)
  const steps = lanes.find((l) => l.id === opened)
  // Calls of one reply are timed from the same moment, so the last one's time holds the others'.
  const ms = [...new Map(tools.map((t) => [t.args.__at, (t.args.__ms as number | undefined) ?? 0])).values()].reduce((a, b) => a + b, 0)
  const tokens = lanes.reduce((n, l) => n + (l.tokens ?? 0), 0)
  const icon = tasks.length ? ArrowsSplit : tools.some((t) => t.toolName === "bash") ? Terminal : FileText

  const title = (
    <span className="flex min-w-0 items-center gap-2">
      {running ? <Orb state={ORB_FOR[running.toolName] ?? "working"} /> : failed ? <X className="size-4 text-negative" /> : stopped ? <Prohibit className="size-4" /> : <Check weight="bold" className="size-4 text-positive" />}
      <span className={running ? "truncate text-foreground" : "truncate"}>{!running ? summary(tools) : running.toolName === "task" && tasks.length > 1 ? tally(lanes) : describe(running)}</span>
    </span>
  )
  const meta = (
    <span className="font-mono text-xs tabular-nums">
      {[stopped ? t("Stopped") : "", tokens ? t("{n} tok in subagents", { n: k(tokens) }) : "", ms ? `${(ms / 1000).toFixed(1)}s` : ""].filter(Boolean).join(" · ")}
    </span>
  )

  return (
    <div className="flex flex-col gap-2">
      <Collapsible title={title} icon={icon} meta={meta} className="rounded-xl bg-surface/60 text-sm text-muted-foreground">
        <div className="flex flex-col gap-2 pb-1">
          {tasks.length > 0 && (
            <SubagentSplit
              title={t("Subagents")}
              leadLabel={t("Lead agent")}
              goal={t("Work handed off in this step")}
              lanes={lanes}
              points={tasks.filter((x) => x.result).map((x): MergePoint => ({ id: x.toolCallId, text: <MarkdownLine text={String(x.result)} />, sources: [x.toolCallId] }))}
              subtitle={t(lanes.length === 1 ? "{n} subagent" : "{n} subagents", { n: lanes.length })}
              mergeStatus={(running ? "waiting" : "ready") as MergeStatus}
              formatTokens={k}
              onOpenLane={(id) => setOpened((o) => (o === id ? null : id))}
              labels={running ? ui.subagent : { ...ui.subagent, statusQueued: t("Stopped"), ...(tasks.some((x) => x.result) ? {} : { merged: t("Stopped") }) }}
              waitingText={running ? undefined : t("Stopped")}
              announce={false}
            />
          )}
          {steps && (
            <section aria-label={t("Steps of {agent}", { agent: steps.role })} className="flex flex-col gap-2">
              <p className="px-1 text-xs">{t("Steps of {agent}", { agent: steps.role })}{steps.task && ` · ${steps.task}`}</p>
              <Steps calls={steps.calls} />
            </section>
          )}
          <Steps calls={tools.filter((t) => t.toolName !== "task")} />
        </div>
      </Collapsible>
      {/* While threads run, show them as quiet progress lines instead of a big card. */}
      {live && running?.toolName === "task" && <Lanes lanes={lanes} />}
    </div>
  )
}

/** The time, once a second while `on`. */
function useNow(on: boolean) {
  const [now, setNow] = React.useState(() => Date.now())
  React.useEffect(() => {
    if (!on) return
    const id = setInterval(() => setNow(Date.now()), 1000)
    return () => clearInterval(id)
  }, [on])
  return now
}

/** Tool calls in full, each one opens. */
function Steps({ calls }: { calls: ToolPart[] }) {
  return calls.map((c, i) => {
    const a = c.args as Record<string, unknown>
    const call: ToolCall = {
      id: c.toolCallId,
      name: plainName((a.__tool as string | undefined) ?? c.toolName),
      // An edit's `files` are its other arguments again, for the review.
      args: Object.fromEntries(Object.entries(a).filter(([key]) => !key.startsWith("__") && !(a.__tool && key === "files"))),
      status: (a.__status as ToolCall["status"]) ?? "success",
      durationMs: a.__ms as number | undefined,
      result: c.result as string | undefined,
      error: a.__status === "error" ? (c.result as string | undefined) : undefined,
    }
    const images = a.__images as string[] | undefined
    return ( // some models use an id again
      <ToolCallBlock key={`${c.toolCallId} ${i}`} announce={false} data={call} labels={ui.toolCall}>
        {images && <SentPictures files={images} label={t("Images in this result")} className="" />}
      </ToolCallBlock>
    )
  })
}

/** Subagents at work, one quiet row each; a row opens to its steps. */
function Lanes({ lanes }: { lanes: Lane[] }) {
  return (
    <ul aria-label={t("Subagents")} className="flex flex-col rounded-xl bg-surface/60 p-1">
      {lanes.map((l) => <LaneRow key={l.id} lane={l} />)}
    </ul>
  )
}

const LANE_STATE: Record<Lane["status"], string> = { queued: t("Waiting to start"), running: t("Working"), "needs-input": t("Waiting for you"), done: t("Done"), failed: t("Failed") }

function LaneRow({ lane: l }: { lane: Lane }) {
  const [open, setOpen] = React.useState(false)
  const s = Math.round((l.elapsedMs ?? 0) / 1000)
  return (
    <li>
      <details className="group" onToggle={(e) => setOpen(e.currentTarget.open)}>
        <summary className="flex cursor-pointer list-none items-center gap-3 rounded-lg px-2 py-2 text-xs text-muted-foreground outline-none hover:bg-foreground/[0.03] focus-visible:ring-2 focus-visible:ring-brand">
          <span className="flex size-5 shrink-0 items-center justify-center">
            {l.status === "running" ? <Orb state="working" /> : l.status === "done" ? <Check weight="bold" className="size-4 text-positive" /> : l.status === "failed" ? <X className="size-4 text-negative" /> : <span className={`size-1.5 rounded-full ${l.status === "queued" ? "bg-muted-foreground/40" : "bg-warning"}`} />}
          </span>
          <span className="min-w-0 flex-1">
            <span className="block truncate text-[0.8125rem]"><span className="text-foreground">{l.role}</span>{l.task && ` · ${l.task}`}</span>
            <span className="block truncate">{l.status === "running" && l.step ? l.step : l.status === "failed" && l.step ? `${LANE_STATE.failed} · ${l.step}` : LANE_STATE[l.status]}</span>
          </span>
          {l.elapsedMs != null && <span className="shrink-0 font-mono tabular-nums">{s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`}</span>}
          <CaretRight className="size-3 shrink-0 transition-transform group-open:rotate-90" />
        </summary>
        {open && (
          <div className="flex flex-col gap-2 p-2">
            {l.calls.length ? <Steps calls={l.calls} /> : <p className="px-1 text-xs text-muted-foreground">{t("No steps yet.")}</p>}
          </div>
        )}
      </details>
    </li>
  )
}

const filesOf = (p: Part) => (p.type === "tool-call" ? ((p.args as { files?: FileChange[] }).files ?? []) : [])
const applied = (p: Part) => p.type === "tool-call" && p.toolName === "edit" && p.args.__status === "success" && !p.args.__reverted

/** The turn's applied edits as one review, its subagents' included: a file per path, a hunk per
 *  edit call. */
function reviewOf(parts: Part[]): FileChange[] {
  const byPath = new Map<string, FileChange>()
  for (const f of parts.flatMap((p) => (p.type === "tool-call" ? subOf(p)?.calls : null) ?? [p]).filter(applied).flatMap(filesOf)) {
    const had = byPath.get(f.id)
    byPath.set(f.id, had ? { ...had, hunks: [...had.hunks, ...f.hunks] } : f)
  }
  return [...byPath.values()]
}

/** What a subagent changed, as one edit: its files, or those it had changed once all are reverted. */
function subEdits(task: ToolPart): ToolPart | null {
  const done = (subOf(task)?.calls ?? []).filter((p) => p.toolName === "edit" && status(p) === "success")
  if (!done.length) return null
  const left = done.filter(applied)
  const files = reviewOf(left.length ? left : done.map((p) => ({ ...p, args: { ...p.args, __reverted: false } })))
  return { type: "tool-call", toolCallId: `${task.toolCallId}/edits`, toolName: "edit", args: { files, __status: "success", __reverted: !left.length } }
}

/** An edit the agent proposed: applied (review the turn's edits, revert any hunk), waiting,
 *  refused or reverted (shown struck, with why). */
/** Context control from the core (compact.rs): trimmed tool results or a summary, which opens. */
/** What a reasoning model thinks, behind one quiet line; nothing is left of a stretch that showed no text. */
function ThinkingLine({ text, live }: { text: string; live: boolean }) {
  const shown = text.trim()
  if (!shown && !live) return null
  const row = (
    <span className={`flex items-center gap-2.5 text-muted-foreground ${live ? "text-sm" : "text-xs"}`}>
      {live && <Orb state="breathing" />}
      {live ? t("Thinking…") : t("Thoughts")}
      {shown && <CaretRight className="size-3 transition-transform group-open:rotate-90" />}
    </span>
  )
  if (!shown) return row
  return (
    <details className="group">
      <summary className="w-fit cursor-pointer list-none rounded-md">{row}</summary>
      <div className="mt-2 max-h-80 overflow-y-auto rounded-xl bg-muted/50 p-3 text-sm whitespace-pre-wrap text-muted-foreground">{shown}</div>
    </details>
  )
}

/** What Telar told the agent (core agent.rs `tell`), in one line that opens. */
function NoteLine({ text }: { text: string }) {
  const said = text.replace(/^Note from Telar: /, "")
  return (
    <details className="group text-xs text-muted-foreground">
      <summary className="flex cursor-pointer list-none items-center gap-2 rounded-md outline-none focus-visible:ring-2 focus-visible:ring-brand">
        <Info className="size-3.5 shrink-0" aria-hidden="true" />
        <span className="min-w-0 truncate">{t("Telar to the agent: {text}", { text: said.split("\n")[0] })}</span>
        <CaretRight className="size-3 shrink-0 transition-transform group-open:rotate-90" aria-hidden="true" />
      </summary>
      <p dir="auto" className="mt-2 rounded-xl bg-muted/50 p-3 whitespace-pre-wrap [overflow-wrap:anywhere]">{said}</p>
    </details>
  )
}

type Compacted = { kind?: string; before?: number; after?: number; summary?: string; from?: string; to?: string; text?: string }
function compactText(a: Compacted) {
  const k = (n?: number) => `${Math.round(Number(n) / 100) / 10}k`
  const vars = { before: k(a.before), after: k(a.after) }
  if (a.kind === "notice") return String(a.text)
  if (a.kind === "fallback") return t(a.summary ? "{from} failed; switched to {to}" : "Switched from {from} to {to}", { from: String(a.from), to: String(a.to) })
  if (a.kind === "summary") return t("Context summarized · {before} → {after} tokens", vars)
  if (a.kind === "failed") return t("Couldn't summarize the context; going on with all of it")
  if (a.kind === "no-undo") return t("Changes can't be undone: the checkpoint failed")
  return t("Old tool results trimmed · {before} → {after} tokens", vars)
}

function CompactLine({ part }: { part: ToolPart }) {
  const a = part.args as Compacted
  const row = (
    <span className="flex items-center gap-2 text-xs text-muted-foreground">
      {a.kind === "notice" ? <WarningCircle className="size-3.5 shrink-0" /> : a.kind === "fallback" ? <Swap className="size-3.5" /> : <ArrowsInLineVertical className="size-3.5" />}
      {compactText(a)}
    </span>
  )
  if (!a.summary) return row
  return (
    <details>
      <summary className="cursor-pointer list-none">{row}</summary>
      <Markdown text={a.summary} className="mt-2 rounded-xl bg-muted/50 p-3" />
    </details>
  )
}

/** The edits are on disk already, so the review's one action is to undo some of them. */
const REVERT: Partial<FileChangesLabels> = {
  discard: t("Close"),
  apply: t("Revert marked"),
  applying: t("Reverting…"),
  applyingStatus: (kept, total) => t("Reverting {n} of {total} changes", { n: total - kept, total }),
  summary: (kept, total) => (kept === total ? t(total === 1 ? "{n} change, kept" : "{n} changes, all kept", { n: total }) : t("Reverting {n} of {total} changes", { n: total - kept, total })),
}

function EditLine({ part, turn }: { part: ToolPart; turn: Part[] }) {
  const files = filesOf(part)
  const status = String(part.args.__status)
  const reverted = Boolean(part.args.__reverted)
  const struck = status === "error" || status === "stopped" || reverted
  const note = reverted ? t("Reverted") : status === "error" ? String(part.result ?? "").split(/\.\s/)[0] : status === "running" ? t("Proposed") : status === "stopped" ? t("Stopped") : null
  const review = applied(part) ? reviewOf(turn) : files
  const [open, setOpen] = React.useState(false)
  const [busy, setBusy] = React.useState(false)
  const [problem, setProblem] = React.useState<string | null>(null)
  const count = (f: FileChange, t: "add" | "remove") => f.hunks.reduce((n, h) => n + h.lines.filter((l) => l.type === t).length, 0)
  const apply = (keep: Record<string, string[]>) => {
    const drop = review.flatMap((f) => f.hunks.filter((h) => !keep[f.id]?.includes(h.id)).map((h) => h.id))
    if (!applied(part) || !drop.length) return setOpen(false)
    if (getState().running) return setProblem(t("Wait for the run to finish before reverting."))
    setBusy(true)
    actions.revertEdits(drop).then(
      (failed) => (failed.length ? setProblem(failed.map((f) => f.error).join("; ")) : setOpen(false)),
      (e) => setProblem(String(e)),
    ).finally(() => setBusy(false))
  }
  return (
    <>
      <button
        type="button"
        onClick={() => (setProblem(null), setOpen(true))}
        className="group flex items-center gap-3 rounded-xl bg-surface/60 px-3.5 py-2.5 text-start text-sm transition-colors hover:bg-surface"
      >
        <GitDiff className="size-4 text-muted-foreground" />
        <span className="flex min-w-0 flex-wrap gap-x-4 gap-y-1">
          {files.map((f) => (
            <span key={f.id} className="flex items-center gap-1.5 font-mono text-[0.8125rem]">
              <span className={struck ? "text-muted-foreground line-through" : undefined}>{f.path.split("/").pop()}</span>
              <span className="text-positive">+{count(f, "add")}</span>
              <span className="text-negative">−{count(f, "remove")}</span>
            </span>
          ))}
        </span>
        <span className="ms-auto flex items-center gap-1 text-muted-foreground group-hover:text-foreground">
          {note && <span className={status === "error" && !reverted ? "me-2 truncate text-negative" : "me-2"}>{note}</span>}
          {t("Review")} <CaretRight className="size-3.5" />
        </span>
      </button>
      <Sheet open={open} onOpenChange={setOpen} side="right" title={t("Changes")} description={applied(part) ? t("This turn's edits, already in your files. Mark what you want undone, then revert it.") : note ?? ""} labels={ui.modal} className="w-[min(56rem,calc(100vw-1rem))]">
        {problem && <p className="mx-4 mb-2 rounded-xl bg-negative/10 px-3 py-2 text-sm text-negative">{problem}</p>}
        <FileChanges key={String(open)} data={review} defaultSelectedId={files[0]?.id} view="split" applying={busy} inPlace onApply={applied(part) ? apply : undefined} onDiscard={() => setOpen(false)} labels={{ ...ui.fileChanges, ...REVERT }} />
      </Sheet>
    </>
  )
}

/* ---------------- approval: what will run, in full, and three answers ---------------- */

/** What "Always" adds (core perm.rs `suggest`), in words. */
function alwaysGrants(rule: string): string {
  const command = /^bash\((.+) \*\)$/.exec(rule)?.[1]
  if (command) return t("“Always” allows every command that starts with {command} until this session ends. Other commands on the same line, and writing to a file with >, need their own permission.", { command })
  const site = /^web_fetch\((.+)\/\*\)$/.exec(rule)?.[1]
  if (site) return t("“Always” allows every page on {site} until this session ends.", { site })
  return t("“Always” allows every use of {tool} until this session ends.", { tool: rule })
}

function ApprovalBar({ ask, cwd, onDecide, onSave, tone }: { onSave: (rule: string, here: boolean) => void; ask: { tool: string; arg: string; reason: string; rule: string }; cwd?: string; onDecide: (d: "allow" | "always" | "deny") => void; tone: string }) {
  const ref = React.useRef<HTMLDivElement>(null)
  useFocusBack(ref)
  React.useEffect(() => {
    if (!ref.current || reduceMotion()) return
    const a = animate(ref.current, { opacity: [0, 1], y: [16, 0], duration: 480, ease: "out(3)" })
    return () => void a.revert()
  }, [])
  const place = useApprovalKeys(Boolean(ask.rule), onDecide)
  const verb: Record<string, string> = { bash: t("Run"), edit: t("Edit"), write: t("Write"), web_fetch: t("Fetch"), web_search: t("Search the web for") }
  const hint = (page: string, composer?: string) => (place === "page" ? <Kbd className="text-current">{page}</Kbd> : place === "empty-composer" && composer ? <KeyCombo keys={composer} labels={ui.keys} className="[&_kbd]:text-current" /> : null)
  return (
    <div ref={ref} role="alertdialog" aria-label={t("Approval needed")} className="flex flex-col gap-2.5 rounded-2xl bg-surface-raised p-3">
      <div className="flex min-w-0 items-center gap-3 px-1">
        <Orb state="listening" tone={tone} />
        <span className="min-w-0 truncate text-sm">
          {verb[ask.tool] ?? plainName(ask.tool)} <span className="text-xs text-muted-foreground">{t("in {place}", { place: cwd ?? t("project") })} · {MODES[ask.reason.replace(/ mode$/, "") as Mode]?.label ?? ask.reason}</span>
        </span>
      </div>
      {ask.arg && (
        // Eight lines, then it scrolls: everything being approved can be read here.
        <pre tabIndex={0} dir="ltr" aria-label={t("What it wants to run")} className="max-h-[11.5rem] overflow-y-auto rounded-xl bg-surface-inset px-3 py-2.5 font-mono text-[0.8125rem] leading-5 [overflow-wrap:anywhere] whitespace-pre-wrap">{ask.arg}</pre>
      )}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2 px-1">
        <p className="min-w-0 flex-[1_1_14rem] text-xs text-muted-foreground [overflow-wrap:anywhere]">{ask.rule && alwaysGrants(ask.rule)}</p>
        <div className="ms-auto flex items-center gap-1">
          <Button variant="quiet" size="sm" onClick={() => onDecide("deny")}>{t("Deny")} {hint("N", "esc")}</Button>
          {ask.rule && <Button variant="secondary" size="sm" onClick={() => onDecide("always")}>{t("Always")} {hint("A")}</Button>}
          {ask.rule && (
            <DropdownMenu>
              <DropdownMenuTrigger render={<IconButton icon={CaretDown} iconWeight="bold" label={t("Always, also in later sessions")} />} />
              <DropdownMenuContent align="end" className="w-72">
                <DropdownMenuGroup>
                  <DropdownMenuLabel>{t("Always allow {rule}", { rule: ask.rule })}</DropdownMenuLabel>
                  <DropdownMenuItem onClick={() => onDecide("always")}>{t("In this session")}</DropdownMenuItem>
                  <DropdownMenuItem onClick={() => onSave(ask.rule, true)}>{t("In this project, from now on")}</DropdownMenuItem>
                  <DropdownMenuItem onClick={() => onSave(ask.rule, false)}>{t("In all projects, from now on")}</DropdownMenuItem>
                </DropdownMenuGroup>
              </DropdownMenuContent>
            </DropdownMenu>
          )}
          <Button variant="primary" size="sm" onClick={() => onDecide("allow")}>{t("Allow")} {hint("Y", "mod+enter")}</Button>
        </div>
      </div>
    </div>
  )
}

/* ---------------- ask_user: the question, its options, or your own words ---------------- */

function QuestionCard({ q, tone }: { q: { question: string; options: string[]; seq?: number }; tone: string }) {
  const [text, setText] = React.useState("")
  const ready = q.seq != null
  const ref = React.useRef<HTMLDivElement>(null)
  useFocusBack(ref)
  return (
    <div ref={ref} role="alertdialog" aria-label={t("The agent has a question")} className="flex flex-col gap-3 rounded-2xl bg-surface-raised p-4">
      <p className="flex items-start gap-3 text-sm text-foreground">
        <Orb state="listening" tone={tone} />
        <span className="min-w-0">{q.question}</span>
      </p>
      {q.options.length > 0 && (
        <div className="flex flex-wrap gap-2 ps-8">
          {q.options.map((o) => (
            <Button key={o} variant="secondary" size="sm" disabled={!ready} onClick={() => actions.answer(o)}>{o}</Button>
          ))}
        </div>
      )}
      <form className="flex gap-2 ps-8" onSubmit={(e) => (e.preventDefault(), text.trim() && actions.answer(text.trim()))}>
        <input
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={t("Or answer in your own words")}
          className="min-w-0 flex-1 rounded-lg bg-surface px-3 py-1.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-brand"
        />
        <Button variant="primary" size="sm" type="submit" disabled={!ready || !text.trim()}>{t("Answer")}</Button>
        <Button variant="quiet" size="sm" type="button" disabled={!ready} onClick={() => actions.answer(null)}>{t("Skip")}</Button>
      </form>
    </div>
  )
}
