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
import { basename, dirname, join } from "node:path";
import { getPluginAssetsRoot } from "../../lib/render/bundled-assets.ts";
import { renderWithRust, type RenderRun } from "./frozen-cli.ts";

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
  /** The render run that produced the tree: exit status, raw output and the parsed `--json`. */
  run: RenderRun;
  /** Every warning the run reported, across the root, the engines and the workspaces. */
  warnings: string[];
  /** Backup directories the run reported (an engine pass that replaced or removed a file). */
  backupPaths: string[];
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
  const harness = renderFresh(config, files);
  cache.set(key, harness);
  return harness;
}

/**
 * Like {@link renderHarness}, but always into a new repo and never cached: for suites whose
 * hooks write state into the repo, so each case starts from a clean render.
 *
 * @param config The `navori.config.json` to render.
 * @param files Seed files written before the render, by path relative to the repo root.
 * @returns The rendered harness.
 * @throws Error when the render exits non-zero, carrying its stderr.
 */
export function renderFresh(
  config: Record<string, unknown>,
  files: Record<string, string> = {},
): RenderedHarness {
  return renderInto(
    realpathSync(mkdtempSync(join(tmpdir(), "navori-rust-render-"))),
    config,
    files,
  );
}

/**
 * Writes `config` (and seed files) into an existing directory and renders it there with
 * `navori-rust render --apply`.
 *
 * @param cwd The repo root to render into.
 * @param config The `navori.config.json` to write.
 * @param files Seed files written before the render, by path relative to `cwd`.
 * @returns The rendered harness.
 * @throws Error when the render exits non-zero, carrying its stderr.
 */
export function renderInto(
  cwd: string,
  config: Record<string, unknown>,
  files: Record<string, string> = {},
): RenderedHarness {
  writeFileSync(join(cwd, "navori.config.json"), JSON.stringify(config, null, 2));
  for (const [rel, text] of Object.entries(files)) {
    mkdirSync(dirname(join(cwd, rel)), { recursive: true });
    writeFileSync(join(cwd, rel), text);
  }
  const run = renderWithRust(cwd, ["--apply"]);
  if (run.status !== 0) {
    throw new Error(`navori-rust render failed (exit ${run.status}): ${run.stderr || run.stdout}`);
  }
  return {
    cwd,
    run,
    warnings: renderWarnings(run),
    backupPaths: renderBackupPaths(run),
    path: (rel) => join(cwd, rel),
    read: (rel) => readFileSync(join(cwd, rel), "utf-8"),
    json: <T>(rel: string): T => JSON.parse(readFileSync(join(cwd, rel), "utf-8")) as T,
  };
}

/** Every `warnings[]` the `--json` of a render carries, in report order. */
function renderWarnings(run: RenderRun): string[] {
  const engines = [
    ...(run.json.extraEngines ?? []),
    ...(run.json.workspaces ?? []).flatMap((w) => w.extraEngines ?? []),
  ];
  return engines.flatMap((e) => e.warnings ?? []);
}

