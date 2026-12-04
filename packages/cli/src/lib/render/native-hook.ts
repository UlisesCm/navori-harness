import { createHash } from "node:crypto";
import { existsSync, lstatSync, readFileSync } from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { z } from "zod";

export type NativeEngine = "claude" | "codex" | "pi";
const hash = z.string().regex(/^sha256:[a-f0-9]{64}$/);
const hookSchema = z
  .object({
    mode: z.enum(["shadow", "active"]),
    gating: z.boolean(),
    blocks: z.record(z.string(), hash),
    deps: z.record(z.string(), hash).default({}),
    /** Blocks that may be absent from the script, with the deps that apply only when present. */
    optionalBlocks: z.record(z.string(), z.array(z.string())).default({}),
    impl: hash,
  })
  .superRefine((hook, ctx): void => {
    const optional = Object.entries(hook.optionalBlocks);
    const bound = new Set<string>();
    const fail = (message: string): void => {
      ctx.addIssue({ code: "custom", message, path: ["optionalBlocks"] });
    };
    for (const [block, deps] of optional) {
      if (!Object.hasOwn(hook.blocks, block)) fail(`${block}: not one of the hook's blocks`);
      for (const dep of deps) {
        if (!Object.hasOwn(hook.deps, dep)) fail(`${block}: ${dep} is not one of the hook's deps`);
        if (bound.has(dep)) fail(`${block}: ${dep} is bound to more than one block`);
        bound.add(dep);
      }
    }
    if (optional.length > 0 && optional.length >= Object.keys(hook.blocks).length)
      fail("at least one block must stay required");
  });
const manifestSchema = z.object({
  schema: z.literal(2),
  hooks: z.record(z.string().regex(/^[a-z0-9_-]+$/), hookSchema),
});
export type NativeHook = z.infer<typeof hookSchema>;
export type NativeHooks = Readonly<Record<string, NativeHook>>;
export const NATIVE_HOOK_BIN = "navori-rust";
export const INTEGRITY_PREFIX = "# navori:native-hook v=1 file=sha256:";

/**
 * Drop the leading native signature. It is a standalone comment navori owns, outside every
 * managed block and never part of a marker's hash; any other first line is left as is.
 */
export function stripNativeSignature(content: string): string {
  return content.replace(
    /^# navori:native-hook v=1 file=sha256:[a-f0-9]{64} impl=sha256:[a-f0-9]{64}\n/,
    "",
  );
}

