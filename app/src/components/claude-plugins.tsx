// The plugins Claude Code has installed, each with a switch. What one would run on this
// computer is listed beside its switch, so it can be read before turning it on.
import * as React from "react"
import { Switch } from "@/components/ui/choice-controls"
import { shell } from "@/lib/shell"
import type { Harness } from "@/lib/session"
import { t } from "@/lib/i18n"

export function ClaudePlugins({ plugins, onChanged }: { plugins: Harness["plugins"]; onChanged: () => void }) {
  const [busy, setBusy] = React.useState(false)
  const [problem, setProblem] = React.useState<string | null>(null)
  const rows = plugins.filter((p) => p.claude)
  if (!rows.length) return null
  const turn = (id: string, on: boolean) => {
    setBusy(true)
    setProblem(null)
    const saved = on ? shell.add("plugins.enabled", id) : shell.drop("plugins.enabled", id)
    saved.then(onChanged, (e) => setProblem(String(e))).finally(() => setBusy(false))
  }
  return (
    <section className="flex flex-col gap-1">
      <h3 className="px-1 text-xs font-medium text-muted-foreground">{t("Plugins from Claude Code")}</h3>
      <p className="px-1 pb-1 text-xs text-muted-foreground">
        {t("Their commands work here when you type them. Turned on, the agent also sees their skills and subagents, which makes every prompt longer, and their hooks and MCP servers run, also those that a later update by Claude Code brings: Telar doesn't ask again. Applies to new sessions.")}
      </p>
      {rows.map((p) => {
        const runs = [...p.hooks, ...p.servers]
        return (
          <div key={p.claude} className="flex flex-col gap-2 rounded-xl bg-surface/60 px-3 py-2.5 text-sm">
            <Switch label={p.version ? `${p.name} ${p.version}` : p.name} description={p.description} checked={p.on} disabled={busy} onCheckedChange={(on) => turn(p.claude!, on)} />
            {runs.length > 0 && (
              <details className="text-xs text-muted-foreground">
                <summary className="w-fit cursor-pointer rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-brand">
                  {t(p.on ? "What it runs on your computer ({n})" : "What it would run on your computer ({n})", { n: runs.length })}
                </summary>
                <ul className="mt-1.5 flex flex-col gap-1">
                  {runs.map((r, i) => <li key={i} className="rounded-lg bg-surface-inset px-2.5 py-1.5 font-mono break-all whitespace-pre-wrap">{r}</li>)}
                </ul>
              </details>
            )}
          </div>
        )
      })}
      {problem && <p role="alert" className="px-1 text-xs text-negative">{problem}</p>}
    </section>
  )
}
