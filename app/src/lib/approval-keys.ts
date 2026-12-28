export type Decision = "allow" | "always" | "deny"
/** Where a key press landed: the composer while it is empty, any other text field, or neither. */
export type Place = "empty-composer" | "field" | "page"

/** The decision a key press makes on a waiting approval, or null. A plain letter counts only
 *  outside text fields; in the empty composer it takes a deliberate chord. Nothing counts while
 *  a dialog covers the prompt, or in the middle of a burst of typing (`typing`) that began
 *  before the prompt could be read. */
export function approvalKey(
  e: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey" | "repeat" | "isComposing">,
  at: { place: Place; dialog: boolean; typing: boolean; rule: boolean },
): Decision | null {
  if (e.repeat || e.isComposing || e.altKey || at.dialog || at.typing || at.place === "field") return null
  const chord = e.ctrlKey || e.metaKey
  if (at.place === "empty-composer") return chord && e.key === "Enter" ? "allow" : !chord && e.key === "Escape" ? "deny" : null
  if (chord) return null
  const key = e.key.toLowerCase()
  return key === "y" ? "allow" : key === "a" && at.rule ? "always" : key === "n" ? "deny" : null
}
