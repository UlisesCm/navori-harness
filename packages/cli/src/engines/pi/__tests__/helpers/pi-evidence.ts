import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { FROZEN_CLI, RUST_BIN } from "../../../../__tests__/helpers/frozen-cli.ts";

/** The shipped hook partial whose `navori_tree_fingerprint` the evidence recorders run. */
const BASH_OUTCOME = join(
  import.meta.dirname,
  "../../../../../../core/core-assets/hooks/_partials/bash-outcome.sh",
);

/** One line of a `workplan_<feature>.evidence.jsonl` log, as the Pi extension writes it. */
export interface EvidenceRow {
  ts?: string;
  feature?: string;
  id?: string;
  command?: string;
  tree?: string;
  cwd?: string;
  head?: string;
  worktreeTree?: string;
  dirty?: boolean;
  sessionId?: string;
  agentId?: string;
  fp?: number;
  deliveryBinding?: Record<string, unknown>;
}

/**
 * Every well-formed line of an evidence log, oldest first; a missing file is an empty log. Blank
 * and torn lines are skipped, like the readers do.
 *
 * @param path The `.evidence.jsonl` file.
 * @returns The parsed rows.
 */
export function readEvidenceRows(path: string): EvidenceRow[] {
  if (!existsSync(path)) return [];
  const rows: EvidenceRow[] = [];
  for (const raw of readFileSync(path, "utf8").split("\n")) {
    if (raw.trim() === "") continue;
    try {
      rows.push(JSON.parse(raw) as EvidenceRow);
    } catch {
      // A torn line is not evidence.
    }
  }
  return rows;
}

/**
 * The working-tree fingerprint the shipped hooks record (`navori_tree_fingerprint`), which
 * `navori-rust plan update` re-computes to compare (`tree_fingerprint_shell.rs` pins the two).
 *
 * @param dir The checkout to fingerprint.
 * @param stagePath A delivery stage directory (relative to `dir`) whose lifecycle files are excluded.
 * @returns The tree hash.
 * @throws Error when the shell function fails.
 */
export function shellTreeFingerprint(dir: string, stagePath?: string): string {
  const run = spawnSync(
    "bash",
    [
      "-uc",
      'source "$1"; navori_tree_fingerprint "$2" ${3:+"$3"}',
      "fingerprint",
      BASH_OUTCOME,
      dir,
      ...(stagePath === undefined ? [] : [stagePath]),
    ],
    { encoding: "utf8" },
  );
  if (run.status !== 0) throw new Error(`navori_tree_fingerprint failed: ${run.stderr}`);
  return run.stdout.trim();
}

/** What `navori-rust plan update` did with a closure attempt. */
export interface PlanUpdateRun {
  status: number;
  stdout: string;
  stderr: string;
}

/**
 * Closes `A1` of `feature` with `navori-rust plan update` (the evidence validator the product
 * ships), in `cwd`, under `env`.
 *
 * @param cwd The repo root holding the workplan.
 * @param feature The workplan feature.
 * @param env The environment, `process.env` by default.
 * @returns exit status and output.
 */
export function planUpdateCloses(
  cwd: string,
  feature = "demo",
  env: NodeJS.ProcessEnv = process.env,
): PlanUpdateRun {
  const run = spawnSync(
    RUST_BIN,
    ["plan", "update", feature, "--progress", "A1=cumplido", "--json", "--cwd", cwd],
    { encoding: "utf8", env: { NAVORI_TS_CLI: FROZEN_CLI, ...env, NO_COLOR: "1" } },
  );
  return { status: run.status ?? -1, stdout: run.stdout, stderr: run.stderr };
}
