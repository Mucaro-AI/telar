/** The columns an export may show. Private ones never leave the house. */
export function visibleColumns(table) {
  return table.columns.filter((c) => !c.private);
}

export function isNumeric(column) {
  return column.type === "number" || column.type === "money";
}

/**
 * The totals row as an object by column key, or null when no visible column is added up.
 * Missing values count as 0.
 */
export function totals(table) {
  const added = visibleColumns(table).filter((c) => c.total);
  if (added.length === 0) return null;
  const row = {};
  for (const c of added) row[c.key] = table.rows.reduce((sum, r) => sum + (r[c.key] ?? 0), 0);
  return row;
}
