import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { exitOnHelp } from "./script-help.mjs";
import { isMain } from "./is-main.mjs";

/**
 * Spec 0062 T6 (R21, R22; D17 of 0057, D51, D53): assembles the npm packages of the cutover without
 * publishing them. During coexistence `packages/cli` keeps shipping the TS untouched (R4), so the
 * Rust distribution is staged apart:
 *
 *   <out>/navori/                 `navori`: JS bins, postinstall and `optionalDependencies` on the four
 *                                 platform packages
 *   <out>/navori-<os>-<cpu>/      `navori-<os>-<cpu>` (scoped `@buleex/` on win32): the binary as
 *                                 `bin/navori`, with `os`/`cpu`
 *
 *   node scripts/js/dist-assemble.mjs --out <dir> --binary linux-x64=<path> [--binary ...] [--pack]
 *
 * `--pack` leaves one tarball per package in `<out>` and prints their paths as JSON. The package
 * carries no TypeScript: a platform without a binary gets an explanation from the launcher
 * (packaging/npm/lib/launcher.js), and `packaging/legacy.json` only names the commit the oracle
 * builds its reference from.
 */

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const PACKAGING = join(REPO_ROOT, "packaging");

const launcher = createRequire(import.meta.url)(join(PACKAGING, "npm", "lib", "launcher.js"));

/** The binary platforms (R21), named as `process.platform`-`process.arch`: `packaging/platforms.json`, the one list. */
export const PLATFORMS = launcher.PLATFORMS;

/** The binary's file name in a platform package (`navori.exe` on win32). */
export const binaryName = launcher.binaryName;

/**
 * The npm `os` field of the `navori` package, derived from the platform list: every OS that has a
 * binary and no other, so a platform added to the list is installable without a second edit.
 * @param {string[]} platforms
 * @returns {string[]}
 */
export const npmOs = (platforms) => [...new Set(platforms.map((p) => p.split("-")[0]))];

/** The npm name of a platform package (D51; Plan B of Q24: no `navori` org), as the launcher resolves it. */
export const platformPackage = launcher.packageName;

/** The version the binaries report: the Cargo workspace's, which the postinstall compares. */
export function workspaceVersion(root = REPO_ROOT) {
  const toml = readFileSync(join(root, "Cargo.toml"), "utf8");
  const section = toml.slice(toml.indexOf("[workspace.package]"));
  const match = /^version\s*=\s*"([^"]+)"/m.exec(section);
  if (match === null) throw new Error("Cargo.toml has no [workspace.package] version");
  return match[1];
}

/**
 * Normalizes `npm pack --json` output: npm 11 prints an array of entries, npm 12 an object keyed by
 * package name (#1951).
 * @param {unknown} parsed the parsed stdout
 * @returns {Array<Record<string, unknown>>}
 */
export function packEntries(parsed) {
  if (Array.isArray(parsed)) return parsed;
  if (parsed !== null && typeof parsed === "object") return Object.values(parsed);
  throw new Error(`npm pack --json returned an unexpected shape: ${parsed === null ? "null" : typeof parsed}`);
}

/**
 * The tarball filename from `npm pack --json` stdout, which must hold exactly one entry.
 * @param {string} stdout
 * @returns {string}
 */
function packedFilename(stdout) {
  const entries = packEntries(JSON.parse(stdout));
  if (entries.length !== 1) throw new Error(`npm pack --json returned ${entries.length} entries, expected 1`);
  return String(entries[0].filename);
}

/**
 * The `navori` manifest: the TS package's metadata, both bins, the postinstall and the four
 * platform packages as optional dependencies at the same version.
 * @param {string} version
 * @param {Record<string, unknown>} ts the `packages/cli/package.json` it inherits metadata from
 */
export function mainManifest(version, ts, platforms = PLATFORMS) {
  return {
    name: "navori",
    version,
    description: ts.description,
    license: ts.license,
    repository: ts.repository,
    homepage: ts.homepage,
    keywords: ts.keywords,
    bin: { navori: "bin/navori", "navori-native-hook": "bin/navori-native-hook", "navori-rust": "bin/navori-rust" },
    files: ["bin", "lib", "postinstall.js", "README.md"],
    scripts: { postinstall: "node postinstall.js" },
    os: npmOs(platforms),
    optionalDependencies: Object.fromEntries(platforms.map((p) => [platformPackage(p), version])),
    engines: ts.engines,
  };
}

/** A platform package's manifest: installed only where `os` and `cpu` match. */
export function platformManifest(platform, version, ts) {
  const [os, cpu] = platform.split("-");
  return {
    name: platformPackage(platform),
    version,
    description: `The navori binary for ${platform}.`,
    license: ts.license,
    repository: ts.repository,
    os: [os],
    cpu: [cpu],
    files: ["bin"],
  };
}

/**
 * Writes the packages under `out`.
 * @param {{ out: string, binaries: Record<string, string>, version?: string, platforms?: string[] }} options
 * `platforms` defaults to the list; tests pass another one to exercise a platform not shipped yet.
 * @returns {{ main: string, platforms: Record<string, string> }} the package directories
 */
