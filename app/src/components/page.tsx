// The layout the app's own pages share (Board, Skills & hooks, Memory, Settings): they cover
// the thread, not the sidebar, and are all built from the same sections, groups and rows.
import * as React from "react"
import { ArrowLeft, CaretDown, type Icon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/action-button"
import { EmptyState, type EmptyStateAction } from "@/components/ui/empty-state"
import { Segmented } from "@/components/ui/segmented-control"
import { SidebarTrigger } from "@/components/ui/sidebar"
import { Skeleton } from "@/components/ui/skeleton"
import { StatusPill } from "@/components/ui/status-pill"
import { t } from "@/lib/i18n"
import { cn } from "@/lib/utils"

/** A text field or a select inside a row. */
export const field = "h-9 min-w-0 rounded-lg bg-surface-inset px-3 text-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-brand disabled:opacity-60"
/** The app's web view draws a plain `<select>` white, with the theme's light text on it. */
export function Select({ className, ...props }: React.ComponentProps<"select">) {
  return (
    <span className={cn("relative flex w-56 max-w-full", className)}>
      <select {...props} className={cn(field, "w-full appearance-none truncate pe-8")} />
      <CaretDown weight="bold" aria-hidden="true" className="pointer-events-none absolute end-3 top-3 size-3 text-muted-foreground" />
    </span>
  )
}
/** A row of a group that lays itself out. */
export const cell = "bg-surface px-4 py-3 text-sm"

export type PageProps = {
  /** The session under the page: its title, and whether it waits for an answer. */
  behind: { title: string; waiting: boolean }
  onClose: () => void
}
type Tab<T extends string> = { id: T; label: string; count?: number; /** Something in it needs you. */ alert?: boolean }

export function Page<T extends string>({ title, description, action, tabs, tab, onTab, wide, behind, onClose, children }: PageProps & {
  title: string
  description: string
  action?: React.ReactNode
  tabs?: Tab<T>[]
  tab?: T
  onTab?: (tab: T) => void
  wide?: boolean
  children: React.ReactNode
}) {
  const id = React.useId()
  const heading = React.useRef<HTMLHeadingElement>(null)
  // On its title: the first control could be one that disconnects or deletes something.
  React.useEffect(() => heading.current?.focus({ preventScroll: true }), [])
  const onKeyDown = (e: React.KeyboardEvent<HTMLElement>) => {
    const at = e.target as HTMLElement
    // Not for a menu or dialog opened from here (React passes their keys on), and not while typing.
    if (e.key !== "Escape" || e.defaultPrevented || !e.currentTarget.contains(at) || at.closest("input, textarea, select")) return
    onClose()
  }
  const column = cn("mx-auto w-full px-6", wide ? "max-w-[72rem]" : "max-w-3xl")
  return (
    <section data-page aria-labelledby={id} onKeyDown={onKeyDown} className="@container/page absolute inset-0 z-20 isolate flex animate-in flex-col bg-background duration-150 fade-in">
      <div className="flex h-14 shrink-0 items-center gap-1 px-4">
        <SidebarTrigger aria-label={t("Fold or open the sidebar")} className="-ms-1.5 text-muted-foreground md:hidden" />
        <Button variant="quiet" icon={ArrowLeft} iconWeight="bold" onClick={onClose} title={t("Back to {title}", { title: behind.title })} className="-ms-1.5 max-w-80 min-w-0 md:-ms-2.5">
          <span className="truncate">{behind.title}</span>
        </Button>
        {behind.waiting && <StatusPill tone="warning" size="sm">{t("Needs you")}</StatusPill>}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto [scrollbar-gutter:stable_both-edges]">
        <header className={cn(column, "pt-4")}>
          <div className="flex flex-wrap items-start justify-between gap-x-6 gap-y-3">
            <div className="flex min-w-60 flex-1 flex-col gap-1">
              <h1 ref={heading} id={id} tabIndex={-1} className="text-2xl leading-tight font-medium tracking-tight outline-none">{title}</h1>
              <p className="max-w-[65ch] text-sm text-pretty text-muted-foreground">{description}</p>
            </div>
            {action}
          </div>
          {tabs && (
            <div className="-mx-1 mt-5 overflow-x-auto px-1 [scrollbar-width:none]!">
              <Segmented
                size="md"
                label={title}
                value={tab}
                onValueChange={onTab}
                options={tabs.map((x) => ({
                  value: x.id,
                  label: (
                    <span className="flex items-center gap-1.5 whitespace-nowrap">
                      {x.label}
                      {!!x.count && <span className="text-xs text-muted-foreground tabular-nums">{x.count}</span>}
                      {x.alert && <span role="img" aria-label={t("Needs you")} className="size-1.5 rounded-full bg-warning" />}
                    </span>
                  ),
                }))}
              />
            </div>
          )}
        </header>
        <div className={cn(column, "flex flex-col gap-8 pt-6 pb-12")}>{children}</div>
      </div>
    </section>
  )
}

export function Section({ title, hint, action, children }: { title?: string; hint?: React.ReactNode; action?: React.ReactNode; children: React.ReactNode }) {
  return (
    <section className="flex flex-col gap-3">
      {(title || hint || action) && (
        <div className="flex items-end justify-between gap-4">
          <div className="flex min-w-0 flex-col gap-0.5">
            {title && <h2 className="text-[0.9375rem] font-medium break-words">{title}</h2>}
            {hint && <p className="max-w-[65ch] text-[0.8125rem] text-pretty text-muted-foreground">{hint}</p>}
          </div>
          {action && <div className="shrink-0">{action}</div>}
        </div>
      )}
      {children}
    </section>
  )
}

/** Rows that belong together: one rounded block, split by thin gaps instead of lines. */
export function Group({ children }: { children: React.ReactNode }) {
  return <div role="list" className="flex flex-col gap-0.5 *:rounded-md *:first:rounded-t-2xl *:last:rounded-b-2xl">{children}</div>
}

/** One thing in a group: what it is at the start, its control at the end, more of it below. */
export function Row({ icon: Glyph, title, mono, hint, label, children, below }: {
  icon?: Icon
  title: React.ReactNode
  /** A name as it is typed: a command, a file, a rule. */
  mono?: boolean
  hint?: React.ReactNode
  /** The row is the label of the one control in it. */
  label?: boolean
  children?: React.ReactNode
  below?: React.ReactNode
}) {
  const Line = label ? "label" : "div"
  return (
    <div role="listitem" className={cell}>
      <Line className="flex min-h-9 flex-wrap items-center gap-x-4 gap-y-2">
        {Glyph && (
          <span aria-hidden="true" className="-me-1 flex size-9 shrink-0 items-center justify-center rounded-xl bg-foreground/[0.06] text-muted-foreground">
            <Glyph weight="fill" className="size-4.5" />
          </span>
        )}
        <span className="flex min-w-44 flex-1 flex-col gap-0.5">
          <span className={mono ? "font-mono text-[0.8125rem] [overflow-wrap:anywhere]" : "font-medium [overflow-wrap:anywhere]"}>{title}</span>
          {hint && <span className="text-[0.8125rem] text-pretty text-muted-foreground [overflow-wrap:anywhere]">{hint}</span>}
        </span>
        {children && <span className="flex shrink-0 items-center gap-1.5">{children}</span>}
      </Line>
      {below && <div className="mt-3 flex flex-col gap-3">{below}</div>}
    </div>
  )
}

/** What a list says while there is nothing in it: what would be here, and how to get it. */
export function Nothing(props: { icon: Icon; title: string; description: string; action?: EmptyStateAction; secondaryAction?: EmptyStateAction }) {
  return <EmptyState {...props} className="rounded-2xl bg-surface [&_p+p]:max-w-md" />
}

export function Loading() {
  return (
    <div role="status" aria-label={t("Loading…")}>
      <Group>{[0, 1, 2].map((i) => <div key={i} className={cn(cell, "flex h-15 flex-col justify-center gap-2")}><Skeleton className="h-3 w-40" /><Skeleton className="h-3 w-72 max-w-full" /></div>)}</Group>
    </div>
  )
}

/** The page couldn't be read. */
export function Problem({ children }: { children: React.ReactNode }) {
  return <p role="alert" className="rounded-2xl bg-negative/10 px-4 py-3 text-sm break-words text-negative">{children}</p>
}
