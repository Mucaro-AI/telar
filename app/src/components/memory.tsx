// What carries over between sessions: the agent's memory, skills it proposed (which load
// only once accepted here or with `telar curator`), recipes and their schedules.
import * as React from "react"
import { BookOpen, Brain, CalendarBlank, Lightbulb, X } from "@phosphor-icons/react"
import { actions, type MemoryPage } from "@/lib/session"
import { Button, IconButton } from "@/components/ui/action-button"
import { FileChanges } from "@/components/ui/file-changes"
import { Tag } from "@/components/ui/status-pill"
import { field, Group, Loading, Nothing, Page, Problem, Row, Section, type PageProps } from "@/components/page"
import { diffHunks } from "@/lib/diff"
import { t, ui } from "@/lib/i18n"

type Tab = "memory" | "skills" | "recipes" | "schedules"
type Proposal = MemoryPage["proposals"][number]

/** The installed skill that a proposal repeats, and what adding it would change there. */
function Repeats({ p }: { p: Proposal }) {
  const old = [p.replaces.project, p.replaces.user].flatMap((o) => (o ? [o] : []))
  const { like } = p
  return (
    <>
      {like && (
        <p className="text-[0.8125rem] text-pretty [overflow-wrap:anywhere]">
          {like.same_name
            ? t("A skill called {name} is installed already, in {path}. Where you add this one, it takes the place of that one.", { name: like.name, path: like.path })
            : t("Resembles {name}, which is installed already, in {path}. Every skill makes each request longer, so one of them may be enough.", { name: like.name, path: like.path })}
        </p>
      )}
      {old.map((o) => {
        const hunks = diffHunks(o.text, p.text)
        return (
          <details key={o.path} open className="text-[0.8125rem]">
            <summary className="w-fit cursor-pointer rounded-sm [overflow-wrap:anywhere] text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-brand">{t("What would change in {path}", { path: o.path })}</summary>
            <div tabIndex={0} role="group" aria-label={t("What would change in {path}", { path: o.path })} className="mt-2 max-h-96 overflow-auto rounded-xl outline-none focus-visible:ring-2 focus-visible:ring-brand">
              {hunks.length ? <FileChanges readOnly data={[{ id: o.path, path: "SKILL.md", status: "modified", hunks }]} labels={ui.fileChanges} /> : <p className="text-muted-foreground">{t("Nothing: the text is the same.")}</p>}
            </div>
          </details>
        )
      })}
    </>
  )
}

