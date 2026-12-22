import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { exitOnHelp } from "./script-help.mjs";
import { isMain } from "./is-main.mjs";

/**
 * Issue #2179 — `bun run oracle:affected`.
 *
 * Maps the files a change touches to the `--test` targets of `navori-oracle-tests` that can see
 * them, so the implementer iterates on a few scoped runs and runs the whole crate once, before
 * signing. It is a time shortcut, NOT a gate: CI's `quality` job still runs the whole crate.
 *
 * Routing (pure, in `planOracle`):
 * - a test file of the crate (or its proptest regressions) selects itself;
 * - a `navori-core` source selects every test that references its module or a module that
 *   (transitively) references it, read from `crate::`/`super::`/`self::`/`navori_core::` paths;
 * - an embedded asset (`packages/core/core-assets/**`, `packages/plugins/**`) seeds every module
 *   that reads assets (`assets::`), since asset paths are often built at run time;
 * - `navori-core` or `navori-cli` sources also select the tests that drive the built binary;
 * - a changed data file (any non-Rust path) selects the tests that name it;
 * - toolchain, the oracle's support code, `lib.rs`, `build.rs` and the frozen-TS pin run it all.
 */

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const CRATE = "crates/navori-oracle-tests";
const TESTS_DIR = `${CRATE}/tests`;
const CORE_SRC = "crates/navori-core/src";

/** Changes that can alter any oracle test: run the whole crate. */
const FULL_SUITE =
  /^(Cargo\.(toml|lock)|rust-toolchain(\.toml)?|packaging\/legacy\.json|crates\/navori-core\/(Cargo\.toml|build\.rs|src\/lib\.rs)|crates\/navori-oracle-tests\/(?!tests\/[^/]+\.(rs|proptest-regressions)$).+)$/;
const ASSET = /^packages\/(core\/core-assets|plugins)\//;
const BINARY_SOURCE = /^crates\/(navori-core|navori-cli)\/src\//;
const BINARY_TEST = /navori-rust/;
const PATH_REF = /\b(?:crate|super|self|navori_core)(?:::[A-Za-z_][A-Za-z0-9_]*)+/g;
/**
 * How many levels of dependents a changed module reaches. The full transitive closure reaches
 * most of the crate (a change to `plan/classify.rs` reached 158 of 233 modules), which is the
 * whole-crate run this script exists to avoid; one level catches the direct callers, whose own
 * parity tests exercise the change, and the closing whole-crate run catches the rest.
 */
export const DEPENDENT_DEPTH = 1;
const USE_STATEMENT = /\buse\s+([^;]+);/g;

/**
 * Module path of a `navori-core/src` file: `lib.rs` → "", `a.rs`/`a/mod.rs` → "a", `a/b.rs` → "a::b".
 * @param {string} rel path relative to `crates/navori-core/src`
 * @returns {string}
 */
export function modulePath(rel) {
  const parts = rel.replace(/\.rs$/, "").split("/");
  if (parts.at(-1) === "mod" || (parts.length === 1 && parts[0] === "lib")) parts.pop();
  return parts.join("::");
}

/**
 * Expands one `use` tree (`a::{b, c::{d}}`) into its flat paths, dropping `as` aliases.
 * @param {string} tree
 * @returns {string[]}
 */
export function expandUse(tree) {
  const text = tree.trim();
  const open = text.indexOf("{");
  if (open === -1) {
    // The alias goes before whitespace does: `x as y` is an alias, `classify` is not.
    return [
      text
        .replace(/\s+as\s+[A-Za-z_][A-Za-z0-9_]*$/, "")
        .replace(/\s+/g, "")
        .replace(/::$/, ""),
    ];
  }
  const prefix = text.slice(0, open).replace(/\s+/g, "");
  const inner = text.slice(open + 1, text.lastIndexOf("}"));
  const items = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i <= inner.length; i++) {
    const ch = inner[i];
    if (ch === "{") depth++;
    else if (ch === "}") depth--;
    else if ((ch === "," && depth === 0) || i === inner.length) {
      const item = inner.slice(start, i).trim();
      if (item !== "") items.push(item);
      start = i + 1;
    }
  }
  return items.flatMap((item) =>
    item === "self" ? [prefix.replace(/::$/, "")] : expandUse(`${prefix}${item}`),
  );
}

