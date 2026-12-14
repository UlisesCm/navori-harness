import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { exitOnHelp } from "./script-help.mjs";
import { isMain } from "./is-main.mjs";
import { frozenStepEnv } from "./frozen-ts.mjs";

/**
 * Spec 0062 T10: `bun run test:assets`, the TS tests that stay after the cutover because they read
 * what ships as content (the `packages/core/core-assets` hooks, skills, agents and managed blocks,
 * the plugin assets, the docs and the website copy), the shell bodies of the shipped hooks, and
 * the repo tooling that stays live (scripts/js and the workflows), not the frozen TS commands,
 * engines and libraries. The list is
 * explicit on purpose: a glob would bring the whole TS suite back. Each entry imports from the
 * source tree only the asset readers (`bundled-assets`, `hook-includes`, `harness-assets`, the
 * roster and the skill parsers). Paths are relative to `packages/cli`. The artifact suites run in
 * `check:post-cutover` (`ARTIFACT_SUITES`) and are not repeated here.
 */
export const ASSET_SUITES = [
  "src/__tests__/asset-command-permissions.test.ts",
  "src/__tests__/asset-commands-check.test.ts",
  "src/__tests__/catalog.test.ts",
  "src/__tests__/command-docs-inventory.test.ts",
  "src/__tests__/direction-claude-first.test.ts",
  "src/__tests__/doc-budgets-check.test.ts",
  "src/__tests__/heavy-lock.test.ts",
  "src/__tests__/hook-payload-fields.test.ts",
  "src/__tests__/hook-verdict-replay.test.ts",
  "src/__tests__/landing-inventory.test.ts",
  "src/__tests__/payload-cache.test.ts",
  "src/__tests__/session-hooks-corpus.test.ts",
  "src/commands/__tests__/render-prune-orphans.test.ts",
  "src/engines/shared/__tests__/scoped-gate.test.ts",
  "src/engines/shared/__tests__/skill-security-quality.test.ts",
  "src/lib/__tests__/always-on-delta-wiring.test.ts",
  "src/lib/__tests__/analysis-cascade-wiring.test.ts",
  "src/lib/__tests__/bash-outcome-watch.test.ts",
  "src/lib/__tests__/bundled-assets-freshness.test.ts",
  "src/lib/__tests__/claude-md-read-mandate.test.ts",
  "src/lib/__tests__/closeout-asset.test.ts",
  "src/lib/__tests__/commit-pr-pilot-contract.test.ts",
  "src/lib/__tests__/copy-dest.test.ts",
  "src/lib/__tests__/core-lean.test.ts",
  "src/lib/__tests__/core-package-contract.test.ts",
  "src/lib/__tests__/core-templates.test.ts",
  "src/lib/__tests__/direction-doc.test.ts",
  "src/lib/__tests__/failure-attribution.test.ts",
  "src/lib/__tests__/follow-up-prs-wiring.test.ts",
  "src/lib/__tests__/guard-destructive-timeout.test.ts",
  "src/lib/__tests__/handoff-namespaces.test.ts",
  "src/lib/__tests__/hook-runtime-english.test.ts",
  "src/lib/__tests__/implementer-no-markdown.test.ts",
  "src/lib/__tests__/intake-close-wiring.test.ts",
  "src/lib/__tests__/lifecycle-hooks.test.ts",
  "src/lib/__tests__/memory-ceremony-wiring.test.ts",
  "src/lib/__tests__/no-voseo.test.ts",
  "src/lib/__tests__/pii-egress-guard.test.ts",
  "src/lib/__tests__/r1-lean-close-wiring.test.ts",
  "src/lib/__tests__/receipt-wiring.test.ts",
  "src/lib/__tests__/review-checklist-invariants.test.ts",
  "src/lib/__tests__/search-v2-policy.test.ts",
  "src/lib/__tests__/skills-assets.test.ts",
  "src/lib/__tests__/solutioning-wiring.test.ts",
  "src/lib/__tests__/subagent-no-background.test.ts",
  "src/lib/__tests__/verify-before-done-asset.test.ts",
  "src/lib/__tests__/worktree-reclaim.test.ts",
  "src/lib/assets/__tests__/library-skills.test.ts",
  "src/lib/assets/__tests__/skill-caps.test.ts",
  // The shell bodies of the shipped hooks: they still decide in Codex, for the permanent shell
  // hooks, on platforms without a binary and when the native runtime falls through (R83).
  "src/__tests__/hook-matcher-wiring.test.ts",
  "src/__tests__/hook-registry-behavior.test.ts",
  "src/__tests__/hook-output-contract.test.ts",
  "src/lib/__tests__/hook-user-section-compat.test.ts",
  "src/__tests__/quality-gate-native.test.ts",
  "src/__tests__/session-start-hook.test.ts",
  "src/lib/__tests__/codex-hook-payloads.test.ts",
  "src/lib/__tests__/comment-draft-confirm.test.ts",
  "src/lib/__tests__/gate-exit-contract.test.ts",
  "src/lib/__tests__/gate-hook-signal.test.ts",
  "src/lib/__tests__/general-purpose-confirm.test.ts",
  "src/lib/__tests__/guard-destructive-progress.test.ts",
  "src/lib/__tests__/guard-destructive.test.ts",
  "src/lib/__tests__/guard-search-routing.test.ts",
  "src/lib/__tests__/hook-claims-vs-scripts.test.ts",
  "src/lib/__tests__/managed-drift-watch.test.ts",
  "src/lib/__tests__/pr-publisher-confirm.test.ts",
  "src/lib/__tests__/quality-gate-foreign.test.ts",
  "src/lib/__tests__/quality-gate-hook.test.ts",
  "src/lib/__tests__/quality-gate-worktree-resolve.test.ts",
  "src/lib/__tests__/role-guard.test.ts",
  "src/lib/__tests__/routing-watch.test.ts",
  "src/lib/__tests__/session-start-hook.test.ts",
  "src/lib/__tests__/subagent-stop-handoff.test.ts",
  // Hooks whose shell body is their only runtime (not in crates/ported.json), the shell cases of
  // plan-gate and model-advisor, the evidence capture of routing-watch/bash-outcome-watch and the
  // shipped `_partials`.
  "src/engines/claude/__tests__/master-accept-confirm.test.ts",
  "src/engines/claude/__tests__/master-plan-context.test.ts",
  "src/engines/claude/__tests__/model-advisor.test.ts",
  "src/lib/__tests__/engram-write-guard.test.ts",
  "src/lib/__tests__/expected-capture.test.ts",
  "src/lib/plan/__tests__/plan-gate.test.ts",
  "src/lib/render/__tests__/hook-includes.test.ts",
  // Shipped content read as such: docs, the website copy, agent and asset contracts.
  "src/__tests__/doctrine-contracts.test.ts",
  "src/__tests__/primary-document-locales.test.ts",
  "src/__tests__/website-i18n.test.ts",
  "src/engines/shared/__tests__/retired-plugin-assets.test.ts",
  "src/lib/__tests__/agent-descriptions.test.ts",
  "src/lib/__tests__/agents-assets.test.ts",
  "src/lib/__tests__/branch-base-assets.test.ts",
  "src/lib/__tests__/handoff-wiring.test.ts",
  "src/lib/__tests__/publisher-contract.test.ts",
  // The repo tooling that stays live after the cutover: scripts/js, the workflows and the gates
  // (release, check-pin, cutover:check, manifest, hooks sync, replay and fuzz).
  "src/__tests__/activation-verify.test.ts",
  "src/__tests__/bench-scripts.test.ts",
  "src/__tests__/blame-ignore-check.test.ts",
  "src/__tests__/ci-workflow.test.ts",
  "src/__tests__/cutover-check.test.ts",
  "src/__tests__/deps-sync-check.test.ts",
  "src/__tests__/dist-e2e.test.ts",
  "src/__tests__/dist-launcher.test.ts",
  "src/__tests__/dist-probe.test.ts",
  "src/__tests__/hook-fuzz.test.ts",
  "src/__tests__/hooks-zsh-parity.test.ts",
  "src/__tests__/pre-commit-probe.test.ts",
  "src/__tests__/render-drift-check.test.ts",
  "src/__tests__/repo-config-gate.test.ts",
  "src/__tests__/repo-gate-config.test.ts",
  "src/__tests__/rust-areas.test.ts",
  "src/__tests__/rust-hooks-sync.test.ts",
  "src/__tests__/rust-manifest-check.test.ts",
  "src/__tests__/rust-oracle.test.ts",
  "src/__tests__/rust-sync-age.test.ts",
  "src/__tests__/rust-tarball.test.ts",
  "src/__tests__/scripts-help.test.ts",
  "src/__tests__/toolchain-pins.test.ts",
  "src/lib/diagnose/__tests__/source-classify.test.ts",
  // Left out at the cutover although they test something live: scripts/js, the Vitest setup and
  // the test helpers every run above goes through, a shipped shell partial and plugin assets, and
  // the TS modules the tools-table generators import (plan-tables and tools-tables `--check` in
  // rust.yml).
  "src/__tests__/check-test-preservation.test.ts",
  "src/__tests__/helpers/__tests__/hook-batch.test.ts",
  "src/__tests__/helpers/__tests__/repo-template.test.ts",
  "src/__tests__/hermetic-env.test.ts",
  "src/__tests__/home-isolation.test.ts",
  "src/__tests__/hook-verdict-corpus-homes.test.ts",
  "src/__tests__/temp-lifecycle.integration.test.ts",
  "src/__tests__/temp-lifecycle.test.ts",
  "src/__tests__/vitest-scheduling.test.ts",
  "src/__tests__/vitest-workers.test.ts",
  "src/lib/__tests__/plugin-invariants-contract.test.ts",
  "src/lib/plan/__tests__/classify.test.ts",
  "src/lib/plan/__tests__/expected.test.ts",
  "src/lib/rust-shadow/__tests__/journal.test.ts",
  "src/lib/spec/__tests__/tasks.test.ts",
  "src/lib/workspace/__tests__/dominio.test.ts",
  "src/lib/workspace/__tests__/workspace.test.ts",
  // Suites that ran in no CI list although they pass on the Rust binary and import only what
  // survives: repo tooling, the Rust oracle gates, rendered-asset contracts and the residual
  // asset readers (frontmatter, shell-escape, doc-budgets, skill-meta, bundled-assets).
  "src/__tests__/agents-md-layers.e2e.test.ts",
  "src/__tests__/citty-parse.test.ts",
  "src/__tests__/compact-reporter.test.ts",
  "src/__tests__/coverage-runner.test.ts",
  "src/__tests__/dist-install-local.test.ts",
  "src/__tests__/frozen-ts.test.ts",
  "src/__tests__/legacy-cut-replay.test.ts",
  "src/__tests__/oracle-divergences.test.ts",
  "src/__tests__/run-test-coverage.test.ts",
  "src/__tests__/test-affected.test.ts",
  "src/lib/__tests__/agent-prompt-bytes.test.ts",
  "src/lib/__tests__/cli-version.test.ts",
  "src/lib/__tests__/color-env.test.ts",
  "src/lib/__tests__/conditioned-asset-parity.test.ts",
  "src/lib/__tests__/global-layer-removed.test.ts",
  "src/lib/__tests__/handoff-contract.test.ts",
  "src/lib/__tests__/mine-topic-keys.test.ts",
  "src/lib/__tests__/no-nul-bytes.test.ts",
  "src/lib/__tests__/pr-target-render.test.ts",
  "src/lib/__tests__/shells.test.ts",
  "src/lib/assets/__tests__/doc-budgets-context-delivery.test.ts",
  "src/lib/assets/__tests__/local-skill-path.test.ts",
  "src/lib/assets/__tests__/skill-trigger.test.ts",
  "src/lib/diagnose/__tests__/host-contracts.test.ts",
  "src/lib/gate/__tests__/summary.test.ts",
  "src/lib/primitives/__tests__/shell-escape.test.ts",
  "src/lib/render/__tests__/frontmatter.test.ts",
];

