/**
 * Word ceilings for the always-on prose navori ships (#815, #908, #917).
 *
 * Every file listed here renders into a session's resident context, so an
 * unbounded one grows by accretion: a session that learns something appends,
 * and none of them prune. `packages/cli/scripts/check-doc-budgets.mjs` fails
 * the gate when one exceeds its ceiling, when a budgeted file disappears, or
 * when a managed asset ships with no ceiling at all.
 *
 * WHY THIS LIVES IN `src/lib/` AND NOT IN A JSON UNDER `scripts/` (#917):
 * `packages/cli/package.json` publishes `["dist", "README.md"]`, so anything
 * under `scripts/` is invisible to an installed navori. `doctor` (phase 2 of
 * #917) has to compare a CONSUMER's rendered `CLAUDE.md` against these same
 * ceilings at runtime, which it can only do if they are bundled. One source of
 * truth, two readers: the repo gate (plain Node, type-stripped import — same
 * pattern as `scripts/gen-schemas.mjs`) and the shipped CLI.
 *
 * Being under `src/lib/` is what MAKES that possible, not what achieves it:
 * tsdown bundles from `src/index.ts` and tree-shakes, so these ceilings land
 * in `dist/index.js` the moment phase 2's `doctor` imports them — which it
 * now does (`commands/doctor.ts`, `scanDocBudget`).
 */

export { countWords } from "./skill-meta.ts";

/**
 * Ceiling per repo-relative path, in words (`countWords` semantics: whitespace
 * separated, whole file including its marker lines).
 *
 * Policy (#815, enforced as a warning since #908): a ceiling carries **≥5%
 * headroom** over the file's real word count, and the raise is justified in
 * the change that makes it. Setting the exact number that passes is what let
 * `CLAUDE.md` erode to 2548/2550. The 18 static assets added in #917 were
 * measured, not estimated, and sit at ~10-14% headroom.
 *
 * WHAT THE ≥5% FLOOR ACTUALLY MEASURES (#955): it is a DRIFT DETECTOR, not a
 * budget. Since a ceiling is set as `words × 1.05`, "headroom < 5%" is
 * arithmetically the same statement as "this file grew since its last
 * recalibration" — it does not measure distance to any external limit,
 * because for `CLAUDE.md` there is none to measure against. The only
 * externally anchored cap in this module is `CODEX_PROJECT_DOC_MAX_BYTES`
 * (below), which is Codex's published `project_doc_max_bytes`, applies to
 * `AGENTS.md`, and is in BYTES. Claude Code publishes no equivalent, so a
 * raise here spends no real budget — which is exactly why raising cannot be
 * the standing answer: the hard ceiling is the only brake on accretion this
 * module has, and a ceiling that always yields stops braking.
 *
 * THEREFORE, THE RECALIBRATION RULE (#955): every recalibration leaves **≥10%**
 * headroom (`ceiling = ceil(words × 1.10)`), and it is paid for by trimming
 * prose in the same change, not by the raise alone. Recalibrating to exactly
 * +5% is what put seven files one single word away from a red gate between
 * #908 and #955; +10% is the margin that makes an ordinary prose PR survive
 * without a budget PR behind it.
 *
 * #1520 cut, downward only: once the markers stopped counting, every ceiling
 * with slack became `ceil(measured × 1.05)`. A later raise follows the ×1.10 rule.
 */
