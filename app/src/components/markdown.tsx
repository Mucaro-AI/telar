import * as React from "react"
import { createPortal } from "react-dom"
import { Check, Copy, ImageSquare } from "@phosphor-icons/react"
import { invoke } from "@tauri-apps/api/core"

import { IconButton } from "@/components/ui/action-button"
import { t } from "@/lib/i18n"
import { blockReader, calmTail, cells, paint, parseInline, type Block, type Inline, type Item, type Paint } from "@/lib/markdown"
import { cn } from "@/lib/utils"

/** An agent's Markdown as React elements. HTML in it shows as text and pictures as links, so a
 *  reply can never run code or load anything.
 *
 *  `caret` (the blinking streaming caret) marks text that is still arriving: it sits at the end
 *  of the last block, and new words fade in. */
export function Markdown({ text, caret, className }: { text: string; caret?: React.ReactNode; className?: string }) {
  return (
    <div className={cn("min-w-0 text-sm leading-6", className)}>
      <Blocks src={caret ? calmTail(text) : text} caret={caret} depth={0} />
    </div>
  )
}

/** The first line of a longer Markdown text, for places with room for one line. */
export function MarkdownLine({ text }: { text: string }) {
  return <Text src={(/\S[^\n]*/.exec(text)?.[0] ?? "").replace(/^(?:#{1,6}|>|[-*+])[ \t]+/, "")} />
}

/** True once the text around it is on screen: only words that arrive later fade in, not the ones
 *  a message is opened or scrolled back with. */
const Arriving = React.createContext(false)

const Blocks = React.memo(function Blocks({ src, caret, depth, tight }: { src: string; caret?: React.ReactNode; depth: number; tight?: boolean }) {
  const [read] = React.useState(() => blockReader(depth))
  const blocks = read(src)
  const [shown, setShown] = React.useState(false)
  // eslint-disable-next-line react-hooks/set-state-in-effect -- the first paint is what this waits for
  React.useEffect(() => setShown(true), [])
  const outer = React.useContext(Arriving)
  return (
    <Arriving value={outer || (shown && Boolean(caret))}>
      <div className={cn("flex min-w-0 flex-col", tight ? "gap-1" : "gap-3")}>
        {blocks.map((b, i) => (
          <BlockView key={i} b={b} depth={depth} caret={i === blocks.length - 1 ? caret : undefined} />
        ))}
        {/* An empty reply, or one that ends in a rule, has no text for the caret to follow. */}
        {caret && (!blocks.length || blocks[blocks.length - 1].t === "hr") && <p>{caret}</p>}
      </div>
    </Arriving>
  )
})

const HEADINGS = ["text-lg leading-7", "text-base", "text-[0.9375rem]", "text-sm", "text-sm", "text-sm text-muted-foreground"]

const BlockView = React.memo(function BlockView({ b, caret, depth }: { b: Block; caret?: React.ReactNode; depth: number }) {
  switch (b.t) {
    case "p":
      return (
        <p dir="auto" className="text-pretty break-words">
          <Text src={b.text} caret={caret} />
        </p>
      )
    case "h": {
      const H = `h${b.level}` as "h1"
      return (
        <H dir="auto" className={cn("mt-2 font-semibold text-balance break-words first:mt-0", HEADINGS[b.level - 1])}>
          <Text src={b.text} caret={caret} />
        </H>
      )
    }
    case "code":
      return <Code code={b.text} lang={b.lang} caret={caret} />
    case "quote":
      return (
        <blockquote dir="auto" className="rounded-xl bg-foreground/[0.04] px-3.5 py-2.5 text-foreground/80">
          <Blocks src={b.src} caret={caret} depth={depth + 1} />
        </blockquote>
      )
    case "list": {
      const List = b.ordered ? "ol" : "ul"
      const digits = String(b.start + b.items.length - 1).length
      return (
        <List
          dir="auto"
          start={b.ordered ? b.start : undefined}
          style={b.ordered ? { paddingInlineStart: `${Math.max(1.5, digits * 0.6 + 0.9)}rem` } : undefined}
          className={cn("flex min-w-0 flex-col marker:text-muted-foreground marker:tabular-nums", b.ordered ? "list-decimal" : "list-disc ps-5", b.loose ? "gap-3" : "gap-1")}
        >
          {b.items.map((it, i) => (
            <ItemView key={i} src={it.src} task={it.task} depth={depth} tight={!b.loose} caret={i === b.items.length - 1 ? caret : undefined} />
          ))}
        </List>
      )
    }
    case "table":
      return (
        <div tabIndex={0} role="group" aria-label={t("Table")} className={cn("max-w-full overflow-x-auto rounded-xl bg-foreground/[0.04] py-1", focus)}>
          <table className="min-w-full text-[0.8125rem] leading-5">
            <thead className="text-muted-foreground">
              <Row src={b.head} align={b.align} head caret={b.rows.length ? undefined : caret} />
            </thead>
            <tbody>
              {b.rows.map((r, i) => (
                <Row key={i} src={r} align={b.align} caret={i === b.rows.length - 1 ? caret : undefined} />
              ))}
            </tbody>
          </table>
        </div>
      )
    case "hr":
      return <hr className="my-1 border-border" />
  }
})

const ItemView = React.memo(function ItemView({ src, task, depth, tight, caret }: Item & { depth: number; tight: boolean; caret?: React.ReactNode }) {
  const body = <Blocks src={src} caret={caret} depth={depth + 1} tight={tight} />
  if (task === undefined) return <li className="ps-1">{body}</li>
  return (
    <li className="-ms-5 flex list-none gap-2">
      <span role="img" aria-label={task ? t("Done") : t("To do")} className={cn("mt-1 flex size-4 shrink-0 items-center justify-center rounded-[0.3125rem]", task ? "bg-brand text-brand-foreground" : "bg-foreground/15")}>
        {task && <Check weight="bold" className="size-3" aria-hidden="true" />}
      </span>
      <div className="min-w-0 flex-1">{body}</div>
    </li>
  )
})

const Row = React.memo(function Row({ src, align, head, caret }: { src: string; align: string; head?: boolean; caret?: React.ReactNode }) {
  const all = cells(src)
  const n = align.length
  // A row with too many pipes keeps its text: the rest goes in the last column.
  const row = all.length > n ? [...all.slice(0, n - 1), all.slice(n - 1).join(" | ")] : all
  const last = Math.min(row.length, n) - 1
  const Cell = head ? "th" : "td"
  return (
    <tr>
      {Array.from({ length: n }, (_, i) => (
        <Cell key={i} dir="auto" scope={head ? "col" : undefined} className={cn("max-w-md min-w-16 px-3.5 py-1.5 align-top break-words", head && "font-medium whitespace-nowrap", { s: "text-start", c: "text-center", e: "text-end" }[align[i]])}>
          <Text src={row[i] ?? ""} caret={i === last ? caret : undefined} />
        </Cell>
      ))}
    </tr>
  )
})

/* ---------------- text ---------------- */

const focus = "outline-none focus-visible:ring-2 focus-visible:ring-brand"
// Mixed towards the text colour, so it stays readable in themes with a deep accent.
const LINK = "rounded-sm text-[color-mix(in_oklab,var(--brand)_60%,var(--foreground))] underline decoration-current/40 underline-offset-[3px] hover:decoration-current"

function Text({ src, caret }: { src: string; caret?: React.ReactNode }) {
  // Words that have faded in keep their elements when the block is finished, so nothing jumps.
  const arriving = React.useContext(Arriving)
  const [fade] = React.useState(arriving)
  const live = Boolean(caret)
  const nodes = React.useMemo(() => parseInline(src, live), [src, live])
  return (
    <>
      <Nodes nodes={nodes} fade={fade || live} />
      {caret}
    </>
  )
}

function Nodes({ nodes, fade, inLink }: { nodes: Inline[]; fade: boolean; inLink?: boolean }) {
  return nodes.map((n, i) => {
    if (typeof n === "string") return <Words key={i} text={n} fade={fade} />
    switch (n.t) {
      case "br":
        return <br key={i} />
      case "code":
        return (
          <code key={i} dir="ltr" className="rounded-md bg-foreground/[0.07] px-1 py-px font-mono text-[0.75rem]">
            <Words text={n.text} fade={fade} />
          </code>
        )
      case "strong":
        return (
          <strong key={i} className="font-semibold">
            <Nodes nodes={n.kids} fade={fade} inLink={inLink} />
          </strong>
        )
      case "em":
      case "del": {
        const Tag = n.t
        return (
          <Tag key={i}>
            <Nodes nodes={n.kids} fade={fade} inLink={inLink} />
          </Tag>
        )
      }
      case "link": {
        const kids = n.kids.length ? <Nodes nodes={n.kids} fade={fade} inLink /> : (n.href ?? n.target)
        if (inLink) return <React.Fragment key={i}>{kids}</React.Fragment>
        return (
          <Link key={i} href={n.href} target={n.target}>
            {n.image && <ImageSquare weight="fill" role="img" aria-label={t("Image")} className="me-1 inline size-3.5 align-[-0.125em]" />}
            {kids}
          </Link>
        )
      }
    }
  })
}

function Words({ text, fade }: { text: string; fade: boolean }) {
  if (!fade) return text
  return (text.match(/\S+\s*|\s+/g) ?? []).map((w, i) => <Word key={i}>{w}</Word>)
}

function Word({ children }: { children: string }) {
  const arriving = React.useContext(Arriving)
  const [cls] = React.useState(arriving ? "animate-in fade-in duration-250 ease-out" : undefined)
  return <span className={cls}>{children}</span>
}

/* ---------------- links ---------------- */

const inApp = "__TAURI_INTERNALS__" in window

/** A link shows its real address while hovered or focused. In the app it has no `href` at all, so
 *  no click, drag or menu can take the window to another page: the address goes to the system
 *  browser through `open_url`, which checks it again. */
function Link({ href, target, children }: { href: string | null; target?: string; children: React.ReactNode }) {
  const [over, setOver] = React.useState(false)
  const id = React.useId()
  if (!href)
    // Not an address we open (a file, a script) or not all here yet: its text, and what it pointed to.
    return (
      <span className={target ? undefined : LINK}>
        {children}
        {target && <span className="text-muted-foreground"> ({target})</span>}
      </span>
    )
  const open = () => void invoke("open_url", { url: href }) // a failure reaches the log through main.tsx
  return (
    <a
      {...(inApp ? { role: "link", tabIndex: 0, onClick: open, onKeyDown: (e: React.KeyboardEvent) => e.key === "Enter" && open() } : { href, target: "_blank", rel: "noreferrer" })}
      aria-describedby={over ? id : undefined}
      onPointerEnter={() => setOver(true)}
      onPointerLeave={() => setOver(false)}
      onFocus={() => setOver(true)}
      onBlur={() => setOver(false)}
      className={cn("cursor-pointer", LINK, focus)}
    >
      {children}
      {over &&
        createPortal(
          <span id={id} role="tooltip" dir="ltr" className="pointer-events-none fixed start-3 bottom-3 z-50 line-clamp-3 max-w-[min(40rem,calc(100vw-1.5rem))] rounded-lg bg-surface-raised px-2.5 py-1.5 font-mono text-xs break-all text-foreground">
            {href}
          </span>,
          document.body,
        )}
    </a>
  )
}

/* ---------------- code ---------------- */

// Half-way to the text colour: every theme keeps its own hues, and none drops far below the
// contrast of its plain text.
const PAINT: Record<Paint, string> = {
  comment: "text-foreground/75",
  keyword: "text-[color-mix(in_oklab,var(--brand)_45%,var(--foreground))]",
  string: "text-[color-mix(in_oklab,var(--positive)_45%,var(--foreground))]",
  number: "text-[color-mix(in_oklab,var(--warning)_45%,var(--foreground))]",
  add: "text-[color-mix(in_oklab,var(--positive)_45%,var(--foreground))]",
  remove: "text-[color-mix(in_oklab,var(--negative)_45%,var(--foreground))]",
}

function Code({ code, lang, caret }: { code: string; lang: string; caret?: React.ReactNode }) {
  const runs = React.useMemo(() => paint(code, lang), [code, lang])
  return (
    <div dir="ltr" className="min-w-0 rounded-xl bg-foreground/[0.04]">
      <div className="flex h-8 items-center justify-between ps-3.5 pe-1 text-xs text-muted-foreground">
        <span className="truncate font-mono">{lang}</span>
        <CopyCode code={code} />
      </div>
      <pre tabIndex={0} role="group" aria-label={lang || t("Code")} className={cn("overflow-x-auto rounded-xl px-3.5 pt-0.5 pb-3 font-mono text-[0.8125rem] leading-5", focus)}>
        <code>
          {runs.map(([s, kind], i) => (kind ? <span key={i} className={PAINT[kind]}>{s}</span> : s))}
          {caret}
          {!code && !caret && "\n"}
        </code>
      </pre>
    </div>
  )
}

function CopyCode({ code }: { code: string }) {
  const [copied, setCopied] = React.useState(false)
  React.useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 1600)
    return () => clearTimeout(timer)
  }, [copied])
  return (
    <IconButton
      icon={copied ? Check : Copy}
      iconWeight={copied ? "bold" : "fill"}
      label={copied ? t("Copied") : t("Copy code")}
      onClick={() => navigator.clipboard.writeText(code).then(() => setCopied(true), () => {})}
      className={cn("size-7", copied && "text-positive hover:text-positive")}
    />
  )
}
