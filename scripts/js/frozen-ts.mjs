#!/usr/bin/env node
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  CEILINGS_SOURCE,
  parseCeilingTable,
  parseComputedTable,
} from "../../packages/cli/scripts/doc-budgets.ts";
import { workspaceVersion } from "./dist-assemble.mjs";
import { isMain } from "./is-main.mjs";
import { exitOnHelp } from "./script-help.mjs";

/**
 * Frozen TS: the reference every differential check compares Rust against.
 *
 * The TS code is the one at the commit pinned in `packaging/legacy.json` (`{ commit, purpose }`:
 * the oracle's reference, the last TS release; nothing ships it any more), extracted from git into
 * `target/frozen-ts/<commit>/` and built once. The DATA both sides embed (`packages/core/core-assets`, `packages/plugins/*`,
 * `crates/ported.json`) is overlaid from the working tree on every run, so the frozen code sees
 * exactly what the Rust binary embeds (`crates/navori-core/build.rs`) and an asset edit after the
 * pin is not a divergence. Deleting TS under `packages/cli/src` in dev never changes the reference.
 * The word ceilings are data too: the pin carries its own copy, which gets the values of the Rust
 * tables in `doc_budget.rs` (#2207).
 *
 * The one exception to "the code of the pin" is the declared patch
 * (`scripts/js/rust-oracle/frozen-ts.patch`, declared in `frozen-ts-patch.json`): a closed list of
 * files, applied on the extracted pin before the build, for a retirement dev made after the pin that
 * the reference must follow (`audit`). It expires when the pin moves, a patch that does not apply
 * fails the preparation, and its hash is part of the `.ready` stamp.
 */

const HERE = dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = resolve(HERE, "..", "..");
export const FROZEN_DIR = join(REPO_ROOT, "target", "frozen-ts");
const LEGACY_PIN = join(REPO_ROOT, "packaging", "legacy.json");
const SHA = /^[0-9a-f]{40}$/;
/** The declared patch of the reference, relative to a repo root. */
export const PATCH_FILE = join("scripts", "js", "rust-oracle", "frozen-ts.patch");
export const PATCH_DECLARATION = join("scripts", "js", "rust-oracle", "frozen-ts-patch.json");

/**
 * The tag the owner keeps on the reference commit so it survives a force-push or a branch deletion.
 * It is optional for the build: {@link ensureCommit} fetches it when it exists and falls back to the
 * commit itself, which stays reachable from `dev` while history is merged, never squashed.
 */
export const ORACLE_REF_TAG = "oracle-ref/0.13.1";

/** Entry point a commit must carry to count as a TS tree (same test as `legacySource`). */
const TS_ENTRY = join("packages", "cli", "src", "index.ts");

/**
 * The pinned commit of `packaging/legacy.json`.
 * @param {string} [path]
 * @returns {string}
 */
export function readPin(path = LEGACY_PIN) {
  const { commit } = JSON.parse(readFileSync(path, "utf8"));
  if (typeof commit !== "string" || !SHA.test(commit)) throw new Error(`${path}: "commit" is not a 40-hex sha`);
  return commit;
}

/**
 * Overlay inputs, relative to a repo root: the roots `build.rs` embeds plus the hook manifest.
 * `packages/plugins/*` is one root per directory, as in `build.rs`.
 * @param {string} repo
 * @returns {string[]}
 */
export function overlayRoots(repo) {
  const plugins = join(repo, "packages", "plugins");
  const dirs = readdirSync(plugins, { withFileTypes: true })
    .filter((e) => e.isDirectory())
    .map((e) => join("packages", "plugins", e.name))
    .sort();
  return [join("packages", "core", "core-assets"), ...dirs, join("crates", "ported.json")];
}

/** Dirs a `cpSync` of an overlay root never carries (machine-local installs, not data). */
const skipInstalled = (src) => !src.split("/").includes("node_modules");

/**
 * @param {string} dir
 * @param {string[]} out
 * @returns {string[]}
 */
