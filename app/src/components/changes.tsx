// Everything changed in the project's repository, by anyone, against the last commit: look at
// each file, commit the picked ones, push. The core half is core/src/git.rs. Renders its header
// button and the sheet it opens.
import * as React from "react"
import { invoke } from "@tauri-apps/api/core"
import { ArrowLineUp, ArrowUpRight, CaretRight, CheckCircle, FolderDashed, GitBranch, GitDiff } from "@phosphor-icons/react"
import type { State } from "@/lib/session"
import { FileChanges, type DiffHunk, type DiffLine, type FileStatus } from "@/components/ui/file-changes"
import { Sheet } from "@/components/ui/modal-sheet"
import { Button } from "@/components/ui/action-button"
import { Checkbox } from "@/components/ui/choice-controls"
import { EmptyState } from "@/components/ui/empty-state"
import { KeyCombo } from "@/components/ui/key-hint"
import { Tag } from "@/components/ui/status-pill"
import { Tooltip } from "@/components/ui/tooltip-hint"
import { Trust } from "@/components/trust"
import { t, ui } from "@/lib/i18n"

type File = { path: string; from: string | null; status: FileStatus; untracked: boolean; staged: boolean; conflict: boolean; kept: boolean; added: number; removed: number; binary: boolean; large: boolean; secret: boolean }
type Target = { from: string; remote: string; branch: string; new: boolean }
type Status = { root: string; branch: string | null; head: boolean; upstream: string | null; ahead: number | null; behind: number; files: File[]; more: number; trusted: boolean; trust: string; push: Target | null; remotes: number; pull_request: boolean }
type Diff = { hunks: (Omit<DiffHunk, "lines"> & { lines: (DiffLine & { noEol: boolean })[] })[]; binary: boolean; large: boolean; truncated: boolean }

const base = (p: string) => p.split("/").filter(Boolean).pop() ?? p
const STATUS: Record<FileStatus, { letter: string; label: string; tone: string }> = {
  added: { letter: "A", label: t("Added"), tone: "text-positive" },
  modified: { letter: "M", label: t("Modified"), tone: "text-brand" },
  deleted: { letter: "D", label: t("Deleted"), tone: "text-negative" },
  renamed: { letter: "R", label: t("Renamed"), tone: "text-muted-foreground" },
}

function Counts({ added, removed }: { added: number; removed: number }) {
  return (
    <span className="shrink-0 font-mono text-xs tabular-nums">
      {added > 0 && <span className="text-positive">+{added}</span>}
      {added > 0 && removed > 0 && " "}
      {removed > 0 && <span className="text-negative">−{removed}</span>}
    </span>
  )
}

