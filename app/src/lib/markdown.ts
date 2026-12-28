// A small Markdown reader for agent replies: text in, plain data out. The components in
// components/markdown.tsx turn the data into React elements, so no HTML is ever built.
//
// It reads one level at a time. A list item or a quote keeps its own source text and is read
// when it is drawn, so while a reply streams only the innermost open block is read again.
// Every scan here is linear or has a fixed bound: a reply can be 200 KB of anything.
//
// ponytail: no reference links, footnotes, underlined (setext) headings or indented code;
// they show as the text the model wrote. Add them here if models start using them.

export type Block = { at: number } & (
  | { t: "p"; text: string }
  | { t: "h"; level: number; text: string }
  | { t: "code"; lang: string; text: string }
  | { t: "list"; ordered: boolean; start: number; loose: boolean; items: Item[] }
  | { t: "quote"; src: string }
  | { t: "table"; align: string; head: string; rows: string[] }
  | { t: "hr" }
)
/** `task` is set for `- [ ]` and `- [x]` items. */
export type Item = { src: string; task?: boolean }

export type Inline =
  | string
  | { t: "br" }
  | { t: "code"; text: string }
  | { t: "em" | "strong" | "del"; kids: Inline[] }
  /** `href` is null when the target may not be opened (then `target` says what it was) or has
   *  not fully arrived yet. */
  | { t: "link"; href: string | null; target?: string; image?: boolean; kids: Inline[] }

/* ---------------- blocks ---------------- */

const blank = (l: string) => !l.trim()
const FENCE = /^[ \t]*(`{3,}|~{3,})([^`]*)$/
const HEADING = /^ {0,3}(#{1,6})(?:[ \t]|$)/
const QUOTE = /^ {0,3}>/
const ITEM = /^([ \t]*)([-*+]|\d{1,9}[.)])([ \t]+|$)/

function isRule(l: string) {
  return /^[ \t]*[-*_]/.test(l) && /^(?:-{3,}|\*{3,}|_{3,})$/.test(l.replace(/[ \t]/g, ""))
}

/** Leading whitespace in columns; a tab counts as four. */
function indent(l: string) {
  let n = 0
  for (const c of l) {
    if (c === " ") n++
    else if (c === "\t") n += 4
    else break
  }
  return n
}

function dedent(l: string, by: number) {
  let i = 0
  let n = 0
  while (n < by && (l[i] === " " || l[i] === "\t")) n += l[i++] === "\t" ? 4 : 1
  return " ".repeat(Math.max(0, n - by)) + l.slice(i)
}

/** A row's cells. A pipe that is escaped or inside `code` belongs to its cell. */
export function cells(row: string): string[] {
  let s = row.trim()
  if (s[0] === "|") s = s.slice(1)
  const out: string[] = []
  let from = 0
  let code = 0 // length of the backtick run we are inside; -1 once one never closed
  let opened = 0
  const re = /\\[\s\S]|`+|\|/g
  for (;;) {
    const m = re.exec(s)
    if (!m) {
      if (code <= 0) break
      // That backtick was just a character: read on from behind it.
      re.lastIndex = opened
      code = -1
    } else if (m[0][0] === "`") {
      if (code === 0) [code, opened] = [m[0].length, re.lastIndex]
      else if (code === m[0].length) code = 0
    } else if (m[0] === "|" && code <= 0) {
      out.push(s.slice(from, m.index))
      from = re.lastIndex
    }
  }
  if (from < s.length) out.push(s.slice(from))
  return out.map((c) => c.trim().replaceAll("\\|", "|"))
}

/** Column alignments as one letter each, when `rule` is the `|---|:-:|` row under `head`. */
function tableAlign(head: string, rule: string | undefined): string | null {
  if (!rule || !head.includes("|") || !/^[ \t|:-]+$/.test(rule) || !rule.includes("-")) return null
  const cols = cells(rule)
  if (!cols.every((c) => /^:?-+:?$/.test(c)) || cells(head).length !== cols.length) return null
  return cols.map((c) => (c.endsWith(":") ? (c[0] === ":" ? "c" : "e") : "s")).join("")
}

