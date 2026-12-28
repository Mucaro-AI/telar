// Skills & hooks: what this project's harness gives the agent, by kind. What the project's
// own files would run is reviewed and trusted here too.
import * as React from "react"
import { Lightning, MagnifyingGlass, Plug, PuzzlePiece, Robot, Sparkle, Terminal } from "@phosphor-icons/react"
import { Button } from "@/components/ui/action-button"
import { ClaudePlugins } from "@/components/claude-plugins"
import { McpServers, NEEDED } from "@/components/mcp-servers"
import { SkillCheck } from "@/components/skill-check"
import { Trust } from "@/components/trust"
import { field, Group, Loading, Nothing, Page, Problem, Row, Section, type PageProps } from "@/components/page"
import { actions, type Harness, type InstalledSkill, type McpStatus, type SkillReport } from "@/lib/session"
import { t } from "@/lib/i18n"

const base = (p: string) => p.split("/").filter(Boolean).pop() ?? p
/** From here on a list is long enough to search in. */
const MANY = 10
type Tab = "skills" | "commands" | "agents" | "hooks" | "mcp" | "plugins"

export function Installed({ cwd, live, onDraft, ...page }: PageProps & { cwd: string; live: McpStatus[] | null; /** Puts a text in the composer and goes there. */ onDraft: (text: string) => void }) {
  const [h, setH] = React.useState<Harness | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  const [tab, setTab] = React.useState<Tab>("skills")
  const load = React.useCallback(() => {
    if (cwd) actions.harness(cwd).then((x) => (setH(x), setProblem(null)), (e) => setProblem(String(e)))
  }, [cwd])
  React.useEffect(load, [load])
  // Reads every session log, so it comes in after the page is there.
  const [check, setCheck] = React.useState<{ cwd: string; report?: SkillReport; away: string[]; problem?: string } | null>(null)
  const checked = React.useRef<HTMLDivElement>(null)
  const ready = h != null && tab === "skills"
  React.useEffect(() => {
    if (!ready || check?.cwd === cwd) return
    let live = true
    actions.checkSkills(cwd).then((report) => live && setCheck({ cwd, report, away: [] }), (e) => live && setCheck({ cwd, away: [], problem: String(e) }))
    return () => void (live = false)
  }, [ready, check, cwd])
  const found = check?.cwd === cwd ? check : null
  const here = (s: InstalledSkill) => !found?.away.includes(s.name)
  const notes = found?.report ? found.report.stale.filter(here).length + found.report.alike.filter((p) => p.every(here)).length : 0
  const skills = h?.commands.filter((c) => c.skill) ?? []
  const commands = h?.commands.filter((c) => !c.skill) ?? []
  const plugins = h?.plugins.filter((p) => !p.claude) ?? []
  const signIn = h?.mcp.some((m) => !m.signed_in && live?.some((x) => x.server === m.name && x.error === NEEDED))

  return (
    <Page
      {...page}
      title={t("Skills & hooks")}
      description={t("What the agent can use in {project}, and what runs around it.", { project: base(cwd) || t("your project") })}
      tabs={[
        { id: "skills", label: t("Skills"), count: skills.length },
        { id: "commands", label: t("Commands"), count: commands.length },
        { id: "agents", label: t("Subagents"), count: h?.agents.length },
        { id: "hooks", label: t("Hooks"), count: h?.hooks.length },
        { id: "mcp", label: t("MCP servers"), count: h?.mcp.length, alert: signIn },
        { id: "plugins", label: t("Plugins"), count: h?.plugins.length },
      ]}
      tab={tab}
      onTab={setTab}
    >
      {problem && <Problem>{problem}</Problem>}
      {!h && !problem && cwd && <Loading />}
      {h && <Trust key={cwd} cwd={cwd} trusted={h.trusted} onChanged={() => (load(), void actions.loadDefaults())} />}
      {h && tab === "skills" && (
        <Section
          hint={t("Instructions the agent reads when a task calls for them. You can also start one yourself.")}
          action={notes > 0 && (
            <Button variant="quiet" onClick={() => (checked.current?.scrollIntoView(), checked.current?.focus({ preventScroll: true }))}>
              {t(notes === 1 ? "1 suggestion" : "{n} suggestions", { n: notes })}
            </Button>
          )}
        >
          {skills.length ? <Found key="skills" rows={skills.map((c) => ({ name: c.name, detail: c.description, use: () => onDraft(`/${c.name} `) }))} />
            : <Nothing icon={Sparkle} title={t("No skills yet")} description={t("A skill is a SKILL.md file in .claude/skills that explains how to do one kind of task.")}
                action={{ label: t("Write one with the agent"), onClick: () => onDraft(t("Write a skill in .claude/skills/<name>/SKILL.md, with a name and a description at the top, that ")) }} />}
        </Section>
      )}
      {h && tab === "skills" && found && (
        <div ref={checked} tabIndex={-1} role="group" aria-label={t("Suggestions about your skills")} className="flex scroll-mt-6 flex-col gap-8 outline-none empty:hidden">
          {found.problem && <Problem>{found.problem}</Problem>}
          {found.report && <SkillCheck key={cwd} report={found.report} away={found.away} onAway={(away) => setCheck({ ...found, away })} cwd={cwd} onChanged={load} />}
        </div>
      )}
      {h && tab === "commands" && (
        <Section hint={t("Prompts you start by typing / and their name.")}>
          {commands.length ? <Found key="commands" rows={commands.map((c) => ({ name: `/${c.name}`, detail: c.description, use: () => onDraft(`/${c.name} `) }))} />
            : <Nothing icon={Terminal} title={t("No commands yet")} description={t("A command is a Markdown file in .claude/commands. Its text is sent when you type its name.")}
                action={{ label: t("Write one with the agent"), onClick: () => onDraft(t("Write a slash command in .claude/commands/<name>.md that ")) }} />}
        </Section>
      )}
      {h && tab === "agents" && (
        <Section hint={t("Helpers the agent hands a part of the work to. general-purpose and explore are always there.")}>
          {h.agents.length ? <Found key="agents" rows={h.agents.map((a) => ({ name: a.name, detail: a.description }))} />
            : <Nothing icon={Robot} title={t("No subagents of your own")} description={t("A subagent is a Markdown file in .claude/agents with its own instructions, tools and model.")}
                action={{ label: t("Write one with the agent"), onClick: () => onDraft(t("Write a subagent in .claude/agents/<name>.md, with a name and a description at the top, that ")) }} />}
        </Section>
      )}
      {h && tab === "hooks" && (
        <Section hint={t("Commands that run by themselves at set moments, such as after each edit.")}>
          {h.hooks.length ? <Found key="hooks" rows={h.hooks.map((x) => ({ name: x.matcher ? `${x.event} · ${x.matcher}` : x.event, detail: x.command, code: true }))} />
            : <Nothing icon={Lightning} title={t("No hooks")} description={t("Add them to .telar/hooks.json for this project, or to ~/.config/telar/hooks.json for all of them.")} />}
        </Section>
      )}
      {h && tab === "mcp" && (
        <Section hint={t("Servers that give the agent more tools, such as a browser or an issue tracker.")}>
          {h.mcp.length ? <McpServers key={cwd} servers={h.mcp} live={live} cwd={cwd} onChanged={load} />
            : <Nothing icon={Plug} title={t("No MCP servers")} description={t("Add them to .mcp.json for this project, or to ~/.config/telar/mcp.json for all of them.")} />}
        </Section>
      )}
      {h && tab === "plugins" && (
        <>
          {(plugins.length > 0 || h.plugins.length === 0) && (
            <Section hint={t("Skills, commands, subagents, hooks and MCP servers, installed together.")}>
              {plugins.length ? <Found key="plugins" rows={plugins.map((p) => ({ name: p.version ? `${p.name} ${p.version}` : p.name, detail: p.description || p.source }))} />
                : <Nothing icon={PuzzlePiece} title={t("No plugins")} description={t("Add one from a git repository with telar plugin add <git-url>.")} />}
            </Section>
          )}
          <ClaudePlugins plugins={h.plugins} onChanged={load} />
        </>
      )}
    </Page>
  )
}

