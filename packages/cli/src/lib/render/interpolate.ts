import type { NavoriConfig } from "../config/config.ts";
import { DEFAULT_COMPACT_ADVICE_TOKENS } from "../config/schema.ts";
import { PROGRESS_HARD_CAP_BYTES, PROGRESS_SOFT_CAP_BYTES } from "../assets/doc-budgets.ts";
import { resolveLang } from "../i18n.ts";
import { placeholderFallback } from "./placeholders.ts";
import { shellSingleQuote } from "../primitives/shell-escape.ts";
import { gateRunnerCommand } from "../../engines/shared/permission-rules.ts";
import { NON_IMPLEMENTER_ROLES } from "../../engines/shared/roster.ts";

/**
 * The single `{{path.to.value}}` interpolator for the whole render pipeline
 * (CLAUDE.md managed blocks in `render-plan`, plus skills/agents/settings in the
 * engine adapters). It lives in `lib/` because it's engine-agnostic — Claude,
 * Codex and the prose spine all use it (C3: consolidated the former
 * `interpolateTemplate` duplicate in `render-plan` into this one).
 *
 * Interpolates against the config and an optional `extraVars` map. Two modes:
 *
 *   default:                      unresolved placeholders fall back via
 *                                 `placeholderFallback` (prose for known-optional
 *                                 paths, else `<not configured: <path>>`).
 *   omitUnresolvedKeyLines:       lines of the form `key: {{x}}` with x
 *                                 unresolved are dropped entirely. Used for
 *                                 frontmatter (so an absent `models.X`
 *                                 doesn't break YAML with a broken value).
 *
 * SHELL-QUOTE MARKER (#197): a placeholder written `{{shq:path}}` shell-quotes
 * the resolved value via `shellSingleQuote` before substituting it, so config
 * that flows into a generated `.sh` hook (`base={{shq:branchBase}}`) can't break
 * out of its string context and inject a command. The marker is explicit at the
 * template call site (greppable, auditable) and emits its own surrounding
 * quotes, so the template must NOT add quotes of its own. Plain `{{path}}` is
 * unchanged — safe for the HTML/YAML/JSON contexts that make up the rest of the
 * pipeline, where single-quote wrapping would be wrong.
 *
 * ESCAPE MARKER (#439): a placeholder written `{{raw:token}}` is NOT resolved —
 * it emits `{{token}}` verbatim. It exists for assets that must SHOW `{{...}}`
 * as text: the i18next lib-skill documents a library whose own interpolation
 * syntax is `{{count}}`, which has exactly the shape of a config path, so the
 * skill that teaches i18next rendered `<not configured: count>` and taught a
 * syntax that doesn't exist. JSX examples (`style={{...}}`, `{{ marginTop: 16 }}`)
 * need no marker — they don't start with a letter, so `PLACEHOLDER_RE` already
 * lets them through. Like `shq:`, the marker is explicit in the asset and
 * greppable; intent is DECLARED, never guessed from the token's spelling (an
 * allowlist of "known literal" tokens breaks silently on the next library whose
 * syntax collides).
 */
export interface InterpolateOptions {
  extraVars?: Record<string, string>;
  omitUnresolvedKeyLines?: boolean;
}

/**
 * Sanitize an untrusted `project.*` config value before it lands VERBATIM
 * inside a managed CLAUDE.md block, which the agents read as trusted navori
 * doctrine (#198). `navori.config.json` is checked-in and editable via PR, so a
 * hostile contributor who only edits config could otherwise (a) inject prompt
 * instructions across a line break, or (b) embed an HTML-comment marker token
 * (`<!-- navori:managed … -->`) to truncate/corrupt the managed region and
 * neutralize a security block. We defuse both:
 *   - collapse every line break to a single space — these fields are one-line
 *     rule fragments, so a newline can only be a smuggled bullet / instruction;
 *   - drop HTML-comment delimiters so no managed/user-zone marker can be forged
 *     inside the value (the bare `navori:managed` text is inert without them —
 *     marker.ts only recognizes the full HTML-comment form).
 */
