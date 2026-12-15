import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";
import { minimalConfig, renderHarness } from "../../__tests__/helpers/rust-render.ts";
import { conditioned } from "./helpers/conditioned-asset.ts";

// The content guards read assets through `conditioned()`, a test-only resolver of the
// `navori:if` markers. This suite keeps it honest against the shipped renderer: every asset
// with markers, resolved by `conditioned()`, must appear line by line in what `navori-rust
// render` writes for the same harness flags.

const ASSETS = join(import.meta.dirname, "../../../../core/core-assets");

function filesUnder(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) filesUnder(path, out);
    else out.push(path);
  }
  return out;
}

const CONDITIONED_ASSETS = filesUnder(ASSETS)
  .filter((path) => readFileSync(path, "utf-8").includes("<!-- navori:if"))
  .map((path) => relative(ASSETS, path))
  .sort();

/** Assets the Rust render never installs (retired), so there is nothing to compare. */
const RETIRED = new Set(["agents/publisher.md"]);

/** Assets installed only when a harness flag is on. */
const INSTALLED_WHEN: Record<string, string> = {
  "managed/planificacion.md": "planTiers",
  "skills/plan-simple.md": "planTiers",
  "agents/scribe.md": "scribeOwnsMarkdown",
};

const FLAG_COMBOS: Record<string, boolean>[] = [
  {},
  { scribeOwnsMarkdown: true },
  { planTiers: true, masterPlan: true },
  { sessionState: false, auditor: false, scout: false },
  { scribeOwnsMarkdown: true, planTiers: true, authoring: true, codexIntegration: true },
];

/**
 * The body lines a render must keep, in order: no frontmatter (the render merges it), no blank
 * lines, no placeholders (interpolated) and no navori markers (the render wraps the body in its
 * own managed block and user section).
 */
function bodyLines(text: string): string[] {
  return text
    .replace(/^---\n[\s\S]*?\n---\n/, "")
    .split("\n")
    .filter(
      (line) =>
        line.trim() !== "" &&
        !line.includes("{{") &&
        !line.includes("<!-- navori:") &&
        !line.includes("<!-- /navori:"),
    );
}

/** How many of `want` appear in `got` as an ordered subsequence of whole lines. */
function matchedInOrder(want: string[], got: string[]): number {
  let i = 0;
  for (const line of got) if (i < want.length && line === want[i]) i++;
  return i;
}

describe("conditioned() agrees with the navori-rust render", () => {
  it("finds the conditioned assets", () => {
    expect(CONDITIONED_ASSETS.length).toBeGreaterThanOrEqual(19);
  });

  it.each(FLAG_COMBOS.map((harness) => [JSON.stringify(harness), harness] as const))(
    "harness %s",
    (_label, harness) => {
      const rendered = renderHarness(
        minimalConfig({ harness, autonomy: { mode: "orchestrated" } }),
      );
      const outputs = filesUnder(rendered.cwd)
        .filter((path) => path.endsWith(".md") && !path.includes("/.git/"))
        .map((path) => readFileSync(path, "utf-8").split("\n"));

      const mismatches: string[] = [];
      for (const asset of CONDITIONED_ASSETS) {
        if (RETIRED.has(asset)) continue;
        const flag = INSTALLED_WHEN[asset];
        const want = bodyLines(conditioned(readFileSync(join(ASSETS, asset), "utf-8"), harness));
        const best = Math.max(...outputs.map((got) => matchedInOrder(want, got)));
        if (flag !== undefined && harness[flag] !== true) {
          if (best === want.length) mismatches.push(`${asset}: rendered while ${flag} is off`);
          continue;
        }
        if (best !== want.length) {
          mismatches.push(
            `${asset}: ${best}/${want.length}, first missing ${JSON.stringify(want[best])}`,
          );
        }
      }
      expect(mismatches).toEqual([]);
    },
  );
});
