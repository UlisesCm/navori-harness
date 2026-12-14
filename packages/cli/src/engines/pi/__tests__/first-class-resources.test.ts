import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { renderWithRust, type RenderRun } from "../../../__tests__/helpers/frozen-cli.ts";
import { minimalConfig, renderInto } from "../../../__tests__/helpers/rust-render.ts";

const dirs: string[] = [];

afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function config(engines: string[], localSkills: string[]): Record<string, unknown> {
  return minimalConfig({
    name: "pi-resources",
    engines,
    branchBase: "main",
    qualityGate: { fast: "bun test", full: "bun test" },
    project: { localSkills },
  });
}

function freshDir(): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-resources-")));
  dirs.push(dir);
  return dir;
}

/** The user's `.claude/skills/<id>/SKILL.md` source, as a seed file for a render. */
function source(id: string, description: string): Record<string, string> {
  return {
    [`.claude/skills/${id}/SKILL.md`]: `---\nname: ${id}\ndescription: ${description}\n---\n\n## Body\n\nProse the pointer never copies.\n`,
  };
}

/** What Pi's own pass wrote in a render run, by path. */
function piWritten(run: RenderRun): string[] {
  return (run.json.extraEngines ?? [])
    .filter((e) => e.engine === "pi")
    .flatMap((e) => e.written.map((w) => w.path));
}

const pointerPath = (cwd: string, id: string): string => join(cwd, `.agents/skills/${id}/SKILL.md`);
const pointerRel = (id: string): string => `.agents/skills/${id}/SKILL.md`;

describe("Pi local skill discovery", () => {
  // Covers: R9
  it("local skill discovery without duplicate body", () => {
    // Pi-only: a pointer to the user's source, never a copy of its body.
    const cwd = freshDir();
    const probe = source("probe", "Use when probing Pi discovery.");
    const sourceRel = ".claude/skills/probe/SKILL.md";
    const piOnly = config(["pi"], ["probe"]);
    const first = renderInto(cwd, piOnly, probe);
    const pointer = readFileSync(pointerPath(cwd, "probe"), "utf-8");
    expect(piWritten(first.run)).toContain(pointerRel("probe"));
    expect(pointer).toContain("name: probe");
    expect(pointer).toContain("Use when probing Pi discovery.");
    expect(pointer).toContain(".claude/skills/probe/SKILL.md");
    expect(pointer).not.toContain("Prose the pointer never copies.");
    expect(readFileSync(join(cwd, sourceRel), "utf-8")).toBe(probe[sourceRel]);

    // Dry-run reports what apply writes and touches nothing.
    const dryDir = freshDir();
    writeFileSync(join(dryDir, "navori.config.json"), JSON.stringify(piOnly, null, 2));
    mkdirSync(dirname(join(dryDir, sourceRel)), { recursive: true });
    writeFileSync(join(dryDir, sourceRel), probe[sourceRel] ?? "");
    const dry = renderWithRust(dryDir, []);
    expect(existsSync(pointerPath(dryDir, "probe"))).toBe(false);
    const real = renderInto(freshDir(), piOnly, probe);
    expect(piWritten(dry).sort()).toEqual(piWritten(real.run).sort());

    // Missing source: nothing is invented.
    const missing = freshDir();
    renderInto(missing, config(["pi"], ["ghost"]));
    expect(existsSync(pointerPath(missing, "ghost"))).toBe(false);

    // Foreign destination: untouched and warned.
    const foreign = freshDir();
    const foreignResult = renderInto(foreign, config(["pi"], ["mine"]), {
      ...source("mine", "Use when mine."),
      [pointerRel("mine")]: "user-owned skill\n",
    });
    expect(readFileSync(pointerPath(foreign, "mine"), "utf-8")).toBe("user-owned skill\n");
    expect(foreignResult.warnings.some((w) => w.includes(pointerRel("mine")))).toBe(true);

    // A plan skill with the same id wins over the local declaration.
    const collision = freshDir();
    renderInto(
      collision,
      config(["pi"], ["verify-before-done"]),
      source("verify-before-done", "Local copy that must lose."),
    );
    const planSkill = readFileSync(pointerPath(collision, "verify-before-done"), "utf-8");
    expect(planSkill).not.toContain("Local copy that must lose.");
    expect(planSkill).not.toContain("-local-pointer");

    // Retired id: pointer pruned with a backup.
    const retired = freshDir();
    renderInto(retired, config(["pi"], ["retiring"]), source("retiring", "Use while declared."));
    expect(existsSync(pointerPath(retired, "retiring"))).toBe(true);
    const pruned = renderInto(retired, config(["pi"], []));
    expect(existsSync(pointerPath(retired, "retiring"))).toBe(false);
    expect(pruned.backupPaths).not.toEqual([]);

    // Pi -> Pi+Codex -> Pi: one writer, byte-stable pointer.
    const transition = freshDir();
    renderInto(
      transition,
      config(["pi"], ["shared"]),
      source("shared", "Use when shared across engines."),
    );
    const piBytes = readFileSync(pointerPath(transition, "shared"), "utf-8");
    const piWithCodex = renderInto(transition, config(["pi", "codex"], ["shared"]));
    expect(piWritten(piWithCodex.run).some((path) => path.startsWith(".agents/skills/"))).toBe(
      false,
    );
    expect(readFileSync(pointerPath(transition, "shared"), "utf-8")).toBe(piBytes);
    const backToPi = renderInto(transition, config(["pi"], ["shared"]));
    expect(piWritten(backToPi.run)).not.toContain(pointerRel("shared"));
    expect(readFileSync(pointerPath(transition, "shared"), "utf-8")).toBe(piBytes);
  });
});
