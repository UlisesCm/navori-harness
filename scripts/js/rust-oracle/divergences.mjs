#!/usr/bin/env node
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { isMain } from "../is-main.mjs";
import { exitOnHelp } from "../script-help.mjs";

/**
 * Registry of declared divergences between the frozen TS (the pin of `packaging/legacy.json`) and
 * Rust: behaviour dev changed on purpose AFTER the pin. Never a skip list:
 *
 * - `introducedBy` is a commit of dev history that is NOT in the pin, so a pre-pin bug cannot be
 *   declared, and a re-pin that swallows the commit turns the entry invalid (remove it then).
 *   Exception, `rustOnly: true`: a product decision taken after the cutover that the frozen TS
 *   will never receive, so a re-pin cannot absorb it. Only the "already in the pin" check is
 *   skipped; every other rule (ancestor of HEAD, ref, rustTests, markers, STALE/CHANGED) holds.
 * - `ref` cites the issue / PR / spec, `rustTests` name the Rust tests that pin the new behaviour
 *   (each carries a `// Divergence: <id>` comment: an entry without one, or a comment without an
 *   entry, is red).
 * - `kind: "cli"`: exact oracle case ids, each with the sha256 of its normalised diff. The case
 *   must still differ (else it is STALE) with exactly that diff (else it is CHANGED).
 * - `kind: "module"`: the parity tests call `support::declared("<id>")` and leave out the inputs
 *   the pinned TS answers differently; `tests` lists those files (checked here and by the oracle crate).
 *
 * Every violation exits non-zero. There is no command that rewrites the registry: an entry is
 * written by hand in the PR that introduces the change, together with its Rust test.
 */

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, "..", "..", "..");
export const REGISTRY_PATH = join(HERE, "divergences.json");
const SHA = /^[0-9a-f]{40}$/;
const REF = /^(#\d+|spec \d{4}( R\d+)?)$/;
const KINDS = ["cli", "module"];
const MARKER = /\/\/ Divergence: ([a-z0-9][a-z0-9-]*)/g;

/**
 * @typedef {{ id: string, ref: string, introducedBy: string, reason: string, kind: "cli" | "module",
 *   cases?: Record<string, string>, tests?: string[], rustTests: string[], rustOnly?: boolean }} Divergence
 */

/** The absolute position and stream sizes `compareBytes` puts in a byte difference's detail. */
const BYTE_POSITION = /^first difference at byte \d+ \(ts \d+ bytes, rust \d+ bytes\): /;

/**
 * sha256 of a case's normalised diff: the `kind` and `detail` of each difference, in order.
 * A byte difference keeps its excerpts but drops its offset and stream sizes: they move with any
 * host-dependent text before the divergence (the tools `doctor` lists from the inherited `PATH`),
 * so one divergence fingerprints the same on every machine (#1938).
 * @param {ReadonlyArray<{ kind: string, detail: string }>} differences
 * @returns {string} `sha256:<hex>`
 */
export function fingerprint(differences) {
  const h = createHash("sha256");
  for (const d of differences) {
    h.update(`${d.kind}\n${d.detail.replace(BYTE_POSITION, "first difference: ")}\n`);
  }
  return `sha256:${h.digest("hex")}`;
}

/**
 * @param {string} [path]
 * @returns {Divergence[]}
 */
export function readRegistry(path = REGISTRY_PATH) {
  const parsed = JSON.parse(readFileSync(path, "utf8"));
  if (!Array.isArray(parsed)) throw new Error(`${path}: expected an array`);
  return parsed;
}

/**
 * @param {string[]} args
 * @param {string} cwd
 * @returns {number | null}
 */
function gitStatus(args, cwd) {
  return spawnSync("git", args, { cwd, stdio: "ignore" }).status;
}

/**
 * @param {string} dir
 * @param {string[]} out
 * @returns {string[]} every `.rs` file under `dir`
 */
function rustFiles(dir, out = []) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name === "target" || e.name === "node_modules") continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) rustFiles(p, out);
    else if (e.name.endsWith(".rs")) out.push(p);
  }
  return out;
}

/**
 * Maps each `// Divergence: <id>` marker of the Rust sources to the `fn` that follows it.
 * @param {string} cratesDir
 * @returns {Array<{ id: string, file: string, fn: string | null }>}
 */
export function rustMarkers(cratesDir) {
  const found = [];
  for (const file of rustFiles(cratesDir)) {
    const text = readFileSync(file, "utf8");
    for (const m of text.matchAll(MARKER)) {
      const after = text.slice(m.index + m[0].length);
      const fn = /\bfn\s+([A-Za-z0-9_]+)/.exec(after);
      found.push({ id: m[1], file, fn: fn ? fn[1] : null });
    }
  }
  return found;
}

