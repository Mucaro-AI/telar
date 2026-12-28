import { existsSync, readFileSync, writeFileSync } from "node:fs";

/** A mistake of the user: the message is shown without a stack trace. */
export class UserError extends Error {}

export function load(file) {
  if (!existsSync(file)) throw new UserError(`no such file: ${file}`);
  const trip = JSON.parse(readFileSync(file, "utf8"));
  return { people: trip.people ?? [], expenses: trip.expenses ?? [] };
}

export function save(file, trip) {
  writeFileSync(file, JSON.stringify(trip, null, 2) + "\n");
}
