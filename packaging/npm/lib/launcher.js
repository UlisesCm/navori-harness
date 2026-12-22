"use strict";
// Spec 0062 T6 (R22; D17 of 0057, D53): what the `navori` npm package runs when its bins are still
// these JS files, either because the postinstall did not run (`--ignore-scripts`, scripts blocked
// by default in bun and pnpm) or because this platform has no binary (then it only explains so).

const { spawnSync } = require("node:child_process");
const { existsSync, readFileSync } = require("node:fs");
const { join } = require("node:path");

/**
 * The platform list, `process.platform`-`process.arch` keys: `packaging/platforms.json` in the
 * repo, a copy of it in `lib/` once assembled. It is the one place that says which platforms ship a
 * binary: the assembler, the probe, the npm `os` field and the release matrices follow it.
 * @returns {string[]}
 */
function loadPlatforms() {
  const own = join(__dirname, "platforms.json");
  const file = existsSync(own) ? own : join(__dirname, "..", "..", "platforms.json");
  return JSON.parse(readFileSync(file, "utf8")).platforms;
}

/** The platforms with a binary package (R21); anything else has no binary. */
const PLATFORMS = loadPlatforms();

/**
 * The file name of the binary inside a platform package: `navori.exe` on win32, `navori` elsewhere.
 * @param {string} platform `process.platform`, or a `<os>-<cpu>` key
 * @returns {string}
 */
function binaryName(platform = process.platform) {
  return platform === "win32" || platform.startsWith("win32-") ? "navori.exe" : "navori";
}

/**
 * The npm name of a platform package. The win32 ones are scoped because npm's spam filter refused
 * the new unscoped name `navori-win32-arm64` (E403); the others keep the names already published.
 * @param {string} key `<os>-<cpu>`
 * @returns {string}
 */
function packageName(key) {
  return key.startsWith("win32-") ? `@buleex/navori-${key}` : `navori-${key}`;
}

/** Exit code of `navori-native-hook` and `navori-rust` without a binary: the hook prologue runs its shell body. */
const NO_NATIVE_HOOK = 127;

/**
 * The platform package for this process, if one exists.
 * @param {string} platform
 * @param {string} arch
 * @returns {string | undefined}
 */
function platformPackage(platform = process.platform, arch = process.arch) {
  const key = `${platform}-${arch}`;
  return PLATFORMS.includes(key) ? packageName(key) : undefined;
}

/**
 * The binary the platform package installed next to this package, if any.
 * @param {string} root the `navori` package directory
 * @returns {string | undefined}
 */
function findBinary(root, pkg = platformPackage(), platform = process.platform) {
  if (pkg === undefined) return undefined;
  try {
    return require.resolve(`${pkg}/bin/${binaryName(platform)}`, { paths: [root] });
  } catch {
    // An optional dependency the manager skipped, or one that failed to install.
    return undefined;
  }
}

/** The last release that shipped the TypeScript CLI: the way out for a platform without a binary. */
const LAST_TS_RELEASE = "0.13.1";

/**
 * What `navori` prints when this platform has no binary.
 * @param {string} root the `navori` package directory
 * @param {string} platform
 * @param {string} arch
 * @returns {string}
 */
function noBinaryMessage(root, platform = process.platform, arch = process.arch) {
  const { version } = require(join(root, "package.json"));
  return (
    `navori ${version} has no native binary for ${platform}-${arch}. Supported: darwin, linux and win32 on arm64/x64. ` +
    `Otherwise pin navori@${LAST_TS_RELEASE} exactly (last release with the TypeScript CLI).\n`
  );
}

/**
 * The environment of whoever ran the bin, without what pnpm's shell shim added: it prepends its
 * store directories (`.../.pnpm/...`) to `NODE_PATH`, and the binary will not model a hook under a
 * `NODE_*` variable it did not get from the engine.
 * @param {NodeJS.ProcessEnv} env
 * @returns {NodeJS.ProcessEnv}
 */
function callerEnv(env) {
  if (env.NODE_PATH === undefined) return env;
  const kept = env.NODE_PATH.split(":").filter((dir) => !/\/\.pnpm(\/|$)/.test(dir));
  const next = { ...env };
  if (kept.length === 0) delete next.NODE_PATH;
  else next.NODE_PATH = kept.join(":");
  return next;
}

/**
 * What a bin runs: the binary, or nothing (exit 127 for the native hook and `navori-rust`, exit 1 and an explanation for `navori`).
 * @param {"navori" | "navori-native-hook" | "navori-rust"} name
 * @param {{ root: string, binary?: string, argv: string[], env: NodeJS.ProcessEnv }} options
 * @returns {{ program: string, args: string[], env: NodeJS.ProcessEnv } | { exit: number, explain?: boolean }}
 */
function plan(name, { root, binary, argv, env }) {
  if (binary !== undefined) return { program: binary, args: argv, env: callerEnv(env) };
  // `navori-rust` is the name the hook prologue looks up: it behaves as `navori-native-hook`.
  if (name !== "navori") return { exit: NO_NATIVE_HOOK };
  return { exit: 1, explain: true };
}

/**
 * Runs a bin and ends this process the way the child ended (exit code or signal).
 * @param {"navori" | "navori-native-hook" | "navori-rust"} name
 * @param {string} root
 */
function launch(name, root) {
  // Only the `navori` bin answers it; the hooks' names (`navori-rust`, `navori-native-hook`) never do.
  if (name === "navori" && process.argv[2] === "self-link") require("./self-link.js").run(root);
  const step = plan(name, { root, binary: findBinary(root), argv: process.argv.slice(2), env: process.env });
  if ("exit" in step) {
    if (step.explain === true) process.stderr.write(noBinaryMessage(root));
    process.exit(step.exit);
  }
  const result = spawnSync(step.program, step.args, { stdio: "inherit", env: step.env });
  if (result.error !== undefined) {
    process.stderr.write(`navori: cannot run ${step.program}: ${result.error.message}\n`);
    process.exit(1);
  }
  if (result.signal !== null) process.kill(process.pid, result.signal);
  process.exit(result.status ?? 1);
}

module.exports = { PLATFORMS, NO_NATIVE_HOOK, loadPlatforms, binaryName, packageName, platformPackage, findBinary, noBinaryMessage, callerEnv, plan, launch };