/** Would this line end the paragraph above it? */
function starts(lines: string[], i: number) {
  const l = lines[i]
  const item = ITEM.exec(l)
  return (
    FENCE.test(l) ||
    HEADING.test(l) ||
    QUOTE.test(l) ||
    isRule(l) ||
    // As in CommonMark, "1." may follow a paragraph directly but "2024." may not.
    (item !== null && item[3] !== "" && (item[2].length === 1 || parseInt(item[2]) === 1)) ||
    tableAlign(l, lines[i + 1]) !== null
  )
}

function readList(lines: string[], from: number): [Block, number] {
  const kind = (mark: string) => mark[mark.length - 1]
  const first = ITEM.exec(lines[from])!
  const base = indent(first[1])
  const items: Item[] = []
  let loose = false
  let i = from
  while (i < lines.length) {
    const m = ITEM.exec(lines[i])
    if (!m || isRule(lines[i]) || kind(m[2]) !== kind(first[2]) || indent(m[1]) >= base + 2) break
    const body = [lines[i].slice(m[0].length)]
    let end = i + 1
    let gap = false
    let fence = FENCE.exec(body[0])?.[1]
    let by = 0 // how far this item's own lines are indented, from its first one
    for (let j = i + 1; j < lines.length; j++) {
      const l = lines[j]
      if (blank(l)) {
        gap = true
        continue
      }
      // Two columns make a child even under "1. ", where the text starts at three: models do that.
      const inside = indent(l) >= base + 2
      if (!inside && (fence || gap || ITEM.test(l) || starts(lines, j))) break
      if (inside && !by) by = Math.min(indent(l), indent(m[1]) + m[2].length + (m[3].length > 4 ? 1 : m[3].length || 1))
      while (end < j) body.push(dedent(lines[end++], by))
      body.push(dedent(l, by))
      end = j + 1
      gap = false
      const f = FENCE.exec(l)
      if (f) fence = !fence ? f[1] : f[1].startsWith(fence) && blank(f[2]) ? undefined : fence
    }
    const task = /^\[([ xX])\](?:[ \t]+|$)/.exec(body[0])
    if (task) body[0] = body[0].slice(task[0].length)
    items.push({ src: body.join("\n"), task: task ? task[1] !== " " : undefined })
    i = end
    let next = end
    while (next < lines.length && blank(lines[next])) next++
    if (next === lines.length) break
    const sibling = ITEM.exec(lines[next])
    if (!sibling || kind(sibling[2]) !== kind(first[2]) || isRule(lines[next])) break
    // The first gap decides for the whole list, so a streaming list never re-spaces itself.
    if (items.length === 1) loose = next > end
    i = next
  }
  const ordered = first[2].length > 1
  return [{ at: 0, t: "list", ordered, start: ordered ? parseInt(first[2]) : 1, loose, items }, i]
}

/** Quotes and lists nest by recursion, so there is a floor: below it everything is a paragraph. */
export const MAX_DEPTH = 12