export function sanitizeProjectValue(value: string): string {
  return value
    .replaceAll("<!--", "")
    .replaceAll("-->", "")
    .replace(/[\r\n\t ]+/g, " ")
    .trim();
}

/** Resolve a path and sanitize it when it is an untrusted `project.*` field. */
function resolveSanitized(
  path: string,
  config: NavoriConfig,
  extra: Record<string, string>,
): string | null {
  const value = resolvePath(path, config, extra);
  if (value === null) return null;
  // Sanitization can itself empty a value (a `project.*` field of pure
  // whitespace/newlines collapses to ""), so re-apply the blank rule after it.
  return nonBlank(path.startsWith("project.") ? sanitizeProjectValue(value) : value);
}

// Optional marker prefix: `shq:` shell-quotes the resolved value (#197), `raw:`
// suppresses resolution and emits the braces verbatim (#439). See the notes
// above. Group 1 = the marker (or undefined), group 2 = the config path.
// The path must start with a letter: `[a-zA-Z0-9_.]+` alone also matched a token
// of pure dots, so a JSX example like `style={{...}}` was consumed as a
// placeholder and corrupted to `<not configured: ...>` (#272). Every real
// config path starts with a letter, so this is a no-op for legitimate paths.
const PLACEHOLDER_RE = /\{\{\s*(?:(shq|raw):)?\s*([a-zA-Z][a-zA-Z0-9_.]*)\s*\}\}/g;
const KEY_LINE_RE = /^([a-zA-Z_][a-zA-Z0-9_]*):\s*\{\{\s*([a-zA-Z][a-zA-Z0-9_.]*)\s*\}\}\s*$/;

/**
 * The `autonomy.delivery` built-in: absent or null is `pr`; a declared string, number or boolean
 * renders as itself (so `5` is "5" and the hook asks); an object or array yields no entry and
 * takes the normal unresolved path. `autonomy` is not in the zod schema, hence the narrowing.
 */
function deliveryVar(config: NavoriConfig): Record<string, string> {
  const autonomy: unknown = (config as Record<string, unknown>).autonomy;
  const declared: unknown =
    typeof autonomy === "object" && autonomy !== null
      ? (autonomy as Record<string, unknown>).delivery
      : undefined;
  if (declared === undefined || declared === null) return { "autonomy.delivery": "pr" };
  if (typeof declared === "string" || typeof declared === "number" || typeof declared === "boolean")
    return { "autonomy.delivery": String(declared) };
  return {};
}

