// A stand-in for the Tauri side, so the whole UI runs in a plain browser: `npm run dev`,
// then open /?fake. It answers the bridge's commands with made-up data and plays runs as
// the events the core sends. main.tsx loads it in dev only; it is never in a build.
//
// What a new session does depends on words in the prompt:
//   approve, question, plan, design (reads, then submits a plan to approve), edit, error,
//   task (a subagent that edits),
//   long (a minute of text), busy (the model fails twice before it answers), picture
//   (tool results with images), parallel (three subagents at once, one fails; with `ask`, one
//   asks something), fail start (start is
//   refused), die (the session ends before it reads the prompt), blind (with
//   images: the model can't see them); anything else reads,
//   searches and runs commands, one of which fails.
// The sessions in the sidebar cover 40 turns, 2,000 steps with the times a loaded session has, a slow load, a load that fails once, a run
// that was cut off and one that ended in an error. `&speed=5` plays everything faster.

import type { EvolvePage, EvolveRun } from "@/lib/session"

type Ev = { type: string; [k: string]: unknown }
type Sink = { onmessage: (line: string) => void }

const speed = Number(new URLSearchParams(location.search).get("speed")) || 1
/** `?fake&bare`: a new setup, to see what the pages say while there is nothing in them. */
const bare = new URLSearchParams(location.search).has("bare")
const wait = (ms: number) => new Promise<void>((r) => setTimeout(r, ms / speed))
const CWD = "/home/dev/loom"
const MODEL = "fake/weaver"
let n = 0
const uid = (p: string) => `${p}${++n}`

const PROSE =
  "The loop reads the file, then runs the tests, and if they fail it edits `src/lib.rs` again before calling the suite once more. " +
  "**Nothing else changes**: the cache prefix stays the same, so the next turn is cheap.\n\n" +
  "Two things are worth knowing. The parser accepts a trailing comma now, and the error names the line it stopped at."
const LONG_COMMAND = `set -euo pipefail
for crate in core app/src-tauri; do
  echo "== $crate"
  cargo test --manifest-path "$crate/Cargo.toml" --all-features -- --nocapture --test-threads=1
done
find . -name '*.orig' -mtime +7 -print0 | xargs -0 rm -f
tar --exclude=target --exclude=node_modules -czf /tmp/loom-backup.tar.gz .
curl --fail --silent --show-error --upload-file /tmp/loom-backup.tar.gz https://backup.example.test/upload/loom-backup.tar.gz
rm -rf target/debug/incremental
echo done`
const TEST_OUTPUT = Array.from({ length: 120 }, (_, i) => `test parser::case_${i} ... ${i === 97 ? "FAILED" : "ok"}`).join("\n") + "\n\nerror: test failed, to rerun pass `--lib`"
const OLD = "pub fn parse(input: &str) -> Result<Ast> {\n    let tokens = lex(input);\n    let mut out = vec![];\n    for t in tokens {\n        out.push(node(t)?);\n    }\n    Ok(Ast(out))\n}"
const NEW = "pub fn parse(input: &str) -> Result<Ast> {\n    let tokens = lex(input)?;\n    let mut out = Vec::with_capacity(tokens.len());\n    for t in tokens {\n        out.push(node(t)?);\n    }\n    Ok(Ast(out))\n}"
const PLAN = "# Accept a trailing comma\n\nThe lexer already yields the comma; the parser stops at it.\n\n## Files\n\n- `src/parser.rs`: let `list` end after a comma\n- `tests/comma.rs`: new, one case per list kind\n\n## Steps\n\n1. Make `list` loop while an item follows a comma\n2. Add the tests\n3. Note it in `docs/grammar.md`\n\n## Check\n\n```sh\ncargo test --lib parser\n```"
const PATCH = "*** Begin Patch\n*** Update File: src/lexer.rs\n@@ fn next():\n     let c = self.peek();\n-    if c == ',' {\n+    if c == ',' && !self.at_end() {\n         self.bump();\n*** Add File: tests/comma.rs\n+#[test]\n+fn trailing_comma() {}\n*** End Patch"

const call = (name: string, args: unknown) => ({ id: uid("c"), name, args_json: JSON.stringify(args) })
const usage = (): Ev => ({ type: "usage", input: 18_000 + n * 20, cached: 15_000, output: 400, cost: 0.004 })
const done = (reason = "done"): Ev => ({ type: "done", reason, turns: 1, input: 0, cached: 0, output: 0, cost: 0 })
const started = (id: string, from: string | null = null, mode = "ask"): Ev => ({ type: "session_start", session: id, model: MODEL, cwd: CWD, mode, trusted: true, from, profile: "telar" })

class Stopped extends Error {}

/** What the core keeps in the session's folder: images by their file name. */
const stored = new Map<string, string>()
const store = (text: string, images: unknown) =>
  ((images as string[] | undefined) ?? []).map((url) => {
    if (!/^data:image\/(png|jpeg|webp|gif);base64,/.test(url)) throw "only PNG, JPEG, WebP and GIF images can be sent"
    if (text.toLowerCase().includes("blind")) throw `${MODEL} can't see images. Pick a model that can, or send the message without them.`
    const file = `${uid("image")}.png`
    stored.set(file, url)
    return { file }
  })

