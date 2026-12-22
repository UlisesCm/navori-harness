import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { PLATFORMS, binaryName, platformPackage as packageName } from "./dist-assemble.mjs";
import { isScript } from "./dist-probe.mjs";
import { isMain } from "./is-main.mjs";

/**
 * #1950: installs a locally packed navori into a FRESH project for acceptance, and fails unless every
 * installed binary is byte for byte the locally built one.
 *
 *   node scripts/js/dist-install-local.mjs --packs <dist-assemble --pack out dir> --binary <navori-rust> --into <dir>
 *   node scripts/js/dist-install-local.mjs --main <navori.tgz> --platform <navori-os-cpu.tgz> --binary <navori-rust> --into <dir>
 *
 * Why it is strict. The postinstall of `navori` COPIES the platform binary over
 * `node_modules/navori/bin/{navori,navori-native-hook,navori-rust}` once, when `navori` itself is
 * installed; npm does not reinstall an unchanged `navori` tarball, so swapping the platform package
 * later leaves those copies stale, and `--version` cannot tell (a registry binary of the same version
 * passes). Installing only the main tarball also pulls the registry's platform package when that
 * version is already published. So: a target that already holds an install is refused, both tarballs go
 * in ONE `npm install`, and the sha256 of each binary is compared with `--binary`.
 */

/** The bins the postinstall copies the binary over. */
export const BIN_NAMES = ["navori", "navori-rust", "navori-native-hook"];
const LOCKFILES = ["package-lock.json", "npm-shrinkwrap.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb"];