/** Give it a `key` that changes with the folder. */
export function Changes({ s, open, onOpenChange, flash }: { s: State; open: boolean; onOpenChange: (o: boolean) => void; flash: (text: string) => void }) {
  const cwd = s.worktree?.cwd ?? s.cwd
  const [st, setSt] = React.useState<Status | null | undefined>(undefined) // null: no repository
  const [unread, setUnread] = React.useState<string | null>(null)
  const [rev, setRev] = React.useState(0)
  // By repository: a past session can show its worktree's. Only what was clicked; the rest follows its default.
  const [allPicks, setAllPicks] = React.useState<Record<string, Record<string, boolean>>>({})
  const [messages, setMessages] = React.useState<Record<string, string>>({})
  const [busy, setBusy] = React.useState<"commit" | "push" | "pr" | null>(null)
  const [failed, setFailed] = React.useState<{ title: string; text: string } | null>(null)
  const [asking, setAsking] = React.useState("") // the push waiting for a second click

  const asked = React.useRef(0)
  const load = React.useCallback(() => {
    if (!cwd) return
    const n = ++asked.current
    invoke<Status | null>("changes_status", { cwd, session: s.viewing }).then(
      // Answers can come out of order; only the latest question counts.
      (x) => n === asked.current && (setSt(x), setUnread(null), setRev(n)),
      (e) => n === asked.current && setUnread(String(e)),
    )
  }, [cwd, s.viewing])
  React.useEffect(load, [load, open, s.running])
  React.useEffect(() => {
    window.addEventListener("focus", load)
    return () => window.removeEventListener("focus", load)
  }, [load])

  const root = st?.root ?? ""
  const picks = allPicks[root] ?? {}
  const setPicks = (to: (was: Record<string, boolean>) => Record<string, boolean>) => setAllPicks((all) => ({ ...all, [root]: to(all[root] ?? {}) }))
  const message = messages[root] ?? ""
  const setMessage = (text: string) => setMessages((all) => ({ ...all, [root]: text }))
  const files = st?.files ?? []
  // A file that may hold secrets is picked one at a time, and one in conflict not at all.
  const plain = files.filter((f) => !f.secret && !f.conflict)
  const picked = files.filter((f) => picks[f.path] ?? plain.includes(f))
  const total = files.reduce((n, f) => ({ added: n.added + f.added, removed: n.removed + f.removed }), { added: 0, removed: 0 })
  const allPicked = plain.length > 0 && plain.every((f) => picked.includes(f))
  const pickAll = (on: boolean) => setPicks((was) => Object.fromEntries(files.map((f) => [f.path, on && (plain.includes(f) || !!was[f.path])])))

  const act = async (kind: NonNullable<typeof busy>, title: string, run: () => Promise<string | void>) => {
    setBusy(kind)
    setFailed(null)
    try {
      const done = await run()
      if (done) flash(done)
    } catch (e) {
      setFailed({ title, text: String(e) })
    } finally {
      setBusy(null)
      setAsking("")
      load()
    }
  }
  const ready = !!st?.trusted && !busy && picked.length > 0 && message.trim() !== ""
  const commit = () => {
    if (!ready || !st) return
    void act("commit", t("Nothing was committed"), async () => {
      const id = await invoke<string>("changes_commit", { root: st.root, paths: picked.map((f) => f.path), message })
      setMessage("")
      setPicks((was) => Object.fromEntries(Object.entries(was).filter(([path]) => !picked.some((f) => f.path === path))))
      return t(picked.length === 1 ? "Committed 1 file as {id}." : "Committed {n} files as {id}.", { n: picked.length, id })
    })
  }
  const push = st?.push ?? null
  const place = push ? `${push.remote}/${push.branch}` : ""
  const other = !!push && push.branch !== push.from // e.g. a branch made from origin/main, which it still follows
  const confirm = !!push && asking === `${push.from} ${place}` // not one agreed to for another branch
  const pushNow = () => {
    if (!st || !push) return
    if (other && !confirm) return setAsking(`${push.from} ${place}`)
    void act("push", t("Nothing was pushed"), async () => {
      await invoke("changes_push", { root: st.root, target: push })
      return t("Pushed to {place}.", { place })
    })
  }

  const chip = !!st && files.length > 0 && (
    <Tooltip side="bottom" align="end" content={<>{t("Changes")} <KeyCombo keys="mod+shift+g" labels={ui.keys} /></>}>
      <button type="button" onClick={() => onOpenChange(true)} aria-label={t(files.length + st.more === 1 ? "Changes: 1 file" : "Changes: {n} files", { n: files.length + st.more })} className="flex h-8 items-center gap-2 rounded-full bg-surface px-3 text-[0.8125rem] text-muted-foreground transition-colors hover:bg-surface-raised hover:text-foreground">
        <GitDiff className="size-4" />
        {total.added + total.removed > 0 ? <span className="hidden @xl/header:inline"><Counts {...total} /></span> : <span className="tabular-nums">{files.length}</span>}
      </button>
    </Tooltip>
  )

  const body = () => {
    if (st === undefined) return unread ? <EmptyState tone="error" title={t("Couldn't read the changes")} description={unread} onRetry={load} labels={{ retry: t("Try again") }} /> : <p role="status" className="px-3 py-10 text-center text-muted-foreground">{t("Reading changes…")}</p>
    if (st === null) return <EmptyState icon={FolderDashed} title={t("Not a git repository")} description={t("Changes shows what git tracks. Run git init in {project} to start.", { project: base(cwd) })} />
    return (
      <div className="flex flex-col gap-1">
        {unread && <p role="alert" className="rounded-xl bg-negative/10 px-3 py-2 text-negative">{unread}</p>}
        {/* Here, where it scrolls: the review can be longer than the window. */}
        {!st.trusted && footer && (
          <div className="flex flex-col gap-2 pb-2">
            <p className="px-1 text-xs text-muted-foreground">{t("Committing and pushing run this repository's own git hooks, so {folder} has to be trusted first.", { folder: st.trust })}</p>
            <Trust cwd={st.trust} trusted={false} onChanged={load} />
          </div>
        )}
        {files.length === 0 ? (
          <EmptyState icon={CheckCircle} title={t("Nothing to commit")} description={st.head ? t("Every file matches the last commit.") : t("There are no files here yet.")} />
        ) : (
          <>
            <div className="flex items-center gap-3 px-2 py-1.5 text-xs text-muted-foreground">
              <Checkbox aria-label={t("All files")} checked={allPicked ? true : picked.length ? "mixed" : false} onCheckedChange={pickAll} />
              <span className="tabular-nums">{t("{n} of {total} files picked", { n: picked.length, total: files.length })}</span>
              <span className="ms-auto"><Counts {...total} /></span>
            </div>
            <ul className="flex flex-col gap-1">
              {files.map((f) => <Row key={f.path} f={f} root={st.root} rev={rev} on={picked.includes(f)} onPick={(on) => setPicks((p) => ({ ...p, [f.path]: on }))} />)}
            </ul>
            {st.more > 0 && <p className="px-2 py-1.5 text-xs text-muted-foreground">{t("{n} more changed files are not listed and won't be committed. A .gitignore entry may be missing.", { n: st.more })}</p>}
          </>
        )}
      </div>
    )
  }

  const pushable = !!push && (push.new || st?.ahead == null || st.ahead > 0)
  const footer = st && (files.length > 0 || pushable || st.pull_request || failed) ? (
    <div className="flex w-full flex-col gap-2">
      {failed && (
        <div role="alert" className="rounded-xl bg-negative/10 px-3 py-2 text-sm">
          <p className="text-negative">{failed.title}</p>
          <pre tabIndex={0} aria-label={failed.title} className="mt-1 max-h-40 overflow-auto font-mono text-xs whitespace-pre-wrap [overflow-wrap:anywhere]">{failed.text}</pre>
        </div>
      )}
      {files.length > 0 && (
        <textarea
          value={message}
          onChange={(e) => setMessage(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "Enter" || !(e.metaKey || e.ctrlKey)) return
            e.preventDefault()
            commit()
          }}
          rows={3}
          readOnly={busy === "commit"}
          aria-label={t("Commit message")}
          placeholder={t("Commit message")}
          className="w-full resize-none rounded-xl bg-surface-inset px-3 py-2 text-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-brand"
        />
      )}
      {s.running && files.length > 0 && <p className="px-1 text-xs text-muted-foreground">{t("The agent is still working. A commit takes the files as they are at that moment.")}</p>}
      {st.head && st.branch && !push && st.remotes > 1 && <p className="px-1 text-xs text-muted-foreground">{t("{branch} has no upstream and there are several remotes. Push it once from a terminal to choose one.", { branch: st.branch })}</p>}
      <div className="flex flex-wrap items-center justify-end gap-2">
        {st.pull_request && push && (
          <Button variant="quiet" icon={ArrowUpRight} iconWeight="bold" title={t("Opens the form in your browser. Nothing is sent until you submit it there.")} loading={busy === "pr"} disabled={!!busy || !st.trusted} onClick={() => act("pr", t("Couldn't open a pull request"), () => invoke<void>("changes_pull_request", { root: st.root, target: push }))} className="max-w-full">
            <span className="min-w-0 truncate">{t("Open pull request from {place}", { place })}</span>
          </Button>
        )}
        {pushable && (
          <Button variant={confirm ? "danger" : files.length ? "quiet" : "primary"} icon={ArrowLineUp} iconWeight="bold" loading={busy === "push"} disabled={!!busy || !st.trusted} onClick={pushNow} className="max-w-full">
            <span className="min-w-0 truncate">{confirm ? t("Push {branch} onto {place}?", { branch: push!.from, place }) : t("Push to {place}", { place })}</span>
          </Button>
        )}
        {files.length > 0 && (
          <Button variant="primary" loading={busy === "commit"} disabled={!ready} onClick={commit}>
            {t(picked.length === 1 ? "Commit 1 file" : "Commit {n} files", { n: picked.length })} <KeyCombo keys="mod+enter" labels={ui.keys} className="[&_kbd]:bg-current/10 [&_kbd]:text-current" />
          </Button>
        )}
      </div>
    </div>
  ) : undefined

  return (
    <>
      {chip}
      <Sheet
        open={open}
        onOpenChange={onOpenChange}
        side="right"
        title={t("Changes")}
        description={st ? (
          <span className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <span>{base(st.root)}</span>
            <span className="flex min-w-0 items-center gap-1"><GitBranch className="size-3.5 shrink-0" /><span className="truncate">{st.branch ?? t("No branch checked out")}</span></span>
            {!!st.ahead && <span>{t("{n} to push", { n: st.ahead })}</span>}
            {st.behind > 0 && <span>{t("{n} behind {upstream}", { n: st.behind, upstream: st.upstream ?? "" })}</span>}
          </span>
        ) : t("Everything that differs from the last commit")}
        labels={ui.modal}
        footer={footer}
        className="w-[min(56rem,calc(100vw-1rem))]"
      >
        {body()}
      </Sheet>
    </>
  )
}

