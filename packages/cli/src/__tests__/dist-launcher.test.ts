import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, describe, expect, it } from "vitest";

/** Spec 0062 T6 (R21, R22): the `navori` npm package's launcher, postinstall and assembly. */

type Env = Record<string, string | undefined>;
type Step = { program: string; args: string[]; env: Env } | { exit: number; explain?: boolean };
interface Launcher {
  PLATFORMS: string[];
  NO_NATIVE_HOOK: number;
  platformPackage: (platform?: string, arch?: string) => string | undefined;
  callerEnv: (env: Env) => Env;
  noBinaryMessage: (root: string, platform: string, arch: string) => string;
  plan: (
    name: "navori" | "navori-native-hook" | "navori-rust",
    options: { root: string; binary?: string; argv: string[]; env: Env },
  ) => Step;
}
interface Install {
  linkBinary: (options: {
    root: string;
    binary?: string;
    env: Env;
    ops?: Record<string, unknown>;
  }) => string;
}
interface SelfLink {
  selfLink: (options: {
    root: string;
    binary?: string;
    env: Env;
    uid?: number;
    ops?: Record<string, unknown>;
  }) => { code: number; message: string };
}
interface Assemble {
  PLATFORMS: string[];
  LEGACY_PACKAGE: string;
  LEGACY_SHIM: string;
  integrityOf: (file: string) => string;
  unpackLegacy: (
    tarball: string,
    pin: { version: string; integrity: string | null },
    target: string,
    ported?: string,
    stamp?: string,
  ) => void;
  legacySource: (
    pin: { version: string; commit?: string | null },
    tree: { hasTsSources: boolean },
  ) => { from: string; version: string | undefined };
  assertCleanCheckout: (porcelain: string, dir: string) => void;
  parseLegacyArgs: (argv: string[]) => { fromFrozen: boolean; writePin: boolean; out: string };
  assertCommitSha: (commit: unknown) => void;
  assertRebuiltIntegrity: (pin: { integrity?: string | null }, integrity: string) => void;
  assertPublishablePin: (
    pin: { version?: string; integrity?: string | null; commit?: string | null },
    stamp: string,
  ) => void;
  assertReleaseVersions: (workspace: string, stamp: string) => void;
  assertPinReachable: (commit: string, git?: (args: string[]) => { status: number | null }) => void;
  assertPrivateCli: (manifest: { private?: unknown }) => void;
  legacyManifest: (
    version: string,
    ts: Record<string, unknown>,
  ) => {
    name: string;
    version: string;
    bin: Record<string, string>;
    files: string[];
    engines: unknown;
    scripts?: unknown;
  };
  nestedManifest: (version: string, ts: Record<string, unknown>) => Record<string, unknown>;
  mainManifest: (
    version: string,
    ts: Record<string, unknown>,
  ) => {
    bin: Record<string, string>;
    optionalDependencies: Record<string, string>;
    scripts: Record<string, string>;
    files: string[];
  };
  platformManifest: (
    platform: string,
    version: string,
    ts: Record<string, unknown>,
  ) => { name: string; os: string[]; cpu: string[] };
}

const repo = resolve(import.meta.dirname, "..", "..", "..", "..");
const npmDir = join(repo, "packaging", "npm");
const require = createRequire(import.meta.url);
const launcher = require(join(npmDir, "lib", "launcher.js")) as Launcher;
const install = require(join(npmDir, "lib", "install.js")) as Install;
const selfLinkLib = require(join(npmDir, "lib", "self-link.js")) as SelfLink;
const assemble = (await import(
  pathToFileURL(join(repo, "scripts", "js", "dist-assemble.mjs")).href
)) as Assemble;
const cutover = (await import(
  pathToFileURL(join(repo, "scripts", "js", "dist-legacy-cutover.mjs")).href
)) as { jobArgs: (workflow: string) => string[] };

