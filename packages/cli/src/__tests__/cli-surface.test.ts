import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { GOLDEN_PATH, parseSubcommands, runSurface } from "../../scripts/capture-cli-surface.mjs";

/**
 * Spec 0055 R15 — the CLI surface (`--version`, `--help`, `<sub> --help`, unknown command)
 * stays byte-identical to the golden captured from the base `dist/`.
 */

interface SurfaceCase {
  args: string[];
  status: number;
  stdout: string;
  stderr: string;
}

const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "dist", "index.js");
const golden = JSON.parse(readFileSync(GOLDEN_PATH, "utf8")) as { cases: SurfaceCase[] };

/**
 * Commands that left the TypeScript CLI (they run from the frozen `navori-legacy` and the Rust
 * binary). The golden keeps them because `crates/navori-cli` checks its parser against it, and the
 * cases that print the whole command list (`--help`, unknown command) differ by design.
 */
const LEFT_TS = new Set([
  "audit",
  "remove",
  "adopt",
  "sync",
  "render",
  "master",
  "codex",
  "workspace",
  "ticket",
  "registry",
  "add",
  "backup",
  "migrations",
  "preset",
  "scan",
  "status",
  "update",
  "plan",
  "spec",
  "handoff",
  "receipt",
  "init",
  "doctor",
  "refresh",
  "configure",
]);
const PRINTS_COMMAND_LIST = new Set(["--help", "no-such-command"]);

describe("cli surface", () => {
  // Covers: R15
  it("la superficie del CLI coincide con el golden de la base", () => {
    const home = mkdtempSync(join(tmpdir(), "navori-cli-surface-"));
    try {
      const mismatches: string[] = [];
      for (const expected of golden.cases) {
        const first = expected.args[0] ?? "";
        if (LEFT_TS.has(first) || (expected.args.length === 1 && PRINTS_COMMAND_LIST.has(first)))
          continue;
        const actual = runSurface(dist, expected.args, home);
        if (JSON.stringify(actual) !== JSON.stringify(expected)) {
          mismatches.push(`navori ${expected.args.join(" ")}`);
        }
      }
      expect(mismatches, "commands whose surface differs from the base golden").toEqual([]);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  // Covers: R15
  it("el golden cubre version, help raiz, cada subcomando y un comando desconocido", () => {
    const root = golden.cases.find((c) => c.args.join(" ") === "--help");
    expect(root).toBeDefined();
    const subs = parseSubcommands(root?.stdout ?? "");
    expect(subs.length).toBeGreaterThan(20);
    expect(golden.cases.map((c) => c.args.join(" "))).toEqual([
      "--version",
      "--help",
      ...subs.map((sub) => `${sub} --help`),
      "no-such-command",
    ]);
    expect(golden.cases.at(-1)?.status).not.toBe(0);
  });

  // Covers: R4
  it("keeps the literal text hooks match under a clean environment", () => {
    // The golden runs with NO_COLOR=1, which hides citty 0.2's cyan-colored unknown-command
    // name. Shipped hooks (`quality-gate-pre-commit.sh`, `session-start-context.sh`) match
    // `Unknown command` literally in combined output, so probe without NO_COLOR/CI/TEST.
    const home = mkdtempSync(join(tmpdir(), "navori-cli-clean-env-"));
    const run = (args: string[]) => {
      const r = spawnSync("node", [dist, ...args], {
        encoding: "utf8",
        cwd: home,
        env: { PATH: process.env.PATH ?? "", HOME: home, TERM: "xterm" },
      });
      return { status: r.status, output: `${r.stdout}${r.stderr}` };
    };
    try {
      const unknown = run(["no-such-command"]);
      expect(unknown.status).toBe(1);
      expect(unknown.output).toContain("Unknown command");
      expect(run(["gate", "--help"]).status).toBe(0);
      expect(run(["tools", "session-context", "--help"]).status).toBe(0);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });
});
