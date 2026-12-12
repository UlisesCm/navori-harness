import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { renderWithRust, type RenderJson } from "../../../__tests__/helpers/frozen-cli.ts";
import { scanOrphanedEngineOutputs } from "../../../lib/diagnose/health.ts";
import { NavoriConfigSchema } from "../../../lib/config/schema.ts";
import { commitWrites } from "../../shared/execute-plan.ts";
import { renderPiEngine } from "../index.ts";
import { serializePiAgent, serializePiManifest, serializePiSource } from "../owned-file.ts";

const dirs: string[] = [];
function freshDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "navori-pi-migration-"));
  dirs.push(dir);
  return dir;
}
function configFor(engines: string[]) {
  return NavoriConfigSchema.parse({
    name: "pi-migration",
    preset: "custom",
    engines,
    branchBase: "main",
    qualityGate: { fast: "bun test", full: "bun test" },
  });
}
/** Persist the config so the Rust `render --prune` can read it. */
function setEngines(dir: string, engines: string[]): void {
  writeFileSync(join(dir, "navori.config.json"), JSON.stringify(configFor(engines), null, 2));
}
/** Every regular file under the given roots, as `rel -> bytes`. */
function snapshot(dir: string, roots: string[]): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (rel: string): void => {
    const abs = join(dir, rel);
    if (!existsSync(abs)) return;
    if (statSync(abs).isDirectory()) {
      for (const name of readdirSync(abs).sort()) walk(`${rel}/${name}`);
    } else out[rel] = readFileSync(abs, "utf-8");
  };
  for (const root of roots) walk(root);
  return out;
}
const prune = (dir: string, dryRun: boolean, env?: NodeJS.ProcessEnv): RenderJson => {
  const run = renderWithRust(dir, dryRun ? ["--prune"] : ["--apply", "--prune"], env);
  expect(run.json.ok, run.stdout + run.stderr).toBe(true);
  return run.json;
};
const pruned = (result: RenderJson): string[] => (result.prunedEngineOutputs ?? []).sort();
/** Whether some backup under `root` holds `rel` (the store nests them by repo and timestamp). */
function backedUp(root: string, rel: string): boolean {
  const walk = (abs: string): boolean =>
    statSync(abs).isDirectory()
      ? readdirSync(abs).some((name) => walk(join(abs, name)))
      : abs.endsWith(`/${rel}`);
  return existsSync(root) && walk(root);
}
const SCOUT = ".pi/agents/scout.md";

