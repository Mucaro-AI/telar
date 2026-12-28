import { plural, price, shorten } from "./text.js";

/** The basket as plain text, for the confirmation mail. */
export function basketText(lines, discount = 0) {
  const total = lines.reduce((sum, l) => sum + l.count * l.cents, 0) - discount;
  const out = lines.map((l) => `${l.count} x ${shorten(l.name, 20)}: ${price(l.count * l.cents)}`);
  if (discount) out.push(`Discount: ${price(-discount)}`);
  out.push(`${plural(lines.length, "article")}, together ${price(total)}`);
  return out.join("\n");
}
