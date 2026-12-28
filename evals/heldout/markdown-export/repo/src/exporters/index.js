import { toCsv } from "./csv.js";
import { toHtml } from "./html.js";
import { toJson } from "./json.js";

export const exporters = {
  csv: toCsv,
  html: toHtml,
  json: toJson,
};
