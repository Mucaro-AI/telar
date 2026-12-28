#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";
import { extname } from "node:path";
import { parseArgs } from "node:util";
import { exportTable, formats } from "./index.js";

const byExtension = { ".csv": "csv", ".htm": "html", ".html": "html", ".json": "json" };

function fail(message) {
  console.error(`tabula: ${message}`);
  process.exit(1);
}

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    format: { type: "string", short: "f" },
    output: { type: "string", short: "o" },
    formats: { type: "boolean" },
  },
});

if (values.formats) {
  console.log(formats().join("\n"));
  process.exit(0);
}
if (positionals.length !== 1) fail("give one table file");

let format = values.format;
if (!format && values.output) {
  format = byExtension[extname(values.output).toLowerCase()];
  if (!format) fail(`can't tell the format from "${values.output}", use --format`);
}

try {
  const table = JSON.parse(readFileSync(positionals[0], "utf8"));
  const text = exportTable(table, format ?? "csv");
  if (values.output) writeFileSync(values.output, text);
  else process.stdout.write(text);
} catch (e) {
  fail(e.message);
}