const drawn = (color: string, w: number, h: number) => {
  const file = `${uid("image")}.png`
  stored.set(file, `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect width="100%" height="100%" fill="${color}"/><circle cx="50%" cy="50%" r="60" fill="white"/></svg>`)}`)
  return { file }
}

/** One live session: its log, and the script the current prompt picked. */
class Live {
  id: string
  log: Ev[] = []
  sink: Sink
  running = false
  steer: { text: string; images: { file: string }[] }[] = []
  seq = 0
  reply: ((r: { kind: string; text?: string | null; mode?: string }) => void) | null = null
  stop: (() => void) | null = null
  /** The reply so far, which a Stop keeps. */
  said = ""
  /** Fails when Stop is pressed, maybe before the run began; whatever the run waits for races with it. */
  halted!: Promise<never>
  constructor(id: string, sink: Sink) {
    this.id = id
    this.sink = sink
    this.arm()
  }
  arm() {
    this.halted = new Promise((_, no) => (this.stop = () => no(new Stopped())))
    this.halted.catch(() => {}) // Stop can come while nothing waits
  }
  emit(e: Ev) {
    if (e.type !== "text_delta") this.log.push(e)
    this.sink.onmessage(JSON.stringify(e))
  }
  /** Waits, unless Stop is pressed. */
  async pause<T>(p: Promise<T>): Promise<T> {
    return Promise.race([p, this.halted])
  }
  async say(text: string, calls: ReturnType<typeof call>[] = []) {
    for (const word of text.match(/\S+\s*/g) ?? []) {
      await this.pause(wait(25))
      this.said += word
      this.emit({ type: "text_delta", text: word })
    }
    this.said = ""
    this.emit({ type: "assistant", text, calls })
    this.emit(usage())
  }
  async result(c: { id: string; name: string }, content: string, ok = true, ms = 700, images: { file: string }[] = []) {
    await this.pause(wait(ms))
    this.emit({ type: "tool_result", id: c.id, name: c.name, ok, content, ...(images.length ? { images } : {}) })
  }
  async approve(tool: string, arg: string, rule: string) {
    this.emit({ type: "status", state: "blocked_permission" })
    const answer = this.pause(new Promise<{ kind: string }>((r) => (this.reply = r)))
    this.emit({ type: "permission_request", seq: ++this.seq, tool, arg, reason: "ask mode", rule })
    const { kind } = await answer
    this.emit({ type: "status", state: "working" })
    this.emit({ type: "permission", tool, arg, decision: kind === "deny" ? "deny" : "allow", reason: "ask mode" })
    return kind !== "deny"
  }
  async run(prompt: string, images: { file: string }[] = []) {
    this.running = true
    try {
      this.emit({ type: "status", state: "working" })
      this.emit({ type: "user", text: prompt, ...(images.length ? { images } : {}) })
      this.emit(wiki())
      await this.pause(wait(600))
      await this.script(prompt.toLowerCase())
      while (this.steer.length) {
        const next = this.steer.shift()!
        if (next.text.includes("password")) {
          this.emit({ type: "notice", message: "A UserPromptSubmit hook blocked your message: no secrets" })
          continue
        }
        this.emit({ type: "user", ...next })
        await this.say("Read that. Carrying on with it in mind.")
      }
      this.emit(done())
      if (user.small_model && !named.has(this.id)) {
        named.add(this.id)
        void wait(800).then(() => {
          titles.set(this.id, `Named: ${prompt.split(/\s+/).slice(0, 4).join(" ")}`)
          this.emit({ type: "title", title: titles.get(this.id), model: String(user.small_model), input: 300, cached: 0, output: 8, cost: 0.0001 })
        })
      }
    } catch (e) {
      if (!(e instanceof Stopped)) this.emit({ type: "error", message: String((e as Error).message) })
      else {
        if (this.said) this.emit({ type: "assistant", text: this.said.trimEnd(), calls: [], stopped: true })
        this.said = ""
        this.emit(done("stopped"))
      }
    }
    this.running = false
    this.arm()
    // As in the core, a message that was waiting starts the next run.
    const next = this.steer.shift()
    if (next) await this.run(next.text, next.images)
  }
  async ask(question: string, options: string[], emit = (e: Ev) => this.emit(e)) {
    const answer = this.pause(new Promise<{ text?: string | null }>((r) => (this.reply = r)))
    emit({ type: "question", question, options })
    this.emit({ type: "question_wait", seq: ++this.seq })
    return (await answer).text
  }
  /** A subagent's run; its steps are [tool, arguments, result]. */
  async subagent(task: { id: string }, agent: string, ms: number, steps: [string, unknown, string][], end: Ev, asks = false) {
    const emit = (ev: Ev) => this.emit({ type: "subagent", id: task.id, agent, ev })
    emit({ type: "user", text: "Look." })
    emit({ type: "status", state: "working" })
    for (const [i, [name, args, content]] of steps.entries()) {
      await this.pause(wait(ms))
      // Ids of its own: some models count from the same number in every conversation.
      const c = { ...call(name, args), id: `s${i}` }
      emit({ type: "assistant", text: "", calls: [c] })
      emit(usage())
      await this.pause(wait(ms))
      emit({ type: "tool_result", id: c.id, name, ok: true, content })
    }
    if (asks) {
      emit({ type: "status", state: "blocked_question" })
      await this.ask("Should generated files count?", ["Yes", "No"], emit)
      emit({ type: "status", state: "working" })
    }
    await this.pause(wait(ms))
    emit(end)
  }
  async script(p: string) {
    if (p.includes("parallel")) {
      const task = (description: string) => call("task", { description, prompt: "Look.", subagent_type: "explore" })
      const [a, b, c] = [task("Find the parser's callers"), task("Read the grammar docs"), task("Check the lexer's tests")]
      await this.say("Three things to look up; they don't depend on each other.", [a, b, c])
      const grep = (pattern: string): [string, unknown, string] => ["grep", { pattern }, `src/main.rs:12: ${pattern}`]
      const read = (path: string): [string, unknown, string] => ["read", { path }, OLD]
      if (p.includes("busy")) {
        this.emit({ type: "subagent", id: a.id, agent: "explore", ev: { type: "retry", error: "HTTP 503", wait: 4 } })
        await this.pause(wait(60_000))
      }
      await Promise.all([
        this.subagent(a, "explore", 1100, [grep("parse("), read("src/main.rs"), read("src/repl.rs"), grep("Ast")], done()),
        this.subagent(b, "explore", 700, [read("docs/grammar.md"), grep("comma")], done(), p.includes("ask")),
        this.subagent(c, "explore", 900, [["glob", { pattern: "tests/**" }, "tests/comma.rs"]], { type: "error", message: "HTTP 529 from api.example.test: overloaded" }),
      ])
      await this.result(a, "`parse` is called in `src/main.rs:12` and `src/repl.rs:40`.", true, 0)
      await this.result(b, "The grammar allows a trailing comma since version 2.", true, 0)
      await this.result(c, "The subagent failed: HTTP 529 from api.example.test: overloaded", false, 0)
      await this.say("Two of the three came back. I'll check the lexer's tests myself.")
    } else if (p.includes("error")) {
      await this.say("Looking at the parser first.")
      throw new Error("openrouter: 502 Bad Gateway: upstream connect error or disconnect/reset before headers")
    }
    else if (p.includes("nothing")) return
    else if (p.includes("busy")) {
      for (const [error, secs] of [["HTTP 503 Service Unavailable from api.example.test: {\"error\":{\"message\":\"No instance is free for this model right now\"}}", 4], ["stream interrupted: the reply broke off", 8]] as const) {
        this.emit({ type: "retry", error, wait: secs })
        await this.pause(wait(secs * 1000 + 500))
        if (secs === 4) for (const text of ["The parser ", "stops at"]) this.emit({ type: "text_delta", text })
        await this.pause(wait(600))
      }
      await this.say("The parser stops at the first comma.")
    }
    else if (p.includes("picture")) {
      const [a, b] = [call("read", { path: "docs/chart.png" }), call("mcp__browser__screenshot", { page: "http://localhost:8080" })]
      await this.say("I'll look at the chart and at the page.", [a, b])
      await this.result(a, "[image: docs/chart.png]", true, 700, [drawn("#3b82f6", 480, 320)])
      await this.result(b, "Two screenshots: wide and narrow.", true, 700, [drawn("#f59e0b", 800, 450), drawn("#10b981", 240, 520)])
      await this.say("The chart is blue. The page is orange when it is wide and green when it is narrow.")
    }
    else if (p.includes("long")) for (let i = 0; i < 40; i++) await this.say(PROSE)
    else if (p.includes("approve")) {
      const c = call("bash", { command: LONG_COMMAND })
      await this.say("I need to run the full check.", [c])
      const ok = await this.approve("bash", LONG_COMMAND, "")
      await this.result(c, ok ? TEST_OUTPUT : "Permission denied (ask mode). Do not retry this call unchanged.", ok)
      const short = call("bash", { command: "npm run lint" })
      await this.say("", [short])
      await this.result(short, "clean", await this.approve("bash", "npm run lint", "bash(npm *)"))
      const args = { title: "Trailing comma in list literals", labels: ["parser", "bug"], body: `${PROSE}\n\n${PROSE}\n\n${PROSE}` }
      const m = call("mcp__tracker__create_issue", args)
      await this.say("", [m])
      const yes = await this.approve(m.name, JSON.stringify(args), m.name)
      await this.result(m, yes ? "Created issue 214" : "Permission denied (ask mode).", yes)
      // From a script the call has no line of its own in the thread.
      const x = call("execute", { code: "from mcp_servers import tracker\ntracker.close_issue(id=213, comment='Fixed by 214')" })
      await this.say("", [x])
      const closed = await this.approve("mcp__tracker__close_issue", JSON.stringify({ id: 213, comment: "Fixed by 214" }), "mcp__tracker__close_issue")
      await this.result(x, `(no output)\n[1 tool call${closed ? "" : ", script failed"}]`, closed)
      await this.say("Checked, and the issue is filed.")
    } else if (p.includes("nudge")) {
      await this.say("I looked at the parser, and it needs")
      this.emit({ type: "user", text: "Note from Telar: your last reply reached the output limit and was cut off. Continue from there: think briefly, and make the next tool call or give your answer.", note: true })
      await this.say("one more branch. Added.")
      this.emit({ type: "user", text: "Note from Telar: Verification failed: `cargo test` exited with code 101. Fix it before finishing.\n\ntest parser::comma ... FAILED", note: true })
      await this.say("Fixed: the branch now reads the closing bracket.")
    } else if (p.includes("question")) {
      const c = call("ask_user", { question: "Which database should the tests use?", options: ["SQLite", "Postgres"] })
      await this.say("One thing first.", [c])
      const text = await this.ask("Which database should the tests use?", ["SQLite", "Postgres"])
      await this.result(c, text ?? "(no answer)")
      await this.say(`Going with ${text ?? "SQLite, since you skipped it"}.`)
    } else if (p.includes("design")) {
      const r = call("read", { path: "src/parser.rs" })
      await this.say("Reading the parser before I plan.", [r])
      await this.result(r, OLD)
      for (let version = 1; ; version++) {
        const c = call("submit_plan", { plan: version === 1 ? PLAN : `${PLAN}\n\nVersion ${version}, with your comment worked in.` })
        await this.say(version === 1 ? "Here is what I would do." : "Changed as you asked.", [c])
        this.emit({ type: "status", state: "blocked_permission" })
        const answer = this.pause(new Promise<{ kind: string; text?: string | null; mode?: string }>((r) => (this.reply = r)))
        this.emit({ type: "plan_request", seq: ++this.seq, modes: ["accept-edits", "ask"] })
        const { kind, text, mode } = await answer
        this.emit({ type: "status", state: "working" })
        const plan = (kind === "approve" && text) || JSON.parse(c.args_json).plan
        if (kind === "approve") {
          this.emit({ type: "plan", id: c.id, plan, decision: "allow", mode })
          await this.result(c, `The user approved the plan. The session is now in ${mode} mode.`)
          break
        }
        this.emit({ type: "plan", id: c.id, plan, decision: "deny", comment: text })
        await this.result(c, `The user wants changes to the plan:\n\n${text}`, false)
      }
      const e = call("edit", { path: "src/parser.rs", old_string: OLD, new_string: NEW })
      await this.say("Carrying it out.", [e])
      this.emit({ type: "permission", tool: "edit", arg: "src/parser.rs", decision: "allow", reason: "accept-edits mode" }) // by the mode, not by the user
      await this.result(e, "Edited src/parser.rs (1 replacement, near line 41)")
      await this.say("The plan is done.")
    } else if (p.includes("plan")) {
      const steps = ["Read the parser", "Accept a trailing comma", "Add a test", "Run the suite"]
      for (let i = 0; i <= steps.length; i++) {
        const c = call("todo", { items: steps.map((text, j) => ({ text, status: j < i ? "done" : j === i ? "in_progress" : "pending" })) })
        await this.say("", [c])
        await this.result(c, "ok", true, 1200)
      }
      await this.say("All four steps are finished.")
    } else if (p.includes("task")) {
      const c = call("task", { subagent_type: "fixer", description: "Fix the lexer", prompt: "Fix the lexer." })
      const sub = (ev: Ev) => this.emit({ type: "subagent", id: c.id, agent: "fixer", ev })
      const patch = "*** Begin Patch\n*** Update File: src/lexer.rs\n@@\n-one\n+uno\n+dos\n@@\n tres\n-four\n*** End Patch\n"
      const calls = [call("edit", { path: "src/parser.rs", old_string: "a", new_string: "b" }), call("apply_patch", { input: patch }), call("edit", { path: "src/main.rs", old_string: "x", new_string: "y" })]
      await this.say("I'll hand this off.", [c])
      sub({ type: "assistant", text: "", calls })
      const said = ["Edited src/parser.rs (1 replacement, near line 7)", "Applied the patch:\nM src/lexer.rs (line 10, 40)", "error: old_string was not found in src/main.rs."]
      for (const [i, x] of calls.entries()) {
        await this.pause(wait(500))
        sub({ type: "tool_result", id: x.id, name: x.name, ok: i < 2, content: said[i] })
      }
      sub(usage())
      await this.result(c, "The lexer and the parser are fixed.")
      await this.say("The subagent fixed both files.")
    } else if (p.includes("edit")) {
      const steps: [ReturnType<typeof call>, string, boolean][] = [
        [call("read", { path: "src/parser.rs" }), "    41\tpub fn parse…", true],
        [call("edit", { path: `${CWD}/src/parser.rs`, old_string: OLD, new_string: NEW }), "Edited src/parser.rs (1 replacement, near line 41)", true],
        [call("write", { path: "docs/grammar.md", content: "# Grammar\n\nLists may end with a comma.\n" }), "Created docs/grammar.md (3 lines)", true],
        [call("write", { path: "CHANGELOG.md", content: "# Changes\n\n- Trailing commas\n" }), "Overwrote CHANGELOG.md (3 lines)", true],
        [call("apply_patch", { input: PATCH }), "Applied the patch:\nM src/lexer.rs (line 88)\nA tests/comma.rs", true],
        [call("edit", { path: "src/main.rs", old_string: "fn main()", new_string: "fn main() -> Result<()>" }), "error: old_string was not found in src/main.rs. Re-read the file; whitespace and indentation must match exactly.", false],
      ]
      for (const [c, text, ok] of steps) {
        await this.say("", [c])
        await this.result(c, text, ok)
      }
      await this.say(PROSE)
    } else {
      const a = call("read", { path: "src/parser.rs" }), b = call("grep", { pattern: "fn parse" })
      await this.say("I'll look at the parser first.", [a, b])
      await this.result(a, "     1\tuse crate::lexer::lex;\n     2\t\n     3\tpub fn parse(input: &str) -> Result<Ast> {")
      await this.result(b, "src/parser.rs:3:pub fn parse(input: &str) -> Result<Ast> {")
      const t = call("bash", { command: "cargo test --lib parser" })
      await this.say("Now the tests.", [t])
      await this.result(t, TEST_OUTPUT, false, 2500)
      const g = call("bash", { command: "git status --short" })
      await this.say("One case fails.", [g])
      await this.result(g, " M src/parser.rs")
      await this.say(PROSE)
    }
  }
}

/** A finished turn: a question, some work, an answer. */
function turn(i: number): Ev[] {
  const a = call("read", { path: `src/part_${i}.rs` }), b = call("bash", { command: `cargo test part_${i}` })
  const e = call("edit", { path: `src/part_${i}.rs`, old_string: OLD, new_string: NEW })
  const ok = (c: { id: string; name: string }, content: string, good = true): Ev => ({ type: "tool_result", id: c.id, name: c.name, ok: good, content })
  return [
    { type: "user", text: `Turn ${i}: make part ${i} accept a trailing comma` },
    { type: "assistant", text: `Reading part ${i} first.`, calls: [a, b] },
    ok(a, OLD), ok(b, TEST_OUTPUT, i % 3 !== 0),
    { type: "assistant", text: "", calls: [e] },
    ok(e, `Edited src/part_${i}.rs (1 replacement, near line ${i * 7})`),
    { type: "assistant", text: `${PROSE}\n\n${PROSE}`, calls: [] },
    usage(), done(),
  ]
}
/** A day of work: 60 messages and about 2,000 steps of every kind. As in the core, only what is
 *  known has a time: the first message, and the checkpoint before a message's first change. */
function marathon(): Ev[] {
  const evs: Ev[] = []
  let clock = Date.now() - 2 * 86_400_000
  const result = (c: { id: string; name: string }, content: string, ok = true) => evs.push({ type: "tool_result", id: c.id, name: c.name, ok, content })
  const reply = (text: string, ...calls: ReturnType<typeof call>[]) => evs.push({ type: "assistant", text, calls }, { type: "usage", input: 20_000 + evs.length * 10, cached: 15_000, output: 300, cost: 0.004 })
  for (let i = 1; i <= 60; i++) {
    evs.push({ type: "status", state: "working" }, { type: "user", text: `Message ${i}: rework part ${i} of the parser, and keep the tests green`, ...(i === 1 ? { after: clock } : {}) })
    for (let j = 1; j <= 11; j++) {
      clock += 20_000
      const path = `src/part_${i}/rule_${j}.rs`
      const look = [call("read", { path }), call("grep", { pattern: `rule_${j}` })]
      reply(j % 4 === 1 ? `On to rule ${j}.` : "", ...look)
      result(look[0], OLD)
      result(look[1], `${path}:1: rule_${j}`)
      const last = j % 3 ? call("edit", { path, old_string: OLD, new_string: NEW }) : call("bash", { command: `cargo test part_${i}::rule_${j}` })
      reply("", last)
      if (j === 3 && i % 4 === 0) evs.push({ type: "status", state: "blocked_permission" }, { type: "status", state: "working" }, { type: "permission", tool: "bash", arg: "", decision: i % 8 ? "allow" : "deny", reason: "ask mode" })
      if (j === 1) evs.push({ type: "checkpoint", turn: i, commit: "", at: clock })
      if (j === 3 && i % 8 === 0) result(last, "Permission denied (ask mode). Do not retry this call unchanged.", false)
      else result(last, j % 3 ? `Edited ${path} (1 replacement, near line ${j})` : TEST_OUTPUT.slice(-200), j !== 6 || i % 3 > 0)
    }
    if (i % 12 === 0) evs.push({ type: "compact", kind: "summary", upto: evs.length, before: 150_000, after: 22_000, cost: 0.01, summary: PROSE })
    if (i === 31) evs.push({ type: "error", message: "openrouter: 502 Bad Gateway: upstream connect error" })
    else {
      reply(PROSE)
      evs.push(done())
    }
    clock += 600_000
  }
  return evs
}
const open = call("bash", { command: "cargo build --release" })
const history: Record<string, { title: string; events: Ev[] }> = {
  "past-long": { title: "Forty turns on the parser", events: Array.from({ length: 40 }, (_, i) => turn(i + 1)).flat() },
  "past-slow": { title: "Slow to load", events: turn(1) },
  "past-broken": { title: "Fails to load once", events: turn(2) },
  "past-cut": { title: "Cut off while building", events: [{ type: "user", text: "Build a release" }, { type: "assistant", text: "Building.", calls: [open] }] },
  "past-error": { title: "Ended in an error", events: [{ type: "user", text: "Explain the lexer" }, { type: "error", message: "anthropic: 529 Overloaded" }] },
  "past-short": { title: "One short turn", events: turn(3) },
  "past-marathon": { title: "Two thousand steps", events: marathon() },
}
let brokenOnce = false
const live = new Map<string, Live>()
const titles = new Map<string, string>()
const named = new Set<string>()

// Rewinding: every message has the same files to put back, except the last one of a session,
// after which nothing changed, and those of past-cut, which have no checkpoint. The first try on
// past-short finds that the files changed meanwhile.
const back = [
  { path: "src/parser.rs", fate: "modified", added: 3, removed: 14 },
  { path: "src/lexer.rs", fate: "modified", added: 1, removed: 2 },
  { path: "tests/comma.rs", fate: "deleted", added: 0, removed: 22 },
  { path: "notes/old.md", fate: "added", added: 40, removed: 0 },
]
const leftOut = [".env", "node_modules/", "target/", "assets/film.mov"]
let folder = 0 // counts the changes to the files, as the snapshots' ids would tell
let edited = false
/** Someone writes a file: the next restore from an older preview has to notice. */
export const touch = () => void folder++
const restored = (files: typeof back, seen: string) => {
  if (seen !== `s${folder}`) return { changed: { seen: `s${folder}`, files: [...files, { path: "src/main.rs", fate: "modified", added: 1, removed: 1 }], left_out: leftOut } }
  return { done: { before: `s${folder++}`, after: `s${folder}`, files } }
}
const usersOf = (id: string) => (live.get(id)?.log ?? history[id]?.events ?? []).filter((e) => e.type === "user").length
const askable = (id: string) => {
  if (live.get(id)?.running) throw "The agent is still working in this session. Stop it first."
}

const FILES = ["Cargo.toml", "README.md", "docs/grammar.md", ...Array.from({ length: 300 }, (_, i) => `src/part_${i}.rs`), "src/lexer.rs", "src/main.rs", "src/parser.rs", "tests/a file with spaces.txt", "tests/comma.rs"]

const DAY = 86_400_000
type Meta = { title?: string; pinned?: boolean; archived?: boolean }
const meta: Record<string, Meta> = { "past-long": { pinned: true } }
const trash = new Set<string>()
const EVERY = ["/home/dev/other", "/home/dev/warp-and-weft"]
const rows = () =>
  [...[...titles].reverse().map(([id, title]) => ({ id, title, cwd: CWD, model: MODEL, end: "", updated: Date.now() })), ...Object.entries(history).map(([id, h], i) => ({ id, title: h.title, cwd: i % 3 === 2 ? EVERY[0] : CWD, model: MODEL, end: "done", updated: Date.now() - i * i * DAY }))]
    .filter((r) => !trash.has(r.id))
    .map((r) => ({ ...r, pinned: false, archived: false, ...meta[r.id], title: meta[r.id]?.title || r.title }))

const rules = () => ({ allow: [] as string[], ask: [] as string[], deny: [] as string[] })
const user = {
  model: MODEL as unknown, small_model: null as unknown, fallback: ["fake/shuttle"], effort: null as unknown, max_cost: 2 as unknown, modes: null,
  permissions: { allow: ["bash(cargo test *)"], ask: ["bash(git push*)"], deny: ["read(.env*)"] },
  sandbox: { enabled: true as unknown, network: false as unknown, writable: ["/home/dev/.cargo"], readable: [] as string[] },
  plugins: { enabled: [] as string[] },
  projects: { [CWD]: { permissions: { ...rules(), allow: ["bash(just *)"] } } } as Record<string, { permissions: ReturnType<typeof rules> }>,
}
let trusted = false
/** The remote MCP server `wiki` asks for a sign-in. */
let signedIn = false
const agent = (name: string, label: string, about: string, more: object = {}) => ({ name, label, about, version: "1.0.0", site: `https://${name}.example`, license: "MIT", connected: false, here: false, update: false, how: `npx -y ${name}@1.0.0`, no: null as string | null, first: false, ...more })
const others = [
  agent("claude", "Claude Agent", "ACP wrapper for Anthropic's Claude", { here: true, first: true }),
  agent("codex", "Codex", "ACP adapter for OpenAI's coding assistant", { first: true }),
  agent("gemini", "Gemini CLI", "Google's official CLI for Gemini", { first: true }),
  agent("cursor", "Cursor", "Cursor's coding agent", { first: true, how: "", no: "the registry has no checksum for its download. Install cursor-agent yourself first" }),
  agent("opencode", "OpenCode", "The open source coding agent", { first: true, connected: true, update: true }),
  agent("qwen-code", "Qwen Code", "Alibaba's Qwen coding assistant"),
  agent("kilo", "Kilo", "The open source coding agent"),
]
let endAgent: (() => void) | null = null
/** Resolves to `r` after a while, or to null when cancelled. */
const slowly = <T>(ms: number, r: () => T) => new Promise<T | null>((done, fail) => {
  endAgent = () => done(null)
  setTimeout(() => {
    try {
      done(r())
    } catch (e) {
      fail(e)
    }
  }, ms / speed)
})
const joined = (name: string) => () => {
  Object.assign(others.find((a) => a.name === name)!, { connected: true, update: false })
  return { state: "ready" }
}
let endLogin: (() => void) | null = null
const wiki = () => ({ type: "mcp", server: "wiki", ok: signedIn, tools: signedIn ? 3 : 0, error: signedIn ? null : "needs sign-in" })
const PLUGINS = [
  { name: "loom-notes", version: "1.2.0", description: "Writes release notes from the merged pull requests", source: "Claude Code", commit: "a1b2c3d", claude: "loom-notes@weavers", hooks: ["SessionStart: node ${CLAUDE_PLUGIN_ROOT}/start.js"], servers: ["plugin_loom-notes_api: npx -y @loom/notes-mcp"] },
  { name: "tidy", version: "", description: "Commands for small cleanups", source: "Claude Code", commit: "", claude: "tidy@weavers", hooks: [], servers: [] },
]
let servers: { name: string; error?: string; base?: string; key_env?: string | null; key?: string | null }[] = [
  { name: "lmstudio", base: "http://127.0.0.1:1234/v1", key_env: null, key: null },
  { name: "groq", base: "https://api.groq.com/openai/v1", key_env: "GROQ_API_KEY", key: null },
  { name: "work", error: "[work] in /home/dev/.config/telar/providers.toml: base_url is missing or not a string" },
]

