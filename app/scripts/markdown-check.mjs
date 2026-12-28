// Checks the Markdown reader (src/lib/markdown.ts): every construct, broken input, hostile
// links, text that arrives piece by piece, and that a big reply stays fast. Exits 1 on a failure.
import assert from "node:assert/strict"
import { MAX_DEPTH, blockReader, calmTail, cells, paint, parseBlocks, parseInline, safeHref } from "../src/lib/markdown.ts"

/** A reply as short text, e.g. `ul(li(p(a)))`, reading nested blocks the way the components do. */
const inline = (nodes) =>
  nodes.map((n) => (typeof n === "string" ? n : n.t === "br" ? "/" : n.t === "code" ? `code(${n.text})` : n.t === "link" ? `${n.image ? "img" : "link"}(${inline(n.kids)}>${n.href ?? `!${n.target ?? ""}`})` : `${n.t}(${inline(n.kids)})`)).join("")
const show = (src, depth = 0) =>
  parseBlocks(src, depth).map((b) => {
    if (b.t === "p") return `p(${inline(parseInline(b.text))})`
    if (b.t === "h") return `h${b.level}(${inline(parseInline(b.text))})`
    if (b.t === "code") return `pre[${b.lang}](${b.text})`
    if (b.t === "quote") return `quote(${show(b.src, depth + 1)})`
    if (b.t === "table") return `table[${b.align}](${[b.head, ...b.rows].map((r) => cells(r).map((c) => inline(parseInline(c))).join("|")).join("/")})`
    if (b.t === "hr") return "hr"
    return `${b.ordered ? `ol${b.start}` : "ul"}${b.loose ? "~" : ""}(${b.items.map((i) => `li${i.task === undefined ? "" : i.task ? "[x]" : "[ ]"}(${show(i.src, depth + 1)})`).join("")})`
  }).join("")

let count = 0
const is = (got, want, name) => (count++, assert.equal(got, want, name))
const blocks = (src, want) => is(show(src), want, src)
const text = (src, want, live) => is(inline(parseInline(src, live)), want, src)

