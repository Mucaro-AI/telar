// Checks the app's own logic against the fake core (src/dev/fake.ts): `npm test`.
// Vite loads the TypeScript, so there is nothing to build and no test runner to add.
import assert from "node:assert/strict"
import { readFileSync, readdirSync } from "node:fs"
import { tmpdir } from "node:os"
import { after, test } from "node:test"
import { createServer } from "vite"

const store = new Map()
Object.assign(globalThis, {
  window: globalThis,
  location: { search: "?fake&speed=50" },
  localStorage: { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: (k) => store.delete(k) },
  document: { documentElement: {} },
  requestAnimationFrame: (f) => setTimeout(f, 1),
  cancelAnimationFrame: clearTimeout,
})
const vite = await createServer({ cacheDir: `${tmpdir()}/telar-ui-test`, root: new URL("..", import.meta.url).pathname, server: { middlewareMode: true, ws: false, watch: null }, optimizeDeps: { noDiscovery: true }, appType: "custom", logLevel: "error" })
after(() => vite.close())
const { install, hook, touch } = await vite.ssrLoadModule("/src/dev/fake.ts")
install()
const { actions, getState, subscribe, drafts, draftKey, draftOf, onNote } = await vite.ssrLoadModule("/src/lib/session.ts")
const { diffLines, diffHunks } = await vite.ssrLoadModule("/src/lib/diff.ts")
const { approvalKey } = await vite.ssrLoadModule("/src/lib/approval-keys.ts")
const { timeline, nextTurn, known } = await vite.ssrLoadModule("/src/lib/timeline.ts")
const { pasted, pickable } = await vite.ssrLoadModule("/src/lib/pictures.ts")
const invoke = (cmd, args) => globalThis.__TAURI_INTERNALS__.invoke(cmd, args)
await actions.init()

/** Looks at every change, since some states last only a moment, and now and then for what isn't in the state. */
const until = (what, ok) => new Promise((resolve, reject) => {
  const end = (f, v) => (off(), clearInterval(poll), clearTimeout(limit), f(v))
  const look = () => {
    try {
      const s = getState()
      if (ok(s)) end(resolve, s)
    } catch (e) {
      end(reject, e)
    }
  }
  const off = subscribe(look), poll = setInterval(look, 10)
  const limit = setTimeout(() => end(reject, new assert.AssertionError({ message: `never happened: ${what}` })), 5000)
  look()
})
const calls = (s) => s.messages.flatMap((m) => m.parts).filter((p) => p.type === "tool-call")
/** Records what the app asks the core, and holds the commands named in `held` until they are let go. */
const watchCore = (...held) => {
  const seen = [], go = {}
  const gates = Object.fromEntries(held.map((cmd) => [cmd, new Promise((ok) => (go[cmd] = ok))]))
  hook.before = (cmd, args) => (seen.push([cmd, args]), gates[cmd])
  return { go, asked: (cmd) => seen.filter(([c]) => c === cmd).map(([, args]) => args) }
}
const draft = () => draftOf(draftKey(getState())).text
const users = (s) => s.messages.filter((m) => m.role === "user").map(text)
const text = (m) => m.parts.map((p) => p.text ?? "").join("")

test("a line diff keeps unchanged lines as context", () => {
  const d = diffLines(["a", "b", "c", "d"], ["a", "x", "c", "d", "e"])
  assert.deepEqual(d.map((l) => l.type[0] + l.text), ["ca", "rb", "ax", "cc", "cd", "ae"])
  assert.deepEqual(diffLines([], ["n"]), [{ type: "add", text: "n" }])
  // Rebuilding both sides from the diff gives the originals.
  const a = "q w e r t y q w e".split(" "), b = "w e q r y t q e".split(" "), both = diffLines(a, b)
  assert.deepEqual(both.filter((l) => l.type !== "add").map((l) => l.text), a)
  assert.deepEqual(both.filter((l) => l.type !== "remove").map((l) => l.text), b)
})

