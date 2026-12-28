// A question before something that lowers protection or stops work. It opens on the safe
// answer, so Enter, Space or Escape pressed by accident changes nothing.
import * as React from "react"
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog"
import { Button } from "@/components/ui/action-button"

export type Question = { title: string; body: React.ReactNode; yes: string; no: string; onYes: () => void }

export function Confirm({ ask, onClose }: { ask: Question | null; onClose: () => void }) {
  const no = React.useRef<HTMLButtonElement>(null)
  // The words stay while the dialog fades out.
  const [last, setLast] = React.useState(ask)
  if (ask && ask !== last) setLast(ask)
  const q = ask ?? last
  return (
    <Dialog open={ask != null} onOpenChange={(o) => !o && onClose()}>
      <DialogContent role="alertdialog" showCloseButton={false} initialFocus={no} className="gap-5 rounded-2xl p-5 sm:max-w-md">
        <div className="flex flex-col gap-1.5">
          <DialogTitle className="text-base">{q?.title}</DialogTitle>
          <DialogDescription>{q?.body}</DialogDescription>
        </div>
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="danger" onClick={() => (onClose(), q?.onYes())}>{q?.yes}</Button>
          <Button ref={no} variant="primary" onClick={onClose}>{q?.no}</Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}
