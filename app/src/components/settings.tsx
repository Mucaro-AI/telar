// Settings: provider sign-in and keys (stored in the OS keyring by the core, never
// in a file), what new sessions start with, and where Telar keeps its data.
import * as React from "react"
import { invoke } from "@tauri-apps/api/core"
import { ArrowsSplit, Check, Cloud, Desktop, HardDrives, MagnifyingGlass, Plus, Sparkle, X, type Icon } from "@phosphor-icons/react"
import { Button, IconButton } from "@/components/ui/action-button"
import { AgentSettings } from "@/components/agent-settings"
import { Agents } from "@/components/agents"
import { Confirm, type Question } from "@/components/confirm"
import { cell, field, Group, Page, Problem, Row, Section, Select, type PageProps } from "@/components/page"
import { actions, type KeySource, type Provider, type State } from "@/lib/session"
import { Segmented } from "@/components/ui/segmented-control"
import { shell, type OwnProviders } from "@/lib/shell"
import { THEMES, isDark } from "@/lib/themes"
import { langSetting, setLang, t } from "@/lib/i18n"

export type SettingsTab = "general" | "providers" | "agent" | "safety"

function sourceText(src: KeySource) {
  if (src === "environment") return t("From your environment")
  if (src === "keyring") return t("Connected · key in the system keyring")
  return t("Not connected")
}

export function Settings({ s, tab, onTab, theme, onTheme, flash, ...page }: PageProps & { s: State; tab: SettingsTab; onTab: (tab: SettingsTab) => void; theme: string; onTheme: (id: string) => void; flash: (text: string) => void }) {
  return (
    <Page
      {...page}
      title={t("Settings")}
      description={t("For Telar on this computer. A project's own settings file can override some of them.")}
      tabs={[
        { id: "general", label: t("General") },
        { id: "providers", label: t("Providers") },
        { id: "agent", label: t("New sessions") },
        { id: "safety", label: t("Safety") },
      ]}
      tab={tab}
      onTab={onTab}
    >
      {tab === "general" && <General s={s} theme={theme} onTheme={onTheme} />}
      {tab === "providers" && <Providers s={s} />}
      {(tab === "agent" || tab === "safety") && <AgentSettings part={tab} s={s} flash={flash} />}
    </Page>
  )
}

/** Every theme as a small picture of the app in its colours. Picking one applies it at once. */
function Gallery({ theme, onTheme }: { theme: string; onTheme: (id: string) => void }) {
  const [show, setShow] = React.useState<"all" | "dark" | "light">("all")
  const shown = THEMES.filter((x) => show === "all" || isDark(x) === (show === "dark"))
  return (
    <Section title={t("Theme")} action={
      <Segmented size="sm" label={t("Which themes to show")} value={show} onValueChange={setShow} options={[{ value: "all", label: t("All") }, { value: "dark", label: t("Dark") }, { value: "light", label: t("Light") }]} />
    }>
      <div role="radiogroup" aria-label={t("Theme")} className="grid gap-3 rounded-2xl bg-surface p-4 [grid-template-columns:repeat(auto-fill,minmax(8rem,1fr))]">
        {shown.map((x) => {
          // Night is the stylesheet's own palette, so it names no colours.
          const { bg = "#0c0e1c", surface = "#151829", fg = "#eceef2", brand = "#5a8bff", accent = "#b8ccff" } = x
          return (
            <label key={x.id} className="flex cursor-pointer flex-col gap-1.5 text-[0.8125rem]">
              <input type="radio" name="theme" value={x.id} checked={theme === x.id} onChange={() => onTheme(x.id)} className="peer sr-only" />
              <span aria-hidden="true" style={{ background: bg }} className="flex h-20 gap-1.5 overflow-hidden rounded-xl p-1.5 outline-2 outline-offset-2 outline-transparent outline-solid peer-checked:outline-brand peer-focus-visible:outline-foreground [&>*]:rounded-md">
                <span className="flex w-1/4 flex-col gap-1 pt-1 [&>*]:h-1 [&>*]:rounded-full">
                  <span style={{ background: brand }} className="w-2/3" />
                  <span style={{ background: fg, opacity: 0.45 }} />
                  <span style={{ background: fg, opacity: 0.45 }} className="w-3/4" />
                </span>
                <span style={{ background: surface }} className="flex flex-1 flex-col justify-between p-2">
                  <span className="flex flex-col gap-1 [&>*]:h-1 [&>*]:rounded-full">
                    <span style={{ background: fg }} className="w-3/4" />
                    <span style={{ background: fg, opacity: 0.5 }} />
                    <span style={{ background: accent }} className="w-1/2" />
                  </span>
                  <span style={{ background: brand }} className="h-2.5 w-6 self-end rounded-full" />
                </span>
              </span>
              <span className="flex min-w-0 items-center gap-1 px-0.5 text-muted-foreground peer-checked:font-medium peer-checked:text-foreground">
                <span className="truncate" title={x.name}>{x.name}</span>
                {theme === x.id && <Check weight="bold" aria-hidden="true" className="size-3 shrink-0" />}
              </span>
            </label>
          )
        })}
      </div>
    </Section>
  )
}

