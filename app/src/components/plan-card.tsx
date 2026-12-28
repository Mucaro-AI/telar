import * as React from "react"
import { CaretRight, ListChecks, PencilSimple } from "@phosphor-icons/react"

import { Markdown } from "@/components/markdown"
import { Button } from "@/components/ui/action-button"
import { Kbd, KeyCombo } from "@/components/ui/key-hint"
import { useApprovalKeys, useFocusBack } from "@/hooks/use-approval-keys"
import { t, ui } from "@/lib/i18n"
import { actions, type Mode, type PlanAnswer, type State, type ToolPart } from "@/lib/session"

const FIELD = "w-full resize-none rounded-xl bg-surface-inset px-3 py-2.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-brand"

/** A `submit_plan` call: the plan with its answers while it waits, one line that opens afterwards. */
export function PlanCard({ part, review }: { part: ToolPart; review: State["review"] }) {
  const sent = String(part.args.plan ?? "")
  const answer = part.args.__plan as PlanAnswer | undefined
  const running = part.args.__status === "running"
  if (review && running) return <Review key={review.seq} sent={sent} modes={review.modes} />
  const plan = answer?.plan ?? sent
  const same = plan.trim() === sent.trim()
  const title =
    answer?.decision === "allow"
      ? t(same ? "Plan approved" : "Plan approved, with your changes")
      : answer?.decision === "deny"
        ? t("Plan sent back with a comment")
        : t(running ? "Plan" : "Plan, not approved")
  const mode = answer?.mode === "accept-edits" ? t("Accept edits") : answer?.mode ? t("Ask first") : null
  return (
    // A plan nobody answered stays open: it is still to be read.
    <details open={!answer || answer.decision === "ask"} className="group rounded-xl bg-surface/60 text-sm">
      <summary className="flex cursor-pointer list-none items-center gap-3 rounded-xl px-3.5 py-2.5 outline-none focus-visible:ring-2 focus-visible:ring-brand">
        <ListChecks className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        <span className="min-w-0 truncate">{title}</span>
        <span className="ms-auto flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
          {mode}
          <CaretRight className="size-3.5 transition-transform group-open:rotate-90" aria-hidden="true" />
        </span>
      </summary>
      <div className="flex flex-col gap-3 px-3.5 pt-1 pb-3.5">
        {answer?.comment && <p dir="auto" className="rounded-xl bg-foreground/[0.04] px-3 py-2 [overflow-wrap:anywhere] whitespace-pre-wrap text-muted-foreground">{answer.comment}</p>}
        <Markdown text={plan} />
      </div>
    </details>
  )
}

function Review({ sent, modes }: { sent: string; modes: Mode[] }) {
  const ref = React.useRef<HTMLDivElement>(null)
  useFocusBack(ref)
  const [plan, setPlan] = React.useState(sent)
  const [comment, setComment] = React.useState("")
  const [field, setField] = React.useState<"plan" | "comment" | null>(null)
  const edited = plan.trim() !== sent.trim()
  const editing = field === "plan"
  const canApprove = plan.trim() !== ""

  // The keys answer from anywhere on the page, so the plan has to be in sight.
  // `void`: newer browsers return a promise here, which React takes for a clean-up function.
  React.useEffect(() => void ref.current?.scrollIntoView({ block: "nearest" }), [])

  const approve = (mode: Mode) => {
    if (canApprove && modes.includes(mode)) actions.reviewPlan({ mode, edited: edited ? plan : undefined })
  }
  const revise = () => {
    if (!comment.trim()) return
    // Changes made before the comment go along, so they aren't lost.
    actions.reviewPlan({ comment: edited ? `${comment.trim()}\n\nStart from my version of the plan:\n\n${plan}` : comment })
  }
  // Closes the field and keeps what is in it. The card takes the focus, so the keys work again.
  const close = () => (setField(null), ref.current?.focus())
  // The same keys as an approval: Y asks before each step, A accepts edits, N says what to change.
  // Not over a comment being written, which an approval would drop.
  const place = useApprovalKeys(modes.includes("accept-edits"), (d) => {
    if (d === "deny") setField("comment")
    else if (field !== "comment") approve(d === "allow" ? "ask" : "accept-edits")
  })
  const hint = (page: string, composer?: string) => (place === "page" ? <Kbd className="text-current">{page}</Kbd> : place === "empty-composer" && composer ? <KeyCombo keys={composer} labels={ui.keys} className="[&_kbd]:text-current" /> : null)
  const onFieldKey = (e: React.KeyboardEvent) => {
    if (e.nativeEvent.isComposing) return
    const send = field === "comment" && e.key === "Enter" && (e.ctrlKey || e.metaKey)
    if (!send && e.key !== "Escape") return
    e.preventDefault()
    e.stopPropagation()
    if (send) revise()
    else close()
  }

  return (
    <div ref={ref} tabIndex={-1} role="alertdialog" aria-label={t("Plan to approve")} className="flex flex-col gap-3 rounded-2xl bg-surface-raised p-4 outline-none">
      <p className="flex items-center gap-2.5 text-sm">
        <ListChecks className="size-4 shrink-0 text-warning" aria-hidden="true" />
        {t("Plan to approve")}
        {edited && <span className="text-xs text-muted-foreground">{t("With your changes")}</span>}
      </p>
      {editing ? (
        <textarea autoFocus dir="auto" value={plan} onChange={(e) => setPlan(e.target.value)} onKeyDown={onFieldKey} rows={Math.min(24, plan.split("\n").length + 2)} aria-label={t("The plan, as Markdown")} className={`${FIELD} font-mono text-[0.8125rem] leading-5`} />
      ) : (
        <Markdown text={plan} />
      )}
      {field === "comment" ? (
        <form className="flex flex-col gap-2" onSubmit={(e) => (e.preventDefault(), revise())}>
          <textarea autoFocus dir="auto" value={comment} onChange={(e) => setComment(e.target.value)} onKeyDown={onFieldKey} rows={3} placeholder={t("What should be different?")} aria-label={t("What should be different?")} className={FIELD} />
          <div className="flex items-center justify-end gap-1">
            <Button variant="quiet" size="sm" onClick={close}>{t("Back to the plan")}</Button>
            <Button variant="primary" size="sm" type="submit" disabled={!comment.trim()}>{t("Send")} <KeyCombo keys="mod+enter" labels={ui.keys} className="[&_kbd]:text-current" /></Button>
          </div>
        </form>
      ) : (
        <div className="flex flex-wrap items-center gap-1">
          <Button variant="quiet" size="sm" onClick={() => setField("comment")}>{t("Change something")} {hint("N", "esc")}</Button>
          <Button variant="quiet" size="sm" icon={PencilSimple} onClick={() => (editing ? close() : setField("plan"))}>{t(editing ? "Done editing" : "Edit plan")}</Button>
          <div className="ms-auto flex flex-wrap items-center justify-end gap-1">
            {modes.includes("accept-edits") && <Button variant="secondary" size="sm" disabled={!canApprove} onClick={() => approve("accept-edits")}>{t("Approve and accept edits")} {hint("A")}</Button>}
            {modes.includes("ask") && <Button variant="primary" size="sm" disabled={!canApprove} onClick={() => approve("ask")}>{t("Approve, ask before each step")} {hint("Y", "mod+enter")}</Button>}
            {!modes.length && <p className="text-xs text-muted-foreground">{t("The managed policy allows no mode that could carry out this plan.")}</p>}
          </div>
        </div>
      )}
    </div>
  )
}