const sum = (n: number) => ({ input: 90_000 * n, cached: 70_000 * n, output: 4000 * n, cost: 0.11 * n, unpriced: 0 })
const usageReport = (days: number) => {
  const use = Array.from({ length: days }, (_, i) => (i * 7) % 5)
  const total = sum(use.reduce((a, b) => a + b, 0))
  return {
    days: use.map((n, i) => ({ date: new Date(Date.now() - (days - 1 - i) * DAY).toISOString().slice(0, 10), models: n ? { [MODEL]: sum(n) } : {} })),
    models: [{ name: MODEL, sessions: 21, ...total }],
    projects: [{ name: CWD, sessions: 14, ...sum(use.length) }, { name: EVERY[0], sessions: 7, ...sum(3) }],
    total,
    sessions: 21,
  }
}

const changed = (path: string, status: string, added: number, removed: number, more = {}) => ({ path, from: null, status, untracked: status === "added", staged: false, conflict: false, kept: false, added, removed, binary: false, large: false, secret: false, ...more })
let changes = [changed("src/parser.rs", "modified", 14, 3), changed("src/lexer.rs", "renamed", 1, 1, { from: "src/scan.rs" }), changed("tests/comma.rs", "added", 22, 0), changed("notes/old.md", "deleted", 0, 40), changed(".env.local", "added", 2, 0, { secret: true })]
let ahead = 1

