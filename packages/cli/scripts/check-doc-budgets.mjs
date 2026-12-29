import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  CEILINGS_SOURCE,
  COMPUTED_BLOCKS_WITHOUT_BUDGET,
  DOC_BUDGETS,
  MANAGED_ASSET_PATHSPECS,
  SESSION_CONTEXT_DELIVERY_BUDGET_CHARS,
  UNSOURCED_BLOCK_IDS,
  countWords,
  managedBlockId,
  parseCeilingTable,
  simulateContextDelivery,
} from "./doc-budgets.ts";

/**
 * #815 — extends the word-cap primitive from `SKILL_TYPE_CAPS`
 * (`packages/cli/src/__tests__/helpers/skill-meta.ts`) to the prose that grows unchecked:
 * root `CLAUDE.md` and every managed block navori ships. All of them render
 * into a session, so an unbounded one grows by accretion — a session that
 * learns something appends, and none of them prune.
 *
 * The managed-block ceilings are read as text from `CEILINGS` in
 * `crates/navori-core/src/render/doc_budget.rs`, the only copy (the binary
 * compiles it in for `render` and `doctor`). The whole-file ceilings, which only
 * this gate reads, and `countWords` come from `scripts/doc-budgets.ts`. Node
 * strips the types at import time (same
 * pattern as `scripts/gen-schemas.mjs`), so this still runs with no build
 * step — `check:doc-budgets` keeps its zero build dependency.
 *
 * Discovery spans every pathspec in `MANAGED_ASSET_PATHSPECS`: core blocks,
 * preset `stack.md` blocks and plugin blocks. Before #917 it swept only
 * `core-assets/managed/`, which left 18 static assets — the ones that vary
 * from consumer to consumer — with no ceiling at all.
 *
 * Fail modes (besides a table that cannot be read whole, see `parseCeilingTable`):
 *  1. A budgeted file exceeds its ceiling.
 *  2. A budgeted file, or the asset of a table row, no longer exists — you cannot
 *     dodge the ceiling by renaming or deleting; update the ceiling in the SAME
 *     change. `UNSOURCED_BLOCK_IDS` rows have no asset by design.
 *  3. A discovered managed `.md` has no row in the table.
 *     Deliberate: an unbudgeted managed block is a ceiling nobody set, which
 *     is how a NEW block ships unchecked from day one. `CLAUDE.md` itself is
 *     not auto-discovered (it matches no pathspec) — it is listed explicitly.
 *
 * The COMPUTED blocks (`COMPUTED_BLOCKS_WITHOUT_BUDGET`) are out of
 * scope here by design: they have no source file to measure, and their size
 * scales with the consumer's own config. See that constant for the why.
 *
 * Usage:
 *   node packages/cli/scripts/check-doc-budgets.mjs           # fail on violation
 *   node packages/cli/scripts/check-doc-budgets.mjs --list    # print, exit 0
 *
 * #815's own acceptance criterion required a ceiling raise to leave ≥5%
 * headroom (margin / actual word count) and document why — but that policy
 * lived only in prose (the #815 issue body and PR #855's description), so
 * nothing enforced it. Two later raises (`c7718ab0`, `ac8ec4fb`/#887) bumped
 * `CLAUDE.md`'s ceiling by exactly the amount needed to pass, with no
 * headroom and no documented reason, and the gate silently let them through
 * — that's how #908 (CLAUDE.md at 2548/2550, margin 2) happened. Below, a
 * margin under 5% now prints a WARNING (not a failure): a hard error here
 * would turn "a file approached its cap" into a red gate for every unrelated
 * PR that merely adds a sentence to a file someone else is about to touch —
 * fragile and unrelated to that PR's own change. A warning surfaces the
 * erosion early (the actual #908 ask) without blocking work that didn't
 * cause it. Exceeding the cap outright stays a hard failure below,
 * unchanged.
 *
 * #919 — a separate, WARNING-ONLY block below simulates the SessionStart
 * hook's delivery of `.claude/context/*.md` (see `simulateContextDelivery` in
 * `doc-budgets.ts`) and names any file that would arrive as a pointer instead
 * of its body. Deliberately not part of the pass/fail loop above: that budget
 * is accumulated across files in delivery order, not a per-file ceiling, and
 * this repo's own surface is already over it — a hard failure would turn
 * every PR red from the day this ships.
 *
 * #930 — `AGENTS.md` (the prose surface `codex`/`agents-md` render) is now a
 * plain entry in `DOC_BUDGETS` too, exactly like `CLAUDE.md`: neither matches
 * a `MANAGED_ASSET_PATHSPECS` glob (both are rendered FILES, not source
 * assets), so both are listed explicitly and checked by the same whole-file
 * loop below — no new machinery, no second script path. This script stays
 * intentionally light (no import beyond `doc-budgets.ts`, which is why it can
 * run with zero build step) — a heavier per-block measure of the same file is
 * what `doctor` reports informatively for every OTHER repo (the
 * `navori-agents` row of the table).
 */

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, "..", "..", "..");
const BUDGETS_MODULE = "packages/cli/scripts/doc-budgets.ts";

