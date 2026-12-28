// Fails when a theme's quiet, error, warning or success text can't be read (under 4.5:1,
// WCAG AA) on the page or on cards, light themes and dark ones. The other surfaces those
// colours land on are listed when they fall short, which only happens in themes whose own
// text colour does too.
import { readFileSync } from "node:fs"
import { THEMES, contrast, isDark, themeVars } from "../src/lib/themes.ts"

// Night is the stylesheet's own `.dark` palette.
const css = readFileSync(new URL("../src/index.css", import.meta.url), "utf8")
const night = Object.fromEntries([.../\.dark \{([^}]*)\}/.exec(css)[1].matchAll(/(--[\w-]+):\s*(#[0-9a-f]{6});/gi)].map((m) => [m[1], m[2]]))

const TEXT = ["--foreground", "--muted-foreground", "--negative", "--warning", "--positive"]
const MUST = ["--background", "--surface"]
const ALSO = ["--surface-raised", "--surface-inset", "--sidebar"]

let failed = 0
for (const th of THEMES) {
  const vars = th.bg ? themeVars(th) : night
  for (const text of TEXT)
    for (const ground of [...MUST, ...ALSO]) {
      const ratio = contrast(vars[text], vars[ground])
      if (ratio >= 4.5) continue
      const must = MUST.includes(ground)
      if (must) failed++
      if (must || text !== "--foreground") console.log(`${must ? "FAIL" : "note"}  ${th.name}: ${text} on ${ground} is ${ratio.toFixed(2)}:1`)
    }
}
const dark = THEMES.filter(isDark).length
console.log(`${THEMES.length} themes (${dark} dark, ${THEMES.length - dark} light), ${failed} under 4.5:1`)
process.exit(failed ? 1 : 0)
