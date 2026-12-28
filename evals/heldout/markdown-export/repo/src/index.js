import { exporters } from "./exporters/index.js";
import { contentTypes } from "./http.js";

export function formats() {
  return Object.keys(exporters).sort();
}

/** The table as text in the given format. */
export function exportTable(table, format) {
  const exporter = exporters[format];
  if (!exporter) throw new Error(`unknown format "${format}" (known: ${formats().join(", ")})`);
  return exporter(table);
}

/** What a web server needs to send the table as a download. */
export function download(table, format) {
  const body = exportTable(table, format);
  const { type, extension } = contentTypes[format];
  return {
    headers: {
      "content-type": type,
      "content-disposition": `attachment; filename="${table.name ?? "table"}${extension}"`,
    },
    body,
  };
}
