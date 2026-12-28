// The board: every live session of this window and every worktree left on disk, as cards.
// Arena runs (one task on several models, each in its own worktree) sit side by side, and
// picking one applies its changes and deletes the others.
import * as React from "react"
import { CheckCircle, Clock, GitBranch, MagnifyingGlass, Plus, SquaresFour, Swap, Warning, WarningCircle, X } from "@phosphor-icons/react"
import { actions, useSession, type Msg, type Slice, type Worktree, type WorktreeStat } from "@/lib/session"
import { Button } from "@/components/ui/action-button"
import { field, Nothing, Page, Section, type PageProps } from "@/components/page"
import { StatusPill } from "@/components/ui/status-pill"
import { t } from "@/lib/i18n"

type Card = { id: string; title: string; model: string; last: string; status: "working" | "waiting" | "error" | "done" | "left"; worktree: Worktree | null; live: boolean }

const textOf = (m?: Msg) => m?.parts.map((p) => (p.type === "text" ? p.text : "")).join("").trim() ?? ""
const modelName = (spec: string) => spec.split("/").pop() ?? spec

function cardOf(sl: Slice): Card {
  const lastText = [...sl.messages].reverse().find((m) => m.role === "assistant" && textOf(m))
  const status = sl.permission || sl.question || sl.review ? "waiting" : sl.running ? "working" : sl.error ? "error" : "done"
  return { id: sl.id!, title: textOf(sl.messages.find((m) => m.role === "user")), model: sl.model, last: sl.error ?? textOf(lastText), status, worktree: sl.worktree, live: true }
}

const PILL = {
  working: { tone: "brand", icon: Clock, label: t("Working") },
  waiting: { tone: "warning", icon: Warning, label: t("Needs you") },
  error: { tone: "negative", icon: WarningCircle, label: t("Error") },
  done: { tone: "positive", icon: CheckCircle, label: t("Done") },
  left: { tone: "neutral", icon: Clock, label: t("From an earlier run") },
} as const

/** The columns, left to right by how soon they need you. */
const COLUMNS: { title: string; none: string; has: Card["status"][] }[] = [
  { title: t("Needs you"), none: t("Nothing waits for an answer."), has: ["waiting"] },
  { title: t("Working"), none: t("No agent is working."), has: ["working"] },
  { title: t("Finished"), none: t("Nothing finished yet."), has: ["done", "error", "left"] },
]