const host = `${process.platform}-${process.arch}`;
const dirs: string[] = [];
afterEach((): void => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function scratch(): string {
  // Canonical, so paths the bins compute (macOS: /private/var) match the ones expected here.
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-dist-launcher-")));
  dirs.push(dir);
  return dir;
}

function executable(path: string, body: string): void {
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
}

/** An installed `navori` package: the real JS bins and, optionally, a binary. */
function installed(binaryBody?: string): string {
  const root = join(scratch(), "node_modules", "navori");
  cpSync(npmDir, root, { recursive: true });
  writeFileSync(
    join(root, "package.json"),
    `${JSON.stringify({ name: "navori", version: "9.9.9" })}\n`,
  );
  const pkg = launcher.platformPackage();
  if (binaryBody !== undefined && pkg !== undefined) {
    const binDir = join(root, "..", ...pkg.split("/"), "bin");
    mkdirSync(binDir, { recursive: true });
    writeFileSync(
      join(binDir, "..", "package.json"),
      `${JSON.stringify({ name: pkg, version: "9.9.9" })}\n`,
    );
    executable(join(binDir, "navori"), binaryBody);
  }
  return root;
}

function bin(
  root: string,
  name: string,
  args: string[] = [],
  env: Env = {},
): ReturnType<typeof spawnSync> {
  return spawnSync(process.execPath, [join(root, "bin", name), ...args], {
    encoding: "utf8",
    env: { ...process.env, NAVORI_TS_CLI: undefined, ...env },
  });
}

describe("lanzador del paquete navori", () => {
  // Covers: R22
  it("con binario lo corre sin tocar NAVORI_TS_CLI y sin binario `navori` explica y sale 1", () => {
    const env = {
      PATH: "/usr/bin",
      NODE_PATH: "/p/node_modules/.bin/../.pnpm/x/node_modules:/mine",
    };
    const viaNode = launcher.plan("navori", { root: "/pkg", binary: "/bin/nv", argv: ["a"], env });
    expect(viaNode).toEqual({
      program: "/bin/nv",
      args: ["a"],
      // pnpm's shim prefix is dropped; the caller's own entry stays
      env: { PATH: "/usr/bin", NODE_PATH: "/mine" },
    });
    expect(launcher.plan("navori", { root: "/pkg", argv: ["a"], env })).toEqual({
      exit: 1,
      explain: true,
    });
    expect(launcher.plan("navori-native-hook", { root: "/pkg", argv: [], env })).toEqual({
      exit: 127,
    });
    expect(launcher.plan("navori-rust", { root: "/pkg", argv: [], env })).toEqual({ exit: 127 });
    expect(
      launcher.plan("navori-rust", { root: "/pkg", binary: "/b/navori", argv: ["hook"], env }),
    ).toMatchObject({ program: "/b/navori", args: ["hook"] });
    expect(launcher.callerEnv({ NODE_PATH: "/a/.pnpm/b:/a/.pnpm" })).toEqual({});
    expect(launcher.platformPackage("linux", "x64")).toBe("navori-linux-x64");
    expect(launcher.platformPackage("win32", "x64")).toBeUndefined();
    expect(launcher.PLATFORMS).toEqual(assemble.PLATFORMS);
  });

  // Covers: R22
  it.runIf(launcher.PLATFORMS.includes(host))(
    "los bins JS ejecutan el binario o salen (1 con mensaje, 127 los hooks), y reproducen su salida",
    () => {
      const withBinary = installed('echo "binary $* ts=$NAVORI_TS_CLI"; exit 7');
      const run = bin(withBinary, "navori", ["x", "y"]);
      expect(run.status).toBe(7);
      expect(run.stdout).toBe("binary x y ts=\n");
      expect(bin(withBinary, "navori-native-hook", ["hook"]).stdout).toMatch(/^binary hook /);
      expect(bin(withBinary, "navori-rust", ["hook"]).stdout).toMatch(/^binary hook /);

      const killed = installed("kill -TERM $$");
      expect(bin(killed, "navori").signal).toBe("SIGTERM");

      const without = installed();
      const none = bin(without, "navori", ["--version"]);
      expect(none.status).toBe(1);
      expect(none.stderr).toBe(launcher.noBinaryMessage(without, process.platform, process.arch));
      expect(bin(without, "navori-native-hook", ["hook"]).status).toBe(launcher.NO_NATIVE_HOOK);
      expect(bin(without, "navori-rust", ["hook"]).status).toBe(launcher.NO_NATIVE_HOOK);
    },
  );
});

describe("mensaje sin binario", () => {
  it("nombra la plataforma, las soportadas y la salida WSL2 / navori@0.13.1", () => {
    const root = installed();
    expect(launcher.noBinaryMessage(root, "win32", "x64")).toBe(
      "navori 9.9.9 has no native binary for win32-x64. Supported: darwin/linux arm64/x64. " +
        "On Windows use WSL2, or pin navori@0.13.1 exactly (last release with the TypeScript CLI).\n",
    );
  });
});

describe("postinstall", () => {
  // Covers: R22
  it("pone el binario en ambos bins solo si --version coincide, y nunca bajo pnpm", () => {
    const root = installed();
    const binary = join(scratch(), "navori");
    const original = readFileSync(join(root, "bin", "navori"), "utf8");
    const npmAgent = { npm_config_user_agent: "npm/11.20.0 node/v24" };

    executable(binary, "echo 1.0.0");
    expect(install.linkBinary({ root, binary, env: npmAgent })).toMatch(/expected 9\.9\.9/);
    expect(readFileSync(join(root, "bin", "navori"), "utf8")).toBe(original);
    expect(install.linkBinary({ root, env: npmAgent })).toMatch(/no binary/);

    executable(binary, "echo 9.9.9");
    expect(
      install.linkBinary({ root, binary, env: { npm_config_user_agent: "pnpm/12.16.1" } }),
    ).toMatch(/pnpm/);
    expect(readFileSync(join(root, "bin", "navori"), "utf8")).toBe(original);

    expect(install.linkBinary({ root, binary, env: npmAgent })).toBe(`linked ${binary}`);
    for (const name of ["navori", "navori-native-hook", "navori-rust"])
      expect(readFileSync(join(root, "bin", name), "utf8")).toBe(readFileSync(binary, "utf8"));

    // the entry point reports and never fails the install
    const run = spawnSync(process.execPath, [join(root, "postinstall.js")], { encoding: "utf8" });
    expect(run.status).toBe(0);
    expect(run.stdout).toMatch(/^navori postinstall: /);
    // it warns only where no binary exists
    expect(run.stderr.includes("warning: no native binary")).toBe(
      !launcher.PLATFORMS.includes(host),
    );
  });
});

describe("ensamblado", () => {
  // Covers: R21, R22
  it("declara los cuatro paquetes navori-<os>-<cpu> y rechaza un legacy que no coincide con su integrity", () => {
    const ts = { license: "MIT", engines: { node: ">=22.12" } };
    const main = assemble.mainManifest("1.2.3", ts);
    expect(main.optionalDependencies).toEqual({
      "navori-darwin-arm64": "1.2.3",
      "navori-darwin-x64": "1.2.3",
      "navori-linux-arm64": "1.2.3",
      "navori-linux-x64": "1.2.3",
    });
    expect(main.bin).toEqual({
      navori: "bin/navori",
      "navori-native-hook": "bin/navori-native-hook",
      "navori-rust": "bin/navori-rust",
    });
    expect(main.scripts).toEqual({ postinstall: "node postinstall.js" });
    expect(main.files).toContain("legacy");
    expect(assemble.platformManifest("linux-arm64", "1.2.3", ts)).toMatchObject({
      name: "navori-linux-arm64",
      os: ["linux"],
      cpu: ["arm64"],
    });
  });

  // Covers: R22
  it("el manifest del legacy usa el nombre de la constante, no trae scripts y expone navori-legacy", () => {
    const ts = {
      license: "MIT",
      engines: { node: ">=22.12" },
      scripts: { build: "x" },
      devDependencies: { a: "1" },
    };
    const legacy = assemble.legacyManifest("1.2.3", ts);
    expect(legacy.name).toBe(assemble.LEGACY_PACKAGE);
    expect(legacy.version).toBe("1.2.3");
    expect(legacy.bin).toEqual({ "navori-legacy": "navori/dist/index.js" });
    expect(legacy.files).toEqual(["navori"]);
    expect(legacy.engines).toEqual({ node: ">=22.12" });
    expect(legacy).not.toHaveProperty("scripts");
    // the bin target runs on its own (npx, an installed navori-legacy), not only through node
    expect(assemble.LEGACY_SHIM.startsWith("#!/usr/bin/env node\n")).toBe(true);

    const nested = assemble.nestedManifest("1.2.3", ts);
    expect(nested).toMatchObject({ name: "navori", version: "1.2.3", license: "MIT" });
    expect(nested).not.toHaveProperty("scripts");
    expect(nested).not.toHaveProperty("devDependencies");
  });

  // Covers: R22
  describe("unpackLegacy", () => {
    interface Fixture {
      outer?: Record<string, unknown>;
      inner?: Record<string, unknown>;
      omit?: "ported";
    }
    /** A legacy tarball: the outer manifest and the nested frozen TS. */
    function legacyTarball(fixture: Fixture = {}): {
      dir: string;
      tarball: string;
      pin: { version: string; integrity: string };
    } {
      const dir = scratch();
      const nested = join(dir, "package", "navori");
      mkdirSync(join(nested, "dist"), { recursive: true });
      mkdirSync(join(nested, "packages", "cli"), { recursive: true });
      mkdirSync(join(nested, "crates"), { recursive: true });
      if (fixture.omit !== "ported") writeFileSync(join(nested, "crates", "ported.json"), "{}\n");
      const outer = fixture.outer ?? { name: assemble.LEGACY_PACKAGE, version: "0.12.3" };
      const inner = fixture.inner ?? { name: "navori", version: "0.12.3" };
      writeFileSync(join(dir, "package", "package.json"), `${JSON.stringify(outer)}\n`);
      writeFileSync(join(nested, "packages", "cli", "package.json"), `${JSON.stringify(inner)}\n`);
      writeFileSync(join(nested, "dist", "index.js"), "// frozen\n");
      const tarball = join(dir, "legacy-0.12.3.tgz");
      expect(spawnSync("tar", ["-czf", tarball, "-C", dir, "package"]).status).toBe(0);
      return { dir, tarball, pin: { version: "0.12.3", integrity: assemble.integrityOf(tarball) } };
    }

    it("deja el TS congelado en legacy con el layout del checkout y ported.json", () => {
      const { dir, tarball, pin } = legacyTarball();
      assemble.unpackLegacy(tarball, pin, join(dir, "legacy"));
      expect(readFileSync(join(dir, "legacy", "dist", "index.js"), "utf8")).toBe("// frozen\n");
      const manifest = JSON.parse(
        readFileSync(join(dir, "legacy", "packages", "cli", "package.json"), "utf8"),
      ) as { name: string; version: string };
      expect(manifest).toEqual({ name: "navori", version: "0.12.3" });
      expect(existsSync(join(dir, "legacy", "crates", "ported.json"))).toBe(true);
    });

    it("rechaza integrity distinta, nula, nombre externo, versión, ported.json ajeno y nombre anidado incorrectos", () => {
      const { dir, tarball, pin } = legacyTarball();
      const target = join(dir, "out");
      expect(() =>
        assemble.unpackLegacy(tarball, { ...pin, integrity: "sha512-AAAA" }, target),
      ).toThrow("does not match the pinned");
      expect(() => assemble.unpackLegacy(tarball, { ...pin, integrity: null }, target)).toThrow(
        "has no integrity yet",
      );
      expect(() => assemble.unpackLegacy(tarball, { ...pin, version: "0.12.2" }, target)).toThrow(
        `expected ${assemble.LEGACY_PACKAGE}@0.12.2`,
      );

      const wrongOuter = legacyTarball({ outer: { name: "navori", version: "0.12.3" } });
      expect(() => assemble.unpackLegacy(wrongOuter.tarball, wrongOuter.pin, target)).toThrow(
        `expected ${assemble.LEGACY_PACKAGE}@`,
      );

      const noPorted = legacyTarball({ omit: "ported" });
      expect(() => assemble.unpackLegacy(noPorted.tarball, noPorted.pin, target)).toThrow(
        "navori/crates/ported.json",
      );

      const ported = join(dir, "ported.json");
      writeFileSync(ported, '{"schema":2}\n');
      expect(() => assemble.unpackLegacy(tarball, pin, target, ported)).toThrow("differs from");
      writeFileSync(ported, "{}\n");
      expect(() => assemble.unpackLegacy(tarball, pin, join(dir, "same"), ported)).not.toThrow();

      const wrongInner = legacyTarball({ inner: { name: "other", version: "0.12.3" } });
      expect(() => assemble.unpackLegacy(wrongInner.tarball, wrongInner.pin, target)).toThrow(
        "expected navori",
      );

      // the frozen TS reports the nested version, not the outer one
      const innerVersion = legacyTarball({ inner: { name: "navori", version: "0.12.2" } });
      expect(() => assemble.unpackLegacy(innerVersion.tarball, innerVersion.pin, target)).toThrow(
        "inside the legacy tarball is 0.12.2, expected 0.12.3",
      );
    });

    it("exige que el pin lleve la versión que estampan los binarios", () => {
      const { dir, tarball, pin } = legacyTarball();
      expect(() =>
        assemble.unpackLegacy(tarball, pin, join(dir, "stamp"), undefined, "0.13.0"),
      ).toThrow("the binaries stamp 0.13.0");
      expect(() =>
        assemble.unpackLegacy(tarball, pin, join(dir, "same"), undefined, "0.12.3"),
      ).not.toThrow();
    });
  });

  // Covers: R22
  it("--from-pin construye el commit fijado y, sin pin, HEAD solo antes del corte", () => {
    const sha = "0123456789abcdef0123456789abcdef01234567";
    const pinned = { version: "0.13.0", commit: sha };
    expect(assemble.legacySource(pinned, { hasTsSources: false })).toEqual({
      from: sha,
      version: "0.13.0",
    });
    expect(assemble.legacySource(pinned, { hasTsSources: true })).toEqual({
      from: sha,
      version: "0.13.0",
    });
    for (const commit of ["abc123", "HEAD", "--output=/tmp/x", sha.toUpperCase()]) {
      expect(() =>
        assemble.legacySource({ version: "0.13.0", commit }, { hasTsSources: true }),
      ).toThrow("expected a 40-hex commit SHA");
    }
    const empty = { version: "0.13.0", commit: null };
    expect(assemble.legacySource(empty, { hasTsSources: true })).toEqual({
      from: "HEAD",
      version: undefined,
    });
    expect(() => assemble.legacySource(empty, { hasTsSources: false })).toThrow("pins no commit");
  });

  // Covers: R22
  it("--from-pin exige que el legacy reconstruido tenga la integrity fijada", () => {
    expect(() => assemble.assertRebuiltIntegrity({ integrity: null }, "sha512-A")).not.toThrow();
    expect(() =>
      assemble.assertRebuiltIntegrity({ integrity: "sha512-A" }, "sha512-A"),
    ).not.toThrow();
    expect(() => assemble.assertRebuiltIntegrity({ integrity: "sha512-A" }, "sha512-B")).toThrow(
      "the rebuilt legacy is sha512-B, but packaging/legacy.json pins sha512-A",
    );
  });

  // Covers: R22
  it("check-pin rechaza un pin incompleto antes de publicar", () => {
    const sha = "0123456789abcdef0123456789abcdef01234567";
    const full = { version: "0.13.0", integrity: "sha512-AAAA", commit: sha };
    expect(() => assemble.assertPublishablePin(full, "0.13.0")).not.toThrow();
    expect(() => assemble.assertPublishablePin({ ...full, commit: null }, "0.13.0")).toThrow(
      "40-hex",
    );
    expect(() => assemble.assertPublishablePin({ ...full, integrity: null }, "0.13.0")).toThrow(
      "expected the sha512",
    );
    expect(() => assemble.assertPublishablePin(full, "0.13.1")).toThrow(
      "packages/cli/package.json is 0.13.1",
    );
  });

  // Covers: R22
  it("check-pin rechaza publicar si la versión de Cargo no es la de packages/cli", () => {
    expect(() => assemble.assertReleaseVersions("0.13.0", "0.13.0")).not.toThrow();
    expect(() => assemble.assertReleaseVersions("0.13.0-rust.1", "0.12.5")).toThrow(
      "Cargo.toml is 0.13.0-rust.1 but packages/cli/package.json is 0.12.5",
    );
    expect(() => assemble.assertReleaseVersions("0.13.0-rust.1", "0.12.5")).toThrow(
      "in-process lane would never run",
    );
  });

  // Covers: R22
  it("check-pin rechaza un pin que no es ancestro de HEAD y distingue el historial incompleto", () => {
    const sha = "0123456789abcdef0123456789abcdef01234567";
    const calls: string[][] = [];
    const git = (status: number | null) => (args: string[]) => {
      calls.push(args);
      return { status };
    };
    expect(() => assemble.assertPinReachable(sha, git(0))).not.toThrow();
    expect(calls[0]).toEqual(["merge-base", "--is-ancestor", sha, "HEAD"]);
    expect(() => assemble.assertPinReachable(sha, git(1))).toThrow("never squash");
    expect(() => assemble.assertPinReachable(sha, git(128))).toThrow("fetch the full history");
    expect(() => assemble.assertPinReachable(sha, git(null))).toThrow("fetch the full history");
  });

  // Covers: R22
  it("check-pin exige packages/cli privado para que npm publish no saque el TS como navori", () => {
    expect(() => assemble.assertPrivateCli({ private: true })).not.toThrow();
    expect(() => assemble.assertPrivateCli({})).toThrow("must be private: true");
    expect(() => assemble.assertPrivateCli({ private: "true" })).toThrow("must be private: true");
    const cli = JSON.parse(readFileSync(join(repo, "packages", "cli", "package.json"), "utf8")) as {
      private?: unknown;
    };
    expect(() => assemble.assertPrivateCli(cli)).not.toThrow();
  });

  // Covers: R22
  it("el ensayo del corte corre el comando del job legacy tal como lo trae el workflow", () => {
    const workflow = readFileSync(join(repo, ".github", "workflows", "rust-release.yml"), "utf8");
    const args = cutover.jobArgs(workflow);
    expect(args.slice(0, 3)).toEqual(["scripts/js/dist-assemble.mjs", "legacy", "--from-pin"]);
    expect(() =>
      cutover.jobArgs(
        `${workflow}\n      - run: node scripts/js/dist-assemble.mjs legacy --from HEAD\n`,
      ),
    ).toThrow("exactly once, found 2");
  });

  // Covers: R22
  it("--from-frozen empaca el TS fijado, no publica y excluye los otros --from", () => {
    const parsed = assemble.parseLegacyArgs(["--from-frozen", "--out", "o", "--pin-out", "p"]);
    expect(parsed.fromFrozen).toBe(true);
    expect(parsed.writePin).toBe(false);
    expect(() => assemble.parseLegacyArgs(["--from-frozen", "--write-pin", "--out", "o"])).toThrow(
      "never publishes",
    );
    expect(() =>
      assemble.parseLegacyArgs(["--from-frozen", "--version", "1.0.0", "--out", "o"]),
    ).toThrow("drop --version");
    for (const other of [["--from", "HEAD"], ["--from-dir", "d"], ["--from-pin"]]) {
      expect(() => assemble.parseLegacyArgs(["--from-frozen", ...other, "--out", "o"])).toThrow(
        "exactly one of",
      );
    }
  });

  // Covers: R22
  it("el workflow usa --from-frozen solo en pull_request y conserva la corrida --from-pin literal", () => {
    const workflow = readFileSync(join(repo, ".github", "workflows", "rust-release.yml"), "utf8");
    const pinStep = workflow.match(
      /^\s*- run: node scripts\/js\/dist-assemble\.mjs legacy --from-pin .*\n\s*if: (.*)$/m,
    );
    expect(pinStep?.[1]).toBe("github.event_name != 'pull_request'");
    const frozenStep = workflow.match(
      /^\s*- if: (.*)\n\s*run: node scripts\/js\/dist-assemble\.mjs legacy --from-frozen /m,
    );
    expect(frozenStep?.[1]).toBe("github.event_name == 'pull_request'");
    expect(workflow).not.toContain("legacy --from HEAD");
    expect(workflow).not.toContain("hashFiles('packages/cli/src/cli.ts')");
  });

  // Covers: R22
  it("--from-dir rechaza un checkout con cambios sin guardar", () => {
    expect(() => assemble.assertCleanCheckout("", "/repo")).not.toThrow();
    expect(() => assemble.assertCleanCheckout(" M packages/cli/src/a.ts\n", "/repo")).toThrow(
      "/repo has uncommitted changes",
    );
  });
});

describe("navori self-link", () => {
  const npmAgent = { npm_config_user_agent: "npm/11.20.0 node/v24" };
  const versioned = (): string =>
    'if [ "$1" = --version ]; then echo 9.9.9; else echo "binary $*"; fi';
  const names = ["navori", "navori-native-hook", "navori-rust"];
  const contents = (root: string): string[] =>
    names.map((name) => readFileSync(join(root, "bin", name), "utf8"));
  const leftovers = (root: string): string[] =>
    readdirSync(join(root, "bin")).filter((entry) => entry.endsWith(".tmp"));
  const binaryOf = (): string => {
    const binary = join(scratch(), "navori");
    executable(binary, versioned());
    return binary;
  };

  it("linkBinary reemplaza los tres bins sin dejar temporales, o ninguno si un rename falla", () => {
    const root = installed();
    const binary = binaryOf();
    const originals = contents(root);

    let renames = 0;
    const failing = {
      copyFileSync,
      chmodSync,
      readFileSync,
      rmSync,
      renameSync: (from: string, to: string): void => {
        renames += 1;
        if (renames === 2) throw new Error("injected rename failure");
        renameSync(from, to);
      },
    };
    expect(() => install.linkBinary({ root, binary, env: npmAgent, ops: failing })).toThrow(
      "injected rename failure",
    );
    expect(contents(root)).toEqual(originals);
    expect(leftovers(root)).toEqual([]);

    // staging fails before any rename (a name that already exists is never overwritten)
    const noStage = {
      ...failing,
      renameSync,
      copyFileSync: (from: string, to: string, mode?: number): void => {
        if (to.includes("navori-rust")) throw new Error("injected copy failure");
        copyFileSync(from, to, mode);
      },
    };
    expect(() => install.linkBinary({ root, binary, env: npmAgent, ops: noStage })).toThrow(
      "injected copy failure",
    );
    expect(contents(root)).toEqual(originals);
    expect(leftovers(root)).toEqual([]);

    expect(install.linkBinary({ root, binary, env: npmAgent })).toBe(`linked ${binary}`);
    expect(contents(root)).toEqual(names.map(() => readFileSync(binary, "utf8")));
    expect(leftovers(root)).toEqual([]);
  });

  it("rechaza cada precondicion con su mensaje y no toca ningun bin", () => {
    const binary = binaryOf();
    const env = npmAgent;
    const refused = (root: string, extra: { uid?: number; binary?: string } = {}): string => {
      const before = contents(root);
      const result = selfLinkLib.selfLink({ root, binary, env, ...extra });
      expect(result.code).toBe(1);
      expect(contents(root)).toEqual(before);
      return result.message;
    };

    // development checkout: no node_modules in the real path
    const checkout = join(scratch(), "navori");
    cpSync(npmDir, checkout, { recursive: true });
    writeFileSync(join(checkout, "package.json"), `${JSON.stringify({ version: "9.9.9" })}\n`);
    expect(refused(checkout)).toMatch(/development checkout/);

    // pnpm layout
    const pnpm = join(scratch(), "node_modules", ".pnpm", "navori@9", "node_modules", "navori");
    mkdirSync(join(pnpm, ".."), { recursive: true });
    cpSync(npmDir, pnpm, { recursive: true });
    expect(refused(pnpm)).toMatch(/pnpm/);

    // bin/ and its entries must not be symlinks
    const linkedDir = installed();
    const realDir = join(scratch(), "bin");
    cpSync(join(linkedDir, "bin"), realDir, { recursive: true });
    rmSync(join(linkedDir, "bin"), { recursive: true });
    symlinkSync(realDir, join(linkedDir, "bin"));
    expect(refused(linkedDir)).toMatch(/is a symlink/);
    const linkedEntry = installed();
    rmSync(join(linkedEntry, "bin", "navori-rust"));
    symlinkSync(join(linkedEntry, "bin", "navori"), join(linkedEntry, "bin", "navori-rust"));
    expect(refused(linkedEntry)).toMatch(/navori-rust is a symlink/);

    // owner
    const owned = installed();
    expect(refused(owned, { uid: (lstatSync(join(owned, "bin")).uid ?? 0) + 1 })).toMatch(
      /owned by another user/,
    );

    // read-only bin/ (skipped as root, which ignores the mode)
    if (process.getuid?.() !== 0) {
      const readOnly = installed();
      chmodSync(join(readOnly, "bin"), 0o555);
      try {
        expect(refused(readOnly)).toMatch(/read-only/);
      } finally {
        chmodSync(join(readOnly, "bin"), 0o755);
      }
    }

    // no binary, and a binary of another version
    expect(refused(installed(), { binary: undefined as unknown as string })).toMatch(/no binary/);
    const wrong = join(scratch(), "navori");
    executable(wrong, "echo 1.0.0");
    expect(refused(installed(), { binary: wrong })).toMatch(/answered 1\.0\.0, expected 9\.9\.9/);
  });

  it("selfLink enlaza los tres bins con el binario y nombra el paquete", () => {
    const root = installed();
    const binary = binaryOf();
    const result = selfLinkLib.selfLink({ root, binary, env: npmAgent });
    expect(result.code).toBe(0);
    expect(result.message).toContain(`linked ${binary}`);
    expect(contents(root)).toEqual(names.map(() => readFileSync(binary, "utf8")));
    expect(leftovers(root)).toEqual([]);
  });

  // Covers: R22
  it.runIf(launcher.PLATFORMS.includes(host))(
    "solo el bin navori intercepta self-link; los de los hooks lo pasan al binario o salen con 127",
    () => {
      const withBinary = installed(versioned());
      expect(bin(withBinary, "navori-rust", ["self-link"]).stdout).toBe("binary self-link\n");
      expect(bin(withBinary, "navori-native-hook", ["self-link"]).stdout).toBe(
        "binary self-link\n",
      );
      expect(contents(withBinary)[0]).toMatch(/^#!\/usr\/bin\/env node/);

      const run = bin(withBinary, "navori", ["self-link"]);
      expect(run.status).toBe(0);
      expect(run.stdout).toMatch(/^navori self-link: linked /);
      const linked = contents(withBinary);
      expect(linked.every((body) => body.startsWith("#!/bin/sh"))).toBe(true);
      expect(leftovers(withBinary)).toEqual([]);

      const without = installed();
      const before = contents(without);
      expect(bin(without, "navori-rust", ["self-link"]).status).toBe(launcher.NO_NATIVE_HOOK);
      const refused = bin(without, "navori", ["self-link"]);
      expect(refused.status).toBe(1);
      expect(refused.stderr).toMatch(/no binary for this platform/);
      expect(contents(without)).toEqual(before);
    },
  );
});
