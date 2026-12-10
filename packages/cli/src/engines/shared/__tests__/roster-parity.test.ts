import { describe, it, expect } from "vitest";
import {
  CODEX_BUILTIN_READ_ONLY_ROLES,
  NON_IMPLEMENTER_ROLES,
  ROSTER_AGENTS,
  ROSTER_INDEXED_AGENT_IDS,
  ROSTER_CORE_SKILLS,
  ROSTER_WORKFLOW_SKILLS,
  assertRosterIds,
} from "../roster.ts";
import { CORE_AGENTS, CORE_SKILLS, WORKFLOW_SKILLS } from "../harness-assets.ts";
import { AGENT_ROLE_KEYS } from "../../../lib/config/config.ts";
import { AGENT_ROLES } from "../../../lib/config/plugins.ts";
import { CANONICAL_HARNESS_KEY, LEGACY_AGENT_ALIASES } from "../../../lib/assets/legacy-agents.ts";
import { RECOMMENDED_MODELS, RECOMMENDED_EFFORT } from "../../../lib/config/recommended.ts";
import { tc } from "../../../lib/i18n.ts";

/**
 * `engines/shared/roster.ts` is the canonical roster (spec 0026 T8, R42): every
 * other id list the codebase hand-copies from it must match, and a test SHALL
 * fail the moment one drifts. This suite is that test.
 *
 * // Covers: R38, R42
 */
describe("roster-parity", () => {
  const rosterIds = ROSTER_AGENTS.map((a) => a.id);
  const rosterHarnessKeys = ROSTER_AGENTS.map((a) => a.harnessKey);
  // Spec 0075 R9: `publisher` left the roster but the schema, the plugin manifests and the legacy
  // alias table keep accepting it (ignored), as the native render does.
  const obsoleteRoles = ["publisher"];

  it("assertRosterIds rejects a seeded divergent list (the checker itself is exercised)", () => {
    expect(() =>
      assertRosterIds("seeded-fixture", rosterIds, [...rosterIds, "ghost-agent"]),
    ).toThrow(/diverges from the canonical roster/);
    expect(() =>
      assertRosterIds(
        "seeded-fixture",
        rosterIds,
        rosterIds.filter((id) => id !== rosterIds[0]),
      ),
    ).toThrow(/diverges from the canonical roster/);
    // Order-independent: a permutation of the same members must NOT throw.
    expect(() =>
      assertRosterIds("seeded-fixture", rosterIds, [...rosterIds].reverse()),
    ).not.toThrow();
  });

  // Covers: R29
  it("core skills are exactly the catalog", () => {
    // R29 names ONE flat list of ids — it doesn't distinguish core vs.
    // workflow, that split is an internal marker-shape detail (`<id>-base` vs.
    // bare id, see roster.ts's `Retired` JSDoc). The union of the two roster
    // lists must equal it exactly.
    assertRosterIds(
      "R29 core skill catalog",
      [
        "publish",
        "spec-bootstrap",
        "resolve-ticket",
        "solution-design",
        "dominio",
        "follow-up-prs",
        "locate-code",
        "verify-before-done",
        "debug-failure",
        "review-diff",
        "security-invariants",
        "secure-by-design",
        "quality-attributes",
        "author-skill",
        "scoped-gate",
        // Spec 0032 (#1011): level-1/level-2 workplan procedures.
        "plan-simple",
        "plan-advanced",
        "master-plan",
        "context-intake",
      ],
      [...ROSTER_CORE_SKILLS, ...ROSTER_WORKFLOW_SKILLS],
    );
  });

  // Covers: R1, R2, R3
  it("core roster includes scribe and every active id list matches its canonical catalog", () => {
    expect(rosterIds).toContain("scribe");
    assertRosterIds(
      "harness-assets.CORE_AGENTS",
      rosterIds,
      CORE_AGENTS.map((a) => a.id),
    );
    assertRosterIds("harness-assets.CORE_SKILLS", ROSTER_CORE_SKILLS, CORE_SKILLS);
    assertRosterIds("harness-assets.WORKFLOW_SKILLS", ROSTER_WORKFLOW_SKILLS, WORKFLOW_SKILLS);
    assertRosterIds(
      "config.AGENT_ROLE_KEYS",
      [...rosterHarnessKeys, ...obsoleteRoles],
      [...AGENT_ROLE_KEYS],
    );
    assertRosterIds("plugins.AGENT_ROLES", [...rosterIds, ...obsoleteRoles], [...AGENT_ROLES]);
    assertRosterIds(
      "legacy-agents.CANONICAL_HARNESS_KEY keys",
      [...rosterIds, ...obsoleteRoles],
      Object.keys(CANONICAL_HARNESS_KEY),
    );
    assertRosterIds(
      "legacy-agents.CANONICAL_HARNESS_KEY values",
      [...rosterHarnessKeys, ...obsoleteRoles],
      Object.values(CANONICAL_HARNESS_KEY),
    );
    // LEGACY_AGENT_ALIASES is a PARTIAL map (only agent ids some known legacy
    // harness actually used) — a subset check, not `assertRosterIds`'s full
    // equality: `commit-pr-pilot` has no legacy alias today and that's fine.
    // `legacy-agents.test.ts` owns this invariant with its own fixture-level
    // coverage; here it's enough that no target NAMES an id outside the roster.
    for (const target of Object.values(LEGACY_AGENT_ALIASES)) {
      expect(rosterIds, `LEGACY_AGENT_ALIASES target '${target}' is not on the roster`).toContain(
        target,
      );
    }
    assertRosterIds(
      "recommended.RECOMMENDED_MODELS",
      rosterHarnessKeys,
      Object.keys(RECOMMENDED_MODELS),
    );
    assertRosterIds(
      "recommended.RECOMMENDED_EFFORT",
      rosterHarnessKeys,
      Object.keys(RECOMMENDED_EFFORT),
    );
    assertRosterIds(
      "i18n.blocks.agentsIndex.when (es)",
      ROSTER_INDEXED_AGENT_IDS,
      Object.keys(tc("es").blocks.agentsIndex.when),
    );
    assertRosterIds(
      "i18n.blocks.agentsIndex.when (en)",
      ROSTER_INDEXED_AGENT_IDS,
      Object.keys(tc("en").blocks.agentsIndex.when),
    );
  });

  // Covers: R3
  it("NON_IMPLEMENTER_ROLES pertenece al roster o a los roles integrados de Codex y solo deja fuera orchestrator e implementer", () => {
    const known = new Set([...rosterIds, ...CODEX_BUILTIN_READ_ONLY_ROLES]);
    for (const role of NON_IMPLEMENTER_ROLES) {
      expect(known.has(role), `'${role}' is neither a roster id nor a Codex built-in`).toBe(true);
    }
    expect(rosterIds.filter((id) => !NON_IMPLEMENTER_ROLES.includes(id)).sort()).toEqual([
      "implementer",
      "orchestrator",
    ]);
  });
});
