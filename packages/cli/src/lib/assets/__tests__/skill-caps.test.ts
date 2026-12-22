import { describe, it, expect } from "vitest";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import {
  parseSkillFrontmatter,
  countWords,
  skillWordCap,
  hasTrigger,
  skillListingChars,
  SKILL_TYPE_CAPS,
  SKILL_LISTING_CHAR_CAP,
} from "../../../__tests__/helpers/skill-meta.ts";
import { splitFrontmatter } from "../../../__tests__/helpers/frontmatter.ts";

/**
 * Spec 0003 §3.2.1 — every bundled SKILL.md must declare a recognized `type`
 * and stay within its word cap (or carry an explicit `maxWords` override).
 * Guards against a skill silently ballooning and spending tokens on every load.
 *
 * The cap is measured over the MANAGED body only — the zone navori owns and
 * regenerates. Everything past the `<!-- navori:user-section -->` sentinel is
 * the repo's own domain (#323): a scaffold navori writes once and the team then
 * fills with knowledge navori can't derive. Charging that to navori's budget
 * would mean a skill gets less room the more useful the repo makes it.
 */

const here = dirname(fileURLToPath(import.meta.url));
const cliRoot = resolve(here, "..", "..", "..", ".."); // packages/cli
const coreAssets = resolve(cliRoot, "..", "core", "core-assets");
const pluginsDir = resolve(cliRoot, "..", "plugins");

function mdFilesIn(dir: string): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((f) => f.endsWith(".md"))
    .map((f) => resolve(dir, f));
}

function subdirs(dir: string): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { withFileTypes: true })
    .filter((e) => e.isDirectory())
    .map((e) => resolve(dir, e.name));
}

function collectSkillFiles(): string[] {
  const files = [
    ...mdFilesIn(resolve(coreAssets, "skills")),
    ...mdFilesIn(resolve(coreAssets, "lib-skills")),
  ];
  for (const preset of subdirs(resolve(coreAssets, "presets"))) {
    files.push(...mdFilesIn(resolve(preset, "skills")));
  }
  for (const plugin of subdirs(pluginsDir)) {
    files.push(...mdFilesIn(resolve(plugin, "skills")));
  }
  return files.sort();
}

const files = collectSkillFiles();

/** The text before the first html user-section sentinel, after the frontmatter: what the render keeps as managed. */
function managedBodyOf(raw: string): string {
  const { body } = splitFrontmatter(raw);
  const at = body.indexOf("<!-- navori:user-section -->");
  return (at < 0 ? body : body.slice(0, at)).trim();
}

describe("skill output discipline (spec 0003 §3.2.1)", () => {
  it("finds the bundled skills", () => {
    expect(files.length).toBeGreaterThan(0);
  });

  it.each(files.map((f) => [f.split("/").slice(-1)[0]!, f] as const))(
    "%s declares a valid type and respects its word cap",
    (_name, file) => {
      const raw = readFileSync(file, "utf-8");
      const { meta } = parseSkillFrontmatter(raw);
      expect(
        meta.type,
        `${file} must declare a valid 'type' (${Object.keys(SKILL_TYPE_CAPS).join("|")})`,
      ).not.toBeNull();

      const cap = skillWordCap(meta)!;
      // Same split the render applies, so the cap measures exactly what navori
      // materializes as managed — the user-section scaffold isn't navori's spend.
      const words = countWords(managedBodyOf(raw));
      expect(
        words <= cap,
        `${file}: ${words} words exceeds cap ${cap} (type=${meta.type}${
          meta.maxWords ? `, maxWords=${meta.maxWords}` : ""
        }) — tighten the skill or add an explicit maxWords override`,
      ).toBe(true);
    },
  );

  // The render splits an asset at the FIRST user-section sentinel. A second one
  // (e.g. the sentinel quoted as an example in prose) cuts the managed block
  // mid-file and drops the rest into the user zone, where it never re-renders.
  it.each(files.map((f) => [f.split("/").slice(-1)[0]!, f] as const))(
    "%s carries the user-section sentinel at most once",
    (_name, file) => {
      const raw = readFileSync(file, "utf-8");
      const count = raw.split("<!-- navori:user-section -->").length - 1;
      expect(count, `${file}: user-section sentinel appears ${count} times`).toBeLessThanOrEqual(1);
    },
  );

  // Spec 0003 §3.2.2 — descriptions must carry an activation trigger so the
  // skill loads on-demand, not always-on.
  it.each(files.map((f) => [f.split("/").slice(-1)[0]!, f] as const))(
    "%s has an activation trigger in its description",
    (_name, file) => {
      const { meta } = parseSkillFrontmatter(readFileSync(file, "utf-8"));
      expect(meta.description, `${file} is missing a description`).not.toBeNull();
      expect(
        hasTrigger(meta.description),
        `${file}: description has no activation trigger (e.g. "Aplica al…", "Usar cuando…", "Use when…") — needed for on-demand loading`,
      ).toBe(true);
    },
  );

  // #823 — Claude Code's skill listing truncates past this many chars of
  // `description` + `when_to_use` combined (https://code.claude.com/docs/en/skills).
  it.each(files.map((f) => [f.split("/").slice(-1)[0]!, f] as const))(
    `%s stays within the ${SKILL_LISTING_CHAR_CAP}-char skill listing cap`,
    (_name, file) => {
      const { meta } = parseSkillFrontmatter(readFileSync(file, "utf-8"));
      const chars = skillListingChars(meta);
      expect(
        chars <= SKILL_LISTING_CHAR_CAP,
        `${file}: description+when_to_use is ${chars} chars, exceeds the ${SKILL_LISTING_CHAR_CAP}-char listing cap — Claude Code truncates the rest`,
      ).toBe(true);
    },
  );
});