const SKILLS = [
  ["weave-tests", "Writes a table of cases before the test, and runs only the file it changed"], ["grammar", "How the grammar file is laid out, and which rules depend on each other"], ["bench", "Compares two builds with the bench folder and says whether the difference is real"],
  ["errors", "The wording of parser errors: what was found, what was expected, where"], ["fuzz", "Starts the fuzzer on one rule and turns a crash into a test"], ["docs-style", "House style for the manual"], ["release-check", "What to look at before a release"],
  ["profile", "Records a flame graph and reads it"], ["unicode", "Rules for identifiers outside ASCII"], ["snapshots", "When to accept a changed snapshot, and when it is a bug"], ["ffi", "The C interface and what must not change in it"],
].map(([name, description]) => ({ name, description, skill: true }))
const tree = (id: string, model: string, task: string, arena: string | null, files: number, added: number, removed: number) => ({ worktree: { id, repo: CWD, path: `/home/dev/.local/share/telar/worktrees/${id}`, branch: `telar/${id}`, base: "main", cwd: CWD, model, task, arena }, stat: { files, added, removed } })
let left = [
  tree("a1", MODEL, "Make the lexer accept underscores in numbers", "arena-1", 3, 41, 6),
  tree("a2", "fake/shuttle", "Make the lexer accept underscores in numbers", "arena-1", 5, 118, 37),
  tree("w1", MODEL, "Split the parser module into one file for each kind of statement", null, 9, 320, 288),
]
const proposal = (name: string, description: string, instructions: string, like: { name: string; path: string; same_name: boolean } | null = null, project: { path: string; text: string } | null = null) =>
  ({ name, description, project: CWD, instructions, text: `---\nname: ${name}\ndescription: ${description}\n---\n\n${instructions}\n`, like, replaces: { project, user: null } })
