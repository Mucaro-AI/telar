import * as React from "react"
import {
  ArchiveIcon,
  ArchiveRestoreIcon,
  BlocksIcon,
  BrainIcon,
  CheckIcon,
  ChevronRightIcon,
  ChevronsUpDownIcon,
  CpuIcon,
  EllipsisIcon,
  FolderIcon,
  FolderOpenIcon,
  KeyboardIcon,
  LayoutGridIcon,
  PencilIcon,
  PinIcon,
  PinOffIcon,
  PlugIcon,
  PlusIcon,
  SearchIcon,
  Settings2Icon,
  SparklesIcon,
  Trash2Icon,
} from "lucide-react"

import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuAction,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarRail,
  SidebarTrigger,
  useSidebar,
} from "@/components/ui/sidebar"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { THEMES, swatch } from "@/lib/themes"
import { t, ui } from "@/lib/i18n"
import { KeyCombo } from "@/components/ui/key-hint"
import { actions, draftKey, getState } from "@/lib/session"
import { shell } from "@/lib/shell"
import { KEYS } from "@/lib/shortcuts"

export type SessionRow = {
  id: string
  title: string
  /** Its folder's name, when that isn't the open project. */
  project?: string
  state?: "running" | "waiting" | "idle"
  pinned?: boolean
  /** Its run ended in the background and it hasn't been opened since. */
  unread?: boolean
  updated?: number
}
/** Shows a passing message, with a way back when there is one. */
export type Flash = (text: string, undo?: () => void) => void

