import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const dir = mkdtempSync(join(tmpdir(), "trip-"));
after(() => rmSync(dir, { recursive: true }));

function trip(data, ...args) {
  const file = join(dir, "t.json");
  if (data) writeFileSync(file, JSON.stringify(data));
  const r = spawnSync("node", ["trip.js", ...args, "--file", file], { cwd: root, encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trimEnd().split("\n");
}
const expense = (paid_by, amount, f) => ({ what: "x", paid_by, amount, ...(f ? { for: f } : {}) });
const people = ["dee", "chen", "ana", "bo"];

test("equal shares; leftover cents by alphabet, whoever paid", () => {
  assert.deepEqual(trip({ people, expenses: [expense("chen", "10.00", ["chen", "bo", "ana"])] }, "balances"), ["ana -3.34", "bo -3.33", "chen 6.67"]);
  assert.deepEqual(trip({ people, expenses: [expense("dee", "0.05", ["bo", "chen", "ana"])] }, "balances"), ["ana -0.02", "bo -0.02", "chen -0.01", "dee 0.05"]);
  assert.deepEqual(trip({ people, expenses: [expense("bo", "10.03")] }, "balances"), ["ana -2.51", "bo 7.52", "chen -2.51", "dee -2.50"]);
});

test("weights", () => {
  assert.deepEqual(trip({ people, expenses: [expense("dee", "10.00", { bo: 1, ana: 2 })] }, "balances"), ["ana -6.67", "bo -3.33", "dee 10.00"]);
  assert.deepEqual(trip({ people, expenses: [expense("dee", "10.00", { dee: 3, chen: 3, bo: 1, ana: 0 })] }, "balances"), ["bo -1.43", "chen -4.29", "dee 5.72"]);
  assert.deepEqual(trip({ people, expenses: [expense("ana", "0.01", { ana: 0, chen: 5, bo: 1 })] }, "balances"), ["ana 0.01", "bo -0.01"]);
});

test("list shows weights", () => {
  const expenses = [expense("ana", "10", { ana: 2, bo: 1 }), expense("bo", "3.5", ["bo", "ana"]), expense("bo", "1"), expense("dee", "2", { bo: 0, chen: 3 })];
  assert.deepEqual(trip({ people, expenses }, "list"), [
    "x: 10.00 paid by ana for ana x2, bo",
    "x: 3.50 paid by bo for bo, ana",
    "x: 1.00 paid by bo for everybody",
    "x: 2.00 paid by dee for chen x3",
  ]);
});

test("nothing owed", () => {
  for (const command of ["balances", "settle"]) {
    assert.deepEqual(trip({ people, expenses: [] }, command), ["all settled"]);
    assert.deepEqual(trip({ people, expenses: [expense("ana", "5", ["bo"]), expense("bo", "5.00", { ana: 1 })] }, command), ["all settled"]);
  }
});

test("settle: the largest debt to the largest claim, then by name", () => {
  const owed = (from, to, amount) => expense(to, amount, [from]);
  assert.deepEqual(trip({ people, expenses: [owed("dee", "ana", "5"), owed("chen", "bo", "5")] }, "settle"), ["chen pays ana 5.00", "dee pays bo 5.00"]);
  assert.deepEqual(trip({ people, expenses: [owed("ana", "dee", "30"), owed("bo", "dee", "12"), owed("bo", "chen", "8.50")] }, "settle"), [
    "ana pays dee 30.00",
    "bo pays dee 12.00",
    "bo pays chen 8.50",
  ]);
  // After the first payment the order changes: bo then owes less than chen.
  assert.deepEqual(trip({ people, expenses: [owed("bo", "ana", "10"), owed("chen", "ana", "1"), owed("chen", "dee", "8")] }, "settle"), [
    "bo pays ana 10.00",
    "chen pays dee 8.00",
    "chen pays ana 1.00",
  ]);
  assert.deepEqual(trip({ people, expenses: [owed("ana", "dee", "10"), owed("bo", "chen", "7"), owed("ana", "chen", "1")] }, "settle"), [
    "ana pays dee 10.00",
    "bo pays chen 7.00",
    "ana pays chen 1.00",
  ]);
  assert.deepEqual(trip({ people, expenses: [owed("ana", "chen", "9"), owed("bo", "chen", "4"), owed("bo", "dee", "4")] }, "settle"), [
    "ana pays chen 9.00",
    "bo pays chen 4.00",
    "bo pays dee 4.00",
  ]);
});

test("the example file, and the commands that were there", () => {
  const data = JSON.parse(readFileSync(new URL("./trip_example.json", import.meta.url), "utf8"));
  assert.deepEqual(trip(data, "total"), ["233.50"]);
  assert.deepEqual(trip(data, "balances"), ["ana 123.84", "bo -40.29", "chen -27.94", "dee -55.61"]);
  assert.deepEqual(trip(data, "settle"), ["dee pays ana 55.61", "bo pays ana 40.29", "chen pays ana 27.94"]);
  trip(data, "add", "dee", "2.5", "tea", "--for", "ana,bo");
  assert.equal(trip(null, "list").at(-1), "tea: 2.50 paid by dee for ana, bo");
});
