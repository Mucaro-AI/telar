// The agent's part of the settings page: settings.toml, edited one value at a time by the
// core, which keeps the file's comments. What the managed policy fixes is shown locked.
import * as React from "react"
import { invoke } from "@tauri-apps/api/core"
import { LockSimple, Plus, X } from "@phosphor-icons/react"
import { Button, IconButton } from "@/components/ui/action-button"
import { Switch } from "@/components/ui/choice-controls"
import { Confirm, type Question } from "@/components/confirm"
import { actions, type State } from "@/lib/session"
import { readable, shell, type List, type Rules, type Scalar, type SettingsFile, type SettingsPage } from "@/lib/shell"
import { t } from "@/lib/i18n"

const field = "min-w-0 rounded-lg bg-surface px-3 py-1.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-brand disabled:opacity-60"
const card = "rounded-xl bg-surface-raised px-4 py-3"
const base = (p: string) => p.split("/").filter(Boolean).pop() ?? p
const KINDS: [keyof Rules, string][] = [["allow", t("Runs without asking")], ["ask", t("Always asks")], ["deny", t("Never runs")]]

export function AgentSettings({ s, flash }: { s: State; flash: (text: string) => void }) {
  const [page, setPage] = React.useState<SettingsPage | null>(null)
  const [home, setHome] = React.useState("")
  const [problem, setProblem] = React.useState<string | null>(null)
  const [ask, setAsk] = React.useState<Question | null>(null)
  const load = () => actions.loadDefaults().then(setPage, (e) => setProblem(String(e)))
  React.useEffect(() => {
    load()
    invoke<string>("home_dir").then(setHome)
  }, [])
  // Read back after each change, so the page always shows what the file says.
  const run = (p: Promise<unknown>) => (setProblem(null), p.catch((e) => setProblem(String(e))).then(load))
  const set = (key: Scalar, value: string | number | boolean | null) => run(shell.set(key, value))

  if (!page) return problem && <p role="alert" className="text-xs text-negative">{problem}</p>
  const user = readable(page.user)
  if (!user)
    return (
      <section className="flex flex-col gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">{t("New sessions")}</h3>
        <div role="alert" className={`${card} flex flex-col gap-1.5`}>
          <p>{t("Your settings file has a mistake, so sessions can't start and nothing can be changed here. Fix it in an editor, then check again.")}</p>
          <code className="font-mono text-xs break-all whitespace-pre-wrap text-muted-foreground">{page.file}{"\n"}{(page.user as { error: string }).error}</code>
          <div><Button variant="secondary" size="sm" onClick={load}>{t("Check again")}</Button></div>
        </div>
      </section>
    )
  const project = readable(page.project)
  const managed = readable(page.managed)
  const fixedOn = managed?.sandbox.enabled === true
  const fixedOffline = managed?.sandbox.network === false
  const sandboxOn = fixedOn || user.sandbox.enabled === true
  const networkOn = !fixedOffline && user.sandbox.network === true

  /** Said under a control when the open project's own file has the last word. */
  const overridden = (v: unknown) => (v == null ? null : t("{project} sets its own: {value}", { project: base(page.folder), value: String(v) }))
  const modelSelect = (key: "model" | "small_model", title: string, none: string, hint: string) => (
    <Row title={title} hint={overridden(project?.[key]) ?? hint}>
      <select value={user[key] ?? ""} onChange={(e) => set(key, e.target.value || null)} className={`${field} w-56`}>
        <option value="">{none}</option>
        <Models s={s} also={user[key]} />
      </select>
    </Row>
  )
  // The home folder holds keys and logins, and everything above it holds the home folder.
  const wide = (dir: string) => home === dir || `${home}/`.startsWith(dir.endsWith("/") ? dir : `${dir}/`)
  const addFolder = async (key: "sandbox.writable" | "sandbox.readable") => {
    const dir = await invoke<string | null>("pick_folder")
    if (!dir) return
    const add = () => void run(shell.add(key, dir))
    const write = key === "sandbox.writable"
    if (!wide(dir)) return add()
    setAsk({
      title: t(write ? "Let commands change everything in {folder}?" : "Let commands read everything in {folder}?", { folder: dir }),
      body: t("That includes your own files, keys and logins, which is most of what the sandbox protects. A single folder inside it is safer."),
      yes: t("Add it anyway"),
      no: t("Don't add it"),
      onYes: add,
    })
  }
  const folders = (key: "sandbox.writable" | "sandbox.readable", title: string, list: string[] | null) => (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-3">
        <span className="text-sm">{title}</span>
        <Button variant="quiet" size="sm" icon={Plus} iconWeight="bold" onClick={() => addFolder(key)}>{t("Add folder")}</Button>
      </div>
      <Entries rows={list ?? []} none={t("None")} onRemove={(f) => run(shell.drop(key, f))} />
    </div>
  )

  return (
    <>
      <section className="flex flex-col gap-3">
        <div>
          <h3 className="text-xs font-medium text-muted-foreground">{t("New sessions")}</h3>
          <p className="text-xs text-muted-foreground">{t("Changes here and below apply to sessions you start from now on, not to open ones.")}</p>
        </div>
        {modelSelect("model", t("Model"), t("The last one you picked"), t("Each new session starts with it. The picker can still change one session."))}
        {modelSelect("small_model", t("Small model"), t("Same as the main model"), t("For summaries and other side work."))}
        <div className={`${card} flex flex-col gap-2`}>
          <Head title={t("Fallback models")} hint={overridden(project?.fallback?.join(", ")) ?? t("Tried in this order when the model can't answer.")} />
          <Entries rows={user.fallback ?? []} name={(spec) => s.models.find((m) => m.spec === spec)?.name ?? spec} onRemove={(m) => run(shell.drop("fallback", m))} />
          <select aria-label={t("Add a fallback model")} value="" onChange={(e) => e.target.value && run(shell.add("fallback", e.target.value))} className={field}>
            <option value="">{t("Add a fallback model")}</option>
            <Models s={s} not={user.fallback ?? []} />
          </select>
        </div>
        <Row title={t("Effort")} hint={overridden(project?.effort) ?? t("How long the model thinks before it acts. More is slower and costs more.")}>
          <select value={user.effort ?? ""} onChange={(e) => set("effort", e.target.value || null)} className={`${field} w-56`}>
            <option value="">{t("The model's own")}</option>
            <option value="low">{t("Low")}</option>
            <option value="medium">{t("Medium")}</option>
            <option value="high">{t("High")}</option>
          </select>
        </Row>
        <SpendLimit key={user.max_cost ?? ""} value={user.max_cost} hint={overridden(project?.max_cost)} onChange={(v) => set("max_cost", v)} onLeave={(v) => shell.set("max_cost", v).then(actions.loadDefaults).catch((e) => flash(String(e)))} flash={flash} />
      </section>

      <section className="flex flex-col gap-3">
        <h3 className="text-xs font-medium text-muted-foreground">{t("Sandbox")}</h3>
        <div className={`${card} flex flex-col gap-4`}>
          <Switch
            label={t("Run commands in a sandbox")}
            description={overridden(project?.sandbox.enabled == null ? null : t(project.sandbox.enabled ? "on" : "off")) ?? t("Commands can write only in the project and the folders below.")}
            checked={sandboxOn}
            disabled={fixedOn}
            onCheckedChange={(on) =>
              on
                ? set("sandbox.enabled", true)
                : setAsk({
                    title: t("Turn the sandbox off?"),
                    body: t("Commands in new sessions could then read and change any of your files and use the network, unless a permission prompt stops them."),
                    yes: t("Turn it off"),
                    no: t("Keep it on"),
                    onYes: () => set("sandbox.enabled", false),
                  })
            }
          />
          {fixedOn && <Locked file={page.managed_file} />}
          {sandboxOn && page.sandbox_error && <p role="alert" className="text-xs text-warning">{t("The sandbox can't run on this computer: {why}", { why: page.sandbox_error })}</p>}
          <Switch
            label={t("Network inside the sandbox")}
            description={overridden(project?.sandbox.network == null ? null : t(project.sandbox.network ? "on" : "off")) ?? t("Needed to install packages from a command, for example.")}
            checked={networkOn}
            disabled={fixedOffline || !sandboxOn}
            onCheckedChange={(on) =>
              !on
                ? set("sandbox.network", false)
                : setAsk({
                    title: t("Give sandboxed commands the network?"),
                    body: t("A command could then send what it can read, your code included, to any address. In some modes sandboxed commands run without asking."),
                    yes: t("Turn the network on"),
                    no: t("Keep it off"),
                    onYes: () => set("sandbox.network", true),
                  })
            }
          />
          {fixedOffline && <Locked file={page.managed_file} />}
          {folders("sandbox.writable", t("Folders commands can also change"), user.sandbox.writable)}
          {folders("sandbox.readable", t("Folders commands can also read"), user.sandbox.readable)}
        </div>
      </section>

      <section className="flex flex-col gap-3">
        <div>
          <h3 className="text-xs font-medium text-muted-foreground">{t("Permission rules")}</h3>
          <p className="text-xs text-muted-foreground">{t("“Always” in an approval adds a rule here when you choose this project or all projects.")}</p>
        </div>
        <RuleList title={t("All projects")} rules={user.permissions} onRemove={(kind, r) => removeRule(kind, r)} />
        {Object.entries(user.projects).map(([dir, p]) => (
          <RuleList key={dir} title={dir} rules={p.permissions} onRemove={(kind, r) => removeRule(kind, r, dir)} />
        ))}
        {project && <RuleList title={t("From {project}'s own file", { project: base(page.folder) })} rules={project.permissions} />}
        {managed && <RuleList title={t("From the managed policy")} rules={{ ...managed.permissions, allow: [] }} />}
        {page.managed && !managed && <p role="alert" className="text-xs text-negative">{t("The managed policy can't be read, so agents may only read: {why}", { why: (page.managed as { error: string }).error })}</p>}
      </section>

      {problem && <p role="alert" className="text-xs text-negative">{problem}</p>}
      <p className="text-xs text-muted-foreground">
        {t("Saved in {file}. Your comments stay, and the previous version is kept next to it as settings.toml.bak.", { file: page.file })}
      </p>
      <Confirm ask={ask} onClose={() => setAsk(null)} />
    </>
  )

  function removeRule(kind: keyof Rules, rule: string, dir?: string) {
    const drop = () => void run(shell.drop(`permissions.${kind}` as List, rule, dir))
    if (kind === "allow") return drop() // it asks again from now on, which is the safe side
    const blocks = kind === "deny"
    setAsk({
      title: t("Remove this rule?"),
      body: <>{t(blocks ? "It blocks these calls in every mode:" : "It makes the agent ask first in every mode:")} <code className="font-mono text-xs break-all text-foreground">{rule}</code></>,
      yes: t("Remove"),
      no: t("Keep it"),
      onYes: drop,
    })
  }
}

