// Writes packaging/THIRD-PARTY-LICENSES.txt: the licences of the libraries in the app and in
// the command. `npm run build` runs it, so the packages always have the current list.
import { execFileSync } from "node:child_process"
import { existsSync, globSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"

const app = join(import.meta.dirname, ".."), top = join(app, "..")
const found = new Map()

function add(kind, dir, { name, version, license, url }) {
  const files = readdirSync(dir, { withFileTypes: true }).filter((e) => e.isFile() && /^(licen[cs]e|copying|copyright|notice|unlicense)/i.test(e.name)).map((e) => e.name).sort()
  found.set(`${kind} ${name} ${version}`, { kind, name, version, license, url, texts: files.map((f) => readFileSync(join(dir, f), "utf8").replaceAll("\r\n", "\n").trim()) })
}

// What the interface imports, and what that depends on. The style sheet takes one file each
// from `shadcn` and the others, not the programs they depend on.
const bare = (re, files) => files.flatMap((f) => [...readFileSync(f, "utf8").matchAll(re)].map((m) => m[1])).filter((n) => !/^[.@]?\//.test(n)).map((n) => n.split("/").slice(0, n[0] === "@" ? 2 : 1).join("/"))
function npm(name, from, deep) {
  let d = from
  while (!existsSync(join(d, "node_modules", name, "package.json"))) {
    if (d === dirname(d)) return // optional, or only types
    d = dirname(d)
  }
  const dir = join(d, "node_modules", name), p = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"))
  if (found.has(`npm ${p.name} ${p.version}`)) return
  add("npm", dir, { name: p.name, version: p.version, license: p.license, url: `https://www.npmjs.com/package/${p.name}` })
  if (deep) for (const n of Object.keys(p.dependencies ?? {})) npm(n, dir, true)
}
for (const n of bare(/(?:from|import)\s*\(?\s*"([^"]+)"/g, globSync(join(app, "src/**/*.{ts,tsx}")))) npm(n, app, true)
for (const n of bare(/@import\s+"([^"]+)"/g, [join(app, "src/index.css")])) npm(n, app, false)

// The crates that are linked in, on this system: not those that only build or test.
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/host: (.*)/)[1]
const cargo = (...a) => execFileSync("cargo", a, { cwd: top, encoding: "utf8", maxBuffer: 1 << 28 })
const linked = new Set(cargo("tree", "--locked", "-p", "telar-app", "-p", "telar", "-e", "normal", "--target", host, "--prefix", "none", "-f", "{p}").split("\n").map((l) => l.split(" ").slice(0, 2).join(" ")))
for (const p of JSON.parse(cargo("metadata", "--locked", "--format-version", "1", "--filter-platform", host)).packages)
  if (p.source && linked.has(`${p.name} v${p.version}`)) add("crate", dirname(p.manifest_path), { name: p.name, version: p.version, license: p.license, url: `https://crates.io/crates/${p.name}` })

const all = [...found.values()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))
const unknown = all.filter((p) => !p.license && !p.texts.length)
if (!all.length || unknown.length) throw new Error(`no licence found for: ${unknown.map((p) => p.name).join(", ")}`)
const by = new Map()
for (const p of all) for (const t of p.texts) by.set(t, [...(by.get(t) ?? []), `${p.name} ${p.version}`])
const line = "=".repeat(78)
writeFileSync(join(top, "packaging/THIRD-PARTY-LICENSES.txt"), [
  "Telar is built from these libraries. Each one's source is at its address.",
  all.map((p) => `${p.name} ${p.version}: ${p.license ?? "see below"}, ${p.url}`).join("\n"),
  ...[...by].map(([t, names]) => `${line}\n${names.join(", ")}\n${line}\n\n${t}`),
].join("\n\n") + "\n")
console.log(`${all.length} libraries, ${by.size} licence texts, ${all.filter((p) => !p.texts.length).length} without a text of their own`)
