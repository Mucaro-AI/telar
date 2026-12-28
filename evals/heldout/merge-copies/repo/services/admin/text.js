// Text helpers of the admin pages.
//
// 2025-05  copied to services/shop/text.js
// 2025-07  fix: slug left a dash at the start or end ("Sale!" became "sale-")
// 2025-09  fix: escapeHtml crashed on a missing value (null or undefined); it is empty text now
// 2025-10  wanted: big amounts are grouped by thousands, like "€12,500.00"
// 2025-12  fix: shorten counted an emoji as two characters, and could cut one in half
// 2026-02  wanted: shorten ends with "..." because the warehouse printer has no "…"
// 2026-03  fix: plural said "0 item"

export function escapeHtml(text) {
  return String(text ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

export function price(cents) {
  const [whole, rest] = (cents / 100).toFixed(2).split(".");
  return "€" + whole.replace(/\B(?=(\d{3})+$)/g, ",") + "." + rest;
}

export function slug(text) {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

/** At most `width` characters, the last three being "..." if something was cut off. */
export function shorten(text, width) {
  const characters = [...text];
  if (characters.length <= width) return text;
  return characters.slice(0, width - 3).join("") + "...";
}

export function day(iso) {
  return new Date(iso).toISOString().slice(0, 10);
}

export function plural(n, one, many = one + "s") {
  return `${n} ${n === 1 ? one : many}`;
}

export function initials(name) {
  return name
    .split(/\s+/)
    .map((part) => part[0].toUpperCase())
    .join("");
}
