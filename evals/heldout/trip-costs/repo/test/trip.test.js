import assert from "node:assert/strict";
import { test } from "node:test";
import { fromCents, toCents } from "../src/money.js";
import { commands } from "../src/commands/index.js";

test("money", () => {
  assert.equal(toCents("12.5"), 1250);
  assert.equal(fromCents(-5), "-0.05");
});

test("list and total", () => {
  const trip = { people: ["ana", "bo"], expenses: [{ what: "tea", paid_by: "bo", amount: "4", for: ["ana"] }] };
  assert.equal(commands.list(trip), "tea: 4.00 paid by bo for ana");
  assert.equal(commands.total(trip), "4.00");
});
