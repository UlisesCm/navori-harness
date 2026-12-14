// Covers: R13, R17
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { getCoreRoot } from "../render/bundled-assets.ts";
import { adaptHarnessTextForCodex } from "../../engines/codex/compat.ts";
import { NavoriConfigSchema, type NavoriConfig } from "../config/schema.ts";
import { REQUIRED_IMPL_KEYS } from "../handoff/schema.ts";
import { RUST_BIN } from "../../__tests__/helpers/rust-bin.ts";
import { emptyRepo } from "../../__tests__/helpers/repo-template.ts";

/**
 * Spec 0033 D3/T8 — the render-side half of `navori handoff check`: the
 * prose that orders the command, its Codex retargeting, the pre-approval and
 * the parity between the advisory hook's hardcoded key list and the single
 * schema (`REQUIRED_IMPL_KEYS`). The command itself runs natively
 * (`crates/navori-cli/tests/handoff_check_findings.rs`); this file covers that
 * every engine's render ORDERS it the same way (R17) — invocation stays
 * advisory in both, per the design's explicit limit on R17 — and that the
 * binary answers an invalid handoff with `"status":"findings"`, which the
 * ordered rule ("continue only on `"status":"ok"`") reads as a stop.
 */

const CORE_ASSETS = resolve(getCoreRoot(), "core-assets");
const read = (rel: string): string => readFileSync(resolve(CORE_ASSETS, rel), "utf-8");
const DOCS = fileURLToPath(new URL("../../../../../docs/", import.meta.url));
const readDoc = (name: string): string => readFileSync(resolve(DOCS, name), "utf-8");

function codexConfig(): NavoriConfig {
  return NavoriConfigSchema.parse({ name: "handoff-demo", engines: ["codex"], preset: "custom" });
}

describe("orquestacion.md orders the preflight before dispatch (R14, R17)", () => {
  const block = read("managed/orquestacion.md");

  // Covers: R15, R18
  it("requires the check for consumers while keeping the plan precondition independent", () => {
    const planning = read("managed/planificacion.md");
    expect(block).toMatch(/before dispatching.*(?:scribe|reviewer)/i);
    expect(block).toContain('"status":"ok"');
    expect(block).toMatch(/plan approval/i);
    expect(planning).toContain("Before dispatching the `implementer`");
    expect(planning).toContain("plan check");
  });

  // Covers: R1, R9, R12
  it("invokes navori handoff check in the neutral root with --json", () => {
    expect(block).toContain("navori handoff check");
    expect(block).toContain("--dir .navori/state/handoffs");
    expect(block).toContain("--json");
  });

  it('only continues on "status":"ok"', () => {
    expect(block).toContain('"status":"ok"');
  });

  it('an invalid producer handoff is answered "status":"findings", never "ok"', () => {
    const template = emptyRepo({ prefix: "navori-handoff-wiring-" });
    const repo = template.copy();
    try {
      mkdirSync(join(repo, ".navori/state/handoffs"), { recursive: true });
      writeFileSync(
        join(repo, "navori.config.json"),
        JSON.stringify({
          name: "demo",
          engines: ["claude"],
          preset: "custom",
          harness: { scribeOwnsMarkdown: true },
        }),
      );
      writeFileSync(
        join(repo, ".navori/state/handoffs/impl_demo.json"),
        JSON.stringify({ feature: "demo", status: "DONE" }),
      );
      const run = spawnSync(
        RUST_BIN,
        ["handoff", "check", "demo", "--dir", ".navori/state/handoffs/", "--json"],
        { cwd: repo, encoding: "utf8" },
      );
      expect(run.status).toBe(2);
      const report = JSON.parse(run.stdout) as { status: string; failures: { check: string }[] };
      expect(report.status).toBe("findings");
      expect(report.failures.map((failure) => failure.check)).toEqual(["parse"]);
    } finally {
      rmSync(repo, { recursive: true, force: true });
      template.dispose();
    }
  });

  it("retains the neutral handoff root in the Codex render (R17)", () => {
    const adapted = adaptHarnessTextForCodex(block, codexConfig());
    expect(adapted).toContain("navori handoff check");
    expect(adapted).toContain("--dir .navori/state/handoffs");
    expect(adapted).not.toContain(".claude/progress");
  });
});

