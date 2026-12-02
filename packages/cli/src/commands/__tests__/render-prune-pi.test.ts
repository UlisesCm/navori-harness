import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { existsSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { makeSandboxDirs } from "./prune-fixtures.ts";

/**
 * #1610: `render --prune` of a disabled Pi engine. A Pi hook or script is marker-managed shell
 * like any hook, so it goes through the same criterion as the rest: the blocks are cut around
 * the user's text, a block that does not pair keeps the file whole, and nothing re-judges that
 * verdict afterwards by authorship alone (`applyPiOwnership`).
 */

const home = vi.hoisted(() => ({ dir: "" }));
vi.mock(import("../../lib/primitives/home.ts"), () => ({ safeHomedir: () => home.dir }));

const { writeConfig } = await import("../../lib/config/config.ts");
const { runRender } = await import("../render.ts");

let cwd: string;

beforeEach(() => {
  ({ home: home.dir, cwd } = makeSandboxDirs("render-prune-pi"));
  writeConfig(join(cwd, "navori.config.json"), {
    name: "demo",
    engines: ["claude", "pi"],
    preset: "custom",
  });
  runRender(cwd, { dryRun: false });
  writeConfig(join(cwd, "navori.config.json"), {
    name: "demo",
    engines: ["claude"],
    preset: "custom",
  });
});

afterEach(() => {
  rmSync(cwd, { recursive: true, force: true });
  rmSync(home.dir, { recursive: true, force: true });
});

/** The first hook a Pi render left behind. */
function aHook(): string {
  const name = readdirSync(join(cwd, ".pi/navori/hooks")).find((n) => n.endsWith(".sh"));
  expect(name).toBeDefined();
  return `.pi/navori/hooks/${name}`;
}

describe("runRender --prune — Pi hooks and the user's text (#1610)", () => {
  it("cuts the blocks of a well-formed hook and keeps the user's line, with a backup", () => {
    const rel = aHook();
    const original = `${readFileSync(join(cwd, rel), "utf-8")}\n# mi nota\n`;
    writeFileSync(join(cwd, rel), original);

    const result = runRender(cwd, { dryRun: false, prune: true });

    const after = readFileSync(join(cwd, rel), "utf-8");
    expect(after).not.toContain("navori:managed");
    expect(after).toContain("# mi nota");
    expect(result.strippedEngineOutputs).toContain(rel);
    expect(result.prunedEngineOutputs).not.toContain(rel);
    expect(readFileSync(join(result.prunedBackupPath as string, rel), "utf-8")).toBe(original);
  });

  it("keeps a hook whose block does not pair, whole, even with a line of the user's", () => {
    const rel = aHook();
    const open = `${readFileSync(join(cwd, rel), "utf-8").replace(/# navori:managed end[^\n]*\n?/, "")}\n# mi nota\n`;
    writeFileSync(join(cwd, rel), open);

    const result = runRender(cwd, { dryRun: false, prune: true });

    expect(readFileSync(join(cwd, rel), "utf-8")).toBe(open);
    expect(result.prunedEngineOutputs).not.toContain(rel);
    expect(result.strippedEngineOutputs ?? []).not.toContain(rel);
    expect(result.keptEngineOutputs?.some((k) => k.path === rel && k.reason === "modified")).toBe(
      true,
    );
  });

  it("still deletes a pristine hook", () => {
    const rel = aHook();

    const result = runRender(cwd, { dryRun: false, prune: true });

    expect(existsSync(join(cwd, rel))).toBe(false);
    expect(result.prunedEngineOutputs).toContain(rel);
  });
});
