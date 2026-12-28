import assert from "node:assert/strict";
import { test } from "node:test";
import { orderRow, productRow } from "../services/admin/table.js";
import { productCard } from "../services/shop/page.js";

test("shop card", () => {
  assert.equal(
    productCard({ id: 7, name: "Oak chair", cents: 8900, reviews: 2, expected: "2026-03-09T23:30:00Z" }),
    '<a class="card" href="/p/7-oak-chair" title="Oak chair">\n  <h3>Oak chair</h3>\n  <p>€89.00, 2 reviews</p>\n  <p>Expected 9 March 2026</p>\n</a>',
  );
});

test("admin rows", () => {
  assert.equal(productRow({ name: "Oak chair", note: "new", cents: 1250000 }), '<tr><td><a name="oak-chair" title="new">Oak chair</a></td><td>€12,500.00</td></tr>');
  assert.equal(orderRow({ id: 12, placed: "2026-03-09T23:30:00Z", handledBy: "ana ruiz", cents: 0 }), "<tr><td>12</td><td>2026-03-09</td><td>AR</td><td>€0.00</td></tr>");
});