function General({ s, theme, onTheme }: { s: State; theme: string; onTheme: (id: string) => void }) {
  const [dataDir, setDataDir] = React.useState("")
  React.useEffect(() => void invoke<string>("data_dir").then(setDataDir), [])
  // A reload cuts this window off from its sessions, also from the ones in the background.
  const busy = [s, ...Object.values(s.bg)].some((x) => x.running || x.permission || x.question || x.review)
  return (
    <>
      <Section>
        <Group>
          <Row label title={t("Language")} hint={busy ? t("Available when the run finishes.") : t("The window reloads to apply it.")}>
            <Select value={langSetting ?? ""} disabled={busy} onChange={(e) => setLang((e.target.value || null) as "en" | "es" | null)}>
              <option value="">{t("System")}</option>
              <option value="en">English</option>
              <option value="es">Español</option>
            </Select>
          </Row>
        </Group>
      </Section>
      <Gallery theme={theme} onTheme={onTheme} />
      <Section title={t("Data")} hint={t("Set TELAR_HOME to move it. For a proxy, Telar uses HTTPS_PROXY and NO_PROXY from your environment.")}>
        <Group>
          <Row icon={HardDrives} title={t("Sessions, checkpoints and eval results")} hint={t("Deleted sessions wait in its trash folder until you empty it yourself.")}
            below={<code className="rounded-lg bg-surface-inset px-3 py-2 font-mono text-xs break-all select-all">{dataDir || "…"}</code>} />
        </Group>
      </Section>
    </>
  )
}

function Providers({ s }: { s: State }) {
  const local = s.models.filter((m) => m.spec.startsWith("ollama/")).length
  return (
    <>
      <Section title={t("Models")} hint={t("Keys stay in your system keyring. Telar never writes them to a file.")}>
        <Group>
          <Account icon={ArrowsSplit} name="OpenRouter" hint={t("Hundreds of models with one sign-in, some of them free.")} src={s.connected.openrouter} provider="openrouter" form={() => <OpenRouter src={s.connected.openrouter} />} />
          <Account icon={Cloud} name="Cloudflare AI Gateway" hint={t("Workers AI models on your Cloudflare account.")} src={s.connected.cloudflare} provider="cloudflare" form={(done) => <Cloudflare onDone={done} />} />
          <Account icon={Sparkle} name="Anthropic" hint={t("Claude models, with an API key.")} src={s.connected.anthropic} provider="anthropic" form={(done) => <KeyField provider="anthropic" placeholder="sk-ant-…" onSaved={done} />} />
          <Row icon={Desktop} title="Ollama" hint={<Dot on={local > 0}>{local ? t(local === 1 ? "{n} local model" : "{n} local models", { n: local }) : t("Not running on this computer")}</Dot>}>
            <Button variant="quiet" onClick={() => actions.init()}>{t("Check again")}</Button>
          </Row>
        </Group>
      </Section>
      <OwnServers />
      <Agents />
      <Section title={t("Web search")}>
        <Group>
          <Account icon={MagnifyingGlass} name="Tavily" hint={t("Lets the agent search the web.")} src={s.connected.tavily} provider="tavily" form={(done) => <KeyField provider="tavily" placeholder="tvly-…" onSaved={done} />} />
        </Group>
      </Section>
    </>
  )
}

/** A provider and its state; the form that connects it opens below when asked for. */
function Account({ icon, name, hint, src, provider, form }: { icon: Icon; name: string; hint: string; src: KeySource; provider: Provider; form: (done: () => void) => React.ReactNode }) {
  const [busy, setBusy] = React.useState(false)
  const [open, setOpen] = React.useState(false)
  const id = React.useId()
  return (
    <Row
      icon={icon}
      title={name}
      hint={src ? <Dot on>{sourceText(src)}</Dot> : hint}
      below={open && src !== "environment" && <div id={id}>{form(() => setOpen(false))}</div>}
    >
      {src !== "environment" && (
        <Button variant={src || open ? "quiet" : "secondary"} aria-expanded={open} aria-controls={open ? id : undefined} aria-label={`${name}: ${t(open ? "Close" : src ? "Change" : "Connect")}`} onClick={() => setOpen(!open)}>
          {t(open ? "Close" : src ? "Change" : "Connect")}
        </Button>
      )}
      {src === "keyring" && (
        <Button variant="quiet" aria-label={`${name}: ${t("Disconnect")}`} disabled={busy} onClick={() => (setBusy(true), setOpen(false), actions.forget(provider).finally(() => setBusy(false)))}>
          {t("Disconnect")}
        </Button>
      )}
    </Row>
  )
}

