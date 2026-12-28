// UI language. Strings are keyed by their English text: `t("Settings")` returns the
// translation, or the English when there is none, so a missing entry never breaks the UI.
// `npm run i18n` lists strings that have no Spanish yet.
//
// The language is fixed at load (module-level labels read it once), so changing it
// reloads the page; see setLang.
import es from "@/locales/es.json"
import { esUi } from "@/locales/es-ui"

export type Lang = "en" | "es"

const saved = localStorage.getItem("telar.lang")
/** The user's pick, or null to follow the system language. */
export const langSetting: Lang | null = saved === "en" || saved === "es" ? saved : null
export const lang: Lang = langSetting ?? (navigator.language.toLowerCase().startsWith("es") ? "es" : "en")
document.documentElement.lang = lang

const table: Record<string, string> = lang === "es" ? es : {}

/** Translates `s`; `{name}` placeholders are filled from `vars`. */
export function t(s: string, vars?: Record<string, string | number>): string {
  const out = table[s] ?? s
  return vars ? out.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m)) : out
}

/** Labels for the TuffUI and Cilo parts, which take their strings as props. */
export const ui: Partial<typeof esUi> = lang === "es" ? esUi : {}

/** Saves the choice (null: follow the system) and reloads so every label picks it up. */
export function setLang(l: Lang | null) {
  if (l) localStorage.setItem("telar.lang", l)
  else localStorage.removeItem("telar.lang")
  location.reload()
}