// Claude-Desktop-style: one quiet column, plain text rows, collapses to an icon rail (⌘B).
export function AppSidebar({
  sessions,
  activeId,
  onNew,
  onSearch,
  theme,
  onTheme,
  onSelect,
  connected,
  localModels,
  onSettings,
  page,
  onPage,
  onModels,
  onShortcuts,
  cwd,
  hasMore,
  flash,
  live = 0,
}: {
  sessions: SessionRow[]
  activeId: string
  onNew: () => void
  onSearch: () => void
  theme: string
  onTheme: (t: string) => void
  onSelect: (id: string) => void
  connected: Record<string, string | null>
  localModels: number
  onSettings: (tab?: "providers") => void
  /** The page shown in place of the session. */
  page: string | null
  onPage: (page: "board" | "installed" | "memory" | "improve") => void
  onModels: () => void
  onShortcuts: () => void
  cwd: string
  hasMore: boolean
  flash: Flash
  /** Sessions working or waiting in this window, shown on the Board item. */
  live?: number
}) {
  const providers = [connected.openrouter && "OpenRouter", connected.cloudflare && "Cloudflare", connected.anthropic && "Anthropic", localModels > 0 && "Ollama"].filter(Boolean) as string[]
  const { setOpenMobile } = useSidebar()
  // On a narrow window the sidebar covers the page, so choosing something closes it.
  const go = (fn: () => void) => () => (setOpenMobile(false), fn())
  const nav = [
    { id: "board", title: t("Board"), icon: LayoutGridIcon, onClick: () => onPage("board"), count: live },
    { id: "installed", title: t("Skills & hooks"), icon: BlocksIcon, onClick: () => onPage("installed") },
    { id: "memory", title: t("Memory"), icon: BrainIcon, onClick: () => onPage("memory") },
    { id: "improve", title: t("Improve"), icon: SparklesIcon, onClick: () => onPage("improve") },
    { id: "models", title: t("Models"), icon: CpuIcon, onClick: onModels },
  ]
  return (
    <Sidebar collapsible="icon" className="border-none">
      <SidebarHeader className="flex-row items-center gap-2 px-3 pt-3 group-data-[collapsible=icon]:px-2">
        <span className="flex items-center gap-2 group-data-[collapsible=icon]:hidden">
          <LoomMark />
          <span className="text-[15px] font-semibold tracking-tight">Telar</span>
        </span>
        <SidebarTrigger aria-label={t("Fold or open the sidebar")} className="ms-auto text-muted-foreground group-data-[collapsible=icon]:ms-0" />
      </SidebarHeader>

      <SidebarContent>
        <SidebarGroup>
          <SidebarMenu>
            <SidebarMenuItem>
              <SidebarMenuButton tooltip={t("New session")} onClick={go(onNew)} className="font-medium">
                <span className="flex size-5 items-center justify-center rounded-full bg-brand text-brand-foreground">
                  <PlusIcon className="size-3.5" />
                </span>
                <span>{t("New session")}</span>
              </SidebarMenuButton>
            </SidebarMenuItem>
            <SidebarMenuItem>
              <SidebarMenuButton tooltip={t("Search")} onClick={go(onSearch)}>
                <SearchIcon />
                <span>{t("Search")}</span>
                <KeyCombo keys={KEYS.palette} labels={ui.keys} className="ms-auto" />
              </SidebarMenuButton>
            </SidebarMenuItem>
            <Projects cwd={cwd} go={go} flash={flash} />
            {nav.map((n) => (
              <SidebarMenuItem key={n.title}>
                <SidebarMenuButton tooltip={n.title} isActive={page === n.id} aria-current={page === n.id ? "page" : undefined} onClick={go(n.onClick)}>
                  <n.icon />
                  <span>{n.title}</span>
                  {!!n.count && <span className="ms-auto rounded-full bg-brand/15 px-1.5 text-[0.6875rem] font-medium text-foreground">{n.count}</span>}
                </SidebarMenuButton>
              </SidebarMenuItem>
            ))}
          </SidebarMenu>
        </SidebarGroup>

        {/* Session lists are text-only, so they leave the icon rail entirely. */}
        <Sessions rows={sessions} activeId={activeId} hasMore={hasMore} onSelect={(id) => go(() => onSelect(id))()} flash={flash} />
      </SidebarContent>

      <SidebarFooter className="pb-3">
        <SidebarMenu>
          <SidebarMenuItem>
            <DropdownMenu>
              <DropdownMenuTrigger render={<SidebarMenuButton size="lg" isActive={page === "settings"} tooltip={t("Providers and settings")} />}>
                <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-surface-raised text-xs font-medium">
                  <PlugIcon className="size-4" />
                </span>
                <span className="grid flex-1 text-start leading-tight">
                  <span className="truncate text-sm">{providers.length ? t(providers.length === 1 ? "{n} provider" : "{n} providers", { n: providers.length }) : t("No provider")}</span>
                  <span className="flex items-center gap-1.5 truncate text-xs text-muted-foreground">
                    <span className={providers.length ? "size-1.5 rounded-full bg-positive" : "size-1.5 rounded-full bg-warning"} aria-hidden="true" />
                    {providers.join(" · ") || t("Connect one to start")}
                  </span>
                </span>
                <ChevronsUpDownIcon className="ms-auto size-4 text-muted-foreground" />
              </DropdownMenuTrigger>
              <DropdownMenuContent side="top" align="start" className="w-64">
                <DropdownMenuGroup>
                  <DropdownMenuLabel>{t("Providers")}</DropdownMenuLabel>
                  <DropdownMenuItem onClick={go(() => onSettings("providers"))}>OpenRouter <DropdownMenuShortcut>{t(connected.openrouter ? "connected" : "connect")}</DropdownMenuShortcut></DropdownMenuItem>
                  <DropdownMenuItem onClick={go(() => onSettings("providers"))}>Cloudflare AI Gateway <DropdownMenuShortcut>{t(connected.cloudflare ? "connected" : "connect")}</DropdownMenuShortcut></DropdownMenuItem>
                  <DropdownMenuItem onClick={go(() => onSettings("providers"))}>Anthropic <DropdownMenuShortcut>{t(connected.anthropic ? "connected" : "connect")}</DropdownMenuShortcut></DropdownMenuItem>
                  <DropdownMenuItem disabled>Ollama <DropdownMenuShortcut>{localModels ? t(localModels === 1 ? "{n} model" : "{n} models", { n: localModels }) : t("not running")}</DropdownMenuShortcut></DropdownMenuItem>
                </DropdownMenuGroup>
                <DropdownMenuSeparator />
                <DropdownMenuGroup>
                  {/* ~40 themes: a submenu in groups, scrolling, and it stays open so you can click through them. */}
                  <DropdownMenuSub>
                    <DropdownMenuSubTrigger>
                      <span className="size-3 rounded-full" style={{ background: swatch(THEMES.find((x) => x.id === theme) ?? THEMES[0]) }} aria-hidden="true" />
                      {t("Theme")}
                      <span className="ms-auto ps-3 text-xs text-muted-foreground">{(THEMES.find((x) => x.id === theme) ?? THEMES[0]).name}</span>
                    </DropdownMenuSubTrigger>
                    <DropdownMenuSubContent className="max-h-[min(70vh,34rem)] w-60 overflow-y-auto">
                      <DropdownMenuRadioGroup value={theme} onValueChange={(v) => onTheme(String(v))}>
                        {(["Telar", "Palettes", "Editors"] as const).map((g) => (
                          <DropdownMenuGroup key={g}>
                            <DropdownMenuLabel>{g}</DropdownMenuLabel>
                            {THEMES.filter((x) => x.group === g).map((x) => (
                              <DropdownMenuRadioItem key={x.id} value={x.id} closeOnClick={false}>
                                <span className="size-3 shrink-0 rounded-full" style={{ background: swatch(x), boxShadow: `inset 0 0 0 1.5px ${x.bg ?? "#0c0e1c"}` }} aria-hidden="true" />
                                {x.name}
                              </DropdownMenuRadioItem>
                            ))}
                          </DropdownMenuGroup>
                        ))}
                      </DropdownMenuRadioGroup>
                    </DropdownMenuSubContent>
                  </DropdownMenuSub>
                </DropdownMenuGroup>
                <DropdownMenuSeparator />
                <DropdownMenuGroup>
                  <DropdownMenuItem onClick={go(() => onSettings())}><Settings2Icon /> {t("Settings")} <KeyCombo keys={KEYS.settings} labels={ui.keys} className="ms-auto" /></DropdownMenuItem>
                  <DropdownMenuItem onClick={go(onShortcuts)}><KeyboardIcon /> {t("Keyboard shortcuts")} <KeyCombo keys={KEYS.shortcuts} labels={ui.keys} className="ms-auto" /></DropdownMenuItem>
                </DropdownMenuGroup>
              </DropdownMenuContent>
            </DropdownMenu>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarFooter>
      <SidebarRail />
    </Sidebar>
  )
}

