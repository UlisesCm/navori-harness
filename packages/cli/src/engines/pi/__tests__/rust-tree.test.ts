import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { DefaultResourceLoader, type LoadExtensionsResult } from "@earendil-works/pi-coding-agent";
import { afterEach, describe, expect, it } from "vitest";
import { RUST_BIN } from "../../../__tests__/helpers/rust-bin.ts";

/**
 * Spec 0059 D39 (R19): this smoke proves the tree `navori-rust` renders loads where it runs. The
 * `pi` fixture rendered with `navori-rust render --apply` loads in Pi's real
 * `DefaultResourceLoader` and registers handlers and tools. The byte comparison with the frozen TS
 * render belongs to the oracle (`crates/navori-oracle-tests`), and the Codex `config.toml` parse
 * check to `crates/navori-cli/tests/render.rs`.
 *
 * Needs `target/debug/navori-rust` (or `NAVORI_RUST_BIN`), as `bun run oracle:rust` leaves it.
 * Without it the suite is skipped, unless `NAVORI_RUST_TREE=1` (the `oracle` job of `rust.yml`),
 * where a missing binary fails.
 */

interface Oracle {
  FIXTURES_DIR: string;
  copyFixture: (from: string, to: string) => void;
}

const PKG = resolve(import.meta.dirname, "../../../..");
const ROOT = resolve(PKG, "../..");
const REQUIRED = process.env.NAVORI_RUST_TREE === "1";
const ready = existsSync(RUST_BIN);
const oracle = (await import(
  pathToFileURL(join(ROOT, "scripts", "js", "rust-oracle.mjs")).href
)) as Oracle;

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** Copies `fixture` to a fresh repo, renders it with the Rust binary and returns the repo. */
function render(fixture: string): string {
  const work = mkdtempSync(join(tmpdir(), "navori-rust-tree-"));
  dirs.push(work);
  const repo = join(work, "repo");
  oracle.copyFixture(join(oracle.FIXTURES_DIR, fixture), repo);
  for (const dir of ["home", "backups"]) mkdirSync(join(work, dir));
  const run = spawnSync(RUST_BIN, ["render", "--apply"], {
    cwd: repo,
    encoding: "utf8",
    timeout: 120_000,
    env: {
      PATH: process.env.PATH ?? "",
      HOME: join(work, "home"),
      NAVORI_BACKUP_ROOT: join(work, "backups"),
      NO_COLOR: "1",
    },
  });
  expect(run.status, `${run.stdout}\n${run.stderr}`).toBe(0);
  return repo;
}

/** What Pi's real loader makes of the repo's project extensions. */
async function load(repo: string): Promise<LoadExtensionsResult> {
  const agentDir = join(repo, "..", "agent");
  mkdirSync(agentDir, { recursive: true });
  const loader = new DefaultResourceLoader({ cwd: repo, agentDir });
  await loader.reload({ resolveProjectTrust: async () => true });
  return loader.getExtensions();
}

describe.skipIf(!ready && !REQUIRED)("árbol de navori-rust", () => {
  // Covers: R19, R62
  it("la extensión Pi que escribe navori-rust carga en el cargador real de Pi", async () => {
    expect(existsSync(RUST_BIN), `${RUST_BIN}: run bun run oracle:rust`).toBe(true);
    const loaded = await load(render("pi"));
    expect(loaded.errors).toEqual([]);
    const navori = loaded.extensions.find((e) => e.path.endsWith(".pi/extensions/navori.ts"));
    expect(navori, loaded.extensions.map((e) => e.path).join(", ")).toBeDefined();
    expect(navori?.handlers.size).toBeGreaterThan(0);
    expect(navori?.tools.size).toBeGreaterThan(0);
  });
});