/** Skills archived from the Skills & hooks page. */
let archived: string[] = []
const memory = {
  project: { path: "", entries: ["Tests run with `just test`; `cargo test` alone misses the grammar fixtures.", "Error messages never end with a full stop."] },
  user: { path: "", entries: ["Prefers small commits with the reason in the body, not only what changed."] },
  limit: 3000,
  proposals: [
    proposal("regenerate-grammar", "Rebuild the grammar tables and fix the snapshots that change with them", "1. Run `just grammar`.\n2. Run `just test` and read each changed snapshot.\n3. Accept a snapshot only when the change comes from the grammar.", { name: "snapshots", path: `${CWD}/.telar/skills/snapshots`, same_name: false }),
    proposal("release-check", "What to look at before a release, and in which order", "1. Run `just test`.\n2. Read the changelog against `git log`.\n3. Build with `just release --dry-run`.\n4. Look at the size of the binary.\n5. Open the manual from the build and click through the first page.", { name: "release-check", path: `${CWD}/.telar/skills/release-check`, same_name: true }, {
      path: `${CWD}/.telar/skills/release-check`,
      text: "---\nname: release-check\ndescription: What to look at before a release\n---\n\n1. Run `just test`.\n2. Read the changelog.\n3. Build with `just release --dry-run`.\n4. Look at the size of the binary.\n",
    }),
    proposal("time-the-parser", "Measure a parser change on the large fixture", "1. Run `just bench large`.\n2. Compare with the numbers in `bench/last.json`."),
  ],
  recipes: [
    { name: "changelog", description: "Write the changelog since the last tag", params: { version: "", tone: "plain" }, model: MODEL, project: true, ok: true },
    { name: "triage", description: "Read new issues and suggest labels", params: {}, model: null, project: false, ok: true },
    { name: "broken", description: "unknown key `modle` at line 3", params: {}, model: null, project: false, ok: false },
  ],
  schedules: [{ name: "weekly", at: "Fri 16:00", recipe: "changelog", cwd: CWD, next: "Fri 2 Jan 16:00", max_cost: 0.25 }],
}

