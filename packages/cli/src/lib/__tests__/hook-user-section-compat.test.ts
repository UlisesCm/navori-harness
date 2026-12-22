import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { getCoreRoot } from "../../__tests__/helpers/asset-roots.ts";
import { expandHookIncludes } from "../../../../../scripts/js/hook-includes.mjs";

// A user section written against the retired audit recorder still calls its functions and reads
// its variables. Those must stay defined: an undefined call is exit 127 and a `set -u` read is
// exit 1, and neither blocks in Claude, so a user's `exit 2` would silently become an allow.

const HOOKS = resolve(getCoreRoot(), "core-assets/hooks");
const MARKER = "# navori:user-section\n";

const FUNCTIONS = ["navori_audit_begin", "navori_audit_log block reason"];
const COMMON_VARS = [
  "navori_audit_name",
  "navori_audit_phase",
  "navori_audit_tool",
  "navori_audit_verdict",
  "navori_audit_reason",
  "navori_audit_code",
];
const QUALITY_GATE_VARS = [
  "navori_audit_ran_gate",
  "navori_audit_skip_reason",
  "navori_audit_ask_reason",
  "navori_audit_block_reason",
  "navori_audit_allow_reason",
  "navori_audit_signal",
];

let dir: string;
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "navori-user-section-"));
});
afterEach(() => rmSync(dir, { recursive: true, force: true }));

/** Render the hook like `navori render` and put `userCode` right after the user-section marker. */
function install(hook: string, userCode: string): string {
  const raw = expandHookIncludes(readFileSync(join(HOOKS, hook), "utf-8"))
    .replace(/\{\{shq:branchBase\}\}/g, "'main'")
    .replace(/\{\{shq:piPermissionRules\}\}/g, "'-'")
    .replace(/\{\{shq:navoriOwnedPaths\}\}/g, "'-'")
    .replace(/\{\{shq:qualityGate\.fast\}\}/g, "'true'")
    .replace("{{navori.progressHardCapBytes}}", "40000")
    .replace("{{navori.progressGuardLane}}", "0")
    .replace("{{navori.nativeHooks}}", "1");
  expect(raw.split(MARKER)).toHaveLength(2);
  const path = join(dir, hook);
  writeFileSync(path, raw.replace(MARKER, `${MARKER}${userCode}\n`));
  chmodSync(path, 0o755);
  return path;
}

/** `reset` passes the guard's early token filter, so the run reaches the user section. */
function run(hook: string, userCode: string): number | null {
  return spawnSync("bash", [install(hook, userCode)], {
    cwd: dir,
    input: JSON.stringify({ tool_input: { command: "echo reset" } }),
    encoding: "utf-8",
    timeout: 20_000,
    env: { PATH: process.env.PATH ?? "/usr/bin:/bin", HOME: dir },
  }).status;
}

const CASES: Array<[string, string[]]> = [
  ["guard-destructive.sh", COMMON_VARS],
  ["quality-gate-pre-commit.sh", [...COMMON_VARS, ...QUALITY_GATE_VARS]],
];

describe.each(CASES)("%s user section after the retirement of audit", (hook, vars) => {
  it.each(FUNCTIONS)("calling `%s` before `exit 2` still blocks", (call) => {
    expect(run(hook, `${call}\nexit 2`)).toBe(2);
  });

  it.each(vars)("reading $%s before `exit 2` still blocks", (name) => {
    expect(run(hook, `_x="$${name}"\nexit 2`)).toBe(2);
  });
});
