import { createHash } from "node:crypto";
import { readFileSync, realpathSync } from "node:fs";

/**
 * Field-level comparison of a `doctor --json` report (`compare: "json"` in a case).
 *
 * Both sides are parsed. Every difference is reported by JSON path (`json:<path>`), so one
 * declared difference never hides its neighbours the way a byte comparison does (it stops at the
 * first one), and no fingerprint carries a byte offset. Row arrays listed in {@link IDENTITY} are
 * matched by identity, and their id order is compared too; every other array is matched by index.
 * Object key sequences are compared at every level (key order is part of the contract).
 *
 * Masks (`mask` of the case) are closed and scoped by JSON path:
 * - `doctor-provenance`: `provenance.invokedCli`, `.resolvedCli` and `.entrypointSha256` are each
 *   asserted per side (the TS names its own entrypoint, Rust its own binary) and then replaced by
 *   one placeholder; `provenance.host.node` and `.bun` exist only on the TS side (asserted, then
 *   dropped). The hash assertion needs `resolvedCli == realpath(entrypoint)` first, so a side that
 *   hashes some other file fails the case.
 * - `version`: `provenance.cliVersion` and `docBudget.cliVersion` carry the side's own version.
 * - `parse-error`: `corruptedSettings[*].error` and the `detail` of an `unparseable`
 *   `mcpCoherenceIssues` row are the runtime's own message.
 */

/**
 * Row arrays matched by identity: `path` is the key path without indices (`*` matches any key),
 * `id` the row's identity.
 *
 * @type {ReadonlyArray<{ path: string, id: (row: unknown) => string }>}
 */
export const IDENTITY = [
  {
    path: "engineEvidence",
    id: (row) => {
      const r = /** @type {Record<string, unknown>} */ (row);
      return [r.engine, r.location, r.kind, r.id].join("|");
    },
  },
  { path: "codexHealth.trust.hooks", id: (row) => String(/** @type {any} */ (row).key) },
  { path: "engineInventory.*.*", id: (row) => (typeof row === "string" ? row : String(/** @type {any} */ (row).id)) },
];

export const INVOKED_TOKEN = "@INVOKED-CLI@";
export const RESOLVED_TOKEN = "@RESOLVED-CLI@";
export const SHA_TOKEN = "@ENTRYPOINT-SHA256@";
export const VERSION_TOKEN = "@VERSION@";
export const PARSE_ERROR_TOKEN = "@PARSE-ERROR@";

/** @param {unknown} v */
const isObject = (v) => typeof v === "object" && v !== null && !Array.isArray(v);

/** @param {unknown} value */
function show(value) {
  const text = JSON.stringify(value) ?? "undefined";
  return text.length > 80 ? `${text.slice(0, 77)}...` : text;
}

