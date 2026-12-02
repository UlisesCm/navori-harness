import { lstatSync, readFileSync, readdirSync, rmdirSync } from "node:fs";
import { join } from "node:path";
import { readCliVersion } from "./bundled-assets.ts";
import { parseFrontmatterFields, splitFrontmatter } from "./frontmatter.ts";
import { readNavoriOwnership } from "../primitives/json-ownership.ts";
import { isDowngrade } from "../primitives/semver.ts";
import { stripNativeSignature } from "./native-hook.ts";
import type { NavoriConfig } from "../config/config.ts";
import { isSeededZone, normalizeZone, scaffoldKindOf } from "./scaffold.ts";
import {
  computeManagedHash,
  extractManagedContent,
  locateManagedBlocks,
  readMarkerAttrs,
  type CommentStyle,
} from "./marker.ts";

/** Read once per process, like the `CORE_META` constant this criterion was
 *  extracted from: `readCliVersion()` re-reads package.json on every call and a
 *  prune asks the question once per file. */
const CLI_VERSION = readCliVersion();

/**
 * `requirePristine.expected` is the unit as navori renders it fresh; see
 * `hasUserWrittenText`.
 */
export interface PristineOpts {
  requirePristine?: {
    expected: string;
    /**
     * Rewrites the on-disk content before it is compared with `expected` (spec
     * 0043 R3). A copy rendered by an older navori lacks the frontmatter keys the
     * asset gained since (`type:`, `maxWords:`); re-rendering it with the current
     * asset refreshes those keys and keeps the user's, so only what the user
     * wrote still counts as a difference.
     */
    normalize?: (onDisk: string) => string;
  };
}

/**
 * THE authorship test: may navori delete this file?
 *
 * SINGLE SOURCE OF TRUTH for every delete path in the product. It answers
 * "did navori write this?" from the file's own content — the managed marker
 * plus a `version=` that is not ahead of this CLI — never from a static list of
 * paths an engine is *known* to use.
 *
 * It lives here because the product had THREE delete paths with three different
 * criteria. `commitWrites` (engines/shared/execute-plan.ts) demanded the marker
 * before removing a stale skill; `render --prune` deleted whatever a hardcoded
 * per-engine path map said, recursively, sight unseen — taking a hand-written
 * `AGENTS.md`, a user's `.cursor/` rules and their `mcp.json` with it, in an
 * operation `doctor` actively recommends (#496); and the Claude engine's skill
 * prunes (engines/claude/index.ts §8.6–8.8) checked the marker id but NOT the
 * version, so they deleted a file a newer navori wrote. Separate patches would
 * not have stopped a fourth one from appearing — one criterion, one function,
 * and `removal-parity.test.ts`, which fails when a caller stops using it or a
 * new delete path shows up unaccounted for, does.
 *
 * `markerId` narrows the question from "does navori own this file?" to "does
 * navori own it *as that block*", which is what the Claude skill prunes need:
 * they delete `<id>.md` only because navori stamped `<id>` into it, and a
 * user's hand-written skill of the same name must survive. Without it, any
 * managed marker in the file makes it navori's — the rule the orphan scans and
 * the prune already run on.
 *
 * The version guard is not decoration: a file a NEWER navori wrote is not ours
 * to delete (same anti-rollback rule render applies to managed blocks, #79).
 */
export function isRemovableNavoriFile(
  path: string,
  markerId?: string,
  opts?: PristineOpts,
): boolean {
  // `requirePristine` (spec 0039 D3, R5) is for retiring a unit the host now
  // ships natively: the file goes only if its hash verifies AND nothing the user
  // wrote sits outside the block. It adds NO delete path — same criterion, narrower.
  return (
    navoriAuthorship(
      path,
      markerId,
      opts?.requirePristine
        ? { verifyHash: true, requirePristine: opts.requirePristine }
        : undefined,
    ) === "ours"
  );
}

