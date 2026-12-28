import { cellText } from "../cells.js";
import { isNumeric, totals, visibleColumns } from "../columns.js";

export function toHtml(table) {
  const columns = visibleColumns(table);
  const cell = (tag, c, text) => `<${tag}${isNumeric(c) ? ' class="num"' : ""}>${escape(text)}</${tag}>`;
  const out = ["<table>"];
  if (table.caption) out.push(`  <caption>${escape(table.caption)}</caption>`);
  out.push(`  <tr>${columns.map((c) => cell("th", c, c.title)).join("")}</tr>`);
  for (const row of table.rows) {
    out.push(`  <tr>${columns.map((c) => cell("td", c, cellText(row[c.key], c))).join("")}</tr>`);
  }
  const sum = totals(table);
  if (sum) {
    const cells = columns.map((c, i) => cell("td", c, c.key in sum ? cellText(sum[c.key], c) : i === 0 ? "Total" : ""));
    out.push(`  <tr class="total">${cells.join("")}</tr>`);
  }
  out.push("</table>");
  return out.join("\n") + "\n";
}

function escape(text) {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replace(/\r?\n/g, "<br>");
}