export function Board({ onNew, flash, ...page }: PageProps & { onNew: () => void; flash: (text: string) => void }) {
  const s = useSession()
  const [comparing, setComparing] = React.useState(false)
  const [disk, setDisk] = React.useState<{ worktree: Worktree; stat: WorktreeStat | null }[]>([])
  const [stats, setStats] = React.useState<Record<string, WorktreeStat>>({})
  const [busy, setBusy] = React.useState<string | null>(null)
  const [confirm, setConfirm] = React.useState<string | null>(null)

  const live: Slice[] = [...(s.id ? [s as Slice] : []), ...Object.values(s.bg)]
  const cards: Card[] = [
    ...live.map(cardOf),
    ...disk.filter((d) => !live.some((l) => l.id === d.worktree.id)).map((d) => ({ id: d.worktree.id, title: d.worktree.task, model: d.worktree.model, last: "", status: "left" as const, worktree: d.worktree, live: false })),
  ]
  // Worktree changes are read from disk when the board opens and whenever a session settles.
  const settled = live.map((l) => `${l.id}:${l.running}`).join()
  React.useEffect(() => {
    actions.worktrees().then((d) => {
      setDisk(d)
      setStats(Object.fromEntries(d.flatMap((x) => (x.stat ? [[x.worktree.id, x.stat]] : []))))
    }, () => setDisk([]))
  }, [settled])

  const close = async (c: Card, apply: boolean, others: Card[] = []) => {
    setBusy(c.id)
    try {
      const stat = await actions.closeWorktree(c.id, apply)
      for (const o of others) await actions.closeWorktree(o.id, false)
      setDisk((d) => d.filter((x) => x.worktree.id !== c.id && !others.some((o) => o.id === x.worktree.id)))
      flash(stat ? t(stat.files === 1 ? "Applied 1 file to {project}. It is not committed." : "Applied {n} files to {project}. They are not committed.", { n: stat.files, project: c.worktree?.repo.split("/").pop() ?? "" }) : t("Deleted the worktree and its branch."))
    } catch (e) {
      flash(String(e))
    } finally {
      setBusy(null)
      setConfirm(null)
    }
  }

  const single = cards.filter((c) => !c.worktree?.arena)
  const arenas = new Map<string, Card[]>()
  for (const c of cards) if (c.worktree?.arena) arenas.set(c.worktree.arena, [...(arenas.get(c.worktree.arena) ?? []), c])

  const card = (c: Card, group: Card[] | null) => {
    const st = c.worktree ? stats[c.id] : undefined
    const p = PILL[c.status]
    const idle = c.status !== "working" && c.status !== "waiting"
    return (
      <li key={c.id} className="flex min-w-0 flex-col gap-3 rounded-2xl bg-surface p-4 text-sm">
        <div className="flex min-h-6 flex-wrap items-center gap-2">
          <StatusPill tone={p.tone} icon={p.icon} size="sm">{p.label}</StatusPill>
          {st && <span className="ms-auto shrink-0 font-mono text-xs tabular-nums"><span className="text-positive">+{st.added}</span> <span className="text-negative">−{st.removed}</span></span>}
        </div>
        <div className="flex flex-1 flex-col gap-1">
          <h3 className="line-clamp-2 font-medium [overflow-wrap:anywhere]" title={c.model}>{group ? modelName(c.model) : c.title || t("New session")}</h3>
          {c.last && <p className={`text-[0.8125rem] [overflow-wrap:anywhere] text-muted-foreground ${group ? "line-clamp-5" : "line-clamp-2"}`}>{c.last}</p>}
        </div>
        <div className="flex min-w-0 items-center gap-3 text-xs text-muted-foreground">
          {!group && <span className="min-w-0 truncate" title={c.model}>{modelName(c.model)}</span>}
          {c.worktree && <span className="flex min-w-0 items-center gap-1" title={c.worktree.path}><GitBranch aria-hidden="true" className="size-3.5 shrink-0" /><span className="truncate">{c.worktree.branch}</span></span>}
        </div>
        <div className="-mb-1 flex flex-wrap gap-1.5">
          {c.worktree && idle && (
            <Button variant="primary" disabled={busy != null || !st?.files} onClick={() => close(c, true, group?.filter((o) => o.id !== c.id) ?? [])}>
              {group ? t("Pick this one") : t("Apply")}
            </Button>
          )}
          <Button variant="secondary" onClick={() => (page.onClose(), c.id === s.id || actions.open(c.id))}>{t("Open")}</Button>
          {c.live && !idle && <Button variant="quiet" onClick={() => actions.stopSession(c.id)}>{t("Stop")}</Button>}
          {c.worktree && idle && (
            <Button variant={confirm === c.id ? "danger" : "quiet"} disabled={busy != null} onBlur={() => setConfirm(null)} onClick={() => (confirm === c.id ? close(c, false) : setConfirm(c.id))}>
              {confirm === c.id ? t("Delete its changes?") : t("Trash")}
            </Button>
          )}
        </div>
      </li>
    )
  }

  return (
    <Page
      {...page}
      wide
      title={t("Board")}
      description={t("Sessions running side by side. Worktree sessions work on their own copy of the project until you apply them.")}
      action={!comparing && cards.length > 0 && <Button variant="secondary" size="md" icon={Swap} iconWeight="bold" onClick={() => setComparing(true)}>{t("Compare models")}</Button>}
    >
      {comparing && (
        <ArenaForm
          models={s.models.map((m) => ({ spec: m.spec, name: m.name, free: m.free }))}
          current={s.model}
          onStarted={() => (setComparing(false), flash(t("Comparison started. Cards appear as the models begin.")))}
          onCancel={() => setComparing(false)}
          onError={flash}
        />
      )}
      {[...arenas].map(([id, cs]) => (
        <Section key={id} title={cs[0].title} hint={t("The same task on {n} models. Pick one to apply its changes and delete the others.", { n: cs.length })}>
          <ul className="grid gap-3 [grid-template-columns:repeat(auto-fit,minmax(min(15rem,100%),1fr))]">{cs.map((c) => card(c, cs))}</ul>
        </Section>
      ))}
      {single.length > 0 ? (
        <div className="grid items-start gap-x-4 gap-y-8 @4xl/page:grid-cols-3">
          {COLUMNS.map(({ title, none, has }) => {
            const mine = single.filter((c) => has.includes(c.status))
            return (
              // Stacked in a narrow window, an empty column is only something to scroll past.
              <section key={title} className={`flex min-w-0 flex-col gap-3 ${mine.length ? "" : "hidden @4xl/page:flex"}`}>
                <h2 className="flex items-baseline gap-2 text-[0.9375rem] font-medium">{title} <span className="text-sm font-normal text-muted-foreground tabular-nums">{mine.length}</span></h2>
                {mine.length ? <ul className="grid gap-3 @lg/page:grid-cols-2 @4xl/page:grid-cols-1">{mine.map((c) => card(c, null))}</ul> : <p className="rounded-2xl bg-foreground/[0.03] px-4 py-6 text-center text-[0.8125rem] text-muted-foreground">{none}</p>}
              </section>
            )
          })}
        </div>
      ) : cards.length === 0 && !comparing && (
        <Nothing
          icon={SquaresFour}
          title={t("No sessions running")}
          description={t("Start a few at once and follow them here: what works, what waits for you and what is done. Or give one task to several models and keep the best result.")}
          action={{ label: t("New session"), icon: Plus, iconWeight: "bold", onClick: onNew }}
          secondaryAction={{ label: t("Compare models"), icon: Swap, iconWeight: "bold", onClick: () => setComparing(true) }}
        />
      )}
    </Page>
  )
}

