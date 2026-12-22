/**
 * Skill output discipline — spec 0003 §3.2.1.
 *
 * Every generated SKILL.md declares a `type` under frontmatter's `metadata:`
 * map (#810 — `type`/`maxWords`/`maxWordsComposed` are navori's own fields,
 * not part of the host's documented SKILL.md contract, so they nest under the
 * map the host reserves for tool-owned data instead of risking a silent
 * collision with a future top-level field of the same name). Each type
 * carries a word cap on its body so skills stay lean (tokens are spent every
 * time a skill is loaded). A skill may raise its cap with an explicit
 * `maxWords` override when the length is justified — the override is loud,
 * not silent.
 *
 * Test tooling for the skill asset suites (`skill-caps`, `skills-assets`).
 */

import { countWords } from "../../../scripts/doc-budgets.ts";
import { getFrontmatterField, getFrontmatterMapField, splitFrontmatter } from "./frontmatter.ts";

export { countWords };

export const SKILL_TYPE_CAPS = {
  /** Dictates how the agent behaves (e.g. tdd-workflow). Keep it tight. */
  behavior: 200,
  /** Documents a pattern/stack (e.g. mantine-patterns). */
  reference: 500,
  /** Wraps an external tool (e.g. bun-runtime). */
  tool: 300,
} as const;

export type SkillType = keyof typeof SKILL_TYPE_CAPS;

export interface SkillMeta {
  name: string | null;
  description: string | null;
  /**
   * Claude Code's optional `when_to_use` field — none of navori's bundled
   * skills set it (#823), but the host concatenates it to `description` for
   * the listing shown to the model, so the length cap below has to cover it
   * too, not just what navori happens to emit today.
   */
  whenToUse: string | null;
  /** Declared `type`, or null when absent/unrecognized. */
  type: SkillType | null;
  /** Explicit cap override from frontmatter, or null. */
  maxWords: number | null;
  /**
   * Ceiling for the COMPOSED file — the `SKILL.md` the agent actually loads,
   * with every plugin extension appended and the project's values already
   * interpolated (#683).
   *
   * A separate number from `maxWords` because they answer different questions.
   * `maxWords` is the budget of the asset's AUTHOR: `locate-code` argues
   * its 600 in a comment citing spec 0020 R4, and that reasoning should not
   * evaporate because a plugin appended a rung. This one is what the SESSION
   * pays, and it is the only number that describes what gets loaded.
   *
   * Null when the skill is never extended — there the composed file is the
   * asset, so `maxWords` already measures the right artifact.
   */
  maxWordsComposed: number | null;
}

/** Split a SKILL.md into its frontmatter metadata and its body. */
export function parseSkillFrontmatter(raw: string): { meta: SkillMeta; body: string } {
  const { frontmatter, body } = splitFrontmatter(raw);
  const get = (key: string): string | null => getFrontmatterField(frontmatter, key);
  // navori's own fields nest under the host's `metadata:` map (#810) rather
  // than living top-level.
  const getMeta = (key: string): string | null =>
    getFrontmatterMapField(frontmatter, "metadata", key);

  const typeRaw = getMeta("type");
  const type = typeRaw && typeRaw in SKILL_TYPE_CAPS ? (typeRaw as SkillType) : null;
  const maxRaw = getMeta("maxWords");
  const maxWords = maxRaw && /^\d+$/.test(maxRaw) ? Number(maxRaw) : null;
  const composedRaw = getMeta("maxWordsComposed");
  const maxWordsComposed = composedRaw && /^\d+$/.test(composedRaw) ? Number(composedRaw) : null;

  return {
    meta: {
      name: get("name"),
      description: get("description"),
      whenToUse: get("when_to_use"),
      type,
      maxWords,
      maxWordsComposed,
    },
    body,
  };
}

/**
 * Claude Code's official skill listing truncates past this many characters of
 * `description` (+ `when_to_use`, when set) — see
 * https://code.claude.com/docs/en/skills. A skill over the cap doesn't error;
 * it silently loses its tail from the model's context, which is worse than an
 * error because nothing signals it happened.
 */
export const SKILL_LISTING_CHAR_CAP = 1536;

/** Combined length of `description` + `when_to_use`, the two fields Claude Code
 * concatenates for the skill listing shown to the model. */
export function skillListingChars(meta: SkillMeta): number {
  return (meta.description?.length ?? 0) + (meta.whenToUse?.length ?? 0);
}

/**
 * Resolve the effective word cap for a skill: the explicit `maxWords` override
 * wins, else the per-type default. Returns null when no type is declared (the
 * caller treats that as a violation — every skill must declare a type).
 */
/**
 * The cap the RENDERED file answers to.
 *
 * Falls back to the asset's own cap, which is the right answer for a skill no
 * plugin extends: there the composed file IS the asset. The fallback is what
 * keeps this check covering every skill instead of only the ones someone
 * remembered to annotate.
 */
export function skillComposedCap(meta: SkillMeta): number | null {
  return meta.maxWordsComposed ?? skillWordCap(meta);
}

export function skillWordCap(meta: SkillMeta): number | null {
  if (meta.maxWords !== null) return meta.maxWords;
  if (meta.type !== null) return SKILL_TYPE_CAPS[meta.type];
  return null;
}

/**
 * Spec 0003 §3.2.2 — a skill `description` must carry an explicit activation
 * trigger so Claude Code can load it on-demand instead of always-on. We accept
 * the natural trigger verbs in both locales (es/en); the harness language is
 * Spanish so "Aplica … / cuando / antes de" are the common forms.
 */
const TRIGGER_RE = /\b(aplica|us[aá]r?|use\s+(when|this)|para cuando|cuando|antes de)\b/i;

export function hasTrigger(description: string | null): boolean {
  return description !== null && TRIGGER_RE.test(description);
}
