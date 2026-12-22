import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, describe, expect, it } from "vitest";

/** #1950: what `scripts/js/dist-install-local.mjs` refuses and what it demands of an install. */

interface NpmRun {
  status: number | null;
  output: string;
}
type RunNpm = (npm: string, args: string[], cwd: string) => NpmRun;
interface Local {
  findPacks: (dir: string, platform: string) => { main: string; platform: string };
  installLocal: (o: {
    main: string;
    platform: string;
    binary: string;
    into: string;
    platformName: string;
    runNpm: RunNpm;
  }) => { failures: string[]; report: string[] };
}

const repo = resolve(import.meta.dirname, "..", "..", "..", "..");
const local = (await import(
  pathToFileURL(join(repo, "scripts", "js", "dist-install-local.mjs")).href
)) as Local;

const PLATFORM = "linux-x64";
const roots: string[] = [];
const scratch = (): string => {
  const dir = mkdtempSync(join(tmpdir(), "navori-install-local-"));
  roots.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of roots.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** A fake `npm install`: lays out the installed package the way the postinstall leaves it. */
function fakeNpm(contents: { platform: string; bins: string }, calls: string[][] = []): RunNpm {
  return (_npm, args, cwd) => {
    calls.push(args);
    const platformBin = join(cwd, "node_modules", `navori-${PLATFORM}`, "bin");
    const bin = join(cwd, "node_modules", "navori", "bin");
    mkdirSync(platformBin, { recursive: true });
    mkdirSync(bin, { recursive: true });
    writeFileSync(join(platformBin, "navori"), contents.platform);
    for (const name of ["navori", "navori-rust", "navori-native-hook"]) {
      writeFileSync(join(bin, name), contents.bins);
    }
    return { status: 0, output: "" };
  };
}

function fixture(): { main: string; platform: string; binary: string; into: string } {
  const dir = scratch();
  const main = join(dir, "navori-0.13.0.tgz");
  const platform = join(dir, `navori-${PLATFORM}-0.13.0.tgz`);
  const binary = join(dir, "navori-rust");
  writeFileSync(main, "m");
  writeFileSync(platform, "p");
  writeFileSync(binary, "LOCAL-BINARY");
  return { main, platform, binary, into: join(dir, "project") };
}

describe("dist-install-local", () => {
  it("finds the main and the platform tarball of dist-assemble --pack", () => {
    const f = fixture();
    const dir = join(f.main, "..");
    writeFileSync(join(dir, "navori-darwin-arm64-0.13.0.tgz"), "x");
    expect(local.findPacks(dir, PLATFORM)).toEqual({ main: f.main, platform: f.platform });
    // the scoped win32 package: npm pack flattens `@buleex/` into the file name
    const win = join(dir, "buleex-navori-win32-x64-0.13.0.tgz");
    writeFileSync(win, "w");
    expect(local.findPacks(dir, "win32-x64")).toEqual({ main: f.main, platform: win });
  });

  it("refuses a target that already has node_modules, a lockfile or dependencies", () => {
    for (const setup of [
      (d: string) => mkdirSync(join(d, "node_modules"), { recursive: true }),
      (d: string) => writeFileSync(join(d, "package-lock.json"), "{}"),
      (d: string) => writeFileSync(join(d, "yarn.lock"), ""),
      (d: string) =>
        writeFileSync(join(d, "package.json"), JSON.stringify({ dependencies: { navori: "1" } })),
    ]) {
      const f = fixture();
      mkdirSync(f.into);
      setup(f.into);
      const calls: string[][] = [];
      expect(() =>
        local.installLocal({
          ...f,
          platformName: PLATFORM,
          runNpm: fakeNpm({ platform: "LOCAL-BINARY", bins: "LOCAL-BINARY" }, calls),
        }),
      ).toThrow(/already has an install.*stale/);
      expect(calls).toEqual([]);
    }
  });

  it("installs both tarballs in one npm call and passes when every binary matches", () => {
    const f = fixture();
    const calls: string[][] = [];
    const result = local.installLocal({
      ...f,
      platformName: PLATFORM,
      runNpm: fakeNpm({ platform: "LOCAL-BINARY", bins: "LOCAL-BINARY" }, calls),
    });
    expect(result.failures).toEqual([]);
    expect(calls).toEqual([["install", "--no-audit", "--no-fund", f.main, f.platform]]);
    expect(result.report.at(-1)).toBe("bins: linked");
  });

  it("names each path whose binary differs from the one under test", () => {
    const f = fixture();
    const { failures } = local.installLocal({
      ...f,
      platformName: PLATFORM,
      runNpm: fakeNpm({ platform: "REGISTRY-BINARY", bins: "REGISTRY-BINARY" }),
    });
    const project = f.into;
    expect(failures).toHaveLength(4);
    for (const path of [
      join(project, "node_modules", `navori-${PLATFORM}`, "bin", "navori"),
      join(project, "node_modules", "navori", "bin", "navori"),
      join(project, "node_modules", "navori", "bin", "navori-rust"),
      join(project, "node_modules", "navori", "bin", "navori-native-hook"),
    ]) {
      expect(failures.some((m) => m.startsWith(path))).toBe(true);
    }
  });

  it("with JS launchers kept, only the platform binary must match", () => {
    const f = fixture();
    const kept = fakeNpm({ platform: "LOCAL-BINARY", bins: "#!/usr/bin/env node\n" });
    const ok = local.installLocal({ ...f, platformName: PLATFORM, runNpm: kept });
    expect(ok.failures).toEqual([]);
    expect(ok.report.at(-1)).toBe("bins: js-launcher");

    const g = fixture();
    const stale = local.installLocal({
      ...g,
      platformName: PLATFORM,
      runNpm: fakeNpm({ platform: "REGISTRY-BINARY", bins: "#!/usr/bin/env node\n" }),
    });
    expect(stale.failures.some((m) => m.includes(`navori-${PLATFORM}`))).toBe(true);
  });

  it("fails when the bins mix the binary and JS launchers", () => {
    const f = fixture();
    const linked = fakeNpm({ platform: "LOCAL-BINARY", bins: "LOCAL-BINARY" });
    const mixed: RunNpm = (npm, args, cwd) => {
      const result = linked(npm, args, cwd);
      writeFileSync(
        join(cwd, "node_modules", "navori", "bin", "navori-native-hook"),
        "#!/usr/bin/env node\n",
      );
      return result;
    };
    const { failures, report } = local.installLocal({
      ...f,
      platformName: PLATFORM,
      runNpm: mixed,
    });
    expect(report.at(-1)).toBe("bins: mixed");
    expect(failures).toEqual([
      `${join(f.into, "node_modules", "navori", "bin")} mixes the binary and JS launchers`,
    ]);
  });
});
