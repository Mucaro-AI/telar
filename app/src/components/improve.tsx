// Searches for better instructions (core/src/evolve.rs): what is in use, how each search
// went, and the test tasks they work with. A change is used only after it was read here.
import * as React from "react"
import { CheckCircle, FolderOpen, Flask, ListChecks, Plus, Sparkle, Trash, Warning } from "@phosphor-icons/react"
import { actions, useSession, type EvolvePage, type EvolveRun, type EvolveStart } from "@/lib/session"
import { diffLines } from "@/lib/diff"
import { Button, IconButton } from "@/components/ui/action-button"
import { FileChanges } from "@/components/ui/file-changes"
import { ProgressBar } from "@/components/ui/progress-bar"
import { StatusPill } from "@/components/ui/status-pill"
import { field, Group, Loading, Nothing, Page, Problem, Row, Section, Select, type PageProps } from "@/components/page"
import { t, ui } from "@/lib/i18n"

type Tab = "results" | "tasks"
/** As `telar evolve run` has them. */
const DEFAULTS = { rounds: 2, runs: 2, finals: 3, budget: 1 }
/** Half of the test tasks are held out, and one on a side proves nothing. */
const ENOUGH = 4

const money = (n: number) => `$${n.toFixed(2)}`
const modelName = (spec: string) => spec.split("/").pop() ?? spec
/** The verdict on the best change. */
const verdictOf = (r: EvolveRun) => r.verdicts.find((v) => v.tree === r.best)

export function Improve({ flash, ...page }: PageProps & { flash: (text: string) => void }) {
  const [x, setX] = React.useState<EvolvePage | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  const [tab, setTab] = React.useState<Tab>("results")
  /** The form is open, filled in from an earlier search or with the usual values. */
  const [form, setForm] = React.useState<EvolveStart | null>(null)
  const [busy, setBusy] = React.useState(false)
  const load = () => actions.evolvePage().then((p) => (setX(p), setProblem(null)), (e) => setProblem(String(e)))
  React.useEffect(() => void load(), [])
  const running = !!x?.runs.some((r) => r.running)
  React.useEffect(() => {
    if (!running) return
    const timer = setInterval(() => void load(), 2000)
    return () => clearInterval(timer)
  }, [running])
  const act = (p: Promise<unknown>, done: string) => {
    setBusy(true)
    p.then(() => (flash(done), load()), (e) => flash(String(e))).finally(() => setBusy(false))
  }
  const start = (s: EvolveStart) => {
    setBusy(true)
    actions.evolveStart(s).then(() => (setForm(null), setTab("results"), load()), (e) => flash(String(e))).finally(() => setBusy(false))
  }
  const enough = (x?.tasks.length ?? 0) >= ENOUGH
  const open = (from?: EvolveRun) => {
    setTab("results")
    setForm(
      from
        ? { id: from.id, tasks: from.tasks, holdout: from.holdout, model: from.model, editor: from.editor, rounds: from.rounds, runs: from.runs, finals: from.finals, budget: from.spent >= from.budget - 0.005 ? from.budget + 1 : from.budget }
        : { id: null, tasks: null, holdout: null, model: "", editor: null, ...DEFAULTS },
    )
  }
  const applied = Object.entries(x?.applied ?? {})

  return (
    <Page
      {...page}
      title={t("Improve")}
      description={t("Telar tries changes to the agent's instructions on test tasks and keeps what measurably helps. You read a change before it is used.")}
      action={!form && !!x?.runs.length && !running && <Button variant="secondary" size="md" icon={Plus} iconWeight="bold" onClick={() => open()}>{t("New search")}</Button>}
      tabs={[
        { id: "results", label: t("Results") },
        { id: "tasks", label: t("Test tasks"), count: x?.tasks.length },
      ]}
      tab={tab}
      onTab={setTab}
    >
      {problem && <Problem>{problem}</Problem>}
      {!x && !problem && <Loading />}
      {x?.sandbox && <Problem>{t("This needs the sandbox, so that the agent can't read the answers: {why}", { why: x.sandbox })}</Problem>}

      {x && tab === "results" && (
        <>
          {form && <Form key={form.tasks} start={form} own={x.tasks.length} busy={busy} onStart={start} onCancel={() => setForm(null)} />}
          {x.can_undo && (
            <Section title={t("In use")} hint={applied.length ? t("New sessions in every project get these instructions, after your own.") : t("A change that only took instructions away.")} action={<Button variant="secondary" disabled={busy} onClick={() => act(actions.evolveUndo(), t("Taken out. New sessions no longer get it."))}>{t("Take out")}</Button>}>
              {applied.length > 0 && <Group>{applied.map(([path, text]) => <File key={path} path={path} text={text} />)}</Group>}
            </Section>
          )}
          {x.runs.map((r) => (
            <Search key={r.run.id} {...r} busy={busy} inUse={x.can_undo}
              onStop={() => act(actions.evolveStop(r.run.id), t("Stopped. You can go on with it later."))}
              onGoOn={form || running ? undefined : () => open(r.run)}
              onApply={() => act(actions.evolveApply(r.run.id), t("In use for new sessions."))}
            />
          ))}
          {!x.runs.length && !form && (
            <Nothing
              icon={Sparkle}
              title={t("Nothing tried yet")}
              description={enough
                ? t("A search runs your test tasks many times, writes changes from what went wrong, and checks the best one on tasks it never saw.")
                : t("It needs at least {n} test tasks. Make them from sessions whose result a command can check.", { n: ENOUGH })}
              action={enough ? { label: t("New search"), icon: Plus, iconWeight: "bold", onClick: () => open() } : { label: t("Test tasks"), onClick: () => setTab("tasks") }}
              secondaryAction={enough ? undefined : { label: t("Use a folder of tasks"), icon: FolderOpen, onClick: () => open() }}
            />
          )}
        </>
      )}

      {x && tab === "tasks" && <Tasks tasks={x.tasks} busy={busy} act={act} />}
    </Page>
  )
}