/** Folders used before; choosing one starts a new session there. */
function Projects({ cwd, go, flash }: { cwd: string; go: (fn: () => void) => () => void; flash: Flash }) {
  const [folders, setFolders] = React.useState<string[]>([])
  const open = (p: Promise<unknown>) => p.catch((e) => flash(String(e)))
  return (
    <SidebarMenuItem>
      <DropdownMenu onOpenChange={(o) => o && shell.projects().then(setFolders, () => setFolders([]))}>
        <DropdownMenuTrigger render={<SidebarMenuButton tooltip={t("Projects")} />}>
          <FolderIcon />
          <span>{t("Projects")}</span>
          <ChevronRightIcon className="ms-auto text-muted-foreground" />
        </DropdownMenuTrigger>
        <DropdownMenuContent side="right" align="start" className="w-72">
          {folders.length > 0 && (
            <DropdownMenuGroup>
              <DropdownMenuLabel>{t("New session in")}</DropdownMenuLabel>
              {folders.map((f) => (
                <DropdownMenuItem key={f} onClick={go(() => open(actions.openProject(f)))}>
                  <span className="grid min-w-0 flex-1 leading-tight" title={f}>
                    <span className="truncate">{f.split("/").filter(Boolean).pop() ?? f}</span>
                    <span className="truncate text-xs text-muted-foreground">{f}</span>
                  </span>
                  {f === cwd && <CheckIcon aria-label={t("Open now")} />}
                </DropdownMenuItem>
              ))}
            </DropdownMenuGroup>
          )}
          {folders.length > 0 && <DropdownMenuSeparator />}
          <DropdownMenuItem onClick={go(() => open(actions.pickFolder()))}><FolderOpenIcon /> {t("Choose another folder…")}</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </SidebarMenuItem>
  )
}

const DAY = 86_400_000

/** Pinned first, then by the day each was last used. */
function byDate(rows: SessionRow[]) {
  const today = new Date().setHours(0, 0, 0, 0)
  const groups: [string, (r: SessionRow) => boolean][] = [
    [t("Pinned"), (r) => Boolean(r.pinned)],
    [t("Today"), (r) => (r.updated ?? today) >= today],
    [t("Yesterday"), (r) => r.updated! >= today - DAY],
    [t("Previous 7 days"), (r) => r.updated! >= today - 7 * DAY],
    [t("Previous 30 days"), (r) => r.updated! >= today - 30 * DAY],
    [t("Older"), () => true],
  ]
  const out: { label: string; rows: SessionRow[] }[] = groups.map(([label]) => ({ label, rows: [] }))
  for (const r of rows) out[groups.findIndex(([, has]) => has(r))].rows.push(r)
  return out.filter((g) => g.rows.length)
}

