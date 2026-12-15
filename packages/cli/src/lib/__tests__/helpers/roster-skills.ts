/**
 * The skill ids the harness ships to every repo, as the Rust render plans them
 * (`navori_core::render::harness_plan::{CORE_SKILLS, WORKFLOW_SKILLS}`). Suites that assert a
 * skill is part of the roster read these lists; the Rust test
 * `skill_lists_match_the_test_helper` fails when the two drift.
 */
export const CORE_SKILLS: readonly string[] = [
  "publish",
  "verify-before-done",
  "debug-failure",
  "review-diff",
  "security-invariants",
  "secure-by-design",
  "locate-code",
  "scoped-gate",
];

/** Workflow skills (a subset renders only with an opt-in); see {@link CORE_SKILLS}. */
export const WORKFLOW_SKILLS: readonly string[] = [
  "resolve-ticket",
  "solution-design",
  "spec-bootstrap",
  "dominio",
  "follow-up-prs",
  "quality-attributes",
  "author-skill",
  "plan-simple",
  "plan-advanced",
  "master-plan",
  "context-intake",
];