const ceilings = parseCeilingTable(readFileSync(resolve(REPO_ROOT, CEILINGS_SOURCE), "utf-8"));

const managedFiles = execFileSync("git", ["ls-files", "--", ...MANAGED_ASSET_PATHSPECS], {
  cwd: REPO_ROOT,
  encoding: "utf-8",
})
  .split("\n")
  .filter(Boolean);

// Whole-file ceilings plus one per discovered asset, taken from its block's row.
const budgets = { ...DOC_BUDGETS };
const unbudgeted = [];
const repeated = [];
const usedIds = new Set(UNSOURCED_BLOCK_IDS);
for (const rel of [...managedFiles].sort()) {
  const id = managedBlockId(rel);
  if (id !== undefined && usedIds.has(id)) {
    // Two assets cannot share a row: the second would ship with a ceiling nobody gave it.
    repeated.push(rel);
  } else if (id !== undefined && Object.hasOwn(ceilings, id)) {
    budgets[rel] = ceilings[id];
    usedIds.add(id);
  } else {
    unbudgeted.push(rel);
  }
}
const orphanRows = Object.keys(ceilings).filter((id) => !usedIds.has(id));

/** The file that holds the ceiling of `rel`, so each message names what to edit. */
const ceilingFile = (rel) => (managedBlockId(rel) ? CEILINGS_SOURCE : BUDGETS_MODULE);

const rows = [];
const overBudget = [];
const missing = [];

for (const [rel, ceiling] of Object.entries(budgets)) {
  const abs = resolve(REPO_ROOT, rel);
  if (!existsSync(abs)) {
    missing.push(rel);
    continue;
  }
  const words = countWords(readFileSync(abs, "utf-8"));
  const margin = ceiling - words;
  rows.push({ rel, words, ceiling, margin });
  if (words > ceiling) overBudget.push({ rel, words, ceiling });
}

const listMode = process.argv.includes("--list");

if (listMode) {
  for (const { rel, words, ceiling, margin } of rows.sort((a, b) => a.rel.localeCompare(b.rel))) {
    console.log(`${rel}: ${words}/${ceiling} words (margin ${margin})`);
  }
  console.log(
    `(${COMPUTED_BLOCKS_WITHOUT_BUDGET.length} computed block(s) have no ceiling by design: ${COMPUTED_BLOCKS_WITHOUT_BUDGET.join(", ")})`,
  );
  process.exit(0);
}

if (missing.length > 0) {
  console.error(`✗ doc budgets: ${missing.length} budgeted file(s) no longer exist:`);
  for (const rel of missing) {
    console.error(`    ${rel} (renamed or deleted? update ${ceilingFile(rel)} in the same change)`);
  }
  process.exit(1);
}

if (orphanRows.length > 0) {
  console.error(`✗ doc budgets: ${orphanRows.length} ceiling row(s) match no managed file:`);
  for (const id of orphanRows) {
    console.error(
      `    ${id} (renamed, deleted or not yet added to git? update CEILINGS in ${CEILINGS_SOURCE})`,
    );
  }
  process.exit(1);
}

