#!/usr/bin/env node
/**
 * Legacy-cut M3 - isolated, read-only replay of real repos against `navori-rust`.
 *
 * Usage (from the navori-harness checkout, after `cargo build -p navori-cli`):
 *
 *   node scripts/js/legacy-cut-replay.mjs <repo> [<repo>...] [--bin <path-to-navori-rust>] [--out <report.json>]
 *
 * - `--bin` defaults to `$CARGO_TARGET_DIR/debug/navori-rust` (`target/debug/navori-rust` in this
 *   checkout). Build it first; this script never builds.
 * - `--out` defaults to `<os tmpdir>/legacy-cut-replay-<timestamp>.json`. Stdout gets only that
 *   path and a one-line summary; the per-(repo, command) JSON report goes to the file.
 *
 * What it does, per repo (the original is never run in, only read):
 * 1. Hashes the original tree, copies it with `cp -RP` into a fresh temp dir outside any repo, and
 *    aborts that repo if any symlink in the copy resolves outside the copy.
 * 2. Runs the read-only verbs in the copy with `HOME`, `XDG_*` and `NAVORI_*` pointing at throwaway
 *    dirs (no `~/.navori`, no registry, a dead registry URL, git without user/global config).
 *    `NAVORI_TS_CLI` is a decoy that exits 97, so a delegation to the TS shows as `delegated`.
 *    Never runs update, sync --apply, add, remove or render --apply.
 * 3. Parses the cause id out of a 69 (nothing written) or 72 (may have written) exit.
 * 4. Hashes the original tree again; a mismatch is reported and fails the run (exit 1).
 *
 * Report entry: { repo, command, exit, delegated, causeId }. Exit 0 when every repo was replayed,
 * its tree is unchanged and no command delegated or exited 72; 1 otherwise; 2 on bad usage.
 */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { isMain } from "./is-main.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, "..", "..");
const DECOY_EXIT = 97;
const TIMEOUT_MS = 120_000;

/**
 * The read-only verbs, each as argv. Nothing here writes into a repo (no `--apply`, no update,
 * add, remove); a verb that does would show as a tree change in the copy and fail the run.
 * @type {ReadonlyArray<readonly string[]>}
 */
export const READ_ONLY_COMMANDS = [
  ["render"],
  ["sync"],
  ["status"],
  ["doctor"],
  ["doctor", "--json"],
  ["spec", "check"],
  ["plan", "classify", "replay probe request"],
  ["plan", "check"],
  ["handoff", "check"],
  ["autonomy", "status"],
  ["gate", "foreign"],
  ["dominio", "list"],
  ["migrations", "list"],
  ["backup", "list"],
];

/**
 * Parses argv.
 * @param {readonly string[]} argv arguments after the script path.
 * @returns {{ repos: string[], bin: string, out: string } | { error: string }}
 */
export function parseArgs(argv) {
  const repos = [];
  let bin = join(process.env.CARGO_TARGET_DIR ?? join(REPO_ROOT, "target"), "debug", "navori-rust");
  let out = join(
    tmpdir(),
    `legacy-cut-replay-${new Date().toISOString().replace(/[:.]/g, "-")}.json`,
  );
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--bin" || arg === "--out") {
      const value = argv[i + 1];
      if (value === undefined) return { error: `${arg} needs a value` };
      if (arg === "--bin") bin = resolve(value);
      else out = resolve(value);
      i += 1;
    } else if (arg.startsWith("-")) {
      return { error: `unknown option ${arg}` };
    } else {
      repos.push(resolve(arg));
    }
  }
  if (repos.length === 0) return { error: "give at least one repo path" };
  return { repos, bin, out };
}

/**
 * A digest of a tree: every entry's relative path, kind, mode, and content or link target.
 * Symlinks are hashed by target, never followed.
 * @param {string} root
 * @returns {string}
 */
export function hashTree(root) {
  const hash = createHash("sha256");
  /** @param {string} dir */
  const walk = (dir) => {
    for (const name of readdirSync(dir).sort()) {
      const path = join(dir, name);
      const rel = relative(root, path);
      const stat = lstatSync(path);
      if (stat.isSymbolicLink()) {
        hash.update(`L ${rel} ${readlinkSync(path)}\n`);
      } else if (stat.isDirectory()) {
        hash.update(`D ${rel} ${stat.mode & 0o7777}\n`);
        walk(path);
      } else if (stat.isFile()) {
        hash.update(
          `F ${rel} ${stat.mode & 0o7777} ${createHash("sha256").update(readFileSync(path)).digest("hex")}\n`,
        );
      } else {
        hash.update(`O ${rel}\n`);
      }
    }
  };
  walk(root);
  return hash.digest("hex");
}

/**
 * Symlinks under `root` whose target resolves outside `root`.
 * @param {string} root a real path.
 * @returns {string[]} relative paths of the escaping links.
 */
export function escapingSymlinks(root) {
  const escaping = [];
  /** @param {string} dir */
  const walk = (dir) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name);
      const stat = lstatSync(path);
      if (stat.isSymbolicLink()) {
        const target = readlinkSync(path);
        const resolved = resolve(dirname(path), target);
        const rel = relative(root, resolved);
        if (isAbsolute(target) ? rel.startsWith("..") || isAbsolute(rel) : rel.startsWith("..")) {
          escaping.push(relative(root, path));
        }
      } else if (stat.isDirectory()) {
        walk(path);
      }
    }
  };
  walk(root);
  return escaping;
}