export function Memory({ onDraft, flash, ...page }: PageProps & { /** Puts a text in the composer and goes there. */ onDraft: (text: string) => void; flash: (text: string) => void }) {
  const [m, setM] = React.useState<MemoryPage | null>(null)
  const [tab, setTab] = React.useState<Tab>("memory")
  const [params, setParams] = React.useState<Record<string, Record<string, string>>>({})
  const [confirm, setConfirm] = React.useState<string | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  const [starting, setStarting] = React.useState(false)
  const load = () => void actions.memoryPage().then((x) => (setM(x), setProblem(null)), (e) => setProblem(String(e)))
  React.useEffect(load, [])
  const act = (p: Promise<unknown>, done?: string) => p.then(() => (done && flash(done), load()), (e) => (flash(String(e)), load()))

  const memory = (scope: "project" | "user", title: string, none: string) => (
    <Section title={title}>
      {m![scope].entries.length ? (
        <Group>
          {m![scope].entries.map((e) => (
            <div key={e} role="listitem" className="flex items-start gap-3 bg-surface py-2 ps-4 pe-2 text-sm">
              <span className="min-w-0 flex-1 py-1 leading-relaxed [overflow-wrap:anywhere]">{e}</span>
              <IconButton icon={X} iconWeight="bold" label={t("Forget")} onClick={() => act(actions.forgetMemory(scope, e))} />
            </div>
          ))}
        </Group>
      ) : <p className="rounded-2xl bg-surface px-4 py-3.5 text-sm text-muted-foreground">{none}</p>}
    </Section>
  )

  const run = (name: string, keys: string[]) => {
    const given = params[name] ?? {}
    setStarting(true)
    actions.runRecipe(name, keys.filter((k) => given[k]?.trim()).map((k) => `${k}=${given[k].trim()}`)).then(page.onClose, (e) => flash(String(e))).finally(() => setStarting(false))
  }

  return (
    <Page
      {...page}
      title={t("Memory")}
      description={t("What carries over from one session to the next.")}
      tabs={[
        { id: "memory", label: t("Remembered"), count: m ? m.project.entries.length + m.user.entries.length : 0 },
        { id: "skills", label: t("Proposed skills"), count: m?.proposals.length, alert: !!m?.proposals.length },
        { id: "recipes", label: t("Recipes"), count: m?.recipes.length },
        { id: "schedules", label: t("Schedules"), count: m?.schedules.length },
      ]}
      tab={tab}
      onTab={setTab}
    >
      {problem && <Problem>{problem}</Problem>}
      {!m && !problem && <Loading />}

      {m && tab === "memory" && (m.project.entries.length + m.user.entries.length ? (
        <>
          <p className="-mb-3 text-[0.8125rem] text-muted-foreground">{t("The agent saves preferences and project facts here as you work. New sessions read them.")}</p>
          {memory("project", t("This project"), t("Nothing about this project yet."))}
          {memory("user", t("All projects"), t("Nothing for all projects yet."))}
        </>
      ) : (
        <Nothing icon={Brain} title={t("Nothing remembered yet")} description={t("The agent saves preferences and project facts here as you work. New sessions read them.")}
          action={{ label: t("Tell it something"), onClick: () => onDraft(t("Remember that ")) }} />
      ))}

      {m && tab === "skills" && (m.proposals.length ? (
        <Section hint={t("Instructions the agent wrote after a task that took trial and error. It uses none of them until you add it.")}>
          <Group>
            {m.proposals.map((p) => (
              <Row
                key={p.name}
                mono
                title={p.name}
                hint={p.description}
                below={
                  <>
                    <Repeats p={p} />
                    <details className="text-[0.8125rem]">
                      <summary className="w-fit cursor-pointer rounded-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-brand">{t("Read it before adding: it becomes instructions for later sessions")}</summary>
                      <pre className="mt-2 max-h-72 overflow-auto rounded-xl bg-surface-inset p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap">{p.instructions}</pre>
                    </details>
                    <div className="flex flex-wrap gap-1.5">
                      <Button variant="primary" onClick={() => act(actions.acceptSkill(p, false), t("Added {name} to {project}.", { name: p.name, project: p.project.split("/").pop() ?? "" }))}>{t(p.replaces.project ? "Replace in this project" : "Add to this project")}</Button>
                      <Button variant="secondary" onClick={() => act(actions.acceptSkill(p, true), t("Added {name} for all projects.", { name: p.name }))}>{t(p.replaces.user ? "Replace for all projects" : "Add for all projects")}</Button>
                      <Button variant="quiet" onClick={() => act(actions.rejectSkill(p.name))}>{t("Discard")}</Button>
                    </div>
                  </>
                }
              />
            ))}
          </Group>
        </Section>
      ) : (
        <Nothing icon={Lightbulb} title={t("No proposals")} description={t("After a task that took trial and error, the agent may propose a skill. It uses none of them until you add it.")} />
      ))}

      {m && tab === "recipes" && (m.recipes.length ? (
        <Section hint={t("Saved runs: a prompt with its own model, mode and values to fill in.")}>
          <Group>
            {m.recipes.map((r) => {
              const keys = Object.keys(r.params)
              const missing = keys.some((k) => !r.params[k] && !params[r.name]?.[k]?.trim())
              return (
                <Row
                  key={r.name}
                  mono
                  title={r.name}
                  hint={<span className={r.ok ? "" : "text-negative"}>{r.description}</span>}
                  below={keys.length > 0 && (
                    <div className="grid gap-3 [grid-template-columns:repeat(auto-fill,minmax(min(12rem,100%),1fr))]">
                      {keys.map((k) => (
                        <label key={k} className="flex flex-col gap-1 text-xs text-muted-foreground">
                          {k}
                          <input placeholder={r.params[k] || t("Needed")} value={params[r.name]?.[k] ?? ""} onChange={(e) => setParams((p) => ({ ...p, [r.name]: { ...p[r.name], [k]: e.target.value } }))} className={`${field} text-foreground`} />
                        </label>
                      ))}
                    </div>
                  )}
                >
                  {r.model && <Tag>{r.model.split("/").pop()}</Tag>}
                  <Button variant="secondary" disabled={!r.ok || missing || starting} onClick={() => run(r.name, keys)}>{t("Run")}</Button>
                </Row>
              )
            })}
          </Group>
        </Section>
      ) : (
        <Nothing icon={BookOpen} title={t("No recipes yet")} description={t("A recipe is a run you want to repeat: a prompt in .telar/recipes/<name>.toml, with its own model, mode and values if you like.")}
          action={{ label: t("Write one with the agent"), onClick: () => onDraft(t("Write a recipe in .telar/recipes/<name>.toml, with the keys description and prompt, and a [params] table for the values that change, that ")) }} />
      ))}

      {m && tab === "schedules" && (m.schedules.length ? (
        <Section hint={t("Recipes that run at set times, also while the app is closed.")}>
          <Group>
            {m.schedules.map((s) => (
              <Row key={s.name} mono title={s.name} hint={t("{recipe} · {at} · next {next}", { recipe: s.recipe, at: s.at, next: s.next ?? "?" })}>
                <Button variant="secondary" onClick={() => act(actions.runSchedule(s.name), t("Started {name}. It appears in Recents when it begins.", { name: s.name }))}>{t("Run now")}</Button>
                <Button variant={confirm === s.name ? "danger" : "quiet"} onBlur={() => setConfirm(null)} onClick={() => (confirm === s.name ? (setConfirm(null), act(actions.removeSchedule(s.name))) : setConfirm(s.name))}>{confirm === s.name ? t("Remove the schedule?") : t("Remove")}</Button>
              </Row>
            ))}
          </Group>
        </Section>
      ) : (
        <Nothing icon={CalendarBlank} title={t("No schedules")} description={t("Run a recipe at set times, also while the app is closed: telar schedule add <name> --recipe <recipe> --at 'Mon..Fri 09:00'")} />
      ))}
    </Page>
  )
}