/**
 * The known modules a source file references.
 * @param {string} text the file's source
 * @param {string | null} current its module path (`null` for a test file: only `navori_core::`)
 * @param {Set<string>} modules every known module path
 * @returns {Set<string>}
 */
export function referencedModules(text, current, modules) {
  const paths = [...text.matchAll(USE_STATEMENT)].flatMap((m) => expandUse(m[1]));
  paths.push(...(text.match(PATH_REF) ?? []));
  const found = new Set();
  for (const path of paths) {
    const segs = path.replace(/^::/, "").split("::");
    let base;
    if (segs[0] === "navori_core" || (current !== null && segs[0] === "crate")) base = [];
    else if (current === null) continue;
    else if (segs[0] === "self" || segs[0] === "super") {
      base = current === "" ? [] : current.split("::");
      while (segs[0] === "super") {
        base.pop();
        segs.shift();
      }
      if (segs[0] !== "self") segs.unshift("self");
    } else if (modules.has(current === "" ? segs[0] : `${current}::${segs[0]}`)) {
      base = current === "" ? [] : current.split("::");
      segs.unshift("self");
    } else continue;
    const tail = segs.slice(1);
    for (let n = tail.length; n >= 0; n--) {
      const candidate = [...base, ...tail.slice(0, n)].join("::");
      if (modules.has(candidate)) {
        found.add(candidate);
        break;
      }
    }
  }
  return found;
}

/**
 * Decides the oracle targets for a change. Pure: the caller reads the files.
 * @param {{ changes: string[], coreSources: Record<string, string>, tests: Record<string, string> }} input
 *   `coreSources` keyed by path relative to `crates/navori-core/src`; `tests` by target name.
 * @returns {{ full: boolean, reason: string, tests: string[] }}
 */
export function planOracle({ changes, coreSources, tests }) {
  const fullBy = changes.find((p) => FULL_SUITE.test(p));
  if (fullBy !== undefined) return { full: true, reason: fullBy, tests: [] };

  const modules = new Map(Object.keys(coreSources).map((rel) => [modulePath(rel), rel]));
  const known = new Set(modules.keys());
  const dependents = new Map([...known].map((m) => [m, new Set()]));
  for (const [mod, rel] of modules) {
    for (const ref of referencedModules(coreSources[rel], mod, known)) {
      if (ref !== mod) dependents.get(ref)?.add(mod);
    }
  }

  const selected = new Set();
  const seeds = [];
  let binary = false;
  for (const path of changes) {
    const own = path.match(/^crates\/navori-oracle-tests\/tests\/([^/]+)\.(rs|proptest-regressions)$/);
    if (own) {
      if (Object.hasOwn(tests, own[1])) selected.add(own[1]);
      continue;
    }
    if (BINARY_SOURCE.test(path)) binary = true;
    if (path.startsWith(`${CORE_SRC}/`) && path.endsWith(".rs")) {
      seeds.push(modulePath(path.slice(CORE_SRC.length + 1)));
    } else if (ASSET.test(path)) {
      for (const [mod, rel] of modules) if (/\bassets::/.test(coreSources[rel])) seeds.push(mod);
    }
  }

  const reached = new Set();
  let frontier = seeds.filter((m) => known.has(m));
  for (let depth = 0; depth <= DEPENDENT_DEPTH && frontier.length > 0; depth++) {
    const next = [];
    for (const mod of frontier) {
      if (reached.has(mod)) continue;
      reached.add(mod);
      next.push(...(dependents.get(mod) ?? []));
    }
    frontier = next;
  }
  // Tests also read data files at run time (`divergences.json`, golden `.snap` files): a changed
  // non-Rust file selects every test that names it.
  const dataNames = changes
    .filter((p) => !p.endsWith(".rs"))
    .map((p) => p.slice(p.lastIndexOf("/") + 1));
  for (const [name, text] of Object.entries(tests)) {
    if (binary && BINARY_TEST.test(text)) selected.add(name);
    if (dataNames.some((file) => text.includes(file))) selected.add(name);
    for (const ref of referencedModules(text, null, known)) if (reached.has(ref)) selected.add(name);
  }
  return { full: false, reason: "", tests: [...selected].sort() };
}

