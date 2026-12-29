// Other coding agents that Telar can run (ACP): connecting one gets it, signs in to it and
// adds it to the models. The core does the work (core/src/agents.rs).
import * as React from "react"
import { ArrowSquareOut, Robot } from "@phosphor-icons/react"
import { Button, IconButton } from "@/components/ui/action-button"
import { field, Group, Problem, Row, Section } from "@/components/page"
import { invoke } from "@tauri-apps/api/core"
import { actions } from "@/lib/session"
import { shell, type AgentMethod, type OtherAgent } from "@/lib/shell"
import { t } from "@/lib/i18n"

type Doing = { name: string; what: "connect" | "browser" | "terminal" }
type Note = { name: string; why?: string; methods?: AgentMethod[]; again?: boolean }

export function Agents() {
  const [list, setList] = React.useState<OtherAgent[]>([])
  const [browsing, setBrowsing] = React.useState<"no" | "loading" | "yes">("no")
  const [query, setQuery] = React.useState("")
  const [all, setAll] = React.useState(false)
  const [doing, setDoing] = React.useState<Doing | null>(null)
  const [note, setNote] = React.useState<Note | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  React.useEffect(() => void shell.agentsConnected().then(setList), [])

  // Only when asked: until then nothing goes to the network.
  const browse = () => {
    setBrowsing("loading")
    setProblem(null)
    shell.agents().then((l) => (setList(l), setBrowsing("yes")), (e) => (setProblem(String(e)), setBrowsing("no")))
  }
  const changed = async () => {
    setList(await (browsing === "yes" ? shell.agents() : shell.agentsConnected()))
    await actions.init()
  }
  const step = async (d: Doing, method?: AgentMethod) => {
    setDoing(d)
    setNote(null)
    try {
      const r = method ? await shell.agentSignIn(d.name, method.id) : await shell.agentConnect(d.name)
      if (!r) return // cancelled
      if (r.state === "ready") return await changed()
      // One that needs nothing from here goes on by itself. A terminal is shown first.
      if (!method && r.methods.length === 1 && !r.methods[0].terminal) return await step({ name: d.name, what: "browser" }, r.methods[0])
      setNote({ name: d.name, methods: r.methods, again: !!method })
    } catch (e) {
      setNote({ name: d.name, why: String(e) })
    } finally {
      setDoing(null)
    }
  }
  const remove = (name: string) => {
    setNote(null)
    shell.agentRemove(name).then(changed, (e) => setNote({ name, why: String(e) }))
  }

  const q = query.trim().toLowerCase()
  const shown = list.filter((a) => (q ? `${a.name} ${a.label} ${a.about}`.toLowerCase().includes(q) : all || a.connected || a.here || a.first))
  return (
    <Section
      title={t("Coding agents")}
      hint={t("Run Codex, Gemini CLI, OpenCode and others in Telar, with their own account. Connecting one downloads it from its maker and runs it outside Telar's sandbox.")}
      action={browsing !== "yes" && <Button variant="secondary" disabled={browsing === "loading"} onClick={browse}>{browsing === "loading" ? t("Loading…") : t("Find agents")}</Button>}
    >
      {problem && <Problem>{problem}</Problem>}
      {browsing === "yes" && <input type="search" autoFocus value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t("Search {n}", { n: list.length })} aria-label={t("Search agents")} className={field} />}
      {shown.length > 0 && (
        <Group>
          {shown.map((a) => {
            const now = doing?.name === a.name ? doing.what : null
            const mine = note?.name === a.name ? note : null
            return (
              <Row
                key={a.name}
                icon={Robot}
                title={a.label}
                hint={
                  <span role="status">
                    {now === "connect" ? t("Getting it and starting it. The first time can take a minute…")
                      : now === "browser" ? t("Finish signing in in your browser")
                      : now === "terminal" ? t("Finish signing in in the terminal window, then close it")
                      : a.connected ? <span className="flex items-center gap-1.5"><span className="size-1.5 shrink-0 rounded-full bg-positive" aria-hidden="true" />{t("Connected · in the model picker")}</span>
                      : a.no ? t("Can't be connected from here: {why}", { why: a.no })
                      : a.about}
                  </span>
                }
                below={mine && (
                  <>
                    {mine.why && <p role="alert" className="text-xs break-words whitespace-pre-wrap text-negative">{mine.why}</p>}
                    {mine.methods && <p className="text-xs text-muted-foreground">{t(mine.again ? "Not signed in yet. Try again, or pick another way:" : "Pick how to sign in:")}</p>}
                    {mine.methods?.map((m) => (
                      <div key={m.id} className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                        <Button variant="secondary" size="sm" disabled={!!doing} onClick={() => void step({ name: a.name, what: m.terminal ? "terminal" : "browser" }, m)}>{m.name}</Button>
                        <span className="min-w-0 flex-1 text-xs break-words text-muted-foreground">
                          {m.terminal ? <>{t("Opens a terminal with")} <code className="font-mono [overflow-wrap:anywhere]">{m.terminal.join(" ")}</code></> : m.about}
                        </span>
                      </div>
                    ))}
                    {mine.again && <div><Button variant="quiet" size="sm" disabled={!!doing} onClick={() => void step({ name: a.name, what: "connect" })}>{t("Check again")}</Button></div>}
                  </>
                )}
              >
                {a.site && <IconButton icon={ArrowSquareOut} label={t("Website of {name}", { name: a.label })} onClick={() => void invoke("open_url", { url: a.site })} />}
                {now ? <Button variant="quiet" onClick={() => void shell.agentCancel()}>{t("Cancel")}</Button> : (
                  <>
                    {(a.update || (!a.connected && !a.no)) && (
                      <Button variant="secondary" disabled={!!doing} title={a.how} aria-label={`${a.label}: ${t(a.update ? "Update" : "Connect")}`} onClick={() => void step({ name: a.name, what: "connect" })}>{t(a.update ? "Update" : "Connect")}</Button>
                    )}
                    {a.connected && <Button variant="quiet" disabled={!!doing} aria-label={`${a.label}: ${t("Disconnect")}`} onClick={() => remove(a.name)}>{t("Disconnect")}</Button>}
                  </>
                )}
              </Row>
            )
          })}
        </Group>
      )}
      {browsing === "yes" && q && !shown.length && <p className="px-1 text-[0.8125rem] text-muted-foreground">{t("No agent matches.")}</p>}
      {browsing === "yes" && !q && !all && shown.length < list.length && <div><Button variant="quiet" onClick={() => setAll(true)}>{t("Show all {n}", { n: list.length })}</Button></div>}
    </Section>
  )
}