const commands: Record<string, (a: Record<string, never>) => unknown> = {
  list_projects: () => [CWD, ...EVERY],
  set_session_meta: ({ id, title, pinned, archived }) => {
    const m = (meta[id] ??= {})
    if (title !== undefined) m.title = title
    if (pinned !== undefined) m.pinned = pinned
    if (archived !== undefined) m.archived = archived
  },
  delete_session: ({ id }) => (trash.add(id), [id]),
  restore_sessions: ({ ids }) => (ids as string[]).forEach((id) => trash.delete(id)),
  settings_get: ({ cwd }) => ({ file: "/home/dev/.config/telar/settings.toml", folder: cwd, user, project: null, managed: null, managed_file: "/etc/telar/managed.toml", sandbox_error: null }),
  settings_set: ({ key, value }) => {
    const [a, b] = String(key).split(".")
    if (b) (user.sandbox as Record<string, unknown>)[b] = value
    else (user as Record<string, unknown>)[a] = value
  },
  settings_list: ({ key, add, remove, project }) => {
    const [a, b] = String(key).split(".")
    const of = project ? (user.projects[project] ??= { permissions: rules() }) : user
    const list = (b ? (of as unknown as Record<string, Record<string, string[]>>)[a][b] : user.fallback) as string[]
    if (remove && list.includes(remove)) list.splice(list.indexOf(remove), 1)
    if (add) list.push(add)
  },
  providers_get: () => ({ file: "/home/dev/.config/telar/providers.toml", error: null, list: servers }),
  provider_add: ({ name, base, keyed }) => {
    if (!String(base).startsWith("http")) throw "base_url is not a URL"
    if (servers.some((p) => p.name === name)) throw "there is already a provider with this name; pick another"
    servers.push({ name, base, key_env: keyed ? `${String(name).toUpperCase()}_API_KEY` : null, key: null })
  },
  provider_remove: ({ name }) => void (servers = servers.filter((p) => p.name !== name)),
  save_key: ({ provider, key }) => {
    if (String(key).length < 8) throw "That doesn't look like an API key."
    const p = servers.find((p) => p.name === provider)
    if (p) p.key = "keyring"
  },
  // As after a pull that changed a hook and the settings, until it is trusted.
  trust_review: ({ cwd }) => ({
    folder: cwd,
    trusted_by: [cwd],
    changed: !trusted,
    items: [
      { kind: "hook", name: "PostToolUse · Edit|Write", text: "cargo fmt", mark: "a1" },
      { kind: "hook", name: "Stop", text: "./scripts/check.sh --all", mark: "a2" },
      { kind: "mcp", name: "issues", text: "npx -y @loom/issues-mcp", mark: "a3" },
      { kind: "settings", name: ".telar/settings.toml", text: '[permissions]\nallow = ["bash(just *)"]', mark: "a4" },
      { kind: "command", name: "/fix · allowed-tools: Bash(git status:*)", text: "git status --short", mark: "a6" },
      { kind: "recipe", name: "nightly · accept-edits", text: "Update the changelog.", mark: "a5" },
    ],
    new: trusted ? [] : ["a2", "a4"],
    gone: trusted ? [] : ["docs"],
    lsp: ["rust-analyzer"],
  }),
  trust_set: ({ seen }) => void (trusted = seen !== null),
  usage: ({ days }) => usageReport(Number(days)),
  changes_status: () => ({ root: CWD, branch: "fix/commas", head: true, upstream: "origin/fix/commas", ahead, behind: 0, files: changes, more: 0, trusted, trust: CWD, push: { from: "fix/commas", remote: "origin", branch: "fix/commas", new: false }, remotes: 1, pull_request: ahead === 0 }),
  changes_diff: ({ path }) => ({ hunks: [{ id: "h0", oldStart: 10, newStart: 10, lines: [{ type: "context", text: "fn list(&mut self) {", noEol: false }, { type: "remove", text: `    self.item(); // ${path}`, noEol: false }, { type: "add", text: "    while self.item() && self.comma() {}", noEol: false }, { type: "context", text: "}", noEol: false }] }], binary: false, large: false, truncated: false }),
  changes_commit: async ({ paths, message }) => {
    await wait(800)
    if (String(message).includes("fail")) throw "pre-commit: cargo clippy\nerror: unused variable: `x`"
    changes = changes.filter((c) => !(paths as string[]).includes(c.path))
    ahead++
    return "3f9c2ab"
  },
  changes_push: async () => (await wait(900), (ahead = 0), null),
  changes_pull_request: () => null,
  open_url: () => null,
  mcp_login: () => new Promise<void>((r) => {
    endLogin = r
    setTimeout(() => {
      if (endLogin === r) signedIn = true
      r()
    }, 3000 / speed)
  }),
  mcp_login_cancel: () => {
    endLogin?.()
    endLogin = null
  },
  mcp_logout: () => void (signedIn = false),
  agents_list: async () => (await wait(400), others.map((a) => ({ ...a }))),
  agents_connected: () => others.filter((a) => a.connected).map((a) => ({ ...a, about: "", site: "" })),
  // claude asks which sign-in, codex has one in the browser, gemini fails, the others just work.
  agent_connect: ({ name }) => slowly(1500, () => {
    if (name === "gemini") throw "Gemini CLI couldn't be connected: the agent exited: npm error 404"
    if (name === "codex") return { state: "sign_in", methods: [{ id: "chatgpt", name: "ChatGPT", about: "", terminal: null }] }
    if (name === "claude") return { state: "sign_in", methods: [{ id: "sub", name: "Claude subscription", about: "", terminal: ["npx", "-y", "claude@1.0.0", "--cli", "auth", "login"] }, { id: "console", name: "Anthropic Console", about: "Pay by use", terminal: null }] }
    return joined(String(name))()
  }),
  agent_sign_in: ({ name, method }) => slowly(2500, () => (method === "console" ? { state: "sign_in", methods: [{ id: "console", name: "Anthropic Console", about: "Pay by use", terminal: null }] } : joined(String(name))())),
  agent_cancel: () => endAgent?.(),
  agent_remove: ({ name }) => void Object.assign(others.find((a) => a.name === name)!, { connected: false }),
  "plugin:event|listen": () => 0,
  "plugin:event|unlisten": () => null,
  close_seen: () => null,
  export_session: () => "/home/dev/session.md",
  bench_mode: () => null,
  set_lang: () => null,
  ui_log: ({ message }) => console.error(message),
  home_dir: () => CWD,
  data_dir: () => "/home/dev/.local/share/telar",
  warm: () => null,
  connect_status: () => ({ openrouter: "keyring", cloudflare: null, anthropic: "environment", tavily: null }),
  list_models: () => [
    { spec: MODEL, name: "Weaver 2 (fake, long context)", detail: "Fake", free: false, context: 200_000, price: [1, 5] },
    { spec: "fake/shuttle", name: "Shuttle", detail: "Fake", free: true, context: 32_000, price: [0, 0] },
  ],
  list_sessions: ({ limit, archived }) => rows().filter((r) => r.archived === Boolean(archived)).slice(0, limit ?? 60),
  search_sessions: ({ q }) => Object.entries(history).filter(([, h]) => q && h.title.toLowerCase().includes(String(q).toLowerCase())).map(([id, h]) => ({ id, title: h.title, cwd: CWD, model: MODEL, end: "done", snippet: "trailing comma" })),
  session_events: async ({ id }) => {
    if (id === "past-slow") await wait(4000)
    if (id === "past-broken" && !brokenOnce) {
      brokenOnce = true
      await wait(300)
      throw "reading events.jsonl: line 12 is not valid JSON"
    }
    return live.get(id)?.log ?? [started(id), ...(history[id]?.events ?? [])]
  },
  start_session: async ({ task, images, resume, before, mode, on }) => {
    const text = String(task).toLowerCase()
    await wait(300)
    if (text.includes("fail start")) throw "opening /home/dev/loom: No such file or directory"
    const kept = store(text, images)
    const s = new Live(uid("live-"), on)
    s.running = true // what comes before the prompt is read waits
    live.set(s.id, s)
    if (resume) {
      const evs = (live.get(resume)?.log ?? history[resume]?.events ?? []).filter((e) => e.type !== "session_start")
      const users = evs.flatMap((e, i) => (e.type === "user" ? [i] : []))
      s.log.push(...evs.slice(0, before == null ? undefined : users[before]))
      if (before != null) live.delete(resume)
    }
    setTimeout(() => {
      s.emit(started(s.id, resume, mode))
      s.emit({ type: "mcp", server: "tracker", ok: true, tools: 6, error: null })
      s.emit(wiki())
      if (!text.includes("die")) return void (titles.set(s.id, task), s.run(task, kept))
      live.delete(s.id)
      s.emit({ type: "status", state: "error" })
      s.emit({ type: "error", message: "OPENROUTER_API_KEY is not set" })
    }, 200 / speed)
    return s.id
  },
  send_message: ({ id, text, images }) => {
    const s = live.get(id)
    if (!s) throw "session is not running in this window"
    const kept = store(text, images)
    if (s.running) s.steer.push({ text, images: kept })
    else void s.run(text, kept)
  },
  session_image: ({ file }) => stored.get(file) ?? Promise.reject("this image is gone"),
  reply: ({ id, kind, text, mode }) => live.get(id)?.reply?.({ kind, text, mode }),
  stop_session: ({ id }) => {
    const s = live.get(id)
    if (s?.running) s.stop?.()
  },
  set_mode: () => null,
  set_model: () => null,
  revert_edits: ({ calls }) => (calls as string[]).slice(1).map((id) => ({ id, error: "src/parser.rs changed since this edit" })),
  rewind_preview: async ({ id, message }) => {
    askable(id)
    await wait(400)
    if (id === "past-cut") return { state: "unknown" }
    if (usersOf(id) > 1 && Number(message) === usersOf(id) - 1) return { state: "unchanged" }
    return { state: "known", seen: `s${folder}`, files: back, left_out: leftOut }
  },
  rewind_files: async ({ id, seen }) => {
    askable(id)
    await wait(500)
    if (id === "past-short" && !edited) {
      edited = true
      touch()
    }
    return restored(back, seen)
  },
  rewind_undo: async ({ id, seen }) => {
    askable(id)
    await wait(300)
    return restored(back, seen)
  },
  last_request: () => "{}",
  context_parts: () => ({ system: 4000, memory: 1200, tools: 9000, history: 30_000 }),
  harness: () => ({
    commands: bare ? [] : [{ name: "explain", description: "Explain a file" }, { name: "release", description: "Bump the version, write the changelog and tag the commit" }, ...SKILLS.filter((s) => !archived.includes(s.name))],
    hooks: bare ? [] : [{ event: "PreToolUse", matcher: "Bash", command: "./scripts/check-command.sh" }, { event: "PostToolUse", matcher: "Edit|Write", command: "just fmt" }],
    agents: bare ? [] : [{ name: "reviewer", description: "Reads a diff and reports only what is wrong with it" }],
    mcp: bare ? [] : [{ name: "tracker", source: "/home/dev/loom/.mcp.json", signed_in: false }, { name: "wiki", source: "/home/dev/.config/telar/mcp.json", signed_in: signedIn }],
    plugins: bare ? [] : PLUGINS.map((p) => ({ ...p, on: user.plugins.enabled.includes(p.claude) })),
    sources: [],
    trusted,
  }),
  project_files: () => FILES,
  pick_folder: () => "/home/dev/other",
  list_worktrees: () => (bare ? [] : left),
  worktree_close: ({ id, apply }) => {
    const w = left.find((x) => x.worktree.id === id)
    left = left.filter((x) => x !== w)
    return apply ? w?.stat : null
  },
  memory_page: () => (bare ? { ...memory, project: { path: "", entries: [] }, user: { path: "", entries: [] }, proposals: [], recipes: [], schedules: [] } : memory),
  memory_remove: ({ scope, entry }) => {
    const m = memory[scope as "project" | "user"]
    m.entries = m.entries.filter((e) => e !== entry)
  },
  curator_accept: ({ name, user, text, old }) => {
    const p = memory.proposals.find((p) => p.name === name)
    if (p?.text !== text || (p?.replaces[user ? "user" : "project"]?.text ?? null) !== old) throw `${name} changed since you read it; look at it again`
    memory.proposals = memory.proposals.filter((p) => p.name !== name)
  },
  // Slow, as with thousands of session logs.
  curator_check: async () => {
    await wait(900)
    const at = (name: string, folder: string, movable: boolean) => ({ name, path: `${folder}/skills/${name}`, movable })
    const ago = (days: number) => Date.now() - days * 86_400_000
    if (bare) return { days: 60, sessions: 3, since: ago(12), covered: false, stale: [], alike: [] }
    return {
      days: 60, sessions: 214, since: ago(190), covered: true,
      stale: [{ ...at("unicode", "/home/dev/.config/telar", true), tokens: 58, last: ago(97) }, { ...at("ffi", `${CWD}/.telar`, true), tokens: 41, last: null }, { ...at("docs-style", "/home/dev/.claude", false), tokens: 33, last: ago(71) }],
      alike: [[at("bench", `${CWD}/.telar`, true), at("profile", "/home/dev/.claude", false)]],
    }
  },
  curator_archive: ({ name }) => void archived.push(name),
  curator_restore: ({ name }) => void (archived = archived.filter((x) => x !== name)),
  curator_reject: ({ name }) => void (memory.proposals = memory.proposals.filter((p) => p.name !== name)),
  evolve_state: () => {
    const on = evolve.runs[0]
    if (on?.running && ++on.run.done >= on.run.of) {
      on.running = false
      on.run.step = "finished"
    }
    return { ...evolve, runs: bare ? [] : evolve.runs, tasks: bare ? [] : evolve.tasks, sandbox: null }
  },
  evolve_changes: () => [
    ["guardrails.md", "Don't guess commands.\nAsk before you delete.\n", "Don't guess commands.\nAfter an edit, run the narrowest test that covers it, not the whole suite.\nAsk before you delete.\n"],
    ["skills/find-cause/SKILL.md", "", "---\ndescription: When a test fails and the cause isn't in the test's own file\n---\nRead the assertion first, then the function it calls. Follow the value back to where it is made.\n"],
  ],
  evolve_start: ({ start }) => void evolve.runs.unshift({ run: { ...EVOLVE_RUN, ...(start as object), id: `run${evolve.runs.length}`, trees: [EVOLVE_RUN.trees[0]], best: 0, verdicts: [], step: "baseline", spent: 0, done: 0, of: 12 }, running: true, better: null, in_use: false }),
  evolve_stop: () => void Object.assign(evolve.runs[0], { running: false }),
  evolve_apply: ({ id }) => {
    evolve.applied = { "guardrails.md": "After an edit, run the narrowest test that covers it, not the whole suite.\n" }
    evolve.can_undo = true
    evolve.runs.forEach((r) => (r.in_use = r.run.id === id))
  },
  evolve_undo: () => {
    evolve.applied = {}
    evolve.can_undo = false
    evolve.runs.forEach((r) => (r.in_use = false))
  },
  evolve_task: ({ check }) => void evolve.tasks.push({ name: "fix-the-failing-tests", prompt: "Fix the failing tests", check }),
  evolve_task_remove: ({ name }) => void (evolve.tasks = evolve.tasks.filter((x) => x.name !== name)),
  schedule_run: () => {},
  schedule_remove: ({ name }) => void (memory.schedules = memory.schedules.filter((x) => x.name !== name)),
}

