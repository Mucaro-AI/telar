import { fromCents, toCents } from "../money.js";
import { UserError } from "../store.js";

export function add(trip, [paidBy, amount, what], options) {
  if (!what) throw new UserError('usage: trip.js add <who paid> <amount> "<what for>" [--for name,name]');
  const names = options.for?.split(",").map((n) => n.trim());
  for (const name of [paidBy, ...(names ?? [])]) {
    if (!trip.people.includes(name)) throw new UserError(`not on this trip: ${name}`);
  }
  const expense = { what, paid_by: paidBy, amount: fromCents(toCents(amount)) };
  if (names) expense.for = names;
  trip.expenses.push(expense);
}
add.writes = true;
