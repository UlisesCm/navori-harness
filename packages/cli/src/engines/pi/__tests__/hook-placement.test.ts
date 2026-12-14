import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { renderWithRust } from "../../../__tests__/helpers/frozen-cli.ts";
import {
  minimalConfig,
  renderFresh,
  renderInto,
  type RenderedHarness,
} from "../../../__tests__/helpers/rust-render.ts";
import { ownsPiManifest, serializePiManifest } from "./helpers/pi-owned.ts";
import { piSkipped, piWritten } from "./helpers/pi-run.ts";

// The bindings come from the real table the Rust render ships (a one-off `hookBindings` option no
// longer exists): `guard-destructive` and `quality-gate-pre-commit` are rows of it, and the
// quality gate row is conditioned on `qualityGate.fast`. The strict validation of the manifest
// (hook shape, v1 upgrade, newer schema) is asserted by `crates/navori-core/tests/pi_owned_strict.rs`.

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const base = {
  name: "pi-placement",
  engines: ["pi"],
  qualityGate: { fast: "bun test", full: "bun test" },
};
/** The Pi-only config, with `overrides` on top; `qualityGate: undefined` leaves the gate out. */
const configWith = (overrides: Record<string, unknown> = {}): Record<string, unknown> =>
  minimalConfig({ ...base, ...overrides });
const GUARD = "guard-destructive";
const GATE = "quality-gate-pre-commit";
const HOOK = `.pi/navori/hooks/${GUARD}.sh`;
const GATE_HOOK = `.pi/navori/hooks/${GATE}.sh`;

const fresh = (config: Record<string, unknown>): RenderedHarness => {
  const rendered = renderFresh(config);
  dirs.push(rendered.cwd);
  return rendered;
};
interface Manifest {
  schemaVersion: number;
  hooks: Array<Record<string, unknown> & { script: string }>;
  ownedPaths: string[];
  permissionRules: { ask: string[]; deny: string[] };
}
const manifest = (rendered: RenderedHarness): Manifest =>
  rendered.json<Manifest>(".pi/navori.json");
const scripts = (rendered: RenderedHarness): string[] =>
  manifest(rendered).hooks.map((h) => h.script);