function Row({ f, root, rev, on, onPick }: { f: File; root: string; rev: number; on: boolean; onPick: (on: boolean) => void }) {
  const [open, setOpen] = React.useState(false)
  const id = React.useId()
  const name = f.path.replace(/[\n\r\t]/g, "␣") // a name may hold a line break
  const cut = name.lastIndexOf("/") + 1
  const s = STATUS[f.status]
  return (
    <li className="rounded-xl bg-surface/60">
      <div className="flex items-center gap-2 ps-2">
        <Checkbox checked={on} disabled={f.conflict} onCheckedChange={onPick} aria-label={t("Include {path}", { path: f.path })} />
        <button type="button" aria-expanded={open} aria-controls={id} onClick={() => setOpen((o) => !o)} className="flex min-w-0 flex-1 items-center gap-2 rounded-xl py-2 ps-2 pe-3 text-start outline-offset-[-2px]">
          <span title={s.label} className={`w-3 shrink-0 text-center font-mono text-xs font-semibold ${s.tone}`}><span aria-hidden="true">{s.letter}</span><span className="sr-only">{s.label}</span></span>
          {/* The folder gives way first, so the file's name stays readable. */}
          <span title={f.from ? `${f.from} → ${f.path}` : f.path} className="flex min-w-0 font-mono text-[0.8125rem] whitespace-pre">
            <span className="min-w-0 truncate text-muted-foreground">{name.slice(0, cut)}</span>
            <span className={`max-w-full shrink-0 truncate ${f.status === "deleted" ? "line-through decoration-foreground/30" : ""}`}>{name.slice(cut)}</span>
          </span>
          {f.untracked && <Tag className="shrink-0">{t("New")}</Tag>}
          {f.kept && <Tag className="shrink-0">{t("Stays on disk")}</Tag>}
          {f.binary && <Tag className="shrink-0">{t("Binary")}</Tag>}
          {f.large && <Tag className="shrink-0">{t("Large")}</Tag>}
          <span className="ms-auto flex shrink-0 items-center gap-2">
            <Counts added={f.added} removed={f.removed} />
            <CaretRight weight="bold" aria-hidden="true" className={`size-3 text-muted-foreground transition-transform duration-150 ${open ? "rotate-90" : "rtl:-scale-x-100"}`} />
          </span>
        </button>
      </div>
      {f.secret && <p className="ps-10 pe-3 pb-2 text-xs text-warning">{on ? t("This looks like a file with passwords or keys, and it will be in the commit.") : t("Left out: this looks like a file with passwords or keys. Tick it only if it is safe to share.")}</p>}
      {f.conflict && <p className="ps-10 pe-3 pb-2 text-xs text-negative">{t("Has merge conflicts. Resolve them before committing it.")}</p>}
      <div id={id} hidden={!open}>{open && <FileDiff f={f} root={root} rev={rev} />}</div>
    </li>
  )
}

