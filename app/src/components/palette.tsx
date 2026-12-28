// The command palette: things to do, recent sessions, and a search over every session.
import * as React from "react"
import { AskFallbackCommand } from "@/components/cilo/b-command-12"
import { CommandGroup, CommandItem } from "@/components/ui/command"
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog"
import { actions, type SessionRow } from "@/lib/session"
import { t, ui } from "@/lib/i18n"

type Props = {
  open: boolean
  onOpenChange: (o: boolean) => void
  pages: string[]
  pinned: string[]
  recent: SessionRow[]
  onPick: (page: string) => void
  onSession: (id: string) => void
  onAsk: (words: string) => void
}

export function Palette({ open, onOpenChange, ...rest }: Props) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="p-0 sm:max-w-lg" showCloseButton={false}>
        <DialogTitle className="sr-only">{t("Commands")}</DialogTitle>
        {/* Mounted while open, so it starts empty each time. */}
        <Body {...rest} close={() => onOpenChange(false)} />
      </DialogContent>
    </Dialog>
  )
}

function Body({ pages, pinned, recent, onPick, onSession, onAsk, close }: Omit<Props, "open" | "onOpenChange"> & { close: () => void }) {
  const [query, setQuery] = React.useState("")
  const [found, setFound] = React.useState<SessionRow[]>([])
  // One search per pause in typing; an answer to an earlier query is dropped.
  React.useEffect(() => {
    let current = true
    const timer = setTimeout(() => {
      if (query.trim()) actions.search(query).then((r) => current && setFound(r), () => current && setFound([]))
      else setFound([])
    }, 180)
    return () => {
      current = false
      clearTimeout(timer)
    }
  }, [query])

  const group = (heading: string, rows: SessionRow[]) =>
    rows.length > 0 && (
      <CommandGroup heading={heading}>
        {rows.map((r) => (
          <CommandItem key={r.id} value={r.id} onSelect={() => (close(), onSession(r.id))}>
            <span className="grid min-w-0 leading-tight">
              <span className="truncate">{r.title}</span>
              <span className="truncate text-xs text-muted-foreground">{[r.cwd.split("/").filter(Boolean).pop(), r.snippet].filter(Boolean).join(" · ")}</span>
            </span>
          </CommandItem>
        ))}
      </CommandGroup>
    )

  return (
    <AskFallbackCommand
      pages={pages}
      pinned={pinned}
      labels={ui.command}
      onQueryChange={setQuery}
      firstResult={found[0]?.id}
      results={group(t("Sessions"), found)}
      resting={group(t("Recent sessions"), recent)}
      onAsk={(w) => (close(), onAsk(w))}
      onPick={(p) => (close(), onPick(p))}
    />
  )
}