describe("Pi hook placement and manifest v2", () => {
  // Covers: R2, R15
  it("installs exactly the bound scripts under .pi/navori/hooks and declares them in the manifest", () => {
    const rendered = fresh(configWith());
    expect(piWritten(rendered.run).map((w) => w.path)).toEqual(
      expect.arrayContaining([HOOK, GATE_HOOK, ".pi/navori.json"]),
    );
    // Executable, marker-managed shell, and the Pi identity arm is expanded in (not a runtime include).
    expect(statSync(rendered.path(HOOK)).mode & 0o111).not.toBe(0);
    const script = rendered.read(HOOK);
    expect(script).toContain("# navori:managed start");
    expect(script).not.toContain("navori:include");
    const current = manifest(rendered);
    expect(current.schemaVersion).toBe(2);
    expect(current.hooks.find((h) => h.script === GUARD)).toEqual({
      script: GUARD,
      path: HOOK,
      on: "tool_call",
      tools: ["bash"],
      scope: "all",
      class: "enforced",
      interactive: true,
      timeoutMs: 15_000,
    });
    expect(current.hooks.find((h) => h.script === GATE)).toEqual({
      script: GATE,
      path: GATE_HOOK,
      on: "tool_call",
      tools: ["bash"],
      scope: "all",
      class: "enforced",
      interactive: true,
      timeoutMs: 600_000,
    });
    // Whole-file destinations only, sorted; mixed files (AGENTS.md, skills) are not whole-file owned.
    const owned = current.ownedPaths;
    expect(owned).toEqual(
      expect.arrayContaining([".pi/extensions/navori.ts", ".pi/navori.json", HOOK, GATE_HOOK]),
    );
    expect(owned.some((path) => path.startsWith(".pi/agents/"))).toBe(true);
    expect(owned).toEqual([...owned].sort());
    expect(owned).not.toContain("AGENTS" + ".md");
    // The shared permission source, not a Pi copy of it.
    expect(current.permissionRules.ask).toContain("Bash(git reset --hard*)");
    expect(current.permissionRules.deny).toContain("Bash(sudo rm *)");
    expect(ownsPiManifest(rendered.read(".pi/navori.json"))).toBe(true);
    // Idempotent re-render.
    const again = renderWithRust(rendered.cwd);
    expect(piWritten(again).filter((w) => w.path.startsWith(".pi/"))).toEqual([]);
  });

  // Covers: R15
  it("registers master-accept-confirm only when harness.masterPlan is on (parity with Claude)", () => {
    const script = ".pi/navori/hooks/master-accept-confirm.sh";
    const off = fresh(configWith());
    expect(existsSync(off.path(script))).toBe(false);
    expect(scripts(off)).not.toContain("master-accept-confirm");
    const on = fresh(configWith({ harness: { masterPlan: true } }));
    expect(existsSync(on.path(script))).toBe(true);
    expect(scripts(on)).toContain("master-accept-confirm");
  });

  // Covers: R15
  it("honors `when` and never installs a script without a binding row", () => {
    const rendered = fresh(configWith({ qualityGate: undefined }));
    expect(existsSync(rendered.path(HOOK))).toBe(true);
    expect(existsSync(rendered.path(GATE_HOOK))).toBe(false);
    expect(scripts(rendered)).not.toContain(GATE);
    // The render installs exactly the scripts of the binding table (the manifest's hooks), no more.
    for (const config of [configWith({ qualityGate: undefined }), configWith()]) {
      const bound = fresh(config);
      expect(
        readdirSync(bound.path(".pi/navori/hooks"))
          .map((name) => name.replace(/\.sh$/, ""))
          .sort(),
      ).toEqual([...scripts(bound)].sort());
    }
  });

  // Covers: R15
  it("prunes a script whose binding is gone and keeps the user section across renders", () => {
    const rendered = fresh(configWith());
    const path = rendered.path(HOOK);
    writeFileSync(path, readFileSync(path, "utf8") + "\n# my own rule\n");
    // Dropping the quality gate removes the gate's row.
    const result = renderInto(rendered.cwd, configWith({ qualityGate: undefined }));
    expect(existsSync(rendered.path(GATE_HOOK))).toBe(false);
    expect(piWritten(result.run).map((w) => w.path)).toContain(GATE_HOOK);
    expect(readFileSync(path, "utf8")).toContain("# my own rule");
    expect(scripts(result)).not.toContain(GATE);
    expect(scripts(result)).toContain(GUARD);
  });

  // Covers: R15
  it("an edited managed block in a hook copy stops the whole Pi generation", () => {
    const rendered = fresh(configWith({ qualityGate: undefined }));
    const path = rendered.path(HOOK);
    const edited = readFileSync(path, "utf8").replace("set -euo pipefail", "set -euo pipefail\n:");
    writeFileSync(path, edited);
    const before = rendered.read(".pi/navori.json");
    // The gate row comes back with the quality gate: a new script this render would install.
    const result = renderInto(rendered.cwd, configWith());
    expect(piSkipped(result.run).some((skip) => skip.path === HOOK)).toBe(true);
    expect(result.warnings.join("\n")).toMatch(/not committed/);
    // Nothing of Pi was written, not the new script, not the manifest, not the extension.
    expect(readFileSync(path, "utf8")).toBe(edited);
    expect(readFileSync(rendered.path(".pi/navori.json"), "utf8")).toBe(before);
    expect(existsSync(rendered.path(GATE_HOOK))).toBe(false);
  });

  // Covers: R15
  it("manifest v2 validates strictly, upgrades v1 and refuses to downgrade a newer schema", () => {
    // Strict validation (tampered fields, malformed hook entries, newer schema as foreign) is
    // asserted in cargo: `pi_owned_strict.rs`. What a render does with those manifests is here.
    const rendered = fresh(configWith());
    const v2 = rendered.read(".pi/navori.json");
    expect(ownsPiManifest(v2)).toBe(true);
    expect(ownsPiManifest(v2.replace('".pi/navori.json"', '".pi/other.json"'))).toBe(false);
    // A v1 manifest is still ours: a render upgrades it, and keeps the previous one in a backup.
    const v1 = serializePiManifest({ schemaVersion: 1, agents: ["scout"] });
    expect(ownsPiManifest(v1)).toBe(true);
    const upgradeDir = fresh(configWith());
    writeFileSync(upgradeDir.path(".pi/navori.json"), v1);
    const upgraded = renderInto(upgradeDir.cwd, configWith());
    expect(piWritten(upgraded.run)).toContainEqual({ path: ".pi/navori.json", status: "updated" });
    expect(manifest(upgraded).schemaVersion).toBe(2);
    // A schema newer than this CLI is not ours, and a render does not downgrade it.
    const future = v2.replace('"schemaVersion": 2', '"schemaVersion": 3');
    expect(ownsPiManifest(future)).toBe(false);
    const cwd = fresh(configWith({ engines: ["claude"] })).cwd;
    mkdirSync(join(cwd, ".pi"), { recursive: true });
    writeFileSync(join(cwd, ".pi/navori.json"), future);
    const result = renderInto(cwd, configWith());
    expect(piSkipped(result.run).find((skip) => skip.path === ".pi/navori.json")?.reason).toBe(
      "Pi manifest was written by a newer Navori; update this CLI before rendering.",
    );
    expect(readFileSync(join(cwd, ".pi/navori.json"), "utf8")).toBe(future);
    expect(existsSync(join(cwd, HOOK))).toBe(false);
    expect(existsSync(join(cwd, ".pi/extensions/navori.ts"))).toBe(false);
  });

  // Covers: R15
  it("ENGINE_OUTPUTS covers .pi/navori hooks and ownership answers for a disabled Pi", () => {
    // Disabling Pi is the observable ownership answer: an untouched hook is ours (pruned), an edited
    // managed block is `modified` and a hand-written file is `foreign`; the last two are kept.
    const rendered = fresh(configWith());
    const edited = rendered.read(GATE_HOOK).replace("set -euo pipefail", "set -euo pipefail\n:");
    writeFileSync(rendered.path(GATE_HOOK), edited);
    const foreignRel = ".pi/navori/hooks/mine.sh";
    writeFileSync(rendered.path(foreignRel), "#!/bin/bash\necho mine\n");
    writeFileSync(
      join(rendered.cwd, "navori.config.json"),
      JSON.stringify(configWith({ engines: ["claude"] })),
    );
    const run = renderWithRust(rendered.cwd, ["--apply", "--prune"]);
    expect(run.json.ok).toBe(true);
    expect(run.json.prunedEngineOutputs).toContain(HOOK);
    expect(existsSync(rendered.path(HOOK))).toBe(false);
    expect(run.json.keptEngineOutputs).toEqual(
      expect.arrayContaining([
        { path: GATE_HOOK, reason: "modified" },
        { path: foreignRel, reason: "foreign" },
      ]),
    );
    expect(readFileSync(rendered.path(GATE_HOOK), "utf8")).toBe(edited);
  });
});
