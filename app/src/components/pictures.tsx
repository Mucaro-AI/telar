import * as React from "react"
import { X } from "@phosphor-icons/react"
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog"
import { IconButton } from "@/components/ui/action-button"
import { actions } from "@/lib/session"
import { t } from "@/lib/i18n"
import type { Picture } from "@/lib/pictures"
import { cn } from "@/lib/utils"

/** Small rounded thumbnails; a click enlarges one. */
export function Pictures({ items, label, onRemove, className }: { items: Picture[]; label: string; onRemove?: (id: string) => void; className?: string }) {
  const [open, setOpen] = React.useState(false)
  // Kept while the dialog closes, so it doesn't empty as it fades.
  const [big, setBig] = React.useState<Picture | null>(null)
  return (
    <>
      <ul aria-label={label} className={cn("flex flex-wrap gap-2", className)}>
        {items.map((p) => (
          <li key={p.id} className="relative">
            <button
              type="button"
              title={p.name}
              aria-label={t("Enlarge {name}", { name: p.name })}
              onClick={() => (setBig(p), setOpen(true))}
              className="block size-14 overflow-hidden rounded-xl bg-foreground/[0.06] outline-none transition-opacity hover:opacity-85 focus-visible:ring-2 focus-visible:ring-brand"
            >
              {p.url && <img src={p.url} alt="" draggable={false} className="size-full object-cover" />}
            </button>
            {onRemove && (
              <IconButton icon={X} iconWeight="bold" label={t("Remove {name}", { name: p.name })} onClick={() => onRemove(p.id)} className="absolute -end-1.5 -top-1.5 size-5 rounded-full bg-surface-raised text-foreground shadow-sm" />
            )}
          </li>
        ))}
      </ul>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent showCloseButton={false} className="w-fit max-w-[92vw] gap-3 rounded-2xl p-3 sm:max-w-[92vw]">
          <div className="flex items-center justify-between gap-4 ps-1">
            <DialogTitle className="min-w-0 truncate text-sm">{big?.name}</DialogTitle>
            <IconButton icon={X} iconWeight="bold" label={t("Close")} onClick={() => setOpen(false)} />
          </div>
          {big?.url && <img src={big.url} alt={big.name} draggable={false} className="mx-auto max-h-[80vh] max-w-full rounded-xl object-contain" />}
        </DialogContent>
      </Dialog>
    </>
  )
}

/** The images of a sent message, or of a tool's result, read from the session's folder. */
export function SentPictures({ files, label = t("Images in this message"), className = "justify-end" }: { files: string[]; label?: string; className?: string }) {
  const [urls, setUrls] = React.useState<Record<string, string>>({})
  React.useEffect(() => {
    let stale = false
    // One that is gone stays an empty tile.
    for (const f of files) actions.image(f).then((url) => stale || setUrls((u) => ({ ...u, [f]: url })), () => {})
    return () => void (stale = true)
  }, [files])
  return <Pictures label={label} className={className} items={files.map((f, i) => ({ id: `${i}`, name: t("Image {n}", { n: i + 1 }), url: urls[f] ?? "" }))} />
}