/**
 * The cause id in a 69/72 stderr: the first `(kebab-id)` on a `navori:` line.
 * @param {string} stderr
 * @returns {string | null}
 */
export function parseCauseId(stderr) {
  for (const line of stderr.split("\n")) {
    if (!line.startsWith("navori:")) continue;
    const found = /\(([a-z0-9]+(?:-[a-z0-9]+)*)\)/.exec(line);
    if (found) return found[1];
  }
  return null;
}

/**
 * Replays one repo.
 * @param {string} repo absolute path of the original.
 * @param {string} bin the navori-rust binary.
 * @returns {{ repo: string, aborted?: string, treeUnchanged?: boolean, results: Array<{ repo: string, command: string, exit: number | null, delegated: boolean, causeId: string | null }> }}
 */
export function replayRepo(repo, bin) {
  if (!existsSync(repo) || !lstatSync(repo).isDirectory()) {
    return { repo, aborted: "not a directory", results: [] };
  }
  const before = hashTree(repo);
  const scratch = realpathSync(mkdtempSync(join(tmpdir(), "legacy-cut-replay-")));
  try {
    const copy = join(scratch, "repo");
    const copied = spawnSync("cp", ["-RP", repo, copy], { encoding: "utf8" });
    if (copied.status !== 0)
      return { repo, aborted: `cp -RP failed: ${copied.stderr.trim()}`, results: [] };
    const escaping = escapingSymlinks(copy);
    if (escaping.length > 0) {
      return {
        repo,
        aborted: `symlinks resolve outside the copy: ${escaping.slice(0, 5).join(", ")}`,
        results: [],
      };
    }
    const decoy = join(scratch, "decoy-ts");
    writeFileSync(
      decoy,
      `#!/bin/sh\necho "legacy-cut-replay decoy: the TS was reached" >&2\nexit ${DECOY_EXIT}\n`,
    );
    chmodSync(decoy, 0o755);
    const home = join(scratch, "home");
    const dirs = ["home", "xdg-config", "xdg-data", "xdg-state", "xdg-cache", "backups", "audits"];
    for (const dir of dirs) mkdirSync(join(scratch, dir));
    /** @type {Record<string, string>} */
    const env = {
      PATH: process.env.PATH ?? "/usr/bin:/bin",
      HOME: home,
      XDG_CONFIG_HOME: join(scratch, "xdg-config"),
      XDG_DATA_HOME: join(scratch, "xdg-data"),
      XDG_STATE_HOME: join(scratch, "xdg-state"),
      XDG_CACHE_HOME: join(scratch, "xdg-cache"),
      NAVORI_BACKUP_ROOT: join(scratch, "backups"),
      NAVORI_AUDITS_ROOT: join(scratch, "audits"),
      NAVORI_NO_UPDATE_NOTIFIER: "1",
      NAVORI_NPM_REGISTRY: "http://127.0.0.1:9",
      NAVORI_TS_CLI: decoy,
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_CONFIG_SYSTEM: "/dev/null",
      GIT_CONFIG_NOSYSTEM: "1",
    };
    const results = [];
    for (const argv of READ_ONLY_COMMANDS) {
      const run = spawnSync(bin, argv, {
        cwd: copy,
        env,
        encoding: "utf8",
        input: "",
        timeout: TIMEOUT_MS,
      });
      const stderr = run.stderr ?? "";
      const delegated = run.status === DECOY_EXIT || stderr.includes("decoy: the TS was reached");
      results.push({
        repo,
        command: ["navori", ...argv].join(" "),
        exit: run.status,
        delegated,
        causeId: run.status === 69 || run.status === 72 ? parseCauseId(stderr) : null,
      });
    }
    return { repo, treeUnchanged: hashTree(repo) === before, results };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

/**
 * Entry point.
 * @param {readonly string[]} argv
 * @returns {number} exit code
 */
export function main(argv) {
  const parsed = parseArgs(argv);
  if ("error" in parsed) {
    process.stderr.write(
      `legacy-cut-replay: ${parsed.error}\nusage: node scripts/js/legacy-cut-replay.mjs <repo>... [--bin <navori-rust>] [--out <report.json>]\n`,
    );
    return 2;
  }
  if (!existsSync(parsed.bin)) {
    process.stderr.write(
      `legacy-cut-replay: no binary at ${parsed.bin}; run \`cargo build -p navori-cli\` or pass --bin\n`,
    );
    return 2;
  }
  const repos = parsed.repos.map((repo) => replayRepo(repo, parsed.bin));
  const results = repos.flatMap((r) => r.results);
  const delegated = results.filter((r) => r.delegated).length;
  const wrote = results.filter((r) => r.exit === 72).length;
  const stopped = results.filter((r) => r.exit === 69).length;
  const aborted = repos.filter((r) => r.aborted).length;
  const changed = repos.filter((r) => r.treeUnchanged === false).length;
  writeFileSync(
    parsed.out,
    `${JSON.stringify({ bin: parsed.bin, repos: repos.map(({ results: _r, ...rest }) => rest), results }, null, 2)}\n`,
  );
  process.stdout.write(
    `${parsed.out}\n${repos.length} repos, ${results.length} runs: ${delegated} delegated, ${stopped} exit 69, ${wrote} exit 72, ${aborted} aborted, ${changed} trees changed\n`,
  );
  return delegated + wrote + aborted + changed > 0 ? 1 : 0;
}

if (isMain(import.meta.url)) process.exit(main(process.argv.slice(2)));
