/**
 * Word ceilings for the always-on prose navori ships (#815, #908, #917).
 *
 * Every budgeted file renders into a session's resident context, so an
 * unbounded one grows by accretion: a session that learns something appends,
 * and none of them prune. `packages/cli/scripts/check-doc-budgets.mjs` fails
 * the gate when one exceeds its ceiling, when a budgeted file disappears, or
 * when a managed asset ships with no ceiling at all.
 *
 * Repo tooling, run with Node's type stripping. This module holds only the
 * whole-file ceilings the gate alone reads. The managed-block ceilings live in
 * `CEILINGS` of `crates/navori-core/src/render/doc_budget.rs`, which
 * `render --apply` and `doctor` compile in and the gate parses as text
 * (`parseCeilingTable`).
 */

/** Navori markers (`navori:if`, `navori:managed`, their closers): render syntax, not prose. */
const NAVORI_MARKER = /<!--\s*\/?navori:[\s\S]*?-->/g;

/** Count words the way the ceilings measure them; navori markers are not words (#1520). */
export function countWords(body: string): number {
  const trimmed = body.replace(NAVORI_MARKER, " ").trim();
  return trimmed === "" ? 0 : trimmed.split(/\s+/).length;
}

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
 * externally anchored cap is Codex's published `project_doc_max_bytes` (the
 * Rust `doctor` reports `AGENTS.md` against it), which is in BYTES. Claude
 * Code publishes no equivalent, so a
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
  // `MANAGED_ASSET_PATHSPECS` glob and is listed here explicitly. The `navori-agents` row of
  // the Rust table measures that BLOCK alone for `doctor`'s per-repo report; this one measures
  // the WHOLE file for navori's own hard gate. Since spec 0064 they differ (see the Spec 0064
  // line just above the entry).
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
};

/**
 * Managed blocks navori COMPUTES at render time — they have no source `.md` to
 * budget, so they are absent from `DOC_BUDGETS` on purpose, not by oversight.
 *
 * Their size is `base + k · rows`, and the rows come from the consumer's own
 * config: `contexto-proyecto` measured 54 words in this repo and 335 in
 * `bonum-dashboard` (6.2x) purely because that repo declares more
 * `criticalAreas` — legitimate use of the tool, which a constant ceiling would
 * punish. `COMPUTED` in `doc_budget.rs` carries the `base + k · rows` version
 * `doctor` reports against; nothing here fails a build over them.
 */
export const COMPUTED_BLOCKS_WITHOUT_BUDGET = ["contexto-proyecto", "agentes-disponibles"] as const;

/** The one file that holds the managed-block ceilings. */
export const CEILINGS_SOURCE = "crates/navori-core/src/render/doc_budget.rs";

/**
 * Rows of `CEILINGS` with no source asset: the single wrapper block a prose
 * engine renders everything into (#930).
 */
export const UNSOURCED_BLOCK_IDS: readonly string[] = ["navori-agents"];

/** `packages/core/core-assets/presets/<preset>/managed/stack.md`. */
const PRESET_STACK_RE = /^packages\/core\/core-assets\/presets\/([^/]+)\/managed\/stack\.md$/;
/** Any other budgeted managed asset — its basename IS the block id. */
const MANAGED_ASSET_RE = /\/managed\/([^/]+)\.md$/;

/**
 * The rendered block id of a managed asset path: its basename for core and
 * plugin blocks, `stack-<preset>` for a preset's `stack.md`, which is how every
 * `presets/*.json` declares it. Undefined for any other path.
 */
export function managedBlockId(path: string): string | undefined {
  const preset = PRESET_STACK_RE.exec(path);
  return preset ? `stack-${preset[1]}` : MANAGED_ASSET_RE.exec(path)?.[1];
}

const CEILINGS_TABLE_RE =
  /^pub const CEILINGS: \[\(&str, usize\); (\d+)\] = \[\r?\n([\s\S]*?)^\];/m;
const CEILING_ROW_RE = /^\s*\("([^"]+)",\s*(\d+)\),?\s*(?:\/\/.*)?$/;
const COMPUTED_TABLE_RE =
  /^pub const COMPUTED: \[\(&str, usize, usize\); (\d+)\] = \[\r?\n([\s\S]*?)^\];/m;
const COMPUTED_ROW_RE = /^\s*\("([^"]+)",\s*(\d+),\s*(\d+)\),?\s*(?:\/\/.*)?$/;

/**
 * The numbers of each row of one Rust table, by id. Fails closed: it throws when
 * the table is missing, when an id repeats, or when the rows read differ from the
 * array length its type declares, so a row written in a shape this parser does
 * not know is never skipped in silence.
 */
function parseTable(
  source: string,
  name: string,
  tableRe: RegExp,
  rowRe: RegExp,
): Map<string, number[]> {
  const table = tableRe.exec(source);
  if (!table) throw new Error(`no ${name} table found in ${CEILINGS_SOURCE}`);
  const rows = new Map<string, number[]>();
  for (const line of table[2]!.split(/\r?\n/)) {
    const row = rowRe.exec(line);
    if (!row) continue;
    const id = row[1]!;
    if (rows.has(id)) throw new Error(`duplicate id "${id}" in ${name} of ${CEILINGS_SOURCE}`);
    rows.set(id, row.slice(2).map(Number));
  }
  const declared = Number(table[1]);
  if (rows.size !== declared) {
    throw new Error(
      `${name} in ${CEILINGS_SOURCE} declares ${declared} rows but ${rows.size} were read: ` +
        `write one row per line, with plain numbers`,
    );
  }
  return rows;
}

/** Block id → word ceiling, read from the `CEILINGS` table of a `doc_budget.rs` source. */
export function parseCeilingTable(source: string): Record<string, number> {
  const rows = parseTable(source, "CEILINGS", CEILINGS_TABLE_RE, CEILING_ROW_RE);
  return Object.fromEntries([...rows].map(([id, [words]]) => [id, words!]));
}

/**
 * Computed block id → its `base + perRow · rows` formula, read from the `COMPUTED`
 * table of the same source. `scripts/js/frozen-ts.mjs` gives it to the oracle's
 * reference; the gate caps no computed block.
 */
export function parseComputedTable(
  source: string,
): Record<string, { base: number; perRow: number }> {
  const rows = parseTable(source, "COMPUTED", COMPUTED_TABLE_RE, COMPUTED_ROW_RE);
  return Object.fromEntries(
    [...rows].map(([id, [base, perRow]]) => [id, { base: base!, perRow: perRow! }]),
  );
}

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