/**
 * `(file stem, id)` of every `support::declared("<id>")` call in the oracle parity tests.
 * @param {string} testsDir
 * @returns {Array<{ file: string, id: string }>}
 */
function declaredCalls(testsDir) {
  if (!existsSync(testsDir)) return [];
  const found = [];
  for (const name of readdirSync(testsDir)) {
    if (!name.endsWith(".rs") || name === "divergences_registry.rs") continue;
    const text = readFileSync(join(testsDir, name), "utf8");
    for (const m of text.matchAll(/support::declared\("([^"]*)"/g)) found.push({ file: name.slice(0, -3), id: m[1] });
  }
  return found;
}

/**
 * Static rules of the registry. Returns every violation; empty means valid.
 * @param {Divergence[]} entries
 * @param {{ repo?: string, pin: string, cratesDir?: string, testsDir?: string }} ctx
 * @returns {string[]}
 */
export function validate(entries, ctx) {
  const repo = ctx.repo ?? REPO_ROOT;
  const cratesDir = ctx.cratesDir ?? join(repo, "crates");
  const testsDir = ctx.testsDir ?? join(cratesDir, "navori-oracle-tests", "tests");
  const errors = [];
  const ids = new Set();
  const markers = rustMarkers(cratesDir);
  // While a merge is being concluded (the pre-commit hook of a conflicted merge), the commit
  // being made also descends from MERGE_HEAD, which HEAD does not reach yet.
  const heads = gitStatus(["rev-parse", "-q", "--verify", "MERGE_HEAD"], repo) === 0 ? ["HEAD", "MERGE_HEAD"] : ["HEAD"];
  for (const e of entries) {
    const at = `divergence ${JSON.stringify(e.id)}`;
    if (typeof e.id !== "string" || !/^[a-z0-9][a-z0-9-]*$/.test(e.id)) {
      errors.push(`${at}: id must be a lowercase slug`);
      continue;
    }
    if (ids.has(e.id)) errors.push(`${at}: duplicated id`);
    ids.add(e.id);
    if (!REF.test(e.ref ?? "")) errors.push(`${at}: ref must be #<n> or spec <4 digits>[ R<n>]`);
    if (typeof e.reason !== "string" || e.reason.trim() === "") errors.push(`${at}: reason is empty`);
    if (e.rustOnly !== undefined && typeof e.rustOnly !== "boolean") errors.push(`${at}: rustOnly must be a boolean`);
    if (!KINDS.includes(e.kind)) errors.push(`${at}: kind must be one of ${KINDS.join(", ")}`);
    if (!SHA.test(e.introducedBy ?? "")) {
      errors.push(`${at}: introducedBy must be a 40-hex commit`);
    } else if (!heads.some((h) => gitStatus(["merge-base", "--is-ancestor", e.introducedBy, h], repo) === 0)) {
      errors.push(`${at}: introducedBy ${e.introducedBy} is not an ancestor of HEAD (shallow clone?)`);
    } else if (e.rustOnly !== true && gitStatus(["merge-base", "--is-ancestor", e.introducedBy, ctx.pin], repo) === 0) {
      errors.push(`${at}: introducedBy ${e.introducedBy} is already in the pin ${ctx.pin}; a pre-pin change cannot be declared (remove the entry after a re-pin)`);
    }
    if (e.kind === "cli") {
      const cases = Object.entries(e.cases ?? {});
      if (cases.length === 0) errors.push(`${at}: a cli entry needs cases`);
      for (const [caseId, hash] of cases) {
        if (/[*?[\]{}]/.test(caseId)) errors.push(`${at}: case id "${caseId}" must be exact, no globs`);
        if (!/^sha256:[0-9a-f]{64}$/.test(hash)) errors.push(`${at}: case "${caseId}" needs a sha256:<hex> fingerprint`);
      }
    }
    if (e.kind === "module") {
      if (!Array.isArray(e.tests) || e.tests.length === 0) errors.push(`${at}: a module entry lists the parity tests that call declared()`);
      for (const t of e.tests ?? []) {
        if (!existsSync(join(testsDir, `${t}.rs`))) errors.push(`${at}: test "${t}" has no ${relative(repo, join(testsDir, `${t}.rs`))}`);
      }
    }
    if (!Array.isArray(e.rustTests) || e.rustTests.length === 0) {
      errors.push(`${at}: no Rust test pins the new behaviour (rustTests is empty)`);
    }
    for (const ref of e.rustTests ?? []) {
      const [file, fn] = String(ref).split("::");
      const abs = join(repo, file ?? "");
      if (!file || !fn || !existsSync(abs)) {
        errors.push(`${at}: rustTests entry "${ref}" must be <repo path>::<fn name> of an existing file`);
        continue;
      }
      if (!markers.some((m) => m.id === e.id && m.file === abs && m.fn === fn)) {
        errors.push(`${at}: ${ref} lacks the "// Divergence: ${e.id}" comment above fn ${fn}`);
      }
    }
  }
  // Same cross-check as the oracle crate's `divergences_registry` test, without a cargo build, so
  // `check:fast` catches it before the push (#2014).
  const calls = declaredCalls(testsDir);
  for (const { file, id } of calls) {
    const entry = entries.find((e) => e.id === id);
    if (!entry) errors.push(`${file}.rs calls declared("${id}"): no such registry entry`);
    else if (entry.kind !== "module") errors.push(`${file}.rs calls declared("${id}"): declared() is for module entries`);
    else if (!(entry.tests ?? []).includes(file)) errors.push(`${file}.rs calls declared("${id}") but the entry does not list it in \`tests\``);
  }
  for (const e of entries.filter((x) => x.kind === "module")) {
    for (const t of e.tests ?? []) {
      if (existsSync(join(testsDir, `${t}.rs`)) && !calls.some((c) => c.file === t && c.id === e.id)) {
        errors.push(`divergence ${JSON.stringify(e.id)}: lists ${t}.rs, which never calls declared("${e.id}")`);
      }
    }
  }
  for (const m of markers) {
    if (!ids.has(m.id)) errors.push(`Rust test ${relative(repo, m.file)}::${m.fn} cites "// Divergence: ${m.id}" but the registry has no such entry`);
  }
  return errors;
}

/**
 * Applies the `cli` entries to the oracle results: declared cases leave the difference count,
 * stale or changed ones become errors.
 * @param {Divergence[]} entries
 * @param {Array<{ id: string, differences: Array<{ kind: string, detail: string }> }>} results
 * @param {{ partial?: boolean }} [opts] `partial`: a `--only` run, so absent cases are not stale
 * @returns {{ declared: string[], errors: string[] }}
 */
export function applyCli(entries, results, opts = {}) {
  const byId = new Map(results.map((r) => [r.id, r]));
  const declared = [];
  const errors = [];
  for (const e of entries) {
    if (e.kind !== "cli") continue;
    for (const [caseId, want] of Object.entries(e.cases ?? {})) {
      const result = byId.get(caseId);
      if (result === undefined) {
        if (!opts.partial) errors.push(`divergence ${e.id}: case ${caseId} does not exist (remove it)`);
        continue;
      }
      if (result.differences.length === 0) {
        errors.push(`divergence ${e.id}: case ${caseId} is STALE, it no longer differs (remove it from the registry)`);
        continue;
      }
      const got = fingerprint(result.differences);
      if (got !== want) {
        errors.push(`divergence ${e.id}: case ${caseId} CHANGED, its diff is ${got}, declared ${want} (review the new output and the Rust test)`);
        continue;
      }
      declared.push(caseId);
    }
  }
  return { declared, errors };
}

/** Ids of the cli-declared cases, for the caller that wants to filter results. */
export function declaredCaseIds(entries) {
  return new Set(entries.filter((e) => e.kind === "cli").flatMap((e) => Object.keys(e.cases ?? {})));
}

const USAGE = `usage: node scripts/js/rust-oracle/divergences.mjs [--check] [--pin <sha>]
  Validates scripts/js/rust-oracle/divergences.json (post-pin commit, exact fingerprints,
  every entry pinned by a Rust test and the other way round) and the declared patch of the frozen TS
  (scripts/js/rust-oracle/frozen-ts-patch.json: it expires when the pin moves). Exit 1 on any violation.`;

if (isMain(import.meta.url)) {
  const argv = process.argv.slice(2);
  exitOnHelp(argv, USAGE);
  const at = argv.indexOf("--pin");
  const { readPin, readPatch, validatePatch, REPO_ROOT } = await import("../frozen-ts.mjs");
  const pin = at === -1 ? readPin() : argv[at + 1];
  const declared = readPatch(REPO_ROOT);
  const errors = [
    ...validate(readRegistry(), { pin }),
    ...(declared ? validatePatch(declared.decl, { pin, patch: declared.patch }) : []),
  ];
  for (const err of errors) process.stderr.write(`divergences: ${err}\n`);
  process.exitCode = errors.length === 0 ? 0 : 1;
}
