// What the curator noticed about the installed skills (core curator.rs): those that went unused
// and pairs that repeat each other. It only suggests; Archive puts one of Telar's own away.
import * as React from "react"
import { Button } from "@/components/ui/action-button"
import { Group, Problem, Row, Section } from "@/components/page"
import { actions, type InstalledSkill, type SkillReport } from "@/lib/session"
import { lang, t } from "@/lib/i18n"

const date = (ms: number) => new Intl.DateTimeFormat(lang === "es" ? "es" : "en-US", { dateStyle: "medium" }).format(ms)

export function SkillCheck({ report, away, onAway, cwd, onChanged }: {
  report: SkillReport
  /** Archived here: they keep their row, so it can be undone where it was done. */
  away: string[]
  onAway: (names: string[]) => void
  cwd: string
  onChanged: () => void
}) {
  const [busy, setBusy] = React.useState<string | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  const move = (name: string) => {
    if (busy) return
    const back = away.includes(name)
    setBusy(name)
    setProblem(null)
    ;(back ? actions.restoreSkill(cwd, name) : actions.archiveSkill(cwd, name))
      .then(() => (onAway(back ? away.filter((x) => x !== name) : [...away, name]), onChanged()), (e) => setProblem(String(e)))
      .finally(() => setBusy(null))
  }
  const row = (s: InstalledSkill, facts?: string) => {
    const gone = away.includes(s.name)
    return (
      <Row
        key={s.path}
        mono
        title={s.name}
        hint={gone ? t("Archived: new sessions don't load it. To bring it back later: telar curator restore {name}", { name: s.name }) : <>{facts && <>{facts}<br /></>}<span className="font-mono text-xs">{s.path}</span></>}
      >
        {s.movable && (
          <Button variant="quiet" aria-label={t(gone ? "Undo: bring back {name}" : "Archive {name}", { name: s.name })} aria-disabled={busy !== null} onClick={() => move(s.name)}>{t(gone ? "Undo" : "Archive")}</Button>
        )}
      </Row>
    )
  }
  const { stale, alike, days } = report
  const others = [...stale, ...alike.flat()].some((s) => !s.movable)
  return (
    <>
      {problem && <Problem>{problem}</Problem>}
      {stale.length > 0 && (
        <Section title={t("Not used in {n} days", { n: days })} hint={t("No Telar session loaded these. Together they add about {n} tokens to every request.", { n: stale.reduce((n, s) => n + s.tokens, 0) })}>
          <Group>
            {stale.map((s) => row(s, s.last ? t("Last used {date} · about {n} tokens", { date: date(s.last), n: s.tokens }) : t("No use on record · about {n} tokens", { n: s.tokens })))}
          </Group>
        </Section>
      )}
      {!report.covered && report.since !== null && report.sessions > 0 && (
        <p className="px-1 text-[0.8125rem] text-pretty text-muted-foreground">{t("The session logs begin on {date}, so Telar can't tell yet which skills go unused for {n} days.", { date: date(report.since), n: days })}</p>
      )}
      {alike.length > 0 && (
        <Section title={t("Nearly the same")} hint={t("Two skills that say much the same. One of them may be enough, and every request carries both.")}>
          {alike.map(([a, b]) => <Group key={`${a.path} ${b.path}`}>{row(a)}{row(b)}</Group>)}
        </Section>
      )}
      {others && <p className="px-1 text-[0.8125rem] text-pretty text-muted-foreground">{t("Telar archives only what is in its own folders. The other skills belong to another program, which may use them, or are links.")}</p>}
    </>
  )
}