test("a diff of two files shows the changes with a few lines around them", () => {
  const a = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`), b = a.toSpliced(1, 1, "two").toSpliced(20, 0, "new")
  const [first, second, ...more] = diffHunks(a.join("\n") + "\n", b.join("\n"))
  assert.equal(more.length, 0)
  assert.deepEqual([first.oldStart, first.newStart, first.lines.map((l) => l.type[0]).join("")], [1, 1, "craccc"])
  assert.deepEqual([second.oldStart, second.newStart, second.lines.map((l) => l.type[0]).join("")], [18, 18, "cccaccc"])
  assert.deepEqual(diffHunks("same\n", "same"), [])
})

test("a proposed skill is added only as it was shown", async () => {
  const p = (await actions.memoryPage()).proposals.find((p) => p.replaces.project)
  await assert.rejects(async () => actions.acceptSkill({ ...p, text: "older" }, false), /changed since/)
  await assert.rejects(async () => actions.acceptSkill({ ...p, replaces: { project: null, user: null } }, false), /changed since/)
  const core = watchCore()
  await actions.acceptSkill(p, false)
  hook.before = undefined
  assert.deepEqual(core.asked("curator_accept"), [{ name: p.name, user: false, text: p.text, old: p.replaces.project.text }])
})

test("typing never answers an approval", () => {
  const key = (k, mods = {}) => ({ key: k, ctrlKey: false, metaKey: false, altKey: false, repeat: false, isComposing: false, ...mods })
  const at = (o = {}) => ({ place: "page", dialog: false, typing: false, rule: true, ...o })
  assert.equal(approvalKey(key("y"), at()), "allow")
  assert.equal(approvalKey(key("a"), at()), "always")
  assert.equal(approvalKey(key("a"), at({ rule: false })), null)
  assert.equal(approvalKey(key("n"), at()), "deny")
  for (const mod of ["ctrlKey", "metaKey", "altKey", "repeat"]) assert.equal(approvalKey(key("a", { [mod]: true }), at()), null, mod)
  assert.equal(approvalKey(key("y"), at({ dialog: true })), null)
  assert.equal(approvalKey(key("y"), at({ typing: true })), null)
  for (const place of ["field", "empty-composer"]) for (const k of ["y", "a", "n", "Enter"]) assert.equal(approvalKey(key(k), at({ place })), null, `${k} in ${place}`)
  assert.equal(approvalKey(key("Enter", { ctrlKey: true }), at({ place: "empty-composer" })), "allow")
  assert.equal(approvalKey(key("Escape"), at({ place: "empty-composer" })), "deny")
  assert.equal(approvalKey(key("Enter", { ctrlKey: true }), at({ place: "field" })), null)
  assert.equal(approvalKey(key("Escape"), at({ place: "field" })), null)
})

test("two sessions opened quickly don't mix, and a failed load can be retried", async () => {
  const slow = actions.open("past-slow")
  assert.equal(getState().load, "loading")
  await actions.open("past-short")
  await slow
  assert.equal(getState().viewing, "past-short")
  assert.deepEqual(getState().messages.filter((m) => m.role === "user").map(text), ["Turn 3: make part 3 accept a trailing comma"])

  await actions.open("past-broken")
  assert.match(getState().load.error, /not valid JSON/)
  await actions.open("past-broken")
  assert.equal(getState().load, null)
  assert.equal(getState().messages.length, 2)
})

test("a call cut off by the end of the log is stopped, not running", async () => {
  await actions.open("past-cut")
  assert.deepEqual(calls(getState()).map((c) => c.args.__status), ["stopped"])
})

test("edits get their line, status and counts from the result", async () => {
  actions.reset()
  assert.equal(await actions.send("make an edit"), true)
  const s = await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  const files = calls(s).filter((c) => c.toolName === "edit").map((c) => c.args.files)
  const [edit] = files[0]
  assert.equal(edit.hunks[0].oldStart, 41)
  assert.deepEqual(["add", "remove"].map((t) => edit.hunks[0].lines.filter((l) => l.type === t).length), [2, 2])
  assert.equal(files[1][0].status, "added")
  assert.equal(files[2][0].status, "modified", "an overwritten file was already there")
  assert.equal(files[4][0].hunks[0].newStart, 0, "a refused edit has no line")
})

test("a start that fails, or dies before it reads the prompt, leaves nothing behind", async () => {
  actions.reset()
  assert.equal(await actions.send("fail start"), false)
  assert.match(getState().error, /No such file/)
  assert.deepEqual([getState().id, getState().running, getState().messages.length], [null, false, 0])
  assert.equal(await actions.send("die"), false)
  assert.match(getState().error, /is not set/)
  assert.deepEqual([getState().id, getState().running, getState().failed], [null, false, false])
  assert.equal(await actions.send("hello"), true, "the next try starts afresh")
  assert.equal(getState().error, null)
})

test("Stop closes open calls, a new prompt clears the error, and streaming keeps old turns", async () => {
  await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  const before = getState().messages
  await actions.send("approve this")
  const s = await until("approval", (s) => s.permission)
  assert.ok(before.every((m, i) => s.messages[i] === m), "finished messages are the same objects")
  actions.stop()
  const stopped = await until("stopped", (s) => !s.running)
  assert.equal(calls(stopped).at(-1).args.__status, "stopped")

  await actions.send("error please")
  await until("error", (s) => s.failed)
  assert.equal(await actions.again(), true)
  await until("the same prompt again", (s) => s.messages.filter((m) => text(m) === "error please").length === 2)
  assert.equal(getState().error, null)
  await until("error", (s) => s.failed)
})

test("a reply that is stopped keeps its text and says so", async () => {
  actions.reset()
  await actions.send("a long story")
  const { id } = await until("some text", (s) => text(s.messages.at(-1)).split(" ").length > 5)
  actions.stop()
  const s = await until("stopped", (s) => !s.running)
  const said = text(s.messages.at(-1))
  assert.equal(s.messages.at(-1).stopped, true)
  actions.reset()
  const kept = (await invoke("session_events", { id })).findLast((e) => e.type === "assistant")
  assert.ok(kept.stopped && kept.text && said.trimEnd().endsWith(kept.text))
})

test("a wait for another try says why and until when, and ends with the reply or a Stop", async () => {
  actions.reset()
  await actions.send("the model is busy")
  const first = await until("the first wait", (s) => s.retry)
  assert.match(first.retry.error, /^HTTP 503/)
  assert.ok(first.retry.until > Date.now() && first.retry.until <= Date.now() + 4000)
  await until("half a reply", (s) => text(s.messages.at(-1)) !== "" && !s.retry)
  assert.equal(text((await until("the second wait", (s) => s.retry)).messages.at(-1)), "", "the half that broke off is gone")
  const s = await until("done", (s) => !s.running)
  assert.deepEqual([s.retry, text(s.messages.at(-1))], [null, "The parser stops at the first comma."])

  await actions.send("busy again")
  await until("a wait", (s) => s.retry)
  actions.stop()
  assert.equal((await until("stopped", (s) => !s.running)).retry, null)
})

test("a run that ends with an empty reply wasn't stopped", async () => {
  actions.reset()
  await actions.send("say nothing")
  const s = await until("the end", (s) => s.id && !s.running && s.messages.at(-1)?.ended)
  assert.deepEqual([s.messages.at(-1).parts, s.messages.at(-1).stopped], [[], undefined])
})

test("choosing a folder during a run keeps the run and its approval", async () => {
  await actions.send("approve this")
  const { id } = await until("approval", (s) => s.permission)
  await actions.pickFolder()
  assert.equal(getState().cwd, "/home/dev/other")
  assert.equal(getState().messages.length, 0)
  assert.ok(getState().bg[id].permission)
  await actions.open(id)
  assert.ok(getState().permission)
  actions.stop()
  await until("stopped", (s) => !s.running)
})

test("a running session is in the list, so it can be reopened after switching away", async () => {
  actions.reset()
  assert.equal(await actions.send("a question for the list"), true)
  const { id } = getState()
  await until("listed", (s) => s.running && s.sessions.some((r) => r.id === id))
  await actions.pickFolder()
  assert.equal(getState().id, null)
  await actions.open(id)
  assert.equal(getState().id, id)
  await actions.stop()
})

test("the mode is the session's own, and full access is never shown as less", async () => {
  await actions.setMode("full")
  assert.equal(await actions.send("approve with full access"), true)
  const { id, mode } = getState()
  assert.equal(mode, "full")
  await actions.open("past-short")
  await actions.setMode("plan") // for new chats: no session is live here
  assert.equal(getState().bg[id].mode, "full")
  await actions.open(id)
  assert.equal(getState().mode, "full")

  // Off is shown once the core has it; on, before.
  let core = watchCore("set_mode")
  const off = actions.setMode("ask")
  await until("asked", () => core.asked("set_mode").length)
  assert.equal(getState().mode, "full")
  core.go.set_mode()
  await off
  assert.equal(getState().mode, "ask")
  core = watchCore("set_mode")
  const on = actions.setMode("full")
  await until("asked", () => core.asked("set_mode").length)
  assert.equal(getState().mode, "full")
  core.go.set_mode()
  await on
  actions.reset()
  assert.equal(getState().mode, "plan", "a switch in a session doesn't carry over to new chats")

  // A switch while the session starts reaches it.
  core = watchCore("start_session")
  const sent = actions.send("approve while it starts")
  const early = actions.setMode("full")
  core.go.start_session()
  await Promise.all([sent, early])
  assert.deepEqual(core.asked("set_mode").map((a) => [a.id, a.mode]), [[getState().id, "full"]])
  assert.equal(getState().mode, "full")
  actions.stop()

  // One left while it starts has the mode it was started in, not the one new chats have by then.
  actions.reset()
  await actions.setMode("full")
  core = watchCore("start_session")
  const left = actions.send("approve in the background")
  actions.stop()
  await actions.open("past-short")
  await actions.setMode("ask")
  core.go.start_session()
  await left
  const [other] = Object.values(getState().bg).filter((b) => b.messages.some((m) => text(m) === "approve in the background"))
  assert.equal(other.mode, "full")
  assert.deepEqual(core.asked("stop_session"), [{ id: other.id }], "one press of Stop is enough")
  actions.reset()
})

test("a model picked while the session starts reaches it, or the picker goes back", async () => {
  actions.reset()
  const from = getState().model
  let core = watchCore("start_session")
  const sent = actions.send("approve while it starts")
  const early = actions.setModel("fake/shuttle")
  assert.equal(getState().model, "fake/shuttle")
  core.go.start_session()
  await Promise.all([sent, early])
  assert.deepEqual(core.asked("set_model"), [{ id: getState().id, model: "fake/shuttle" }])
  assert.equal(getState().model, "fake/shuttle")
  actions.stop()

  // Refused, in a session that was left meanwhile: only that one shows it.
  actions.reset()
  await actions.setModel(from)
  core = watchCore("start_session")
  const left = actions.send("approve in the back")
  const refused = actions.setModel("acp/other")
  await actions.open("past-short")
  const { before } = hook
  hook.before = (cmd, args) => (cmd === "set_model" ? Promise.reject("Start a new session to switch") : before(cmd, args))
  core.go.start_session()
  await Promise.all([left, refused])
  const [other] = Object.values(getState().bg).filter((b) => b.messages.some((m) => text(m) === "approve in the back"))
  assert.deepEqual([other.model, other.error, getState().error, store.get("telar.model")], [from, "Start a new session to switch", null, from])
  hook.before = undefined
  await actions.setModel(from)
  await actions.stopSession(other.id)
  actions.reset()
})

test("while a session starts its prompt shows, and messages and Stop reach it once", async () => {
  actions.reset()
  let core = watchCore("start_session")
  const sent = actions.send("say hello")
  assert.deepEqual([getState().running, getState().queued.map((q) => q.text)], [true, ["say hello"]])
  assert.equal(await actions.send("and be brief"), true)
  assert.deepEqual(getState().queued.map((q) => q.text), ["say hello", "and be brief"])
  core.go.start_session()
  assert.equal(await sent, true)
  const s = await until("both read", (s) => !s.running && users(s).length === 2)
  assert.deepEqual([users(s), s.queued], [["say hello", "and be brief"], []])
  assert.equal(core.asked("start_session").length, 1)
  assert.deepEqual(core.asked("send_message").map((a) => [a.id, a.text]), [[s.id, "and be brief"]])

  actions.reset()
  core = watchCore("start_session")
  const stopped = actions.send("say more")
  actions.stop()
  actions.stop()
  core.go.start_session()
  await stopped
  const end = await until("stopped", (s) => !s.running)
  assert.deepEqual(core.asked("stop_session"), [{ id: end.id }])
  assert.deepEqual([users(end), calls(end), end.messages.at(-1).stopped], [["say more"], [], true])
})

test("a start that fails gives everything typed for it back, and says so in another session", async () => {
  drafts.clear()
  actions.reset()
  let core = watchCore("start_session")
  const sent = actions.send("fail start")
  await actions.send("a second thought")
  drafts.set("new", { text: "still typing", images: [] })
  core.go.start_session()
  assert.equal(await sent, false)
  assert.deepEqual([draft(), getState().queued, getState().running], ["fail start\n\na second thought\n\nstill typing", [], false])
  drafts.clear()

  core = watchCore("start_session")
  const notes = []
  onNote((n) => notes.push(n))
  const lost = actions.send("fail start")
  await actions.open("past-short")
  core.go.start_session()
  assert.equal(await lost, false)
  const s = getState()
  assert.deepEqual([s.viewing, s.error, s.running, users(s).length, draft()], ["past-short", null, false, 1, ""])
  assert.match(notes.join(), /No such file/)
  assert.equal(draftOf("new").text, "fail start")

  // One that dies after it had an id.
  drafts.clear()
  actions.reset()
  core = watchCore("start_session")
  const dies = actions.send("die")
  await actions.open("past-short")
  core.go.start_session()
  assert.equal(await dies, false)
  assert.deepEqual([getState().error, getState().viewing, draftOf("new").text], [null, "past-short", "die"])
  assert.ok(!Object.values(getState().bg).some((b) => b.queued.some((q) => q.text === "die")))
  drafts.clear()
})

test("a late answer to one approval doesn't answer the next", async () => {
  hook.before = undefined
  actions.reset()
  await actions.send("approve twice")
  const first = (await until("approval", (s) => s.permission)).permission
  actions.decide("allow", first)
  const next = await until("the next approval", (s) => s.permission && s.permission !== first)
  const core = watchCore()
  actions.decide("always", first)
  assert.equal(getState().permission, next.permission)
  assert.deepEqual(core.asked("reply"), [])
  actions.decide("always", next.permission)
  assert.deepEqual(core.asked("reply").map((a) => a.seq), [next.permission.seq])
  actions.stop()
  await until("stopped", (s) => !s.running)
})

test("an approval shows what an MCP tool is given, also from a script", async () => {
  actions.reset()
  await actions.send("approve them all")
  for (const [tool, arg] of [["bash"], ["bash", /^npm run lint$/], ["mcp__tracker__create_issue", /^title: Trailing comma in list literals\nlabels: \[/], ["mcp__tracker__close_issue", /^id: 213\ncomment: Fixed by 214$/]]) {
    const { permission } = await until(tool, (s) => s.permission)
    assert.equal(permission.tool, tool)
    if (arg) assert.match(permission.arg, arg)
    actions.decide("allow")
  }
  await until("done", (s) => !s.running)
})

test("a new default model is for the empty chat too, but not over a later pick", async () => {
  hook.before = undefined
  actions.reset()
  const { shell } = await vite.ssrLoadModule("/src/lib/shell.ts")
  assert.equal(getState().model, "fake/weaver")
  await shell.set("model", "fake/shuttle")
  await actions.loadDefaults()
  assert.equal(getState().model, "fake/shuttle")
  actions.setModel("fake/weaver")
  await actions.loadDefaults()
  assert.equal(getState().model, "fake/weaver")
  await shell.set("model", "fake/weaver")
  await actions.loadDefaults()
})

test("a new chat is in the chosen project, whatever session was looked at", async () => {
  await actions.openProject("/home/dev/other")
  await actions.open("past-short")
  assert.equal(getState().cwd, "/home/dev/loom")
  const core = watchCore()
  await actions.loadDefaults()
  assert.ok(core.asked("settings_get").some((a) => a.cwd === "/home/dev/other"), "with that project's defaults")
  actions.reset()
  assert.equal(getState().cwd, "/home/dev/other")
  await actions.openProject("/home/dev/loom")
})

test("a session deleted while it loads stays gone", async () => {
  const slow = actions.open("past-slow")
  actions.dropSessions(["past-slow"])
  await slow
  assert.deepEqual([getState().viewing, getState().messages.length, getState().load], [null, 0, null])
})

const asked = (s) => s.messages.filter((m) => m.role === "user").map(text)

test("rewinding shows the conversation up to a message, and sending goes on in a new session", async () => {
  await actions.open("past-long")
  const all = getState().messages.length
  const see = await actions.rewindPreview(2)
  assert.equal(see.state, "known")
  assert.ok(see.files.length > 2 && see.left_out.includes(".env"))
  actions.rewindTo(2)
  assert.deepEqual(asked(getState()).map((x) => x.slice(0, 7)), ["Turn 1:", "Turn 2:"])
  assert.deepEqual([getState().viewing, getState().before, getState().id], ["past-long", 2, null])
  // Opening it again undoes that: nothing was taken from the session.
  await actions.open("past-long")
  assert.deepEqual([getState().messages.length, getState().before], [all, null])

  actions.rewindTo(1)
  assert.equal(await actions.send("fail start"), false)
  assert.deepEqual([getState().viewing, getState().before, asked(getState()).length], ["past-long", 1, 1], "a start that fails stays rewound")
  assert.equal(await actions.send("do it differently"), true)
  const s = await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  assert.deepEqual([asked(s).length, s.viewing, s.before], [2, null, null])
  const log = await actions.inspect()
  assert.equal(log.events.filter((e) => e.type === "user").length, 2, "the core has the same conversation")

  // A live session: undo brings it back as it was; going on ends it, and its log is whole.
  const { id } = getState()
  assert.equal((await actions.rewindPreview(1)).state, "unchanged")
  actions.rewindTo(1)
  await actions.open(id)
  assert.deepEqual([getState().id, asked(getState()).length], [id, 2])
  actions.rewindTo(0)
  assert.equal(getState().messages.length, 0)
  assert.equal(await actions.send("from the top"), true)
  await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  assert.equal(getState().bg[id], undefined)
})

test("what Telar tells the agent isn't the user's, but counts for a rewind; only the end of a run is its reply", async () => {
  actions.reset()
  assert.equal(await actions.send("nudge"), true)
  const s = await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  const roles = (s) => s.messages.map((m) => (m.note ? "note" : m.role))
  const all = ["user", "assistant", "note", "assistant", "note", "assistant"]
  assert.deepEqual(roles(s), all)
  assert.deepEqual(s.messages.map((m) => m.ended === true), [false, false, false, false, false, true])
  assert.equal(await actions.again(), true)
  const twice = await until("done again", (s) => !s.running && s.messages.length === 12)
  assert.deepEqual(asked(twice).filter((x) => x === "nudge").length, 2, "the prompt is sent again, not the note")
  assert.deepEqual(twice.messages.flatMap((m, i) => (m.ended ? [i] : [])), [5, 11])

  // Number 3 is the second prompt, in the core's log as here.
  const { events } = await actions.inspect()
  assert.equal(events.filter((e) => e.type === "user")[3].text, "nudge")
  const { id } = twice
  actions.rewindTo(3)
  assert.deepEqual(roles(getState()), all)
  await actions.open(id)
  actions.dropSessions([id])
  await actions.open(id)
  assert.deepEqual([roles(getState()), getState().messages.flatMap((m, i) => (m.ended ? [i] : []))], [[...all, ...all], [5, 11]], "the same from its log")
})

test("files that changed since the preview, or since the rewind, are not overwritten", async () => {
  await actions.open("past-short")
  const see = await actions.rewindPreview(0)
  const first = await actions.rewindFiles(0, see.seen)
  assert.equal(first.done, undefined)
  assert.equal(first.changed.files.length, see.files.length + 1)
  const { done } = await actions.rewindFiles(0, first.changed.seen)
  touch()
  const undo = await actions.undoRewind("past-short", done.before, done.after)
  assert.ok(undo.changed)
  assert.ok((await actions.undoRewind("past-short", done.before, undo.changed.seen)).done)
  await actions.open("past-cut")
  assert.equal((await actions.rewindPreview(0)).state, "unknown")
})

test("a subagent's edits can be reviewed, and a patch says where it landed", async () => {
  actions.reset()
  await actions.send("a task please")
  const edits = (s) => calls(s).find((c) => c.toolName === "task").args.__sub.calls
  const s = await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  const task = calls(s).find((c) => c.toolName === "task")
  assert.deepEqual(edits(s).map((e) => [e.toolCallId.split("/")[0] === task.toolCallId, e.args.__status]), [[true, "success"], [true, "success"], [true, "error"]])
  const [hunk] = edits(s)[1].args.files[0].hunks
  assert.equal(hunk.id, `${edits(s)[1].toolCallId}#src/lexer.rs`)
  assert.deepEqual([hunk.oldStart, hunk.newStart], [10, 10])
  // The first section added a line, so the second is one line further down than it was.
  assert.deepEqual(hunk.lines.map((l) => l.jump ?? l.type[0] + l.text), ["rone", "auno", "ados", { old: 39, new: 40 }, "ctres", "rfour"])
  const left = await actions.revertEdits([edits(s)[0].toolCallId, hunk.id])
  assert.deepEqual(left.map((f) => f.id), [hunk.id], "the fake refuses all but the first")
  assert.deepEqual(edits(getState()).map((e) => Boolean(e.args.__reverted)), [true, false, false])
})