export function parseBlocks(text: string, depth = 0, offset = 0): Block[] {
  const lines = text.split("\n")
  const at: number[] = []
  let pos = offset
  lines.forEach((l, n) => {
    at.push(pos)
    pos += l.length + 1
    if (l.endsWith("\r")) lines[n] = l.slice(0, -1)
  })
  const out: Block[] = []
  let i = 0
  while (i < lines.length) {
    const l = lines[i]
    const start = i
    if (blank(l)) {
      i++
      continue
    }
    const fence = FENCE.exec(l)
    if (fence) {
      const by = indent(l)
      const body: string[] = []
      for (i++; i < lines.length; i++) {
        const close = FENCE.exec(lines[i])
        if (close && close[1].startsWith(fence[1]) && blank(close[2])) break
        body.push(dedent(lines[i], by))
      }
      // Still open: the line after the last newline is where typing goes on, not an empty line.
      if (i >= lines.length && body[body.length - 1] === "") body.pop()
      i++
      out.push({ at: at[start], t: "code", lang: /[\w+#.-]+/.exec(fence[2])?.[0] ?? "", text: body.join("\n") })
      continue
    }
    const heading = HEADING.exec(l)
    if (heading) {
      let s = l.slice(heading[0].length).trim()
      let end = s.length
      while (s[end - 1] === "#") end--
      if (!end || /[ \t]/.test(s[end - 1])) s = s.slice(0, end).trimEnd() // closing hashes need a space before them
      out.push({ at: at[start], t: "h", level: heading[1].length, text: s })
      i++
      continue
    }
    if (isRule(l)) {
      out.push({ at: at[start], t: "hr" })
      i++
      continue
    }
    if (depth < MAX_DEPTH && QUOTE.test(l)) {
      const body: string[] = []
      while (i < lines.length && QUOTE.test(lines[i])) body.push(lines[i++].replace(/^ {0,3}> ?/, ""))
      out.push({ at: at[start], t: "quote", src: body.join("\n") })
      continue
    }
    if (depth < MAX_DEPTH && ITEM.test(l)) {
      const [list, end] = readList(lines, i)
      out.push({ ...list, at: at[start] })
      i = end
      continue
    }
    const align = tableAlign(l, lines[i + 1])
    if (align !== null) {
      const rows: string[] = []
      for (i += 2; i < lines.length && lines[i].includes("|") && !FENCE.test(lines[i]); i++) rows.push(lines[i])
      out.push({ at: at[start], t: "table", align, head: l, rows })
      continue
    }
    const body = [l.trim()]
    for (i++; i < lines.length && !blank(lines[i]) && !starts(lines, i); i++) body.push(lines[i].trim())
    out.push({ at: at[start], t: "p", text: body.join("\n") })
  }
  return out
}

/** A `parseBlocks` for text that grows: finished blocks come back as the same objects, so
 *  memoised components skip them. The last two are always read again, because the newest line
 *  may still change what it is ("---" can become "---x" and join the paragraph above). */
export function blockReader(depth = 0) {
  let text = ""
  let blocks: Block[] = []
  return (next: string): Block[] => {
    if (next === text) return blocks
    const keep = Math.max(0, blocks.length - 2)
    const from = keep ? blocks[keep].at : 0
    blocks = from && next.slice(0, from) === text.slice(0, from) ? [...blocks.slice(0, keep), ...parseBlocks(next.slice(from), depth, from)] : parseBlocks(next, depth)
    text = next
    return blocks
  }
}

/** The part of a streaming reply that is safe to show: holds back a last line that is only
 *  markers so far ("-", "##", "1.", "```ru") and a table's header until the row under it says it
 *  is one. What this returns only ever grows as `text` does, so nothing on screen is taken back. */
export function calmTail(text: string): string {
  const markers = (l: string) => /^[ \t]*(?:[-*+_#>`~|:= \t]*|\d{1,9}[.)]?[ \t]*|(?:[-*+]|\d{1,9}[.)])[ \t]+\[[ xX]?\]?[ \t]*|(?:`{3,}|~{3,})[^`]*)$/.test(l)
  const pipe = (l: string) => /^[ \t]*\|/.test(l)
  const last = text.lastIndexOf("\n") + 1
  const above = last ? text.lastIndexOf("\n", last - 2) + 1 : 0
  const line = text.slice(last)
  const prev = last ? text.slice(above, last - 1) : ""
  const before = above ? text.slice(text.lastIndexOf("\n", above - 2) + 1, above - 1) : ""
  if (markers(line)) return pipe(prev) && !pipe(before) ? text.slice(0, above) : text.slice(0, last)
  return pipe(line) && !pipe(prev) ? text.slice(0, last) : text
}

/* ---------------- inline ---------------- */

/** The address to open for a link, or null if it may not be opened: web pages and mail only. */
export function safeHref(raw: string): string | null {
  // eslint-disable-next-line no-control-regex -- URL() drops some control characters, which would hide the real scheme
  if (/[\u0000-\u0020\u007f-\u009f]/.test(raw) || !/^(?:https?:\/\/[^/?#]|mailto:.)/i.test(raw)) return null
  try {
    const url = new URL(raw)
    if (url.protocol === "mailto:") url.search = "" // some mail programs take attachments from here
    return url.href
  } catch {
    return null
  }
}

const unescape = (s: string) => s.replace(/\\([!-/:-@[-`{-~])/g, "$1")

/** Reads `(address "title")` from just after its bracket. "open": the text ended first. */
function destination(s: string, from: number): { to: string; end: number } | "open" | null {
  let i = from
  while (s[i] === " ") i++
  let to: string
  if (s[i] === "<") {
    const n = s.slice(i, i + 2048).search(/[>\n]/)
    if (n < 0) return s.length - i < 2048 ? "open" : null
    if (s[i + n] === "\n") return null
    to = s.slice(i + 1, i + n)
    i += n + 1
  } else {
    const start = i
    for (let depth = 0; ; i++) {
      if (i >= s.length) return "open"
      if (i - start > 4096 || depth > 8) return null
      const c = s[i]
      if (c === "\\") i++
      else if (c === "(") depth++
      else if (c === ")" && depth-- === 0) break
      else if (c <= " ") break
    }
    to = s.slice(start, i)
  }
  const tail = /[ \n]{0,9}(?:"[^"]{0,999}"|'[^']{0,999}')?[ \n]{0,9}\)/y
  tail.lastIndex = i
  if (tail.test(s)) return { to: unescape(to), end: tail.lastIndex }
  return s.length - i < 300 && /^[ \n]+(?:"[^"]*"?|'[^']*'?)?$/.test(s.slice(i)) ? "open" : null
}

type Frame = { mark: string; len: number; size: number; both: boolean; guess: boolean; out: Inline[] }
/** Markers still waiting for their partner. Past this many the oldest becomes plain text, which
 *  bounds both the search for a partner and how deep the result can nest. */
const MAX_OPEN = 64

const SPACE = /^\s?$/
const PUNCT = /[\p{P}\p{S}]/u

/** `live`: this is the end of a reply still arriving, so a marker without its partner counts as
 *  closed at the end, and half-typed markers are not shown. */
export function parseInline(src: string, live = false): Inline[] {
  const s = live ? src.replace(/(?:[*_~`]{1,3}|!?\[|\\)$/, "") : src
  const stack: Frame[] = [{ mark: "", len: 0, size: 0, both: false, guess: false, out: [] }]
  const add = (out: Inline[], n: Inline) => {
    const last = out.length - 1
    if (typeof n === "string" && typeof out[last] === "string") out[last] += n
    else if (n !== "") out.push(n)
  }
  const put = (n: Inline) => add(stack[stack.length - 1].out, n)
  const spill = (f: Frame, into: Inline[]) => {
    add(into, f.mark.repeat(f.len))
    for (const n of f.out) add(into, n)
  }
  /** Gives up on the markers opened above position `k`: they were ordinary characters. */
  const giveUp = (k: number) => {
    while (stack.length > k) spill(stack.pop()!, stack[stack.length - 1].out)
  }
  const open = (mark: string, len: number, both: boolean, guess: boolean) => {
    stack.push({ mark, len, size: len, both, guess, out: [] })
    if (stack.length > MAX_OPEN) spill(stack.splice(1, 1)[0], stack[0].out)
  }

  // Where each length of backtick run occurs, so looking for a partner never rescans the text.
  const ticks = new Map<number, { at: number[]; p: number }>()
  for (const m of s.matchAll(/`+/g)) {
    const seen = ticks.get(m[0].length)
    if (seen) seen.at.push(m.index)
    else ticks.set(m[0].length, { at: [m.index], p: 0 })
  }

  const special = /[\\`*_~[\]!<\n]|https?:\/\/|www\./g
  let i = 0
  while (i < s.length) {
    special.lastIndex = i
    const hit = special.exec(s)
    put(s.slice(i, hit?.index ?? s.length))
    if (!hit) break
    i = hit.index
    const c = s[i]
    if (c === "\n") {
      put({ t: "br" })
      i++
    } else if (c === "\\") {
      if (s[i + 1] === "\n") put({ t: "br" })
      else put(/[!-/:-@[-`{-~]/.test(s[i + 1] ?? "") ? s[i + 1] : s.slice(i, i + 2))
      i += 2
    } else if (c === "`") {
      let n = 1
      while (s[i + n] === "`") n++
      const runs = ticks.get(n)
      while (runs && runs.at[runs.p] <= i) runs.p++
      const end = runs?.at[runs.p] ?? (live ? s.length : -1)
      if (end < 0) put(s.slice(i, i + n))
      else {
        const text = s.slice(i + n, end).replaceAll("\n", " ")
        const pad = text.length > 2 && text[0] === " " && text.endsWith(" ") && !blank(text)
        put({ t: "code", text: pad ? text.slice(1, -1) : text })
      }
      i = end < 0 ? i + n : end + n
    } else if (c === "*" || c === "_" || c === "~") {
      let n = 1
      while (s[i + n] === c) n++
      const prev = s[i - 1] ?? ""
      const next = s[i + n] ?? ""
      i += n
      // One tilde means "about", and nobody means a run of nine.
      if (n > 8 || (c === "~" && n !== 2)) {
        put(c.repeat(n))
        continue
      }
      const left = !SPACE.test(next) && (!PUNCT.test(next) || SPACE.test(prev) || PUNCT.test(prev))
      const right = !SPACE.test(prev) && (!PUNCT.test(prev) || SPACE.test(next) || PUNCT.test(next))
      const canOpen = left && (c !== "_" || !right || PUNCT.test(prev))
      const canClose = right && (c !== "_" || !left || PUNCT.test(next))
      const size = n
      while (canClose && n > 0) {
        let k = stack.length - 1
        for (; k > 0; k--) {
          const f = stack[k]
          if (f.mark === c && !((f.both || canOpen) && (f.size + size) % 3 === 0 && (f.size % 3 || size % 3))) break
        }
        if (k <= 0) break
        giveUp(k + 1)
        const f = stack[k]
        const use = Math.min(f.len, n) >= 2 ? 2 : 1
        const node: Inline = { t: c === "~" ? "del" : use === 2 ? "strong" : "em", kids: f.out }
        n -= use
        f.len -= use
        if (f.len) f.out = [node]
        else {
          stack.pop()
          put(node)
        }
      }
      if (n > 0 && canOpen) open(c, n, canClose, n > 1 || SPACE.test(prev) || PUNCT.test(prev))
      else put(c.repeat(n))
    } else if (c === "[" || (c === "!" && s[i + 1] === "[")) {
      const mark = c === "!" ? "![" : "["
      const word = /\w/.test(s[i - 1] ?? "") // list[0] is code someone forgot to quote, not a link on its way
      i += mark.length
      open(mark, 1, false, !word && !SPACE.test(s[i] ?? ""))
    } else if (c === "]") {
      let k = stack.length - 1
      while (k > 0 && !stack[k].mark.endsWith("[")) k--
      const to = k > 0 && s[i + 1] === "(" ? destination(s, i + 2) : null
      const pending = live && k > 0 && stack[k].guess && (to === "open" || i + 1 === s.length)
      if (pending || (to && to !== "open")) {
        giveUp(k + 1)
        const f = stack.pop()!
        const href = to && to !== "open" ? safeHref(to.to) : null
        put({ t: "link", href, target: to && to !== "open" && !href ? to.to : undefined, image: f.mark === "![" || undefined, kids: f.out })
        i = to && to !== "open" ? to.end : s.length
      } else {
        if (k > 0) giveUp(k)
        put("]")
        i++
      }
    } else if (c === "<") {
      const auto = /<((?:https?:\/\/|mailto:)[^\s<>]*|[\w.+-]{1,64}@[\w.-]{1,255})>/iy
      auto.lastIndex = i
      const m = auto.exec(s)
      const href = m && safeHref(/^(?:https?|mailto):/i.test(m[1]) ? m[1] : `mailto:${m[1]}`)
      if (m && href) put({ t: "link", href, kids: [m[1]] })
      else put("<")
      i += href ? m![0].length : 1
    } else if (c === "!") {
      put("!")
      i++
    } else {
      const url = /[^\s<>`"[\]\\]*/y
      url.lastIndex = i
      const all = url.exec(s)![0]
      let end = all.length
      let extra = all.split(")").length - all.split("(").length
      // Closing punctuation belongs to the sentence, and so does a bracket opened outside.
      while (/[.,;:!?'*_~]/.test(all[end - 1]) || (all[end - 1] === ")" && extra > 0)) if (all[--end] === ")") extra--
      const text = all.slice(0, end)
      const whole = !/[A-Za-z0-9]/.test(s[i - 1] ?? "") && text.includes(c === "w" ? "." : "/")
      const href = whole ? safeHref(c === "w" ? `https://${text}` : text) : null
      if (href) put({ t: "link", href: live && i + all.length === s.length ? null : href, kids: [text] })
      else put(text)
      i += end
    }
  }
  while (stack.length > 1) {
    const f = stack.pop()!
    if (!live || !f.guess || !f.out.length) spill(f, stack[stack.length - 1].out)
    else if (f.mark.endsWith("[")) put({ t: "link", href: null, image: f.mark === "![" || undefined, kids: f.out })
    else if (f.mark === "~") put({ t: "del", kids: f.out })
    else {
      const inner: Inline[] = f.len > 1 && f.len % 2 ? [{ t: "em", kids: f.out }] : f.out
      put({ t: f.len > 1 ? "strong" : "em", kids: inner })
    }
  }
  return stack[0].out
}

/* ---------------- code colours ---------------- */

const SLASH = "js jsx ts tsx mjs cjs javascript typescript rs rust go c h cpp c++ cc cs csharp java kt kotlin swift scala dart php css scss less json jsonc json5 proto zig"
const HASH = "py python sh bash zsh fish shell console rb ruby yaml yml toml ini make makefile dockerfile docker r perl pl elixir ex nix"
const DASH = "sql lua hs haskell"
const COMMENT: Record<string, string> = {}
SLASH.split(" ").forEach((l) => (COMMENT[l] = "\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?(?:\\*\\/|$)"))
HASH.split(" ").forEach((l) => (COMMENT[l] = "(?<![^\\s;])#[^\\n]*"))
DASH.split(" ").forEach((l) => (COMMENT[l] = "--[^\\n]*"))

const KEYWORDS = new Set(
  ("abstract and as async await break case catch class const continue crate def default defer del do done echo elif else end enum esac except export extends extern false fi final finally fn for from func function global go if impl implements import in interface is lambda let local loop match mod move mut namespace new nil None not null or package pass private protected pub public raise readonly ref return select self static struct super switch then this throw trait True False true try type typeof undefined unless unsafe until use using val var virtual void when where while with yield " +
    "SELECT FROM WHERE INSERT INTO UPDATE DELETE CREATE TABLE ALTER DROP JOIN LEFT RIGHT INNER OUTER ON GROUP ORDER BY LIMIT VALUES SET AND OR NOT NULL AS DISTINCT UNION HAVING PRIMARY KEY INDEX").split(" "),
)

export type Paint = "comment" | "string" | "number" | "keyword" | "add" | "remove"

/** Cuts code into runs of one colour; null means plain. Unknown languages stay plain.
 *  ponytail: one shared keyword list and no grammar, so a word may be coloured in a language that
 *  doesn't reserve it, and code over 40 KB stays plain. A real highlighter is the way out. */
export function paint(code: string, lang: string): [string, Paint | null][] {
  lang = lang.toLowerCase()
  if (code.length > 40_000) return [[code, null]]
  if (lang === "diff" || lang === "patch")
    return (code.match(/[^\n]*\n|[^\n]+$/g) ?? []).map((l) => [l, l[0] === "+" ? "add" : l[0] === "-" ? "remove" : null])
  if (!Object.hasOwn(COMMENT, lang)) return [[code, null]]
  // Rust's 'a is a lifetime, not the start of a string.
  const single = /^(rs|rust)$/.test(lang) ? "'(?:\\\\[^\\n]{1,9}?|[^'\\\\\\n])'" : "'(?:\\\\.|[^'\\\\\\n]){0,999}'"
  const re = new RegExp(`(${COMMENT[lang]})|("""[\\s\\S]*?(?:"""|$)|"(?:\\\\[\\s\\S]|[^"\\\\\\n])*"?|\`(?:\\\\[\\s\\S]|[^\`\\\\])*\`?|${single})|(\\d[\\w.]*)|([A-Za-z_$][\\w$]*)`, "g")
  const out: [string, Paint | null][] = []
  let from = 0
  for (const m of code.matchAll(re)) {
    const kind = m[1] ? "comment" : m[2] ? "string" : m[3] ? "number" : KEYWORDS.has(m[4]) ? "keyword" : null
    if (!kind) continue
    if (m.index > from) out.push([code.slice(from, m.index), null])
    out.push([m[0], kind])
    from = m.index + m[0].length
  }
  if (from < code.length) out.push([code.slice(from), null])
  return out
}
