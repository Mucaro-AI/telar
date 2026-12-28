import * as React from "react"

import { approvalKey, type Decision, type Place } from "@/lib/approval-keys"

/** An open dialog, sheet, menu or page over the thread; one that is fading out no longer counts. */
const COVERS = ":is([role=dialog], [role=menu], [data-page]):not([data-state=closed], [data-closed])"

const placeOf = (el: Element | null): Place => {
  // Keys pressed on the timeline are for it, also on its buttons, so it counts as a field.
  const field = el?.closest?.("textarea, input, select, [contenteditable], [data-timeline]")
  if (!field) return "page"
  return field.closest("[data-composer]") && (field as HTMLTextAreaElement).value === "" ? "empty-composer" : "field"
}

/** Answers a prompt that waits (an approval, a plan) with the keys of `approvalKey`, for as long
 *  as it is shown. Returns where the focus is, which says which keys work now. */
export function useApprovalKeys(hasRule: boolean, onDecide: (d: Decision) => void): Place {
  // Which keys work depends on where the focus is, so the hints follow it.
  const [place, setPlace] = React.useState<Place>(() => placeOf(document.activeElement))
  const decide = React.useEffectEvent(onDecide)
  React.useEffect(() => {
    // Keys pressed right before or just after the prompt appeared were meant for something else.
    let last = performance.now()
    const onKey = (e: KeyboardEvent) => {
      if (["Control", "Meta", "Shift", "Alt"].includes(e.key)) return
      const now = performance.now()
      const typing = now - last < 500
      last = now
      const d = approvalKey(e, { place: placeOf(e.target as Element), dialog: Boolean(document.querySelector(COVERS)), typing, rule: hasRule })
      if (!d) return
      e.preventDefault()
      e.stopPropagation()
      decide(d)
    }
    const look = () => setPlace(placeOf(document.activeElement))
    // Before the composer handles the key: sending empties it, and then this same key would count.
    window.addEventListener("keydown", onKey, true)
    for (const ev of ["focusin", "focusout", "input", "keyup"]) document.addEventListener(ev, look)
    return () => {
      window.removeEventListener("keydown", onKey, true)
      for (const ev of ["focusin", "focusout", "input", "keyup"]) document.removeEventListener(ev, look)
    }
  }, [hasRule])
  return place
}

export const focusComposer = () => document.querySelector<HTMLElement>("[data-composer] textarea")?.focus()

/** Gives the focus to the composer when a card that held it goes away; else it falls to the page,
 *  and a screen reader starts from the top. A menu of the card's counts as the card. */
export function useFocusBack(card: React.RefObject<HTMLElement | null>) {
  React.useLayoutEffect(() => {
    const el = card.current
    return () => {
      const at = document.activeElement
      if (el?.contains(at) || at?.closest("[role=menu]")) focusComposer()
    }
  }, [card])
}
