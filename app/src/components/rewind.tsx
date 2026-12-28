// Going back to one of your messages: what that does to the files, and which of the files and the
// conversation go back. The core half is src-tauri/src/rewind.rs.
import * as React from "react"
import { actions, type Change, type RewindFiles } from "@/lib/session"
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog"
import { Button } from "@/components/ui/action-button"
import { Radio, RadioGroup } from "@/components/ui/choice-controls"
import { Spinner } from "@/components/ui/loader"
import { t } from "@/lib/i18n"

/** The user's message to go back to: its number, counted from 0, and what it says and shows. */
export type Target = { session: string; n: number; text: string; images?: string[] }
type What = "both" | "conversation" | "files"
/** What went back; `files` undoes the files' half. */
export type Rewound = { conversation: boolean; files?: { before: string; after: string } }

const FATE: Record<Change["fate"], string> = { modified: t("changes back"), added: t("comes back"), deleted: t("is removed") }

/** The files that go back, and what happens to each. */
export function FileList({ files }: { files: Change[] }) {
  return (
    <ul tabIndex={0} aria-label={t("Files that go back")} className="flex max-h-56 flex-col gap-1.5 overflow-y-auto rounded-xl bg-surface-inset px-3 py-2.5 text-foreground">
      {files.map((f) => (
        <li key={f.path} className="flex items-baseline gap-3">
          <span dir="ltr" title={f.path} className="min-w-0 truncate font-mono text-[0.8125rem]">{f.path}</span>
          <span className="shrink-0 text-xs text-muted-foreground">{FATE[f.fate]}</span>
          <span className="ms-auto shrink-0 font-mono text-xs tabular-nums">
            {f.added > 0 && <span className="text-positive">+{f.added}</span>}
            {f.added > 0 && f.removed > 0 && " "}
            {f.removed > 0 && <span className="text-negative">−{f.removed}</span>}
          </span>
        </li>
      ))}
    </ul>
  )
}

export function Rewind({ target, onClose, onDone }: { target: Target | null; onClose: () => void; onDone: (what: Rewound) => void }) {
  const cancel = React.useRef<HTMLButtonElement>(null)
  // After the conversation went back, its text waits in the composer, and the button that
  // opened this is gone with its message.
  const toComposer = React.useRef(false)
  // The words stay while the dialog fades out.
  const [last, setLast] = React.useState(target)
  const [files, setFiles] = React.useState<RewindFiles | null>(null)
  const [picked, setPicked] = React.useState<What | null>(null)
  const [busy, setBusy] = React.useState(false)
  const [problem, setProblem] = React.useState<string | null>(null) // why there is no preview, or why it failed
  const [moved, setMoved] = React.useState(false)
  if (target && target !== last) {
    setLast(target)
    setFiles(null)
    setPicked(null)
    setProblem(null)
    setMoved(false)
  }
  React.useEffect(() => {
    if (!target) return
    toComposer.current = false
    let stale = false
    actions.rewindPreview(target.n).then((f) => stale || setFiles(f), (e) => stale || setProblem(String(e)))
    return () => void (stale = true)
  }, [target])

  const known = files?.state === "known" ? files : null
  const can = !!known && known.files.length > 0
  const what: What = can ? picked ?? "both" : "conversation"
  const go = async () => {
    if (!target) return
    setBusy(true)
    setProblem(null)
    try {
      let done: Rewound["files"]
      if (known && what !== "conversation") {
        const r = await actions.rewindFiles(target.n, known.seen)
        if ("changed" in r) {
          setFiles({ state: "known", ...r.changed })
          setMoved(true)
          return
        }
        done = r.done
      }
      toComposer.current = what !== "files"
      onClose()
      onDone({ conversation: what !== "files", files: done })
    } catch (e) {
      setProblem(String(e))
    } finally {
      setBusy(false)
    }
  }
  const n = known?.files.length ?? 0
  const out = known?.left_out ?? []
  return (
    <Dialog open={target != null} onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent showCloseButton={false} initialFocus={cancel} finalFocus={() => (toComposer.current && document.querySelector<HTMLElement>("[data-composer] textarea")) || true} className="gap-5 rounded-2xl p-5 sm:max-w-lg">
        <div className="flex min-w-0 flex-col gap-1.5">
          <DialogTitle className="text-base">{t("Rewind to this message?")}</DialogTitle>
          <DialogDescription className="line-clamp-2 [overflow-wrap:anywhere]">{last?.text ? `“${last.text}”` : t("Images in this message")}</DialogDescription>
        </div>
        <div className="flex min-w-0 flex-col gap-2.5 text-muted-foreground" aria-live="polite">
          {!files && !problem && <span className="flex items-center gap-2"><Spinner size="sm" label={t("Comparing the files…")} />{t("Comparing the files…")}</span>}
          {problem && <p role="alert" className="rounded-xl bg-negative/10 px-3 py-2 text-negative [overflow-wrap:anywhere]">{problem}</p>}
          {moved && <p role="alert" className="rounded-xl bg-surface-raised px-3 py-2 text-foreground">{t("Files changed while this was open, so nothing was done. This is how it looks now.")}</p>}
          {known && (n ? <p>{t(n === 1 ? "{n} file goes back to how it was, also where you or a command changed it:" : "{n} files go back to how they were, also where you or a command changed them:", { n })}</p> : <p>{t("The files are as they were at this message.")}</p>)}
          {can && <FileList files={known.files} />}
          {files?.state === "unchanged" && <p>{t("The agent has changed no files since this message.")}</p>}
          {files?.state === "unknown" && <p>{t("The files can't go back to this message: there is no checkpoint from then.")}</p>}
          {out.length > 0 && (
            <p title={out.join("\n")} className="text-xs [overflow-wrap:anywhere]">
              {t(out.length > 6 ? "Not covered by checkpoints, so left as they are: {files} and {n} more" : "Not covered by checkpoints, so left as they are: {files}", { files: out.slice(0, 6).join(", "), n: out.length - 6 })}
            </p>
          )}
        </div>
        <RadioGroup label={t("What goes back")} value={what} onValueChange={(v) => setPicked(v as What)}>
          <Radio value="both" disabled={!can} className={can ? undefined : "opacity-60"} label={t("Files and conversation")} />
          <Radio value="conversation" label={t("Only the conversation")} description={t("Your message goes back to the text field. This session stays in the list as it is.")} />
          <Radio value="files" disabled={!can} className={can ? undefined : "opacity-60"} label={t("Only the files")} />
        </RadioGroup>
        <div className="flex flex-wrap justify-end gap-2">
          <Button ref={cancel} variant="quiet" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
          <Button variant="primary" loading={busy} disabled={!files && !problem} onClick={go}>{t("Rewind")}</Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}
