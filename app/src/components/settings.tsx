// Settings: provider sign-in and keys (stored in the OS keyring by the core, never
// in a file), what new sessions start with, and where Telar keeps its data.
import * as React from "react"
import { invoke } from "@tauri-apps/api/core"
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog"
import { Plus, X } from "@phosphor-icons/react"
import { Button, IconButton } from "@/components/ui/action-button"
import { AgentSettings } from "@/components/agent-settings"
import { Confirm, type Question } from "@/components/confirm"
import { actions, type KeySource, type Provider, type State } from "@/lib/session"
import { shell, type OwnProviders } from "@/lib/shell"
import { langSetting, setLang, t } from "@/lib/i18n"

const field = "min-w-0 flex-1 rounded-lg bg-surface px-3 py-1.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-brand"

function sourceText(src: KeySource) {
  if (src === "environment") return t("From your environment")
  if (src === "keyring") return t("Connected · key in the system keyring")
  return t("Not connected")
}

export function Settings({ open, onOpenChange, s, flash }: { open: boolean; onOpenChange: (o: boolean) => void; s: State; flash: (text: string) => void }) {
  const [dataDir, setDataDir] = React.useState("")
  React.useEffect(() => {
    if (open && !dataDir) invoke<string>("data_dir").then(setDataDir)
  }, [open, dataDir])
  // Opens on its title: the first button would be Disconnect, one stray Enter away.
  const title = React.useRef<HTMLHeadingElement>(null)
  // A reload cuts this window off from its sessions, also from the ones in the background.
  const busy = [s, ...Object.values(s.bg)].some((x) => x.running || x.permission || x.question || x.review)
  const local = s.models.filter((m) => m.spec.startsWith("ollama/")).length
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent initialFocus={title} className="max-h-[85vh] gap-6 *:min-w-0 overflow-y-auto p-6 sm:max-w-xl">
        <div>
          <DialogTitle ref={title} tabIndex={-1} className="text-base outline-none">{t("Settings")}</DialogTitle>
          <DialogDescription>{t("Keys stay in your system keyring. Telar never writes them to a file.")}</DialogDescription>
        </div>

        <section className="flex flex-col gap-3">
          <h3 className="text-xs font-medium text-muted-foreground">{t("Providers")}</h3>
          <Row name="OpenRouter" src={s.connected.openrouter} provider="openrouter">
            <OpenRouter src={s.connected.openrouter} />
          </Row>
          <Row name="Cloudflare AI Gateway" src={s.connected.cloudflare} provider="cloudflare">
            <Cloudflare />
          </Row>
          <Row name="Anthropic" src={s.connected.anthropic} provider="anthropic">
            <KeyField key={String(s.connected.anthropic)} provider="anthropic" placeholder="sk-ant-…" />
          </Row>
          <Row name={t("Tavily web search")} src={s.connected.tavily} provider="tavily">
            <KeyField key={String(s.connected.tavily)} provider="tavily" placeholder="tvly-…" />
          </Row>
          <div className="flex items-center justify-between rounded-xl bg-surface-raised px-4 py-3">
            <span className="flex flex-col">
              <span className="font-medium">Ollama</span>
              <span className="text-xs text-muted-foreground">{local ? t(local === 1 ? "{n} local model" : "{n} local models", { n: local }) : t("Not running on this computer")}</span>
            </span>
            <Button variant="quiet" size="sm" onClick={() => actions.init()}>{t("Check again")}</Button>
          </div>
        </section>

        <OwnServers />

        <AgentSettings s={s} flash={flash} />

        <section className="flex flex-col gap-3">
          <h3 className="text-xs font-medium text-muted-foreground">{t("Language")}</h3>
          <label className="flex items-center justify-between gap-4 rounded-xl bg-surface-raised px-4 py-3">
            <span className="flex flex-col">
              <span className="font-medium">{t("Interface language")}</span>
              <span className="text-xs text-muted-foreground">{s.running ? t("Available when the run finishes.") : t("The window reloads to apply it.")}</span>
            </span>
            <select
              value={langSetting ?? ""}
              disabled={busy}
              onChange={(e) => setLang((e.target.value || null) as "en" | "es" | null)}
              className={`${field} w-40 flex-none`}
            >
              <option value="">{t("System")}</option>
              <option value="en">English</option>
              <option value="es">Español</option>
            </select>
          </label>
        </section>

        <section className="flex flex-col gap-1.5">
          <h3 className="text-xs font-medium text-muted-foreground">{t("Data")}</h3>
          <p>{t("Sessions, checkpoints and eval results are kept in")}</p>
          <code className="w-fit rounded-md bg-surface px-2 py-1 font-mono text-xs break-all">{dataDir}</code>
          <p className="text-xs text-muted-foreground">{t("Deleted sessions wait in its trash folder until you empty it yourself.")}</p>
          <p className="text-xs text-muted-foreground">{t("Set TELAR_HOME to move it. For a proxy, Telar uses HTTPS_PROXY and NO_PROXY from your environment.")}</p>
        </section>
      </DialogContent>
    </Dialog>
  )
}

