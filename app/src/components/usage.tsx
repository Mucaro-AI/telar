// What sessions used and cost, by day, model and project (`telar usage` in the app).
import * as React from "react"
import { ChartBar } from "@phosphor-icons/react"
import { invoke } from "@tauri-apps/api/core"
import { EmptyState } from "@/components/ui/empty-state"
import { Sheet } from "@/components/ui/modal-sheet"
import { Segmented } from "@/components/ui/segmented-control"
import { UsageSummary } from "@/components/ui/usage-summary"
import { lang, t, ui } from "@/lib/i18n"

type Sum = { input: number; cached: number; output: number; cost: number; unpriced: number }
type Row = Sum & { name: string; sessions: number }
type Report = { days: { date: string; models: Record<string, Sum> }[]; models: Row[]; projects: Row[]; total: Sum; sessions: number }

const locale = lang === "es" ? "es" : "en-US"
const compact = new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 })
const count = (n: number) => compact.format(n).replace("K", "k") // as the summary writes it
// Most sessions cost cents or less.
const money = new Intl.NumberFormat(locale, { style: "currency", currency: "USD", maximumFractionDigits: 4 })
// The four most expensive models get the theme's chart colours, the rest are grey.
const color = (i: number) => (i < 4 ? `var(--chart-${i + 1})` : "var(--muted-foreground)")
const tokens = (s: Sum) => s.input + s.output
/** Nothing it used had a price: a cost of zero would read as free. */
const unknown = (s: Sum) => s.unpriced > 0 && s.cost === 0

export function Usage({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const [days, setDays] = React.useState<"7" | "30">("30")
  const [r, setR] = React.useState<Report | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  React.useEffect(() => {
    if (!open) return
    let current = true // a slow answer for another period must not replace this one
    invoke<Report>("usage", { days: Number(days) }).then((x) => current && (setR(x), setProblem(null)), (e) => current && setProblem(String(e)))
    return () => void (current = false)
  }, [open, days])
  /** Without the provider, unless two providers served the same model. */
  const short = (name: string) => {
    const last = name.split("/").pop()!
    return r!.models.filter((m) => m.name.split("/").pop() === last).length > 1 ? name : last
  }
  // Local and subscription models have no cost to draw, so the bars show tokens then.
  const by = r && r.total.cost > 0 ? "cost" : "tokens"

  return (
    <Sheet open={open} onOpenChange={onOpenChange} side="right" title={t("Usage")} description={t("Tokens and cost of the sessions on this computer")} labels={ui.modal} className="w-[min(40rem,calc(100vw-1rem))]">
      <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-auto px-4 pb-4">
        <Segmented className="shrink-0 self-start" label={t("Period")} value={days} onValueChange={setDays} options={[{ value: "7", label: t("7 days") }, { value: "30", label: t("30 days") }]} />
        {problem && <p role="alert" className="text-sm text-negative">{problem}</p>}
        {r && !r.sessions && !problem && <EmptyState icon={ChartBar} title={t("Nothing used in this period")} description={t("Each session's tokens and cost show here once a model has answered.")} />}
        {r && r.sessions > 0 && (
          <>
            <UsageSummary
              key={days}
              className="max-w-none shrink-0"
              title={by === "cost" ? t("Cost") : t("Tokens")}
              by={by}
              fractionDigits={4}
              locale={locale}
              labels={by === "cost" ? ui.usage : { ...ui.usage, chart: t("Daily tokens by model. Use the arrow keys to move between days.") }}
              data={{
                days: r.days.map((d) => ({ date: d.date, byModel: Object.fromEntries(Object.entries(d.models).map(([m, s]) => [m, { tokens: tokens(s), cost: s.cost }])) })),
                models: r.models.map((m, i) => ({ id: m.name, name: unknown(m) ? t("{model} (price unknown)", { model: short(m.name) }) : short(m.name), color: color(i) })),
              }}
            />
            <dl className="grid shrink-0 grid-cols-2 gap-2 text-sm sm:grid-cols-4">
              {[
                [t("Input"), count(r.total.input)],
                [t("From cache"), new Intl.NumberFormat(locale, { style: "percent" }).format(r.total.input ? r.total.cached / r.total.input : 0)],
                [t("Output"), count(r.total.output)],
                [t("Sessions"), count(r.sessions)],
              ].map(([k, v]) => (
                <div key={k} className="rounded-xl bg-surface/60 px-3 py-2">
                  <dt className="text-xs text-muted-foreground">{k}</dt>
                  <dd className="tabular-nums">{v}</dd>
                </div>
              ))}
            </dl>
            {r.total.unpriced > 0 && <p className="shrink-0 rounded-xl bg-surface-inset px-3 py-2 text-xs text-muted-foreground">{t("The provider gave no price for {n} tokens, so the real cost is higher than shown.", { n: count(r.total.unpriced) })}</p>}
            <section className="flex shrink-0 flex-col gap-1">
              <h3 className="px-1 text-xs font-medium text-muted-foreground">{t("Projects")}</h3>
              <ul className="flex flex-col gap-1">
                {r.projects.map((p) => (
                  <li key={p.name} className="flex items-baseline gap-3 rounded-xl bg-surface/60 px-3 py-2 text-sm">
                    <span className="min-w-0 flex-1 truncate" title={p.name}>{p.name.split("/").pop() || p.name}</span>
                    <span className="font-mono text-[0.8125rem] text-muted-foreground tabular-nums">{count(tokens(p))}</span>
                    <span className="w-24 text-end font-mono text-[0.8125rem] tabular-nums">{unknown(p) ? t("unknown") : money.format(p.cost)}</span>
                  </li>
                ))}
              </ul>
            </section>
          </>
        )}
      </div>
    </Sheet>
  )
}
