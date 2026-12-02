import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { renderPiEngine } from "../index.ts";
import { readCliVersion } from "../../../lib/render/bundled-assets.ts";
import { injectManagedSection } from "../../../lib/render/marker.ts";
import type { NavoriConfig } from "../../../lib/config/config.ts";

/**
 * #1610 — an orphan Pi hook, script or skill navori wrote is not deleted when the user also
 * wrote text outside its managed blocks: the blocks are cut, the text stays and the run says so.
 */

const CONFIG = {
  name: "pi-demo",
  engines: ["pi"],
  preset: "custom",
  version: "1.0.0",
  language: "en",
  branchBase: "main",
  commits: "conventional-es",
  qualityGate: { fast: "pnpm test", full: "pnpm test" },
} as unknown as NavoriConfig;

let cwd: string;

beforeEach(() => {
  cwd = mkdtempSync(join(tmpdir(), "navori-pi-strip-"));
});

afterEach(() => {
  rmSync(cwd, { recursive: true, force: true });
});

const block = (id: string, style: "shell" | "html"): string =>
  injectManagedSection(
    "",
    id,
    "body\n",
    { version: readCliVersion(), source: "@navori/core" },
    style,
  ).output;

function place(rel: string, content: string): string {
  const path = join(cwd, rel);
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, content, "utf-8");
  return path;
}

describe("Pi orphan scans — the user's text outside the blocks (#1610)", () => {
  it("cuts an orphan hook around the user's line, reports it and keeps a backup", () => {
    const path = place(".pi/navori/hooks/ghost.sh", `${block("ghost-base", "shell")}# mine\n`);

    const result = renderPiEngine(cwd, CONFIG);

    expect(readFileSync(path, "utf-8")).toBe("# mine\n");
    expect(result.warnings.some((w) => w.includes("stripped .pi/navori/hooks/ghost.sh"))).toBe(
      true,
    );
    expect(result.backupPath).not.toBeNull();
  });

  it("deletes an orphan hook that holds only the block", () => {
    const path = place(".pi/navori/hooks/ghost.sh", block("ghost-base", "shell"));

    renderPiEngine(cwd, CONFIG);

    expect(existsSync(path)).toBe(false);
  });

  it("keeps an orphan script whose block is left open, whole", () => {
    const open = block("ghost-script", "shell").replace(/# navori:managed end[^\n]*\n?/, "");
    const path = place(".pi/navori/scripts/ghost.sh", `${open}# mine\n`);

    renderPiEngine(cwd, CONFIG);

    expect(readFileSync(path, "utf-8")).toBe(`${open}# mine\n`);
  });

  it("cuts an orphan skill with no unit around the user's line and keeps its directory", () => {
    const path = place(".agents/skills/ghost/SKILL.md", `${block("ghost-base", "html")}# mine\n`);

    renderPiEngine(cwd, CONFIG);

    expect(readFileSync(path, "utf-8")).toBe("# mine\n");
  });
});
