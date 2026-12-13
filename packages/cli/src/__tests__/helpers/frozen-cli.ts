import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/**
 * The commands retired from this package (`plan`, `handoff`, `receipt`, `spec`, `status`, `update`,
 * `scan`, `add`, `backup`, ...) run from the frozen TS CLI, the commit `packaging/legacy.json` pins.
 * Suites whose subject is live code but that drive a retired command (a hook shim, a Pi session)
 * point it at this CLI: `$NAVORI_TS_CLI` (exported to the CI suites) or the tree
 * `bun run frozen-ts` prepares.
 */
async function resolveFrozenCli(): Promise<string> {
  if (process.env.NAVORI_TS_CLI) return process.env.NAVORI_TS_CLI;
  const script = resolve(
    fileURLToPath(new URL(".", import.meta.url)),
    "..",
    "..",
    "..",
    "..",
    "..",
    "scripts",
    "js",
    "frozen-ts.mjs",
  );
  const { frozenRoot } = (await import(pathToFileURL(script).href)) as {
    frozenRoot: () => string;
  };
  return join(frozenRoot(), "packages", "cli", "dist", "index.js");
}

/** Absolute path of the frozen CLI's `dist/index.js`. */
export const FROZEN_CLI: string = await resolveFrozenCli();

/** Writes an executable `navori` shim in `dir` that runs the frozen CLI, and returns its path. */
export function writeFrozenShim(dir: string): string {
  const shim = join(dir, "navori");
  writeFileSync(shim, `#!/bin/sh\nexec '${process.execPath}' '${FROZEN_CLI}' "$@"\n`, {
    mode: 0o755,
  });
  return shim;
}

/** What {@link initWithFrozenCli} returns, the same shape the e2e runners use. */
export interface InitResult {
  status: number;
  stdout: string;
  stderr: string;
  combined: string;
}

/**
 * Absolute path of the Rust binary (`navori-rust`): `$NAVORI_RUST_BIN` (set by the artifact
 * suites' runner) or the debug build `cargo build -p navori-cli` leaves at the repo root.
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

/**
 * `navori init` is retired from this package's TS, so a suite that only needs a repo prepared by it
 * runs it from the frozen CLI with `--no-render` and renders afterwards with the Rust binary
 * ({@link RUST_BIN}), the render the product ships; `init` without `--no-render` did both before
 * the retirement.
 *
 * @param args The `init` arguments, without the command name; `--cwd` is required.
 * @param env Environment for both runs.
 * @returns the last run's status and the output of both
 */
export function initWithFrozenCli(args: readonly string[], env: NodeJS.ProcessEnv): InitResult {
  const run = (command: string, argv: readonly string[]): InitResult => {
    const r = spawnSync(command, argv, { encoding: "utf-8", env });
    const stdout = r.stdout ?? "";
    const stderr = r.stderr ?? "";
    return { status: r.status ?? -1, stdout, stderr, combined: stdout + stderr };
  };
  const wantsRender = !args.includes("--no-render");
  const init = run(process.execPath, [
    FROZEN_CLI,
    "init",
    ...(wantsRender ? [...args, "--no-render"] : args),
  ]);
  const cwd = args[args.indexOf("--cwd") + 1];
  if (!wantsRender || init.status !== 0 || cwd === undefined) return init;
  const render = run(RUST_BIN, ["render", "--apply", "--cwd", cwd]);
  return {
    status: render.status,
    stdout: init.stdout + render.stdout,
    stderr: init.stderr + render.stderr,
    combined: init.combined + render.combined,
  };
}

/**
 * Runs one CLI command the way a suite that drives the built CLI needs it after `init` left this
 * package's TS: `init` goes through {@link initWithFrozenCli}, `render` runs the Rust binary
 * ({@link RUST_BIN}) and any other command runs `currentCli`.
 *
 * @param currentCli Absolute path of the built CLI (`dist/index.js`).
 * @param args The command and its arguments.
 * @param env Environment for the run.
 * @returns exit status and output
 */
export function runCliWithFrozenInit(
  currentCli: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
): InitResult {
  if (args[0] === "init") return initWithFrozenCli(args.slice(1), env);
  const r =
    args[0] === "render"
      ? spawnSync(RUST_BIN, args, { encoding: "utf-8", env })
      : spawnSync(process.execPath, [currentCli, ...args], { encoding: "utf-8", env });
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
  // A render the binary does not admit natively is delegated to the TS, and this checkout's dist
  // no longer has `render`: the frozen CLI answers it, as in an installed package (#2036).
  const r = spawnSync(RUST_BIN, ["render", ...flags, "--json", "--cwd", cwd], {
    encoding: "utf-8",
    env: { NAVORI_TS_CLI: FROZEN_CLI, ...env, NO_COLOR: "1" },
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
