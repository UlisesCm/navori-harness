import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Reads `crates/ported.json`, the native hook manifest the Rust binary embeds, for the suites that
 * check what a render signs and wraps. Test tooling only: the product reader is
 * `crates/navori-core/src/render/native_hook.rs`.
 */

export type NativeEngine = "claude" | "codex" | "pi";

/** One hook of the manifest. */
export interface NativeHook {
  mode: "shadow" | "active";
  gating: boolean;
  blocks: Record<string, string>;
  deps: Record<string, string>;
  /** Blocks that may be absent from the script, with the deps that apply only when present. */
  optionalBlocks: Record<string, string[]>;
  impl: string;
}

const MANIFEST = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "..",
  "..",
  "..",
  "..",
  "..",
  "crates",
  "ported.json",
);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * The manifest's hooks by name, with `deps` and `optionalBlocks` defaulted to empty.
 *
 * @throws Error when the manifest is not a schema-2 object with a `hooks` table.
 */
export function loadNativeHooks(
  manifestPath: string = MANIFEST,
): Readonly<Record<string, NativeHook>> {
  const raw: unknown = JSON.parse(readFileSync(manifestPath, "utf8"));
  if (!isRecord(raw) || raw.schema !== 2 || !isRecord(raw.hooks))
    throw new Error(`${manifestPath}: not a schema-2 native hook manifest`);
  const out: Record<string, NativeHook> = {};
  for (const [name, value] of Object.entries(raw.hooks)) {
    if (!isRecord(value)) throw new Error(`${manifestPath}: hook ${name} is not an object`);
    const hook = value as Partial<NativeHook>;
    out[name] = {
      mode: hook.mode === "active" ? "active" : "shadow",
      gating: hook.gating === true,
      blocks: hook.blocks ?? {},
      deps: hook.deps ?? {},
      optionalBlocks: hook.optionalBlocks ?? {},
      impl: hook.impl ?? "",
    };
  }
  return out;
}

/**
 * True when some `\n`-separated line of `script` starts with the start marker of `block`.
 * Byte-level and split on `\n` only, like `Hook::active_deps` in Rust.
 */
export function scriptHasBlock(script: string | Uint8Array, block: string): boolean {
  const bytes = typeof script === "string" ? Buffer.from(script, "utf8") : Buffer.from(script);
  const marker = Buffer.from(`# navori:managed start id="${block}" `);
  let start = 0;
  while (start <= bytes.length) {
    const found = bytes.indexOf(0x0a, start);
    const end = found < 0 ? bytes.length : found;
    if (bytes.subarray(start, start + marker.length).equals(marker)) return true;
    if (found < 0) return false;
    start = end + 1;
  }
  return false;
}

/**
 * The manifest `deps` that apply to `script`, in sorted key order (the digest order). A dep bound
 * to an optional block applies only when the script carries that block's start marker.
 */
export function activeDeps(
  descriptor: Pick<NativeHook, "deps" | "optionalBlocks">,
  script: string | Uint8Array,
): string[] {
  const blockOf = new Map<string, string>();
  for (const [block, deps] of Object.entries(descriptor.optionalBlocks))
    for (const dep of deps) blockOf.set(dep, block);
  return Object.keys(descriptor.deps)
    .sort()
    .filter((dep: string): boolean => {
      const block = blockOf.get(dep);
      return block === undefined || scriptHasBlock(script, block);
    });
}
