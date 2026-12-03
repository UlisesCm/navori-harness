"use strict";
// `navori self-link`: for installs where the package manager blocked the postinstall (npm
// allowScripts), the user runs this once and the three bins become the platform binary, exactly as
// the postinstall would have left them. Running it is the consent: there is no prompt, so it works
// in a Dockerfile or CI. Only the `navori` bin answers it; hooks call `navori-rust` and
// `navori-native-hook`, which never do. It touches nothing unless every precondition holds.

const fs = require("node:fs");
const { join } = require("node:path");
const { BINS, linkBinary } = require("./install.js");
const { findBinary, platformPackage } = require("./launcher.js");

/**
 * Why the bins of `root` must not be rewritten, or undefined when they may.
 * @param {string} root the `navori` package directory
 * @param {{ uid?: number }} options
 * @returns {string | undefined}
 */
function refusal(root, { uid }) {
  const real = fs.realpathSync(root);
  if (!real.split(/[\\/]/).includes("node_modules")) {
    return `${real} is not an installed package (no node_modules in its path): this looks like a development checkout`;
  }
  if (/[\\/]\.pnpm[\\/]/.test(real)) {
    return "pnpm runs bins through node, so a native file there would break: the JS bins stay";
  }
  const dir = join(root, "bin");
  const paths = [dir, ...BINS.map((name) => join(dir, name))];
  for (const path of paths) {
    const stat = fs.lstatSync(path);
    if (stat.isSymbolicLink()) return `${path} is a symlink: not rewriting through it`;
  }
  if (uid !== undefined) {
    for (const path of paths) {
      if (fs.lstatSync(path).uid !== uid) return `${path} is owned by another user (uid ${fs.lstatSync(path).uid}, you are ${uid})`;
    }
  }
  try {
    fs.accessSync(dir, fs.constants.W_OK);
  } catch {
    return `${dir} is read-only for you: reinstall with write access (for example with the permissions npm's prefix needs)`;
  }
  return undefined;
}

/**
 * @param {{ root: string, binary?: string, env: NodeJS.ProcessEnv, uid?: number, ops?: object }} options
 * @returns {{ code: number, message: string }}
 */
function selfLink({ root, binary, env, uid = process.getuid?.(), ops }) {
  try {
    if (binary === undefined) {
      return { code: 1, message: "navori self-link: no binary for this platform; the JS bins stay" };
    }
    const reason = refusal(root, { uid });
    if (reason !== undefined) return { code: 1, message: `navori self-link: ${reason}` };
    const outcome = linkBinary({ root, binary, env, ops });
    if (!outcome.startsWith("linked ")) return { code: 1, message: `navori self-link: ${outcome}` };
    const pkg = platformPackage();
    return { code: 0, message: `navori self-link: ${outcome} (${pkg ?? "platform package"}) into ${join(root, "bin")}` };
  } catch (error) {
    return { code: 1, message: `navori self-link: ${error instanceof Error ? error.message : String(error)}` };
  }
}

/** Runs `navori self-link` from the JS bin and ends the process. */
function run(root) {
  const { code, message } = selfLink({ root, binary: findBinary(root), env: process.env });
  (code === 0 ? process.stdout : process.stderr).write(`${message}\n`);
  process.exit(code);
}

module.exports = { refusal, selfLink, run };