function Models({ s, also, not = [] }: { s: State; also?: string | null; not?: string[] }) {
  return (
    <>
      {/* One set by hand, or from a provider that isn't connected now. */}
      {also && !s.models.some((m) => m.spec === also) && <option value={also}>{also}</option>}
      {s.models.filter((m) => !not.includes(m.spec)).map((m) => <option key={m.spec} value={m.spec}>{m.name} · {m.detail}</option>)}
    </>
  )
}

function Head({ title, hint }: { title: string; hint?: string | null }) {
  return (
    <span className="flex min-w-0 flex-col">
      <span className="font-medium">{title}</span>
      {hint && <span className="text-xs text-muted-foreground">{hint}</span>}
    </span>
  )
}

function Row({ title, hint, children }: { title: string; hint?: string | null; children: React.ReactNode }) {
  return (
    <label className={`${card} flex flex-wrap items-center justify-between gap-x-4 gap-y-2`}>
      <span className="min-w-40 flex-1"><Head title={title} hint={hint} /></span>
      {children}
    </label>
  )
}

function Locked({ file }: { file: string }) {
  return (
    <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
      <LockSimple weight="fill" className="size-3.5 shrink-0" /> {t("Fixed by the managed policy, {file}.", { file })}
    </p>
  )
}

/** A list of texts, each with a button that takes it out. */
function Entries({ rows, name = (r) => r, none, onRemove }: { rows: string[]; name?: (r: string) => string; none?: string; onRemove?: (r: string) => void }) {
  if (!rows.length) return none ? <p className="text-xs text-muted-foreground">{none}</p> : null
  return (
    <ul className="flex flex-col gap-1">
      {rows.map((r) => (
        <li key={r} className="flex items-center justify-between gap-2 rounded-lg bg-surface py-0.5 ps-2.5 pe-0.5">
          <code className="min-w-0 py-1 font-mono text-xs break-all">{name(r)}</code>
          {onRemove && <IconButton icon={X} iconWeight="bold" label={t("Remove {name}", { name: name(r) })} size="sm" onClick={() => onRemove(r)} />}
        </li>
      ))}
    </ul>
  )
}

