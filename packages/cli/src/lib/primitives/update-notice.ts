import { randomUUID } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";
import { safeHomedir } from "./home.ts";
import { writeFileAtomic } from "./atomic.ts";
import {
  DAY,
  locked,
  machineEligible,
  readBoundedJson,
  readState,
  spawnPrivateWorker,
  stableVersion,
  stamp,
  type Stamp,
} from "./remote-version-cache.ts";
import { compareSemver } from "./semver.ts";
import { updateNoticeText, resolveLang, type Lang } from "../i18n.ts";

export const UPDATE_NOTICE_WORKER_ARG = "--navori-private-update-worker";
const MAX_BYTES = 16 * 1024;
const REGISTRY = "https://registry.npmjs.org/navori/latest";
type Attempt = Stamp & { token: string | null };
type Latest = Stamp & { version: string };

function validAttempt(value: unknown, now: number): value is Attempt {
  return (
    stamp(value, now) &&
    "token" in value &&
    (value.token === null ||
      (typeof value.token === "string" && /^[0-9a-f-]{36}$/.test(value.token)))
  );
}

function validLatest(value: unknown, now: number): value is Latest {
  return stamp(value, now) && "version" in value && stableVersion(value.version);
}

function stateDir(): string {
  return join(safeHomedir(), ".navori", "update-notice");
}

function eligible(argv: readonly string[]): boolean {
  if (!machineEligible()) return false;
  if (!process.stdout.isTTY || !process.stderr.isTTY) return false;
  if (argv.some((arg) => arg === "--json" || arg.startsWith("--json="))) return false;
  if (argv.length === 0 || argv.some((arg) => ["--help", "-h", "--version", "-v"].includes(arg)))
    return false;
  return true;
}

function language(argv: readonly string[]): Lang {
  const index = argv.findIndex((arg) => arg === "--cwd");
  const cwd = index >= 0 ? argv[index + 1] : argv.find((arg) => arg.startsWith("--cwd="))?.slice(6);
  const root = cwd && !cwd.startsWith("-") ? resolve(cwd) : process.cwd();
  try {
    const raw: unknown = JSON.parse(readFileSync(join(root, "navori.config.json"), "utf8"));
    return resolveLang(
      typeof raw === "object" && raw !== null && "language" in raw ? raw.language : undefined,
    );
  } catch {
    return "es";
  }
}

/**
 * How this navori was installed and the argv to update it. `install` is absent for npx (nothing
 * to install: `npx navori@latest` always fetches the newest). `exec` runs a command with the
 * freshly installed binary, from `cwd` when the install is project-local.
 */
export interface InstallPlan {
  kind: "global" | "devDependency" | "dependency" | "npx";
  install?: string[];
  exec: (args: string[]) => string[];
  cwd?: string;
}

/**
 * npm's global prefix: `npm_config_prefix` when npm exported it (only under npm scripts), else
 * `npm prefix -g`. `undefined` when npm cannot answer.
 */
export function globalPrefix(): string | undefined {
  const fromEnv = process.env.npm_config_prefix;
  if (fromEnv) return resolve(fromEnv);
  // nosemgrep: javascript.lang.security.audit.spawn-shell-true.spawn-shell-true -- fixed argv with no user input; the shell is only on Windows, where npm is npm.cmd
  const r = spawnSync("npm", ["prefix", "-g"], {
    encoding: "utf8",
    shell: process.platform === "win32",
  });
  const out = r.status === 0 && typeof r.stdout === "string" ? r.stdout.trim() : "";
  return out ? resolve(out) : undefined;
}

function realOrResolved(path: string): string {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
}

/**
 * Whether the running entry lives in the global `navori` package. npm links the global bin
 * (`<prefix>/bin/navori`) to the package, and Node keeps that link path in `argv[1]`, so both
 * sides are compared after resolving links. The native binary delegates to the frozen TS shipped
 * inside the same package (`legacy/`), which also counts as global.
 */
export function isGlobalEntry(entry: string, prefix: string): boolean {
  const real = realOrResolved(entry);
  return [join(prefix, "lib", "node_modules", "navori"), join(prefix, "node_modules", "navori")]
    .map(realOrResolved)
    .some((dir) => real.startsWith(dir + sep));
}

