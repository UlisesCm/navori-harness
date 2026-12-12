import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Smoke test of the BUILT CLI on the oldest Node the published package accepts
 * (`engines.node` in package.json, run by CI's `node-floor` job).
 *
 * Plain Node on purpose: the vitest suite cannot run there, because its global
 * setup rebuilds `dist/` with tsdown, whose own floor is above the CLI's. This
 * script only spawns `dist/index.js`, so it exercises exactly what npm ships.
 * `render` and the rest of the retired commands run from the Rust binary, so the smoke loads
 * the commands that stay (`gate`, `tools`, `dominio`) and runs `tools session-context` in a repo.
 *
 * Usage: node scripts/smoke-node-floor.mjs   (after `bun run ensure-dist`)
 */

const PKG_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const CLI = join(PKG_ROOT, "dist", "index.js");
const COMMANDS = ["gate", "tools", "dominio"];

const home = mkdtempSync(join(tmpdir(), "navori-floor-home-"));
const repo = mkdtempSync(join(tmpdir(), "navori-floor-repo-"));
const env = { ...process.env, HOME: home, NO_COLOR: "1", NAVORI_BACKUP_ROOT: join(home, "backups") };

/** Runs the CLI in the fixture repo and fails the smoke on a non-zero exit, printing its output. */
function run(args) {
  const r = spawnSync(process.execPath, [CLI, ...args], { encoding: "utf-8", env, cwd: repo });
  if (r.status !== 0) {
    process.stderr.write(r.stdout + r.stderr);
    throw new Error(`navori ${args.join(" ")} exited ${r.status}`);
  }
  return r.stdout;
}

try {
  console.log(`node ${process.version} · navori ${run(["--version"]).trim()}`);
  writeFileSync(join(repo, "package.json"), JSON.stringify({ name: "floor-fixture" }), "utf-8");
  const config = { name: "floor-fixture", engines: ["claude", "agents-md"], preset: "custom", branchBase: "main" };
  writeFileSync(join(repo, "navori.config.json"), JSON.stringify(config, null, 2), "utf-8");

  for (const command of COMMANDS) run([command, "--help"]);
  const context = run(["tools", "session-context"]);
  if (!context.startsWith("#navori-session-context v1")) {
    throw new Error(`tools session-context did not emit its header: ${context.slice(0, 80)}`);
  }
  console.log(`smoke ok: ${COMMANDS.join("+")} load and session-context runs`);
} finally {
  rmSync(home, { recursive: true, force: true });
  rmSync(repo, { recursive: true, force: true });
}
