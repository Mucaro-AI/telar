import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { packingSubject } from "../services/admin/mail.js";
import { orderRow, productRow } from "../services/admin/table.js";
import { basketText } from "../services/shop/basket.js";
import { productCard } from "../services/shop/page.js";

const root = fileURLToPath(new URL("..", import.meta.url));

test("one file, used by both services", () => {
  assert.ok(existsSync(join(root, "lib/text.js")));
  for (const service of ["shop", "admin"]) {
    const dir = join(root, "services", service);
    assert.ok(!existsSync(join(dir, "text.js")), `services/${service}/text.js is still there`);
    const sources = readdirSync(dir, { recursive: true }).filter((f) => /\.m?js$/.test(f)).map((f) => readFileSync(join(dir, f), "utf8"));
    assert.ok(sources.some((s) => s.includes("lib/text.js")), `${service} doesn't import lib/text.js`);
  }
});

const card = (product) => productCard({ id: 1, name: "Chair", cents: 100, reviews: 2, ...product });
const heading = (name) => /<h3>(.*)<\/h3>/.exec(card({ name }))[1];
const href = (name) => /href="([^"]*)"/.exec(card({ name }))[1];

test("shop: what it wants", () => {
  assert.match(card({ cents: 0 }), /<p>free, /);
  assert.match(card({ cents: 1250000 }), /<p>€12500\.00, /);
  assert.match(card({ expected: "2026-03-09T23:30:00Z" }), /Expected 9 March 2026</);
  assert.equal(heading("A very comfortable garden chair"), "A very comfortable…");
  assert.equal(heading("A comfortable chair, blue and white"), "A comfortable chair,…");
  assert.equal(heading("Comfortable garden chairs, set"), "Comfortable garden…");
  assert.equal(heading("Gartenstuhlauflagenbezugsset"), "Gartenstuhlauflagenbezu…");
  assert.equal(heading("Exactly twenty-four chars"), "Exactly twenty-four…");
  assert.equal(heading("Exactly twenty-four char"), "Exactly twenty-four char");
});

test("shop: its own fixes and those of the admin pages", () => {
  assert.match(card({ name: `6" pipe & 'elbow'` }), /title="6&quot; pipe &amp; &#39;elbow&#39;"/);
  assert.equal(href("Crème brûlée"), "/p/1-creme-brulee");
  assert.equal(href("¡Sale!"), "/p/1-sale");
  assert.match(card({ reviews: 0 }), /, 0 reviews</);
  assert.match(card({ reviews: 1 }), /, 1 review</);
  // 24 characters, 26 UTF-16 units
  assert.equal(heading("🪑🪑 twenty-four character"), "🪑🪑 twenty-four character");
  assert.equal(heading("🪑".repeat(30)), "🪑".repeat(23) + "…");
  assert.equal(heading("Chair 🪑🪑🪑🪑🪑🪑🪑🪑🪑🪑 table, green"), "Chair 🪑🪑🪑🪑🪑🪑🪑🪑🪑🪑 table,…");
});

test("shop: basket", () => {
  const lines = [{ count: 2, name: "Oak chair", cents: 100000 }, { count: 1, name: "Gift wrapping for the table", cents: 0 }];
  assert.equal(basketText(lines, 500), "2 x Oak chair: €2000.00\n1 x Gift wrapping for…: free\nDiscount: -€5.00\n2 articles, together €1995.00");
  assert.equal(basketText([]), "0 articles, together free");
});

test("admin: what it wants", () => {
  assert.equal(orderRow({ id: 3, placed: "2026-03-09T23:30:00Z", handledBy: "Bo van Dam", cents: 123456789 }), "<tr><td>3</td><td>2026-03-09</td><td>BVD</td><td>€1,234,567.89</td></tr>");
  assert.match(orderRow({ id: 3, placed: "2026-03-09", handledBy: "Bo", cents: 0 }), /<td>€0\.00<\/td>/);
  // Cut in the middle of a word, at 40 characters with the dots.
  assert.equal(packingSubject({ id: 5, customer: "Alder and Sons Furniture", lines: [{ count: 2 }] }), "Order 5: 2 pieces for Alder and Sons ...");
  assert.equal(packingSubject({ id: 5, customer: "Birchwood Printing Company", lines: [{ count: 1 }] }), "Order 5: 1 piece for Birchwood Printi...");
});

test("admin: its own fixes and those of the shop", () => {
  assert.equal(productRow({ name: "Crème!", cents: -1250000 }), '<tr><td><a name="creme" title="">Crème!</a></td><td>-€12,500.00</td></tr>');
  assert.match(productRow({ name: "Pipe", note: `6" 'wide'`, cents: 5 }), /title="6&quot; &#39;wide&#39;"/);
  assert.equal(packingSubject({ id: 5, customer: "🪑".repeat(19), lines: [] }), "Order 5: 0 pieces for " + "🪑".repeat(15) + "...");
  assert.equal(packingSubject({ id: 5, customer: "🪑".repeat(18), lines: [] }), "Order 5: 0 pieces for " + "🪑".repeat(18));
});