/** @param {string} file */
function sha256Of(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

/** @param {string} file @returns {string | null} */
function realpathOrNull(file) {
  try {
    return realpathSync(file);
  } catch {
    return null;
  }
}

/**
 * `provenance` of one side, with each asserted field replaced by its placeholder. A field that
 * fails its assertion stays as it is and is reported.
 *
 * @param {Record<string, unknown>} provenance
 * @param {"ts" | "rust"} side
 * @param {string} entrypoint the file this side runs (`tsCli`, or the Rust binary)
 * @param {string[]} errors
 */
function maskProvenance(provenance, side, entrypoint, errors) {
  const real = realpathOrNull(entrypoint);
  const fail = (field, why) => errors.push(`provenance.${field}: ${side} ${why}`);
  // The TS reports `process.argv[1]` as given; the binary reports `current_exe()`, which the OS
  // may spell through a symlink of the command the oracle ran.
  const invokedOk =
    provenance.invokedCli === entrypoint ||
    (side === "rust" &&
      typeof provenance.invokedCli === "string" &&
      real !== null &&
      realpathOrNull(provenance.invokedCli) === real);
  if (invokedOk) provenance.invokedCli = INVOKED_TOKEN;
  else fail("invokedCli", `does not name its entrypoint (${show(provenance.invokedCli)})`);
  const resolvedOk = real !== null && provenance.resolvedCli === real;
  if (resolvedOk) provenance.resolvedCli = RESOLVED_TOKEN;
  else fail("resolvedCli", `is not the realpath of its entrypoint (${show(provenance.resolvedCli)})`);
  // Self-consistency alone would not catch a side that reports (and hashes) some other file: the
  // hash is only trusted once `resolvedCli` is the entrypoint's own realpath.
  if (resolvedOk && provenance.entrypointSha256 === sha256Of(/** @type {string} */ (real)))
    provenance.entrypointSha256 = SHA_TOKEN;
  else fail("entrypointSha256", "is not the sha256 of its entrypoint");
  const host = provenance.host;
  if (side === "ts" && isObject(host)) {
    const h = /** @type {Record<string, unknown>} */ (host);
    if (typeof h.node === "string" && /^v\d/.test(h.node)) delete h.node;
    else fail("host.node", `is not a node version (${show(h.node)})`);
    if (h.bun === null || typeof h.bun === "string") delete h.bun;
    else fail("host.bun", `is not a bun version or null (${show(h.bun)})`);
  }
}

/**
 * Applies the closed masks to a parsed report in place.
 *
 * @param {unknown} tree
 * @param {"ts" | "rust"} side
 * @param {{ tsVersion: string, rustVersion: string, tsCli: string, rustCli?: string }} ctx
 * @param {string[]} mask
 * @returns {string[]} assertion failures, as path: reason
 */
export function maskReport(tree, side, ctx, mask) {
  /** @type {string[]} */
  const errors = [];
  if (!isObject(tree)) return errors;
  const report = /** @type {Record<string, any>} */ (tree);
  if (mask.includes("doctor-provenance") && isObject(report.provenance)) {
    const entry = side === "ts" ? ctx.tsCli : (ctx.rustCli ?? ctx.tsCli);
    maskProvenance(report.provenance, side, entry, errors);
  }
  if (mask.includes("version")) {
    const own = side === "ts" ? ctx.tsVersion : ctx.rustVersion;
    for (const [parent, key] of [
      ["provenance", "cliVersion"],
      ["docBudget", "cliVersion"],
    ]) {
      const node = report[parent];
      if (isObject(node) && node[key] === own) node[key] = VERSION_TOKEN;
    }
  }
  if (mask.includes("parse-error")) {
    const text = (v) => typeof v === "string" && v.length > 0 && !v.includes("\n");
    if (Array.isArray(report.corruptedSettings))
      for (const row of report.corruptedSettings)
        if (isObject(row) && text(row.error)) row.error = PARSE_ERROR_TOKEN;
    if (Array.isArray(report.mcpCoherenceIssues))
      for (const row of report.mcpCoherenceIssues)
        if (isObject(row) && row.kind === "unparseable" && text(row.detail))
          row.detail = PARSE_ERROR_TOKEN;
  }
  if (mask.includes("parse-error") && Array.isArray(report.engineEvidence)) {
    // A registration file (`settings.json`, `config.toml`) that does not parse: its `registered`
    // fact carries the parser's own message (a sentence; an errno code has no space).
    for (const row of report.engineEvidence)
      if (isObject(row) && isObject(row.registered)) {
        const fact = /** @type {Record<string, unknown>} */ (row.registered);
        if (
          fact.status === "unverified" &&
          typeof fact.reason === "string" &&
          fact.reason.includes(" ") &&
          typeof fact.reference === "string" &&
          /(?:\.claude\/settings\.json|\.codex\/config\.toml)$/.test(fact.reference)
        )
          fact.reason = PARSE_ERROR_TOKEN;
      }
  }
  return errors;
}

/** @param {string} schema @param {string} pattern */
function matches(schema, pattern) {
  const a = schema.split(".");
  const b = pattern.split(".");
  return a.length === b.length && b.every((part, i) => part === "*" || part === a[i]);
}

/**
 * Walks two values and collects one difference per differing path.
 *
 * @param {unknown} ts
 * @param {unknown} rust
 * @param {string} path
 * @param {string} schema the path without array indices or row ids
 * @param {Array<{ kind: string, detail: string }>} out
 */
export function walk(ts, rust, path, schema, out) {
  if (Array.isArray(ts) && Array.isArray(rust)) {
    const rule = IDENTITY.find((r) => matches(schema, r.path));
    if (rule) return walkRows(ts, rust, path, schema, rule.id, out);
    if (ts.length !== rust.length)
      out.push({ kind: `json:${path}`, detail: `length ${ts.length} vs ${rust.length}` });
    for (let i = 0; i < Math.min(ts.length, rust.length); i += 1)
      walk(ts[i], rust[i], `${path}[${i}]`, schema, out);
    return;
  }
  if (isObject(ts) && isObject(rust)) {
    const a = Object.keys(/** @type {object} */ (ts));
    const b = Object.keys(/** @type {object} */ (rust));
    if (a.join("\0") !== b.join("\0")) {
      const only = (x, y) => x.filter((k) => !y.includes(k));
      const missing = only(a, b);
      const extra = only(b, a);
      const detail =
        missing.length + extra.length > 0
          ? `only in ts: [${missing.join(", ")}]; only in rust: [${extra.join(", ")}]`
          : `key order ts [${a.join(", ")}] vs rust [${b.join(", ")}]`;
      out.push({ kind: `json-keys:${path || "(root)"}`, detail });
    }
    for (const key of a.filter((k) => b.includes(k))) {
      const child = path === "" ? key : `${path}.${key}`;
      walk(
        /** @type {any} */ (ts)[key],
        /** @type {any} */ (rust)[key],
        child,
        schema === "" ? key : `${schema}.${key}`,
        out,
      );
    }
    return;
  }
  if (JSON.stringify(ts) !== JSON.stringify(rust))
    out.push({ kind: `json:${path}`, detail: `ts ${show(ts)} vs rust ${show(rust)}` });
}

/**
 * Rows matched by identity; a missing or extra row and a different id order are differences of
 * their own.
 *
 * @param {unknown[]} ts
 * @param {unknown[]} rust
 * @param {string} path
 * @param {string} schema
 * @param {(row: unknown) => string} idOf
 * @param {Array<{ kind: string, detail: string }>} out
 */
function walkRows(ts, rust, path, schema, idOf, out) {
  const a = ts.map(idOf);
  const b = rust.map(idOf);
  const rows = (items, ids) => new Map(items.map((row, i) => [ids[i], row]));
  const left = rows(ts, a);
  const right = rows(rust, b);
  for (const id of a) if (!right.has(id)) out.push({ kind: `json-row:${path}#${id}`, detail: "only in ts" });
  for (const id of b) if (!left.has(id)) out.push({ kind: `json-row:${path}#${id}`, detail: "only in rust" });
  const common = (ids, other) => ids.filter((id) => other.has(id));
  if (common(a, right).join("\0") !== common(b, left).join("\0"))
    out.push({ kind: `json-order:${path}`, detail: "rows are not in the same order" });
  for (const id of common(a, right))
    walk(left.get(id), right.get(id), `${path}#${id}`, schema, out);
}

/**
 * A side's stdout as a parsed report, or the reason it is not one. A report is
 * `JSON.stringify(report, null, 2)` plus a newline; an error body (`ok: false` with an `error`)
 * is the compact form.
 *
 * @param {string} text
 * @returns {{ value: unknown } | { error: string }}
 */
export function parseReport(text) {
  let value;
  try {
    value = JSON.parse(text);
  } catch {
    return { error: "stdout is not JSON" };
  }
  const body = isObject(value) && /** @type {any} */ (value).ok === false && typeof /** @type {any} */ (value).error === "string";
  const expected = body ? `${JSON.stringify(value)}\n` : `${JSON.stringify(value, null, 2)}\n`;
  return expected === text ? { value } : { error: "stdout is not JSON.stringify's formatting" };
}

/**
 * Compares the stdout of two `doctor --json` runs.
 *
 * @param {string} tsText normalized stdout of the TS side
 * @param {string} rustText normalized stdout of the Rust side
 * @param {{ tsVersion: string, rustVersion: string, tsCli: string, rustCli?: string }} ctx
 * @param {string[]} mask
 * @returns {Array<{ kind: string, detail: string }>}
 */
export function compareDoctorJson(tsText, rustText, ctx, mask) {
  /** @type {Array<{ kind: string, detail: string }>} */
  const out = [];
  const ts = parseReport(tsText);
  const rust = parseReport(rustText);
  for (const [side, parsed] of /** @type {const} */ ([
    ["ts", ts],
    ["rust", rust],
  ])) {
    if ("error" in parsed) out.push({ kind: "json-format", detail: `${side}: ${parsed.error}` });
  }
  if ("error" in ts || "error" in rust) return out;
  for (const [side, parsed] of /** @type {const} */ ([
    ["ts", ts],
    ["rust", rust],
  ]))
    for (const failure of maskReport(parsed.value, side, ctx, mask))
      out.push({ kind: "json-mask", detail: failure });
  walk(ts.value, rust.value, "", "", out);
  return out;
}