function RuleList({ title, rules, onRemove }: { title: string; rules: SettingsFile["permissions"]; onRemove?: (kind: keyof Rules, rule: string) => void }) {
  const kinds = KINDS.filter(([k]) => rules[k].length)
  if (!kinds.length && !onRemove) return null
  return (
    <div className={`${card} flex flex-col gap-2`}>
      <h4 className="font-medium break-all">{title}</h4>
      {!kinds.length && <p className="text-xs text-muted-foreground">{t("No rules yet.")}</p>}
      {kinds.map(([k, label]) => (
        <div key={k} className="flex flex-col gap-1">
          <p className="text-xs text-muted-foreground">{label}</p>
          <Entries rows={rules[k]} onRemove={onRemove && ((r) => onRemove(k, r))} />
        </div>
      ))}
    </div>
  )
}

function SpendLimit({ value, hint, onChange, onLeave, flash }: { value: number | null; hint: string | null; onChange: (v: number | null) => void; onLeave: (v: number | null) => void; flash: (text: string) => void }) {
  const [text, setText] = React.useState(value ? String(value) : "")
  const n = Number(text.trim().replace(",", "."))
  const bad = text.trim() !== "" && !(Number.isFinite(n) && n > 0)
  const sent = React.useRef(value)
  // A typo must not quietly lift the limit, so only an empty field clears it.
  const commit = (save = onChange) => {
    const next = text.trim() ? n : null
    if (bad || next === value) return
    sent.current = next
    save(next)
  }
  // Escape closes the page without a blur. The page can't show what goes wrong by then.
  const leave = React.useEffectEvent(() => {
    if (bad) flash(t("The spend limit stays as it was: “{text}” is not an amount above 0.", { text: text.trim() }))
    else if (n !== (sent.current ?? 0)) commit(onLeave) // not once more what Enter or a blur sent
  })
  React.useEffect(() => () => leave(), [])
  return (
    <Row title={t("Stop a session at")} hint={bad ? t("Type an amount above 0, or leave it empty for no limit.") : hint ?? t("Empty means no limit.")}>
      <span className="flex items-center gap-1">
        <span className="text-muted-foreground">$</span>
        <input inputMode="decimal" aria-invalid={bad} value={text} onChange={(e) => setText(e.target.value)} onBlur={() => commit()} onKeyDown={(e) => e.key === "Enter" && commit()} placeholder={t("none")} className={`${field} w-20 text-end tabular-nums`} />
      </span>
    </Row>
  )
}