function Dot({ on, children }: { on: boolean; children: React.ReactNode }) {
  return (
    <span className="flex items-center gap-1.5">
      <span className={`size-1.5 shrink-0 rounded-full ${on ? "bg-positive" : "bg-muted-foreground/40"}`} aria-hidden="true" />
      {children}
    </span>
  )
}

/** The servers in providers.toml: OpenAI-compatible ones the user adds. */
function OwnServers() {
  const [own, setOwn] = React.useState<OwnProviders | null>(null)
  const [adding, setAdding] = React.useState<boolean | null>(null) // false: closed again, so its button takes the focus back
  const [ask, setAsk] = React.useState<Question | null>(null)
  const { busy, msg, run } = useAction()
  const load = () => shell.providers().then(setOwn)
  React.useEffect(() => void shell.providers().then(setOwn), [])
  // Read back after each change, also one that failed halfway, so the list is what the file says.
  const change = (pending: string, fn: () => Promise<void>) => run(pending, () => fn().finally(load))
  const remove = (name: string) =>
    setAsk({
      title: t("Remove {name}?", { name }),
      body: t("Its models leave the model picker, and its key leaves the system keyring unless another provider uses it."),
      yes: t("Remove"),
      no: t("Cancel"),
      onYes: () => change(t("Removing…"), async () => { await shell.removeProvider(name); await actions.keysChanged() }),
    })
  if (!own) return null
  return (
    <Section
      title={t("Your own servers")}
      hint={t("Any server that speaks the OpenAI API, such as LM Studio, vLLM or Groq. Its models join the model picker.")}
      action={own.error == null && !adding && <Button variant="secondary" icon={Plus} iconWeight="bold" autoFocus={adding === false} onClick={() => setAdding(true)}>{t("Add a server")}</Button>}
    >
      {own.error != null && <Problem>{own.error}</Problem>}
      {(own.list.length > 0 || adding) && (
        <Group>
          {own.list.map((p) => (
            <Row
              key={p.name}
              icon={HardDrives}
              title={p.name}
              hint={p.error != null ? <span className="text-negative">{p.error}</span> : (
                <>
                  <code className="block font-mono text-xs">{p.base}</code>
                  <Dot on={!p.key_env || p.key != null}>
                    {!p.key_env ? t("No key set") : p.key === "environment" ? t("Key {name} from your environment", { name: p.key_env }) : p.key ? t("Key {name} in the system keyring", { name: p.key_env }) : t("Needs the key {name}", { name: p.key_env })}
                  </Dot>
                </>
              )}
              below={p.error == null && p.key_env && p.key == null && <KeyField provider={p.name} placeholder={t("API key")} onSaved={load} />}
            >
              <IconButton icon={X} iconWeight="bold" disabled={busy} label={t("Remove {name}", { name: p.name })} onClick={() => remove(p.name)} />
            </Row>
          ))}
          {adding && (
            <AddServer busy={busy} onCancel={() => setAdding(false)} onAdd={(name, base, key) => change(t("Saving…"), async () => {
              await shell.addProvider(name, base, key !== "")
              setAdding(false)
              await (key ? actions.saveKey(name, key) : actions.keysChanged())
            })} />
          )}
        </Group>
      )}
      {msg && <p role="status" className="px-1 text-[0.8125rem] break-words text-muted-foreground">{msg}</p>}
      <p className="px-1 text-xs break-words text-muted-foreground">{t("Saved in {file}. Open that file to set a context size or to name the models yourself.", { file: own.file })}</p>
      <Confirm ask={ask} onClose={() => setAsk(null)} />
    </Section>
  )
}

function AddServer({ busy, onAdd, onCancel }: { busy: boolean; onAdd: (name: string, base: string, key: string) => void; onCancel: () => void }) {
  const [name, setName] = React.useState("")
  const [base, setBase] = React.useState("")
  const [key, setKey] = React.useState("")
  // The core checks the name and the address, and says what is wrong with them.
  return (
    <form className={`${cell} flex flex-col gap-3`} onSubmit={(e) => (e.preventDefault(), onAdd(name.trim(), base.trim(), key.trim()))}>
      <div className="grid gap-3 @lg/page:grid-cols-2">
        <Labelled text={t("Name")}><input autoFocus autoComplete="off" spellCheck={false} value={name} onChange={(e) => setName(e.target.value)} placeholder="groq" className={field} /></Labelled>
        <Labelled text={t("Base address")}><input inputMode="url" autoComplete="off" spellCheck={false} value={base} onChange={(e) => setBase(e.target.value)} placeholder="https://api.groq.com/openai/v1" className={field} /></Labelled>
      </div>
      <Labelled text={t("API key, if it takes one")}><input type="password" autoComplete="off" spellCheck={false} value={key} onChange={(e) => setKey(e.target.value)} className={field} /></Labelled>
      <div className="flex justify-end gap-2">
        <Button variant="quiet" disabled={busy} onClick={onCancel}>{t("Cancel")}</Button>
        <Button variant="primary" type="submit" disabled={busy || !name.trim() || !base.trim()}>{t("Add")}</Button>
      </div>
    </form>
  )
}

