import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/**
 * The commands retired from this package (`plan`, `handoff`, `receipt`, `spec`, `status`, `update`,
 * `scan`, `add`, `backup`, ...) run from the frozen TS CLI, the same code `navori-legacy` ships.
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
 * `navori init` is retired from this package's TS, so a suite that only needs a repo prepared by it
 * runs it from the frozen CLI. The frozen CLI is an older build than the one under test, so its
 * own render would write older assets: this runs it with `--no-render` and renders afterwards with
 * `currentCli`, which is what `init` without `--no-render` did before the retirement.
 *
 * @param currentCli Absolute path of the built CLI (`dist/index.js`) that renders.
 * @param args The `init` arguments, without the command name; `--cwd` is required.
 * @param env Environment for both runs.
 * @returns the last run's status and the output of both
 */
export function initWithFrozenCli(
  currentCli: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
): InitResult {
  const run = (cli: string, argv: readonly string[]): InitResult => {
    const r = spawnSync(process.execPath, [cli, ...argv], { encoding: "utf-8", env });
    const stdout = r.stdout ?? "";
    const stderr = r.stderr ?? "";
    return { status: r.status ?? -1, stdout, stderr, combined: stdout + stderr };
  };
  const wantsRender = !args.includes("--no-render");
  const init = run(FROZEN_CLI, ["init", ...(wantsRender ? [...args, "--no-render"] : args)]);
  const cwd = args[args.indexOf("--cwd") + 1];
  if (!wantsRender || init.status !== 0 || cwd === undefined) return init;
  const render = run(currentCli, ["render", "--apply", "--cwd", cwd]);
  return {
    status: render.status,
    stdout: init.stdout + render.stdout,
    stderr: init.stderr + render.stderr,
    combined: init.combined + render.combined,
  };
}

/**
 * Runs one CLI command the way a suite that drives the built CLI needs it after `init` left this
 * package's TS: `init` goes through {@link initWithFrozenCli}, any other command runs `currentCli`.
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
  if (args[0] === "init") return initWithFrozenCli(currentCli, args.slice(1), env);
  const r = spawnSync(process.execPath, [currentCli, ...args], { encoding: "utf-8", env });
  const stdout = r.stdout ?? "";
  const stderr = r.stderr ?? "";
  return { status: r.status ?? -1, stdout, stderr, combined: stdout + stderr };
}