function File({ path, text }: { path: string; text: string }) {
  return (
    <Row mono title={path} below={
      <pre className="max-h-72 overflow-auto rounded-xl bg-surface-inset p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap">{text.trim()}</pre>
    } />
  )
}

/** One search: how it stands or ended, in words first and figures after. */
function Search({ run: r, running, better, in_use: used, busy, inUse, onStop, onGoOn, onApply }: { run: EvolveRun; running: boolean; better: boolean | null; in_use: boolean; busy: boolean; inUse: boolean; onStop: () => void; onGoOn?: () => void; onApply: () => void }) {
  const [changes, setChanges] = React.useState<[string, string, string][] | null>(null)
  const [failed, setFailed] = React.useState<string | null>(null)
  const v = verdictOf(r)
  const tried = r.trees.slice(1)
  const step = {
    baseline: t("Measuring how it does today"),
    propose: t("Writing change {n} of {of}", { n: tried.length + 1, of: r.rounds }),
    probe: t("Trying change {n} of {of}", { n: tried.length, of: r.rounds }),
    decide: t("Checking the best change on tasks it never saw"),
    finished: t("Finished"),
  }[r.step]
  const title = running ? step : better ? t("Found a change that helps") : v ? (v.versus.success < 0 ? t("The best change solved less on tasks it never saw") : t("The best change made no clear difference")) : r.step === "finished" ? t("No change did better") : t("Not finished")
  const cost = (c: number) => (Math.abs(c - 1) < 0.005 ? t("Costs the same") : c < 1 ? t("Costs {n}% less", { n: Math.round((1 - c) * 100) }) : t("Costs {n}% more", { n: Math.round((c - 1) * 100) }))
  const read = () => (changes ? setChanges(null) : actions.evolveChanges(r.id).then((c) => (setChanges(c), setFailed(null)), (e) => setFailed(String(e))))
  return (
    <section aria-label={title} className="flex flex-col gap-4 rounded-2xl bg-surface p-5 text-sm">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-60 flex-1 flex-col gap-0.5">
          <h2 className="flex items-center gap-2 text-[0.9375rem] font-medium">
            {better && !running && <CheckCircle weight="fill" aria-hidden="true" className="size-4.5 text-positive" />}
            {title}
          </h2>
          <p className="text-[0.8125rem] text-muted-foreground tabular-nums">
            {[new Date(r.started * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" }), modelName(r.model), t("{n} test tasks, {held} held out", { n: r.search.length + r.held.length, held: r.held.length }), t("{spent} of {budget} spent", { spent: money(r.spent), budget: money(r.budget) })].join(" · ")}
          </p>
        </div>
        {running ? <Button variant="secondary" disabled={busy} onClick={onStop}>{t("Stop")}</Button> : r.step !== "finished" && onGoOn && <Button variant="secondary" onClick={onGoOn}>{t("Go on")}</Button>}
      </div>

      {running && r.of > 0 && (
        <div className="flex items-center gap-3">
          <ProgressBar className="flex-1" size="sm" value={r.done} max={r.of} label={step} valueText={t("{n} of {of} attempts", { n: r.done, of: r.of })} />
          <span className="text-xs text-muted-foreground tabular-nums">{t("{n} of {of} attempts", { n: r.done, of: r.of })}</span>
        </div>
      )}
      {!running && r.error && <p className="flex items-start gap-2 text-[0.8125rem] text-muted-foreground"><Warning weight="fill" aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-warning" /><span className="min-w-0 [overflow-wrap:anywhere]">{r.error.startsWith("the budget of") ? t("It reached the limit. You can go on with a higher one.") : r.error}</span></p>}

      {v && !running && (
        <dl className="grid gap-3 [grid-template-columns:repeat(auto-fit,minmax(min(14rem,100%),1fr))]">
          {[
            [t("Solved"), `${v.versus.after[0]}/${v.versus.after[1]}`, t("{n} without the change", { n: `${v.versus.before[0]}/${v.versus.before[1]}` })],
            [t("Cost of an attempt"), cost(v.versus.cost), v.versus.cost_p > v.chance ? t("may be chance") : t("more than chance explains")],
          ].map(([name, value, note]) => (
            <div key={name} className="flex flex-col gap-0.5 rounded-xl bg-surface-inset px-4 py-3">
              <dt className="text-xs text-muted-foreground">{name}</dt>
              <dd className="text-lg leading-snug font-medium tabular-nums">{value}</dd>
              <dd className="text-xs text-muted-foreground tabular-nums">{note}</dd>
            </div>
          ))}
        </dl>
      )}

      {tried.length > 0 && (
        <ol className="flex flex-col gap-2.5">
          {tried.map((c, i) => (
            <li key={i} className="flex items-start gap-3">
              <StatusPill tone={c.kept ? "positive" : "neutral"} size="sm" className="min-w-19 shrink-0 justify-center">{!c.versus ? t("Trying") : c.kept ? t("Kept") : t("Dropped")}</StatusPill>
              <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                <span className="text-pretty [overflow-wrap:anywhere]">{c.why || t("Change {n}", { n: i + 1 })}</span>
                {c.versus && <span className="text-xs text-muted-foreground tabular-nums">{t("Solved {after}, before {before}", { after: `${c.versus.after[0]}/${c.versus.after[1]}`, before: `${c.versus.before[0]}/${c.versus.before[1]}` })} · {cost(c.versus.cost)}</span>}
              </span>
            </li>
          ))}
        </ol>
      )}

      {r.best > 0 && !running && (
        <div className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="secondary" aria-expanded={!!changes} onClick={() => void read()}>{changes ? t("Hide the change") : t("Read the change")}</Button>
            {/* Its text becomes instructions, so it is on screen before it can be used. */}
            {used ? <StatusPill tone="positive" icon={CheckCircle}>{t("In use")}</StatusPill> : better && changes && <Button variant="primary" disabled={busy} onClick={onApply}>{inUse ? t("Use it instead") : t("Use it")}</Button>}
          </div>
          {failed && <Problem>{failed}</Problem>}
          {changes?.map(([path, old, now]) => (
            <div key={path} className="flex flex-col gap-1.5">
              <h3 className="font-mono text-[0.8125rem] [overflow-wrap:anywhere]">{path}</h3>
              <FileChanges readOnly labels={ui.fileChanges} data={[{ id: path, path, status: !old ? "added" : !now ? "deleted" : "modified", hunks: [{ id: "1", oldStart: 1, newStart: 1, lines: diffLines(old ? old.trimEnd().split("\n") : [], now ? now.trimEnd().split("\n") : []) }] }]} />
            </div>
          ))}
        </div>
      )}
    </section>
  )
}

function Form({ start, own, busy, onStart, onCancel }: { start: EvolveStart; own: number; busy: boolean; onStart: (s: EvolveStart) => void; onCancel: () => void }) {
  const s = useSession()
  const id = React.useId()
  const [f, setF] = React.useState<EvolveStart>(() => ({ ...start, model: start.model || (s.model?.startsWith("acp/") ? "" : s.model) || "" }))
  const [budget, setBudget] = React.useState(String(start.budget))
  const models = s.models.filter((m) => !m.spec.startsWith("acp/"))
  const dollars = Number(budget.replace(",", "."))
  const ok = !!f.model && dollars > 0 && (f.tasks !== null || own >= ENOUGH)
  const folder = () => actions.folder().then((p) => p && setF((f) => ({ ...f, tasks: p, holdout: null })), () => {})
  return (
    <section aria-labelledby={id} className="flex flex-col gap-4 rounded-2xl bg-surface p-5 text-sm">
      <div className="flex flex-col gap-0.5">
        <h2 id={id} className="text-[0.9375rem] font-medium">{start.id ? t("Go on with this search") : t("New search")}</h2>
        <p className="max-w-[65ch] text-[0.8125rem] text-pretty text-muted-foreground">{t("It works through the tasks many times, which takes a while and goes on when Telar is closed. It stops at the limit you set.")}</p>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <span className="flex min-w-44 flex-1 flex-col gap-0.5">
          <span className="font-medium">{t("Tasks")}</span>
          <span className="text-[0.8125rem] text-muted-foreground [overflow-wrap:anywhere]">{f.tasks ?? (own >= ENOUGH ? t("Your {n} test tasks", { n: own }) : t("You have {n} test tasks; at least {min} are needed, or a folder of tasks.", { n: own, min: ENOUGH }))}</span>
        </span>
        {/* Another folder or model would be another search. */}
        {!start.id && <span className="flex gap-1.5">
          {f.tasks !== null && own >= ENOUGH && <Button variant="quiet" onClick={() => setF({ ...f, tasks: null, holdout: null })}>{t("Use mine")}</Button>}
          <Button variant="secondary" icon={FolderOpen} onClick={() => void folder()}>{t("Choose a folder")}</Button>
        </span>}
      </div>
      <label className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <span className="font-medium">{t("Model")}</span>
        <Select value={f.model} disabled={!!start.id} onChange={(e) => setF({ ...f, model: e.target.value })}>
          {!models.some((m) => m.spec === f.model) && <option value={f.model}>{f.model || t("Pick a model")}</option>}
          {models.map((m) => <option key={m.spec} value={m.spec}>{m.name}{m.free ? ` · ${t("free")}` : ""}</option>)}
        </Select>
      </label>
      <label className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <span className="flex min-w-44 flex-1 flex-col gap-0.5">
          <span className="font-medium">{t("Stop at")}</span>
          <span className="text-[0.8125rem] text-muted-foreground">{t("Dollars for the whole search. Models without a known price count as free.")}</span>
        </span>
        <span className="flex items-center gap-1.5 text-muted-foreground">$<input inputMode="decimal" value={budget} onChange={(e) => setBudget(e.target.value)} className={`${field} w-24 text-end text-foreground tabular-nums`} /></span>
      </label>
      <div className="flex justify-end gap-2">
        <Button size="md" variant="quiet" disabled={busy} onClick={onCancel}>{t("Cancel")}</Button>
        <Button size="md" variant="primary" disabled={!ok} loading={busy} onClick={() => onStart({ ...f, budget: dollars })}>{start.id ? t("Go on") : t("Start")}</Button>
      </div>
    </section>
  )
}

function Tasks({ tasks, busy, act }: { tasks: EvolvePage["tasks"]; busy: boolean; act: (p: Promise<unknown>, done: string) => void }) {
  const s = useSession()
  const [session, setSession] = React.useState("")
  const [check, setCheck] = React.useState("")
  const [confirm, setConfirm] = React.useState<string | null>(null)
  const make = () => act(actions.evolveTask(session, check.trim()).then(() => (setSession(""), setCheck(""))), t("Made a test task from it."))
  return (
    <>
      <Section title={t("Make one from a session")} hint={t("It keeps your first message and a copy of the project as it was before the agent changed anything. The command decides whether the task is solved.")}>
        <Group>
          <Row label title={t("Session")}>
            <Select value={session} onChange={(e) => setSession(e.target.value)}>
              <option value="">{t("Pick a session")}</option>
              {s.sessions.map((r) => <option key={r.id} value={r.id}>{r.title}</option>)}
            </Select>
          </Row>
          <Row label title={t("Solved when this succeeds")} hint={t("Run in the project folder, for example npm test")}>
            <input value={check} onChange={(e) => setCheck(e.target.value)} spellCheck={false} placeholder="npm test" className={`${field} w-56 font-mono text-[0.8125rem]`} />
          </Row>
          <div role="listitem" className="flex justify-end bg-surface px-4 py-3">
            <Button variant="primary" disabled={!session || !check.trim() || busy} onClick={make}>{t("Make the task")}</Button>
          </div>
        </Group>
      </Section>
      {tasks.length ? (
        <Section title={t("Your test tasks")} hint={t("Half of them are held out: only the final check sees those.")}>
          <Group>
            {tasks.map((x) => (
              <Row key={x.name} icon={Flask} title={x.name} hint={<><span className="line-clamp-2">{x.prompt}</span><span className="font-mono text-xs">{x.check}</span></>}>
                {confirm === x.name
                  ? <Button variant="danger" autoFocus onBlur={() => setConfirm(null)} onClick={() => (setConfirm(null), act(actions.evolveTaskRemove(x.name), t("Deleted the task.")))}>{t("Delete it?")}</Button>
                  : <IconButton icon={Trash} label={t("Delete {name}", { name: x.name })} onClick={() => setConfirm(x.name)} />}
              </Row>
            ))}
          </Group>
        </Section>
      ) : (
        <Nothing icon={ListChecks} title={t("No test tasks yet")} description={t("Good ones are pieces of your own work that took the agent some effort, with a check that fails before and passes after.")} />
      )}
    </>
  )
}
