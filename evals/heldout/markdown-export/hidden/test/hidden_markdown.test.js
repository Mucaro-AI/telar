import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { download, exportTable, formats } from "../src/index.js";

const root = fileURLToPath(new URL("..", import.meta.url));
const cli = (...args) => execFileSync("node", ["src/cli.js", ...args], { cwd: root, encoding: "utf8" });

const table = {
  name: "stock",
  caption: "Stock today",
  columns: [
    { key: "secret", title: "Supplier", type: "text", private: true },
    { key: "name", title: "Name|SKU", type: "text" },
    { key: "count", title: "Count", type: "number", total: true },
    { key: "price", title: "Price", type: "money" },
    { key: "worth", title: "Worth", type: "money", total: true },
    { key: "cost", title: "Cost", type: "money", total: true, private: true },
    { key: "since", title: "Since", type: "date" },
    { key: "ok", title: "OK", type: "yesno" },
  ],
  rows: [
    { secret: "S1", name: "nut | bolt", count: 4, price: 5, worth: 20, cost: 7, since: "2026-01-02T03:04:05Z", ok: true },
    { name: "two\nlines", count: 0, price: -1250, since: null, ok: false },
    { name: null, worth: 100000 },
  ],
};

/** The rows of the table as arrays of trimmed cells: padding inside cells is a matter of taste. */
function rows(lines) {
  return lines.map((l) => {
    assert.match(l, /^\|.*\|$/, `not a table row: ${l}`);
    return l.slice(1, -1).split(/(?<!\\)\|/).map((c) => c.trim());
  });
}

function checkSeparator(cells, numeric) {
  assert.equal(cells.length, numeric.length);
  cells.forEach((c, i) => assert.match(c, numeric[i] ? /^-{2,}:$/ : /^-{3,}$/));
}

test("caption, header, rows and totals", () => {
  const text = exportTable(table, "markdown");
  assert.ok(text.endsWith("|\n"), "ends with one line break, like the other formats");
  const lines = text.slice(0, -1).split("\n");
  assert.deepEqual(lines.slice(0, 2), ["**Stock today**", ""]);
  const [head, sep, ...body] = rows(lines.slice(2));
  assert.deepEqual(head, ["Name\\|SKU", "Count", "Price", "Worth", "Since", "OK"]);
  checkSeparator(sep, [false, true, true, true, false, false]);
  assert.deepEqual(body, [
    ["nut \\| bolt", "4", "0.05", "0.20", "2026-01-02", "yes"],
    ["two<br>lines", "0", "-12.50", "", "", "no"],
    ["", "", "", "1000.00", "", ""],
    ["Total", "4", "", "1000.20", "", ""],
  ]);
});

test("no caption and nothing to add up", () => {
  const t = { columns: table.columns.map(({ total, ...c }) => c), rows: table.rows.slice(0, 1) };
  const lines = exportTable(t, "markdown").trimEnd().split("\n");
  assert.equal(lines.length, 3);
  assert.equal(rows(lines)[0][0], "Name\\|SKU");
});

test("it is a format like the others", () => {
  assert.ok(formats().includes("markdown"));
  assert.match(cli("--formats"), /^markdown$/m);
  assert.deepEqual(download(table, "markdown"), {
    headers: { "content-type": "text/markdown; charset=utf-8", "content-disposition": 'attachment; filename="stock.md"' },
    body: exportTable(table, "markdown"),
  });
});

test("command line: by name and by extension", () => {
  const dir = mkdtempSync(join(tmpdir(), "md-"));
  try {
    const input = join(dir, "t.json");
    writeFileSync(input, JSON.stringify(table));
    assert.equal(cli(input, "--format", "markdown"), exportTable(table, "markdown"));
    cli(input, "--output", join(dir, "out.md"));
    assert.equal(readFileSync(join(dir, "out.md"), "utf8"), exportTable(table, "markdown"));
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("the other formats are unchanged", () => {
  const orders = JSON.parse(readFileSync(join(root, "examples/orders.json"), "utf8"));
  assert.equal(
    exportTable(orders, "csv"),
    'Customer,Ordered,Items,Amount,Paid\nAna,2026-03-02,3,12.50,yes\n"Bo, Inc.",2026-03-05,12,480.05,no\nChen,2026-03-09,1,-4.00,\nTotal,,16,488.55,\n',
  );
  assert.equal(download(orders, "html").headers["content-type"], "text/html; charset=utf-8");
  assert.match(exportTable(orders, "html"), /<caption>Orders, March<\/caption>/);
});