export const DOC_BUDGETS: Readonly<Record<string, number>> = {
  // #955 — recalibrated at ×1.10 (2200 → 10.0%). Lower than the previous
  // 2423 because the raise was paid for by trimming this repo's own prose
  // (536 → 427 words); the 12 managed blocks inside it are not editable here.
  // #1273 — the always-on file dropped the skills index, the gh cheat-sheet and
  // the intake / SDD-Structure prose for Claude: 2198 → 1618 words measured
  // (11,963 B, under the 12,000 B target); ceil(1618 × 1.10) = 1780.
  // Spec 0064 PR 4a: the `claude-apendice` block lands here (+108 words net: 1585 → 1693). Per the
  // #955 rule it is paid for by trimming this repo's own prose back to 1585 words, then
  // ceil(1585 × 1.10) = 1744. Recompute it if the trimmed file measures differently.
  "CLAUDE.md": 1744,
  // #930 — the prose surface self-hosted at this repo's root. Like `CLAUDE.md`
  // above, it is a RENDERED file, not a source asset, so it matches no
  // `MANAGED_ASSET_PATHSPECS` glob and is listed here explicitly. It
  // used to share its value with `PROSE_WRAPPER_CEILINGS["navori-agents"]` (this file, below),
  // which measures the `navori-agents` BLOCK alone for `doctor`'s per-repo report; this one
  // measures the WHOLE file for navori's own hard gate. Since spec 0064 they differ (see the
  // Spec 0064 line just above the entry).
  // spec 0032 (#1011), lote 4/T12: turning this repo's own `harness.planTiers`
  // on (R31) renders the `planificacion` block and the always-on architect
  // paragraph into `AGENTS.md` for the first time here, landing at 4471 words
  // (`wc -w AGENTS.md`). Recalibrated per the #955 rule (≥10% headroom,
  // `ceiling = ceil(words × 1.10)`), not the old ×1.05/#908 floor this line
  // used before: ceil(4471 × 1.10) = 4919.
  // #1273: Codex dropped `gh-protocol` (3805 → 3698 words measured); the old
  // ceiling had also drifted slack. ceil(3698 × 1.10) = 4068.
  // #1331: Codex dispatch sessionId + residuals (3877 measured → ceil(3877 × 1.05) = 4071).
  // Spec 0064 PR 2 + 4a: Pi hands the orchestrator layer to `.pi/navori/orchestrator.md`, so this
  // repo's AGENTS.md shrank to the shared layer (1445 measured → ceil(1445 × 1.10) = 1590).
  "AGENTS.md": 1590,
  // Spec 0064 PR 2: the orchestrator layer Pi injects into the parent only (1251 measured → ×1.10).
  // spec 0081: engram write line, 1406 measured → ceil(1406 × 1.10).
  // #2128: the repo declares `autonomy`, so render adds the autonomy section, 1682 measured → ceil(1682 × 1.05).
  ".pi/navori/orchestrator.md": 1767,

  // Core managed blocks — auto-discovered from `core-assets/managed/`.
  // Entries recalibrated in #955 carry `// <measured> → <headroom>` at ×1.10.
  // Rendered only by the native CLI (spec 0073 E4); same ceiling as `render/doc_budget.rs`.
  "packages/core/core-assets/managed/autonomia.md": 310, // 234 at introduction; 294 measured → ×1.05 (#2132 batch bullet)
  "packages/core/core-assets/managed/arranque-sesion.md": 200, // 190 → ×1.05 (#1520: markers no longer counted)
  // Spec 0064 PR 4a: what only Claude Code can act on, moved out of the shared blocks (139 measured → ×1.10).
  "packages/core/core-assets/managed/claude-apendice.md": 153,
  "packages/core/core-assets/managed/code-discovery-routing.md": 159, // 151 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/managed/codex-cross-review.md": 146, // 139 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/managed/formato-respuesta.md": 172, // 156 → ×1.10 (fixed Verificado / Supuesto fields)
  "packages/core/core-assets/managed/idioma-rol.md": 134, // 127 → ×1.05 (#1520: markers no longer counted)
  // #1273: the source carries both forms (Claude pointer + full text for the
  // prose engines), so it measures more than any single render (268 measured).
  "packages/core/core-assets/managed/intake-tickets.md": 272, // 259 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/managed/operaciones-seguras.md": 304, // 289 → ×1.05 (#1520: markers no longer counted)
  // 1058 words → 5.1% headroom. The extra prose is Codex-only (`navori:if onCodex`
  // alternatives); Claude's startup context is unchanged. Spec 0044 T10: the
  // per-milestone cycle bullet; same floor recovered (1102 measured → 1161).
  // Spec 0052 E1 M15 (R41): Codex note names the denying gate and one-at-a-time dispatch
  // (1124 measured → ceil(1124 × 1.05) = 1181).
  // #1331: Codex dispatch sessionId + residuals (1169 measured → ceil(1169 × 1.05) = 1228).
  "packages/core/core-assets/managed/orquestacion.md": 885, // 804 x1.10 (0076: body-file en PR, nivel de ruta directa)
  "packages/core/core-assets/managed/plan-maestro.md": 87, // 82 → ×1.05 (#1520: markers no longer counted)
  // Spec 0032 (#1011): own small ceiling (design.md "Components" targets
  // ~250 words) — the level table and the gate rule only, condition
  // `harness.planTiers`. Calibrated like every other entry here (measured ×
  // 1.10, not a bare 250): a brand-new budget follows this file's own
  // recalibration rule from day one instead of starting one policy violation
  // away from red.
  // Spec 0044 T10: one line for the per-delivery workplan (269 measured → 284).
  // Spec 0052 E1 M15 (R6, R38, R40, R41): plan precondition, no-inline-route rule, `spec:`
  // opening, level-0 grammar with feature, the single two-rejections rule and the Codex
  // gate text (371 measured → ceil(371 × 1.05) = 390).
  // #1331: Codex dispatch sessionId + residuals (383 measured → ceil(383 × 1.05) = 403).
  "packages/core/core-assets/managed/planificacion.md": 472, // 429 x1.10 (0076: nivel de ruta directa)

  // Spec 0041 T14: the source carries both engine branches (`if-not onCodex` /
  // `if onCodex`), so it measures more than any single render; the text
  // rendered for Claude did not change. Raised just enough to recover the 5%
  // headroom floor (208 measured → 219). Spec 0044 T10: the E/M/T delivery
  // grammar replaces "batches of 1-3"; same floor recovered (219 measured → 231).
  // #1273: Structure/Tracking sit in an `if-not onClaude` span and Claude gets
  // its own one-line tracking rule, so the source grows (243 measured → 268).
  "packages/core/core-assets/managed/sdd.md": 208, // 198 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/managed/tipado-fuerte.md": 42, // 40 → ×1.05 (#1520: markers no longer counted)

  // Plugin managed blocks (#917). Measured / ceiling → headroom.
  "packages/plugins/acli/managed/acli-protocol.md": 74, // 70 → ×1.05 (#1520: markers no longer counted)
  "packages/plugins/codegraph/managed/codegraph-search-v2.md": 89, // 84 → ×1.05 (#1520: markers no longer counted)
  "packages/plugins/tgrep/managed/tgrep-search-v2.md": 110, // 104 → ×1.05 (#1520: markers no longer counted)

  // Preset `stack.md` blocks (#917). One renders per consumer, picked by preset.
  "packages/core/core-assets/presets/astro/managed/stack.md": 56, // 53 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/background-worker/managed/stack.md": 270, // 257 → ×1.05 (spec 0075: names the `publish` skill)
  "packages/core/core-assets/presets/bun-keystone/managed/stack.md": 241, // 229 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/express/managed/stack.md": 153, // 145 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/express-mongoose/managed/stack.md": 163, // 155 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/fastapi-python/managed/stack.md": 155, // 147 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/medusa/managed/stack.md": 67, // 63 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/monorepo-turbopnpm/managed/stack.md": 210, // 200 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/nestjs/managed/stack.md": 68, // 64 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/nextjs/managed/stack.md": 73, // 69 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/react-native-expo/managed/stack.md": 82, // 78 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/vite-react-ts/managed/stack.md": 221, // 210 → ×1.05 (#1520: markers no longer counted)
  "packages/core/core-assets/presets/vite-react-ts-mantine/managed/stack.md": 120, // 114 → ×1.05 (#1520: markers no longer counted)
};