/**
 * Who wrote this file, as far as navori can tell from its bytes.
 *
 * `ours` is the only deletable verdict; the other two are kept apart because
 * they are DIFFERENT ANSWERS and the run says which one it gave. `foreign` means
 * "we read it and nothing in it says navori wrote it"; `newer` means "navori
 * wrote it — a newer one than this CLI — so it is not ours to roll back" (#79).
 * Collapsing the two is how the prune came to report a file navori had generated
 * whole under "left untouched what navori did not write" (#538).
 */
export function navoriAuthorship(
  path: string,
  markerId?: string,
  opts?: { verifyHash?: boolean; requirePristine?: PristineOpts["requirePristine"] },
): NavoriAuthorship {
  let stats;
  try {
    // `lstat`, never `stat`/`existsSync`: both resolve the link, so a symlink
    // would be judged by its TARGET's bytes — answering "did navori write the
    // file over there?" to the question "may navori delete this path?". A link
    // is the user's whatever it points at, so it is never navori's to remove.
    stats = lstatSync(path, { throwIfNoEntry: false });
  } catch {
    return "foreign";
  }
  if (!stats?.isFile()) return "foreign";
  let content: string;
  try {
    content = readFileSync(path, "utf-8");
  } catch {
    return "foreign";
  }
  const writer = writerVersion(content, markerId);
  if (writer === null) return "foreign";
  if (isDowngrade(writer, CLI_VERSION)) return "newer";
  if (opts?.verifyHash && content.includes("navori:managed")) {
    const style: CommentStyle = content.includes("# navori:managed start") ? "shell" : "html";
    // Opt-in narrowing (`verifyHash`): a block whose stored hash no longer matches
    // its body was edited by hand. Off by default because legacy/hand-built
    // markers carry placeholder hashes (`hash="x"`, `deadbeef`) that every other
    // delete path has always treated as ours. Surroundings (header, shebang,
    // frontmatter) and blocks without a stored hash are never judged here.
    for (const block of locateManagedBlocks(content, style)) {
      if (markerId !== undefined && block.id !== markerId) continue;
      const stored = readMarkerAttrs(content, block.id, style)?.existingHash;
      const body = extractManagedContent(content, block.id, style);
      if (stored && body !== null && computeManagedHash(body) !== stored) return "modified";
    }
  }
  if (opts?.requirePristine) {
    const { expected, normalize } = opts.requirePristine;
    if (hasUserWrittenText(normalize ? normalize(content) : content, expected)) return "modified";
  }
  return "ours";
}

const BLOCK_TOKEN = "@@navori-block@@";

/** Frontmatter fields and the text around the managed blocks, both normalized for comparison. */
function outsideTheBlocks(content: string): { fields: string; text: string } {
  const style: CommentStyle = content.includes("# navori:managed start") ? "shell" : "html";
  const { frontmatter, body } = splitFrontmatter(content);
  let text = body;
  for (const block of [...locateManagedBlocks(body, style)].sort(
    (a, b) => b.openStart - a.openStart,
  )) {
    text = `${text.slice(0, block.openStart)}\n${BLOCK_TOKEN}\n${text.slice(block.closeEnd)}`;
  }
  const fields = parseFrontmatterFields(frontmatter);
  // `mcp__*` entries in `tools` are granted per repo by a plugin pass after the
  // asset is rendered (`withAgentMcpTools`), so they are navori's, not the user's.
  if (fields.tools !== undefined) {
    fields.tools = fields.tools
      .split(",")
      .map((t) => t.trim())
      .filter((t) => !t.startsWith("mcp__"))
      .join(", ");
  }
  return {
    fields: JSON.stringify(Object.entries(fields).sort(([a], [b]) => a.localeCompare(b))),
    text: text
      .split("\n")
      .map((line) => line.trimEnd())
      .filter((line, i, all) => line !== "" || (i > 0 && all[i - 1] !== ""))
      .join("\n")
      .replace(new RegExp(`(\\n*${BLOCK_TOKEN}\\n*)+`, "g"), `\n${BLOCK_TOKEN}\n`)
      .trim(),
  };
}

