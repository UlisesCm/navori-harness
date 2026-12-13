import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const workflow = readFileSync(
  join(import.meta.dirname, "../../../../.github/workflows/ci.yml"),
  "utf8",
);

/** Text of one top-level job: from `  <name>:` to the next two-space key. No YAML dependency exists. */
function job(name: string): string {
  const lines = workflow.split("\n");
  const start = lines.findIndex((l) => l === `  ${name}:`);
  expect(start).toBeGreaterThanOrEqual(0);
  const rest = lines.slice(start + 1);
  const end = rest.findIndex((l) => /^ {2}[\w-]+:/.test(l));
  return rest.slice(0, end === -1 ? undefined : end).join("\n");
}

/** Lets only the `full` label start the tests on a `labeled` event (#1551). */
const LABEL_FILTER = "github.event.action != 'labeled' || github.event.label.name == 'full'";

const stepRuns = (body: string): string[] =>
  [...body.matchAll(/^ {8}run: (.+)$/gm)].map((m) => (m[1] as string).trim());

describe("ci workflow", () => {
  // Covers: R18 R23
  it("quality corre hacia dev y main y compila una vez", () => {
    // A skipped `checks` would pass a required check (#1562): it runs always and is green only
    // when every job it needs succeeded; those jobs have no branch or label filter.
    const required = job("checks");
    expect(required).toMatch(/^ {4}if: always\(\)$/m);
    expect(required).toMatch(/^ {4}needs: \[gate, rust-tests\]$/m);
    expect(required).toContain("RESULTS: ${{ join(needs.*.result, ' ') }}");
    expect(required).toContain('[ "$result" = success ] || exit 1');
    for (const name of ["gate", "rust-tests"]) expect(job(name)).not.toMatch(/^ {4}if:/m);
    const checks = job("gate");
    const runs = stepRuns(checks);
    expect(runs.filter((r) => /ensure-dist|\bbuild\b/.test(r) && !r.includes("website"))).toEqual([
      "bun run ensure-dist",
    ]);
    expect(runs.indexOf("bun run ensure-dist")).toBeLessThan(runs.indexOf("bun run check:render"));
    expect(checks).not.toContain("test:coverage");
    expect(checks).toContain("check:tests-preserved");
    // A PR to dev compares against the event's base SHA, not the live tip of origin/dev (#1566).
    expect(checks).toContain(
      "PR_BASE_SHA: ${{ github.base_ref == 'dev' && github.event.pull_request.base.sha || '' }}",
    );
    expect(checks).toContain('bun run check:tests-preserved ${PR_BASE_SHA:+--base "$PR_BASE_SHA"}');
    expect(checks).toContain("check:assets:ci");
    expect(checks).toContain("@navori/website build");
    expect(job("semgrep")).toContain("base_ref == 'main'");
  });

  // Covers: R23 R24 R25
  it("checks corre el gate Rust y deja la suite TS a asset-suites (C1, C2, C3)", () => {
    // C1: `checks` needs `gate` (the post-cutover gate minus cargo test) and `rust-tests` (the
    // cargo tests, every nextest partition), so the required status runs the whole Rust gate.
    const checks = job("gate");
    const runs = stepRuns(checks);
    expect(checks).toContain("- run: rustup show active-toolchain");
    expect(checks).toContain("hashFiles('rust-toolchain.toml', 'Cargo.lock')");
    expect(runs).toContain("bun run check:post-cutover");
    expect(runs.indexOf("bun run ensure-dist")).toBeLessThan(
      runs.indexOf("bun run check:post-cutover"),
    );
    const tests = job("rust-tests");
    expect(tests).toContain("partition: [1, 2, 3]");
    expect(tests).toContain("- run: rustup show active-toolchain");
    expect(tests).toContain(
      "run: cargo nextest run --workspace --exclude navori-oracle-tests --locked --no-fail-fast --partition hash:${{ matrix.partition }}/3",
    );
    expect(tests).toContain("fail-fast: false");
    // C3: neither the TS lint/typecheck nor the bundle size of the frozen TS gate `dev` any more.
    for (const body of [job("checks"), checks, tests])
      expect(body).not.toMatch(/\b(?:lint|typecheck|check:size)\b/);
    // C2: the Node floor job stays.
    expect(job("node-floor")).toContain("smoke-node-floor.mjs");
    const assets = job("asset-suites");
    expect(assets).toContain(LABEL_FILTER);
    expect(stepRuns(assets)).toContain("bun run test:assets");
    for (const removed of ["plan", "test", "test-merge", "affected"]) {
      expect(workflow).not.toMatch(new RegExp(`^ {2}${removed}:$`, "m"));
    }
  });

  // Covers: R22
  it("ningún workflow publica, arma ni ensaya navori-legacy; el oráculo sigue trayendo su commit", () => {
    const workflows = join(import.meta.dirname, "../../../../.github/workflows");
    expect(workflow).not.toMatch(/^ {2}legacy-pin:$/m);
    for (const name of ["ci.yml", "rust-release.yml", "rust.yml"]) {
      expect(readFileSync(join(workflows, name), "utf8")).not.toMatch(
        /navori-legacy|dist-legacy|check-pin|^ {2}legacy(?:-cutover|-smoke)?:$/m,
      );
    }
    // ci.yml has no `paths:` filter, so every PR runs its jobs.
    expect(workflow).not.toMatch(/^\s+paths:/m);
    // The shallow jobs that build the frozen TS fetch the pinned commit themselves (ensureCommit),
    // so none of them depends on `fetch-depth: 0` or on the oracle-ref tag existing.
    expect(
      readFileSync(join(import.meta.dirname, "../../../../scripts/js/frozen-ts.mjs"), "utf8"),
    ).toContain('"fetch", "--no-tags", "--depth=1", "origin", commit');
  });

  it("a full label added after opening starts the suite and other labels only repeat checks (#1551, #1562)", () => {
    // Listing `types` replaces the defaults, so all three must stay next to `labeled`.
    expect(workflow).toContain("types: [opened, synchronize, reopened, labeled]");
    for (const name of ["asset-suites", "semgrep"]) {
      expect(job(name)).toContain(LABEL_FILTER);
    }
    // A run for another label repeats only `checks`; its own group keeps it from cancelling the real run.
    expect(workflow).toContain(
      "github.event.action == 'labeled' && github.event.label.name != 'full' && format('-{0}', github.run_id)",
    );
    expect(workflow).toContain("cancel-in-progress: true");
  });
});
