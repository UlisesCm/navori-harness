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