/**
 * True when `content` differs from `expected` anywhere OUTSIDE its managed
 * blocks: a frontmatter key or value, or any line around the blocks. `expected`
 * is what navori itself renders for the unit (a fresh `renderManagedFile`), so
 * the frontmatter, shebang and empty user-section scaffold it writes compare
 * equal and everything else — including a heading or comment the user added —
 * does not. Block bodies are not compared here: the hash check does that.
 *
 * A native hook copy (spec 0057 D8) opens with navori's integrity signature, a line outside
 * every block that a fresh render never has: it is navori's, not the user's, so it is dropped
 * before comparing. Its wrapper lives inside the block, where the hash check covers it.
 */
function hasUserWrittenText(content: string, expected: string): boolean {
  const actual = outsideTheBlocks(stripNativeSignature(content));
  const wanted = outsideTheBlocks(expected);
  return actual.fields !== wanted.fields || actual.text !== wanted.text;
}

/** What cutting a file's managed blocks yields. */
export type StripResult =
  /** No navori marker at all (generated JSON): nothing to cut, the file is navori's whole. */
  | { kind: "none" }
  /** A marker is present but the blocks cannot be paired cleanly (orphan open or close,
   *  overlapping blocks, a marker left after the cut): never cut, the file is kept whole. */
  | { kind: "malformed" }
  | { kind: "ok"; stripped: string };

/**
 * `content` of the file at `rel` with every managed block (plus the newline after
 * it, LF or CRLF) cut out and everything else kept byte-for-byte. The marker
 * syntax comes from the file kind (`scaffoldKindOf`), never from its bytes.
 *
 * Anything that does not pair cleanly is `malformed` rather than cut: widening the
 * cut across an unclosed or duplicated marker would swallow the user's text, and
 * leaving a marker behind means the file is not really stripped.
 */
export function stripManagedBlocks(rel: string, signed: string): StripResult {
  // The native signature is navori's too, outside every block: cut it with them.
  const content = stripNativeSignature(signed);
  if (!/navori:managed(?!-)/.test(content)) return { kind: "none" };
  const style = scaffoldKindOf(rel).style;
  // An extension no engine writes markers into: never cut, the file stays whole.
  if (style === null) return { kind: "malformed" };
  const blocks = [...locateManagedBlocks(content, style)].sort((a, b) => a.openStart - b.openStart);
  if (blocks.length === 0) return { kind: "malformed" };
  for (let i = 1; i < blocks.length; i++) {
    if (blocks[i]!.openStart < blocks[i - 1]!.closeEnd) return { kind: "malformed" };
  }
  let stripped = content;
  for (const block of blocks.reverse()) {
    let end = block.closeEnd;
    if (content.startsWith("\r\n", end)) end += 2;
    else if (content[end] === "\n") end += 1;
    stripped = stripped.slice(0, block.openStart) + stripped.slice(end);
  }
  return /navori:managed(?!-)/.test(stripped) ? { kind: "malformed" } : { kind: "ok", stripped };
}

/**
 * True when something other than navori's own scaffold sits in `stripped` (the
 * file with its blocks cut): any non-blank line that is not a seeded line OF THIS
 * FILE KIND, the leading frontmatter where its writer seeds it, or (hooks, skills,
 * agents) an extension zone that is EXACTLY one the bundled assets seed — a comment
 * of the user's there, or an edit inside the seeded one, keeps the file.
 * Conservative on purpose — an unrecognised line counts as the user's,
 * because the cost of the opposite mistake is a deleted file of theirs (#1604)
 * while this one only leaves a block-free file behind.
 */
