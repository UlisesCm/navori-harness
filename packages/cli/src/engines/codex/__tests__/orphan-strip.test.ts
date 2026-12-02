import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { mkdtempSync, rmSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { renderCodexEngine } from "../index.ts";
import { readCliVersion } from "../../../lib/render/bundled-assets.ts";
import { injectManagedSection } from "../../../lib/render/marker.ts";
import { strippedWarning } from "../../../lib/render/removable.ts";
import type { NavoriConfig } from "../../../lib/config/config.ts";

/**
 * #1610 — an orphan Codex file navori wrote is not deleted when the user also wrote text
 * outside the managed blocks: the blocks are cut and the text stays. Same orphan scans as
 * `retired-orphans.test.ts` (`collectOrphans`, shared by every prose engine).
 */

const CONFIG = {
  name: "codex-demo",
  engines: ["codex"],
  preset: "custom",
  version: "1.0.0",
  language: "es",
  branchBase: "main",
  commits: "conventional-es",
  qualityGate: { fast: "pnpm test", full: "pnpm test" },
} as unknown as NavoriConfig;

let cwd: string;

beforeEach(() => {
  cwd = mkdtempSync(join(tmpdir(), "navori-codex-strip-"));
});

afterEach(() => {
  rmSync(cwd, { recursive: true, force: true });
});

const block = (id: string, style: "shell" | "html"): string =>
  injectManagedSection(
    "",
    id,
    "cuerpo\n",
    { version: readCliVersion(), source: "@navori/core" },
    style,
  ).output;

describe("collectOrphans (shared) via Codex — strip (#1610)", () => {
  it("cuts the blocks of an orphan agent .toml and keeps the user's line, with a backup", () => {
    mkdirSync(join(cwd, ".codex/agents"), { recursive: true });
    const path = join(cwd, ".codex/agents", "ya-no-existe.toml");
    writeFileSync(path, `${block("ya-no-existe", "shell")}# mia\n`, "utf-8");

    const result = renderCodexEngine(cwd, CONFIG);

    expect(readFileSync(path, "utf-8")).toBe("# mia\n");
    expect(result.backupPath).not.toBeNull();
    expect(result.warnings).toContain(strippedWarning(".codex/agents/ya-no-existe.toml"));
  });

  it("deletes the same orphan when nothing but the block is left", () => {
    mkdirSync(join(cwd, ".codex/agents"), { recursive: true });
    const path = join(cwd, ".codex/agents", "ya-no-existe.toml");
    writeFileSync(path, block("ya-no-existe", "shell"), "utf-8");

    renderCodexEngine(cwd, CONFIG);

    expect(existsSync(path)).toBe(false);
  });

  it("cuts a skill file with no unit and keeps its directory", () => {
    const dir = join(cwd, ".agents/skills", "ya-no-existe-skill");
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "SKILL.md"), `${block("ya-no-existe-skill", "html")}# mia\n`, "utf-8");

    renderCodexEngine(cwd, CONFIG);

    expect(readFileSync(join(dir, "SKILL.md"), "utf-8")).toBe("# mia\n");
  });

  it("cuts an orphan openai.yaml with a user line and never removes its agents/ directory", () => {
    const first = renderCodexEngine(cwd, CONFIG);
    const anySkill = first.written
      .map((w) => w.path)
      .find((p) => p.endsWith("/SKILL.md") && p.includes(".agents/skills/"));
    const sidecarDir = join(cwd, anySkill!.slice(0, -"/SKILL.md".length), "agents");
    mkdirSync(sidecarDir, { recursive: true });
    const path = join(sidecarDir, "openai.yaml");
    writeFileSync(path, `${block("policy", "shell")}# mia\n`, "utf-8");

    renderCodexEngine(cwd, CONFIG);

    expect(readFileSync(path, "utf-8")).toBe("# mia\n");
  });

  it("keeps an orphan agent whose block is left open, untouched and reported", () => {
    mkdirSync(join(cwd, ".codex/agents"), { recursive: true });
    const path = join(cwd, ".codex/agents", "abierto.toml");
    const open = block("abierto", "shell").replace(/# navori:managed end[^\n]*\n/, "");
    writeFileSync(path, open, "utf-8");

    const result = renderCodexEngine(cwd, CONFIG);

    expect(readFileSync(path, "utf-8")).toBe(open);
    expect(result.warnings.some((w) => w.includes("abierto.toml"))).toBe(true);
  });
});