/**
 * Managed blocks navori COMPUTES at render time — they have no source `.md` to
 * budget, so they are absent from `DOC_BUDGETS` on purpose, not by oversight.
 *
 * Their size is `base + k · rows`, and the rows come from the consumer's own
 * config: `contexto-proyecto` measured 54 words in this repo and 335 in
 * `bonum-dashboard` (6.2x) purely because that repo declares more
 * `criticalAreas` — legitimate use of the tool, which a constant ceiling would
 * punish. `COMPUTED_BLOCK_FORMULAS` below carries the `base + k · rows` version
 * `doctor` reports against; nothing here fails a build over them.
 */
export const COMPUTED_BLOCKS_WITHOUT_BUDGET = ["contexto-proyecto", "agentes-disponibles"] as const;

/**
 * Where the gate auto-discovers managed assets that must carry a ceiling, as
 * git pathspecs relative to the repo root. A NEW block under any of these
 * ships budgeted from day one or fails the gate.
 */
export const MANAGED_ASSET_PATHSPECS: readonly string[] = [
  "packages/core/core-assets/managed/*.md",
  "packages/core/core-assets/presets/*/managed/*.md",
  "packages/plugins/*/managed/*.md",
];

/**
 * Characters the SessionStart hook will deliver before it degrades a section to
 * a one-line pointer (`NAVORI_CTX_BUDGET`,
 * `packages/core/core-assets/hooks/session-start-context.sh`).
 *
 * This is the ceiling `.claude/context/` ACTUALLY has today, and it is not a
 * word budget: past it the host hands the model a preview and writes the rest
 * to a file nobody opens (#623), so the hook emits the pointer instead. `doctor`
 * reports the surface against it; capping `.claude/context/` by words is #919.
 * Mirrored here rather than parsed out of a shell script — a test asserts the
 * hook asset still declares the same number.
 */