export function interpolate(
  content: string,
  config: NavoriConfig,
  options: InterpolateOptions = {},
): string {
  // `harness` is optional, so a numeric harness default has no config path to
  // resolve from; without this the hook renders `<not configured: …>` (R44).
  const extra = {
    "harness.compactAdviceTokens": String(
      config.harness?.compactAdviceTokens ?? DEFAULT_COMPACT_ADVICE_TOKENS,
    ),
    // Absent or null means `pr` (managed/autonomia.md); without it the hook renders
    // `<not configured: ...>` and doctor flags it as residue (#2045). Objects/arrays: no entry.
    ...deliveryVar(config),
    // Not config keys (no `navori.*` section exists, so a user can never shadow
    // them): constants of the harness, defined once in doc-budgets.ts and shared
    // by the hooks, `doctor` and the closeout doctrine (#1263).
    "navori.progressSoftCapBytes": String(PROGRESS_SOFT_CAP_BYTES),
    "navori.progressHardCapBytes": String(PROGRESS_HARD_CAP_BYTES),
    // The reviewer's bounded gate lane: `scoped` when declared, else `fast`.
    // Never blank, so no engine renders `<not configured>`.
    "navori.scopedGate":
      config.qualityGate?.scoped ?? config.qualityGate?.fast ?? "the repo's fast quality gate",
    // "1" only when `qualityGate.fast` is NOT declared (absent, blank or non-string): the commit
    // lane of `guard-destructive` then enforces the session-state ceiling that the gate hook would
    // otherwise measure (#1266). A raw, unrendered copy keeps the placeholder, which is not "1".
    "navori.progressGuardLane":
      typeof config.qualityGate?.fast === "string" && config.qualityGate.fast.trim() !== ""
        ? "0"
        : "1",
    // `harness.sessionState` (#1579). Never blank (a blank value renders as
    // "<not configured>"): on, both render the exact text the hook always had;
    // off, the file list is an empty quoted word (matches nothing) and the
    // post-compaction sentence ends without pointing at the progress file.
    "navori.progressFiles":
      config.harness?.sessionState === false
        ? '""'
        : '"progress/current.md" ".claude/progress/current.md" ".codex/progress/current.md"',
    "navori.compactSummaryTail":
      config.harness?.sessionState === false
        ? ", con las decisiones y los bugs con causa raíz de esta sesión."
        : " y/o anota en progress/current.md las decisiones y los bugs con causa raíz de esta sesión.",
    // Roles the plan gate lets through without a workplan, for the shell fast path of
    // `plan-gate.sh` (spec 0054 R24). Single source: `NON_IMPLEMENTER_ROLES`.
    "navori.nonImplementerRoles": NON_IMPLEMENTER_ROLES.join(" "),
    // "1" only when declared true; absent or false stays "0" (spec 0045 D1).
    "navori.nativeHooks": config.qualityGate?.nativeHooks === true ? "1" : "0",
    // Spec 0048 D15: the shared `deny` rules only the Pi copy of `guard-destructive.sh` embeds
    // (`extraVars` overrides this). Every other copy renders the non-blank "no rules" sentinel,
    // because a blank value would render as "<not configured: ...>".
    piPermissionRules: "-",
    // Spec 0053 R8: populated by resolved placements, never discovered by a hook.
    navoriOwnedPaths: "-",
    ...options.extraVars,
  };
  if (!options.omitUnresolvedKeyLines) {
    return interpolateRaw(content, config, extra);
  }
  return content
    .split("\n")
    .map((line) => maybeInterpolateLine(line, config, extra))
    .filter((line): line is string => line !== null)
    .join("\n");
}

function maybeInterpolateLine(
  line: string,
  config: NavoriConfig,
  extra: Record<string, string>,
): string | null {
  // Both groups are mandatory in KEY_LINE_RE, so either the line is a key line
  // and both are present, or there was no match at all.
  const [, key, path] = line.match(KEY_LINE_RE) ?? [];
  if (key !== undefined && path !== undefined) {
    const resolved = resolveSanitized(path, config, extra);
    if (resolved === null) return null;
    return `${key}: ${resolved}`;
  }
  return interpolateRaw(line, config, extra);
}

const GATE_RUN_RE = /^gateRun\.(fast|full)$/;

function interpolateRaw(
  content: string,
  config: NavoriConfig,
  extra: Record<string, string>,
): string {
  return content.replace(PLACEHOLDER_RE, (_match, marker: string | undefined, rawPath: string) => {
    let path = rawPath;
    // `{{gateRun.<kind>}}` (#1272) — the `navori gate <kind>` runner when the repo
    // gate is a safe chain; otherwise it becomes `{{qualityGate.<kind>}}` so the
    // literal gate and its repo/global/unconfigured fallbacks apply unchanged.
    const kind = marker === "raw" ? undefined : GATE_RUN_RE.exec(rawPath)?.[1];
    if (kind === "fast" || kind === "full") {
      const runner = gateRunnerCommand(config, kind);
      if (runner !== null) return marker === "shq" ? shellSingleQuote(runner) : runner;
      path = `qualityGate.${kind}`;
    }
    // `{{raw:token}}` — the asset wants the braces as TEXT (#439). Emit them and
    // resolve nothing; this is the one marker that never touches the config.
    if (marker === "raw") return `{{${rawPath}}}`;
    const value = resolveSanitized(path, config, extra);
    // The fallback is prose the reader of the rendered file sees, so it follows
    // the repo's language like the rest of the published copy (#445).
    const resolved =
      value !== null ? value : placeholderFallback(path, resolveLang(config.language));
    // `{{shq:path}}` — shell-quote so untrusted config can't escape its string
    // context in a generated `.sh` file (#197). Quote the fallback too, so an
    // unresolved `shq` placeholder still lands as an inert literal.
    return marker === "shq" ? shellSingleQuote(resolved) : resolved;
  });
}

