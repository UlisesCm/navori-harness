import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, expect, it } from "vitest";

/** Spec 0062 T7 (R84): what `scripts/js/dist-probe.mjs` installs and what it demands. */

interface Plan {
  argv: string[];
  manifest: Record<string, unknown>;
  linked: boolean;
  env?: Record<string, string>;
  files?: Record<string, string>;
}
interface Probe {
  MANAGERS: string[];
  BLOCKED_SCENARIOS: string[];
  blockedScenarios: (managers: string[]) => string[];
  blockedInstallArgv: (npm: string, prefix: string, tarballs: string[]) => string[];
  blockingNpm: (flag: string | undefined, env: Record<string, string>) => string;
  installPlan: (
    manager: string,
    scripts: boolean,
    tarballs: string[],
    platformPackage?: string,
  ) => Plan;
  resolvedBinary: (project: string, platformPackage: string) => string | undefined;
  delegationProbe: (
    list?: Array<{ path: string[]; subtree?: boolean; flags?: string[]; reason: string }>,
  ) => string[];
  blockingCase: () => { hook: string; engine: string; expected: { off: { status: number } } };
  isScript: (file: string) => boolean;
  hookPath: (node?: string) => string;
  afterWarmUp: <T>(run: () => T) => T;
  PROBE_BUDGET_ENV: Record<string, string>;
  STUB_MARK: string;
  writeStubCli: (dir: string) => string;
  laneFailure: (native: boolean, output: string) => string | undefined;
}

const repo = resolve(import.meta.dirname, "..", "..", "..", "..");
const probe = (await import(
  pathToFileURL(join(repo, "scripts", "js", "dist-probe.mjs")).href
)) as Probe;