export function assemble({ out, binaries, version = workspaceVersion(), platforms: list = PLATFORMS }) {
  for (const platform of Object.keys(binaries)) {
    if (!list.includes(platform)) throw new Error(`unknown platform ${platform}; expected one of ${list.join(", ")}`);
  }
  const ts = JSON.parse(readFileSync(join(REPO_ROOT, "packages", "cli", "package.json"), "utf8"));
  const main = join(out, "navori");
  rmSync(main, { recursive: true, force: true });
  mkdirSync(main, { recursive: true });
  cpSync(join(PACKAGING, "npm"), main, { recursive: true });
  for (const bin of ["navori", "navori-native-hook", "navori-rust"]) chmodSync(join(main, "bin", bin), 0o755);
  copyFileSync(join(REPO_ROOT, "packages", "cli", "README.md"), join(main, "README.md"));
  // The launcher reads the list next to itself once installed, where `packaging/` is not.
  copyFileSync(join(PACKAGING, "platforms.json"), join(main, "lib", "platforms.json"));
  writeFileSync(join(main, "package.json"), `${JSON.stringify(mainManifest(version, ts, list), null, 2)}\n`);

  /** @type {Record<string, string>} */
  const platforms = {};
  for (const [platform, binary] of Object.entries(binaries)) {
    const dir = join(out, `navori-${platform}`);
    rmSync(dir, { recursive: true, force: true });
    mkdirSync(join(dir, "bin"), { recursive: true });
    const file = join(dir, "bin", binaryName(platform));
    copyFileSync(binary, file);
    if (!platform.startsWith("win32-")) chmodSync(file, 0o755);
    writeFileSync(join(dir, "package.json"), `${JSON.stringify(platformManifest(platform, version, ts), null, 2)}\n`);
    platforms[platform] = dir;
  }
  return { main, platforms };
}

/** `npm pack` of a package directory into `dest`; returns the tarball's path. */
export function pack(dir, dest) {
  // npm is `npm.cmd` on Windows, which only a shell can start.
  const run = spawnSync("npm", ["pack", "--pack-destination", dest, "--json"], { cwd: dir, encoding: "utf8", shell: process.platform === "win32" }); // nosemgrep: javascript.lang.security.audit.spawn-shell-true.spawn-shell-true -- release tooling: the only variable argument is the output directory its own operator passes
  if (run.status !== 0) throw new Error(`npm pack ${dir} failed: ${run.stderr}`);
  return join(dest, packedFilename(run.stdout));
}

/**
 * @param {string[]} argv
 * @returns {{ out: string, binaries: Record<string, string>, pack: boolean }}
 */
export function parseArgs(argv) {
  /** @type {Record<string, string>} */
  const binaries = {};
  let out;
  let packIt = false;
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === "--pack") {
      packIt = true;
      continue;
    }
    const value = argv[++i];
    if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`);
    if (flag === "--out") out = resolve(value);
    else if (flag === "--binary") {
      const at = value.indexOf("=");
      if (at <= 0) throw new Error("--binary must be <os>-<cpu>=<path>");
      binaries[value.slice(0, at)] = resolve(value.slice(at + 1));
    } else throw new Error(`unknown option ${flag}`);
  }
  if (out === undefined) throw new Error("--out is required");
  return { out, binaries, pack: packIt };
}

/**
 * The check before publishing that the binary's version (Cargo) is the stamp (`packages/cli`): the
 * hooks run a ported subcommand in process only when `navori --version` answers STAMP_VERSION
 * (`hook_facts.rs` `in_process`, plan-gate `same_version`), and the published `navori` is the binary.
 * @param {string} workspace the `[workspace.package]` version of `Cargo.toml`
 * @param {string} stamp the `packages/cli/package.json` version
 */
export function assertReleaseVersions(workspace, stamp) {
  if (workspace !== stamp) {
    throw new Error(
      `Cargo.toml is ${workspace} but packages/cli/package.json is ${stamp}: the published navori would answer --version with ${workspace}, so the hooks' in-process lane would never run; set both to the release version`,
    );
  }
}

/**
 * The check before publishing that `packages/cli` cannot be published by mistake: its manifest is
 * `private`, so `npm publish` there refuses instead of shipping the TS as `navori`.
 * @param {{ private?: unknown }} manifest `packages/cli/package.json`
 */
export function assertPrivateCli(manifest) {
  if (manifest.private !== true) {
    throw new Error("packages/cli/package.json must be private: true, so npm publish there cannot ship the TS as navori");
  }
}

async function main(argv) {
  if (argv[0] === "check-release") {
    if (argv.length > 1) throw new Error("check-release takes no options");
    const cli = JSON.parse(readFileSync(join(REPO_ROOT, "packages", "cli", "package.json"), "utf8"));
    assertReleaseVersions(workspaceVersion(), cli.version);
    assertPrivateCli(cli);
    process.stdout.write(`dist-assemble: release guards hold (${cli.version}, packages/cli private)\n`);
    return 0;
  }
  const options = parseArgs(argv);
  mkdirSync(options.out, { recursive: true });
  const dirs = assemble({ out: options.out, binaries: options.binaries });
  if (!options.pack) {
    process.stdout.write(`${JSON.stringify(dirs)}\n`);
    return 0;
  }
  const tarballs = {
    main: pack(dirs.main, options.out),
    platforms: Object.fromEntries(Object.entries(dirs.platforms).map(([p, dir]) => [p, pack(dir, options.out)])),
  };
  process.stdout.write(`${JSON.stringify(tarballs)}\n`);
  return 0;
}

const USAGE = `usage: node scripts/js/dist-assemble.mjs --out <dir> --binary linux-x64=<path> [--binary ...] [--pack]
       node scripts/js/dist-assemble.mjs check-release
  -h, --help  print this text and exit`;

if (isMain(import.meta.url)) {
  exitOnHelp(process.argv.slice(2), USAGE);
  try {
    process.exitCode = await main(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`dist-assemble: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
