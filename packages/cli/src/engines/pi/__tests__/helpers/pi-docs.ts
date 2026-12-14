import { readFileSync } from "node:fs";
import { join } from "node:path";

/** `docs/pi.md` at the repo root: the surviving source of the Pi capability tables. */
const PI_DOCS_PATH = join(import.meta.dirname, "../../../../../../../docs/pi.md");

/** One row of a `docs/pi.md` table whose first cell is a backticked id and whose second is a state. */
export interface PiDocsRow {
  /** The backticked id of the first cell, e.g. `handoff-shape` or `child-mcp-off`. */
  id: string;
  /** The second cell: the control state (`enforced`) or the admission decision (`admitted`). */
  decision: string;
  /** Everything after the second cell. */
  text: string;
}

/** Cell separator: a pipe that is not escaped. */
const CELL_SPLIT = /(?<!\\)\|/;

/** The `| --- | --- |` line under a table header. */
const SEPARATOR = /^\|(?:\s*:?-{3,}:?\s*\|)+$/;

/** The text of `docs/pi.md`, or of one `## ` section of it. */
function piDocsText(section?: string): string {
  const text = readFileSync(PI_DOCS_PATH, "utf-8");
  if (section === undefined) return text;
  const start = text.indexOf(`\n## ${section}\n`);
  if (start < 0) throw new Error(`docs/pi.md has no "${section}" section`);
  const rest = text.slice(start + 1);
  const end = rest.indexOf("\n## ", 1);
  return end < 0 ? rest : rest.slice(0, end);
}

/**
 * Every table row of `docs/pi.md` (or of one section) whose first cell is a backticked id, in
 * document order. Fails loudly on format drift: a row whose column count differs from its table's
 * header, or a section that yields no row.
 */
function rows(section?: string): PiDocsRow[] {
  const found: PiDocsRow[] = [];
  let columns = 0;
  for (const line of piDocsText(section).split("\n")) {
    if (!line.startsWith("|")) continue;
    if (SEPARATOR.test(line)) {
      columns = line.split(CELL_SPLIT).length - 2;
      continue;
    }
    const cells = line.replace(/^\|\s*|\s*\|$/g, "").split(CELL_SPLIT);
    const id = /^`([^`]+)`$/.exec(cells[0]!.trim())?.[1];
    if (id === undefined) continue;
    if (cells.length !== columns) {
      throw new Error(`docs/pi.md row "${id}" has ${cells.length} cells, its table has ${columns}`);
    }
    found.push({ id, decision: cells[1]!.trim(), text: cells.slice(2).join("|").trim() });
  }
  if (section !== undefined && found.length === 0) {
    throw new Error(`docs/pi.md section "${section}" has no table rows`);
  }
  return found;
}

/**
 * The control row `docs/pi.md` declares for `id` (the `handoff-shape` family), the table the
 * retired `ENGINE_CAPABILITIES.pi.controls` was documented from.
 *
 * @param id The control id, e.g. `handoff-shape`.
 * @returns The row.
 * @throws Error when the docs declare no such control, or a table row drifts from its header.
 */
export function piDocsControl(id: string): PiDocsRow {
  const row = rows().find((candidate) => candidate.id === id);
  if (row === undefined) throw new Error(`docs/pi.md declares no control "${id}"`);
  return row;
}

/**
 * The rows of the `Runtime admissions` table of `docs/pi.md`, in document order: the child runtime
 * capabilities Pi admits (`admitted`) or defers (`deferred`).
 *
 * @returns The admission rows.
 * @throws Error when the section is missing or empty, or a row drifts from its header.
 */
export function piDocsRuntimeAdmissions(): PiDocsRow[] {
  return rows("Runtime admissions");
}