if (repeated.length > 0) {
  console.error(`✗ doc budgets: ${repeated.length} managed file(s) repeat a block id:`);
  for (const rel of repeated) {
    console.error(`    ${rel} ("${managedBlockId(rel)}" is already taken: rename the file)`);
  }
  process.exit(1);
}

if (unbudgeted.length > 0) {
  console.error(`✗ doc budgets: ${unbudgeted.length} managed file(s) without a ceiling:`);
  for (const rel of unbudgeted) {
    console.error(
      `    ${rel} (add a "${managedBlockId(rel)}" row to CEILINGS in ${CEILINGS_SOURCE})`,
    );
  }
  process.exit(1);
}

if (overBudget.length > 0) {
  console.error(`✗ doc budgets: ${overBudget.length} file(s) over their word ceiling:`);
  for (const { rel, words, ceiling } of overBudget) {
    console.error(`    ${rel}: ${words} words > ${ceiling} ceiling (set in ${ceilingFile(rel)})`);
  }
  process.exit(1);
}

// #908 — headroom = margin as a fraction of the actual word count (the same
// basis #815 used: "2220 actual words, 5.85% headroom"). A file with 0 words
// has no meaningful ratio; skip it rather than divide by zero.
const lowHeadroom = rows.filter(({ words, margin }) => words > 0 && margin / words < 0.05);
if (lowHeadroom.length > 0) {
  console.warn(`⚠ doc budgets: ${lowHeadroom.length} file(s) below 5% headroom:`);
  for (const { rel, words, ceiling, margin } of lowHeadroom) {
    const pct = ((margin / words) * 100).toFixed(1);
    console.warn(`    ${rel}: ${words}/${ceiling} words (${pct}% headroom, < 5%)`);
  }
}

// #919 — `.claude/context/` is delivered by the SessionStart hook under its
// OWN budget (characters, accumulated across files IN DELIVERY ORDER, not a
// per-file word ceiling — see `SESSION_CONTEXT_DELIVERY_BUDGET_CHARS`). This
// repo's own surface already crosses it today (12681 bytes vs an 8000-char
// budget), so this is a WARNING, never a failure — the same standard the
// headroom check above uses, and for the same reason: a hard fail here would
// turn every unrelated PR red from the first commit, over a mechanism that
// already degrades safely to a pointer instead of losing content.
//
// Delivery order is the hook's plain alphabetical glob, which the numeric
// filename prefix (`10-`, `20-`, …) turns into `ORCHESTRATOR_CONTEXT_ORDER`
// (`engines/claude/index.ts`) — `readdirSync().sort()` reproduces it without
// re-deriving that list by hand.
const contextDir = resolve(REPO_ROOT, ".claude", "context");
if (existsSync(contextDir)) {
  const contextFiles = readdirSync(contextDir)
    .filter((name) => name.endsWith(".md"))
    .sort()
    .map((name) => {
      const rel = `.claude/context/${name}`;
      return { path: rel, chars: readFileSync(resolve(REPO_ROOT, rel), "utf-8").length };
    });
  const delivery = simulateContextDelivery(contextFiles, SESSION_CONTEXT_DELIVERY_BUDGET_CHARS);
  const pointers = delivery.filter((f) => f.delivered === "pointer");
  if (pointers.length > 0) {
    console.warn(
      `⚠ .claude/context/: ${pointers.length} file(s) would deliver as a POINTER, not inline, at ` +
        `session start (delivery budget ${SESSION_CONTEXT_DELIVERY_BUDGET_CHARS} chars, accumulated ` +
        `across files in this order: ${contextFiles.map((f) => f.path).join(", ")}):`,
    );
    for (const f of pointers) {
      console.warn(
        `    ${f.path}: files ahead of it in delivery order already used ${f.ctxCharsBefore} chars ` +
          `— the fix is almost never editing THIS file, it's trimming whichever one grew earlier ` +
          `in the order above`,
      );
    }
  }
}

console.log(`✓ doc budgets: ${rows.length} file(s) within their word ceiling`);
