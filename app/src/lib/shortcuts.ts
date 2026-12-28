// The app's own shortcuts, once: the key handler in App and the Keyboard shortcuts dialog
// both read this. Never Super: the window manager owns it.
import { t } from "@/lib/i18n"

export const KEYS = {
  new: "mod+n",
  palette: "mod+k",
  stop: "mod+shift+s",
  changes: "mod+shift+g",
  timeline: "mod+shift+h",
  previous: "alt+up",
  next: "alt+down",
  undo: "mod+z", // only while the message offers it, and never in a text field
  sidebar: "mod+b", // handled by the sidebar itself
  settings: "mod+,",
  shortcuts: "mod+/",
} as const

const mac = /Mac|iPhone|iPad/.test(navigator.platform)
const NAMES: Record<string, string> = { up: "arrowup", down: "arrowdown" }

/** Whether a key event is `combo`, with no other modifier held. */
export function pressed(e: KeyboardEvent, combo: string) {
  const parts = combo.split("+")
  const key = parts.pop()!
  if (e.key.toLowerCase() !== (NAMES[key] ?? key)) return false
  if ((mac ? e.metaKey : e.ctrlKey) !== parts.includes("mod") || (mac ? e.ctrlKey : e.metaKey) || e.altKey !== parts.includes("alt")) return false
  // Some keyboards need Shift to type a symbol such as "/".
  return e.shiftKey === parts.includes("shift") || (e.shiftKey && !/^[a-z]+$/.test(key))
}

export const SHORTCUTS: { title: string; rows: [keys: string[], what: string][] }[] = [
  {
    title: t("Anywhere"),
    rows: [
      [[KEYS.new], t("New session")],
      [[KEYS.palette], t("Search and commands")],
      [[KEYS.stop], t("Stop the agent")],
      [[KEYS.changes], t("Changes")],
      [[KEYS.timeline], t("Timeline of the session")],
      [[KEYS.previous, KEYS.next], t("Previous or next session")],
      [[KEYS.undo], t("Undo a delete or an archive, while the message shows")],
      [[KEYS.sidebar], t("Fold or open the sidebar")],
      [[KEYS.settings], t("Settings")],
      [[KEYS.shortcuts], t("Keyboard shortcuts")],
    ],
  },
  {
    title: t("Writing"),
    rows: [
      [["enter"], t("Send")],
      [["shift+enter"], t("New line")],
      [["/"], t("Commands and skills, at the start of a message")],
    ],
  },
  {
    title: t("When the agent asks, outside the text field"),
    rows: [
      [["y"], t("Allow")],
      [["a"], t("Always allow, in this session")],
      [["n"], t("Deny")],
      [["mod+enter", "esc"], t("Allow or deny from an empty text field")],
    ],
  },
  {
    title: t("On the timeline"),
    rows: [
      [["left", "right"], t("Previous or next step")],
      [["pgup", "pgdn"], t("Next or previous message of yours")],
      [["esc"], t("Close it")],
    ],
  },
  {
    title: t("On a session in the sidebar"),
    rows: [
      [["up", "down"], t("Move between sessions")],
      [["f2"], t("Rename")],
      [["shift+f10"], t("Rename, pin, archive or delete")],
    ],
  },
]