/**
 * True when some `\n`-separated line of `script` starts with the start marker of `block`.
 * Byte-level and split on `\n` only, exactly like `Hook::active_deps` and `Rendered::from_script`
 * in Rust: never a `/^/m` regex (JS also breaks lines on `\r`, U+2028 and U+2029).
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
 * to an optional block applies only when the script carries that block's start marker. Derive it
 * from the exact bytes being signed, never from config: the digest has no length framing.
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

const ZERO = "0".repeat(64);
const quote = (value: string): string => `'${value.replaceAll("'", "'\\''")}'`;

/** Only the migration checkout may opt in; an npm installation never searches consumer config. */
export function loadNativeHooks(manifestPath?: string): NativeHooks {
  if (manifestPath === undefined) {
    const here = dirname(fileURLToPath(import.meta.url));
    let dir = here;
    for (let depth = 0; depth < 8; depth += 1) {
      if (
        ["packages/cli/src/lib/render", "packages/cli/dist"].includes(
          relative(dir, here).split(sep).join("/"),
        ) &&
        existsSync(resolve(dir, "crates/ported.json"))
      ) {
        manifestPath = resolve(dir, "crates/ported.json");
        break;
      }
      const parent = dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
  }
  if (manifestPath === undefined) return {};
  try {
    return manifestSchema.parse(JSON.parse(readFileSync(manifestPath, "utf8")) as unknown).hooks;
  } catch {
    if (process.env.NAVORI_RUST_TRACE === "1")
      process.stderr.write("navori: native hook manifest unavailable or invalid; using shell\n");
    return {};
  }
}

export function sha256(bytes: string | Buffer): string {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

/** The same fixed failure verdict is emitted by the wrapper when the binary cannot answer. */
export function nativeSafeFailure(engine: NativeEngine, hook: string, gating: boolean): string {
  const reason = `navori: ${hook} could not evaluate this call (native runtime failed); confirm it manually`;
  if (gating && engine === "claude") {
    const verdict = JSON.stringify({
      hookSpecificOutput: {
        hookEventName: "PreToolUse",
        permissionDecision: "ask",
        permissionDecisionReason: reason,
      },
    });
    return `printf '%s\\n' ${quote(verdict)} >&1 || exit 2; exit 0`;
  }
  return `printf '%s\\n' ${quote(reason)} >&2 || :; exit ${gating ? 2 : 1}`;
}

export interface NativeShellOptions {
  engine: NativeEngine;
  hook: string;
  descriptor: NativeHook;
  /** Shell words produced by the renderer, never raw config or user text. */
  invocation: string;
  args?: string;
}

/** Preserve trailing newlines and exit status without exec or exposing partial native stdout. */
export function nativeRunnerShell(options: NativeShellOptions): string {
  const { engine, hook, descriptor, invocation, args } = options;
  const forced = `printf '%s\\n' ${quote(`navori: ${hook} native runtime unavailable or deferred`)} >&2; exit 1`;
  const failed = nativeSafeFailure(engine, hook, descriptor.gating);
  return [
    "# navori:native-runtime start",
    'if [ "${NAVORI_HOOK_IMPL:-}" != shell ]; then',
    `  if nv_native=$(command -v ${NATIVE_HOOK_BIN} 2>/dev/null); then`,
    // Explicit if avoids errexit in hooks whose managed body enables set -e.
    `    nv_out=$(if "$nv_native" hook ${invocation}${descriptor.mode === "shadow" ? " --shadow" : ""}${args ? ` ${args}` : ""}; then nv_status=0; else nv_status=$?; fi; printf '.%s' "$nv_status")`,
    "    nv_rc=${nv_out##*.}; nv_out=${nv_out%.*}",
    '    case "$nv_rc" in',
    `      0|1|2) printf '%s' "$nv_out" >&1 || exit ${descriptor.gating ? 2 : 1}; exit "$nv_rc" ;;`,
    `      3|126|127) if [ "\${NAVORI_HOOK_IMPL:-}" = rust ]; then ${forced}; fi ;;`,
    `      *) ${failed} ;;`,
    "    esac",
    `  elif [ "\${NAVORI_HOOK_IMPL:-}" = rust ]; then ${forced}; fi`,
    "fi",
    "# navori:native-runtime end",
  ].join("\n");
}

/** Signature is outside the managed block: including file= in its SHA-1 would create a cycle. */
export function signNativeScript(
  script: string,
  implementation: string,
  deps: readonly Buffer[],
): string {
  const header = `${INTEGRITY_PREFIX}${ZERO} impl=${implementation}\n`;
  const unsigned = header + script;
  const digest = createHash("sha256").update(unsigned);
  for (const dep of deps) digest.update(dep);
  return unsigned.replace(
    `${INTEGRITY_PREFIX}${ZERO}`,
    `${INTEGRITY_PREFIX}${digest.digest("hex")}`,
  );
}

/** Enforce checkout-contained dependencies; path strings never become shell commands. */
export function nativeDependencyPath(
  cwd: string,
  engine: NativeEngine,
  path: string,
): string | null {
  if (
    !/^scripts\/[A-Za-z0-9._/-]+$/.test(path) ||
    path.split("/").some((part: string): boolean => part === ".." || part === "." || part === "")
  )
    return null;
  const root = resolve(cwd, engine === "pi" ? ".pi/navori" : `.${engine}`);
  const result = resolve(root, path);
  return result.startsWith(root + sep) ? result : null;
}

/** Native planning never expands ownership through a symlink, even within the same engine. */
export function nativePathContained(cwd: string, path: string): boolean {
  const parts = relative(resolve(cwd), resolve(path)).split(sep);
  if (parts.some((part: string): boolean => part === "..")) return false;
  let current = resolve(cwd);
  for (const part of parts) {
    current = resolve(current, part);
    try {
      if (lstatSync(current).isSymbolicLink()) return false;
    } catch (error: unknown) {
      if (error !== null && typeof error === "object" && "code" in error && error.code === "ENOENT")
        continue;
      return false;
    }
  }
  return true;
}
