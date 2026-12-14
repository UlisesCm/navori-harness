import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  cliVersion,
  managedSection,
  minimalConfig,
  renderInto,
  type RenderedHarness,
} from "../../../__tests__/helpers/rust-render.ts";

/**
 * #1610 — an orphan Pi hook, script or skill navori wrote is not deleted when the user also
 * wrote text outside its managed blocks: the blocks are cut, the text stays and the run says so.
 */

const CONFIG = minimalConfig({ name: "pi-demo", engines: ["pi"], language: "en" });

let cwd: string;

beforeEach(() => {
  cwd = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-strip-")));
});

afterEach(() => {
  rmSync(cwd, { recursive: true, force: true });
});

const block = (id: string, style: "shell" | "html"): string =>
  managedSection(id, "body\n", cliVersion(), style);

/** Renders `CONFIG` into `cwd` with `rel` seeded first, as a leftover from an earlier render. */
function renderWith(rel: string, content: string): RenderedHarness {
  return renderInto(cwd, CONFIG, { [rel]: content });
}

describe("Pi orphan scans — the user's text outside the blocks (#1610)", () => {
  it("cuts an orphan hook around the user's line, reports it and keeps a backup", () => {
    const rel = ".pi/navori/hooks/ghost.sh";
    const rendered = renderWith(rel, `${block("ghost-base", "shell")}# mine\n`);

    expect(readFileSync(join(cwd, rel), "utf-8")).toBe("# mine\n");
    expect(
      [...rendered.warnings, rendered.run.stdout, rendered.run.stderr].some((w) =>
        w.includes("stripped .pi/navori/hooks/ghost.sh"),
      ),
    ).toBe(true);
    expect(rendered.backupPaths).not.toEqual([]);
  });

  it("deletes an orphan hook that holds only the block", () => {
    renderWith(".pi/navori/hooks/ghost.sh", block("ghost-base", "shell"));

    expect(existsSync(join(cwd, ".pi/navori/hooks/ghost.sh"))).toBe(false);
  });

  it("keeps an orphan script whose block is left open, whole", () => {
    const open = block("ghost-script", "shell").replace(/# navori:managed end[^\n]*\n?/, "");
    renderWith(".pi/navori/scripts/ghost.sh", `${open}# mine\n`);

    expect(readFileSync(join(cwd, ".pi/navori/scripts/ghost.sh"), "utf-8")).toBe(`${open}# mine\n`);
  });

  it("cuts an orphan skill with no unit around the user's line and keeps its directory", () => {
    renderWith(".agents/skills/ghost/SKILL.md", `${block("ghost-base", "html")}# mine\n`);

    expect(readFileSync(join(cwd, ".agents/skills/ghost/SKILL.md"), "utf-8")).toBe("# mine\n");
  });
});
