import { execFileSync } from "node:child_process";
import { linkSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

/**
 * Machine-wide lock for heavy local jobs (#1944): `gate full`, `check:post-cutover`,
 * `oracle:rust` and the hook oracle of every worktree of one repo run one at a time. A small
 * `oracle:rust --only` run (at most `SMALL_RUN_CASES` cases, #2019) does not take it.
 *
 * The lock is `<realpath(git common dir)>/navori-heavy.lock`, one JSON line
 * `{"v":1,"pid":N,"job":"…","worktree":"…","since":"<ISO>"}`, with no directory of its own:
 * a released lock leaves nothing behind in the repo. It is published atomically
 * (write a temp file, then `link` it: EEXIST means held), so a reader never sees a partial body.
 * A holder is stale when its pid is gone (`process.kill(pid, 0)` throws ESRCH; EPERM counts as
 * alive) or its body does not parse; staleness is by liveness, not age, so a multi-minute hold is
 * never stolen. PID reuse after a crash makes a waiter wait on an unrelated process until it
 * exits: accepted.
 *
 * Nesting: the holder exports `NAVORI_HEAVY_LOCK_HOLDER=<its pid>` to its children; a child whose
 * variable matches the file's pid passes through ("nested"). A stale or leaked variable that does
 * not match is ignored. `NAVORI_HEAVY_LOCK=off` and `GITHUB_ACTIONS=true` bypass the lock.
 * Outside a git checkout, or with an unwritable common dir, the job runs unlocked: a missing lock
 * never blocks it. The Rust twin is `crates/navori-core/src/heavy_lock.rs`; both speak this
 * format. Only `node:` imports: the `.mjs` scripts import this file directly.
 */

export const HEAVY_LOCK_BYPASS_VAR = "NAVORI_HEAVY_LOCK";
export const HEAVY_LOCK_HOLDER_VAR = "NAVORI_HEAVY_LOCK_HOLDER";
const LOCK_FILE = "navori-heavy.lock";
const POLL_MS = 1_000;
/** How often a waiter repeats that it is still waiting, with the time it has waited (#2019). */
export const HEAVY_LOCK_REPORT_MS = 5 * 60_000;

/**
 * Who holds the lock, as the file says.
 * @typedef {{ pid: number, job: string, worktree: string, since: string }} HeavyHolder
 */

/**
 * The outcome of {@link acquireHeavyLock}: `held` (ours until `release()`; export `pid` as the
 * holder variable to children), `nested` (an ancestor already holds it) or `unlocked` (bypassed,
 * outside git or the lock cannot be written: run without it).
 * @typedef {{ kind: "held", pid: number, release: () => void } | { kind: "nested" } | { kind: "unlocked" }} HeavyAcquired
 */

/**
 * @typedef {object} HeavyLockOptions
 * @property {string} cwd Directory the job runs in; its checkout decides the lock.
 * @property {string} job What it runs (`gate full`, `oracle:rust`, …).
 * @property {NodeJS.ProcessEnv} [env] Defaults to `process.env`.
 * @property {(holder: HeavyHolder) => Promise<void> | void} [wait] Called with the holder before
 *   every poll; tests free the lock from it. Defaults to 1 s.
 * @property {(line: string) => void} [log] Where the waiting line goes. Defaults to stderr.
 * @property {string} [file] Absolute path of the lock file in place of the machine-wide one in the
 *   git common dir: the same protocol scoped to whatever that path covers. Its directory must exist.
 * @property {() => number} [now] Milliseconds clock for the still-waiting report. Defaults to `Date.now`.
 */

/**
 * The line a waiter repeats every {@link HEAVY_LOCK_REPORT_MS} while `holder` keeps the lock.
 * @param {HeavyHolder} holder
 * @param {number} waitedMs
 * @returns {string}
 */
export function heavyStillWaitingMessage(holder, waitedMs) {
  const minutes = Math.floor(waitedMs / 60_000);
  return `navori heavy-lock: still waiting for "${holder.job}" (pid ${holder.pid}) after ${minutes} min`;
}

/**
 * The line a waiter prints for `holder`.
 * @param {HeavyHolder} holder
 * @returns {string}
 */
export function heavyWaitingMessage(holder) {
  const clock = holder.since.slice(11, 19) || holder.since;
  return `navori heavy-lock: waiting for "${holder.job}" (pid ${holder.pid}, worktree ${holder.worktree}, since ${clock}) — ${HEAVY_LOCK_BYPASS_VAR}=off to skip`;
}

/**
 * @param {string} body
 * @returns {HeavyHolder | undefined}
 */
function parse(body) {
  try {
    const value = JSON.parse(body);
    if (typeof value !== "object" || value === null) return undefined;
    if (value.v !== 1) return undefined;
    if (!Number.isInteger(value.pid) || value.pid < 1) return undefined;
    if (typeof value.job !== "string" || typeof value.worktree !== "string") return undefined;
    if (typeof value.since !== "string") return undefined;
    return { pid: value.pid, job: value.job, worktree: value.worktree, since: value.since };
  } catch {
    return undefined;
  }
}

/** @param {number} pid */
function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return /** @type {NodeJS.ErrnoException} */ (err).code !== "ESRCH";
  }
}

/** @param {string} path */
function read(path) {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return undefined;
  }
}

/**
 * `[worktree toplevel, git common dir]`, both real paths; undefined outside a checkout.
 * @param {string} cwd
 * @returns {[string, string] | undefined}
 */