test("the small model's title reaches the list, and its cost the session", async () => {
  await invoke("settings_set", { key: "small_model", value: "fake/shuttle" })
  actions.reset()
  await actions.send("weave a carpet")
  const { id, cost } = await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  await until("named", (s) => s.sessions.find((r) => r.id === id)?.title === "Named: weave a carpet")
  assert.ok(getState().cost > cost)
  await invoke("settings_set", { key: "small_model", value: null })
})

test("a paste of text stays text, and only images of a sendable kind and size are added", () => {
  const file = (name, type, size = 10) => ({ name, type, size })
  const clip = (text, ...files) => pasted({ files, getData: (k) => (k === "text/plain" ? text : "") })
  assert.equal(clip("", file("a.png", "image/png")).length, 1)
  assert.equal(clip("cells from a spreadsheet", file("a.png", "image/png")).length, 0)
  assert.equal(clip("", file("a.pdf", "application/pdf")).length, 0)
  const png = file("a.png", "image/png")
  assert.deepEqual(pickable([png], 0), { ok: [png], error: null })
  assert.match(pickable([png, file("a.svg", "image/svg+xml")], 0).error, /Only PNG/)
  assert.match(pickable([file("a.png", "image/png", 8e6)], 0).error, /up to 7.5 MB/)
  const full = pickable([png, png], 19)
  assert.equal(full.ok.length, 1)
  assert.match(full.error, /up to 20 images/)
})

