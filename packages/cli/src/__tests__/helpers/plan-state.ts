import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { RUST_BIN } from "./rust-bin.ts";

/** A feature's state root: the physical checkout and its neutral handoffs directory. */
export interface StateRoot {
  cwd: string;
  path: string;
}

/** One line of a `workplan_<feature>.evidence.jsonl` log, as the hook writes it. */
export interface EvidenceLine {
  feature: string;
  id: string;
  command: string;
  outcome?: string;
  worktreeTree?: string;
  head?: string;
  [key: string]: unknown;
}

/**
 * The state root `navori plan` uses for `cwd`: the checkout's `.navori/state/handoffs`.
 * Fixtures here never seed the legacy `.claude/progress` dirs, so the neutral root always wins.
 *
 * @param options The directory inside the checkout.
 * @returns The physical checkout root and its state directory.
 */
export function resolveStateRoot(options: { cwd: string; feature?: string }): StateRoot {
  const top = spawnSync("git", ["rev-parse", "--show-toplevel"], {
    cwd: options.cwd,
    encoding: "utf8",
  }).stdout.trim();
  const cwd = realpathSync(top);
  return { cwd, path: join(cwd, ".navori/state/handoffs") };
}

/** Runs `navori-rust plan <args>` in `cwd`. */
function plan(cwd: string, args: string[]): { status: number | null; stderr: string } {
  // A host session makes the CLI require valid evidence for `cumplido` (R11); it asks the config
  // which engines record it, so the fixture carries one.
  const run = spawnSync(RUST_BIN, ["plan", ...args, "--cwd", cwd], {
    encoding: "utf8",
    env: { ...process.env, CLAUDE_CODE_CHILD_SESSION: "1" },
  });
  return { status: run.status, stderr: run.stderr };
}

/**
 * Rewrites the acceptance index and the expected-comparison file of `root`'s checkout, the way the
 * Rust CLI leaves them after any workplan write (`plan render`).
 *
 * @param root The state root of the feature.
 * @param feature The feature whose workplan sits in the root.
 * @throws Error when the render fails.
 */
export function writeAcceptanceIndex(root: StateRoot, feature: string): void {
  const config = join(root.cwd, "navori.config.json");
  if (!existsSync(config))
    writeFileSync(
      config,
      JSON.stringify({ name: "evidence", engines: ["claude"], preset: "custom" }),
    );
  const run = plan(root.cwd, ["render", feature]);
  if (run.status !== 0) throw new Error(`plan render failed: ${run.stderr}`);
}

/**
 * Whether the Rust CLI accepts the recorded evidence of `id`: `plan update --progress <id>=cumplido`
 * succeeds only when a valid evidence line matches the current tree (R11). The progress is reset
 * first so each call decides again.
 *
 * @param root The state root of the feature.
 * @param feature The feature name.
 * @param id The criterion id, e.g. `A1`.
 * @returns True when the CLI marks the criterion cumplido.
 */
export function evidenceAccepted(root: StateRoot, feature: string, id: string): boolean {
  const done = plan(root.cwd, ["update", feature, "--progress", `${id}=cumplido`]);
  if (process.env.PLAN_DEBUG) process.stderr.write(done.stderr);
  return done.status === 0;
}

/**
 * Parses an evidence log, skipping blank and malformed lines.
 *
 * @param path The `.evidence.jsonl` file.
 * @returns The lines, newest last; empty when the file is absent.
 */
export function readEvidenceLog(path: string): EvidenceLine[] {
  if (!existsSync(path)) return [];
  const lines: EvidenceLine[] = [];
  for (const raw of readFileSync(path, "utf8").split("\n")) {
    if (!raw.trim()) continue;
    try {
      lines.push(JSON.parse(raw) as EvidenceLine);
    } catch {
      // a torn line must not hide the others
    }
  }
  return lines;
}
