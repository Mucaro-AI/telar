import { plural, shorten } from "./text.js";

/** The subject of the mail that tells the warehouse what to pack. */
export function packingSubject(order) {
  const count = order.lines.reduce((sum, l) => sum + l.count, 0);
  return shorten(`Order ${order.id}: ${plural(count, "piece")} for ${order.customer}`, 40);
}
