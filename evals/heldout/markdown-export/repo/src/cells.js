/** The text people see for a value; every format that is read by people uses this. */
export function cellText(value, column) {
  if (value === null || value === undefined) return "";
  switch (column.type) {
    case "money": // whole cents
      return `${value < 0 ? "-" : ""}${Math.floor(Math.abs(value) / 100)}.${String(Math.abs(value) % 100).padStart(2, "0")}`;
    case "date": // 2026-03-09T10:00:00Z or 2026-03-09
      return String(value).slice(0, 10);
    case "yesno":
      return value ? "yes" : "no";
    default:
      return String(value);
  }
}