test("the images of a tool's result stay with the call, live and in a loaded session", async () => {
  const kept = (s) => s.messages.flatMap((m) => m.parts).filter((p) => p.type === "tool-call").map((p) => p.args.__images)
  actions.reset()
  await actions.send("a picture of the page")
  const live = kept(await until("done", (s) => s.messages.length > 1 && !s.running))
  assert.deepEqual(live.map((i) => i?.length), [1, 2])
  assert.match(await actions.image(live[1][1]), /^data:image/)
  const { id } = getState()
  actions.reset()
  await actions.open(id)
  assert.deepEqual(kept(getState()), live)
})

test("images go with a message, also a queued one, and are sent again with it", async () => {
  drafts.clear()
  const picture = (n) => ({ id: `p${n}`, name: `${n}.png`, url: `data:image/png;base64,iVBORw0KGg${n}=` })
  const shown = (s) => s.messages.filter((m) => m.role === "user").map((m) => m.images?.length ?? 0)
  actions.reset()
  assert.equal(await actions.send("blind", [picture(1)]), false, "the composer gets it back")
  assert.deepEqual(draftOf("new"), { text: "blind", images: [picture(1)] })
  drafts.clear() // the composer sends the draft and empties it
  assert.match(getState().error, /can't see images/)

  assert.equal(await actions.send("what is wrong here?", [picture(1), picture(2)]), true)
  const [first] = getState().messages
  assert.equal(await actions.image(first.images[1]), picture(2).url)
  assert.equal(await actions.send("", [picture(3)]), true)
  assert.deepEqual(getState().queued.map((q) => [q.text, q.images.length]), [["", 1]])
  await until("the queued image is read", (s) => !s.running && s.queued.length === 0 && shown(s).length === 2)
  assert.deepEqual(shown(getState()), [2, 1])

  assert.equal(await actions.again(), true, "an image without words is sent again too")
  await until("sent again", (s) => !s.running && shown(s).length === 3)
  const again = getState().messages.findLast((m) => m.role === "user")
  assert.equal(await actions.image(again.images[0]), picture(3).url)
  const { id } = getState()
  assert.equal(await actions.send("blind", [picture(1)]), false, "refused in a live session as well")
  assert.deepEqual(draftOf(id), { text: "blind", images: [picture(1)] })
  assert.equal(getState().id, id)
})

test("a queued message that a hook blocks leaves the queue", async () => {
  actions.reset()
  await actions.send("hi")
  await actions.send("the password is hunter2")
  await actions.send("and be brief")
  assert.equal(getState().queued.length, 2)
  const s = await until("both are read", (s) => !s.running && s.queued.length === 0)
  assert.deepEqual(s.messages.filter((m) => m.role === "user").map(text), ["hi", "and be brief"])
  assert.ok(calls(s).some((c) => c.args.kind === "notice" && /blocked your message/.test(c.args.text)))
})

test("subagents that run together keep their own steps, state and question", async () => {
  actions.reset()
  assert.equal(await actions.send("parallel ask"), true)
  const subs = (s) => calls(s).filter((c) => c.toolName === "task").map((c) => c.args.__sub)
  const mid = await until("a question", (s) => s.question?.seq != null)
  assert.equal(mid.question.question, "explore (Read the grammar docs): Should generated files count?")
  assert.deepEqual(subs(mid).map((x) => Boolean(x.waiting)), [false, true, false])
  assert.ok(!mid.messages.at(-1).done)
  const failed = await until("the third to fail", (s) => subs(s)[2]?.end)
  assert.equal(calls(failed).at(-1).args.__status, "running", "it has ended, though no call has its result yet")
  assert.match(subs(failed)[2].error, /529/)
  actions.answer("No")
  const s = await until("done", (s) => !s.running && s.messages.at(-1)?.done)
  // All three used the ids s0, s1, … for their calls.
  assert.deepEqual(subs(s).map((x) => x.calls.map((c) => c.toolName).join()), ["grep,read,read,grep", "read,grep", "glob"])
  assert.ok(subs(s).every((x) => x.ms > 0 && x.calls.every((c) => c.args.__status === "success" && c.result)))
  assert.deepEqual(subs(s).map((x) => x.end), ["done", "done", "failed"])
  assert.deepEqual(calls(s).map((c) => c.args.__status), ["success", "success", "error"])

  await actions.send("parallel")
  await until("two at work", (s) => subs(s).slice(3).filter((x) => x?.calls.length).length > 1)
  actions.stop()
  const stopped = await until("stopped", (s) => !s.running)
  assert.deepEqual(calls(stopped).slice(3).map((c) => c.args.__status), ["stopped", "stopped", "stopped"])

  await actions.send("parallel busy")
  await until("a subagent that waits", (s) => subs(s)[6]?.retry)
  actions.stop()
  assert.equal(subs(await until("stopped", (s) => !s.running))[6].retry, undefined)
})

test("a plugin from Claude Code is off until its switch is used", async () => {
  const { shell } = await vite.ssrLoadModule("/src/lib/shell.ts")
  const on = async () => (await actions.harness("/home/dev/loom")).plugins.filter((p) => p.on).map((p) => p.claude)
  assert.deepEqual(await on(), [])
  await shell.add("plugins.enabled", "tidy@weavers")
  assert.deepEqual(await on(), ["tidy@weavers"])
  await shell.drop("plugins.enabled", "tidy@weavers")
  assert.deepEqual(await on(), [])
})

test("a server that needs a sign-in connects with the message after it", async () => {
  const { shell } = await vite.ssrLoadModule("/src/lib/shell.ts")
  const signed = async () => (await actions.harness("/home/dev/loom")).mcp.find((m) => m.name === "wiki").signed_in
  const wiki = () => getState().mcp.filter((m) => m.server === "wiki").map((m) => m.error ?? m.tools)
  actions.reset()
  await actions.send("hello")
  await until("the end", (s) => !s.running && s.messages.at(-1)?.done)
  assert.deepEqual(wiki(), ["needs sign-in"])
  const cancelled = shell.mcpLogin("/home/dev/loom", "wiki")
  await shell.mcpCancel()
  await cancelled
  assert.equal(await signed(), false)
  await shell.mcpLogin("/home/dev/loom", "wiki")
  assert.equal(await signed(), true)
  await actions.send("again")
  await until("connected", () => wiki()[0] === 3)
  assert.equal(wiki().length, 1, "its old status is replaced")
  actions.stop()
  await until("stopped", (s) => !s.running)
  await shell.mcpLogout("/home/dev/loom", "wiki")
  assert.equal(await signed(), false)
})

test("another agent is connected, signed in to, cancelled and taken out", async () => {
  const { shell } = await vite.ssrLoadModule("/src/lib/shell.ts")
  const mine = async () => (await shell.agentsConnected()).map((a) => a.name)
  assert.deepEqual(await mine(), ["opencode"])
  assert.deepEqual(await shell.agentConnect("qwen-code"), { state: "ready" })
  const [web] = (await shell.agentConnect("codex")).methods
  const cancelled = shell.agentSignIn("codex", web.id)
  await shell.agentCancel()
  assert.equal(await cancelled, null)
  assert.equal((await shell.agentSignIn("codex", web.id)).state, "ready")
  await assert.rejects(shell.agentConnect("gemini"), /404/)
  assert.deepEqual(await mine(), ["codex", "opencode", "qwen-code"])
  await shell.agentRemove("codex")
  assert.deepEqual(await mine(), ["opencode", "qwen-code"])
})

test("several sessions are deleted at once, one that can't go stays, and undo brings them back", async () => {
  const { shell } = await vite.ssrLoadModule("/src/lib/shell.ts")
  const listed = async () => (await actions.refreshSessions(), getState().sessions.map((s) => s.id))
  const before = await listed()
  const [a, b, c] = before
  const real = shell.remove
  shell.remove = (id) => (id === b ? Promise.reject("still running") : real(id))
  const { gone, kept } = await actions.removeSessions([a, b, c]).finally(() => (shell.remove = real))
  assert.deepEqual([gone, kept], [[a, c], ["still running"]])
  assert.deepEqual(await listed(), before.filter((id) => id !== a && id !== c))
  await shell.restore(gone)
  assert.deepEqual(await listed(), before)
})

const plans = (s) => calls(s).filter((c) => c.toolName === "submit_plan")
const answers = (s) => plans(s).map((c) => c.args.__plan && [c.args.__plan.decision, c.args.__plan.mode ?? null, c.args.__plan.comment ?? null])
const ended = (s) => !s.running && s.messages.at(-1)?.done

test("a plan is sent back, edited and approved, and the mode control follows", async () => {
  actions.reset()
  actions.setMode("plan")
  await actions.send("design the comma")
  await until("a plan to approve", (s) => s.review)
  assert.deepEqual(getState().review.modes, ["accept-edits", "ask"])
  assert.equal(plans(getState()).at(-1).args.__status, "running")
  actions.reviewPlan({ comment: "Leave the docs alone" })
  assert.equal(getState().review, null, "one answer per plan")
  await until("the revised plan", (s) => s.review)
  assert.equal(getState().mode, "plan")
  actions.reviewPlan({ mode: "accept-edits", edited: "# Mine" })
  const s = await until("carried out", ended)
  assert.deepEqual(answers(s), [["deny", null, "Leave the docs alone"], ["allow", "accept-edits", null]])
  assert.equal(plans(s)[1].args.__plan.plan, "# Mine")
  assert.match(plans(s)[1].args.plan, /Version 2/, "what the agent sent is still known")
  assert.equal(s.mode, "accept-edits")
  assert.equal(calls(s).at(-1).toolName, "edit")

  // Opened again from its log, the plan and its answer are there; the control stays as picked.
  const { id } = s
  actions.dropSessions([id])
  actions.setMode("ask")
  await actions.open(id)
  assert.deepEqual(answers(getState()), answers(s))
  assert.deepEqual([getState().mode, getState().review], ["ask", null])
})

test("a plan waits in the background with its session's mode, and Stop leaves it unapproved", async () => {
  actions.reset()
  actions.setMode("plan")
  await actions.send("design the comma")
  const { id } = await until("a plan to approve", (s) => s.review)
  await actions.pickFolder()
  actions.setMode("ask")
  assert.ok(getState().bg[id].review)
  await actions.open(id)
  assert.deepEqual([getState().mode, Boolean(getState().review)], ["plan", true])
  actions.stop()
  const s = await until("stopped", (s) => !s.running)
  assert.deepEqual([s.review, s.mode, plans(s)[0].args.__status, answers(s)], [null, "plan", "stopped", [undefined]])
  actions.setMode("ask")
})

test("an approval under an open page isn't answered by keys pressed on the page", () => {
  const read = (f) => readFileSync(new URL(`../src/${f}`, import.meta.url), "utf8")
  assert.match(read("components/page.tsx"), /<section data-page /)
  assert.match(read("hooks/use-approval-keys.ts"), /const COVERS = .*\[data-page\]/)
})

test("the timeline of a loaded session has every step in order, and only the times that are known", async () => {
  await actions.open("past-marathon")
  const { messages, cost } = getState(), steps = timeline(messages)
  assert.ok(steps.length > 1900, `${steps.length} steps`)
  const kinds = Object.groupBy(steps, (s) => s.kind)
  assert.deepEqual([kinds.turn.length, kinds.note.length, kinds.asked.length], [60, 5, 15])
  assert.deepEqual(kinds.asked.filter((s) => s.call.args.__asked === "deny").length, 7)
  assert.ok(kinds.error.some((s) => /502/.test(s.text)), "a failed run is still there after the next message")
  assert.ok(kinds.error.some((s) => s.call?.args.__status === "error"))
  // The order is the thread's, which is what finding one's place in it goes by.
  const at = steps.map((s) => messages.findIndex((m) => m.id === s.msg) * 1000 + (s.part ?? (s.kind === "error" ? 999 : 0)))
  assert.deepEqual(at, at.toSorted((a, b) => a - b))

  // The first message came after the session was made, the first change of each message at its checkpoint.
  const first = known(steps, 0), change = steps.findIndex((s) => s.at)
  assert.equal(first.at, undefined)
  assert.ok(first.after && first.used === undefined)
  assert.deepEqual([steps[change].kind, steps.filter((s) => s.at).length], ["edit", 60])
  assert.ok(steps[change].at > first.after)
  assert.deepEqual([known(steps, change + 1).at, known(steps, change + 1).after], [undefined, steps[change].at])
  assert.ok(steps.every((s) => s.ms === undefined), "how long a step took isn't in the log")
  const spent = steps.map((_, i) => known(steps, i).used?.cost ?? 0)
  assert.deepEqual(spent, spent.toSorted((a, b) => a - b))
  assert.ok(spent[1] > 0 && spent.at(-1) <= cost)

  // Going back keeps what was used up to there.
  actions.rewindTo(3)
  const back = getState()
  assert.deepEqual([back.cost, back.tokens], [timeline(back.messages).findLast((x) => x.used).used.cost, timeline(back.messages).findLast((x) => x.used).used.tokens])
  assert.ok(back.cost > 0 && back.cost < cost)

  const [a, b] = [nextTurn(steps, 0, 1), nextTurn(steps, 5, -1)]
  assert.deepEqual([steps[a].text.slice(0, 10), b], ["Message 2:", 0])
  assert.equal(nextTurn(steps, steps.length - 2, 1), steps.length - 1, "there is no later message, so to the end")
})

test("the timeline of a run marks what the user was asked, with times, and keeps the steps it had", async () => {
  actions.reset()
  assert.equal(await actions.send("please approve"), true)
  await until("asked", (s) => s.permission)
  assert.equal(timeline(getState().messages).at(-1).kind, "tool", "nothing is decided yet")
  actions.decide("allow")
  await until("asked again", (s) => s.permission?.arg === "npm run lint")
  actions.decide("deny")
  await until("asked for the issue", (s) => s.permission?.tool === "mcp__tracker__create_issue")
  actions.stop()
  const s = await until("stopped", (s) => !s.running)
  const steps = timeline(s.messages)
  assert.deepEqual(steps.map((x) => [x.kind, x.call?.args.__asked]), [["turn", undefined], ["asked", "allow"], ["asked", "deny"], ["tool", undefined]])
  assert.ok(steps.every((x) => x.at > Date.now() - 60_000) && steps.slice(0, 3).every((x) => x.ms > 0))
  assert.ok(steps[1].used.tokens > 18_000 && steps[2].used.cost > steps[1].used.cost)

  // What isn't touched isn't built again: that is what keeps a long session quick while a run streams.
  assert.equal(await actions.send("go on"), true)
  await until("text", (x) => x.running && x.messages.at(-1).parts.length > 0)
  const later = timeline(getState().messages)
  assert.ok(steps.every((x, i) => x === later[i]))
  await until("done", (x) => !x.running)

  // A mode that allows an edit after a plan was approved isn't the user's answer to it.
  actions.reset()
  assert.equal(await actions.send("design it"), true)
  await until("plan", (x) => x.review)
  actions.reviewPlan({ mode: "accept-edits" })
  const done = await until("done", (x) => !x.running)
  assert.deepEqual(timeline(done.messages).map((x) => x.kind), ["turn", "tool", "asked", "edit"])
  actions.setMode("ask")
})

test("keys pressed on the timeline don't answer an approval", () => {
  const read = (f) => readFileSync(new URL(`../src/${f}`, import.meta.url), "utf8")
  assert.match(read("components/timeline.tsx"), /<section\s+data-timeline\s/)
  assert.match(read("hooks/use-approval-keys.ts"), /closest\?\.\("[^"]*\[data-timeline\]"\)/)
})

test("every command the app calls exists in the core", () => {
  const src = new URL("../src/", import.meta.url)
  const called = readdirSync(src, { recursive: true })
    .filter((f) => /\.tsx?$/.test(f))
    .flatMap((f) => [...readFileSync(new URL(f, src), "utf8").matchAll(/invoke(?:<[^(]*>)?\(\s*"(\w+)"/g)].map((m) => m[1]))
  const lib = readFileSync(new URL("../src-tauri/src/lib.rs", import.meta.url), "utf8")
  const served = new Set(lib.slice(lib.indexOf("generate_handler!")).match(/\w+/g))
  assert.ok(called.length > 30)
  assert.deepEqual([...new Set(called)].filter((c) => !served.has(c)), [])
})