/** More would be a wall of names; the search finds the rest. */
const SHOWN = 12

function ArenaForm({ models, current, onStarted, onCancel, onError }: { models: { spec: string; name: string; free: boolean }[]; current: string; onStarted: () => void; onCancel: () => void; onError: (e: string) => void }) {
  const id = React.useId()
  const [task, setTask] = React.useState("")
  const [picked, setPicked] = React.useState<string[]>(() => (current ? [current] : []))
  const [q, setQ] = React.useState("")
  const [busy, setBusy] = React.useState(false)
  const toggle = (spec: string) => setPicked((p) => (p.includes(spec) ? p.filter((x) => x !== spec) : p.length < 4 ? [...p, spec] : p))
  const ok = task.trim() && picked.length >= 2
  const start = () => {
    setBusy(true)
    actions.arena(task.trim(), picked).then(onStarted, (e) => onError(String(e))).finally(() => setBusy(false))
  }
  // Free models first: an arena multiplies the cost of one run.
  const found = models.filter((m) => !picked.includes(m.spec) && `${m.name} ${m.spec}`.toLowerCase().includes(q.trim().toLowerCase())).sort((a, b) => Number(b.free) - Number(a.free))
  const chip = "flex h-8 max-w-full items-center gap-1.5 rounded-full px-3 text-[0.8125rem] outline-none transition-colors focus-visible:ring-2 focus-visible:ring-brand"
  return (
    <section aria-labelledby={`${id}t`} className="flex flex-col gap-5 rounded-2xl bg-surface p-5">
      <div className="flex flex-col gap-0.5">
        <h2 id={`${id}t`} className="text-[0.9375rem] font-medium">{t("Compare models")}</h2>
        <p className="text-[0.8125rem] text-muted-foreground">{t("One task on 2 to 4 models at once, each in its own git worktree. Compare, then pick the one to keep.")}</p>
      </div>
      <label className="flex flex-col gap-1.5 text-sm">
        <span className="font-medium">{t("Task")}</span>
        <textarea autoFocus value={task} onChange={(e) => setTask(e.target.value)} rows={3} placeholder={t("Describe a task")} className={`${field} h-auto resize-none rounded-xl py-2.5`} />
      </label>
      <div className="flex flex-col gap-2 text-sm">
        <div className="flex items-baseline justify-between gap-3">
          <label htmlFor={`${id}q`} className="font-medium">{t("Models")}</label>
          <span role="status" className="text-xs text-muted-foreground tabular-nums">{t("{n} of 4 picked", { n: picked.length })}</span>
        </div>
        {picked.length > 0 && (
          <div className="flex flex-wrap gap-1.5">
            {picked.map((spec) => (
              <button key={spec} type="button" onClick={() => toggle(spec)} aria-label={t("Remove {name}", { name: models.find((m) => m.spec === spec)?.name ?? spec })} className={`${chip} bg-brand text-brand-foreground`}>
                <span className="truncate">{models.find((m) => m.spec === spec)?.name ?? spec}</span>
                <X weight="bold" aria-hidden="true" className="size-3 shrink-0" />
              </button>
            ))}
          </div>
        )}
        {models.length > SHOWN && (
          <div className="relative">
            <MagnifyingGlass aria-hidden="true" className="pointer-events-none absolute start-3 top-2.5 size-4 text-muted-foreground" />
            <input id={`${id}q`} type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder={t("Search {n}", { n: models.length })} className={`${field} w-full ps-9`} />
          </div>
        )}
        <div className="flex flex-wrap items-center gap-1.5">
          {found.slice(0, SHOWN).map((m) => (
            <button key={m.spec} type="button" disabled={picked.length === 4} onClick={() => toggle(m.spec)} title={m.spec} className={`${chip} bg-surface-inset text-muted-foreground enabled:hover:text-foreground disabled:opacity-50`}>
              <Plus weight="bold" aria-hidden="true" className="size-3 shrink-0" />
              <span className="truncate">{m.name}</span>
            </button>
          ))}
          {found.length > SHOWN && <span className="px-1 text-xs text-muted-foreground">{t("and {n} more", { n: found.length - SHOWN })}</span>}
          {!found.length && q.trim() && <span className="px-1 text-xs text-muted-foreground">{t("Nothing matches “{text}”.", { text: q.trim() })}</span>}
        </div>
      </div>
      <div className="flex items-center justify-end gap-2">
        <Button size="md" variant="quiet" disabled={busy} onClick={onCancel}>{t("Cancel")}</Button>
        <Button size="md" variant="primary" disabled={!ok} loading={busy} onClick={start}>{t("Start comparing")}</Button>
      </div>
    </section>
  )
}