const versus = (before: [number, number], after: [number, number], cost: number, cost_p: number) => ({ before, after, success: after[0] / after[1] - before[0] / before[1], success_p: 0.4, cost, cost_p })
const EVOLVE_RUN: EvolveRun = {
  id: "9f3c", started: 1767000000, tasks: "/home/dev/.local/share/telar/evolve/tasks", holdout: null, model: "openrouter/mistralai/devstral-2512", editor: "openrouter/mistralai/devstral-2512",
  search: ["a", "b", "c"], held: ["d", "e", "f"], rounds: 2, runs: 2, finals: 3, budget: 2, spent: 0.84, best: 2, step: "finished", done: 18, of: 18, error: null,
  trees: [
    { why: "", versus: null, kept: true },
    { why: "It read whole files to find one function. It should search first and read only that part.", versus: versus([4, 6], [3, 6], 0.93, 0.4), kept: false },
    { why: "It ran the whole test suite after every edit. Now it runs the narrowest test that covers the change.", versus: versus([4, 6], [5, 6], 0.76, 0.03), kept: true },
  ],
  verdicts: [{ tree: 2, versus: versus([6, 9], [7, 9], 0.78, 0.011), chance: 0.05, better: true }],
}
const evolve: { runs: EvolvePage["runs"]; tasks: EvolvePage["tasks"]; applied: Record<string, string>; can_undo: boolean } = {
  runs: [
    { run: EVOLVE_RUN, running: false, better: true, in_use: false },
    { run: { ...EVOLVE_RUN, id: "77aa", started: 1766500000, step: "probe", best: 0, verdicts: [], trees: EVOLVE_RUN.trees.slice(0, 2), spent: 1, budget: 1, error: "the budget of $1.00 is spent. It can go on from here with a higher one" }, running: false, better: null, in_use: false },
  ],
  tasks: [
    { name: "trailing-commas-in-calls", prompt: "The parser rejects a trailing comma in a call. Make it accept one and add a test.", check: "cargo test -q commas" },
    { name: "repl-history", prompt: "Keep the last 100 lines of the REPL between runs, in the data folder.", check: "cargo test -q history" },
    { name: "faster-lexer", prompt: "Lexing big files is slow. Find out why and fix it.", check: "./bench.sh 200" },
    { name: "error-spans", prompt: "Errors should point at the token, not the line.", check: "cargo test -q spans" },
  ],
  applied: {},
  can_undo: false,
}

/** For tests: called before each command, which waits for what it returns. */
export const hook: { before?: (cmd: string, args: Record<string, unknown>) => unknown } = {}

export function install() {
  let id = 0
  Object.assign(window, {
    __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    __TAURI_INTERNALS__: {
      transformCallback: () => ++id,
      unregisterCallback: () => {},
      // Channels arrive as the objects themselves, so `on.onmessage` reaches the app directly.
      invoke: async (cmd: string, args: Record<string, never> = {}) => {
        if (!commands[cmd]) throw `the fake has no command ${cmd}`
        await hook.before?.(cmd, args)
        return structuredClone(await commands[cmd](args))
      },
    },
  })
}
