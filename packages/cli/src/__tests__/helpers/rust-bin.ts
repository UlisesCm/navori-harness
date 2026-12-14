import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Absolute path of the Rust binary (`navori-rust`): `$NAVORI_RUST_BIN` (set by the CI runners) or
 * the debug build `cargo build -p navori-cli` leaves at the repo root. The suites that need a
 * real `navori` run this, never a built TypeScript CLI.
 */
export const RUST_BIN: string =
  process.env.NAVORI_RUST_BIN ??
  resolve(
    fileURLToPath(new URL(".", import.meta.url)),
    "..",
    "..",
    "..",
    "..",
    "..",
    "target",
    "debug",
    "navori-rust",
  );

/** Writes an executable `navori` shim in `dir` that runs the Rust binary, and returns its path. */
export function writeRustShim(dir: string): string {
  const shim = join(dir, "navori");
  writeFileSync(shim, `#!/bin/sh\nexec '${RUST_BIN}' "$@"\n`, { mode: 0o755 });
  return shim;
}

/** Exit status and output of one binary run, the shape the e2e runners use. */
export interface InitResult {
  status: number;
  stdout: string;
  stderr: string;
  combined: string;
}

/**
 * Runs one `navori-rust` command, `init` included.
 *
 * @param args The command and its arguments.
 * @param env Environment for the run.
 * @returns exit status and output
 */
export function runRust(args: readonly string[], env: NodeJS.ProcessEnv): InitResult {
  const r = spawnSync(RUST_BIN, args, { encoding: "utf-8", env });
  const stdout = r.stdout ?? "";
  const stderr = r.stderr ?? "";
  return { status: r.status ?? -1, stdout, stderr, combined: stdout + stderr };
}

/** A written or skipped file in the `--json` result of `render`. */
export interface RenderFileEntry {
  path: string;
  status?: string;
  reason?: string;
}

/** One engine's result inside `render --json`. */
export interface RenderEngineJson {
  engine: string;
  written: RenderFileEntry[];
  skipped: RenderFileEntry[];
  warnings?: string[];
}

/** The part of `render --json` the suites read; the binary reports more. */
export interface RenderJson {
  ok: boolean;
  reason?: string;
  mode?: string;
  root?: { written: RenderFileEntry[]; skipped: RenderFileEntry[] };
  extraEngines?: RenderEngineJson[];
  /** One entry per rendered workspace of a monorepo (`name` is the declared workspace name). */
  workspaces?: { name: string; extraEngines?: RenderEngineJson[] }[];
  /** True when the run (a preview) found something to write, update or remove. */
  pending?: boolean;
  /** The harness `.gitignore` block result; null when `gitignoreHarness` is `off`. */
  gitignore?: { path: string; status: string } | null;
  prunedEngineOutputs?: string[];
  prunedBackupPath?: string;
  keptEngineOutputs?: { path: string; reason: string }[];
}

/** What {@link renderWithRust} returns: the exit status, the raw output and the parsed `--json`. */
export interface RenderRun {
  status: number;
  stdout: string;
  stderr: string;
  json: RenderJson;
}

/**
 * Renders `cwd` with the Rust binary, the render the product ships (the TS `render` is retired).
 * Preview unless `flags` carry `--apply`; always `--json`.
 *
 * @param cwd Directory with a `navori.config.json`.
 * @param flags `render` flags, `["--apply"]` by default.
 * @param env Environment, `process.env` by default (the suites run under an isolated HOME).
 * @returns exit status, output and the parsed result (an empty failed result when stdout is not JSON)
 */
export function renderWithRust(
  cwd: string,
  flags: readonly string[] = ["--apply"],
  env: NodeJS.ProcessEnv = process.env,
): RenderRun {
  // The binary answers render itself: there is no TS to delegate to, and a case it does not model
  // stops with exit 69 (the callers assert on `ok`, so such a stop fails the suite visibly).
  const r = spawnSync(RUST_BIN, ["render", ...flags, "--json", "--cwd", cwd], {
    encoding: "utf-8",
    env: { ...env, NO_COLOR: "1" },
  });
  const stdout = r.stdout ?? "";
  let json: RenderJson;
  try {
    json = JSON.parse(stdout) as RenderJson;
  } catch {
    json = { ok: false, reason: "not-json" };
  }
  return { status: r.status ?? -1, stdout, stderr: r.stderr ?? "", json };
}