describe("scribe.md preflights the handoff before writing (R16, R17)", () => {
  it("scribeOwnsMarkdown ON runs --for scribe, --cwd and --json, and blocks without status ok", () => {
    const scribe = read("agents/scribe.md");
    expect(scribe).toContain("navori handoff check");
    expect(scribe).toContain("--for scribe");
    expect(scribe).toContain("--json");
    expect(scribe).toMatch(/BLOCKED/);
  });
});

describe("implementer.md registers head in the Closing report (R13)", () => {
  it('the JSON contract carries "head"', () => {
    const implementer = read("agents/implementer.md");
    expect(implementer).toContain('"head"');
  });
});

describe("orchestrator.md cross-references the block's rule without repeating it (R14)", () => {
  it("the scribe leg names the handoff check", () => {
    const orchestrator = read("agents/orchestrator.md");
    const scribeLeg = orchestrator.split("\n").find((line) => line.includes("scribe` leg")) ?? "";
    expect(scribeLeg).toMatch(/handoff/i);
  });
});

describe("settings-base.json pre-approves the command (R17)", () => {
  it("allows Bash(navori handoff check:*)", () => {
    const settings = JSON.parse(read("settings/settings-base.json")) as {
      permissions: { allow: string[] };
    };
    expect(settings.permissions.allow).toContain("Bash(navori handoff check:*)");
  });
});

describe("subagent-stop-handoff.sh stays advisory and in parity with REQUIRED_IMPL_KEYS (R17)", () => {
  const hook = read("hooks/subagent-stop-handoff.sh");

  it("never emits a blocking decision (stays advisory)", () => {
    // The doc comment SAYS "NEVER returns `decision: block`" in prose — that
    // phrase must not be confused with an actual emission. What would make
    // this hook blocking is a JSON payload with a quoted decision field.
    expect(hook).not.toMatch(/"decision"\s*:\s*"(block|deny)"/);
    expect(hook).not.toMatch(/"permissionDecision"\s*:\s*"deny"/);
  });

  it("its hardcoded required-key list matches REQUIRED_IMPL_KEYS exactly", () => {
    const match = /const required = \[([^\]]*)\];/.exec(hook);
    expect(match, "subagent-stop-handoff.sh's `required` array not found").not.toBeNull();
    const keys = (match?.[1] ?? "")
      .split(",")
      .map((k) => k.trim().replace(/^"|"$/g, ""))
      .filter(Boolean);
    expect(keys.sort()).toEqual([...REQUIRED_IMPL_KEYS].sort());
  });
});

describe("Spec 0036 migration guidance", () => {
  // Covers: R7, R10
  it("distinguishes checkout-local runtime state from versioned project knowledge", () => {
    const direction = readDoc("DIRECTION.md");
    expect(direction).toContain(".navori/state/handoffs/");
    expect(direction).toContain(".navori/state/hooks/");
    expect(direction).toContain("progress/current.md");
    expect(direction).toContain("progress/history.md");
    expect(direction).toContain(".navori/presets/");
  });

  // Covers: R7, R10, R11
  it("explains legacy handoffs, stamps, re-arming, and rollback without cleanup", () => {
    const extending = readDoc("EXTENDING.md");
    expect(extending).toContain(".claude/progress/");
    expect(extending).toContain(".codex/progress/");
    expect(extending).toContain(".navori/state/handoffs/");
    expect(extending).toContain("<git-common-dir>/navori/");
    expect(extending).toContain("--dir");
    expect(extending).toMatch(/one release/i);
    expect(extending).toMatch(/re-?arm once/i);
    expect(extending).toMatch(/roll back/i);
    // Covers: R11. engine-neutral-state-integration.test.ts verifies unchanged
    // legacy/neutral bytes and absence of cross-copies after hooks and rendering.
  });

  // Covers: R6
  it("states the trusted-local-writer boundary and concurrent redirect risk", () => {
    const extending = readDoc("EXTENDING.md");
    expect(extending).toMatch(/trusted local writer/i);
    expect(extending).toMatch(/concurrent changes/i);
    expect(extending).toMatch(/outside the checkout/i);
    expect(extending).toMatch(/cannot guarantee/i);
    expect(extending).toMatch(/carrera|race/i);
  });
});