/** The `backupPath` of every engine pass that reported one. */
function renderBackupPaths(run: RenderRun): string[] {
  const engines = [
    ...(run.json.extraEngines ?? []),
    ...(run.json.workspaces ?? []).flatMap((w) => w.extraEngines ?? []),
  ] as Array<{ backupPath?: string | null }>;
  return engines.flatMap((e) => (typeof e.backupPath === "string" ? [e.backupPath] : []));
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

/** Where a script is registered in the rendered Claude settings, and whether it is installed. */
export interface HookRegistration {
  /** The matcher of the bucket that runs it (`undefined` for an event without matchers). */
  matcher?: string;
  entry: ClaudeHookEntry;
  /** Whether `.claude/hooks/<script>` exists in the rendered tree. */
  installed: boolean;
}

/**
 * The first registration of `script` under `event` in the settings `navori-rust render` writes
 * for `config`.
 *
 * @param config The `navori.config.json` to render.
 * @param event The hook event, e.g. `PreToolUse`.
 * @param script The hook file name, e.g. `comment-draft-confirm.sh`.
 * @returns The registration, or `undefined` when `event` does not run `script`.
 */
export function hookRegistration(
  config: Record<string, unknown>,
  event: string,
  script: string,
): HookRegistration | undefined {
  for (const bucket of renderedClaudeHooks(config)[event] ?? []) {
    const entry = bucket.hooks.find((h) => h.command?.includes(script));
    if (entry !== undefined) {
      const installed = existsSync(renderHarness(config).path(`.claude/hooks/${script}`));
      return { matcher: bucket.matcher, entry, installed };
    }
  }
  return undefined;
}

/**
 * The body of a core hook as the Rust render installs it for `config`: includes expanded and
 * every `{{...}}` placeholder resolved, the text a session actually runs.
 *
 * @param config The `navori.config.json` to render; `engines` must include `engine`.
 * @param name The hook file name, e.g. `quality-gate-pre-commit.sh`.
 * @param engine The engine whose hooks directory to read (`.claude/hooks` or `.codex/hooks`).
 * @returns The rendered script text.
 */
export function renderedHook(
  config: Record<string, unknown>,
  name: string,
  engine: "claude" | "codex" = "claude",
): string {
  return renderHarness(config).read(`.${engine}/hooks/${name}`);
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

/** The fields of a plugin's `plugin.json` the asset suites read. Asset paths are plugin-relative. */
export interface PluginManifest {
  managed?: Array<{ id: string; file: string }> | null;
  skills?: Array<{ id: string; file: string; injectInto?: string }> | null;
  invariants?: string[] | null;
  hooks?: Array<{ event: string; matcher?: string; command: string }> | null;
  scripts?: Array<{ src: string; dest: string }> | null;
}

/** A bundled plugin: its id, its directory and its parsed manifest. */
export interface BundledPlugin {
  plugin: string;
  /** Absolute plugin directory; manifest paths resolve against it. */
  dir: string;
  manifest: PluginManifest;
}

/**
 * Every bundled plugin's parsed `plugin.json`, read directly (no TS plugin loader).
 *
 * @returns The plugins, sorted by id.
 */
export function pluginManifests(): BundledPlugin[] {
  const root = getPluginAssetsRoot();
  return readdirSync(root)
    .sort()
    .filter((plugin) => existsSync(join(root, plugin, "plugin.json")))
    .map((plugin) => ({
      plugin,
      dir: join(root, plugin),
      manifest: JSON.parse(
        readFileSync(join(root, plugin, "plugin.json"), "utf-8"),
      ) as PluginManifest,
    }));
}

/**
 * The manifest of one bundled plugin.
 *
 * @param id The plugin id.
 * @returns The plugin.
 * @throws Error when no bundled plugin has that id.
 */
export function pluginManifest(id: string): BundledPlugin {
  const found = pluginManifests().find((p) => p.plugin === id);
  if (found === undefined) throw new Error(`no bundled plugin "${id}"`);
  return found;
}

/** Absolute source of the script `dest` that `manifest` ships, when it exists on disk. */
function shippedScript(plugin: string, manifest: PluginManifest, dest: string): string | undefined {
  const shipped = (manifest.scripts ?? []).find((s) => basename(s.dest) === dest);
  const src = shipped === undefined ? undefined : join(getPluginAssetsRoot(), plugin, shipped.src);
  return src !== undefined && existsSync(src) ? src : undefined;
}

/**
 * Where a bundled plugin ships the script installed as `dest`.
 *
 * @param dest The installed script's file name, e.g. `guard-search-routing.sh`.
 * @returns Absolute path of its source, or `undefined` when no plugin ships it.
 */
export function pluginScriptSource(dest: string): string | undefined {
  for (const { plugin, manifest } of pluginManifests()) {
    const src = shippedScript(plugin, manifest, dest);
    if (src !== undefined) return src;
  }
  return undefined;
}

/**
 * Every hook a bundled plugin's `plugin.json` registers whose script the plugin ships, read from
 * the manifests directly. A hook whose command names no `.sh`, or a script the manifest does not
 * ship, is left out: the lints that use this own those cases.
 *
 * @returns The plugin hooks, sorted by plugin id.
 */
export function pluginHookScripts(): PluginHookScript[] {
  const found: PluginHookScript[] = [];
  for (const { plugin, manifest } of pluginManifests()) {
    for (const hook of manifest.hooks ?? []) {
      const script = /([\w-]+\.sh)/.exec(hook.command)?.[1];
      if (script === undefined) continue;
      const src = shippedScript(plugin, manifest, script);
      if (src === undefined) continue;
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

/**
 * A managed block in the exact bytes the render writes it: start marker with the body hash,
 * the body with trailing whitespace trimmed, end marker.
 *
 * @param id The block id.
 * @param body The managed body.
 * @param version The navori version the marker records.
 * @param style `html` for Markdown, `shell` for `.sh`, `.toml` and `.gitignore`.
 * @returns The block, newline-terminated.
 */
export function managedSection(
  id: string,
  body: string,
  version: string,
  style: "html" | "shell" = "html",
): string {
  const attrs = `id="${id}" hash="${managedHash(body)}" version="${version}" source="@navori/core"`;
  const text = `${body.replace(/\r\n?/g, "\n").trimEnd()}\n`;
  return style === "html"
    ? `<!-- navori:managed ${attrs} -->\n${text}<!-- /navori:managed id="${id}" -->\n`
    : `# navori:managed start ${attrs}\n${text}# navori:managed end id="${id}"\n`;
}

/** The version of this checkout's CLI package, the one its managed markers record. */
export function cliVersion(): string {
  const manifest = JSON.parse(
    readFileSync(join(import.meta.dirname, "../../../package.json"), "utf-8"),
  ) as { version: string };
  return manifest.version;
}