const rowEls = () => [...document.querySelectorAll<HTMLElement>("[data-row]")]
const focusRow = (id?: string) => requestAnimationFrame(() => rowEls().find((e) => e.dataset.row === id)?.focus())
/** Which row takes the focus when this one leaves the list. */
const beside = (id: string) => {
  const ids = rowEls().map((e) => e.dataset.row!)
  const i = ids.indexOf(id)
  return ids[i + 1] ?? ids[i - 1]
}

function Sessions({ rows, activeId, hasMore, onSelect, flash }: { rows: SessionRow[]; activeId: string; hasMore: boolean; onSelect: (id: string) => void; flash: Flash }) {
  const [menu, setMenu] = React.useState<string | null>(null)
  const [renaming, setRenaming] = React.useState<string | null>(null)
  const [focused, setFocused] = React.useState<string | null>(null)
  const [archived, setArchived] = React.useState<SessionRow[] | null>(null)

  const loadArchived = () => shell.archived().then(setArchived, (e) => flash(String(e)))
  const settle = () => Promise.all([archived && loadArchived(), actions.refreshSessions()])
  const act = (p: Promise<unknown>, done?: () => void) => p.then(() => (done?.(), settle()), (e) => flash(String(e)))
  const archive = (r: SessionRow, on: boolean) => {
    const next = beside(r.id)
    act(shell.archive(r.id, on), () => {
      // Open, it would stay in the list. If it is live it goes on in the background.
      if (on && r.id === draftKey(getState())) actions.reset()
      flash(t(on ? "Archived “{title}”" : "Back in the list: “{title}”", { title: r.title }), () => act(shell.archive(r.id, !on)))
    }).then(() => focusRow(next))
  }
  const remove = (r: SessionRow) => {
    const next = beside(r.id)
    const drop = shell.remove(r.id).then((ids) => {
      flash(t("Deleted “{title}”", { title: r.title }), () => act(shell.restore(ids)))
      return actions.dropSessions(ids)
    })
    act(drop).then(() => focusRow(next))
  }
  const rename = (r: SessionRow, title: string | null) => {
    setRenaming(null)
    // The field is gone; the row takes the focus back once it is there again.
    focusRow(r.id)
    if (title != null && title !== r.title) act(shell.rename(r.id, title))
  }

  // The list is one Tab stop: the arrows move inside it.
  const all = [...rows, ...(archived ?? [])]
  const stop = [focused, activeId].find((id) => all.some((r) => r.id === id)) ?? all[0]?.id
  const onKeyDown = (e: React.KeyboardEvent) => {
    const at = (e.target as HTMLElement).dataset.row
    if (!at) return
    if (e.key === "F2") return (e.preventDefault(), setRenaming(at))
    if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) return (e.preventDefault(), setMenu(at))
    if (e.altKey || !["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) return
    const els = rowEls()
    const i = els.indexOf(e.target as HTMLElement)
    const to = e.key === "Home" ? 0 : e.key === "End" ? els.length - 1 : i + (e.key === "ArrowDown" ? 1 : -1)
    if (!els[to]) return
    e.preventDefault()
    els[to].focus()
  }

  const row = (r: SessionRow, old = false) => {
    const busy = r.state === "running" || r.state === "waiting"
    const item = (icon: React.ReactNode, label: string, onClick: () => void) => <DropdownMenuItem onClick={onClick}>{icon} {label}</DropdownMenuItem>
    return (
      <SidebarMenuItem key={r.id} onContextMenu={(e) => (e.preventDefault(), setMenu(r.id))} onFocus={() => setFocused(r.id)}>
        {renaming === r.id ? (
          <RenameField title={r.title} onDone={(title) => rename(r, title)} />
        ) : (
          <>
            <SidebarMenuButton data-row={r.id} tabIndex={r.id === stop ? 0 : -1} isActive={r.id === activeId} aria-current={r.id === activeId ? "page" : undefined} onClick={() => onSelect(r.id)} className="h-auto min-h-8 py-1.5">
              <span className="grid min-w-0 flex-1 leading-tight">
                <span className={r.unread ? "truncate font-medium text-foreground" : "truncate"}>{r.title}</span>
                {r.project && <span className="truncate text-xs text-muted-foreground">{r.project}</span>}
              </span>
              {r.state === "running" && <span className="size-1.5 shrink-0 animate-pulse rounded-full bg-brand" role="img" aria-label={t("Running")} title={t("Running")} />}
              {r.state === "waiting" && <span className="size-1.5 shrink-0 rounded-full bg-warning" role="img" aria-label={t("Waiting for you")} title={t("Waiting for you")} />}
              {r.unread && !busy && <span className="size-2 shrink-0 rounded-full bg-positive" role="img" aria-label={t("Finished since you last looked")} title={t("Finished since you last looked")} />}
            </SidebarMenuButton>
            <DropdownMenu open={menu === r.id} onOpenChange={(o) => setMenu(o ? r.id : null)}>
              <DropdownMenuTrigger render={<SidebarMenuAction showOnHover tabIndex={r.id === stop ? 0 : -1} aria-label={t("Actions for {title}", { title: r.title })} />}>
                <EllipsisIcon />
              </DropdownMenuTrigger>
              <DropdownMenuContent side="bottom" align="end" className="w-52" finalFocus={() => document.querySelector<HTMLElement>(`[data-row="${r.id}"], [data-rename]`)}>
                {item(<PencilIcon />, t("Rename"), () => setRenaming(r.id))}
                {!old && item(r.pinned ? <PinOffIcon /> : <PinIcon />, t(r.pinned ? "Unpin" : "Pin"), () => act(shell.pin(r.id, !r.pinned)))}
                {item(old ? <ArchiveRestoreIcon /> : <ArchiveIcon />, t(old ? "Back to the list" : "Archive"), () => archive(r, !old))}
                <DropdownMenuSeparator />
                <DropdownMenuItem variant="destructive" disabled={busy} onClick={() => remove(r)}>
                  <Trash2Icon /> {t(busy ? "Stop it before deleting" : "Delete")}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </>
        )}
      </SidebarMenuItem>
    )
  }

  // Session lists are text-only, so they leave the icon rail entirely.
  return (
    <div onKeyDown={onKeyDown} className="group-data-[collapsible=icon]:hidden">
      {byDate(rows).map((g) => (
        <SidebarGroup key={g.label}>
          <SidebarGroupLabel className="text-muted-foreground">{g.label}</SidebarGroupLabel>
          <SidebarMenu>{g.rows.map((r) => row(r))}</SidebarMenu>
        </SidebarGroup>
      ))}
      <SidebarGroup>
        <SidebarMenu>
          {hasMore && (
            <SidebarMenuItem>
              <SidebarMenuButton onClick={() => actions.showMore()} className="text-muted-foreground">{t("Show more")}</SidebarMenuButton>
            </SidebarMenuItem>
          )}
          <SidebarMenuItem>
            <SidebarMenuButton aria-expanded={archived != null} onClick={() => (archived ? setArchived(null) : loadArchived())} className="text-muted-foreground">
              <ChevronRightIcon className={archived ? "rotate-90" : undefined} />
              <span>{t("Archived")}</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
          {archived?.map((r) => row({ id: r.id, title: r.title, updated: r.updated }, true))}
          {archived?.length === 0 && <li className="px-2 py-1 text-xs text-muted-foreground">{t("Nothing archived.")}</li>}
        </SidebarMenu>
      </SidebarGroup>
    </div>
  )
}

function RenameField({ title, onDone }: { title: string; onDone: (title: string | null) => void }) {
  const [value, setValue] = React.useState(title)
  const done = React.useRef(false) // Enter also takes the focus away, which must not save twice
  const finish = (v: string | null) => {
    if (done.current) return
    done.current = true
    onDone(v)
  }
  return (
    <input
      data-rename
      autoFocus
      aria-label={t("Session title")}
      placeholder={t("Empty: its first message")}
      value={value}
      onFocus={(e) => e.target.select()}
      onChange={(e) => setValue(e.target.value)}
      onBlur={() => finish(value.trim())}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.nativeEvent.isComposing) finish(value.trim())
        if (e.key === "Escape") finish(null)
      }}
      className="h-8 w-full rounded-md bg-surface-inset px-2 text-sm text-foreground outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-brand"
    />
  )
}

function LoomMark() {
  return (
    <svg width="18" height="18" viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M4 2v16M10 2v16M16 2v16" style={{ stroke: "var(--aura-2)" }} strokeWidth="1.8" strokeLinecap="round" />
      <path d="M2 7h16M2 13h16" style={{ stroke: "var(--aura-3)" }} strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  )
}