/** @param {string[]} args */
function git(args) {
  const r = spawnSync("git", args, { cwd: REPO_ROOT, encoding: "utf8" });
  if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr.trim()}`);
  return r.stdout.split("\n").filter(Boolean);
}

/** @param {string} dir @returns {string[]} every file under `dir`, relative to it */
function walk(dir) {
  return readdirSync(dir).flatMap((name) => {
    const full = join(dir, name);
    return statSync(full).isDirectory()
      ? walk(full).map((p) => `${name}/${p}`)
      : [name];
  });
}

/**
 * @param {string[]} argv
 * @returns {{ base: string, files: string[] | undefined, json: boolean, run: boolean }}
 */
export function parseOracleArgs(argv) {
  const options = { base: "origin/dev", files: undefined, json: false, run: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--json") options.json = true;
    else if (arg === "--run") options.run = true;
    else if (arg === "--base") options.base = argv[++i] ?? "";
    else if (arg.startsWith("--base=")) options.base = arg.slice("--base=".length);
    else if (arg.startsWith("-")) throw new Error(`oracle:affected: unknown option ${arg}`);
    else (options.files ??= []).push(arg);
  }
  if (options.base === "") throw new Error("oracle:affected: --base needs a ref");
  return options;
}

/**
 * The cargo arguments that run a plan.
 * @param {ReturnType<typeof planOracle>} plan
 * @returns {string[]}
 */
export function cargoArgs(plan) {
  return ["test", "-p", "navori-oracle-tests", ...(plan.full ? [] : plan.tests.flatMap((t) => ["--test", t]))];
}

function main() {
  const options = parseOracleArgs(process.argv.slice(2));
  const changes =
    options.files ??
    [
      ...new Set([
        ...git(["diff", "--name-only", `${git(["merge-base", "HEAD", options.base])[0]}`]),
        ...git(["ls-files", "--others", "--exclude-standard"]),
      ]),
    ];
  const coreRoot = join(REPO_ROOT, CORE_SRC);
  const coreSources = Object.fromEntries(
    walk(coreRoot)
      .filter((p) => p.endsWith(".rs"))
      .map((p) => [p, readFileSync(join(coreRoot, p), "utf8")]),
  );
  const testsRoot = join(REPO_ROOT, TESTS_DIR);
  const tests = Object.fromEntries(
    readdirSync(testsRoot)
      .filter((n) => n.endsWith(".rs"))
      .map((n) => [n.slice(0, -3), readFileSync(join(testsRoot, n), "utf8")]),
  );
  const plan = planOracle({ changes, coreSources, tests });
  if (options.json) {
    process.stdout.write(`${JSON.stringify(plan)}\n`);
    return 0;
  }
  if (!plan.full && plan.tests.length === 0) {
    process.stdout.write("oracle:affected: no affected oracle tests\n");
    return 0;
  }
  const why = plan.full ? `whole crate (${plan.reason})` : `${plan.tests.length} target(s)`;
  process.stdout.write(`oracle:affected: ${why} — subset for iteration, not a gate\n`);
  process.stdout.write(`cargo ${cargoArgs(plan).join(" ")}\n`);
  if (!options.run) return 0;
  if (!existsSync(join(REPO_ROOT, "target", "frozen-ts")) && !process.env.NAVORI_FROZEN_TS) {
    process.stderr.write("oracle:affected: run `bun run frozen-ts` first\n");
    return 1;
  }
  return spawnSync("cargo", cargoArgs(plan), { cwd: REPO_ROOT, stdio: "inherit" }).status ?? 1;
}

if (isMain(import.meta.url)) {
  exitOnHelp(
    process.argv.slice(2),
    "usage: node scripts/js/oracle-affected.mjs [--base <ref>] [--json] [--run] [files...]\n  prints the navori-oracle-tests targets a change can reach (default: diff vs merge-base with origin/dev plus untracked files)\n  --run      run them with cargo in the foreground\n  --json     print the plan as JSON",
  );
  try {
    process.exitCode = main();
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  }
}