/**
 * Suites that seed files inside the real `packages/core/core-assets` roots (on purpose: they test
 * the production sweep). They run after ASSET_SUITES, alone, so no suite scanning those roots in
 * parallel reads a half-seeded fixture.
 */
export const SERIAL_ASSET_SUITES = ["src/lib/assets/__tests__/retired-names.test.ts"];

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

const USAGE =
  "usage: node scripts/js/asset-suites.mjs\n  Runs the asset and docs test suites of packages/cli with vitest (no coverage).\n  -h, --help  print this text and exit";

if (isMain(import.meta.url)) {
  exitOnHelp(process.argv.slice(2), USAGE);
  const cwd = join(REPO_ROOT, "packages", "cli");
  // hooks-zsh-parity links the frozen TS CLI only if it exists, so a missing tree must fail here.
  let frozenEnv;
  try {
    frozenEnv = frozenStepEnv();
  } catch (err) {
    process.stderr.write(`frozen-ts: ${err instanceof Error ? err.message : String(err)}\n`);
    process.exit(1);
  }
  const env = { ...process.env, ...frozenEnv };
  const run = (suites) => spawnSync("bun", ["run", "vitest", "run", ...suites], { cwd, env, stdio: "inherit" }).status ?? 1;
  const parallel = run(ASSET_SUITES);
  const serial = run(SERIAL_ASSET_SUITES);
  process.exitCode = parallel !== 0 ? parallel : serial;
}