function listFiles(dir, out = []) {
  for (const e of readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const p = join(dir, e.name);
    if (e.name === "node_modules") continue;
    if (e.isDirectory()) listFiles(p, out);
    else if (e.isFile()) out.push(p);
  }
  return out;
}

/**
 * sha256 over the path and bytes of every overlay input under `repo`.
 * @param {string} repo
 * @returns {string}
 */
export function overlayHash(repo) {
  const h = createHash("sha256");
  for (const root of overlayRoots(repo)) {
    const abs = join(repo, root);
    const files = statSync(abs).isDirectory() ? listFiles(abs) : [abs];
    for (const f of files) {
      h.update(`${relative(repo, f)}\0`);
      h.update(readFileSync(f));
      h.update("\0");
    }
  }
  return h.digest("hex");
}

/** The paths the overlay touches, as git sees them (a plugin added after the pin is under the dir). */
const RESET_ROOTS = ["packages/core/core-assets", "packages/plugins", "crates/ported.json"];

/**
 * Prefix of the `.overlay` stamp of an overlay applied over a pin reset. A bare-hash stamp was
 * written without the reset (by the code before #1894, or by `overlay` without `commit`) and may
 * hide assets dev retired, so it never matches and the next apply with `commit` resets once.
 */
const RESET_STAMP = "overlay-v2";

/**
 * Restores the overlay roots of `root` to their state at `commit`: removes them and extracts the
 * pin's own copy (a root the pin lacks stays absent).
 * @param {string} root frozen tree
 * @param {string} commit
 * @param {string} repo git repo holding `commit`
 */
function resetToPin(root, commit, repo) {
  ensureCommit(commit, repo);
  const inPin = [];
  for (const rel of RESET_ROOTS) {
    rmSync(join(root, rel), { recursive: true, force: true });
    if (git(["cat-file", "-e", `${commit}:${rel}`], repo).status === 0) inPin.push(rel);
  }
  if (inPin.length === 0) return;
  // Through a file, not a shell pipe: each step's own exit status is checked, and no argument is
  // ever parsed by a shell.
  const tarball = join(root, ".overlay-reset.tar");
  try {
    const archive = spawnSync("git", ["archive", `--output=${tarball}`, commit, "--", ...inPin], {
      cwd: repo,
      stdio: "inherit",
    });
    if (archive.status !== 0) throw new Error(`git archive ${commit} (overlay roots) failed`);
    const extract = spawnSync("tar", ["-x", "-f", tarball, "-C", root], { stdio: "inherit" });
    if (extract.status !== 0) throw new Error(`extracting the overlay roots of ${commit} failed`);
  } finally {
    rmSync(tarball, { force: true });
  }
}

/**
 * Overlays the data of `repo` onto the frozen tree `root` and re-runs the frozen `copy-assets.mjs`
 * so `dist/assets` matches. A no-op when the overlay hash is unchanged. With `commit`, the roots
 * are first restored from the pin: an asset added after the pin and retired in dev does not linger
 * in a reused (or CI-cached) tree, while a pin asset dev retired stays (the frozen render still
 * lists it and would hit ENOENT without it). Without `commit` it only adds or replaces.
 * @param {string} root frozen tree
 * @param {string} [repo]
 * @param {string} [commit] the pinned commit the tree was built from
 * @returns {boolean} whether the overlay was (re)applied
 */
export function overlay(root, repo = REPO_ROOT, commit = undefined) {
  const stampPath = join(root, ".overlay");
  const hash = commit ? `${RESET_STAMP} ${overlayHash(repo)}` : overlayHash(repo);
  if (existsSync(stampPath) && readFileSync(stampPath, "utf8") === hash) return false;
  if (commit) resetToPin(root, commit, repo);
  mkdirSync(join(root, "packages", "plugins"), { recursive: true });
  for (const rel of overlayRoots(repo)) {
    cpSync(join(repo, rel), join(root, rel), { recursive: true, filter: skipInstalled });
  }
  // The frozen build copies the plugins once; the overlay replaced them, so refresh dist/assets.
  run("node", ["scripts/copy-assets.mjs"], join(root, "packages", "cli"), true);
  writeFileSync(stampPath, hash);
  return true;
}