// Paragraphs, headings, rules
blocks("one\ntwo  \nthree\n\n\nfour", "p(one/two/three)p(four)")
blocks("one\r\ntwo\r\n\r\nthree", "p(one/two)p(three)")
blocks("# A\n###### F ##\n####### no\n#no", "h1(A)h6(F)p(####### no/#no)")
blocks("## C#\n# #\n#", "h2(C#)h1()h1()")
blocks("a\n---\n* * *\n___", "p(a)hrhrhr")
// Lists
blocks("- a\n- b\n\ntext", "ul(li(p(a))li(p(b)))p(text)")
blocks("3. a\n4. b", "ol3(li(p(a))li(p(b)))")
blocks("- a\n  - b\n    1. c\n- d", "ul(li(p(a)ul(li(p(b)ol1(li(p(c))))))li(p(d)))")
blocks("1. a\n  - b\n    - c\n2. d", "ol1(li(p(a)ul(li(p(b)ul(li(p(c))))))li(p(d)))")
blocks("- a\n\t- b", "ul(li(p(a)ul(li(p(b)))))")
blocks("- a\n\n- b", "ul~(li(p(a))li(p(b)))")
blocks("1. a\n\n   more\n\n   ```sh\n   x\n\n     y\n   ```\n2. b", "ol1(li(p(a)p(more)pre[sh](x\n\n  y))li(p(b)))")
blocks("- [ ] a\n- [x] b\n- [z] c", "ul(li[ ](p(a))li[x](p(b))li(p([z] c)))")
blocks("- a\nlazy\n- b", "ul(li(p(a/lazy))li(p(b)))")
blocks("- a\n1. b\n* c", "ul(li(p(a)))ol1(li(p(b)))ul(li(p(c)))")
blocks("in\n2024. was\n- x", "p(in/2024. was)ul(li(p(x)))")
blocks("-5 degrees\n1.5 times", "p(-5 degrees/1.5 times)")
// Fences
blocks("```rust\nfn a() {\n\n  1 }\n```\nafter", "pre[rust](fn a() {\n\n  1 })p(after)")
blocks("````md\n```js\nx\n```\n````", "pre[md](```js\nx\n```)")
blocks("~~~\n```\n~~~", "pre[](```)")
blocks("text\n```\n- not a list\n# nor this", "p(text)pre[](- not a list\n# nor this)")
blocks("```go\n\tx := 1\n```", "pre[go](\tx := 1)")
blocks("```\na\n\n", "pre[](a\n)")
// Quotes and tables
blocks("> a\n> - b\n>\n> > c\nout", "quote(p(a)ul(li(p(b)))quote(p(c)))p(out)")
blocks("| a | b |\n|:--|--:|\n| 1 | **2** |\n| `x|y` | p\\|q | r |\n\nend", "table[se](a|b/1|strong(2)/code(x|y)|p|q|r)p(end)")
blocks("a | b\n:-: | -\n1 | 2", "table[cs](a|b/1|2)")
blocks("| a | b |\n|---|\nx", "p(| a | b |/|---|/x)")
blocks("| `a | b |\n|---|---|", "table[ss](`a|b)")
// Inline
text("a **b** *c* _d_ ~~e~~ `f`", "a strong(b) em(c) em(d) del(e) code(f)")
text("***a*** **b *c* d**", "em(strong(a)) strong(b em(c) d)")
text("*a **b***", "em(a strong(b))")
text("snake_case_name 2 * 3 * 4 **/*.rs ~5 a~b~", "snake_case_name 2 * 3 * 4 **/*.rs ~5 a~b~")
text("``a`b`` `` ` `` `**x**` `open", "code(a`b) code(`) code(**x**) `open")
text("**open and *also", "**open and *also")
text("\\*a\\* \\`b\\` \\[c](d) \\q \\", "*a* `b` [c](d) \\q \\")
text("a\\\nb", "a/b")
text("<b onclick=x>hi</b> <script>1 < 2</script>", "<b onclick=x>hi</b> <script>1 < 2</script>")
text("src/foo.rs:12 `src/foo.rs:12`", "src/foo.rs:12 code(src/foo.rs:12)")
// Links
text('[a **b**](https://x.y/z "t") [c](<https://x.y/a b>)', "link(a strong(b)>https://x.y/z) link(c>!https://x.y/a b)")
text("[w](https://en.w.org/A_(b)) [q](http://x.y)!", "link(w>https://en.w.org/A_(b)) link(q>http://x.y/)!")
text("see https://x.y/a_b_c, (http://x.y/(q)) **https://x.y** www.x.y.", "see link(https://x.y/a_b_c>https://x.y/a_b_c), (link(http://x.y/(q)>http://x.y/(q))) strong(link(https://x.y>https://x.y/)) link(www.x.y>https://www.x.y/).")
text("<https://x.y> <a@b.c> xhttps://no", "link(https://x.y>https://x.y/) link(a@b.c>mailto:a@b.c) xhttps://no")
text("![alt](https://x.y/i.png) [![b](https://x.y/i.svg)](https://x.y)", "img(alt>https://x.y/i.png) link(img(b>https://x.y/i.svg)>https://x.y/)")
text("[a] [b][c] list[0] [d](", "[a] [b][c] list[0] [d](")
text("[foo](src/foo.rs)", "link(foo>!src/foo.rs)")
// Links that must not open
for (const bad of ["javascript:alert(1)", "JaVaScRiPt:alert(1)", "java\nscript:alert(1)", "\u0001javascript:x", "data:text/html,<script>", "vbscript:x", "file:///etc/passwd", "//evil.example", "/etc/passwd", "https:evil", "https://a\tb.c", "https://", "tauri://localhost", "blob:https://x", ""]) is(safeHref(bad), null, bad)
is(safeHref("https://good.com@evil.example/"), "https://good.com@evil.example/", "the real host is shown")
is(safeHref("https://аpple.com"), "https://xn--pple-43d.com/", "look-alike letters are shown as what they are")
is(safeHref("mailto:a@b.c?attach=/etc/passwd"), "mailto:a@b.c")
text("[x](javascript:alert(1)) [y](data:text/html,1) [z](java\\script:1)", "link(x>!javascript:alert(1)) link(y>!data:text/html,1) link(z>!java\\script:1)")
text("[x](java\nscript:alert(1))", "[x](java/script:alert(1))")

// Streaming: open markers count as closed, half-typed ones stay hidden
text("a **b", "a strong(b)", true)
text("a **b*", "a strong(b)", true)
text("a `b", "a code(b)", true)
text("a **", "a ", true)
text("5*3 and", "5*3 and", true)
text("see [the docs", "see link(the docs>!)", true)
text("see [the docs](https://x.", "see link(the docs>!)", true)
text("https://exam", "link(https://exam>!)", true)
is(calmTail("a\n- b\n-"), "a\n- b\n")
is(calmTail("a\n- [x"), "a\n")
is(calmTail("a\n```ru"), "a\n")
is(calmTail("a\n| b | c |\n|--"), "a\n")
is(calmTail("| b | c |\n|--|--|\n"), "| b | c |\n|--|--|\n")

