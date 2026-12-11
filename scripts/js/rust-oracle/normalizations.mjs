#!/usr/bin/env node
import { isMain } from "../is-main.mjs";
import { exitOnHelp } from "../script-help.mjs";

/**
 * Declared normalizations of the differential oracle: text the frozen TS (the pin of
 * `packaging/legacy.json`) writes and Rust deliberately does not. Unlike `divergences.json`
 * (one fingerprint per case) a normalization is applied on BOTH sides before the bytes are
 * compared, so it keeps the rest of the file under byte comparison instead of pinning only the
 * first differing byte. That is why it is narrow, exact and expiring:
 *
 * - it names the ONE value it hides (never a key, never "whatever is under `audit`");
 * - it only touches the file name it declares, at any depth of the tree (workspace levels);
 * - it expires with the pin: `pin` is the commit of `packaging/legacy.json` it was declared
 *   against, and `validateNormalizations` (run by `divergences.mjs --check`) fails as soon as the
 *   pin moves, because by then the TS has stopped writing the text and the entry must be deleted
 *   together with its tests.
 *
 * Retired `audit` (this entry): the pinned TS injects `"audit": { "mode": "opt-in" }` into every
 * `navori.config.json` it writes; Rust never injects the retired key and keeps an existing one as
 * written. `hooks.auditMode: false`, injected the same way, is NOT normalized: it shows up as a
 * measured difference.
 */

/**
 * @typedef {{ id: string, file: string, pin: string, reason: string }} Normalization
 */

/** @type {Normalization[]} */
export const NORMALIZATIONS = [
  {
    id: "retired-audit-default",
    file: "navori.config.json",
    pin: "7ccddb02398fe91ca9321b2f3305aff00fb49274",
    reason:
      "The pinned TS writes the default `audit: { mode: \"opt-in\" }` into navori.config.json; audit is retired and Rust never injects it. Only the exact default, as the TS prints it (2-space indentation, top-level member), is hidden; any other value, extra key or formatting stays a difference. Expires at the re-pin.",
  },
];

const SHA = /^[0-9a-f]{40}$/;

/**
 * Errors of the declared normalizations. An entry whose `pin` is not the current pin is expired.
 *
 * @param {Normalization[]} entries
 * @param {{ pin: string }} ctx
 * @returns {string[]}
 */
export function validateNormalizations(entries, ctx) {
  const errors = [];
  const ids = new Set();
  for (const e of entries) {
    const at = `normalization ${JSON.stringify(e.id)}`;
    if (typeof e.id !== "string" || !/^[a-z0-9][a-z0-9-]*$/.test(e.id)) {
      errors.push(`${at}: id must be a lowercase slug`);
      continue;
    }
    if (ids.has(e.id)) errors.push(`${at}: duplicated id`);
    ids.add(e.id);
    if (typeof e.file !== "string" || e.file === "" || e.file.includes("/"))
      errors.push(`${at}: file must be a bare file name`);
    if (typeof e.reason !== "string" || e.reason.trim() === "") errors.push(`${at}: reason is empty`);
    if (!SHA.test(e.pin ?? "")) errors.push(`${at}: pin must be a 40-hex commit`);
    else if (e.pin !== ctx.pin)
      errors.push(
        `${at}: expired: it was declared against pin ${e.pin} and the pin is now ${ctx.pin}; the TS no longer writes the text it hides, so delete the entry, its code and its tests`,
      );
  }
  return errors;
}

/**
 * The members of the top-level object of `text`, with the byte span of each key and value, or
 * `null` when `text` is not a JSON object this scanner fully understands (anything unusual, a
 * trailing comma included, is reported through the spans, never by throwing).
 *
 * @param {string} text
 * @returns {{ start: number, end: number, key: string, valueStart: number }[] | null}
 */
