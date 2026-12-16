import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * The `# navori:include <name>` expander for core hook scripts, as the repo tooling needs it
 * (manifest hash check, hook-verdict corpus). The product expander is
 * `crates/navori-core/src/render/hook_includes.rs`; this is the same pure textual substitution:
 * every directive line is replaced by the body of `_partials/<name>.sh` (trailing newline
 * dropped), one level deep, a nested directive is an error.
 */
const INCLUDE_RE = /^[^\S\n]*#\s*navori:include\s+([A-Za-z0-9._-]+)[^\S\n]*$/gm;

/** Repo checkout this script lives in (`scripts/js/` is two levels below the root). */
const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

/**
 * The `_partials/` directory of the checkout's core assets.
 * @returns {string}
 */
export function hookPartialsDir() {
  return join(REPO_ROOT, "packages/core/core-assets/hooks/_partials");
}

/**
 * Replace every `# navori:include <name>` line in `content` with the body of `_partials/<name>.sh`.
 * Returns `content` untouched when it holds no directive.
 * @param {string} content
 * @returns {string}
 */
export function expandHookIncludes(content) {
  if (!content.includes("navori:include")) return content;
  return content.replace(INCLUDE_RE, (_line, name) => {
    const partialPath = join(hookPartialsDir(), `${name}.sh`);
    let partial;
    try {
      partial = readFileSync(partialPath, "utf-8");
    } catch {
      throw new Error(`hook include: partial '${name}' not found at ${partialPath}`);
    }
    if (new RegExp(INCLUDE_RE.source, "m").test(partial)) {
      throw new Error(`hook include: nested includes are not supported (partial '${name}')`);
    }
    return partial.replace(/\n$/, "");
  });
}
