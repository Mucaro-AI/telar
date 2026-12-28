// What carries over between sessions: the agent's memory, skills it proposed (which load
// only once accepted here or with `telar curator`), recipes and their schedules.
import * as React from "react"
import { X } from "@phosphor-icons/react"
import { actions, type MemoryPage } from "@/lib/session"
import { Sheet } from "@/components/ui/modal-sheet"
import { Button } from "@/components/ui/action-button"
import { Tag } from "@/components/ui/status-pill"
import { t, ui } from "@/lib/i18n"

const head = "px-1 text-xs font-medium text-muted-foreground"
const row = "flex flex-col gap-2 rounded-xl bg-surface/60 px-3 py-2 text-sm"

export function Memory({ open, onOpenChange, flash }: { open: boolean; onOpenChange: (o: boolean) => void; flash: (text: string) => void }) {
  const [m, setM] = React.useState<MemoryPage | null>(null)
  const [params, setParams] = React.useState<Record<string, Record<string, string>>>({})
  const [confirm, setConfirm] = React.useState<string | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  const [starting, setStarting] = React.useState(false)
  const [tick, setTick] = React.useState(0)
  React.useEffect(() => {
    if (open) actions.memoryPage().then((x) => (setM(x), setProblem(null)), (e) => setProblem(String(e)))
  }, [open, tick])
  const act = (p: Promise<unknown>, done?: string) => p.then(() => (done && flash(done), setTick((n) => n + 1)), (e) => flash(String(e)))

  const memory = (scope: "project" | "user", title: string) => {
    const mem = m![scope]
    return (
      <div className="flex flex-col gap-1">
        <span className="px-1 text-xs text-muted-foreground">{title}</span>
        {mem.entries.length ? mem.entries.map((e) => (
          <div key={e} className="group flex items-start gap-2 rounded-xl bg-surface/60 px-3 py-2 text-sm">
            <span className="min-w-0 flex-1">{e}</span>
            <button type="button" aria-label={t("Forget")} title={t("Forget")} onClick={() => act(actions.forgetMemory(scope, e))} className="text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 hover:text-foreground focus-visible:opacity-100">
              <X className="size-3.5" />
            </button>
          </div>
        )) : <p className="px-1 text-xs text-muted-foreground">{t("Nothing yet.")}</p>}
      </div>
    )
  }

  const run = (name: string, keys: string[]) => {
    const given = params[name] ?? {}
    setStarting(true)
    actions.runRecipe(name, keys.filter((k) => given[k]?.trim()).map((k) => `${k}=${given[k].trim()}`)).then(() => onOpenChange(false), (e) => flash(String(e))).finally(() => setStarting(false))
  }

  return (
    <Sheet open={open} onOpenChange={onOpenChange} side="right" title={t("Memory")} description={t("What the agent remembers, skills it proposed, and saved runs")} labels={ui.modal} className="w-[min(44rem,calc(100vw-1rem))]">
      {problem && <p className="px-4 text-sm text-negative">{problem}</p>}
      {m && (
        <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-auto px-4 pb-4">
          <section className="flex flex-col gap-2">
            <h3 className={head}>{t("Memory")}</h3>
            <p className="px-1 text-xs text-muted-foreground">{t("The agent saves preferences and project facts here as you work. New sessions read them.")}</p>
            {memory("project", t("This project"))}
            {memory("user", t("All projects"))}
          </section>

          <section className="flex flex-col gap-1">
            <h3 className={head}>{t("Proposed skills")}</h3>
            {m.proposals.length ? m.proposals.map((p) => (
              <div key={p.name} className={row}>
                <div className="flex items-baseline gap-3">
                  <span className="shrink-0 font-mono text-[0.8125rem]">{p.name}</span>
                  <span className="min-w-0 truncate text-xs text-muted-foreground" title={p.description}>{p.description}</span>
                </div>
                <details className="text-xs">
                  <summary className="cursor-pointer text-muted-foreground">{t("Read it before adding: it becomes instructions for later sessions")}</summary>
                  <pre className="mt-2 max-h-60 overflow-auto rounded-lg bg-surface-inset p-2 font-mono whitespace-pre-wrap">{p.instructions}</pre>
                </details>
                <div className="flex flex-wrap gap-1.5">
                  <Button size="sm" variant="primary" onClick={() => act(actions.acceptSkill(p.name, false), t("Added {name} to {project}.", { name: p.name, project: p.project.split("/").pop() ?? "" }))}>{t("Add to this project")}</Button>
                  <Button size="sm" variant="quiet" onClick={() => act(actions.acceptSkill(p.name, true), t("Added {name} for all projects.", { name: p.name }))}>{t("Add for all projects")}</Button>
                  <Button size="sm" variant="quiet" onClick={() => act(actions.rejectSkill(p.name))}>{t("Discard")}</Button>
                </div>
              </div>
            )) : <p className="px-1 text-xs text-muted-foreground">{t("None. After a task that took trial and error, the agent may propose one; nothing it writes loads until you add it.")}</p>}
          </section>

          <section className="flex flex-col gap-1">
            <h3 className={head}>{t("Recipes")}</h3>
            {m.recipes.length ? m.recipes.map((r) => {
              const keys = Object.keys(r.params)
              const missing = keys.some((k) => !r.params[k] && !params[r.name]?.[k]?.trim())
              return (
                <div key={r.name} className={row}>
                  <div className="flex items-baseline gap-3">
                    <span className="shrink-0 font-mono text-[0.8125rem]">{r.name}</span>
                    <span className={`min-w-0 truncate text-xs ${r.ok ? "text-muted-foreground" : "text-negative"}`} title={r.description}>{r.description}</span>
                    {r.model && <Tag className="ms-auto shrink-0">{r.model.split("/").pop()}</Tag>}
                  </div>
                  {keys.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {keys.map((k) => (
                        <input key={k} aria-label={k} placeholder={r.params[k] ? `${k}: ${r.params[k]}` : k} value={params[r.name]?.[k] ?? ""} onChange={(e) => setParams((p) => ({ ...p, [r.name]: { ...p[r.name], [k]: e.target.value } }))} className="w-36 rounded-lg bg-surface-inset px-2 py-1 text-xs outline-none placeholder:text-muted-foreground" />
                      ))}
                    </div>
                  )}
                  <div>
                    <Button size="sm" variant="primary" disabled={!r.ok || missing || starting} onClick={() => run(r.name, keys)}>{t("Run")}</Button>
                  </div>
                </div>
              )
            }) : <p className="px-1 text-xs text-muted-foreground">{t("None. Save a run as .telar/recipes/<name>.toml with a prompt and optional model, mode and params.")}</p>}
          </section>

          <section className="flex flex-col gap-1">
            <h3 className={head}>{t("Schedules")}</h3>
            {m.schedules.length ? m.schedules.map((s) => (
              <div key={s.name} className={row}>
                <div className="flex items-baseline gap-3">
                  <span className="shrink-0 font-mono text-[0.8125rem]">{s.name}</span>
                  <span className="min-w-0 truncate text-xs text-muted-foreground">{t("{recipe} · {at} · next {next}", { recipe: s.recipe, at: s.at, next: s.next ?? "?" })}</span>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  <Button size="sm" variant="quiet" onClick={() => act(actions.runSchedule(s.name), t("Started {name}. It appears in Recents when it begins.", { name: s.name }))}>{t("Run now")}</Button>
                  <Button size="sm" variant={confirm === s.name ? "danger" : "quiet"} onClick={() => (confirm === s.name ? (setConfirm(null), act(actions.removeSchedule(s.name))) : setConfirm(s.name))}>{confirm === s.name ? t("Remove the schedule?") : t("Remove")}</Button>
                </div>
              </div>
            )) : <p className="px-1 text-xs text-muted-foreground">{t("None. Run a recipe on a schedule with telar schedule add <name> --recipe <recipe> --at 'Mon..Fri 09:00'.")}</p>}
          </section>
        </div>
      )}
    </Sheet>
  )
}
