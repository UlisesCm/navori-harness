import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { NavoriConfigSchema, type NavoriConfig } from "../../lib/config/schema.ts";
import {
  extractManagedContent,
  computeManagedHash,
  readMarkerAttrs,
} from "../../lib/render/marker.ts";
import { prepareCodexEngine, renderCodexEngine, planCodexSkills } from "../codex/index.ts";
import { OwnedPathInventory } from "../shared/owned-path-inventory.ts";
import { prepareClaudeEngine } from "../claude/index.ts";
import { preparePiEngine } from "../pi/index.ts";

let cwd: string;
beforeEach((): void => {
  cwd = mkdtempSync(join(tmpdir(), "codex-owned-"));
});
afterEach((): void => {
  rmSync(cwd, { recursive: true, force: true });
});

/** A single target with all script owners and plugin composition enabled. */
function mixedConfig(): NavoriConfig {
  return NavoriConfigSchema.parse({ ...config(), engines: ["claude", "codex", "pi"] });
}

describe("T6 target ownership", (): void => {
  // Covers: R8
  it("keeps direct owners effect-free until sealed and retains mixed plugin targets", (): void => {
    const inventory = new OwnedPathInventory();
    const cfg = mixedConfig();
    const claude = prepareClaudeEngine(cwd, cfg, { inventory });
    const pi = preparePiEngine(cwd, cfg, { inventory });
    expect(() => claude.finalize()).toThrow("not sealed");
    expect(() => pi.finalize()).toThrow("not sealed");
    expect(readdirSync(cwd)).toEqual([]);
    inventory.seal();
    for (const owner of [claude, pi]) {
      const guard = owner
        .finalize()
        .pending.find((write) => write.relPath.endsWith("/guard-destructive.sh"))!;
      expectGuard(guard.content, inventory.requireSealed().value);
      expect(guard.content).toContain('id="tgrep-search-lane"');
    }
  });

  // Covers: R8
  it("registers the single eligible Pi context writer and excludes vetoed new resources", (): void => {
    const cfg = NavoriConfigSchema.parse({ ...config(), engines: ["pi"] });
    mkdirSync(join(cwd, ".pi"));
    writeFileSync(join(cwd, ".pi/navori.json"), "User manifest\n");
    const owner = preparePiEngine(cwd, cfg);
    const paths = owner.inventory.seal().paths;
    expect(paths).toContain("AGENTS.md");
    expect(paths).not.toContain(".pi/navori.json");
    expect(paths).not.toContain(".pi/extensions/navori.ts");
    owner.finalize();
    owner.commit();
    expect(existsSync(join(cwd, "AGENTS.md"))).toBe(true);
    expect(existsSync(join(cwd, ".pi/extensions/navori.ts"))).toBe(false);
    expect(readFileSync(join(cwd, ".pi/navori.json"), "utf-8")).toBe("User manifest\n");
  });
});

function config(): NavoriConfig {
  return NavoriConfigSchema.parse({
    name: "owned-paths",
    engines: ["codex"],
    preset: "custom",
    plugins: { engram: { enabled: true }, tgrep: { enabled: true } },
    qualityGate: { fast: "true", full: "true" },
  });
}

const GUARD = ".codex/hooks/guard-destructive.sh";

/** Check the base hash independently from plugin sub-block composition. */
function expectGuard(content: string, value: string): void {
  const body = extractManagedContent(content, "guard-destructive-base", "shell");
  expect(body).not.toBeNull();
  expect(body).toContain(`nv_owned_paths='${value}'`);
  expect(readMarkerAttrs(content, "guard-destructive-base", "shell")?.existingHash).toBe(
    computeManagedHash(body!),
  );
  expect(content).not.toContain("{{shq:navoriOwnedPaths}}");
}

