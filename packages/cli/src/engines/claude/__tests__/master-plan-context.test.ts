import { afterEach, describe, expect, it, beforeAll, afterAll } from "vitest";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { buildClaudeSettings } from "../build-settings.ts";
import { expandHookIncludes } from "../../../lib/render/hook-includes.ts";
import { interpolate } from "../../../lib/render/interpolate.ts";
import type { NavoriConfig } from "../../../lib/config/config.ts";
import { emptyRepo, type RepoTemplate } from "../../../__tests__/helpers/repo-template.ts";

/** Repos built once per file and copied per case (spec 0055 D7). */
let repoTplMaster: RepoTemplate;
beforeAll(() => {
  repoTplMaster = emptyRepo({ branch: "master" });
});
afterAll(() => {
  repoTplMaster.dispose();
});

const config = {
  name: "test",
  engines: ["claude"],
  preset: "custom",
  version: "1.0.0",
  language: "es",
  branchBase: "main",
  commits: "conventional-es",
  sdd: { specsDir: "specs" },
} as unknown as NavoriConfig;
const asset = resolve(
  import.meta.dirname,
  "../../../../../core/core-assets/hooks/master-plan-context.sh",
);
const dirs: string[] = [];

afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function fixture(): { dir: string; script: string; bin: string } {
  const dir = mkdtempSync(join(tmpdir(), "navori-master-hook-"));
  dirs.push(dir);
  const bin = join(dir, "bin");
  mkdirSync(bin);
  const script = join(dir, "hook.sh");
  writeFileSync(script, interpolate(expandHookIncludes(readFileSync(asset, "utf8")), config));
  return { dir, script, bin };
}

function run(
  shell: string,
  f: { dir: string; script: string; bin: string },
): { status: number | null; stdout: string } {
  const result = spawnSync(shell, [f.script], {
    input: "{}",
    encoding: "utf8",
    env: { ...process.env, CLAUDE_PROJECT_DIR: f.dir, PATH: `${f.bin}:/usr/bin:/bin` },
  });
  return { status: result.status, stdout: result.stdout };
}

for (const shell of ["bash", "zsh"]) {
  describe(`master-plan SessionStart (${shell})`, () => {
    // Covers: R38, R39, R54
    it("registers only with the flag and emits a bounded status line", () => {
      const off = JSON.stringify(buildClaudeSettings(config, []));
      const on = JSON.stringify(
        buildClaudeSettings({ ...config, harness: { masterPlan: true } } as NavoriConfig, []),
      );
      expect(off).not.toContain("master-plan-context.sh");
      expect(on).toContain("master-plan-context.sh");
      const f = fixture();
      writeFileSync(
        join(f.bin, "navori"),
        "#!/bin/sh\nprintf 'Plan maestro — etapa 01-mvp: parte P1.\\n'\n",
        { mode: 0o755 },
      );
      const result = run(shell, f);
      expect(result.status).toBe(0);
      expect(result.stdout).toContain("etapa 01-mvp: parte P1");
      expect(result.stdout).not.toContain("INDEX.md");
    });

    // Covers: R38, R54
    it("offers migrate for an open v1 stage when status fails or exceeds budget, and is silent otherwise", () => {
      const f = fixture();
      writeFileSync(join(f.bin, "navori"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
      expect(run(shell, f).stdout).toBe("");
      mkdirSync(join(f.dir, "specs/_master"), { recursive: true });
      const registry = join(f.dir, "specs/_master/index.json");
      writeFileSync(registry, '{"version":1,"stages":[{"number":1,"state":"cerrada"}]}\n');
      expect(run(shell, f).stdout).toBe("");
      writeFileSync(registry, '{"version":1,"stages":[{"number":1,"state":"activa"}]}\n');
      const offered = run(shell, f);
      expect(offered.status).toBe(0);
      expect(offered.stdout).toContain("navori master migrate");
      expect(offered.stdout).not.toContain("STATUS.md");
      writeFileSync(join(f.bin, "navori"), "#!/bin/sh\nprintf '%0700d' 0\n", { mode: 0o755 });
      expect(run(shell, f).stdout).toContain("navori master migrate");
    });

    // Covers: R38
    it("with a v2 PLAN.md prints the local line, else points at PLAN.md before the v1 registry", () => {
      const f = fixture();
      mkdirSync(join(f.dir, "specs/_plan"), { recursive: true });
      writeFileSync(join(f.dir, "specs/_plan/PLAN.md"), "# Plan: demo\n");
      mkdirSync(join(f.dir, "specs/_master"), { recursive: true });
      writeFileSync(
        join(f.dir, "specs/_master/index.json"),
        '{"version":1,"stages":[{"number":1,"state":"activa"}]}\n',
      );
      writeFileSync(
        join(f.bin, "navori"),
        "#!/bin/sh\nprintf 'Plan maestro — estado local, sin fetch: 1 en curso.\\n'\n",
        { mode: 0o755 },
      );
      expect(run(shell, f).stdout).toContain("estado local, sin fetch");
      writeFileSync(join(f.bin, "navori"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
      const pointer = run(shell, f);
      expect(pointer.status).toBe(0);
      expect(pointer.stdout).toContain("specs/_plan/PLAN.md");
      expect(pointer.stdout).not.toContain("migrate");
    });

    // Covers: R38, R54
    it("never interprets the registry as shell and still offers without the binary", () => {
      const f = fixture();
      mkdirSync(join(f.dir, "specs/_master"), { recursive: true });
      writeFileSync(
        join(f.dir, "specs/_master/index.json"),
        '"activa" $(touch /tmp/bad) `touch /tmp/bad2`\n',
      );
      const result = run(shell, f);
      expect(result.status).toBe(0);
      expect(result.stdout).toContain("navori master migrate");
      expect(result.stdout).not.toContain("touch");
      expect(result.stdout).toContain("menciónalo");
    });
  });
}

// Covers: R21 — the Codex copy has no CLAUDE_PROJECT_DIR and finds the repo root from git.
describe("master-plan SessionStart installed for Codex", () => {
  it("resolves the repo root from a subdirectory without CLAUDE_PROJECT_DIR", () => {
    const f = fixture();
    const hooks = join(f.dir, ".codex/hooks");
    mkdirSync(hooks, { recursive: true });
    const script = join(hooks, "master-plan-context.sh");
    writeFileSync(script, readFileSync(f.script, "utf8"));
    mkdirSync(join(f.dir, "specs/_master"), { recursive: true });
    writeFileSync(
      join(f.dir, "specs/_master/index.json"),
      '{"version":1,"stages":[{"number":1,"state":"activa"}]}\n',
    );
    mkdirSync(join(f.dir, "sub"));
    repoTplMaster.copyInto(f.dir);
    const env: NodeJS.ProcessEnv = { ...process.env, PATH: `${f.bin}:/usr/bin:/bin` };
    delete env.CLAUDE_PROJECT_DIR;
    const result = spawnSync("bash", [script], {
      cwd: join(f.dir, "sub"),
      input: "{}",
      encoding: "utf8",
      env,
    });
    expect(result.status).toBe(0);
    expect(result.stdout).toContain("navori master migrate");
  });
});
