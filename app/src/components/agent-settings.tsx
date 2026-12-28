// The agent's part of the settings page: settings.toml, edited one value at a time by the
// core, which keeps the file's comments. What the managed policy fixes is shown locked.
import * as React from "react"
import { invoke } from "@tauri-apps/api/core"
import { LockSimple, Plus, X } from "@phosphor-icons/react"
import { Button, IconButton } from "@/components/ui/action-button"
import { Switch } from "@/components/ui/choice-controls"
import { Confirm, type Question } from "@/components/confirm"
import { cell, field, Group, Loading, Problem, Row, Section, Select } from "@/components/page"
import { actions, type State } from "@/lib/session"
import { readable, shell, type List, type Rules, type Scalar, type SettingsFile, type SettingsPage } from "@/lib/shell"
import { t } from "@/lib/i18n"

const base = (p: string) => p.split("/").filter(Boolean).pop() ?? p
const KINDS: [keyof Rules, string, string][] = [["deny", t("Never runs"), "bg-negative"], ["ask", t("Always asks"), "bg-warning"], ["allow", t("Runs without asking"), "bg-positive"]]

export function AgentSettings({ part, s, flash }: { part: "agent" | "safety"; s: State; flash: (text: string) => void }) {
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

  if (!page) return problem ? <Problem>{problem}</Problem> : <Loading />
  const user = readable(page.user)
  if (!user)
    return (
      <div role="alert" className={`${cell} flex flex-col gap-3 rounded-2xl p-5`}>
        <p className="font-medium">{t("Your settings file has a mistake, so sessions can't start and nothing can be changed here. Fix it in an editor, then check again.")}</p>
        <code className="rounded-lg bg-surface-inset p-3 font-mono text-xs break-all whitespace-pre-wrap">{page.file}{"\n"}{(page.user as { error: string }).error}</code>
        <div><Button variant="secondary" size="md" onClick={load}>{t("Check again")}</Button></div>
      </div>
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
    <Row label title={title} hint={overridden(project?.[key]) ?? hint}>
      <Select value={user[key] ?? ""} onChange={(e) => set(key, e.target.value || null)}>
        <option value="">{none}</option>
        <Models s={s} also={user[key]} />
      </Select>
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
  const folders = (key: "sandbox.writable" | "sandbox.readable", title: string, none: string, list: string[]) => (
    <Row
      title={title}
      hint={list.length ? null : none}
      below={list.length > 0 && (
        <ul className="flex flex-col gap-1">
          {list.map((f) => (
            <li key={f} className="flex items-center justify-between gap-2 rounded-lg bg-surface-inset py-0.5 ps-3 pe-1">
              <code className="min-w-0 py-1 font-mono text-xs break-all">{f}</code>
              <IconButton icon={X} iconWeight="bold" label={t("Remove {name}", { name: f })} onClick={() => run(shell.drop(key, f))} />
            </li>
          ))}
        </ul>
      )}
    >
      <Button variant="secondary" icon={Plus} iconWeight="bold" aria-label={`${title}: ${t("Add folder")}`} onClick={() => addFolder(key)}>{t("Add folder")}</Button>
    </Row>
  )
  const fallback = user.fallback ?? []
  const modelName = (spec: string) => s.models.find((m) => m.spec === spec)?.name ?? spec

  return (
    <>
      {problem && <Problem>{problem}</Problem>}
      {part === "agent" && (
        <>
          <Section title={t("Models")} hint={t("Changes here apply to sessions you start from now on, not to open ones.")}>
            <Group>
              {modelSelect("model", t("Model"), t("The last one you picked"), t("Each new session starts with it. The picker can still change one session."))}
              {modelSelect("small_model", t("Small model"), t("Same as the main model"), t("For summaries and other side work."))}
              <Row label title={t("Effort")} hint={overridden(project?.effort) ?? t("How long the model thinks before it acts. More is slower and costs more.")}>
                <Select value={user.effort ?? ""} onChange={(e) => set("effort", e.target.value || null)}>
                  <option value="">{t("The model's own")}</option>
                  <option value="low">{t("Low")}</option>
                  <option value="medium">{t("Medium")}</option>
                  <option value="high">{t("High")}</option>
                </Select>
              </Row>
            </Group>
          </Section>

          <Section title={t("Fallback models")} hint={overridden(project?.fallback?.join(", ")) ?? t("Tried in this order when the model can't answer.")}>
            <Group>
              {fallback.map((m, i) => (
                <Row key={m} title={<><span className="me-2.5 font-normal text-muted-foreground tabular-nums">{i + 1}</span>{modelName(m)}</>}>
                  <IconButton icon={X} iconWeight="bold" label={t("Remove {name}", { name: modelName(m) })} onClick={() => run(shell.drop("fallback", m))} />
                </Row>
              ))}
              <div role="listitem" className={cell}>
                <Select aria-label={t("Add a fallback model")} value="" onChange={(e) => e.target.value && run(shell.add("fallback", e.target.value))} className="w-full">
                  <option value="">{t("Add a fallback model")}</option>
                  <Models s={s} not={fallback} />
                </Select>
              </div>
            </Group>
          </Section>

          <Section title={t("Spending")}>
            <Group>
              <SpendLimit key={user.max_cost ?? ""} value={user.max_cost} hint={overridden(project?.max_cost)} onChange={(v) => set("max_cost", v)} onLeave={(v) => shell.set("max_cost", v).then(actions.loadDefaults).catch((e) => flash(String(e)))} flash={flash} />
            </Group>
          </Section>
        </>
      )}

      {part === "safety" && (
        <>
          <Section title={t("Sandbox")} hint={t("Keeps the commands of new sessions away from the rest of your computer.")}>
            <Group>
              <div role="listitem" className={`${cell} flex flex-col gap-2`}>
                <Switch
                  className="flex-row-reverse justify-between"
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
              </div>
              <div role="listitem" className={`${cell} flex flex-col gap-2`}>
                <Switch
                  className="flex-row-reverse justify-between"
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
              </div>
              {folders("sandbox.writable", t("Folders commands can also change"), t("Only the project."), user.sandbox.writable ?? [])}
              {folders("sandbox.readable", t("Folders commands can also read"), t("None besides the ones above."), user.sandbox.readable ?? [])}
            </Group>
          </Section>

          <Section title={t("Permission rules")} hint={t("“Always” in an approval adds a rule here when you choose this project or all projects.")}>
            <div className="flex flex-col gap-5">
              <RuleList title={t("All projects")} rules={user.permissions} onRemove={(kind, r) => removeRule(kind, r)} />
              {Object.entries(user.projects).map(([dir, p]) => (
                <RuleList key={dir} title={dir} rules={p.permissions} onRemove={(kind, r) => removeRule(kind, r, dir)} />
              ))}
              {project && <RuleList title={t("From {project}'s own file", { project: base(page.folder) })} rules={project.permissions} />}
              {managed && <RuleList title={t("From the managed policy")} rules={{ ...managed.permissions, allow: [] }} />}
              {page.managed && !managed && <Problem>{t("The managed policy can't be read, so agents may only read: {why}", { why: (page.managed as { error: string }).error })}</Problem>}
            </div>
          </Section>
        </>
      )}

      <p className="px-1 text-xs break-words text-muted-foreground">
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

function Locked({ file }: { file: string }) {
  return (
    <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
      <LockSimple weight="fill" className="size-3.5 shrink-0" /> {t("Fixed by the managed policy, {file}.", { file })}
    </p>
  )
}

function RuleList({ title, rules, onRemove }: { title: string; rules: SettingsFile["permissions"]; onRemove?: (kind: keyof Rules, rule: string) => void }) {
  const rows = KINDS.flatMap(([kind, label, tone]) => rules[kind].map((rule) => ({ kind, label, tone, rule })))
  if (!rows.length && !onRemove) return null
  return (
    <div className="flex flex-col gap-2">
      <h3 className="px-1 text-[0.8125rem] break-all text-muted-foreground">{title}</h3>
      <Group>
        {rows.length ? rows.map(({ kind, label, tone, rule }) => (
          <div key={kind + rule} role="listitem" className="flex min-h-11 items-center gap-3 bg-surface ps-4 pe-2 text-sm">
            <code className="min-w-0 flex-1 py-2 font-mono text-[0.8125rem] break-all">{rule}</code>
            <span className="flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
              <span aria-hidden="true" className={`size-1.5 rounded-full ${tone}`} />
              {label}
            </span>
            {onRemove && <IconButton icon={X} iconWeight="bold" label={t("Remove {name}", { name: rule })} onClick={() => onRemove(kind, rule)} />}
          </div>
        )) : <p className={`${cell} text-muted-foreground`}>{t("No rules yet.")}</p>}
      </Group>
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
    <Row label title={t("Stop a session at")} hint={bad ? t("Type an amount above 0, or leave it empty for no limit.") : hint ?? t("Empty means no limit.")}>
      <span className="flex items-center gap-1">
        <span className="text-muted-foreground">$</span>
        <input inputMode="decimal" aria-invalid={bad} value={text} onChange={(e) => setText(e.target.value)} onBlur={() => commit()} onKeyDown={(e) => e.key === "Enter" && commit()} placeholder={t("none")} className={`${field} w-20 text-end tabular-nums`} />
      </span>
    </Row>
  )
}