function hasUserTextOutside(rel: string, stripped: string, config: NavoriConfig): boolean {
  const kind = scaffoldKindOf(rel);
  let body = kind.frontmatter ? splitFrontmatter(stripped).body : stripped;
  if (kind.seededZone) {
    if (kind.shebang) body = body.replace(/^\s*#![^\n]*\n?/, "");
    const text = normalizeZone(body);
    return text !== "" && !isSeededZone(kind.seededZone, text, config);
  }
  return body.split("\n").some((line) => {
    const t = line.trim();
    return t !== "" && !kind.lines.has(t);
  });
}

/**
 * What a retire path does with a file whose authorship came back `ours` (#1610): delete it
 * (nothing but navori's blocks and scaffold), cut the managed blocks and keep the rest (the
 * user wrote text outside them), or keep it whole (the blocks cannot be paired safely).
 */
export type RetireDecision =
  | { kind: "remove" }
  | { kind: "strip"; content: string }
  | { kind: "keep" };

/**
 * The one criterion every retire path shares for an `ours` file (#1604, #1610): `content` is
 * what is on disk at `rel`. Never a copy per route: the native twin is `retire_decision`.
 */
export function retireDecision(rel: string, content: string, config: NavoriConfig): RetireDecision {
  const cut = stripManagedBlocks(rel, content);
  if (cut.kind === "malformed") return { kind: "keep" };
  if (cut.kind === "ok" && hasUserTextOutside(rel, cut.stripped, config)) {
    return { kind: "strip", content: cut.stripped };
  }
  return { kind: "remove" };
}

/** The warning every retire route reports a strip with; the native twin is `stripped_warning`. */
export function strippedWarning(rel: string): string {
  return `stripped ${rel} — navori blocks removed, text outside them kept`;
}

/** The three answers `navoriAuthorship` can give. Only `ours` may be deleted. */
export type NavoriAuthorship = "ours" | "newer" | "foreign" | "modified";

/**
 * The navori release that wrote this content, or null when nothing in it claims
 * navori did — read from whichever of the TWO notations the file can carry.
 *
 * 1. The comment marker, in every format that has comments. `markerId` narrows
 *    the read to that block's opening tag; without one, any managed marker in
 *    the file answers for it.
 * 2. The `$navori` key, for the JSON files navori generates whole. JSON has no
 *    comments, so notation 1 can never appear in one — which left EVERY
 *    generated JSON permanently unauthored: `.claude/settings.json` survived the
 *    prune of a disabled `claude` engine, reported as a file navori had not
 *    written, with its hooks pointing at the scripts the same prune had just
 *    deleted (#538).
 *
 * A caller that named a `markerId` is asking "does navori own this file AS that
 * block", and a JSON file has no blocks — so notation 2 is not offered there,
 * rather than pretending the id matched.
 *
 * Still authorship BY CONTENT, never by path: no extension is tested, no list of
 * "files navori is known to write" exists here. Reintroducing one is the exact
 * defect #496 removed.
 */
function writerVersion(content: string, markerId?: string): string | null {
  const scope = markerId === undefined ? content : openingTagFor(content, markerId);
  if (scope !== null && scope.includes("navori:managed")) {
    const marked = scope.match(/version="([^"]+)"/)?.[1];
    if (marked) return marked;
  }
  if (markerId !== undefined) return null;
  const ownership = readNavoriOwnership(content);
  // `managed` is what separates a file navori GENERATED from one it merely edits
  // by key (`.mcp.json`, a coexisting settings.json, which record their tracking
  // under the same `$navori` key). The second kind is the user's file and no
  // delete path may touch it.
  if (!ownership?.managed) return null;
  return ownership.version ?? null;
}

/**
 * The opening marker LINE for `id`, or null when the file carries no block with
 * that exact id. Scoping the version read to one line matters in a file with
 * several managed blocks: the answer must be "the version of the block that
 * makes this file ours", not whichever `version=` appears first.
 *
 * BOTH marker syntaxes `lib/marker.ts` emits, and the second one was missing.
 * Markdown opens with `<!-- navori:managed id="…"` and shell with
 * `# navori:managed start id="…"` — so a search for the Markdown spelling alone
 * answered "no such block" for EVERY shell file navori writes, which silently
 * turned `markerId` into a guard that always says no. It had no live victim
 * (the only callers passing an id were the `.md` skill prunes) and one waiting:
 * the first caller to id-gate a hook or a plugin script would have found its
 * removal quietly never firing (#774).
 *
 * `indexOf` finds the opening tag before the closing one (`/navori:managed
 * id="…"`, which contains the same substring) simply because it comes first. A
 * file left with only a close tag yields a line with no `version=`, so the
 * caller keeps it — the conservative answer for a mangled file.
 */
