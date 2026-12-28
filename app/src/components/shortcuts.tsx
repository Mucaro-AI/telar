import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog"
import { KeyCombo } from "@/components/ui/key-hint"
import { SHORTCUTS } from "@/lib/shortcuts"
import { t, ui } from "@/lib/i18n"

export function Shortcuts({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[85vh] gap-5 overflow-y-auto rounded-2xl p-6 sm:max-w-md">
        <DialogTitle className="text-base">{t("Keyboard shortcuts")}</DialogTitle>
        {SHORTCUTS.map((g) => (
          <section key={g.title} className="flex flex-col gap-1.5">
            <h3 className="text-xs font-medium text-muted-foreground">{g.title}</h3>
            <dl className="flex flex-col gap-1.5">
              {g.rows.map(([keys, what]) => (
                <div key={what} className="flex items-center justify-between gap-4">
                  <dt>{what}</dt>
                  <dd className="flex shrink-0 gap-2">{keys.map((k) => <KeyCombo key={k} keys={k} size="md" labels={ui.keys} />)}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </DialogContent>
    </Dialog>
  )
}
