import { existsSync, readdirSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Where the asset suites read the shipped content from: the checkout's `packages/core` and
 * `packages/plugins` trees, the same roots `crates/navori-core/build.rs` embeds into the binary.
 * Test tooling only; the product reads its assets from the Rust binary.
 */
const PACKAGES = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..");

/** Absolute path of the `@navori/core` package root. */
export function getCoreRoot(): string {
  return join(PACKAGES, "core");
}

/** Absolute path of the directory holding every plugin package. */
export function getPluginAssetsRoot(): string {
  return join(PACKAGES, "plugins");
}

/** Absolute path of the plugin package `pluginId`. */
export function getPluginPath(pluginId: string): string {
  return join(getPluginAssetsRoot(), pluginId);
}

/** Absolute path of `relPath` under the core package root. */
export function resolveBundledCoreAssetPath(relPath: string): string {
  return resolve(getCoreRoot(), relPath);
}

/** Ids of the plugin packages in the checkout, one per directory. */
export function listBundledPluginIds(): string[] {
  const root = getPluginAssetsRoot();
  if (!existsSync(root)) return [];
  return readdirSync(root).filter((entry: string): boolean =>
    statSync(join(root, entry)).isDirectory(),
  );
}