/** Detect the install method (npm only) of the running CLI. */
export function installPlan(prefix: () => string | undefined = globalPrefix): InstallPlan {
  const npx: InstallPlan = {
    kind: "npx",
    exec: (args) => ["npx", "navori@latest", ...args],
  };
  if (process.env.npm_command === "exec" || process.env.npm_command === "npx") return npx;
  const entry = realOrResolved(process.argv[1] ?? "");
  // Only an entry inside some `node_modules/navori` can be global: skip spawning npm otherwise.
  const global = entry.includes(`${sep}node_modules${sep}navori${sep}`) ? prefix() : undefined;
  if (global !== undefined && isGlobalEntry(entry, global))
    return {
      kind: "global",
      install: ["npm", "i", "-g", "navori@latest"],
      exec: (args) => ["navori", ...args],
    };
  let dir = process.cwd();
  for (;;) {
    try {
      const raw: unknown = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
      if (typeof raw === "object" && raw !== null) {
        const npm =
          "packageManager" in raw
            ? typeof raw.packageManager === "string" && raw.packageManager.startsWith("npm@")
            : existsSync(join(dir, "package-lock.json"));
        if (!npm) break;
        const local = (kind: "devDependency" | "dependency", install: string[]): InstallPlan => ({
          kind,
          install,
          cwd: dir,
          exec: (args) => ["npm", "exec", "--no", "--", "navori", ...args],
        });
        if (
          "devDependencies" in raw &&
          typeof raw.devDependencies === "object" &&
          raw.devDependencies !== null &&
          "navori" in raw.devDependencies
        )
          return local("devDependency", ["npm", "install", "--save-dev", "navori@latest"]);
        if (
          "dependencies" in raw &&
          typeof raw.dependencies === "object" &&
          raw.dependencies !== null &&
          "navori" in raw.dependencies
        )
          return local("dependency", ["npm", "install", "navori@latest"]);
      }
    } catch {
      /* keep searching for the nearest manifest */
    }
    const parent = dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return npx;
}

/** Latest stable navori on npm, or `undefined` when offline, slow, oversized or malformed. */
export async function fetchLatestVersion(timeoutMs = 2_000): Promise<string | undefined> {
  try {
    const response = await fetch(REGISTRY, { signal: AbortSignal.timeout(timeoutMs) });
    const raw = await readBoundedJson(response, MAX_BYTES);
    return typeof raw === "object" && raw !== null && "version" in raw && stableVersion(raw.version)
      ? raw.version
      : undefined;
  } catch {
    return undefined;
  }
}

/** Reserve optional daily work synchronously; the CLI never waits for registry I/O. */
export function runUpdateNotice(installed: string, argv: readonly string[]): void {
  if (!eligible(argv) || !stableVersion(installed)) return;
  try {
    const dir = stateDir();
    const now = Date.now();
    const result = locked(dir, (): { version?: string; token?: string } => {
      const noticePath = join(dir, "notice.json");
      const attemptPath = join(dir, "attempt.json");
      const latest = readState(join(dir, "latest.json"));
      const previousNotice = readState(noticePath);
      const previousAttempt = readState(attemptPath);
      const outcome: { version?: string; token?: string } = {};
      const canNotice =
        !existsSync(noticePath) || (stamp(previousNotice, now) && now - previousNotice.at >= DAY);
      const canAttempt =
        !existsSync(attemptPath) ||
        (validAttempt(previousAttempt, now) && now - previousAttempt.at >= DAY);
      if (
        validLatest(latest, now) &&
        now - latest.at < DAY &&
        compareSemver(latest.version, installed) === 1 &&
        canNotice
      ) {
        writeFileAtomic(noticePath, JSON.stringify({ at: now }));
        outcome.version = latest.version;
      }
      if (canAttempt) {
        outcome.token = randomUUID();
        writeFileAtomic(attemptPath, JSON.stringify({ at: now, token: outcome.token }));
      }
      return outcome;
    });
    if (!result) return;
    if (result.version)
      process.stderr.write(updateNoticeText(language(argv), installed, result.version));
    if (result.token) {
      spawnPrivateWorker(UPDATE_NOTICE_WORKER_ARG, result.token);
    }
  } catch {
    /* optional notice must not affect commands */
  }
}

/** Consume a one-use reservation before touching the registry. */
export async function runUpdateNoticeWorker(token: string | undefined): Promise<void> {
  if (!token || !/^[0-9a-f-]{36}$/.test(token)) return;
  try {
    const dir = stateDir();
    const claimed = locked(dir, (): boolean => {
      const path = join(dir, "attempt.json");
      const value = readState(path);
      if (!validAttempt(value, Date.now()) || value.token !== token || Date.now() - value.at >= DAY)
        return false;
      writeFileAtomic(path, JSON.stringify({ at: value.at, token: null }));
      return true;
    });
    if (!claimed) return;
    const version = await fetchLatestVersion();
    if (!version) return;
    writeFileAtomic(join(dir, "latest.json"), JSON.stringify({ at: Date.now(), version }));
  } catch {
    /* offline and cache failures are silent */
  }
}
