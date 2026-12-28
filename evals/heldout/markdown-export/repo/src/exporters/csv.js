import { cellText } from "../cells.js";
import { totals, visibleColumns } from "../columns.js";

export function toCsv(table) {
  const columns = visibleColumns(table);
  const lines = [columns.map((c) => quote(c.title))];
  for (const row of table.rows) lines.push(columns.map((c) => quote(cellText(row[c.key], c))));
  const sum = totals(table);
  if (sum) lines.push(columns.map((c, i) => quote(c.key in sum ? cellText(sum[c.key], c) : i === 0 ? "Total" : "")));
  return lines.map((cells) => cells.join(",") + "\n").join("");
}

function quote(text) {
  return /[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
}
