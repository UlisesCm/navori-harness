import { describe, it, expect } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { getCoreRoot } from "../../__tests__/helpers/asset-roots.ts";

/**
 * Coherence guard (#409): `.navori/state/handoffs/` is declared as a CLOSED set in two
 * canonical lists, and the harness kept producing artifacts outside it.
 *
 *   - `agents/orchestrator.md` § Path separation — "ONLY for ephemeral agent
 *     handoffs (`audit_*`, `plan_*`, ...)"
 *   - `agents/orchestrator.md` — the "Expected files:" inventory
 *
 * Both lists live in `orchestrator.md` since spec 0019 trimmed the orchestration
 * block to the routing ladder: the synthesis doctrine that carried the first
 * list moved here, and the mechanism keeps its redundancy — two independently
 * parsed lists that a new producer must register in.
 *
 * A namespace that no list declares (`solution_*` was the live case) is, for a
 * strict orchestrator, an out-of-contract file: ignored when synthesizing at
 * best, deleted as a "scratch file" at session closeout at worst — destroying
 * the very artifact the implementer is ORDERED to read.
 *
 * The punctual fix repairs one instance; this test is the mechanism: any future
 * skill or agent that invents a namespace breaks the suite until it registers it
 * in BOTH lists.
 *
 * ---------------------------------------------------------------------------
 * WHAT THE EXTRACTION COVERS — and what it does not.
 *
 * The assets name their artifacts in more than one shape, so three forms are
 * recognized (see the regexes below):
 *   1. canonical full path — `.navori/state/handoffs/solution_<scope>.md`
 *   2. glob under the path — `.navori/state/handoffs/audit_deep_*.md`
 *   3. bare filename in backticks — `impl_<feature>.md`, `review_*.md`
 *   4. literal file under the path with no placeholder — `.navori/state/handoffs/receipt.txt`
 *
 * Deliberately NOT covered (a namespace mentioned ONLY this way slips through):
 *   - a bare filename with neither backticks nor the folder prefix, e.g. inside
 *     a fenced block. `agents/auditor.md` used to close with
 *     `(+ plan_<scope>.md)` and that second artifact was invisible here; #500's
 *     literal-path rule spelled it out, so no live instance remains. The hole in
 *     this extractor does, and it is a real one, not an oversight.
 *   - extensions other than `.md` / `.txt` in the literal form.
 *   - artifacts described in prose with no filename ("the reviewer's receipt").
 *   - namespaces outside the folder's lowercase snake_case convention.
 *   - producers outside `skills/` and `agents/` (a future `managed/` block that
 *     invents an artifact would not be seen).
 * ---------------------------------------------------------------------------
 */

const CORE_ASSETS = resolve(getCoreRoot(), "core-assets");
const LEADER = "agents/orchestrator.md";
/** Asset directories that PRODUCE handoffs (the declaring side is parsed apart). */
const PRODUCER_DIRS = ["skills", "agents"] as const;

/**
 * Form 1+2 — full path with a placeholder or a glob.
 * The namespace capture is greedy across underscores on purpose:
 * `audit_ticket_<ID>.md` yields `audit_ticket`, not `audit`.
 */
const PATH_FORM =
  /\.navori\/state\/handoffs\/([a-z][a-z0-9]*(?:_[a-z0-9]+)*)_(?:<[^>\n]+>|\*)\.md/g;
/** Form 3 — bare filename delimited by backticks (inline code). */
const BARE_FORM = /`([a-z][a-z0-9]*(?:_[a-z0-9]+)*)_(?:<[^>`\n]+>|\*)\.md`/g;
/** Form 4 — literal file with no placeholder; the whole filename IS the namespace. */
const LITERAL_FORM = /\.navori\/state\/handoffs\/([a-z][a-z0-9_]*\.(?:md|txt))\b/g;

const read = (rel: string): string => readFileSync(resolve(CORE_ASSETS, rel), "utf-8");

/** Every handoff namespace named in `text`, in any of the four recognized forms. */
function extractNamespaces(text: string): string[] {
  const found: string[] = [];
  for (const re of [PATH_FORM, BARE_FORM, LITERAL_FORM]) {
    // Group 1 is mandatory in all three forms — a match always carries it.
    for (const [, ns] of text.matchAll(re)) {
      if (ns !== undefined) found.push(ns);
    }
  }
  return found;
}

/** namespace -> the assets that name it (provenance for the failure message). */
function producedNamespaces(): Map<string, Set<string>> {
  const out = new Map<string, Set<string>>();
  for (const dir of PRODUCER_DIRS) {
    for (const file of readdirSync(resolve(CORE_ASSETS, dir))) {
      if (!file.endsWith(".md")) continue;
      const rel = `${dir}/${file}`;
      for (const ns of extractNamespaces(read(rel))) {
        const producers = out.get(ns) ?? new Set<string>();
        producers.add(rel);
        out.set(ns, producers);
      }
    }
  }
  return out;
}

/**
 * The § Path separation list: a parenthetical of backticked globs.
 * Throws if the anchor moved — a reworded asset must fail loudly, never turn
 * this test vacuous.
 */
function declaredInPathSeparation(): Set<string> {
  const list = read(LEADER).match(/ONLY for ephemeral agent handoffs \(([^)]+)\)/)?.[1];
  if (list === undefined) {
    throw new Error(
      `could not find the handoff list in ${LEADER} (anchor: "ONLY for ephemeral agent handoffs (...)"). ` +
        "If the wording changed, update this test's anchor — do not delete the list.",
    );
  }
  const out = new Set<string>();
  for (const [, token] of list.matchAll(/`([^`]+)`/g)) {
    if (token === undefined) continue; // group 1 is mandatory; unreachable
    const glob = token.match(/^([a-z][a-z0-9_]*)_\*$/)?.[1];
    if (glob !== undefined) out.add(glob);
    else if (/^[a-z][a-z0-9_]*\.(?:md|txt)$/.test(token)) out.add(token);
  }
  return out;
}

