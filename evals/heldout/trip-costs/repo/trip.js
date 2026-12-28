import { parseArgs } from "node:util";
import { commands } from "./src/commands/index.js";
import { UserError, load, save } from "./src/store.js";

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { file: { type: "string", default: "trip.json" }, for: { type: "string" } },
});

try {
  const [name, ...args] = positionals;
  const command = commands[name];
  if (!command) throw new UserError(`usage: trip.js ${Object.keys(commands).join("|")}`);
  const trip = load(values.file);
  const output = command(trip, args, values);
  if (command.writes) save(values.file, trip);
  if (output) console.log(output);
} catch (e) {
  if (!(e instanceof UserError)) throw e;
  console.error(e.message);
  process.exit(1);
}
