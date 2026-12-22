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
  binaryName: (platform?: string) => string;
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
    platform?: string;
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
  binaryName: (platform?: string) => string;
  npmOs: (platforms: string[]) => string[];
  assemble: (options: {
    out: string;
    binaries: Record<string, string>;
    version: string;
    platforms?: string[];
  }) => { main: string; platforms: Record<string, string> };
  assertReleaseVersions: (workspace: string, stamp: string) => void;
  assertPrivateCli: (manifest: { private?: unknown }) => void;
  mainManifest: (
    version: string,
    ts: Record<string, unknown>,
    platforms?: string[],
  ) => {
    os: string[];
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
const platformsFile = join(repo, "packaging", "platforms.json");
const require = createRequire(import.meta.url);
const launcher = require(join(npmDir, "lib", "launcher.js")) as Launcher;
const install = require(join(npmDir, "lib", "install.js")) as Install;
const selfLinkLib = require(join(npmDir, "lib", "self-link.js")) as SelfLink;
const assemble = (await import(
  pathToFileURL(join(repo, "scripts", "js", "dist-assemble.mjs")).href
)) as Assemble;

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
  // What the assembler adds: the launcher reads the platform list next to itself.
  copyFileSync(platformsFile, join(root, "lib", "platforms.json"));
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
    expect(launcher.platformPackage("win32", "x64")).toBe("@buleex/navori-win32-x64");
    expect(launcher.platformPackage("freebsd", "x64")).toBeUndefined();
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
    expect(launcher.noBinaryMessage(root, "freebsd", "x64")).toBe(
      "navori 9.9.9 has no native binary for freebsd-x64. Supported: darwin, linux and win32 on arm64/x64. " +
        "Otherwise pin navori@0.13.1 exactly (last release with the TypeScript CLI).\n",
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
  it("declara los cuatro paquetes navori-<os>-<cpu> y no empaca TS alguno", () => {
    const ts = { license: "MIT", engines: { node: ">=22.12" } };
    const main = assemble.mainManifest("1.2.3", ts);
    expect(main.optionalDependencies).toEqual({
      "navori-darwin-arm64": "1.2.3",
      "navori-darwin-x64": "1.2.3",
      "navori-linux-arm64": "1.2.3",
      "navori-linux-x64": "1.2.3",
      "@buleex/navori-win32-arm64": "1.2.3",
      "@buleex/navori-win32-x64": "1.2.3",
    });
    expect(main.os).toEqual(["darwin", "linux", "win32"]);
    expect(main.bin).toEqual({
      navori: "bin/navori",
      "navori-native-hook": "bin/navori-native-hook",
      "navori-rust": "bin/navori-rust",
    });
    expect(main.scripts).toEqual({ postinstall: "node postinstall.js" });
    expect(main.files).toEqual(["bin", "lib", "postinstall.js", "README.md"]);
    expect(assemble.platformManifest("linux-arm64", "1.2.3", ts)).toMatchObject({
      name: "navori-linux-arm64",
      os: ["linux"],
      cpu: ["arm64"],
    });
  });

  // One list: W-main adds win32 by editing packaging/platforms.json alone.
  it("packaging/platforms.json, el campo os de npm y los paquetes por plataforma coinciden", () => {
    const listed = (JSON.parse(readFileSync(platformsFile, "utf8")) as { platforms: string[] })
      .platforms;
    expect(listed.length).toBeGreaterThan(0);
    expect(launcher.PLATFORMS).toEqual(listed);
    expect(assemble.PLATFORMS).toEqual(listed);
    const main = assemble.mainManifest("1.2.3", {});
    expect(new Set(main.os)).toEqual(new Set(listed.map((p) => p.split("-")[0])));
    expect(Object.keys(main.optionalDependencies)).toEqual(
      listed.map((p) => (p.startsWith("win32-") ? `@buleex/navori-${p}` : `navori-${p}`)),
    );
    for (const platform of listed) {
      const [os, cpu] = platform.split("-");
      expect(assemble.platformManifest(platform, "1.2.3", {})).toMatchObject({
        os: [os],
        cpu: [cpu],
      });
    }
    // The list names win32, so the field does too.
    expect(main.os).toEqual(["darwin", "linux", "win32"]);
  });

  it("una entrada win32 en la lista añade win32 a os y nombra el binario navori.exe", () => {
    const withWin = [...new Set([...launcher.PLATFORMS, "win32-x64"])];
    const main = assemble.mainManifest("1.2.3", {}, withWin);
    expect(main.os).toEqual(["darwin", "linux", "win32"]);
    expect(main.optionalDependencies["@buleex/navori-win32-x64"]).toBe("1.2.3");
    expect(launcher.binaryName("win32")).toBe("navori.exe");
    expect(assemble.binaryName("win32-x64")).toBe("navori.exe");
    expect(assemble.binaryName("linux-x64")).toBe("navori");
    const out = scratch();
    const exe = join(out, "src.exe");
    writeFileSync(exe, "MZ");
    const dirs = assemble.assemble({
      out,
      binaries: { "win32-x64": exe },
      version: "1.2.3",
      platforms: withWin,
    });
    expect(existsSync(join(dirs.platforms["win32-x64"] ?? "", "bin", "navori.exe"))).toBe(true);
    // The JS shim stays: the bins of the main package are not replaced on win32.
    expect(readFileSync(join(dirs.main, "bin", "navori"), "utf8")).toContain("launcher.js");
    expect(readFileSync(join(dirs.main, "lib", "platforms.json"), "utf8")).toBe(
      readFileSync(platformsFile, "utf8"),
    );
    expect(
      install.linkBinary({ root: dirs.main, binary: exe, env: {}, platform: "win32" }),
    ).toMatch(/kept the JS bins: win32/);
  });

  // Covers: R22
  it("check-release exige la misma versión en Cargo y packages/cli, y packages/cli privado", () => {
    expect(() => assemble.assertReleaseVersions("0.13.0", "0.13.0")).not.toThrow();
    expect(() => assemble.assertReleaseVersions("0.13.0-rust.1", "0.12.5")).toThrow(
      "Cargo.toml is 0.13.0-rust.1 but packages/cli/package.json is 0.12.5",
    );
    expect(() => assemble.assertPrivateCli({ private: true })).not.toThrow();
    expect(() => assemble.assertPrivateCli({})).toThrow("must be private: true");
    expect(() => assemble.assertPrivateCli({ private: "true" })).toThrow("must be private: true");
    // the command itself, on this checkout
    const run = spawnSync(
      process.execPath,
      [join(repo, "scripts", "js", "dist-assemble.mjs"), "check-release"],
      {
        encoding: "utf8",
      },
    );
    expect(run.status, run.stderr).toBe(0);
    expect(run.stdout).toContain("release guards hold");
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