describe("Codex owned destination owner seam", (): void => {
  // Covers: R8
  it("requires sealing and finalization before any write and composes the full shared union", (): void => {
    const inventory = new OwnedPathInventory();
    const prepared = prepareCodexEngine(cwd, config(), { inventory });
    expect(readdirSync(cwd)).toEqual([]);
    expect(() => prepared.commit()).toThrow("finalized");
    expect(() => prepared.finalize()).toThrow("not sealed");
    inventory.observe(".pi/extensions/navori.ts", "missing");
    inventory.observe("foreign.txt", "foreign");
    const sealed = inventory.seal();
    const final = prepared.finalize();
    expect(prepared.finalize()).toBe(final);
    expect(readdirSync(cwd)).toEqual([]);
    const guard = final.pending.find((write) => write.relPath === GUARD)!;
    expectGuard(guard.content, sealed.value);
    expect(guard.content).toContain('id="tgrep-search-lane"');
    expect(sealed.paths).toContain(".pi/extensions/navori.ts");
    expect(sealed.paths).toContain(".codex/scripts/guard-search-routing.sh");
    expect(sealed.paths).not.toContain("foreign.txt");
    expect(() => inventory.observe("late", "missing")).toThrow("sealed");
    prepared.commit();
    expect(readFileSync(join(cwd, GUARD), "utf-8")).toBe(guard.content);
  });

  // Covers: R8
  it("keeps direct preview effect-free and direct render stable on the second invocation", (): void => {
    const cfg = config();
    const preview = renderCodexEngine(cwd, cfg, { dryRun: true });
    expect(preview.written.length).toBeGreaterThan(0);
    expect(readdirSync(cwd)).toEqual([]);
    renderCodexEngine(cwd, cfg);
    const prepared = prepareCodexEngine(cwd, cfg);
    const sealed = prepared.inventory.seal();
    prepared.finalize();
    expectGuard(readFileSync(join(cwd, GUARD), "utf-8"), sealed.value);
    expect(prepared.commit().written).toEqual([]);
    expect(renderCodexEngine(cwd, cfg, { dryRun: true }).written).toEqual([]);
  });

  // Covers: R8
  it("retains main and hoisted placements, user-skill decisions and foreign exclusions", (): void => {
    const cfg = config();
    const source = planCodexSkills(cwd, cfg, { repoRoot: cwd }).skills[0]!;
    cfg.project = NavoriConfigSchema.parse({
      ...cfg,
      project: { localSkills: ["local", "foreign"] },
    }).project;
    for (const id of ["local", "foreign"]) {
      mkdirSync(join(cwd, `.claude/skills/${id}`), { recursive: true });
      writeFileSync(
        join(cwd, `.claude/skills/${id}/SKILL.md`),
        "---\nname: local\ndescription: local\n---\nLocal source\n",
      );
    }
    mkdirSync(join(cwd, ".agents/skills/foreign"), { recursive: true });
    writeFileSync(join(cwd, ".agents/skills/foreign/SKILL.md"), "User owned\n");
    mkdirSync(join(cwd, ".codex/agents"), { recursive: true });
    writeFileSync(join(cwd, ".codex/agents/reviewer.toml"), 'name = "reviewer"\n');
    const prepared = prepareCodexEngine(cwd, cfg, {
      rootHoist: { skills: [{ id: "workspace-copy", source, config: cfg }], pruneCandidates: [] },
    });
    const paths = prepared.inventory.seal().paths;
    expect(paths).toContain(".agents/skills/workspace-copy/SKILL.md");
    expect(paths).toContain(".agents/skills/local/SKILL.md");
    expect(paths).not.toContain(".agents/skills/foreign/SKILL.md");
    expect(paths).not.toContain(".codex/agents/reviewer.toml");
    const final = prepared.finalize();
    expectGuard(final.pending.find((write) => write.relPath === GUARD)!.content, paths.join("\n"));
    expect(existsSync(join(cwd, ".agents/skills/workspace-copy"))).toBe(false);
  });

  // Covers: R8
  it("includes edited and newer owned blocks without granting overwrite permission", (): void => {
    const cfg = config();
    renderCodexEngine(cwd, cfg);
    const guardPath = join(cwd, GUARD);
    const edited = readFileSync(guardPath, "utf-8").replace("nv_owned_paths=", "nv_edited_paths=");
    writeFileSync(guardPath, edited);
    const configPath = join(cwd, ".codex/config.toml");
    writeFileSync(
      configPath,
      readFileSync(configPath, "utf-8")
        .replace(/version="[^"]+"/, 'version="999.0.0"')
        .replace("[features]", "# changed\n[features]"),
    );
    const prepared = prepareCodexEngine(cwd, cfg);
    const sealed = prepared.inventory.seal();
    expect(sealed.paths).toContain(GUARD);
    expect(sealed.paths).toContain(".codex/config.toml");
    const final = prepared.finalize();
    expect(final.skipped).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ path: GUARD, status: "user-modified-skipped" }),
        expect.objectContaining({ path: ".codex/config.toml", status: "downgrade-skipped" }),
      ]),
    );
    const resolution = final.skipped.find((skip) => skip.path === GUARD)?.resolution;
    expect(resolution).toBeDefined();
    expectGuard(resolution!.content, sealed.value);
    prepared.commit();
    expect(readFileSync(guardPath, "utf-8")).toBe(edited);
  });

  // Covers: R8
  it("retains workspace omissions and does not select root scripts or local pointers", (): void => {
    const cfg = config();
    const omitted = new Set(
      planCodexSkills(cwd, cfg, { repoRoot: cwd }).skills.map((skill) => skill.id),
    );
    const prepared = prepareCodexEngine(cwd, cfg, {
      repoRoot: join(cwd, ".."),
      harnessScope: "root",
      workspaceSkills: { omitted, prune: false },
    });
    expect(prepared.inventory.seal().paths).toEqual(["AGENTS.md"]);
    prepared.finalize();
    expect(readdirSync(cwd)).toEqual([]);
    prepared.commit();
    expect(readdirSync(cwd)).toEqual(["AGENTS.md"]);
  });

  // Covers: R8
  it("rejects a changed hoisted basis without writing any main plan", (): void => {
    const cfg = config();
    const source = planCodexSkills(cwd, cfg, { repoRoot: cwd }).skills[0]!;
    const prepared = prepareCodexEngine(cwd, cfg, {
      rootHoist: { skills: [{ id: "workspace-copy", source, config: cfg }], pruneCandidates: [] },
    });
    mkdirSync(join(cwd, ".agents/skills/workspace-copy"), { recursive: true });
    writeFileSync(join(cwd, ".agents/skills/workspace-copy/SKILL.md"), "Changed\n");
    prepared.inventory.seal();
    expect(() => prepared.finalize()).toThrow("Prepared destination changed");
    expect(() => prepared.commit()).toThrow("finalized");
    expect(existsSync(join(cwd, ".codex"))).toBe(false);
  });
});
