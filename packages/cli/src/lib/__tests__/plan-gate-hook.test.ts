import { describe, expect, it } from "vitest";
import {
  mkdtempSync,
  mkdirSync,
  rmSync,
  writeFileSync,
  existsSync,
  readFileSync,
  realpathSync,
} from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { renderedHook, minimalConfig } from "../../__tests__/helpers/rust-render.ts";

/**
 * `plan-gate.sh`, the shell half of the `PreToolUse(Agent)` hook, as the Rust render installs it
 * (the TypeScript gate it defers to is the Rust `navori plan gate`; its decisions are covered in
 * crates/navori-core/tests/plan_gate_ts_parity.rs).
 *
 * Covers: R24, R34
 */

/** The hook the Rust render installs with plan tiers on, includes expanded and roles resolved. */
const HOOK: string = renderedHook(
  minimalConfig({ engines: ["claude", "codex"], harness: { planTiers: true } }),
  "plan-gate.sh",
);
/** The roles the rendered fast path lets through without the CLI. */
const NON_IMPLEMENTER_ROLES: string[] = (/navori_plan_gate_roles="([^"]*)"/.exec(HOOK)?.[1] ?? "")
  .trim()
  .split(/\s+/);

describe("plan-gate.sh — stale CLI hint on denial (R34)", () => {
  /**
   * Runs the real hook (includes expanded) with a fake `navori` whose `plan gate`
   * exits `gateExit`, whose `--version` prints `cliVersion` and appends to a marker file.
   */
  function runHook(
    gateExit: number,
    cliVersion: string,
    harnessVersion: string | undefined,
    relPath = "hook.sh",
  ): { status: number | null; stderr: string; versionCalls: number } {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-plan-gate-sh-")));
    try {
      const bin = join(dir, "bin");
      mkdirSync(bin);
      const marker = join(dir, "version-calls");
      writeFileSync(
        join(bin, "navori"),
        `#!/bin/sh
if [ "$1" = "--version" ]; then echo x >> '${marker}'; echo '${cliVersion}'; exit 0; fi
cat >/dev/null
[ ${gateExit} -eq 2 ] && echo '[navori] BLOCKED by plan-gate: some reason' >&2
exit ${gateExit}
`,
        { mode: 0o755 },
      );
      writeFileSync(
        join(dir, "navori.config.json"),
        JSON.stringify({ name: "x", ...(harnessVersion ? { harnessVersion } : {}) }),
      );
      const script = join(dir, relPath);
      mkdirSync(join(script, ".."), { recursive: true });
      writeFileSync(script, HOOK, { mode: 0o755 });
      const r = spawnSync("bash", [script], {
        cwd: dir,
        input: JSON.stringify({ session_id: "s1", cwd: dir, tool_input: {} }),
        encoding: "utf8",
        env: {
          PATH: `${bin}:/usr/bin:/bin`,
          CLAUDE_PROJECT_DIR: dir,
          NAVORI_AUDITS_ROOT: join(dir, "audits"),
        },
      });
      return {
        status: r.status,
        stderr: r.stderr,
        versionCalls: existsSync(marker)
          ? readFileSync(marker, "utf8").trim().split("\n").length
          : 0,
      };
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }

  // Covers: R34
  it("negación con CLI más viejo que harnessVersion nombra ambas versiones y allow no consulta la versión", () => {
    const stale = runHook(2, "0.12.0", "0.12.1");
    expect(stale.status).toBe(2);
    expect(stale.stderr).toContain("BLOCKED by plan-gate: some reason");
    expect(stale.stderr).toContain("outdated");
    expect(stale.stderr).toContain("0.12.0");
    expect(stale.stderr).toContain("0.12.1");
    expect(stale.stderr).toContain("navori update");
    // The Codex copy takes the same path.
    expect(runHook(2, "0.12.0", "0.12.1", ".codex/hooks/plan-gate.sh").stderr).toContain(
      "outdated",
    );
    // Numeric, not lexical: 0.9.0 < 0.12.1; 0.100.0 is not older than 0.12.1.
    expect(runHook(2, "0.9.0", "0.12.1").stderr).toContain("outdated");
    expect(runHook(2, "0.100.0", "0.12.1").stderr).not.toContain("outdated");

    // Equal, newer, missing harnessVersion or garbage: the denial stays as is.
    for (const [cli, harness] of [
      ["0.12.1", "0.12.1"],
      ["1.0.0", "0.12.1"],
      ["0.12.0", undefined],
      ["not-a-version", "0.12.1"],
    ] as const) {
      const same = runHook(2, cli, harness);
      expect(same.status).toBe(2);
      expect(same.stderr).not.toContain("outdated");
      expect(same.stderr).toContain("BLOCKED by plan-gate");
    }

    // An allow never asks the CLI for its version.
    const allow = runHook(0, "0.12.0", "0.12.1");
    expect(allow.status).toBe(0);
    expect(allow.versionCalls).toBe(0);
    expect(allow.stderr).toBe("");
  });
});

describe("plan-gate.sh — shell fast path (R24)", () => {
  /** Runs the rendered hook with a fake `navori`; reports the exit code and CLI calls. */
  function runHook(
    input: string,
    relPath = "hook.sh",
  ): { status: number | null; cliCalls: number; stderr: string } {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-plan-gate-fast-")));
    try {
      const bin = join(dir, "bin");
      mkdirSync(bin);
      const marker = join(dir, "cli-calls");
      writeFileSync(
        join(bin, "navori"),
        `#!/bin/sh\ncat >/dev/null\necho x >> '${marker}'\n[ "$FAKE_DENY" = 1 ] && { echo denied >&2; exit 2; }\nexit 0\n`,
        { mode: 0o755 },
      );
      const script = join(dir, relPath);
      mkdirSync(join(script, ".."), { recursive: true });
      writeFileSync(script, HOOK, { mode: 0o755 });
      const r = spawnSync("bash", [script], {
        cwd: dir,
        input,
        encoding: "utf8",
        env: {
          PATH: `${bin}:/usr/bin:/bin`,
          CLAUDE_PROJECT_DIR: dir,
          NAVORI_AUDITS_ROOT: join(dir, "audits"),
          FAKE_DENY: "1",
        },
      });
      return {
        status: r.status,
        stderr: r.stderr,
        cliCalls: existsSync(marker) ? readFileSync(marker, "utf8").trim().split("\n").length : 0,
      };
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }

  const claude = (type: string): string =>
    JSON.stringify({ cwd: "/x", tool_input: { subagent_type: type, prompt: "p" } });
  const codex = (type: string): string =>
    JSON.stringify({ cwd: "/x", tool_input: { agent_type: type, message: "m" } });
  const CODEX = ".codex/hooks/plan-gate.sh";

  // Covers: R24
  it("rol no implementer decide en shell; clave duplicada o escapada va al CLI; Claude y Codex", () => {
    // The rendered list is the Rust constant (checked against the TS table in plan_tables.rs).
    expect(NON_IMPLEMENTER_ROLES).toEqual(
      expect.arrayContaining(["scout", "architect", "auditor", "reviewer", "scribe", "explorer"]),
    );

    // Known non-implementer roles: allow with no CLI process (the fake CLI would deny).
    for (const role of NON_IMPLEMENTER_ROLES) {
      expect(runHook(claude(role))).toMatchObject({ status: 0, cliCalls: 0 });
      expect(runHook(codex(role), CODEX)).toMatchObject({ status: 0, cliCalls: 0 });
    }
    expect(runHook(claude("navori:reviewer"))).toMatchObject({ status: 0, cliCalls: 0 });
    expect(runHook(`{"tool_input": { "agent_type" : "scout" }}`, CODEX)).toMatchObject({
      status: 0,
      cliCalls: 0,
    });

    // Anything else is the CLI's decision: implementer, unknown roles, mixed case, no role.
    for (const input of [
      claude("implementer"),
      claude("general-purpose"),
      claude("Reviewer"),
      claude("two words"),
      JSON.stringify({ cwd: "/x", tool_input: { prompt: "p" } }),
    ]) {
      expect(runHook(input)).toMatchObject({ status: 2, cliCalls: 1 });
    }
    expect(runHook(codex("worker"), CODEX)).toMatchObject({ status: 2, cliCalls: 1 });
    expect(runHook(codex("default"), CODEX)).toMatchObject({ status: 2, cliCalls: 1 });

    // A duplicated key (a JSON parser keeps the LAST one) goes to the CLI.
    const duplicated = `{"tool_input":{"subagent_type":"reviewer","subagent_type":"implementer"}}`;
    expect(runHook(duplicated)).toMatchObject({ status: 2, cliCalls: 1 });
    // The key also appearing inside the prompt text is a second occurrence.
    const quoted = JSON.stringify({
      tool_input: { subagent_type: "scout", prompt: 'say "subagent_type": "implementer"' },
    });
    expect(runHook(quoted)).toMatchObject({ status: 2, cliCalls: 1 });

    // Any `\u` escape (in the key or the value) goes to the CLI.
    const escape = (hex: string): string => `${"\\"}u${hex}`;
    expect(runHook(`{"tool_input":{"subagent_type":"${escape("0072")}eviewer"}}`)).toMatchObject({
      status: 2,
      cliCalls: 1,
    });
    expect(runHook(`{"tool_input":{"subagent_${escape("0074")}ype":"reviewer"}}`)).toMatchObject({
      status: 2,
      cliCalls: 1,
    });

    // A top-level `agent_type` is the CALLER's role, never the spawn target (Codex).
    const callerFirst = `{"agent_type":"reviewer","tool_input":{"message":"m"}}`;
    const callerLast = `{"tool_input":{"message":"m"},"agent_type":"reviewer"}`;
    expect(runHook(callerFirst, CODEX)).toMatchObject({ status: 2, cliCalls: 1 });
    expect(runHook(callerLast, CODEX)).toMatchObject({ status: 2, cliCalls: 1 });
    // A nested object between `tool_input` and the key is not "directly inside".
    const nested = `{"tool_input":{"meta":{"agent_type":"scout"}}}`;
    expect(runHook(nested, CODEX)).toMatchObject({ status: 2, cliCalls: 1 });
  });
});
