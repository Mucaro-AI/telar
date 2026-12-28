import { visibleColumns } from "../columns.js";

// For programs, not people: raw values, and no totals row to trip over.
export function toJson(table) {
  const columns = visibleColumns(table);
  const rows = table.rows.map((row) => Object.fromEntries(columns.map((c) => [c.key, row[c.key] ?? null])));
  return JSON.stringify(rows, null, 2) + "\n";
}