/** The module of the pin that holds its own copy of the word ceilings, relative to a repo root. */
export const FROZEN_BUDGETS = "packages/cli/src/lib/assets/doc-budgets.ts";
const FROZEN_COMPUTED_RE = /^(export const COMPUTED_BLOCK_FORMULAS: [^=]+= )\{[\s\S]*?^\};/m;
const FROZEN_STATIC_RE =
  /^(export function managedBlockCeilings\(\): Record<string, number> )\{[\s\S]*?^\}/m;

/**
 * The pin's budgets module with the ceilings of the Rust tables instead of its own. Only the values
 * change: the frozen code still adds them up, compares them and reports them.
 * @param {string} pinned source of {@link FROZEN_BUDGETS} at the pin
 * @param {string} rust source of `CEILINGS_SOURCE`
 * @returns {string}
 * @throws {Error} when either side does not have the expected shape
 */
export function withCeilings(pinned, rust) {
  for (const re of [FROZEN_COMPUTED_RE, FROZEN_STATIC_RE]) {
    if (!re.test(pinned)) throw new Error(`${FROZEN_BUDGETS} of the pin does not match ${re}`);
  }
  const computed = JSON.stringify(parseComputedTable(rust));
  const ceilings = JSON.stringify(parseCeilingTable(rust));
  return pinned
    .replace(FROZEN_COMPUTED_RE, (_, head) => `${head}${computed};`)
    .replace(FROZEN_STATIC_RE, (_, head) => `${head}{\n  return ${ceilings};\n}`);
}

/**
 * Gives the frozen tree the ceilings of `repo` and rebuilds its `dist`, which bundles them. A no-op
 * when they did not change. A repo without the Rust tables (tests) keeps the tree as extracted.
 * @param {string} root frozen tree
 * @param {string} repo
 * @param {string} commit the pinned commit the tree was built from
 */
function overlayCeilings(root, repo, commit) {
  const rust = join(repo, CEILINGS_SOURCE);
  if (!existsSync(rust)) return;
  // From git, not from the tree, whose copy may already carry earlier ceilings.
  ensureCommit(commit, repo);
  const pinned = git(["show", `${commit}:${FROZEN_BUDGETS}`], repo);
  if (pinned.status !== 0) throw new Error(`commit ${commit} has no ${FROZEN_BUDGETS}`);
  const text = withCeilings(pinned.stdout, readFileSync(rust, "utf8"));
  const stampPath = join(root, ".ceilings");
  const hash = createHash("sha256").update(text).digest("hex");
  if (existsSync(stampPath) && readFileSync(stampPath, "utf8") === hash) return;
  // No stamp while the tree changes: a build that fails is redone, even if the ceilings go back to
  // the values of the last stamp.
  rmSync(stampPath, { force: true });
  writeFileSync(join(root, FROZEN_BUDGETS), text);
  run("bun", ["run", "build"], join(root, "packages", "cli"), true);
  writeFileSync(stampPath, hash);
}

/**
 * @param {string} cmd
 * @param {string[]} args
 * @param {string} cwd
 * @param {boolean} [quiet] send the child's stdout to stderr so `--env` output stays clean
 * @returns {string}
 */
