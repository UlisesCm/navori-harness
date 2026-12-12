import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { getPluginAssetsRoot } from "../../lib/render/bundled-assets.ts";
import { renderWithRust } from "./frozen-cli.ts";

/**
 * A harness rendered by the Rust binary, the render the product ships. Asset suites read the
 * rendered files instead of calling the TS engines (`buildClaudeSettings`, `render*Engine`,
 * `interpolate`), which the TS retirement deletes.
 */
export interface RenderedHarness {
  /** The rendered repo root. */
  cwd: string;
  /** Text of a rendered file, relative to {@link cwd}. */
  read(rel: string): string;
  /** A rendered file parsed as JSON. */
  json<T>(rel: string): T;
  /** Absolute path of a rendered file. */
  path(rel: string): string;
}

/** One Claude hook entry in `.claude/settings.json`. */
export interface ClaudeHookEntry {
  type?: string;
  command?: string;
  if?: string;
  timeout?: number;
}

/** One matcher bucket of a hook event in `.claude/settings.json`. */
export interface ClaudeHookBucket {
  matcher?: string;
  hooks: ClaudeHookEntry[];
}

/** The `hooks` table of a rendered `.claude/settings.json`, by event. */
export type ClaudeHooks = Record<string, ClaudeHookBucket[] | undefined>;

const cache = new Map<string, RenderedHarness>();

/**
 * Renders `config` (plus optional seed files) into a fresh temp repo with `navori-rust render
 * --apply` and returns accessors over the result. Renders are cached per input within a test
 * file: a suite that reads the same harness many times spawns the binary once.
 *
 * @param config The `navori.config.json` to render.
 * @param files Seed files written before the render, by path relative to the repo root.
 * @returns The rendered harness.
 * @throws Error when the render exits non-zero, carrying its stderr.
 */
export function renderHarness(
  config: Record<string, unknown>,
  files: Record<string, string> = {},
): RenderedHarness {
  const key = JSON.stringify([config, files]);
  const hit = cache.get(key);
  if (hit) return hit;

  const cwd = realpathSync(mkdtempSync(join(tmpdir(), "navori-rust-render-")));
  writeFileSync(join(cwd, "navori.config.json"), JSON.stringify(config, null, 2));
  for (const [rel, text] of Object.entries(files)) {
    mkdirSync(dirname(join(cwd, rel)), { recursive: true });
    writeFileSync(join(cwd, rel), text);
  }
  const run = renderWithRust(cwd, ["--apply"]);
  if (run.status !== 0) {
    throw new Error(`navori-rust render failed (exit ${run.status}): ${run.stderr || run.stdout}`);
  }

  const harness: RenderedHarness = {
    cwd,
    path: (rel) => join(cwd, rel),
    read: (rel) => readFileSync(join(cwd, rel), "utf-8"),
    json: <T>(rel: string): T => JSON.parse(readFileSync(join(cwd, rel), "utf-8")) as T,
  };
  cache.set(key, harness);
  return harness;
}

/**
 * The hooks table of the Claude settings the Rust binary renders for `config`.
 *
 * @param config The `navori.config.json` to render; `engines` should include `claude`.
 * @returns `.claude/settings.json` `hooks`, by event.
 */
export function renderedClaudeHooks(config: Record<string, unknown>): ClaudeHooks {
  return renderHarness(config).json<{ hooks?: ClaudeHooks }>(".claude/settings.json").hooks ?? {};
}

/**
 * A `navori.config.json` the Rust schema accepts, with `overrides` on top (shallow). Suites build
 * their fixtures from it, so a fixture is never a partial config that only a TS cast let through.
 *
 * @param overrides Top-level fields to set or replace.
 * @returns A valid config object.
 */
export function minimalConfig(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    name: "test",
    engines: ["claude"],
    preset: "custom",
    version: "1.0.0",
    language: "es",
    branchBase: "main",
    commits: "conventional-es",
    qualityGate: { fast: "pnpm lint", full: "pnpm lint" },
    ...overrides,
  };
}

/** One hook a plugin manifest registers, with the script it ships for it. */
export interface PluginHookScript {
  /** The plugin id (its directory under the plugin assets root). */
  plugin: string;
  event: string;
  matcher?: string;
  command: string;
  /** The `<name>.sh` the command runs. */
  script: string;
  /** Absolute path of the script's source in the plugin. */
  src: string;
}

interface PluginManifest {
  hooks?: Array<{ event: string; matcher?: string; command: string }> | null;
  scripts?: Array<{ src: string; dest: string }> | null;
}

/**
 * Every hook a bundled plugin's `plugin.json` registers whose script the plugin ships, read from
 * the manifests directly. A hook whose command names no `.sh`, or a script the manifest does not
 * ship, is left out: the lints that use this own those cases.
 *
 * @returns The plugin hooks, sorted by plugin id.
 */
export function pluginHookScripts(): PluginHookScript[] {
  const root = getPluginAssetsRoot();
  const found: PluginHookScript[] = [];
  for (const plugin of readdirSync(root).sort()) {
    const manifestPath = join(root, plugin, "plugin.json");
    if (!existsSync(manifestPath)) continue;
    const manifest = JSON.parse(readFileSync(manifestPath, "utf-8")) as PluginManifest;
    for (const hook of manifest.hooks ?? []) {
      const script = /([\w-]+\.sh)/.exec(hook.command)?.[1];
      if (script === undefined) continue;
      const shipped = (manifest.scripts ?? []).find((s) => s.dest === script);
      const src = shipped === undefined ? undefined : join(root, plugin, shipped.src);
      if (src === undefined || !existsSync(src)) continue;
      found.push({
        plugin,
        event: hook.event,
        matcher: hook.matcher,
        command: hook.command,
        script,
        src,
      });
    }
  }
  return found;
}

/**
 * The 8-hex content hash a managed-block marker carries: sha1 of the body with CRLF and lone CR
 * normalized to LF and trailing whitespace trimmed, as `navori_core::integrity` computes it.
 *
 * @param body The managed block's content, between its markers.
 * @returns The first 8 hex digits of the hash.
 */
export function managedHash(body: string): string {
  const normalized = body.replace(/\r\n?/g, "\n").trimEnd();
  return createHash("sha1").update(normalized).digest("hex").slice(0, 8);
}