function resolvePath(
  path: string,
  config: NavoriConfig,
  extra: Record<string, string>,
): string | null {
  if (Object.prototype.hasOwnProperty.call(extra, path)) {
    const value = extra[path];
    // An own key holding `undefined` (only reachable from an untyped caller)
    // serializes to nothing, so it counts as UNRESOLVED like a blank one.
    return value === undefined ? null : nonBlank(value);
  }
  const segments = path.split(".");
  let cursor: unknown = config;
  for (const seg of segments) {
    if (cursor === null || cursor === undefined || typeof cursor !== "object") return null;
    // Own properties only. The segment comes from an asset, so an inherited
    // member must not resolve: `{{constructor}}` would otherwise walk into
    // `Object.prototype`. Nothing leaks today — every reachable member is a
    // function, and the type gate below drops those — but that makes the
    // guarantee incidental, resting on a rule stated far from here (and on
    // `PLACEHOLDER_RE` requiring a leading letter, which is what keeps
    // `__proto__` out). Widening either would quietly reopen the walk, so the
    // rule is stated where it applies (#447).
    if (!Object.hasOwn(cursor, seg)) return null;
    cursor = (cursor as Record<string, unknown>)[seg];
  }
  if (cursor === undefined || cursor === null) return null;
  if (typeof cursor === "string" || typeof cursor === "number" || typeof cursor === "boolean") {
    return nonBlank(String(cursor));
  }
  // Arrays of primitives (legacyPaths, criticalAreas, libraries) serialize to a
  // comma-joined list so template placeholders like `{{project.legacyPaths}}`
  // render the values instead of falling back to empty/`<not configured>`.
  // Arrays holding objects (e.g. libraryMigrations) have no meaningful inline
  // form — return null so the placeholder fallback fires rather than emitting
  // "[object Object]".
  if (Array.isArray(cursor)) {
    if (!cursor.every(isPrimitive)) return null;
    // Blank entries carry no content but do carry a separator: `["", "auth"]`
    // would render ", auth" and `[""]` a lone comma. Drop them first, so the
    // blank rule below sees an all-blank array as the empty value it is.
    const items = cursor.map(String).filter((item) => item.trim() !== "");
    return nonBlank(items.join(", "));
  }
  return null;
}

/**
 * A value that serializes to nothing counts as UNRESOLVED (#375). Emitting ""
 * does not leave a neutral gap: it silently deletes the value from the prose
 * wrapped around it, and the surrounding words keep asserting a value is there.
 * `project.criticalAreas` defaults to `[]`, so every repo that declares no
 * critical areas rendered "· a `` area ·" in the R2-architectural signal list.
 * Returning `null` hands the placeholder to `placeholderFallback`, which has a
 * readable default for the known-optional paths.
 *
 * Covers the empty array, an array whose join is blank (`[""]`) and a
 * blank/whitespace-only string — all indistinguishable in the rendered output.
 */
function nonBlank(value: string): string | null {
  return value.trim() === "" ? null : value;
}

/** True for values that serialize cleanly inline (string/number/boolean). */
function isPrimitive(value: unknown): boolean {
  const t = typeof value;
  return t === "string" || t === "number" || t === "boolean";
}
