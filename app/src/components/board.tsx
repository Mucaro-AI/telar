// The board: every live session of this window and every worktree left on disk, as cards.
// Arena runs (one task on several models, each in its own worktree) sit side by side, and
// picking one applies its changes and deletes the others.
import * as React from "react"
import { CheckCircle, Clock, Warning, WarningCircle } from "@phosphor-icons/react"
import { actions, useSession, type Msg, type Slice, type Worktree, type WorktreeStat } from "@/lib/session"
import { Sheet } from "@/components/ui/modal-sheet"
import { Button } from "@/components/ui/action-button"
import { StatusPill, Tag } from "@/components/ui/status-pill"
import { t, ui } from "@/lib/i18n"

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

export function Board({ open, onOpenChange, flash }: { open: boolean; onOpenChange: (o: boolean) => void; flash: (text: string) => void }) {
  const s = useSession()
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
    if (!open) return
    actions.worktrees().then((d) => {
      setDisk(d)
      setStats(Object.fromEntries(d.flatMap((x) => (x.stat ? [[x.worktree.id, x.stat]] : []))))
    }, () => setDisk([]))
  }, [open, settled])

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

  const groups = new Map<string, Card[]>()
  for (const c of cards) groups.set(c.worktree?.arena ?? "", [...(groups.get(c.worktree?.arena ?? "") ?? []), c])
  const arenas = [...groups].filter(([k]) => k)

  const card = (c: Card, group: Card[] | null) => {
    const st = c.worktree ? stats[c.id] : undefined
    const p = PILL[c.status]
    const idle = c.status !== "working" && c.status !== "waiting"
    return (
      <div key={c.id} className="flex min-w-0 flex-col gap-2 rounded-2xl bg-surface p-3 text-sm">
        <div className="flex items-center gap-2">
          <StatusPill tone={p.tone} icon={p.icon} size="sm">{p.label}</StatusPill>
          <Tag className="min-w-0 truncate" title={c.model}>{modelName(c.model)}</Tag>
          {st && <span className="ms-auto shrink-0 font-mono text-xs"><span className="text-positive">+{st.added}</span> <span className="text-negative">-{st.removed}</span></span>}
        </div>
        {!group && <p className="line-clamp-1 font-medium">{c.title || t("New session")}</p>}
        <p className="line-clamp-3 min-h-[3lh] text-xs text-muted-foreground">{c.last || (c.worktree ? c.worktree.path : "")}</p>
        <div className="flex flex-wrap gap-1.5">
          <Button size="sm" variant="quiet" onClick={() => (onOpenChange(false), c.id === s.id || actions.open(c.id))}>{t("Open")}</Button>
          {c.live && !idle && <Button size="sm" variant="quiet" onClick={() => actions.stopSession(c.id)}>{t("Stop")}</Button>}
          {c.worktree && idle && (
            <>
              <Button size="sm" variant="primary" disabled={busy != null || !st?.files} onClick={() => close(c, true, group?.filter((o) => o.id !== c.id) ?? [])}>
                {group ? t("Pick this one") : t("Apply")}
              </Button>
              <Button size="sm" variant={confirm === c.id ? "danger" : "quiet"} disabled={busy != null} onClick={() => (confirm === c.id ? close(c, false) : setConfirm(c.id))}>
                {confirm === c.id ? t("Delete its changes?") : t("Trash")}
              </Button>
            </>
          )}
        </div>
      </div>
    )
  }

  return (
    <Sheet open={open} onOpenChange={onOpenChange} side="right" title={t("Board")} description={t("Sessions running side by side. Worktree sessions work on their own copy of the project until you apply them.")} labels={ui.modal} className="w-[min(60rem,calc(100vw-1rem))]">
      <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-auto px-4 pb-4">
        <ArenaForm models={s.models.map((m) => ({ spec: m.spec, name: m.name, free: m.free }))} current={s.model} onStarted={() => flash(t("Arena started. Cards appear as the models begin."))} onError={flash} />
        {arenas.map(([id, cs]) => (
          <section key={id} className="flex flex-col gap-2">
            <h3 className="px-1 text-xs font-medium text-muted-foreground">{t("Arena")} · <span className="text-foreground">{cs[0].title}</span></h3>
            <div className="grid gap-2" style={{ gridTemplateColumns: `repeat(${Math.min(cs.length, 4)}, minmax(0, 1fr))` }}>{cs.map((c) => card(c, cs))}</div>
          </section>
        ))}
        <section className="flex flex-col gap-2">
          <h3 className="px-1 text-xs font-medium text-muted-foreground">{t("Sessions")}</h3>
          {groups.get("")?.length ? <div className="grid grid-cols-2 gap-2">{groups.get("")!.map((c) => card(c, null))}</div> : <p className="px-1 text-xs text-muted-foreground">{t("No live sessions. Sessions you start keep running here when you switch to another.")}</p>}
        </section>
      </div>
    </Sheet>
  )
}

function ArenaForm({ models, current, onStarted, onError }: { models: { spec: string; name: string; free: boolean }[]; current: string; onStarted: () => void; onError: (e: string) => void }) {
  const [task, setTask] = React.useState("")
  const [picked, setPicked] = React.useState<string[]>(() => (current ? [current] : []))
  const [busy, setBusy] = React.useState(false)
  const toggle = (spec: string) => setPicked((p) => (p.includes(spec) ? p.filter((x) => x !== spec) : p.length < 4 ? [...p, spec] : p))
  const ok = task.trim() && picked.length >= 2
  const start = () => {
    setBusy(true)
    actions.arena(task.trim(), picked).then(() => (setTask(""), onStarted()), (e) => onError(String(e))).finally(() => setBusy(false))
  }
  // Free models first: an arena multiplies the cost of one run.
  const list = [...models].sort((a, b) => Number(b.free) - Number(a.free))
  return (
    <section className="flex flex-col gap-2 rounded-2xl bg-surface-inset p-3">
      <h3 className="text-sm font-medium">{t("Arena")}</h3>
      <p className="text-xs text-muted-foreground">{t("One task on 2 to 4 models at once, each in its own git worktree. Compare, then pick the one to keep.")}</p>
      <textarea value={task} onChange={(e) => setTask(e.target.value)} rows={2} placeholder={t("Describe a task")} className="resize-none rounded-xl bg-surface px-3 py-2 text-sm outline-none placeholder:text-muted-foreground" />
      <div className="flex max-h-28 flex-wrap gap-1.5 overflow-auto">
        {list.map((m) => (
          <button key={m.spec} type="button" onClick={() => toggle(m.spec)} aria-pressed={picked.includes(m.spec)} className={`rounded-full px-2.5 py-1 text-xs transition-colors ${picked.includes(m.spec) ? "bg-brand text-brand-foreground" : "bg-surface text-muted-foreground hover:text-foreground"}`}>
            {m.name}
          </button>
        ))}
      </div>
      <div className="flex items-center gap-2">
        <span className="text-xs text-muted-foreground">{t("{n} of 4 picked", { n: picked.length })}</span>
        <Button size="sm" variant="primary" className="ms-auto" disabled={!ok || busy} onClick={start}>{t("Start arena")}</Button>
      </div>
    </section>
  )
}
