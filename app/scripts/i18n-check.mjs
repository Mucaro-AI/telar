// Lists t("…") strings in src/ that have no entry in src/locales/es.json, and entries
// no code uses any more. Exits 1 when a string is missing, so it can gate a build.
import { readFileSync, readdirSync } from "node:fs"
import { join } from "node:path"

const src = new URL("../src/", import.meta.url).pathname
const es = JSON.parse(readFileSync(join(src, "locales/es.json"), "utf8"))

/** Every string literal in the first argument of each t(…) call, so `t(n === 1 ? "a" : "b")`
 *  checks both. Strings built at run time can't be checked. */
function keys(code) {
  const out = []
  for (const m of code.matchAll(/(?<![\w.$])t\(/g)) {
    let depth = 0
    for (let i = m.index + 2; i < code.length; i++) {
      const c = code[i]
      if (c === '"') {
        let j = i + 1
        while (code[j] !== '"') j += code[j] === "\\" ? 2 : 1
        if (depth === 0) out.push(JSON.parse(code.slice(i, j + 1)))
        i = j
      } else if ("([{".includes(c)) depth++
      else if (depth > 0 && ")]}".includes(c)) depth--
      else if (depth === 0 && (c === "," || c === ")")) break
    }
  }
  return out
}

const used = new Set()
for (const f of readdirSync(src, { recursive: true }).filter((f) => /\.tsx?$/.test(f))) {
  const code = readFileSync(join(src, f), "utf8")
  if (code.includes('from "@/lib/i18n"')) keys(code).forEach((k) => used.add(k)) // other files may have their own `t`
}
const missing = [...used].filter((s) => !(s in es))
const unused = Object.keys(es).filter((s) => !used.has(s))
for (const s of missing) console.log(`missing: ${JSON.stringify(s)}`)
for (const s of unused) console.log(`unused:  ${JSON.stringify(s)}`)
console.log(`${used.size} strings, ${missing.length} missing, ${unused.length} unused`)
process.exit(missing.length ? 1 : 0)
