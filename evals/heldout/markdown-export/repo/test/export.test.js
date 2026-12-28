import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { download, exportTable } from "../src/index.js";

const orders = JSON.parse(readFileSync(new URL("../examples/orders.json", import.meta.url), "utf8"));

test("csv has a totals row and no private columns", () => {
  assert.equal(
    exportTable(orders, "csv"),
    'Customer,Ordered,Items,Amount,Paid\nAna,2026-03-02,3,12.50,yes\n"Bo, Inc.",2026-03-05,12,480.05,no\nChen,2026-03-09,1,-4.00,\nTotal,,16,488.55,\n',
  );
});

test("json keeps raw values", () => {
  assert.equal(JSON.parse(exportTable(orders, "json"))[2].paid, null);
});

test("downloads are named after the table", () => {
  assert.equal(download(orders, "html").headers["content-disposition"], 'attachment; filename="orders.html"');
});