export const SESSION_CONTEXT_DELIVERY_BUDGET_CHARS = 8000;

/**
 * Soft cap, in BYTES, of the session-state file (`progress/current.md`, #1263):
 * half the delivery budget, leaving room for the other context files. Past it
 * `doctor` and the SessionStart hook nudge; nothing blocks. Bytes, not
 * characters: the hooks measure with `wc -c`, which is locale-independent.
 */
export const PROGRESS_SOFT_CAP_BYTES = SESSION_CONTEXT_DELIVERY_BUDGET_CHARS / 2;

/**
 * Soft cap, in CHARACTERS, of the user-level `~/.claude/CLAUDE.md` (#1270): a
 * quarter of the delivery budget. Claude Code loads that file into EVERY
 * session on top of the repo's context, so a fat one eats the room the repo's
 * own context needs. Past it `doctor` nudges; nothing blocks and the file is
 * never touched.
 */
export const GLOBAL_CLAUDE_MD_SOFT_CAP_CHARS = SESSION_CONTEXT_DELIVERY_BUDGET_CHARS / 4;

/**
 * Hard ceiling, in BYTES, of the same file: the delivery budget itself, where
 * the file demonstrably stops fitting startup context. The pre-commit hook
 * blocks a commit that leaves the file above it AND larger than at HEAD.
 */
export const PROGRESS_HARD_CAP_BYTES = SESSION_CONTEXT_DELIVERY_BUDGET_CHARS;

/** One `.claude/context/*.md` file, as measured before delivery is decided. */
export interface ContextDeliveryFile {
  /** Repo-relative path, e.g. `.claude/context/10-orquestacion.md`. */
  path: string;
  /** Body length in code points — what the hook's `${#body}` counts under a
   *  UTF-8 locale, not bytes. `content.length` on a JS string matches this for
   *  the accented BMP prose these files carry. */
  chars: number;
}

/** Whether the SessionStart hook delivered a section's body, or replaced it
 *  with a one-line pointer to the file (`add_bounded`). */
export type ContextDeliveryStatus = "inline" | "pointer";

/** A `ContextDeliveryFile` plus the delivery decision `simulateContextDelivery` made for it. */
export interface ContextDeliveryResult extends ContextDeliveryFile {
  delivered: ContextDeliveryStatus;
  /**
   * Characters already queued by everything AHEAD of this file in delivery
   * order (their bodies or pointers, plus one separator char each) at the
   * moment this file's own fit is decided. This is what attributes the
   * degradation correctly (#919): the file that shows as `pointer` is rarely
   * the one whose growth caused it — it is whichever file EARLIER in the
   * order consumed the budget this file needed.
   */
  ctxCharsBefore: number;
}

/**
 * The exact text `add_bounded` emits in place of a section that doesn't fit
 * (`session-start-context.sh`'s pointer branch), needed to keep the running
 * total this function tracks equal to the hook's own `ctx` — a pointer is
 * shorter than most bodies, so a later file's fit can flip back to `inline`
 * once an earlier one degrades, and only the hook's own text length predicts
 * that correctly.
 */
function contextPointerChars(path: string, bodyChars: number): number {
  return `[navori] '${path}' no cabe en el contexto de arranque (${bodyChars} caracteres). LÉELO con Read antes de decidir cómo abordar la tarea: contiene doctrina que ninguna otra vía te entrega.`
    .length;
}

/**
 * Reproduces `add_bounded` (`session-start-context.sh:403-410`) in TypeScript,
 * so the delivery decision it makes once per session (silently, at runtime)
 * can be reported at gate/`doctor` time instead (#919).
 *
 * Two properties this MUST preserve to stay a faithful mirror, not a second,
 * driftable implementation of the same rule:
 *
 * - ACCUMULATIVE, IN ORDER: `files` must already be in delivery order (the
 *   hook's plain alphabetical glob over `.claude/context/*.md`, which the
 *   numeric filename prefix turns into `ORCHESTRATOR_CONTEXT_ORDER`,
 *   `engines/claude/index.ts`). This function does not re-sort or re-derive
 *   that order — sort your input the same way the hook globs it.
 * - THE SEPARATOR COUNTS: the hook calls `add ""` before every `add_bounded`
 *   (a blank line between sections), which appends one character to `ctx`
 *   BEFORE the fit check for that file runs. Skipping it would let a file at
 *   exactly the boundary come out `inline` here while the hook ships it as
 *   `pointer`.
 */