function Row({ name, src, provider, children }: { name: string; src: KeySource; provider: Provider; children: React.ReactNode }) {
  const [busy, setBusy] = React.useState(false)
  return (
    <div className="flex flex-col gap-3 rounded-xl bg-surface-raised px-4 py-3">
      <div className="flex items-center justify-between gap-3">
        <span className="flex flex-col">
          <span className="font-medium">{name}</span>
          <Dot on={src != null}>{sourceText(src)}</Dot>
        </span>
        {src === "keyring" && (
          <Button variant="quiet" size="sm" disabled={busy} onClick={() => (setBusy(true), actions.forget(provider).finally(() => setBusy(false)))}>
            {t("Disconnect")}
          </Button>
        )}
      </div>
      {src !== "environment" && children}
    </div>
  )
}

function Dot({ on, children }: { on: boolean; children: React.ReactNode }) {
  return (
    <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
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
    <section className="flex flex-col gap-3">
      <div>
        <h3 className="text-xs font-medium text-muted-foreground">{t("Your own servers")}</h3>
        <p className="text-xs text-muted-foreground">{t("Any server that speaks the OpenAI API, such as LM Studio, vLLM or Groq. Its models join the model picker.")}</p>
      </div>
      {own.error != null && <p role="alert" className="text-xs break-words text-negative">{own.error}</p>}
      {own.list.map((p) => (
        <div key={p.name} className="flex flex-col gap-3 rounded-xl bg-surface-raised px-4 py-3">
          <div className="flex items-start justify-between gap-3">
            <span className="flex min-w-0 flex-col gap-0.5">
              <span className="font-medium break-all">{p.name}</span>
              {p.error != null ? <span className="text-xs break-words text-negative">{p.error}</span> : (
                <>
                  <code className="font-mono text-xs break-all text-muted-foreground">{p.base}</code>
                  <Dot on={!p.key_env || p.key != null}>
                    {!p.key_env ? t("No key set") : p.key === "environment" ? t("Key {name} from your environment", { name: p.key_env }) : p.key ? t("Key {name} in the system keyring", { name: p.key_env }) : t("Needs the key {name}", { name: p.key_env })}
                  </Dot>
                </>
              )}
            </span>
            <IconButton icon={X} iconWeight="bold" size="sm" disabled={busy} label={t("Remove {name}", { name: p.name })} onClick={() => remove(p.name)} />
          </div>
          {p.error == null && p.key_env && p.key !== "environment" && <KeyField provider={p.name} placeholder={t("API key")} onSaved={load} />}
        </div>
      ))}
      {own.error == null && (adding
        ? <AddServer busy={busy} onCancel={() => setAdding(false)} onAdd={(name, base, key) => change(t("Saving…"), async () => {
            await shell.addProvider(name, base, key !== "")
            setAdding(false)
            await (key ? actions.saveKey(name, key) : actions.keysChanged())
          })} />
        : <div><Button variant="secondary" size="sm" icon={Plus} iconWeight="bold" autoFocus={adding === false} onClick={() => setAdding(true)}>{t("Add a server")}</Button></div>)}
      {msg && <p role="status" className="text-xs break-words text-muted-foreground">{msg}</p>}
      <p className="text-xs break-words text-muted-foreground">{t("Saved in {file}. Open that file to set a context size or to name the models yourself.", { file: own.file })}</p>
      <Confirm ask={ask} onClose={() => setAsk(null)} />
    </section>
  )
}