function openingTagFor(content: string, id: string): string | null {
  for (const opener of [`navori:managed id="${id}"`, `navori:managed start id="${id}"`]) {
    const start = content.indexOf(opener);
    if (start === -1) continue;
    const end = content.indexOf("\n", start);
    return content.slice(start, end === -1 ? undefined : end);
  }
  return null;
}

/** Why a path survived the prune. Each reason answers a DIFFERENT question, so
 *  none is a flavour of another: `foreign` means "we read this file and it is
 *  not ours", `newer` means "it is ours but a newer navori wrote it, so we will
 *  not roll it back" (#79), `symlink` means "we did not follow it and will not
 *  unlink it", `ephemeral` means "machine-local state we never version". The
 *  user acts differently on each, and a run that called them all `foreign` told
 *  them navori had not written a file it had generated whole (#538). */
export type KeepReason =
  | "foreign"
  | "newer"
  | "modified"
  | "ephemeral"
  | "symlink"
  // A retired plugin's script that navori DID write, kept because something may
  // still call it (`engines/shared/retired-plugin-assets.ts`): a git hook or CI
  // file names it, a hook config this render left alone registers it, or the
  // user declared `plugins.<id>.nativeHook`.
  | "hook-referenced"
  | "settings-referenced"
  | "native-hook-declared";

/** What a prune may and may not touch, decided file by file. */
export interface OrphanRemovalPlan {
  /** Files navori wrote — back these up, then delete them. */
  remove: string[];
  /** Files navori wrote blocks into that also hold the user's own text: back up,
   *  strip the managed blocks, keep the rest of the file (#1604). */
  strip: string[];
  /** Paths left in place, with the reason, so the run can SAY what it spared
   *  instead of deleting a directory whose contents it never inspected. */
  keep: Array<{ path: string; reason: KeepReason }>;
}

/** Directory nesting cap for the walk — engine output trees are shallow; the cap
 *  bounds a pathological (or symlink-inflated) tree the same way health.ts's
 *  scan does. */
const MAX_DEPTH = 8;

/** `rel` is `ex` or lives under it. Mirrors `createBackup`'s exclusion rule so
 *  "the harness never versions this" means the same thing in both places. */
function matchesPrefix(rel: string, prefixes: readonly string[]): boolean {
  return prefixes.some((ex) => rel === ex || rel.startsWith(`${ex}/`));
}

/**
 * Decide, path by path, what `render --prune` may delete out of the orphaned
 * outputs of a disabled engine.
 *
 * The orphan scan reports OWNERSHIP paths derived from a static map (`.cursor`,
 * `AGENTS.md`, `.codex`) — "an engine that is no longer configured would write
 * here". That is not evidence anything under them is navori's, so a directory is
 * walked and each file judged on its own content: navori's files are removed,
 * everything else stays and is reported.
 *
 * `skip` (the ephemeral harness paths) is load-bearing, not an optimisation: the
 * walk must never descend into `.claude/worktrees/`, whose checkouts contain
 * copies of navori's OWN managed files — every one of them would pass the
 * authorship test and a prune of a disabled `claude` engine would delete (and
 * back up, #348) entire worktrees.
 *
 * Symlinks are never followed and never removed, and that is decided by `lstat`
 * on EVERY path the walk touches, roots included: a link is the user's whatever
 * it points at, and its target commonly lives outside the repository, where a
 * prune has no business writing. They come back as `keep` with reason
 * `"symlink"` so the run says so instead of looking like it failed.
 */