function run(cmd, args, cwd, quiet = false) {
  const r = spawnSync(cmd, args, { cwd, encoding: "utf8", stdio: ["ignore", quiet ? 2 : "inherit", "inherit"] });
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(" ")} failed (exit ${r.status}) in ${cwd}`);
  return r.stdout ?? "";
}

/**
 * @param {string[]} args
 * @param {string} cwd
 * @returns {{ status: number | null, stdout: string }}
 */
function git(args, cwd) {
  const r = spawnSync("git", args, { cwd, encoding: "utf8" });
  return { status: r.status, stdout: r.stdout ?? "" };
}

/**
 * Makes sure the object of `commit` is in the local repo. If not, it tries the tag
 * {@link ORACLE_REF_TAG} from `origin` (best effort: the owner may not have created it yet), then
 * the commit itself, one commit deep, so a shallow checkout needs no `fetch-depth: 0`.
 * @param {string} commit
 * @param {string} repo
 * @throws {Error} naming the tag when the object is in neither place
 */
function ensureCommit(commit, repo) {
  const has = () => git(["cat-file", "-e", `${commit}^{commit}`], repo).status === 0;
  if (has()) return;
  process.stderr.write(`frozen-ts: fetching ${ORACLE_REF_TAG} or ${commit}\n`);
  const tagRef = `refs/tags/${ORACLE_REF_TAG}`;
  git(["fetch", "--no-tags", "--depth=1", "origin", `${tagRef}:${tagRef}`], repo);
  if (has()) return;
  git(["fetch", "--no-tags", "--depth=1", "origin", commit], repo);
  if (!has()) {
    throw new Error(
      `commit ${commit} is not available: origin has neither the tag ${ORACLE_REF_TAG} nor the commit (a force-push or a deleted branch dropped it); ask the owner to push the tag ${ORACLE_REF_TAG} on it, or fetch the full history`,
    );
  }
}

/**
 * @typedef {{ pin: string, introducedBy: string, reason: string, files: string[] }} PatchDeclaration
 */

/**
 * The files a git patch touches, from its `diff --git a/<path> b/<path>` headers, sorted.
 * @param {string} text
 * @returns {string[]}
 */
export function patchedFiles(text) {
  const files = new Set();
  for (const m of text.matchAll(/^diff --git a\/(\S+) b\/(\S+)$/gm)) {
    files.add(m[1]);
    files.add(m[2]);
  }
  return [...files].sort();
}

/**
 * Violations of a patch declaration: expired (declared for another pin), no reason or origin, a
 * file list that is not a sorted closed list under `packages/cli/src`, or a patch touching a file the
 * list does not name (or the other way round).
 * @param {PatchDeclaration} decl
 * @param {{ pin: string, patch: string }} ctx
 * @returns {string[]}
 */
export function validatePatch(decl, { pin, patch }) {
  const errors = [];
  if (decl.pin !== pin) {
    errors.push(`${PATCH_DECLARATION}: declared for ${decl.pin}, the pin is ${pin}: the patch expired, drop it or redo it on the new pin`);
  }
  for (const key of ["introducedBy", "reason"]) {
    if (typeof decl[key] !== "string" || decl[key].trim() === "") errors.push(`${PATCH_DECLARATION}: "${key}" is empty`);
  }
  const files = Array.isArray(decl.files) ? decl.files : [];
  if (files.length === 0) errors.push(`${PATCH_DECLARATION}: "files" is empty`);
  if (files.join("\n") !== [...new Set(files)].sort().join("\n")) errors.push(`${PATCH_DECLARATION}: "files" is not sorted and unique`);
  for (const f of files) {
    if (!f.startsWith("packages/cli/src/") || f.includes("..")) errors.push(`${PATCH_DECLARATION}: ${f} is outside packages/cli/src`);
  }
  const touched = patchedFiles(patch);
  for (const f of touched) if (!files.includes(f)) errors.push(`${PATCH_FILE}: touches ${f}, which "files" does not declare`);
  for (const f of files) if (!touched.includes(f)) errors.push(`${PATCH_DECLARATION}: declares ${f}, which the patch does not touch`);
  return errors;
}

/**
 * The declared patch of `repo`, or null when it declares none.
 * @param {string} repo
 * @returns {{ decl: PatchDeclaration, patch: string, hash: string } | null}
 */
export function readPatch(repo) {
  const declPath = join(repo, PATCH_DECLARATION);
  if (!existsSync(declPath)) return null;
  const patch = readFileSync(join(repo, PATCH_FILE), "utf8");
  const decl = JSON.parse(readFileSync(declPath, "utf8"));
  return { decl, patch, hash: createHash("sha256").update(patch).digest("hex") };
}

/**
 * The patch that applies to `commit`: none when the repo declares none or `commit` is neither its
 * pin nor the declared one (an explicit `--commit`). Throws on an invalid or expired declaration.
 * @param {string} repo
 * @param {string} commit
 */
function patchFor(repo, commit) {
  const declared = readPatch(repo);
  if (!declared) return null;
  const pinFile = join(repo, "packaging", "legacy.json");
  const pin = existsSync(pinFile) ? readPin(pinFile) : declared.decl.pin;
  if (commit !== pin && commit !== declared.decl.pin) return null;
  const errors = validatePatch(declared.decl, { pin, patch: declared.patch });
  if (errors.length > 0) throw new Error(errors.join("\n"));
  return declared;
}

/**
 * Applies the declared patch to the extracted tree; fails when it does not apply cleanly. Git does
 * not look above the tree, so a tree inside this repo (`target/`) is patched as a plain directory.
 * @param {string} root
 * @param {string} patch
 */
export function applyPatch(root, patch) {
  const file = join(root, ".frozen-ts.patch");
  writeFileSync(file, patch);
  try {
    const env = { ...process.env, GIT_CEILING_DIRECTORIES: dirname(root) };
    for (const args of [["apply", "--check", file], ["apply", file]]) {
      const r = spawnSync("git", args, { cwd: root, env, encoding: "utf8" });
      if (r.status !== 0) throw new Error(`${PATCH_FILE} does not apply to the frozen tree: ${(r.stderr ?? "").trim()}`);
    }
  } finally {
    rmSync(file, { force: true });
  }
}

/**
 * The build identity a stamp records: a different bun or node major, or a different declared
 * patch, rebuilds the tree.
 * @param {string} commit
 * @param {string | null} [patchHash]
 */
function currentStamp(commit, patchHash = null) {
  const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
  if (bun.status !== 0) throw new Error("bun is required to build the frozen TS tree");
  const stamp = { commit, bunVersion: bun.stdout.trim(), nodeMajor: Number(process.versions.node.split(".")[0]) };
  return patchHash ? { ...stamp, patch: patchHash } : stamp;
}

/**
 * Gives the frozen tree the workspace version (`Cargo.toml` `[workspace.package]`, what the binary
 * stamps and answers to `--version`): a release bumps the version after the pin, so the extracted
 * `packages/cli/package.json` would still say the old one and the oracle would compare two versions.
 * A repo without a `Cargo.toml` (tests) keeps the tree as extracted.
 * @param {string} root frozen tree
 * @param {string} repo repo holding `Cargo.toml`
 */
function stampWorkspaceVersion(root, repo) {
  if (!existsSync(join(repo, "Cargo.toml"))) return;
  const version = workspaceVersion(repo);
  const manifest = join(root, "packages", "cli", "package.json");
  const parsed = JSON.parse(readFileSync(manifest, "utf8"));
  if (parsed.version === version) return;
  parsed.version = version;
  writeFileSync(manifest, `${JSON.stringify(parsed, null, 2)}\n`);
}

/**
 * Prepares `target/frozen-ts/<commit>/`: extract, apply the declared patch, install, build (only
 * when the `.ready` stamp is missing or different), then overlay the current data.
 * @param {{ commit?: string, dir?: string, repo?: string }} [opts] `dir` and `repo` override the cache
 *   parent and the git/data repo (tests)
 * @returns {{ root: string, commit: string, cli: string, src: string, version: string, built: boolean }}
 */
export function prepare(opts = {}) {
  const repo = opts.repo ?? REPO_ROOT;
  const commit = opts.commit ?? readPin(join(repo, "packaging", "legacy.json"));
  if (!SHA.test(commit)) throw new Error(`"${commit}" is not a 40-hex sha`);
  const root = join(opts.dir ?? FROZEN_DIR, commit);
  const patch = patchFor(repo, commit);
  const stamp = currentStamp(commit, patch?.hash);
  const stampPath = join(root, ".ready");
  let built = false;
  const ready = existsSync(stampPath) && readFileSync(stampPath, "utf8") === `${JSON.stringify(stamp)}\n`;
  if (!ready) {
    ensureCommit(commit, repo);
    if (git(["cat-file", "-e", `${commit}:${TS_ENTRY.split("\\").join("/")}`], repo).status !== 0) {
      throw new Error(`commit ${commit} has no ${TS_ENTRY}: it is not a TS tree`);
    }
    rmSync(root, { recursive: true, force: true });
    mkdirSync(root, { recursive: true });
    const archive = spawnSync("sh", ["-c", `git archive ${commit} | tar -x -C "${root}"`], { cwd: repo, stdio: "inherit" });
    if (archive.status !== 0) throw new Error(`git archive ${commit} failed`);
    if (patch) applyPatch(root, patch.patch);
    // --ignore-scripts: no hooks:install into a shared .git (same recipe as `dist-assemble legacy`).
    run("bun", ["install", "--frozen-lockfile", "--ignore-scripts"], root, true);
    run("bun", ["run", "build"], join(root, "packages", "cli"), true);
    writeFileSync(stampPath, `${JSON.stringify(stamp)}\n`);
    built = true;
  }
  overlay(root, repo, commit);
  overlayCeilings(root, repo, commit);
  stampWorkspaceVersion(root, repo);
  const version = JSON.parse(readFileSync(join(root, "packages", "cli", "package.json"), "utf8")).version;
  return {
    root,
    commit,
    cli: join(root, "packages", "cli", "dist", "index.js"),
    src: join(root, "packages", "cli", "src"),
    version,
    built,
  };
}

/**
 * Where an already prepared tree lives: `$NAVORI_FROZEN_TS`, else the pin's cache dir.
 * @param {NodeJS.ProcessEnv} [env]
 * @returns {string}
 */
export function frozenRoot(env = process.env) {
  return env.NAVORI_FROZEN_TS || join(FROZEN_DIR, readPin());
}

/**
 * `--env` output: the two variables the Rust tests and the oracle read.
 * @param {{ root: string, cli: string }} result
 * @returns {string}
 */
export function formatEnv(result) {
  return `NAVORI_FROZEN_TS=${result.root}\nNAVORI_TS_CLI=${result.cli}\n`;
}

/**
 * Prepares the frozen tree for a gate step and returns the env its children read. Shared by
 * `check:post-cutover` and `test:assets`, so both fail at once, with the same message, instead of
 * mid-suite on a missing tree.
 * @param {() => { root: string, cli: string }} [prepareFn] injectable for tests
 * @returns {{ NAVORI_FROZEN_TS: string, NAVORI_TS_CLI: string }}
 */
export function frozenStepEnv(prepareFn = prepare) {
  const { root, cli } = prepareFn();
  return { NAVORI_FROZEN_TS: root, NAVORI_TS_CLI: cli };
}

const USAGE = `usage: node scripts/js/frozen-ts.mjs [--commit <sha>] [--env]
  Prepares target/frozen-ts/<commit>/ (default: the pin of packaging/legacy.json): the TS of that
  commit, patched with scripts/js/rust-oracle/frozen-ts.patch when declared for it, built, with the
  current assets, crates/ported.json and word ceilings overlaid.
  --env   print NAVORI_FROZEN_TS and NAVORI_TS_CLI as KEY=VALUE lines (for $GITHUB_ENV / eval)
  Default output: JSON { root, commit, cli, src, version }.`;

if (isMain(import.meta.url)) {
  const argv = process.argv.slice(2);
  exitOnHelp(argv, USAGE);
  try {
    const at = argv.indexOf("--commit");
    const result = prepare({ commit: at === -1 ? undefined : argv[at + 1] });
    if (argv.includes("--env")) {
      process.stdout.write(formatEnv(result));
    } else {
      const { built: _built, ...info } = result;
      process.stdout.write(`${JSON.stringify(info, null, 2)}\n`);
    }
  } catch (err) {
    process.stderr.write(`frozen-ts: ${err instanceof Error ? err.message : String(err)}\n`);
    process.exitCode = 1;
  }
}