function AddServer({ busy, onAdd, onCancel }: { busy: boolean; onAdd: (name: string, base: string, key: string) => void; onCancel: () => void }) {
  const [name, setName] = React.useState("")
  const [base, setBase] = React.useState("")
  const [key, setKey] = React.useState("")
  // The core checks the name and the address, and says what is wrong with them.
  return (
    <form className="flex flex-col gap-2 rounded-xl bg-surface-raised px-4 py-3" onSubmit={(e) => (e.preventDefault(), onAdd(name.trim(), base.trim(), key.trim()))}>
      <input autoFocus autoComplete="off" spellCheck={false} value={name} onChange={(e) => setName(e.target.value)} placeholder={t("Name, such as groq")} aria-label={t("Name")} className={field} />
      <input inputMode="url" autoComplete="off" spellCheck={false} value={base} onChange={(e) => setBase(e.target.value)} placeholder="https://api.groq.com/openai/v1" aria-label={t("Base address")} className={field} />
      <input type="password" autoComplete="off" spellCheck={false} value={key} onChange={(e) => setKey(e.target.value)} placeholder={t("API key, if it takes one")} aria-label={t("API key, if it takes one")} className={field} />
      <div className="flex gap-2">
        <Button variant="primary" size="sm" type="submit" disabled={busy || !name.trim() || !base.trim()}>{t("Add")}</Button>
        <Button variant="quiet" size="sm" type="button" disabled={busy} onClick={onCancel}>{t("Cancel")}</Button>
      </div>
    </form>
  )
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
        <input type="password" autoComplete="off" spellCheck={false} value={key} onChange={(e) => setKey(e.target.value)} placeholder={placeholder} aria-label={t("API key")} className={field} />
        <Button variant="secondary" size="sm" type="submit" disabled={busy || !key.trim()}>{t("Save")}</Button>
      </div>
      {msg && <p className="text-xs text-muted-foreground">{msg}</p>}
    </form>
  )
}

function Cloudflare() {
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
      return t("Connected: {name}", { name: String(r.connected) })
    })
  }
  return (
    <form className="flex flex-col gap-2" onSubmit={submit}>
      <p className="text-xs text-muted-foreground">
        {t("Create a custom API token with")} <b className="font-medium text-foreground">Account · Workers AI · Read</b>{t(", then paste it here.")}{" "}
        <button type="button" className="text-brand underline-offset-4 hover:underline" onClick={() => invoke("open_cloudflare_tokens")}>{t("Open Cloudflare")}</button>
      </p>
      <div className="flex gap-2">
        <input type="password" autoComplete="off" spellCheck={false} value={token} onChange={(e) => setToken(e.target.value)} placeholder={t("API token")} aria-label={t("Cloudflare API token")} className={field} />
        <input value={gateway} onChange={(e) => setGateway(e.target.value)} placeholder={t("Gateway id (optional)")} aria-label={t("AI Gateway id")} className={field} />
      </div>
      {accounts && (
        <select value={account ?? ""} onChange={(e) => setAccount(e.target.value)} aria-label={t("Cloudflare account")} className={field}>
          {accounts.map(([id, name]) => <option key={id} value={id}>{name}</option>)}
        </select>
      )}
      <div className="flex items-center gap-3">
        <Button variant="secondary" size="sm" type="submit" disabled={busy || !token.trim()}>{t("Connect")}</Button>
        {msg && <p className="text-xs text-muted-foreground">{msg}</p>}
      </div>
    </form>
  )
}