export function simulateContextDelivery(
  files: readonly ContextDeliveryFile[],
  budgetChars: number = SESSION_CONTEXT_DELIVERY_BUDGET_CHARS,
): ContextDeliveryResult[] {
  let ctx = 0;
  const results: ContextDeliveryResult[] = [];
  for (const file of files) {
    ctx += 1; // `add ""` — the blank separator line the hook writes before every section
    const ctxCharsBefore = ctx;
    if (ctx + file.chars <= budgetChars) {
      results.push({ ...file, delivered: "inline", ctxCharsBefore });
      ctx += file.chars + 1; // `add "$body"` appends a trailing newline
    } else {
      const pointerChars = contextPointerChars(file.path, file.chars);
      results.push({ ...file, delivered: "pointer", ctxCharsBefore });
      ctx += pointerChars + 1; // `add "$pointer"`, same trailing newline
    }
  }
  return results;
}

/**
 * Codex's hard cap on the concatenated project instructions, in BYTES
 * (`project_doc_max_bytes`, default 32 KiB). Verified live against
 * `https://learn.chatgpt.com/docs/agent-configuration/agents-md` on 2026-09-22:
 *
 *   "Codex concatenates files from the root down, joining them with blank
 *    lines. […] Codex skips empty files and stops adding files once the
 *    combined size reaches the limit defined by `project_doc_max_bytes`
 *    (32 KiB by default)."
 *
 * Two things make this unlike every other number in this module. It is in
 * BYTES, not words — a word ceiling, however well calibrated, cannot detect
 * this condition. And its failure mode is SILENT TRUNCATION: Codex stops adding
 * files and says nothing, so the guidance that never arrived looks exactly like
 * guidance the model chose to ignore.
 *
 * The chain also includes files navori does not write — the user's
 * `~/.codex/AGENTS.md` and any nested `AGENTS.md` — so a repo's own share is a
 * LOWER bound on what is consumed. That is precisely why this is REPORTED and
 * never capped: navori knows its own contribution, not the total.
 */
export const CODEX_PROJECT_DOC_MAX_BYTES = 32768;

/**
 * Share of `CODEX_PROJECT_DOC_MAX_BYTES` at which the report turns the
 * `AGENTS.md` line yellow. Advisory only — it never reaches the health verdict.
 *
 * 80% is a deliberate choice, not a round number picked for looks: navori's own
 * `AGENTS.md` measures 26927 bytes = 82.2% of the cap today, so this repo is the
 * first one the warning fires in. A threshold that spared the author would be a
 * threshold nobody validated.
 */
export const CODEX_PROJECT_DOC_WARN_RATIO = 0.8;

/** A ceiling that cannot be a constant: `base + perRow · rows`. */
export interface ComputedBlockFormula {
  /** Heading, intro and the marker pair — everything that doesn't scale. */
  base: number;
  /** Ceiling per `- …` row of the rendered block. */
  perRow: number;
}

/**
 * Ceilings for the two blocks navori COMPUTES from the consumer's config.
 *
 * The unit is a rendered ROW (`- …` line), which is countable from the file
 * alone — no config resolution, no guessing which knob produced which line.
 *
 * Calibrated GENEROUSLY on purpose (#917): this block reports what each config
 * entry COSTS, it does not punish a repo for using the tool. Every `k` sits
 * above the most expensive row navori can emit for that block, measured today:
 *
 * - `contexto-proyecto` — the priciest row is `migrationRow`, 42 (es) / 43 (en)
 *   words with one-word arguments (`i18n.ts`, `blocks.projectContext`), so `k`
 *   is that worst case plus room for the user's own words. Base is heading (4)
 *   + intro (12) + the marker pair (11, uncounted since #1520). `bonum-dashboard` renders 9 rows / 335
 *   words against a 435 ceiling — the case the user ruled LEGITIMATE, so the
 *   formula must not flag it.
 * - `agentes-disponibles` — 6 rows / 210 words in this repo, priciest row 37
 *   words. Renders to `.claude/context/`, which `doctor` REPORTS and does not
 *   cap (#919 owns that ceiling); the formula exists so the report can price an
 *   agent row there too.
 */
export const COMPUTED_BLOCK_FORMULAS: Readonly<Record<string, ComputedBlockFormula>> = {
  "contexto-proyecto": { base: 30, perRow: 45 },
  "agentes-disponibles": { base: 60, perRow: 40 },
};

