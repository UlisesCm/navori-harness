import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { isMain } from "./is-main.mjs";
import { ASSET_SUITES, SERIAL_ASSET_SUITES } from "./asset-suites.mjs";
import { ARTIFACT_SUITES } from "./post-cutover-check.mjs";

/**
 * Spec 0054 R7-R9 and spec 0055 R21 — a rewritten test file must not lose coverage.
 *
 * Discovers EVERY `*.test.ts` changed or deleted against `git merge-base HEAD <base>` (default
 * `origin/dev`, then `dev`) and compares case count, the set of `// Covers:` tokens and, for a
 * merge, the literal baseline. A removal must be declared in `test-preservation.config.json`:
 * `files[].removedCases` (`{ title, reason }`, the reason is mandatory) or `merges[]` (cases moved
 * between files). A `Covers:` token a kept file drops on purpose is declared in
 * `files[].removedCovers` (`{ token, reason }`, the reason is mandatory). A whole area retired with
 * its TypeScript is declared once in `retired[]` (`{ reason, paths, uncovered }`), see
 * {@link retiredViolations}. Static analysis only: it never runs the suite.
 *
 * Usage: node scripts/js/check-test-preservation.mjs [--base <ref>] [--config <path>]
 */

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const CASE_LINE = /^\s*(?:it|test)(?:\.[a-zA-Z]+)*\(/;
const RETIRED_ROOT = "packages/cli/src/";
const TITLE = /^\s*(?:it|test)(?:\.[a-zA-Z]+)*\(\s*(["'`])(.+?)\1/;

/**
 * Number of cases. With `rowIds`, table rows (`id: "..."` lines) count too.
 *
 * @param {string} text
 * @param {{ rowIds?: boolean }} [options]
 * @returns {number}
 */
export function countCases(text, options = {}) {
  let total = 0;
  for (const line of text.split("\n")) {
    if (CASE_LINE.test(line) || (options.rowIds && /^\s+id: /.test(line))) total += 1;
  }
  return total;
}

/**
 * Titles of literal-titled `it`/`test` cases.
 *
 * @param {string} text
 * @returns {Set<string>}
 */
export function caseTitles(text) {
  const titles = new Set();
  for (const line of text.split("\n")) {
    const match = TITLE.exec(line);
    if (match) titles.add(match[2]);
  }
  return titles;
}

/**
 * Tokens (`R<n>`, `A<n>`, `#<n>`) named by `Covers:` comments.
 *
 * @param {string} text
 * @returns {Set<string>}
 */
export function coversSet(text) {
  const tokens = new Set();
  for (const line of text.split("\n")) {
    const at = line.indexOf("Covers:");
    if (at === -1) continue;
    const list = line.slice(at + "Covers:".length).split("—")[0];
    for (const token of list.match(/\b(?:R|A)\d+\b|#\d+/g) ?? []) tokens.add(token);
  }
  return tokens;
}

/**
 * Compares one rewritten file (or a merge) with its baseline text(s).
 *
 * @param {{ label: string, baseTexts: string[], nowText: string, removedCases?: string[], removedCovers?: string[], rowIds?: boolean }} input
 * @returns {string[]} violations, empty when preserved
 */
export function compareFile({
  label,
  baseTexts,
  nowText,
  removedCases = [],
  removedCovers = [],
  rowIds = false,
}) {
  const violations = [];
  const baseCount = baseTexts.reduce((sum, text) => sum + countCases(text), 0);
  const nowCount = countCases(nowText, { rowIds });
  if (nowCount < baseCount - removedCases.length) {
    violations.push(
      `${label}: ${nowCount} cases, baseline ${baseCount} (allowed removals: ${removedCases.length})`,
    );
  }
  const nowCovers = coversSet(nowText);
  for (const token of new Set(baseTexts.flatMap((text) => [...coversSet(text)]))) {
    if (!nowCovers.has(token) && !removedCovers.includes(token)) violations.push(`${label}: lost "Covers: ${token}"`);
  }
  if (removedCases.length > 0) {
    const nowTitles = caseTitles(nowText);
    const baseTitles = new Set(baseTexts.flatMap((text) => [...caseTitles(text)]));
    for (const title of baseTitles) {
      if (!nowTitles.has(title) && !removedCases.includes(title))
        violations.push(`${label}: case removed without documentation: "${title}"`);
    }
    for (const title of removedCases) {
      if (nowTitles.has(title))
        violations.push(`${label}: "${title}" is listed as removed but still exists`);
    }
  }
  return violations;
}

/**
 * Checks every declared `Covers:` drop names its token and carries a non-empty reason.
 *
 * @param {string} label
 * @param {unknown[] | undefined} entries `{ token, reason }` objects
 * @returns {string[]} violations
 */
export function removedCoversViolations(label, entries = []) {
  const violations = [];
  for (const entry of entries) {
    const token = entry && typeof entry === "object" ? entry.token : undefined;
    const reason = entry && typeof entry === "object" ? entry.reason : undefined;
    if (typeof token !== "string" || token === "")
      violations.push(`${label}: removedCovers entries must be { token, reason }`);
    else if (typeof reason !== "string" || reason.trim() === "")
      violations.push(`${label}: removed Covers "${token}" has no reason`);
  }
  return violations;
}

/**
 * Checks the doctrine literal baseline is intact and still asserted.
 *
 * @param {{ baseline: { positive?: unknown[], negative?: unknown[] }, expected: { positive: number, negative: number, equivalenceCase: string }, nowText: string }} input
 * @returns {string[]}
 */
export function compareLiteralBaseline({ baseline, expected, nowText }) {
  const violations = [];
  const positive = Array.isArray(baseline.positive) ? baseline.positive.length : 0;
  const negative = Array.isArray(baseline.negative) ? baseline.negative.length : 0;
  if (positive < expected.positive)
    violations.push(`literal baseline lost positives: ${positive} < ${expected.positive}`);
  if (negative < expected.negative)
    violations.push(`literal baseline lost negatives: ${negative} < ${expected.negative}`);
  if (!caseTitles(nowText).has(expected.equivalenceCase))
    violations.push(`equivalence case missing: "${expected.equivalenceCase}"`);
  return violations;
}

/**
 * Checks every declared removal carries a non-empty reason.
 *
 * @param {string} label
 * @param {unknown[] | undefined} entries `{ title, reason }` objects
 * @returns {string[]} violations
 */
export function removalReasonViolations(label, entries = []) {
  const violations = [];
  for (const entry of entries) {
    const title = entry && typeof entry === "object" ? entry.title : undefined;
    const reason = entry && typeof entry === "object" ? entry.reason : undefined;
    if (typeof title !== "string" || title === "")
      violations.push(`${label}: removedCases entries must be { title, reason }`);
    else if (typeof reason !== "string" || reason.trim() === "")
      violations.push(`${label}: removed case "${title}" has no reason`);
  }
  return violations;
}

/**
 * Parses `git diff --name-status --no-renames` output into changed/deleted test files.
 *
 * @param {string} output
 * @returns {{ modified: string[], deleted: string[] }}
 */
export function parseNameStatus(output) {
  const modified = [];
  const deleted = [];
  for (const line of output.split("\n")) {
    const [status, path] = line.split("\t");
    if (!path || !path.endsWith(".test.ts")) continue;
    if (status === "M") modified.push(path);
    else if (status === "D") deleted.push(path);
  }
  return { modified, deleted };
}

/**
 * Spec-qualified coverage keys of a test file. `#<n>` is already unique. `R<n>`/`A<n>` are
 * numbered per spec, so they are qualified by the spec the same `Covers:` line names
 * (`spec 0054` or a bare 4-digit id) as `<spec>:R7`; a token whose line names no spec stays bare
 * (`R7`), which can never be matched to another file (fail closed).
 *
 * @param {string} text
 * @returns {Set<string>}
 */
export function coverKeys(text) {
  const keys = new Set();
  for (const line of text.split("\n")) {
    const at = line.indexOf("Covers:");
    if (at === -1) continue;
    const rest = line.slice(at + "Covers:".length);
    const spec = /\b(?:[Ss]pec\s+)?(\d{4})\b/.exec(rest)?.[1];
    for (const token of rest.split("—")[0].match(/\b(?:R|A)\d+\b|#\d+/g) ?? [])
      keys.add(token.startsWith("#") || spec === undefined ? token : `${spec}:${token}`);
  }
  return keys;
}

/** A bare `R<n>`/`A<n>` key names no spec, so no other file can be told to cover it. */
const isBare = (key) => /^(?:R|A)\d+$/.test(key);

/** Whether `file` (repo-relative) is run by a suite filter of `suites` (relative to packages/cli; exact or prefix). */
export function listedIn(suites, file) {
  return suites.some((suite) => file.startsWith(`packages/cli/${suite}`));
}

/**
 * The string entries of `export const <name> = [ ... ];` in a module's text (comments ignored), or
 * null when the list is not found.
 *
 * @param {string} text
 * @param {string} name
 * @returns {string[] | null}
 */
export function parseSuiteList(text, name) {
  const match = new RegExp(`export const ${name} = \\[([\\s\\S]*?)\\n?\\];`).exec(text); // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp -- `name` is a suite-list identifier passed as a literal by this repo's own callers
  if (!match) return null;
  const body = match[1].split("\n").filter((line) => !line.trim().startsWith("//")).join("\n");
  return [...body.matchAll(/"([^"]+)"/g)].map((item) => item[1]);
}

const ORACLE_DISPOSITIONS = ["unmodeled-stop", "obsolete", "modeled"];

/**
 * Validates `retiredOracleCases[]`: a differential-oracle case deleted because the Rust binary no
 * longer answers it like the TS (`unmodeled-stop`: it stops with its cause), the command is gone
 * (`obsolete`) or it is now a native case under another id (`modeled`). Every entry needs an id, a
 * known disposition and a reason, and the id must not survive in the cases directory.
 *
 * @param {unknown[]} entries
 * @param {Set<string> | null} liveIds the ids of `scripts/js/rust-oracle/cases`; null skips that check
 * @param {Set<string> | null} [surfaceIds] the `surface:*` ids generated from the CLI surface
 *   golden: a retired `surface:` id must name one of them (a misspelled one would retire nothing);
 *   null skips that check
 * @returns {string[]} violations
 */
export function retiredOracleViolations(entries, liveIds, surfaceIds = null) {
  const violations = [];
  const seen = new Set();
  entries.forEach((entry, index) => {
    const label = `retiredOracleCases[${index}]`;
    const e = entry && typeof entry === "object" ? entry : {};
    if (typeof e.id !== "string" || e.id === "") {
      violations.push(`${label}: no id`);
      return;
    }
    if (seen.has(e.id)) violations.push(`${label}: ${e.id} is declared twice`);
    seen.add(e.id);
    if (!ORACLE_DISPOSITIONS.includes(e.disposition))
      violations.push(`${label}: ${e.id} needs a disposition (${ORACLE_DISPOSITIONS.join(" | ")})`);
    if (typeof e.reason !== "string" || e.reason.trim() === "")
      violations.push(`${label}: ${e.id} has no reason`);
    if (surfaceIds && e.id.startsWith("surface:") && !surfaceIds.has(e.id))
      violations.push(`${label}: ${e.id} is not a case of the CLI surface golden`);
    if (liveIds?.has(e.id)) violations.push(`${label}: ${e.id} is retired but still an oracle case`);
  });
  return violations;
}

/**
 * The ids of every oracle case under `scripts/js/rust-oracle/cases`.
 *
 * @returns {Set<string>}
 */
function oracleCaseIds() {
  const dir = resolve(REPO_ROOT, "scripts/js/rust-oracle/cases");
  const ids = new Set();
  for (const name of readdirSync(dir)) {
    for (const m of readFileSync(resolve(dir, name), "utf8").matchAll(/"id": ?"([^"]+)"/g)) ids.add(m[1]);
  }
  return ids;
}

/**
 * The `surface:*` oracle ids the CLI surface golden generates (same naming as `loadCases`).
 *
 * @returns {Set<string>}
 */
function surfaceCaseIds() {
  const golden = JSON.parse(
    readFileSync(
      resolve(REPO_ROOT, "packages/cli/src/__tests__/fixtures/cli-surface.golden.json"),
      "utf8",
    ),
  );
  return new Set(golden.cases.map((c) => `surface:${c.args.join("_")}`));
}

/** A Rust attribute line that makes the fn below it a test: `#[test]`, `#[tokio::test]`, `#[rstest]`... */
const TEST_ATTRIBUTE = /^#\[(?:[A-Za-z_][A-Za-z0-9_]*::)*(?:test|rstest|test_case)\b/;
const RUST_IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_]*$/;
const COMMENT_LINE = /^(?:\/\/|\/\*|\*)/;

/**
 * The names of the test fns of a Rust source: each `fn` line that is code (not a comment) and has
 * a test attribute among the attribute and doc lines directly above it.
 *
 * @param {string} text
 * @returns {Set<string>}
 */
export function rustTestFns(text) {
  const names = new Set();
  const lines = text.split("\n").map((line) => line.trim());
  lines.forEach((line, index) => {
    const found = /^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\b/.exec(line);
    if (!found || COMMENT_LINE.test(line)) return;
    for (let up = index - 1; up >= 0; up -= 1) {
      const above = lines[up] ?? "";
      if (above.startsWith("///") || above === "") continue;
      if (!above.startsWith("#[")) return;
      if (TEST_ATTRIBUTE.test(above)) {
        names.add(found[1] ?? "");
        return;
      }
    }
  });
  return names;
}

/**
 * Whether a `rust` coverage entry of a `retired[]` declaration exists: `<file>.rs` (a repo file
 * that holds at least one test fn) or `<file>.rs::<name>` where `<name>` is a Rust identifier of
 * a test fn of that file (a `fn` under a test attribute: a comment or a helper does not count).
 *
 * @param {string} spec
 * @returns {boolean}
 */
export function rustTestExists(spec) {
  const [file, name, ...extra] = spec.split("::");
  if (!file || extra.length > 0 || !file.endsWith(".rs") || file.startsWith("/") || file.split("/").includes(".."))
    return false;
  if (name !== undefined && !RUST_IDENTIFIER.test(name)) return false;
  const path = resolve(REPO_ROOT, file);
  if (!existsSync(path)) return false;
  const tests = rustTestFns(readFileSync(path, "utf8"));
  return name === undefined ? tests.size > 0 : tests.has(name);
}

/**
 * Validates the `retired[]` declarations (a whole area deleted with its TypeScript). A path ending
 * in `/` is a prefix, any other is one exact file; globs are not accepted. Every entry needs a
 * reason and paths under `packages/cli/src/`; no `*.test.ts` may survive under a declared path (a
 * broad prefix must not hide a partial deletion) and no CI suite may still list it (vitest ignores
 * a filter that matches no file, so a stale suite entry would pass silently). When the entry
 * deletes files, its `uncovered` list must name exactly the `Covers:` keys of those files that no
 * surviving test CI runs carries (see {@link coverKeys}: a bare token is always uncovered), and its
 * `wasInCi` list must name exactly the deleted files the base's suite lists ran, so a suite
 * dropped from `asset-suites.mjs` in the same diff is explicit. An entry that deletes files also
 * names the Rust coverage that replaces them in `rust`: non-empty `"<repo path>.rs"` or
 * `"<repo path>.rs::<test fn>"` strings, each checked to exist (see {@link rustTestExists}); a
 * feature retired by decision instead of ported says so in `noRust` (a reason, never both).
 *
 * @param {{
 *   retired: unknown[],
 *   deleted: string[],
 *   survivors: string[],
 *   suites: string[],
 *   baseSuites: string[] | null,
 *   readBase: (path: string) => string | null,
 *   readNow: (path: string) => string | null,
 *   notes?: string[],
 * }} input `suites` and `baseSuites` (null: unreadable) are the CI suite filters now and at the
 * merge-base; `notes` receives one line per retired file, per file that ran in CI and per uncovered key
 * @returns {{ violations: string[], retiredPaths: Set<string> }} the deleted files a declaration accounts for
 */
export function retiredViolations({ retired, deleted, survivors, suites, baseSuites = null, readBase, readNow, notes = [], rustExists = rustTestExists }) {
  const violations = [];
  const retiredPaths = new Set();
  // Only suites CI runs count as coverage: a test nobody runs proves nothing.
  const covered = new Set(
    survivors.filter((path) => listedIn(suites, path)).flatMap((path) => [...coverKeys(readNow(path) ?? "")]),
  );
  retired.forEach((entry, index) => {
    const label = `retired[${index}]`;
    const record = entry && typeof entry === "object" ? entry : {};
    const paths = Array.isArray(record.paths) ? record.paths : [];
    if (typeof record.reason !== "string" || record.reason.trim() === "")
      violations.push(`${label}: retired area has no reason`);
    if (paths.length === 0) violations.push(`${label}: retired area has no paths`);
    const valid = [];
    for (const path of paths) {
      if (
        typeof path !== "string" ||
        !path.startsWith(RETIRED_ROOT) ||
        path.split("/").includes("..") ||
        /[*?[\]{}]/.test(path)
      )
        violations.push(`${label}: "${String(path)}" is not a literal path under ${RETIRED_ROOT}`);
      else valid.push(path);
    }
    const under = (file) => valid.some((path) => (path.endsWith("/") ? file.startsWith(path) : file === path));
    for (const file of survivors.filter(under))
      violations.push(`${label}: ${file} still exists under a retired path`);
    for (const path of valid) {
      for (const suite of suites) {
        const full = `packages/cli/${suite}`;
        if (full.startsWith(path) || path.startsWith(full))
          violations.push(`${label}: "${path}" is still listed in the CI suites ("${suite}")`);
      }
    }
    const mine = deleted.filter(under);
    for (const file of mine) {
      retiredPaths.add(file);
      notes.push(`retired ${file}`);
    }
    if (mine.length === 0) return;
    const rust = Array.isArray(record.rust) ? record.rust : [];
    const noRust = typeof record.noRust === "string" && record.noRust.trim() !== "";
    if (rust.length === 0 && !noRust)
      violations.push(`${label}: deletes files but names no Rust test in "rust" (or a "noRust" reason for a feature retired, not ported)`);
    if (rust.length > 0 && noRust) violations.push(`${label}: "rust" and "noRust" are alternatives`);
    for (const spec of rust)
      if (typeof spec !== "string" || !rustExists(spec))
        violations.push(`${label}: rust "${String(spec)}" is not an existing .rs file or test fn`);
    if (baseSuites === null) violations.push(`${label}: cannot read the CI suite lists at the merge-base`);
    const ran = baseSuites === null ? [] : mine.filter((file) => listedIn(baseSuites, file));
    for (const file of ran) notes.push(`was in CI: ${file}`);
    const wasInCi = Array.isArray(record.wasInCi) ? record.wasInCi : [];
    for (const file of ran)
      if (!wasInCi.includes(file)) violations.push(`${label}: ${file} ran in CI at the merge-base and is not in wasInCi`);
    for (const file of wasInCi)
      if (!ran.includes(file)) violations.push(`${label}: wasInCi lists "${file}" but it did not run in CI at the merge-base`);
    const lost = new Set();
    for (const file of mine)
      for (const key of coverKeys(readBase(file) ?? "")) if (isBare(key) || !covered.has(key)) lost.add(key);
    const declared = Array.isArray(record.uncovered) ? record.uncovered : [];
    for (const token of lost) {
      notes.push(`uncovered by any surviving test: ${token}`);
      if (!declared.includes(token)) violations.push(`${label}: Covers "${token}" has no surviving CI-run test and is not in uncovered`);
    }
    for (const token of declared)
      if (!lost.has(token)) violations.push(`${label}: uncovered lists "${token}" but a surviving CI-run test covers it or no retired file carried it`);
  });
  return { violations, retiredPaths };
}

/**
 * Pure core: compares every changed/deleted test against its baseline.
 *
 * @param {{
 *   config: { files?: { path: string, rowIds?: boolean, removedCases?: unknown[], removedCovers?: unknown[] }[], merges?: { into: string, from: string[], reason?: string, countRowIds?: boolean, removedCases?: unknown[], literalBaseline?: { path: string, positive: number, negative: number, equivalenceCase: string } }[] },
 *   changes: { modified: string[], deleted: string[] },
 *   readBase: (path: string) => string | null,
 *   readNow: (path: string) => string | null,
 *   survivors?: string[],
 *   suites?: string[],
 *   baseSuites?: string[] | null,
 *   notes?: string[],
 * }} input `survivors` are the test files that exist now and `suites` the CI suite filters, both
 * only needed for `config.retired`
 * @returns {string[]} violations
 */
export function checkPreservation({ config, changes, readBase, readNow, survivors = [], suites = [], baseSuites = null, notes, oracleIds = null, surfaceIds = null }) {
  const violations = [];
  violations.push(...retiredOracleViolations(config.retiredOracleCases ?? [], oracleIds, surfaceIds));
  const files = config.files ?? [];
  const merges = config.merges ?? [];
  const absorbed = new Set(merges.flatMap((merge) => merge.from));
  const titlesOf = (entries = []) =>
    entries.map((entry) => (entry && typeof entry === "object" ? entry.title : entry));
  for (const file of files) {
    violations.push(...removalReasonViolations(file.path, file.removedCases));
    violations.push(...removedCoversViolations(file.path, file.removedCovers));
  }
  for (const merge of merges) {
    if (typeof merge.reason !== "string" || merge.reason.trim() === "")
      violations.push(`${merge.into}: merge has no reason`);
    violations.push(...removalReasonViolations(merge.into, merge.removedCases));
  }
  const declared = (path) => files.find((file) => file.path === path);
  const retired = retiredViolations({
    retired: config.retired ?? [],
    deleted: changes.deleted,
    survivors,
    suites,
    baseSuites,
    readBase,
    readNow,
    notes,
  });
  violations.push(...retired.violations);
  const handled = new Set();
  for (const merge of merges) {
    handled.add(merge.into);
    for (const path of merge.from) handled.add(path);
    const nowText = readNow(merge.into);
    if (nowText === null) {
      violations.push(`${merge.into}: file is gone`);
      continue;
    }
    const baseTexts = [];
    for (const path of [merge.into, ...merge.from]) {
      const text = readBase(path);
      // A path absent at the merge-base: the fusion already landed there, nothing to compare.
      if (text !== null) baseTexts.push(text);
    }
    if (baseTexts.length > 0)
      violations.push(
        ...compareFile({
          label: merge.into,
          baseTexts,
          nowText,
          removedCases: titlesOf(merge.removedCases),
          rowIds: merge.countRowIds,
        }),
      );
    if (merge.literalBaseline) {
      const literalText = readNow(merge.literalBaseline.path);
      if (literalText === null) violations.push(`${merge.literalBaseline.path}: baseline is gone`);
      else
        violations.push(
          ...compareLiteralBaseline({
            baseline: JSON.parse(literalText),
            expected: merge.literalBaseline,
            nowText,
          }),
        );
    }
  }
  for (const path of changes.modified) {
    if (handled.has(path)) continue;
    const base = readBase(path);
    const now = readNow(path);
    if (base === null || now === null) continue;
    const entry = declared(path);
    violations.push(
      ...compareFile({
        label: path,
        baseTexts: [base],
        nowText: now,
        removedCases: titlesOf(entry?.removedCases),
        removedCovers: (entry?.removedCovers ?? []).map((item) =>
          item && typeof item === "object" ? item.token : item,
        ),
        rowIds: entry?.rowIds,
      }),
    );
  }
  for (const path of changes.deleted) {
    if (absorbed.has(path) || retired.retiredPaths.has(path)) continue;
    const base = readBase(path);
    if (base === null) continue;
    const titles = new Set(titlesOf(declared(path)?.removedCases));
    const missing = [...caseTitles(base)].filter((title) => !titles.has(title));
    const dynamic = countCases(base) - caseTitles(base).size;
    if (missing.length > 0 || dynamic > 0)
      violations.push(
        `${path}: file deleted without removedCases for ${missing.length > 0 ? missing.map((t) => `"${t}"`).join(", ") : `${dynamic} non-literal case(s)`} (or a merges.from entry)`,
      );
  }
  return violations;
}

/**
 * The CI suite lists (ASSET_SUITES, SERIAL_ASSET_SUITES, ARTIFACT_SUITES) as the merge-base had
 * them, or null when any of them cannot be read.
 *
 * @param {(path: string) => string | null} readBase
 * @returns {string[] | null}
 */
export function baseSuiteLists(readBase) {
  const assets = readBase("scripts/js/asset-suites.mjs");
  const post = readBase("scripts/js/post-cutover-check.mjs");
  if (assets === null || post === null) return null;
  const lists = [
    parseSuiteList(assets, "ASSET_SUITES"),
    parseSuiteList(assets, "SERIAL_ASSET_SUITES"),
    parseSuiteList(post, "ARTIFACT_SUITES"),
  ];
  return lists.some((list) => list === null) ? null : lists.flat();
}

/** @param {string[]} args */
function git(args) {
  return execFileSync("git", args, {
    cwd: REPO_ROOT,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
}

/** @param {string[]} argv */
function main(argv) {
  const flag = (name) => {
    const at = argv.indexOf(name);
    return at === -1 ? undefined : argv[at + 1];
  };
  const config = JSON.parse(
    readFileSync(
      resolve(flag("--config") ?? resolve(REPO_ROOT, "scripts/js/test-preservation.config.json")),
      "utf8",
    ),
  );
  const candidates = [flag("--base") ?? config.baseRef ?? "origin/dev", "dev"];
  let mergeBase;
  let usedRef;
  for (const ref of candidates) {
    try {
      mergeBase = git(["merge-base", "HEAD", ref]).trim();
      usedRef = ref;
      break;
    } catch {
      // try the next candidate
    }
  }
  if (mergeBase === undefined) {
    process.stderr.write(
      `check-test-preservation: no merge-base with ${candidates.join(" or ")}\n`,
    );
    return 1;
  }
  const changes = parseNameStatus(
    git(["diff", "--name-status", "--no-renames", mergeBase, "--", "*.test.ts"]),
  );
  const readBase = (path) => {
    try {
      return git(["show", `${mergeBase}:${path}`]);
    } catch {
      return null;
    }
  };
  const readNow = (path) =>
    existsSync(resolve(REPO_ROOT, path)) ? readFileSync(resolve(REPO_ROOT, path), "utf8") : null;
  const survivors = git(["ls-files", "--cached", "--others", "--exclude-standard", "--", "*.test.ts"])
    .split("\n")
    .filter((path) => path !== "" && existsSync(resolve(REPO_ROOT, path)));
  const suites = [...ASSET_SUITES, ...SERIAL_ASSET_SUITES, ...ARTIFACT_SUITES];
  // The same lists at the merge-base: a suite dropped in this diff still counts as one CI ran.
  const baseSuites = baseSuiteLists(readBase);
  const notes = [];
  const violations = checkPreservation({ config, changes, readBase, readNow, survivors, suites, baseSuites, notes, oracleIds: oracleCaseIds(), surfaceIds: surfaceCaseIds() });
  if (violations.length > 0) {
    process.stderr.write(
      `check-test-preservation: FAILED\n${notes.map((n) => `  . ${n}`).join("\n")}${notes.length > 0 ? "\n" : ""}${violations.map((v) => `  - ${v}`).join("\n")}\n`,
    );
    return 1;
  }
  for (const note of notes) process.stdout.write(`check-test-preservation: ${note}\n`);
  process.stdout.write(
    `check-test-preservation: ${changes.modified.length} changed and ${changes.deleted.length} deleted test files preserved vs ${usedRef} ${mergeBase.slice(0, 8)}\n`,
  );
  return 0;
}

if (isMain(import.meta.url)) {
  // exitCode, not exit(): stdout to a pipe is asynchronous, and exit() would cut the notes (and
  // the closing "preserved" line) once they outgrow the pipe buffer.
  process.exitCode = main(process.argv.slice(2));
}