function Labelled({ text, children }: { text: string; children: React.ReactNode }) {
  return <label className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground *:text-foreground">{text}{children}</label>
}

function useAction() {
  const [busy, setBusy] = React.useState(false)
  const [msg, setMsg] = React.useState<string | null>(null)
  const run = (pending: string, fn: () => Promise<string | void>) => {
    setBusy(true)
    setMsg(pending)
    fn().then((m) => setMsg(m || null), (e) => setMsg(String(e))).finally(() => setBusy(false))
  }
  return { busy, msg, run }
}

function OpenRouter({ src }: { src: KeySource }) {
  const { busy, msg, run } = useAction()
  return (
    <div className="flex flex-col gap-2">
      <div>
        <Button variant={src ? "secondary" : "primary"} size="sm" disabled={busy}
          onClick={() => run(t("Approve Telar in the browser window that just opened…"), async () => t("Connected: {name}", { name: await actions.connectOpenRouter() }))}>
          {t(src ? "Sign in again" : "Sign in with OpenRouter")}
        </Button>
      </div>
      {msg && <p className="text-xs text-muted-foreground">{msg}</p>}
    </div>
  )
}

function KeyField({ provider, placeholder, onSaved }: { provider: string; placeholder: string; onSaved?: () => void }) {
  const [key, setKey] = React.useState("")
  const { busy, msg, run } = useAction()
  return (
    <form className="flex flex-col gap-2" onSubmit={(e) => (e.preventDefault(), run(t("Saving…"), async () => { await actions.saveKey(provider, key); setKey(""); onSaved?.(); return t("Saved.") }))}>
      <div className="flex gap-2">
        <input type="password" autoComplete="off" spellCheck={false} value={key} onChange={(e) => setKey(e.target.value)} placeholder={placeholder} aria-label={t("API key")} className={`${field} flex-1`} />
        <Button variant="secondary" size="md" type="submit" disabled={busy || !key.trim()}>{t("Save")}</Button>
      </div>
      {msg && <p className="text-xs text-muted-foreground">{msg}</p>}
    </form>
  )
}

function Cloudflare({ onDone }: { onDone: () => void }) {
  const [token, setToken] = React.useState("")
  const [gateway, setGateway] = React.useState("")
  const [accounts, setAccounts] = React.useState<[string, string][] | null>(null)
  const [account, setAccount] = React.useState<string | null>(null)
  const { busy, msg, run } = useAction()
  const submit = (e: React.FormEvent) => {
    e.preventDefault()
    run(t("Checking the token…"), async () => {
      const r = await actions.connectCloudflare(token, account, gateway)
      if (r.accounts) {
        setAccounts(r.accounts)
        setAccount(r.accounts[0]?.[0] ?? null)
        return t("This token sees several accounts. Pick one.")
      }
      setToken("")
      setAccounts(null)
      onDone()
      return t("Connected: {name}", { name: String(r.connected) })
    })
  }
  return (
    <form className="flex flex-col gap-2" onSubmit={submit}>
      <p className="text-xs text-muted-foreground">
        {t("Create a custom API token with")} <b className="font-medium text-foreground">Account · Workers AI · Read</b>{t(", then paste it here.")}{" "}
        <button type="button" className="text-brand underline-offset-4 hover:underline" onClick={() => invoke("open_cloudflare_tokens")}>{t("Open Cloudflare")}</button>
      </p>
      <div className="grid gap-3 @lg/page:grid-cols-2">
        <Labelled text={t("Cloudflare API token")}><input type="password" autoComplete="off" spellCheck={false} value={token} onChange={(e) => setToken(e.target.value)} className={field} /></Labelled>
        <Labelled text={t("Gateway id (optional)")}><input value={gateway} onChange={(e) => setGateway(e.target.value)} className={field} /></Labelled>
      </div>
      {accounts && (
        <Select value={account ?? ""} onChange={(e) => setAccount(e.target.value)} aria-label={t("Cloudflare account")} className="w-full">
          {accounts.map(([id, name]) => <option key={id} value={id}>{name}</option>)}
        </Select>
      )}
      <div className="flex items-center gap-3">
        <Button variant="secondary" size="sm" type="submit" disabled={busy || !token.trim()}>{t("Connect")}</Button>
        {msg && <p className="text-xs text-muted-foreground">{msg}</p>}
      </div>
    </form>
  )
}
