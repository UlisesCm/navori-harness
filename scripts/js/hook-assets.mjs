import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * The hook-asset pieces of the render that repo tooling needs and no `navori` subcommand serves:
 * the role and engram policy `case` bodies, the manifest dependencies that apply to a script and
 * the native signature. They run the same Rust code the render runs, through the
 * `hook_assets` example of `navori-core` (`crates/navori-core/examples/hook_assets.rs`); nothing
 * here reimplements them. `NAVORI_HOOK_ASSETS_BIN` names a prebuilt example binary and skips
 * `cargo run`.
 */
const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

/**
 * Runs the example with `args` and returns its stdout.
 * @param {string[]} args
 * @returns {string}
 */
function run(args) {
  const bin = process.env.NAVORI_HOOK_ASSETS_BIN;
  const result = bin
    ? spawnSync(bin, args, { cwd: REPO_ROOT, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 })
    : spawnSync(
        "cargo",
        ["run", "-q", "-p", "navori-core", "--locked", "--example", "hook_assets", "--", ...args],
        { cwd: REPO_ROOT, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
      );
  if (result.status !== 0) {
    throw new Error(`hook_assets ${args[0]} failed: ${result.stderr || result.error?.message}`);
  }
  return result.stdout;
}

/** `{{rolePolicy}}` for the default roster. @returns {string} */
export const rolePolicyShell = () => run(["role-policy"]);

/** `{{engramPolicy}}` for the bundled engram manifest. @returns {string} */
export const engramPolicyShell = () => run(["engram-policy"]);

/**
 * Runs `fn` with `script` written to a scratch file.
 * @template T
 * @param {string} script
 * @param {(path: string) => T} fn
 * @returns {T}
 */
function withScript(script, fn) {
  const dir = mkdtempSync(join(tmpdir(), "navori-hook-assets-"));
  try {
    const path = join(dir, "script.sh");
    writeFileSync(path, script);
    return fn(path);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/**
 * The manifest dependencies of `hookId` that apply to `script`, in digest order.
 * @param {string} manifestPath `crates/ported.json`
 * @param {string} hookId
 * @param {string} script
 * @returns {string[]}
 */
export function activeDeps(manifestPath, hookId, script) {
  return withScript(script, (path) => run(["active-deps", manifestPath, hookId, path]))
    .split("\n")
    .filter(Boolean);
}

/**
 * `script` signed for `implementation` over the bytes of the `depPaths` files, in order.
 * @param {string} script
 * @param {string} implementation
 * @param {string[]} depPaths
 * @returns {string}
 */
export function signNativeScript(script, implementation, depPaths) {
  return withScript(script, (path) => run(["sign", implementation, path, ...depPaths]));
}
