"use strict";
// Spec 0062 T6 (R22; D17 of 0057, D53): the postinstall puts the platform binary in place of the
// JS bins, so `navori`, `navori-native-hook` and `navori-rust` (the name the hook prologue looks up) start without Node. It only does so when the binary
// answers `--version` with this package's version; otherwise the JS bins stay and run it through
// Node (F43). It never fails the install. `navori self-link` (lib/self-link.js) reuses `linkBinary`
// for the installs where the manager blocked this script.

const { spawnSync } = require("node:child_process");
const { randomBytes } = require("node:crypto");
const fs = require("node:fs");
const { join } = require("node:path");
const { findBinary, platformPackage } = require("./launcher.js");

const BINS = ["navori", "navori-native-hook", "navori-rust"];

/**
 * pnpm links bins through a shell shim that runs `node <bin>`, so a native file there would be
 * handed to Node: under pnpm the JS bins stay.
 * @param {NodeJS.ProcessEnv} env
 */
function shimsRunNode(env) {
  return (env.npm_config_user_agent ?? "").startsWith("pnpm/");
}

/** A temporary name next to `target` that nobody can predict, so a planted file or link is never followed. */
function tempName(target, kind) {
  return `${target}.${kind}-${randomBytes(8).toString("hex")}.tmp`;
}

/**
 * Replaces the three bins with `binary`, all or none: every copy is staged first under an
 * unpredictable name (created exclusively), the originals are saved, and if a rename fails the
 * bins already replaced are restored. No `*.tmp` is left behind.
 * @param {{ root: string, binary?: string, env: NodeJS.ProcessEnv, platform?: string, ops?: Pick<typeof fs, "copyFileSync" | "chmodSync" | "renameSync" | "rmSync" | "readFileSync"> }} options
 * `ops` exists so tests can inject a failing filesystem.
 * @returns {string} what happened, for the install log
 */
function linkBinary({ root, binary, env, platform = process.platform, ops = fs }) {
  if (shimsRunNode(env)) return "kept the JS bins: pnpm runs bins through node";
  // npm's `.cmd` shims on Windows also run `node <bin>`, and a `.exe` cannot take the extensionless bin's place.
  if (platform === "win32") return "kept the JS bins: win32 runs bins through the Node shim";
  if (binary === undefined) return "kept the JS bins: no binary for this platform";
  const { version } = JSON.parse(ops.readFileSync(join(root, "package.json"), "utf8"));
  const probe = spawnSync(binary, ["--version"], { encoding: "utf8", timeout: 10_000 });
  const reported = probe.status === 0 ? probe.stdout.trim() : undefined;
  if (reported !== version) {
    return `kept the JS bins: ${binary} --version answered ${reported ?? "nothing"}, expected ${version}`;
  }
  const entries = BINS.map((name) => {
    const target = join(root, "bin", name);
    return { target, staged: tempName(target, "new"), saved: tempName(target, "old"), replaced: false };
  });
  try {
    for (const entry of entries) {
      ops.copyFileSync(binary, entry.staged, fs.constants.COPYFILE_EXCL);
      ops.chmodSync(entry.staged, 0o755);
      ops.copyFileSync(entry.target, entry.saved, fs.constants.COPYFILE_EXCL);
    }
    for (const entry of entries) {
      // Same directory, so each replacement is atomic: a bin is either the JS file or the binary.
      ops.renameSync(entry.staged, entry.target);
      entry.replaced = true;
    }
  } catch (error) {
    for (const entry of entries) {
      if (!entry.replaced) continue;
      try {
        ops.renameSync(entry.saved, entry.target);
      } catch {
        // The binary stays in that bin: still a working bin; reinstalling restores the JS file.
      }
    }
    throw error;
  } finally {
    for (const entry of entries) {
      ops.rmSync(entry.staged, { force: true });
      ops.rmSync(entry.saved, { force: true });
    }
  }
  return `linked ${binary}`;
}

/** Entry point of `postinstall.js`. */
function postinstall(root) {
  let outcome;
  try {
    outcome = linkBinary({ root, binary: findBinary(root), env: process.env });
  } catch (error) {
    outcome = `kept the JS bins: ${error instanceof Error ? error.message : String(error)}`;
  }
  process.stdout.write(`navori postinstall: ${outcome}\n`);
  // Not a failure of the install: the package is still there, but `navori` will only explain itself.
  if (platformPackage() === undefined) {
    process.stderr.write(
      `navori postinstall: warning: no native binary for ${process.platform}-${process.arch} ` +
        "(supported: darwin/linux arm64/x64). On Windows use WSL2, or pin navori@0.13.1 exactly (last release with the TypeScript CLI).\n",
    );
  }
}

module.exports = { BINS, shimsRunNode, linkBinary, postinstall };
