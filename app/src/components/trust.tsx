// Trusting a project folder: what its own files would run is listed first, and trusting is a
// second, separate press. The core checks that the files are still the ones listed.
import * as React from "react"
import { ShieldCheck, ShieldWarning } from "@phosphor-icons/react"
import { Button } from "@/components/ui/action-button"
import { shell, type Review } from "@/lib/shell"
import { t } from "@/lib/i18n"

const base = (p: string) => p.split("/").filter(Boolean).pop() ?? p

export function Trust({ cwd, trusted, onChanged }: { cwd: string; trusted: boolean; onChanged: () => void }) {
  const [review, setReview] = React.useState<Review | null>(null)
  const [busy, setBusy] = React.useState(false)
  const [problem, setProblem] = React.useState<string | null>(null)
  const [changed, setChanged] = React.useState(false)
  React.useEffect(() => {
    let on = true
    if (!trusted) shell.review(cwd).then((r) => on && setChanged(r.changed), () => {})
    return () => void (on = false)
  }, [cwd, trusted])
  const heading = React.useRef<HTMLHeadingElement>(null)
  // Focus goes to the list, not to the button that trusts it.
  React.useEffect(() => void heading.current?.focus(), [review])

  const run = (p: Promise<unknown>) => {
    setBusy(true)
    setProblem(null)
    p.catch((e) => setProblem(String(e))).finally(() => setBusy(false))
  }
  const open = () => run(shell.review(cwd).then(setReview))
  const set = (seen: Review | null) => run(shell.trust(cwd, seen).then(() => (setReview(null), onChanged())))

  const list = (title: string, kind: Review["items"][number]["kind"]) => {
    const items = review?.items.filter((i) => i.kind === kind) ?? []
    return items.length > 0 && (
      <section className="flex flex-col gap-1">
        <h4 className="text-xs font-medium text-muted-foreground">{title}</h4>
        <ul className="flex flex-col gap-1">
          {items.map((item, i) => (
            <li key={i} className="rounded-lg bg-surface-inset px-2.5 py-1.5">
              {review?.new.includes(item.mark) && <span className="me-1.5 text-xs font-medium text-warning">{t("New or changed")}</span>}
              {kind !== "settings" && <span className="text-xs text-muted-foreground">{item.name}</span>}
              {item.text && <code className="block font-mono text-xs break-all whitespace-pre-wrap">{item.text}</code>}
            </li>
          ))}
        </ul>
      </section>
    )
  }
  const parents = review?.trusted_by.filter((p) => p !== review.folder) ?? []

  return (
    <div className="flex flex-col gap-3 rounded-2xl bg-surface p-3.5 text-sm">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        {trusted ? <ShieldCheck weight="fill" className="size-5 shrink-0 text-positive" /> : <ShieldWarning weight="fill" className="size-5 shrink-0 text-warning" />}
        <p className="min-w-48 flex-1">
          {trusted
            ? t("You trust this folder: its own hooks, MCP servers and settings are on.")
            : changed
              ? t("You haven't reviewed this folder's hooks, MCP servers and settings as they are now, so they are off until you do.")
              : t("This folder isn't trusted, so its own hooks, MCP servers and settings stay off.")}
        </p>
        {!review && <Button variant="secondary" disabled={busy} onClick={open}>{t(trusted ? "Review or withdraw" : "Review")}</Button>}
      </div>
      {review && (
        <>
          <h3 ref={heading} tabIndex={-1} className="font-medium outline-none">
            {t(trusted ? "What {folder} runs on your computer" : "What {folder} would run on your computer", { folder: base(review.folder) })}
          </h3>
          {list(t("Hooks, run by themselves while the agent works"), "hook")}
          {list(t("MCP servers, started with each session"), "mcp")}
          {list(t("Its settings file, .telar/settings.toml, which overrides yours"), "settings")}
          {list(t("Slash commands that run shell commands"), "command")}
          {list(t("Recipes that choose their own permission mode"), "recipe")}
          {review.gone.length > 0 && <p className="text-xs text-warning">{t("Gone since you trusted it: {list}.", { list: review.gone.join(", ") })}</p>}
          {!review.items.some((i) => i.kind === "hook" || i.kind === "mcp") && <p className="text-muted-foreground">{t("It has no hooks or MCP servers of its own now. If it gets some, they stay off until you review them.")}</p>}
          <p className="text-xs text-muted-foreground">
            {review.lsp.length > 0 && <>{t("Language servers check edited files, and some run the project's build scripts: {list}.", { list: review.lsp.join(", ") })} </>}
            {t("Applies to sessions you start from now on.")}
          </p>
          {trusted && parents.length > 0 && <p className="text-xs text-warning">{t("It is trusted through {folder}. Withdrawing stops trusting everything in there.", { folder: parents.join(", ") })}</p>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="quiet" onClick={() => setReview(null)}>{t(trusted ? "Close" : "Don't trust")}</Button>
            {trusted
              ? <Button variant="danger" disabled={busy} onClick={() => set(null)}>{t("Withdraw trust")}</Button>
              : <Button variant="primary" disabled={busy} onClick={() => set(review)}>{t("Trust this folder")}</Button>}
          </div>
        </>
      )}
      {problem && <p role="alert" className="text-xs text-negative">{problem}</p>}
    </div>
  )
}