function topLevelMembers(text) {
  let i = text.charCodeAt(0) === 0xfeff ? 1 : 0;
  const space = () => {
    while (i < text.length && " \t\n\r".includes(text[i])) i += 1;
  };
  /** @returns {number} end of the string starting at `i`, or -1 */
  const stringEnd = () => {
    if (text[i] !== '"') return -1;
    for (let j = i + 1; j < text.length; j += 1) {
      if (text[j] === "\\") j += 1;
      else if (text[j] === '"') return j + 1;
    }
    return -1;
  };
  /** Skips one JSON value starting at `i`; false when it cannot. */
  const skipValue = () => {
    const c = text[i];
    if (c === '"') {
      const end = stringEnd();
      if (end === -1) return false;
      i = end;
      return true;
    }
    if (c === "{" || c === "[") {
      let depth = 0;
      while (i < text.length) {
        const ch = text[i];
        if (ch === '"') {
          const end = stringEnd();
          if (end === -1) return false;
          i = end;
          continue;
        }
        if (ch === "{" || ch === "[") depth += 1;
        if (ch === "}" || ch === "]") depth -= 1;
        i += 1;
        if (depth === 0) return true;
      }
      return false;
    }
    const literal = /^(?:-?\d[\d.eE+-]*|true|false|null)/.exec(text.slice(i));
    if (!literal) return false;
    i += literal[0].length;
    return true;
  };
  space();
  if (text[i] !== "{") return null;
  i += 1;
  /** @type {{ start: number, end: number, key: string, valueStart: number }[]} */
  const members = [];
  for (;;) {
    space();
    if (text[i] === "}") return members;
    const start = i;
    const keyEnd = stringEnd();
    if (keyEnd === -1) return null;
    let key;
    try {
      key = JSON.parse(text.slice(i, keyEnd));
    } catch {
      return null;
    }
    i = keyEnd;
    space();
    if (text[i] !== ":") return null;
    i += 1;
    space();
    const valueStart = i;
    if (!skipValue()) return null;
    members.push({ start, end: i, key, valueStart });
    space();
    if (text[i] === ",") i += 1;
    else if (text[i] !== "}") return null;
  }
}

/**
 * Removes the member `"audit": { "mode": "opt-in" }` from the top-level object of a
 * `navori.config.json`, only when it is exactly what the pinned TS prints: a single `audit`
 * member whose text is `"audit": {` newline, one more indent level, `"mode": "opt-in"`, newline,
 * the member's own indent, `}`. The rest of the text is returned byte for byte (no reparse, no
 * reserialize), so formatting and key order elsewhere still differ. Commas are handled by shape:
 * a member that is not the first takes its leading comma with it, the first takes the one that
 * follows it; a sole `audit` member is left (the TS never writes a config with only `audit`).
 *
 * @param {string} text
 * @returns {string}
 */
export function dropDefaultAudit(text) {
  const members = topLevelMembers(text);
  if (!members) return text;
  const hits = members.filter((m) => m.key === "audit");
  if (hits.length !== 1) return text;
  const [member] = hits;
  const at = members.indexOf(member);
  const lineStart = text.lastIndexOf("\n", member.start - 1) + 1;
  const indent = text.slice(lineStart, member.start);
  if (!/^ *$/.test(indent) || lineStart === 0) return text;
  const canonical = `"audit": {\n${indent}  "mode": "opt-in"\n${indent}}`;
  if (text.slice(member.start, member.end) !== canonical) return text;
  if (at > 0) return text.slice(0, members[at - 1].end) + text.slice(member.end);
  const next = members[at + 1];
  if (!next) return text;
  return text.slice(0, member.start) + text.slice(next.start);
}

/**
 * The declared normalizations applied to one file of a tree: `path` is the tree-relative path,
 * so a workspace's `apps/web/navori.config.json` counts like the root one.
 *
 * @param {string} text
 * @param {string} path
 * @param {Normalization[]} [entries]
 * @returns {string}
 */
export function normalizeDeclared(text, path, entries = NORMALIZATIONS) {
  const name = path.slice(path.lastIndexOf("/") + 1);
  let out = text;
  for (const entry of entries) {
    if (entry.id === "retired-audit-default" && entry.file === name) out = dropDefaultAudit(out);
  }
  return out;
}

const USAGE = `usage: node scripts/js/rust-oracle/normalizations.mjs [--check] [--pin <sha>]
  Validates the declared oracle normalizations: exact file, a reason and a pin that is still the
  pin of packaging/legacy.json. Exit 1 on any violation (divergences.mjs --check runs the same).`;

if (isMain(import.meta.url)) {
  const argv = process.argv.slice(2);
  exitOnHelp(argv, USAGE);
  const at = argv.indexOf("--pin");
  const { readPin } = await import("../frozen-ts.mjs");
  const errors = validateNormalizations(NORMALIZATIONS, { pin: at === -1 ? readPin() : argv[at + 1] });
  for (const err of errors) process.stderr.write(`normalizations: ${err}\n`);
  process.exitCode = errors.length === 0 ? 0 : 1;
}