/** Only the guard's exact target union and its dependent managed hash may change. */
function expectInventoryOnlyChange(
  before: Record<string, string>,
  after: Record<string, string>,
  engine: "claude" | "codex",
): void {
  const guard = `.${engine}/hooks/guard-destructive.sh`;
  const inventory = /^nv_owned_paths='([^']*)'$/m;
  const oldPaths = inventory.exec(before[guard]!)?.[1]?.split("\n");
  const newPaths = inventory.exec(after[guard]!)?.[1]?.split("\n");
  expect(oldPaths).toBeDefined();
  expect(newPaths).toEqual(
    oldPaths?.filter((path) =>
      engine === "claude"
        ? path.startsWith(".claude/") || path === "CLAUDE.md"
        : !path.startsWith(".pi/"),
    ),
  );
  expect(oldPaths?.some((path) => path.startsWith(".pi/"))).toBe(true);
  expect(after[guard]).not.toBe(before[guard]);
  // The guard is natively signed (#1880) and the hand-edited copy loses its signature and native
  // wrapper on render (exact conformity), so only the shell body is compared.
  const normalize = (content: string): string =>
    content
      .replace(/^# navori:native-hook [^\n]*\n/, "")
      .replace(/# navori:native-runtime start\n[\s\S]*?# navori:native-runtime end\n/, "")
      .replace(inventory, "nv_owned_paths='<inventory>'")
      .replace(/(id="guard-destructive-base" hash=")[a-f0-9]+"/, '$1<hash>"');
  // The settings entry for the guard follows it: native while signed, shell once it is not.
  const settings = ".claude/settings.json";
  const guardCommand =
    /"command": "f=\\"\$CLAUDE_PROJECT_DIR\/\.claude\/hooks\/guard-destructive\.sh\\"[^\n]*"/;
  const normalizeSettings = (content: string | undefined): string | undefined =>
    content?.replace(guardCommand, '"command": "<guard>"');
  // `render --prune` is delegated to the frozen TS, which predates the retired-role arm of the
  // engram policy (divergence `engram-retired-role-deny`, #2041); the native render has it.
  const engramGuard = ".codex/hooks/engram-write-guard.sh";
  const normalizeEngram = (content: string | undefined): string | undefined =>
    content
      ?.replace(/^ {4}publisher\) : ;;\n/m, "")
      .replace(/(id="engram-write-guard-base" hash=")[a-f0-9]+"/, '$1<hash>"');
  const withSettings = (files: Record<string, string>): Record<string, string | undefined> => ({
    ...files,
    [guard]: normalize(files[guard]!),
    [settings]: normalizeSettings(files[settings]),
    ...(engramGuard in files ? { [engramGuard]: normalizeEngram(files[engramGuard]) } : {}),
  });
  expect(withSettings(after)).toEqual(withSettings(before));
}

afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("owned upgrade disable and other-engine preservation", () => {
  // Covers: R11
  it("keeps Pi's shared skills and AGENTS.md out of the orphan scan and the prune", () => {
    const dir = freshDir();
    setEngines(dir, ["pi"]);
    expect(renderWithRust(dir).json.ok).toBe(true);
    const before = snapshot(dir, [".pi", ".agents", "AGENTS.md"]);
    expect(Object.keys(before).some((p) => p.startsWith(".agents/skills/"))).toBe(true);
    expect(before["AGENTS.md"]).toContain("navori:managed");

    expect(scanOrphanedEngineOutputs(dir, configFor(["pi"]))).toEqual([]);
    const result = prune(dir, false);
    expect(result.ok).toBe(true);
    expect(pruned(result)).toEqual([]);
    expect(snapshot(dir, [".pi", ".agents", "AGENTS.md"])).toEqual(before);
  });

  // Covers: R11
  it("upgrades 0040-shaped owned resources and preserves edited or colliding ones", () => {
    const dir = freshDir();
    const legacyAgents = ["scout", "implementer", "reviewer"];
    mkdirSync(join(dir, ".pi/agents"), { recursive: true });
    mkdirSync(join(dir, ".pi/extensions"), { recursive: true });
    // 0040 shape: three roles, no `model`, no `controls`, a smaller extension, no AGENTS.md.
    writeFileSync(
      join(dir, ".pi/navori.json"),
      serializePiManifest({ schemaVersion: 1, agents: legacyAgents }),
    );
    writeFileSync(
      join(dir, ".pi/extensions/navori.ts"),
      serializePiSource("export default function navori(): void {}\n"),
    );
    for (const name of legacyAgents) {
      writeFileSync(
        join(dir, `.pi/agents/${name}.md`),
        serializePiAgent({
          name,
          description: `legacy ${name}`,
          tools: ["read", "write"],
          instructions: `Legacy ${name} instructions.`,
        }),
      );
    }
    // An edited role blocks the whole generation: nothing is half-upgraded.
    const editedRepo = freshDir();
    cpSync(dir, editedRepo, { recursive: true });
    const edited = `${readFileSync(join(editedRepo, SCOUT), "utf-8")}user note\n`;
    writeFileSync(join(editedRepo, SCOUT), edited);
    const blocked = renderPiEngine(editedRepo, configFor(["pi"]));
    expect(blocked.written.some((w) => w.path.startsWith(".pi/"))).toBe(false);
    expect(readFileSync(join(editedRepo, SCOUT), "utf-8")).toBe(edited);
    expect(blocked.skipped.map((s) => s.path)).toContain(SCOUT);
    expect(readFileSync(join(editedRepo, ".pi/navori.json"), "utf-8")).not.toContain("controls");

    const result = renderPiEngine(dir, configFor(["pi"]));
    const status = (path: string) => result.written.find((w) => w.path === path)?.status;
    expect(status(".pi/navori.json")).toBe("updated");
    expect(status(".pi/extensions/navori.ts")).toBe("updated");
    expect(status(SCOUT)).toBe("updated");
    expect(status(".pi/agents/implementer.md")).toBe("updated");
    expect(status(".pi/agents/reviewer.md")).toBe("updated");
    expect(status("AGENTS.md")).toBe("created");
    expect(JSON.parse(readFileSync(join(dir, ".pi/navori.json"), "utf-8"))).toHaveProperty(
      "controls",
    );
    expect(existsSync(join(dir, ".pi/agents/scribe.md"))).toBe(false);
    // Idempotent once upgraded.
    expect(renderPiEngine(dir, configFor(["pi"])).written).toEqual([]);

    // A foreign file where the extension goes is a collision: preserved, not replaced.
    const collided = freshDir();
    mkdirSync(join(collided, ".pi/extensions"), { recursive: true });
    writeFileSync(join(collided, ".pi/extensions/navori.ts"), "// mine\n");
    const second = renderPiEngine(collided, configFor(["pi"]));
    expect(readFileSync(join(collided, ".pi/extensions/navori.ts"), "utf-8")).toBe("// mine\n");
    expect(second.skipped.map((s) => s.path)).toContain(".pi/extensions/navori.ts");
  });

  // Covers: R11
  it("disabling Pi prunes only owned .pi resources, with backup, and matches the dry run", () => {
    const dir = freshDir();
    setEngines(dir, ["pi"]);
    expect(renderWithRust(dir).json.ok).toBe(true);
    const editedPath = join(dir, SCOUT);
    const edited = `${readFileSync(editedPath, "utf-8")}user note\n`;
    writeFileSync(editedPath, edited);
    writeFileSync(join(dir, ".pi/settings.json"), '{"mine":true}\n');
    writeFileSync(join(dir, ".pi/agents/mine.md"), "# my own agent\n");
    mkdirSync(join(dir, ".agents/skills/mine"), { recursive: true });
    writeFileSync(join(dir, ".agents/skills/mine/SKILL.md"), "my skill\n");

    setEngines(dir, ["cursor"]);
    const preview = prune(dir, true);
    expect(existsSync(join(dir, ".pi/navori.json"))).toBe(true);
    const planned = pruned(preview);
    expect(planned).toEqual(
      expect.arrayContaining([
        ".pi/navori.json",
        ".pi/extensions/navori.ts",
        ".pi/agents/implementer.md",
        ".pi/agents/reviewer.md",
        "AGENTS.md",
      ]),
    );

    const backups = freshDir();
    const applied = prune(dir, false, { ...process.env, NAVORI_BACKUP_ROOT: backups });
    expect(pruned(applied)).toEqual(planned);
    for (const rel of planned) {
      expect(existsSync(join(dir, rel))).toBe(false);
      expect(backedUp(backups, rel), rel).toBe(true);
    }
    // Edited, foreign and user-owned content survives.
    expect(readFileSync(editedPath, "utf-8")).toBe(edited);
    expect(readFileSync(join(dir, ".pi/settings.json"), "utf-8")).toBe('{"mine":true}\n');
    expect(readFileSync(join(dir, ".pi/agents/mine.md"), "utf-8")).toBe("# my own agent\n");
    expect(readFileSync(join(dir, ".agents/skills/mine/SKILL.md"), "utf-8")).toBe("my skill\n");
    expect(applied.keptEngineOutputs).toEqual(
      expect.arrayContaining([
        { path: SCOUT, reason: "modified" },
        { path: ".pi/settings.json", reason: "foreign" },
      ]),
    );
  });

  // Covers: R11
  it("Pi+Codex to Codex changes only the guard inventory and preserves other bytes", () => {
    const dir = freshDir();
    setEngines(dir, ["codex", "pi"]);
    expect(renderWithRust(dir).json.ok).toBe(true);
    const guard = join(dir, ".codex/hooks/guard-destructive.sh");
    writeFileSync(guard, `${readFileSync(guard, "utf-8")}\n# my guard note\n`);
    const owned = [".agents", ".codex", "AGENTS.md"];
    const before = snapshot(dir, owned);
    expect(Object.keys(before).some((p) => p.startsWith(".agents/skills/"))).toBe(true);
    expect(existsSync(join(dir, ".pi/navori.json"))).toBe(true);

    setEngines(dir, ["codex"]);
    const applied = prune(dir, false);
    expect(applied.prunedEngineOutputs ?? []).not.toContainEqual(
      expect.stringMatching(/^(\.agents|\.codex|AGENTS\.md)/),
    );
    expectInventoryOnlyChange(before, snapshot(dir, owned), "codex");
    expect(existsSync(join(dir, ".pi/navori.json"))).toBe(false);
  });

  // Covers: R11
  it("Pi+Claude to Claude changes only the guard inventory and preserves other bytes", () => {
    const dir = freshDir();
    setEngines(dir, ["claude", "pi"]);
    expect(renderWithRust(dir).json.ok).toBe(true);
    const guard = join(dir, ".claude/hooks/guard-destructive.sh");
    writeFileSync(guard, `${readFileSync(guard, "utf-8")}\n# my guard note\n`);
    const owned = [".claude", "CLAUDE.md"];
    const before = snapshot(dir, owned);
    expect(Object.keys(before).length).toBeGreaterThan(0);

    setEngines(dir, ["claude"]);
    prune(dir, false);
    expectInventoryOnlyChange(before, snapshot(dir, owned), "claude");
    expect(existsSync(join(dir, ".pi/navori.json"))).toBe(false);
  });

  // Covers: R11
  it("reports completed and unfinished Pi paths when the commit fails midway", () => {
    const dir = freshDir();
    writeFileSync(join(dir, "blocked"), "not a directory");
    expect(() =>
      commitWrites({
        pending: [
          {
            path: join(dir, ".pi/navori.json"),
            relPath: ".pi/navori.json",
            content: "{}\n",
            status: "created",
          },
          {
            path: join(dir, "blocked/second.json"),
            relPath: "blocked/second.json",
            content: "{}\n",
            status: "created",
          },
        ],
        removals: [],
        cwd: dir,
        engineLabel: "Pi Coding Agent",
      }),
    ).toThrow(/Completed: \.pi\/navori\.json; unfinished: blocked\/second\.json/);
  });
});