describe("dist-probe", () => {
  // Covers: R84
  it("cada gestor responde con el binario, el binario por Node o legacy", () => {
    expect(probe.MANAGERS).toEqual(["npm", "pnpm", "bun"]);
    const tarballs = ["/d/navori.tgz", "/d/plat.tgz"];
    const linked = Object.fromEntries(
      probe.MANAGERS.flatMap((m) =>
        [true, false].map((scripts) => [
          `${m}-${scripts}`,
          probe.installPlan(m, scripts, tarballs).linked,
        ]),
      ),
    );
    // only an install that runs the postinstall and links bins to the file itself gets the binary
    expect(linked).toEqual({
      "npm-true": true,
      "npm-false": false,
      "pnpm-true": false,
      "pnpm-false": false,
      "bun-true": true,
      "bun-false": false,
    });
    for (const m of probe.MANAGERS) {
      expect(probe.installPlan(m, false, tarballs).argv).toContain("--ignore-scripts");
      expect(probe.installPlan(m, true, tarballs).argv).not.toContain("--ignore-scripts");
      expect(probe.installPlan(m, true, tarballs).argv.slice(-2)).toEqual(tarballs);
    }
    expect(probe.installPlan("bun", true, tarballs).manifest).toMatchObject({
      trustedDependencies: ["navori"],
    });
    expect(probe.installPlan("pnpm", true, tarballs).env).toEqual({
      PNPM_CONFIG_DANGEROUSLY_ALLOW_ALL_BUILDS: "true",
    });
    expect(() => probe.installPlan("yarn", true, tarballs)).toThrow("unknown manager");

    // #1933: pnpm and bun take the platform package from the tarball under test, never the
    // registry copy of the same version; npm already dedupes to the tarball
    const pkg = "navori-linux-x64";
    for (const scripts of [true, false]) {
      expect(probe.installPlan("bun", scripts, tarballs, pkg).manifest).toMatchObject({
        overrides: { [pkg]: "file:/d/plat.tgz" },
      });
      expect(probe.installPlan("pnpm", scripts, tarballs, pkg).files).toEqual({
        "pnpm-workspace.yaml": `overrides:\n  ${pkg}: "file:/d/plat.tgz"\n`,
      });
      expect(probe.installPlan("npm", scripts, tarballs, pkg).manifest).not.toHaveProperty(
        "overrides",
      );
    }
    expect(probe.installPlan("bun", false, tarballs).manifest).not.toHaveProperty("overrides");
    expect(probe.installPlan("pnpm", false, tarballs).files).toBeUndefined();
    // the launcher's lookup, from navori's real directory: nothing installed resolves to nothing
    expect(probe.resolvedBinary(tmpdir(), pkg)).toBeUndefined();

    // F45: a permanent delegation entry when there is one, else a subcommand nobody ports
    expect(probe.delegationProbe([])).toEqual(["__navori-dist-probe"]);
    expect(
      probe.delegationProbe([{ path: ["codex", "trust"], subtree: true, reason: "delegated" }]),
    ).toEqual(["codex", "trust", "--help"]);
    // retired entries (answered by retired.rs) and flag-only entries never reach the TS
    expect(
      probe.delegationProbe([
        { path: ["audit"], subtree: true, reason: "audit retirado: lo responde retired.rs" },
        { path: ["doctor"], flags: ["json"], reason: "doctor --json" },
      ]),
    ).toEqual(["__navori-dist-probe"]);
    // the real list has no delegated subtree left: the probe is a subcommand nobody ports
    expect(probe.delegationProbe()).toEqual(["__navori-dist-probe"]);

    // the hook runs under Node's directory and the system's, never a package manager's tools
    expect(probe.hookPath("/opt/node/bin/node")).toBe(
      "/opt/node/bin:/usr/bin:/bin:/usr/sbin:/sbin",
    );

    // the counted hook run is the second: the first only warms the freshly installed binary
    let calls = 0;
    expect(probe.afterWarmUp(() => ++calls)).toBe(2);
    expect(calls).toBe(2);

    // every native hook run widens the host-fact probe budget, within the binary's 5000 ms cap
    expect(probe.PROBE_BUDGET_ENV).toEqual({ NAVORI_TEST_HOOK_PROBE_EXTRA_MS: "5000" });

    const blocking = probe.blockingCase();
    expect(blocking).toMatchObject({ hook: "guard-destructive.sh", engine: "claude" });
    expect(blocking.expected.off.status).toBe(2);

    const dir = mkdtempSync(join(tmpdir(), "navori-dist-probe-test-"));
    try {
      writeFileSync(join(dir, "launcher"), "#!/usr/bin/env node\n");
      writeFileSync(join(dir, "binary"), Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
      chmodSync(join(dir, "binary"), 0o755);
      expect(probe.isScript(join(dir, "launcher"))).toBe(true);
      expect(probe.isScript(join(dir, "binary"))).toBe(false);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
  // Covers: R84
  it("agrega la instalacion global con scripts bloqueados y su variante de solo lectura solo con npm", () => {
    expect(probe.BLOCKED_SCENARIOS).toEqual([
      "npm-allow-scripts-blocked",
      "npm-allow-scripts-blocked-readonly",
    ]);
    expect(probe.blockedScenarios(["npm", "pnpm"])).toEqual(probe.BLOCKED_SCENARIOS);
    expect(probe.blockedScenarios(["pnpm", "bun"])).toEqual([]);
    const argv = probe.blockedInstallArgv("/n/npm", "/p", ["/d/a.tgz", "/d/b.tgz"]);
    expect(argv.slice(0, 5)).toEqual(["/n/npm", "install", "--global", "--prefix", "/p"]);
    expect(argv).not.toContain("npx");
    // the npm is an explicit input: the flag, else NAVORI_DIST_NPM, else the one on PATH
    expect(probe.blockingNpm("/f/npm", { NAVORI_DIST_NPM: "/e/npm" })).toBe("/f/npm");
    expect(probe.blockingNpm(undefined, { NAVORI_DIST_NPM: "/e/npm" })).toBe("/e/npm");
    expect(probe.blockingNpm(undefined, {})).toBe("npm");
    expect(argv).not.toContain("--ignore-scripts");
    expect(argv.slice(-2)).toEqual(["/d/a.tgz", "/d/b.tgz"]);
  });
  // Covers: R84
  it("distingue el binario del TS congelado sin depender de la versión", () => {
    const dir = mkdtempSync(join(tmpdir(), "navori-dist-probe-stub-"));
    try {
      const stub = probe.writeStubCli(dir);
      const ran = spawnSync(process.execPath, [stub, "master", "--help"], { encoding: "utf8" });
      expect(ran.status).toBe(0);
      expect(ran.stdout).toContain(probe.STUB_MARK);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
    const viaStub = `${probe.STUB_MARK}\n`;
    const viaLegacy = "Usage: navori master [options]\n";
    expect(probe.laneFailure(true, viaStub)).toBeUndefined();
    expect(probe.laneFailure(false, viaLegacy)).toBeUndefined();
    // a launcher that fell back to the frozen TS on a platform with a binary
    expect(probe.laneFailure(true, viaLegacy)).toContain("ignored NAVORI_TS_CLI");
    // without a binary, the stub must never run
    expect(probe.laneFailure(false, viaStub)).toContain("without a binary");
  });
});
