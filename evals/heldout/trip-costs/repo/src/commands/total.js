import { fromCents, toCents } from "../money.js";

export function total(trip) {
  return fromCents(trip.expenses.reduce((sum, e) => sum + toCents(e.amount), 0));
}
