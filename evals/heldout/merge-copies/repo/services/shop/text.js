// Text helpers of the shop.
//
// 2025-05  copied from services/admin/text.js
// 2025-06  fix: escapeHtml left quotes alone, which broke title="..." attributes
// 2025-08  wanted: a price of 0 reads "free"
// 2025-09  fix: slug dropped letters with accents ("crème" became "cr-me")
// 2025-11  wanted: dates are written out, like "9 March 2026"
// 2026-01  fix: a negative price had its minus sign after the euro sign
// 2026-02  wanted: shorten doesn't cut words in half

const MONTHS = "January February March April May June July August September October November December".split(" ");

export function escapeHtml(text) {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

export function price(cents) {
  if (cents === 0) return "free";
  return (cents < 0 ? "-€" : "€") + (Math.abs(cents) / 100).toFixed(2);
}

export function slug(text) {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-");
}

/** At most `width` characters, the last one being "…" if something was cut off. */
export function shorten(text, width) {
  if (text.length <= width) return text;
  const cut = text.slice(0, width - 1);
  const space = text[width - 1] === " " ? width - 1 : cut.lastIndexOf(" ");
  return (space > 0 ? cut.slice(0, space) : cut).trimEnd() + "…";
}

export function day(iso) {
  const date = new Date(iso);
  return `${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]} ${date.getUTCFullYear()}`;
}

export function plural(n, one, many = one + "s") {
  return `${n} ${n > 1 ? many : one}`;
}
