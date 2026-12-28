import { add } from "./add.js";
import { list } from "./list.js";
import { total } from "./total.js";

/** Each command gets the trip, its arguments and the options, and returns what to print. */
export const commands = { list, total, add };