/** @param {string} file */
export function sha256(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

/**
 * Finds the main and the platform tarball of `dist-assemble --pack` in its output directory.
 * @param {string} dir
 * @param {string} platform `<os>-<cpu>`
 * @returns {{ main: string, platform: string }}
 */
export function findPacks(dir, platform) {
  const files = readdirSync(dir);
  const main = files.filter((f) => /^navori-\d[^/]*\.tgz$/.test(f));
  // `npm pack` names the tarball of `@scope/name` as `scope-name-<version>.tgz`.
  const prefix = `${packageName(platform).replace("@", "").replace("/", "-")}-`;
  const plat = files.filter((f) => f.startsWith(prefix) && f.endsWith(".tgz"));
  if (main.length !== 1 || plat.length !== 1) {
    throw new Error(`${dir} must hold exactly one navori-<version>.tgz and one ${prefix}<version>.tgz (found ${main.length} and ${plat.length})`);
  }
  return { main: join(dir, main[0]), platform: join(dir, plat[0]) };
}

/**
 * Throws unless `dir` can take a clean install: no node_modules, no lockfile, no dependencies declared.
 * @param {string} dir
 */
export function assertFreshTarget(dir) {
  if (!existsSync(dir)) return;
  const found = [];
  if (existsSync(join(dir, "node_modules"))) found.push("node_modules");
  for (const lock of LOCKFILES) if (existsSync(join(dir, lock))) found.push(lock);
  const manifest = join(dir, "package.json");
  if (existsSync(manifest)) {
    const json = JSON.parse(readFileSync(manifest, "utf8"));
    for (const key of ["dependencies", "devDependencies", "optionalDependencies"]) {
      if (Object.keys(json[key] ?? {}).length > 0) found.push(`package.json ${key}`);
    }
  }
  if (found.length > 0) {
    throw new Error(
      `${dir} already has an install (${found.join(", ")}): reinstalling over it leaves the postinstall's copies of the binary stale (#1950). Use a fresh, empty directory`,
    );
  }
}

/**
 * The failures of an installed project: each path whose binary differs from `binary`. The JS bins
 * count only when the postinstall linked them (a bin that is still a `#!` launcher is skipped).
 * @param {{ project: string, platformPackage: string, binary: string }} s
 * @returns {{ failures: string[], lines: string[], case: "linked" | "js-launcher" | "mixed" }}
 */
export function verifyInstall({ project, platformPackage, binary }) {
  const want = sha256(binary);
  const failures = [];
  const lines = [];
  const check = (file) => {
    if (!existsSync(file)) {
      failures.push(`${file} is missing`);
      return;
    }
    const got = sha256(file);
    lines.push(`${got === want ? "ok  " : "FAIL"} ${got.slice(0, 16)} ${file}`);
    if (got !== want) failures.push(`${file} sha256 ${got} != ${want} (the binary under test)`);
  };
  check(join(project, "node_modules", platformPackage, "bin", binaryName(platformPackage.replace(/^(@[^/]+\/)?navori-/, ""))));
  let scripts = 0;
  for (const name of BIN_NAMES) {
    const file = join(project, "node_modules", "navori", "bin", name);
    if (existsSync(file) && isScript(file)) {
      scripts += 1;
      lines.push(`skip ${"-".repeat(16)} ${file} (JS launcher)`);
    } else check(file);
  }
  const installCase = scripts === 0 ? "linked" : scripts === BIN_NAMES.length ? "js-launcher" : "mixed";
  // The postinstall replaces all bins or none, so a mix of binary and launcher is a broken install.
  if (installCase === "mixed") failures.push(`${join(project, "node_modules", "navori", "bin")} mixes the binary and JS launchers`);
  return { failures, lines, case: installCase };
}

/**
 * Runs `npm` and returns its status and output. The default of {@link installLocal}'s `runNpm`.
 * @param {string} npm
 * @param {string[]} args
 * @param {string} cwd
 * @returns {{ status: number | null, output: string }}
 */
export function runNpm(npm, args, cwd) {
  const r = spawnSync(npm, args, { cwd, encoding: "utf8", timeout: 300_000 });
  return { status: r.status, output: `${r.stdout}${r.stderr}${r.error ? String(r.error) : ""}` };
}

/**
 * Installs both tarballs into `into` with one `npm install` and verifies every binary.
 * @param {{ main: string, platform: string, binary: string, into: string, platformName?: string, npm?: string, runNpm?: typeof runNpm }} o
 * @returns {{ failures: string[], report: string[] }}
 */
export function installLocal({ main, platform, binary, into, platformName = `${process.platform}-${process.arch}`, npm = "npm", runNpm: run = runNpm }) {
  for (const file of [main, platform, binary]) {
    if (!existsSync(file)) throw new Error(`${file} does not exist`);
  }
  assertFreshTarget(into);
  mkdirSync(into, { recursive: true });
  writeFileSync(join(into, "package.json"), `${JSON.stringify({ name: "navori-local-acceptance", version: "1.0.0", private: true }, null, 2)}\n`);
  const args = ["install", "--no-audit", "--no-fund", main, platform];
  const install = run(npm, args, into);
  if (install.status !== 0) {
    throw new Error(`npm ${args.join(" ")} failed (exit ${install.status}): ${install.output.trim().slice(-400)}`);
  }
  const result = verifyInstall({ project: into, platformPackage: packageName(platformName), binary });
  const report = [`installed ${main} and ${platform} into ${into} with one npm install`, `binary under test sha256 ${sha256(binary)}`, ...result.lines, `bins: ${result.case}`];
  return { failures: result.failures, report };
}

/** @param {string[]} argv */
export function parseArgs(argv) {
  /** @type {Record<string, string>} */
  const o = {};
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    const value = argv[++i];
    if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`);
    if (!["--packs", "--main", "--platform", "--binary", "--into", "--npm"].includes(flag)) throw new Error(`unknown option ${flag}`);
    o[flag.slice(2)] = flag === "--npm" && !value.includes("/") ? value : resolve(value);
  }
  if (o.binary === undefined || o.into === undefined) throw new Error("--binary and --into are required");
  if (o.packs === undefined && (o.main === undefined || o.platform === undefined)) throw new Error("give --packs <dir>, or both --main and --platform");
  return o;
}

function main(argv) {
  const o = parseArgs(argv);
  const platformName = `${process.platform}-${process.arch}`;
  if (!PLATFORMS.includes(platformName)) throw new Error(`${platformName} has no binary package`);
  const packs = o.packs === undefined ? { main: o.main, platform: o.platform } : findPacks(o.packs, platformName);
  const { failures, report } = installLocal({ ...packs, binary: o.binary, into: o.into, platformName, npm: o.npm });
  for (const line of report) process.stdout.write(`  ${line}\n`);
  for (const f of failures) process.stderr.write(`dist-install-local: ${f}\n`);
  process.stdout.write(`dist-install-local: ${failures.length === 0 ? "every binary matches" : "MISMATCH"}\n`);
  return failures.length === 0 ? 0 : 1;
}

if (isMain(import.meta.url)) {
  try {
    process.exitCode = main(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`dist-install-local: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