function FileDiff({ f, root, rev }: { f: File; root: string; rev: number }) {
  const [d, setD] = React.useState<Diff | null>(null)
  const [problem, setProblem] = React.useState<string | null>(null)
  React.useEffect(() => {
    let live = true
    invoke<Diff>("changes_diff", { root, path: f.path }).then((x) => live && (setD(x), setProblem(null)), (e) => live && setProblem(String(e)))
    return () => void (live = false)
  }, [root, f.path, rev])
  const data = React.useMemo(() => {
    const line = (l: Diff["hunks"][number]["lines"][number]) => (l.noEol ? { ...l, text: `${l.text} ${t("(no line break at the end)")}` } : l)
    return d ? [{ id: f.path, path: f.path, status: f.status, hunks: d.hunks.map((h) => ({ ...h, lines: h.lines.map(line) })) }] : []
  }, [d, f.path, f.status])
  const note = problem ?? (!d ? t("Reading changes…") : d.large ? t("Too large to show here.") : d.binary ? t("A binary file, so there is no text to compare.") : d.hunks.length === 0 ? t("No lines changed: the file is empty, or only its name or permissions differ.") : null)
  return (
    <div className="px-2 pb-2">
      {f.from && <p className="px-1 pb-2 font-mono text-xs [overflow-wrap:anywhere] text-muted-foreground">{t("was {path}", { path: f.from })}</p>}
      {note ? <p className={`px-1 pb-1 text-xs ${problem ? "text-negative" : "text-muted-foreground"}`}>{note}</p> : <FileChanges readOnly data={data} labels={ui.fileChanges} />}
      {d?.truncated && <p className="px-1 pt-2 text-xs text-muted-foreground">{t("Only the first part is shown.")}</p>}
    </div>
  )
}