function locate(cwd) {
  try {
    const out = execFileSync(
      "git",
      [
        "-c",
        "core.fsmonitor=false",
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
      ],
      { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] },
    );
    const [top, common] = out.split("\n");
    if (!top || !common) return undefined;
    return [realpathSync(top), realpathSync(common)];
  } catch {
    return undefined;
  }
}

/**
 * Removes the stale `seen` body: rename it aside, re-read, put it back if it was a fresh holder.
 * @param {string} lock
 * @param {string} seen
 * @param {number} n
 */
function steal(lock, seen, n) {
  const aside = `${lock}.${process.pid}.${n}.stale`;
  try {
    renameSync(lock, aside);
  } catch {
    return;
  }
  if (read(aside) !== seen) {
    try {
      linkSync(aside, lock);
    } catch {
      // somebody took the lock meanwhile: the next loop turn reads it
    }
  }
  rmSync(aside, { force: true });
}

/**
 * Takes the heavy-job lock for `options.job`, waiting while another live process holds it. The
 * holder is announced once and again when it changes; while the same holder keeps it, the wait is
 * reported every {@link HEAVY_LOCK_REPORT_MS} with the time waited. See the module doc for the rules.
 * @param {HeavyLockOptions} options
 * @returns {Promise<HeavyAcquired>}
 */
export async function acquireHeavyLock(options) {
  const env = options.env ?? process.env;
  if (env[HEAVY_LOCK_BYPASS_VAR] === "off" || env.GITHUB_ACTIONS === "true") {
    return { kind: "unlocked" };
  }
  const where = locate(options.cwd);
  if (!where) return { kind: "unlocked" };
  const [worktree, common] = where;
  const lock = options.file ?? join(common, LOCK_FILE);
  const tmp = `${lock}.${process.pid}.tmp`;
  const log = options.log ?? ((line) => process.stderr.write(`${line}\n`));
  const wait = options.wait ?? (() => new Promise((done) => setTimeout(done, POLL_MS)));
  const now = options.now ?? Date.now;
  const body = `${JSON.stringify({
    v: 1,
    pid: process.pid,
    job: options.job,
    worktree,
    since: new Date().toISOString(),
  })}\n`;
  try {
    writeFileSync(tmp, body);
  } catch (err) {
    log(`navori heavy-lock: running unlocked (${/** @type {Error} */ (err).message})`);
    return { kind: "unlocked" };
  }
  try {
    /** @type {HeavyHolder | undefined} */
    let announced;
    let steals = 0;
    const started = now();
    let nextReport = started + HEAVY_LOCK_REPORT_MS;
    for (;;) {
      try {
        linkSync(tmp, lock);
        return {
          kind: "held",
          pid: process.pid,
          release: () => {
            const ours = parse(read(lock) ?? "")?.pid === process.pid;
            if (ours) rmSync(lock, { force: true });
          },
        };
      } catch (err) {
        if (/** @type {NodeJS.ErrnoException} */ (err).code !== "EEXIST") {
          log(`navori heavy-lock: running unlocked (${/** @type {Error} */ (err).message})`);
          return { kind: "unlocked" };
        }
      }
      const seen = read(lock);
      // Released between the link and the read: take it again.
      if (seen === undefined) continue;
      const holder = parse(seen);
      if (holder) {
        if (env[HEAVY_LOCK_HOLDER_VAR] === String(holder.pid)) return { kind: "nested" };
        if (alive(holder.pid)) {
          if (
            !announced ||
            announced.pid !== holder.pid ||
            announced.since !== holder.since ||
            announced.job !== holder.job
          ) {
            log(heavyWaitingMessage(holder));
            announced = holder;
            nextReport = now() + HEAVY_LOCK_REPORT_MS;
          } else if (now() >= nextReport) {
            log(heavyStillWaitingMessage(holder, now() - started));
            nextReport = now() + HEAVY_LOCK_REPORT_MS;
          }
          await wait(holder);
          continue;
        }
      }
      steal(lock, seen, ++steals);
    }
  } finally {
    rmSync(tmp, { force: true });
  }
}

/**
 * `process.env` of a child of `acquired`: the holder variable set when we hold the lock, the
 * environment untouched when nested or unlocked (a nested job inherits the one it was given).
 * @param {HeavyAcquired} acquired
 * @param {NodeJS.ProcessEnv} [env]
 * @returns {NodeJS.ProcessEnv}
 */
export function heavyChildEnv(acquired, env = process.env) {
  return acquired.kind === "held" ? { ...env, [HEAVY_LOCK_HOLDER_VAR]: String(acquired.pid) } : env;
}

/**
 * Runs `fn` under the heavy-job lock of `options`: waits for it, exports the holder variable to
 * this process's children while we hold it, and releases it when `fn` settles. For the `.mjs`
 * scripts, whose own children (shards, cargo) must nest under their lock.
 * @template T
 * @param {HeavyLockOptions} options
 * @param {() => Promise<T> | T} fn
 * @returns {Promise<T>}
 */
export async function withHeavyLock(options, fn) {
  const acquired = await acquireHeavyLock(options);
  const env = options.env ?? process.env;
  const before = env[HEAVY_LOCK_HOLDER_VAR];
  if (acquired.kind === "held") env[HEAVY_LOCK_HOLDER_VAR] = String(acquired.pid);
  try {
    return await fn();
  } finally {
    if (acquired.kind === "held") {
      if (before === undefined) delete env[HEAVY_LOCK_HOLDER_VAR];
      else env[HEAVY_LOCK_HOLDER_VAR] = before;
      acquired.release();
    }
  }
}