const sample = "# Title\n\nSome **bold** and `code`, 5*3, [a link](https://x.y/z).\nSoft break\n---\n\n1. one\n\n   ```rust\n   fn a() {}\n   ```\n2. two\n  - nested *it*\n\n| a | b |\n|---|:-:|\n| 1 | 2 |\n\n> quote\n> - in it\n\n```sh\n| grep x\n- y\n```\n- [ ] task\n- [x] done\n\n***\nend\n---x\n"
const read = blockReader()
let shown = ""
for (let i = 1; i <= sample.length; i++) {
  const part = sample.slice(0, i)
  const next = calmTail(part)
  assert.ok(next.startsWith(shown), `took back text at ${JSON.stringify(part.slice(-20))}`)
  shown = next
  assert.deepEqual(read(next), parseBlocks(next), `reading on differs from reading afresh at ${i}`)
}
count++
const before = read("a\n\nb\n\nc\n\nd")
const after = read("a\n\nb\n\nc\n\nd e")
is(before[0] === after[0] && before[1] === after[1], true, "finished blocks keep their identity")

// Colours: nothing is lost, and unknown languages stay plain
const kinds = (code, lang) => paint(code, lang).filter(([, k]) => k).map(([s, k]) => `${k}:${s}`).join(" ")
is(kinds('let a = "x"; // hi\nfoo(12)', "rust"), 'keyword:let string:"x" comment:// hi number:12')
is(kinds("fn f<'a>(x: &'a str, c: '\\n')", "rs"), "keyword:fn string:'\\n'")
is(kinds("x = 'a' # b\nurl#c", "py"), "string:'a' comment:# b")
is(kinds("+a\n-b\n c", "diff"), "add:+a\n remove:-b\n")
is(kinds("let a = 1", "constructor"), "")
is(paint(sample, "js").map(([s]) => s).join(""), sample)

// Speed: 200 KB of anything, well-meant or not, in well under a second
const now = () => process.cpuUsage().user / 1000 // processor time, so a busy machine doesn't fail the check
const KB200 = 200_000
const fill = (s) => s.repeat(Math.ceil(KB200 / s.length)).slice(0, KB200)
const full = (src) => {
  const walk = (s, d) => {
    for (const b of parseBlocks(s, d)) {
      if (b.t === "p" || b.t === "h") for (const live of [false, true]) parseInline(b.text, live)
      if (b.t === "quote") walk(b.src, d + 1)
      if (b.t === "list") b.items.forEach((i) => walk(i.src, d + 1))
      if (b.t === "table") [b.head, ...b.rows].forEach((r) => cells(r).forEach((c) => parseInline(c)))
      if (b.t === "code") paint(b.text, b.lang)
    }
  }
  walk(calmTail(src), 0)
}
let worst = [0, ""]
const hostile = ["*", "**a", "*a **b", "_a*b", "~~", "`", "`a``b```c", "[", "![", "](", "[a](", "[a](<", "[a]('", "[a](b '", "[a](b    ", "<", "<a", "<http://", "(", "https://", "https://a)", "https://((", "\\", " ", "a ", "\t", "\n", "-", "- ", "- a\n", "  - a\n\n", "1. ", "> ", ">", "> a\n", "|", "|-", "| a ", "| a\n", "|`", "|a|\n|-|\n", "#", "# #", "# a\n", "```\n", "```js\n'\\'", "~~~", "_ ", "* *", "-  ", "a\n---\n", "\u{1f600}**"]
for (const s of [sample, ...hostile, ...["# ", "- ", "| ", "```js\n", "```js\n'", "[a](b", "`"].map((s) => [s])]) {
  const src = Array.isArray(s) ? s[0] + fill(s[0].includes("\n") ? "/*" : s[0] === "[a](b" ? " " : "#") + "x" : fill(s)
  const t0 = now()
  full(src)
  const ms = now() - t0
  if (ms > worst[0]) worst = [ms, JSON.stringify(s).slice(0, 20)]
  assert.ok(ms < 3000, `${JSON.stringify(s).slice(0, 30)} took ${Math.round(ms)} ms`)
}
count++
const t0 = now()
full(fill(sample))
const whole = now() - t0

// A 200 KB reply arriving in 4-character pieces: what one piece costs once the reply is long
const big = fill(sample)
const live = blockReader()
live(calmTail(big.slice(0, KB200 - 4000)))
const t1 = now()
for (let i = KB200 - 4000; i < KB200; i += 4) {
  const last = live(calmTail(big.slice(0, i))).at(-1)
  if (last?.t === "p") parseInline(last.text, true)
}
const step = (now() - t1) / 1000
assert.ok(step < 2, `one streamed piece took ${step.toFixed(2)} ms`)
assert.ok(show(fill("> ")).length < 1e6 && MAX_DEPTH < 20)

console.log(`${count + 1} checks passed; 200 KB read in ${whole.toFixed(0)} ms, ${step.toFixed(3)} ms per streamed piece, worst input ${worst[1]} ${worst[0].toFixed(0)} ms`)