function Found({ rows }: { rows: { name: string; detail: string; code?: boolean; use?: () => void }[] }) {
  const [q, setQ] = React.useState("")
  const shown = rows.filter((r) => `${r.name} ${r.detail}`.toLowerCase().includes(q.trim().toLowerCase()))
  return (
    <>
      {rows.length > MANY && (
        <div className="relative">
          <MagnifyingGlass aria-hidden="true" className="pointer-events-none absolute start-3 top-2.5 size-4 text-muted-foreground" />
          <input type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder={t("Search {n}", { n: rows.length })} aria-label={t("Search")} className={`${field} w-full bg-surface ps-9`} />
        </div>
      )}
      {shown.length > 0 ? (
        <Group>
          {shown.map((r, i) => (
            <Row key={i} mono title={r.name} hint={<span className={r.code ? "line-clamp-2 font-mono text-xs" : "line-clamp-2"} title={r.detail}>{r.detail}</span>}>
              {r.use && <Button variant="quiet" aria-label={t("Use {name}", { name: r.name })} onClick={r.use}>{t("Use")}</Button>}
            </Row>
          ))}
        </Group>
      ) : <p role="status" className="px-1 text-sm text-muted-foreground">{t("Nothing matches “{text}”.", { text: q.trim() })}</p>}
    </>
  )
}