/** The `leader.md` "Expected files:" bullet list, parsed with the same extractor. */
function declaredInLeader(): Set<string> {
  const text = read(LEADER);
  const start = text.indexOf("Expected files:");
  if (start === -1) {
    throw new Error(
      `could not find the "Expected files:" inventory in ${LEADER}. ` +
        "If the wording changed, update this test's anchor — do not delete the list.",
    );
  }
  const bullets: string[] = [];
  for (const line of text.slice(start).split("\n").slice(1)) {
    if (line.trim() === "") {
      if (bullets.length > 0) break;
      continue;
    }
    // A bare `<!-- navori:if[-not] ... -->` / `<!-- /navori:if -->` line gates
    // a whole bullet (spec 0032, #1011: the `workplan_*` line only applies
    // under `planTiers`) without breaking the contiguous list it renders
    // into — the render strips these lines entirely, so the RENDERED file
    // never has this gap. Only a marker occupying its OWN line is skipped;
    // one inline inside a "- " bullet (the existing `scribeOwnsMarkdown`
    // pattern) is unaffected, since that line still starts with "- ".
    if (/^<!--\s*\/?navori:if(-not)?\b[^>]*-->\s*$/.test(line.trim())) continue;
    if (!line.startsWith("- ")) break;
    bullets.push(line);
  }
  return new Set(extractNamespaces(bullets.join("\n")));
}

/**
 * A declared namespace covers itself and its sub-namespaces: `audit_*` in
 * § Path separation covers the `audit_ticket_*` / `audit_deep_*` that the agents
 * actually write. A literal (`receipt.txt`) covers only itself.
 */
function isCovered(produced: string, declared: Set<string>): boolean {
  if (declared.has(produced)) return true;
  for (const d of declared) {
    if (produced.startsWith(`${d}_`)) return true;
  }
  return false;
}

const PRODUCERS = producedNamespaces();

/** Failure text that names the prefix, who produces it, and the line to add. */
function report(missing: string[], where: string, howTo: string): string {
  const detail = missing
    .map((ns) => `\`${ns}_*\` (produced by ${[...(PRODUCERS.get(ns) ?? [])].sort().join(", ")})`)
    .join("; ");
  return (
    `undeclared handoff namespace(s): ${detail}. ` +
    `${where} declares .navori/state/handoffs/ as "ONLY for" a closed set, so an artifact outside it ` +
    "is treated as a stray scratch file (ignored when synthesizing, or deleted at session closeout). " +
    `Fix in ${where}: ${howTo}`
  );
}

describe("handoff namespaces — producers vs. the canonical lists (#409)", () => {
  const pathSeparation = declaredInPathSeparation();
  const leader = declaredInLeader();

  it("both canonical lists parse into a real inventory", () => {
    // Anti-vacuity: if a refactor silently emptied either list, every coherence
    // assertion below would pass by accident.
    for (const [where, declared] of [
      [`${LEADER} § Path separation`, pathSeparation],
      [`${LEADER} § Expected files`, leader],
    ] as const) {
      expect(
        [...declared].sort(),
        `the handoff list in ${where} parsed as near-empty — the test would pass vacuously`,
      ).toEqual(expect.arrayContaining(["impl", "review", "receipt.txt"]));
    }
    expect(
      [...PRODUCERS.keys()].sort(),
      "no handoff namespace was extracted from skills/ + agents/ — the regexes stopped matching",
    ).toEqual(expect.arrayContaining(["impl", "review", "receipt.txt"]));
  });

  it("every namespace produced by a skill or agent is declared in § Path separation", () => {
    const missing = [...PRODUCERS.keys()].filter((ns) => !isCovered(ns, pathSeparation)).sort();
    expect(
      missing,
      report(
        missing,
        `${LEADER} § Path separation`,
        'add the glob to the "ONLY for ephemeral agent handoffs (...)" parenthetical.',
      ),
    ).toEqual([]);
  });

  it("every namespace produced by a skill or agent is declared in orchestrator.md", () => {
    const missing = [...PRODUCERS.keys()].filter((ns) => !isCovered(ns, leader)).sort();
    expect(
      missing,
      report(
        missing,
        LEADER,
        'add a bullet `- `.navori/state/handoffs/<namespace>_<placeholder>.md` — <what writes it>` to the "Expected files:" list.',
      ),
    ).toEqual([]);
  });

  it("solution_* is in both lists — the instance that motivated the guard", () => {
    for (const [where, declared] of [
      [`${LEADER} § Path separation`, pathSeparation],
      [`${LEADER} § Expected files`, leader],
    ] as const) {
      expect(isCovered("solution", declared), `solution_* missing from ${where}`).toBe(true);
      expect(
        isCovered("solution_review", declared),
        `solution_review_* missing from ${where}`,
      ).toBe(true);
    }
  });
});