export function planOrphanRemoval(
  cwd: string,
  paths: readonly string[],
  /** Config the files were rendered with: the seeded extension zones are rendered with it to be told from user text. */
  config: NavoriConfig,
  skip: readonly string[] = [],
  /**
   * Extra keep rule consulted for each regular file before the authorship test
   * (a retired plugin's script that something still calls). A non-null reason
   * keeps the file; null falls through to the authorship test.
   */
  keepRule?: (absPath: string) => KeepReason | null,
): OrphanRemovalPlan {
  // The list ships directory entries with a trailing slash (it doubles as a
  // .gitignore body); the prefix rule below wants them bare.
  const skipPrefixes = skip.map((s) => s.replace(/\/$/, ""));
  const plan: OrphanRemovalPlan = { remove: [], strip: [], keep: [] };
  const seenKeep = new Set<string>();
  const keep = (path: string, reason: KeepReason): void => {
    if (seenKeep.has(path)) return;
    seenKeep.add(path);
    plan.keep.push({ path, reason });
  };

  const visit = (rel: string, depth: number): void => {
    if (matchesPrefix(rel, skipPrefixes)) {
      keep(rel, "ephemeral");
      return;
    }
    let stats;
    try {
      // `lstat`, not `stat`: `stat` FOLLOWS the link, so a root that is a
      // symlink to a directory was classified `isDirectory()`, walked, and its
      // contents — the user's files, outside the repository — planned for
      // deletion. The guard used to live on the dirents, which only ever see
      // children; the roots come from the caller and reached here unexamined.
      stats = lstatSync(join(cwd, rel), { throwIfNoEntry: false });
    } catch {
      return;
    }
    if (!stats) return;
    if (stats.isSymbolicLink()) {
      keep(rel, "symlink");
      return;
    }
    if (stats.isFile()) {
      const extra = keepRule?.(join(cwd, rel)) ?? null;
      if (extra !== null) {
        keep(rel, extra);
        return;
      }
      const authorship = navoriAuthorship(join(cwd, rel));
      if (authorship === "ours") {
        // Removing an engine removes its blocks, not the user's text (#1604).
        const decision = retireDecision(rel, readFileSync(join(cwd, rel), "utf-8"), config);
        if (decision.kind === "keep") keep(rel, "modified");
        else if (decision.kind === "strip") plan.strip.push(rel);
        else plan.remove.push(rel);
      } else keep(rel, authorship);
      return;
    }
    if (!stats.isDirectory() || depth > MAX_DEPTH) {
      // Neither a regular file nor a directory (a socket, a fifo, a device), or
      // a tree deeper than the cap: never deleted.
      keep(rel, "foreign");
      return;
    }
    let entries;
    try {
      entries = readdirSync(join(cwd, rel), { withFileTypes: true });
    } catch {
      keep(rel, "foreign");
      return;
    }
    // No dirent-level symlink check: `visit` lstats whatever it is handed, so
    // a child link is classified by the same line that classifies a root one.
    // Two places deciding "is this a symlink?" is how the roots got missed.
    for (const entry of entries) visit(`${rel}/${entry.name}`, depth + 1);
  };

  for (const path of paths) visit(path, 0);
  return plan;
}

/**
 * Drop the directories a prune emptied, deepest first, under each root it
 * touched (the root itself included). Without this an all-navori `.codex/`
 * survives as an empty shell, `existsSync` keeps it in the orphan scan, and
 * `doctor` reports the same orphan on every run with nothing left to delete.
 * A directory that still holds the user's files is left exactly where it is —
 * `rmdirSync` refuses a non-empty directory, which is the whole guarantee.
 *
 * A symlinked directory is not swept: `readdirSync` follows it, so sweeping one
 * would run `rmdirSync` inside the link's target, outside the repository.
 */
export function removeEmptyDirs(cwd: string, roots: readonly string[]): void {
  const sweep = (rel: string, depth: number): void => {
    if (depth > MAX_DEPTH) return;
    const abs = join(cwd, rel);
    let stats;
    try {
      stats = lstatSync(abs, { throwIfNoEntry: false });
    } catch {
      return;
    }
    // A link, a file, or already gone. The check is here — not on the dirents —
    // so it covers the roots, which are handed in from outside and never had it.
    if (!stats?.isDirectory()) return;
    let entries;
    try {
      entries = readdirSync(abs, { withFileTypes: true });
    } catch {
      return; // vanished under us, or unreadable
    }
    for (const entry of entries) {
      if (entry.isDirectory()) sweep(`${rel}/${entry.name}`, depth + 1);
    }
    try {
      rmdirSync(abs); // throws ENOTEMPTY when anything survived — exactly right
    } catch {
      // Not empty, or not ours to remove.
    }
  };
  for (const root of roots) sweep(root, 0);
}