/** Ceiling for a computed block at `rows` rows, or null when it isn't one. */
export function computedBlockCeiling(id: string, rows: number): number | null {
  const formula = COMPUTED_BLOCK_FORMULAS[id];
  return formula ? formula.base + formula.perRow * rows : null;
}

/** `packages/core/core-assets/presets/<preset>/managed/stack.md`. */
const PRESET_STACK_RE = /^packages\/core\/core-assets\/presets\/([^/]+)\/managed\/stack\.md$/;
/** Any other budgeted managed asset — its basename IS the block id. */
const MANAGED_ASSET_RE = /\/managed\/([^/]+)\.md$/;

/**
 * Ceiling for the SINGLE wrapper block a prose engine renders everything into
 * (#930). `codex` and `agents-md` both stamp `managedId: "navori-agents"`
 * (`engines/codex/index.ts`, `engines/agents-md/index.ts`) around the whole
 * body `renderProseFile` builds — core rule blocks, the active preset's stack,
 * the skills index, a short workflow summary, and (Codex only) plugin
 * sub-blocks. Unlike every entry in `DOC_BUDGETS`, this id has no source `.md`
 * asset to measure headroom against, and it CANNOT be keyed there: neither
 * `PRESET_STACK_RE` nor `MANAGED_ASSET_RE` below matches a bare `AGENTS.md`.
 *
 * `locateManagedBlocks` treats a managed body as OPAQUE (`marker.ts`'s
 * `proseLines` jumps a block's nested markers), so this wrapper is measured as
 * ONE block — no per-sub-block ceiling exists without migrating the file's
 * marker topology across every `agents-md`/`codex` repo in the registry
 * (`#930`'s "Approach B", deferred to a spec of its own). A FLAT ceiling here
 * is therefore an approximation: it cannot scale with a consumer's own
 * preset/plugin choices the way every other entry in this file does.
 *
 * It exists so the axis stops reading `ceiling 0` / `unbudgeted 100%` by
 * construction — informative for every OTHER repo's `doctor`
 * (`commands/doctor.ts`'s `scanDocBudget` never feeds `computeHealthVerdict`,
 * so it never fails their build). navori's own HARD gate for its self-hosted
 * `AGENTS.md` is a separate, simpler mechanism: the whole-file `"AGENTS.md"`
 * entry in `DOC_BUDGETS` above, checked by `check-doc-budgets.mjs`'s plain
 * per-path loop — same standing as `CLAUDE.md`. The two numbers are no longer
 * calibrated from the same measurement: this repo's `AGENTS.md` is now the
 * shared layer only (Pi carries the orchestrator layer in
 * `.pi/navori/orchestrator.md`, spec 0064), so its whole-file ceiling is far
 * below this wrapper's.
 *
 * The ceiling below was last measured at 2992 words for a Codex-written
 * `navori-agents` block (shared + orchestrator layers, plugin sub-blocks
 * included; #1520), with ~5% headroom. This repo no longer renders that shape,
 * so it cannot be re-measured here: recalibrate it from a Codex consumer.
 */
export const PROSE_WRAPPER_CEILINGS: Readonly<Record<string, number>> = {
  // #1273: re-measured at 3686 words after `gh-protocol` left Codex; ceil(3686 × 1.10).
  // #1520: markers no longer counted; re-measured at 2992 words, ceil(2992 × 1.05).
  "navori-agents": 3142,
};

/**
 * Ceiling per RENDERED managed-block id, derived from `DOC_BUDGETS` plus
 * `PROSE_WRAPPER_CEILINGS` — never a third table. The block id is the asset's
 * basename for core and plugin blocks (`operaciones-seguras.md` →
 * `operaciones-seguras`) and `stack-<preset>` for a preset's `stack.md`, which
 * is how every `presets/*.json` declares it.
 *
 * A source ceiling applies to its rendered block unchanged: `countWords` skips
 * the navori markers the render adds (#1520).
 */
export function managedBlockCeilings(): Record<string, number> {
  const out: Record<string, number> = { ...PROSE_WRAPPER_CEILINGS };
  for (const [path, ceiling] of Object.entries(DOC_BUDGETS)) {
    const preset = PRESET_STACK_RE.exec(path);
    const id = preset ? `stack-${preset[1]}` : MANAGED_ASSET_RE.exec(path)?.[1];
    if (id) out[id] = ceiling;
  }
  return out;
}
