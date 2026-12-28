import { fromCents, toCents } from "../money.js";

export function list(trip) {
  return trip.expenses
    .map((e) => `${e.what}: ${fromCents(toCents(e.amount))} paid by ${e.paid_by} for ${e.for ? e.for.join(", ") : "everybody"}`)
    .join("\n");
}
