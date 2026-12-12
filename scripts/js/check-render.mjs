import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join, resolve } from "node:path";

/**
 * #421 — harness mirror drift guard.
 *
 * This repo dogfoods navori: its `.claude/` tree and `CLAUDE.md` are the OUTPUT
 * of `navori render` over `@navori/core`. Nothing used to verify that the output
 * on disk still matched the core, so six merged PRs left the mirror a full day
 * behind — and what went stale wasn't prose, it was the rendered hook scripts,
 * which kept running WITHOUT the portability fix of #391 (#420 closed it by
 * hand, 15 files).
 *
 * `render` already answers the question: in preview mode (no `--apply`) it
 * touches nothing and `--json` reports, per file, what it WOULD write. This
 * script reads that and turns it into an exit code.
 *
 * Two drift classes, two different remedies — both are failures:
 *   - pending writes  → the mirror is behind the core; `render --apply` fixes it.
 *   - skipped files   → render REFUSES to overwrite (hand-edited managed block,
 *                       or a block written by a newer navori). `render --apply`
 *                       would NOT fix these, so they get their own message.
 *
 * Freshness is the caller's job, on purpose: the Rust binary EMBEDS the core
 * assets at build time, so rendering with a stale binary compares against the
 * OLD core and passes in silence. That's why the entry point is
 * `bun check:render`, which runs `cargo build` first (a no-op when nothing
 * changed), and why CI calls that script rather than this file directly.
 *
 * Usage: node scripts/check-render.mjs [--cwd <repo>]
 */

const here = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(here, "..", "..");
const BIN_REL = "target/debug/navori-rust";
const BIN = process.env.NAVORI_RUST_BIN ?? resolve(REPO_ROOT, BIN_REL);

// #1660 — unresolved git conflicts in the files navori manages. The TS render keeps everything
// outside a managed block as user text, so a conflict there reports `ok` and survives. This list
// mirrors `managed_files` (crates/navori-core/src/conflict_markers.rs), whatever the engines:
// explicit paths only, never a whole-root walk (`.claude/worktrees`, `node_modules`).
const MANAGED_FILES = [
  ".gitignore",
  ".claude/.gitignore",
  ".codex/.gitignore",
  ".navori/.gitignore",
  ".prettierignore",
  "CLAUDE.md",
  "AGENTS.md",
  ".claude/settings.json",
  ".mcp.json",
  ".pi/navori.json",
  ".pi/extensions/navori.ts",
  ".cursor/rules/navori.mdc",
  ".github/copilot-instructions.md",
];
const MANAGED_TREES = [
  ".claude/agents",
  ".claude/skills",
  ".claude/hooks",
  ".claude/context",
  ".claude/scripts",
  ".agents/skills",
  ".codex",
  ".pi/agents",
  ".pi/navori",
];
const MAX_TREE_DEPTH = 8;

/**
 * The 1-based line of the first complete conflict in `text`: `<<<<<<<` (then a space or the end),
 * `=======` alone, `>>>>>>>` (then a space or the end), all in column 0, `\r` ignored. Eight or
 * more signs, indented or out-of-order markers and a lone `=======` do not count. For `.md`/`.mdc`
 * (`markdown`) a `<<<<<<<` inside a fenced code block (3+ backticks or tildes, 0-3 spaces of
 * indent, closed by the same character at least as long, unclosed runs to the end) is ignored;
 * same rule as `find_conflict_in` in the Rust crate.
 * @param {string} text
 * @param {boolean} [markdown]
 * @returns {number | null}
 */
function findConflict(text, markdown = false) {
  let start = null;
  let mid = false;
  /** @type {{ ch: string, len: number } | null} */
  let fence = null;
  const lines = text.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].replace(/\r$/, "");
    const fenced = fence !== null;
    if (markdown) {
      const run = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
      if (fence === null) {
        if (run) fence = { ch: run[1][0], len: run[1].length };
      } else if (run && run[1][0] === fence.ch && run[1].length >= fence.len && /^[ \t]*$/.test(run[2])) {
        fence = null;
      }
    }
    if (/^<{7}( |$)/.test(line)) {
      if (fenced) continue;
      start = i + 1;
      mid = false;
    } else if (start !== null && !mid) {
      mid = /^={7}[ \t]*$/.test(line);
    } else if (mid && /^>{7}( |$)/.test(line)) {
      return start;
    }
  }
  return null;
}

/**
 * Regular files below `rel` (no symlinks, bounded depth), repo-relative.
 * @param {string} root
 * @param {string} rel
 * @param {number} depth
 * @param {string[]} out
 * @returns {void}
 */
function walkTree(root, rel, depth, out) {
  if (depth > MAX_TREE_DEPTH) return;
  try {
    if (!lstatSync(join(root, rel)).isDirectory()) return;
    for (const entry of readdirSync(join(root, rel), { withFileTypes: true })) {
      const child = `${rel}/${entry.name}`;
      if (entry.isDirectory()) walkTree(root, child, depth + 1, out);
      else if (entry.isFile()) out.push(child);
    }
  } catch {
    // unreadable or vanished: same as absent
  }
}

/**
 * Every managed file of `root` that holds an unresolved conflict, as `path:line`.
 * @param {string} root
 * @param {string | null} label  workspace prefix for the reported path
 * @returns {string[]}
 */
function scanConflicts(root, label) {
  const files = [];
  for (const rel of MANAGED_FILES) {
    try {
      if (lstatSync(join(root, rel)).isFile()) files.push(rel);
    } catch {
      // absent
    }
  }
  for (const rel of MANAGED_TREES) walkTree(root, rel, 0, files);
  const found = [];
  for (const rel of [...new Set(files)].sort()) {
    let text;
    try {
      text = readFileSync(join(root, rel), "latin1");
    } catch {
      continue;
    }
    const line = findConflict(text, rel.endsWith(".md") || rel.endsWith(".mdc"));
    if (line !== null) found.push(`${label ? `${label}/` : ""}${rel}:${line}`);
  }
  return found;
}

function fail(message, detail) {
  console.error(`✗ ${message}`);
  if (detail) console.error(detail);
  process.exit(1);
}

/** Resolve the repo to check. Defaults to this monorepo; `--cwd` targets another. */
function parseTarget(argv) {
  const i = argv.indexOf("--cwd");
  if (i === -1) return { target: REPO_ROOT, explicit: false };
  const value = argv[i + 1];
  if (!value || value.startsWith("--")) fail("--cwd needs a directory argument");
  return { target: resolve(value), explicit: true };
}

const { target, explicit } = parseTarget(process.argv.slice(2));

// A missing binary must be RED, never a silent pass: a check that can't run is
// exactly the blind spot #421 is about.
if (!existsSync(BIN)) {
  fail(`navori binary not built at ${BIN} — run 'cargo build -p navori-cli --locked' first`);
}

const run = spawnSync(BIN, ["render", "--json", "--cwd", target], { encoding: "utf-8" });

if (run.error) {
  fail(`could not run '${BIN_REL} render --json'`, String(run.error.message ?? run.error));
}

let report;
try {
  report = JSON.parse(run.stdout);
} catch {
  fail(
    `'${BIN_REL} render --json' did not emit JSON (exit ${run.status})`,
    [run.stdout, run.stderr].filter(Boolean).join("\n").trim(),
  );
}

// The Rust render refuses to run over unresolved conflict markers and names them in `files`.
// That is a drift class of its own (reported below with the scan's), not a failed render.
/** @type {string[]} */
let refusedConflicts = [];
if (report.ok === false && report.reason === "conflict-markers") {
  refusedConflicts = (report.files ?? []).map((file) => `${file.path}:${file.line}`);
  report = { ok: true, mode: "preview" };
}

if (report.ok !== true) {
  fail(
    `render failed: ${report.reason ?? "unknown"}`,
    [report.detail, run.stderr].filter(Boolean).join("\n").trim(),
  );
}

// Defensive: without `--apply` render must never write. If a future flag change
// flips the default, this check would be MUTATING the repo it audits.
if (report.mode !== "preview") {
  fail(`expected a preview render, got mode='${report.mode}' — refusing to trust the result`);
}

/** Every scope that carries a rendered tree: the repo root plus each workspace. */
const scopes = [
  { label: null, scope: report.root ?? {} },
  ...(report.workspaces ?? []).map((w) => ({ label: w.path ?? w.name, scope: w })),
];

const prefixed = (label, path) => (label ? `${label}/${path}` : path);
const stale = [];
const blocked = [];

/**
 * Exempt only new, untracked local bootstrap files in their own ignored Git root.
 * @param {string} status
 * @param {string} path
 * @returns {boolean}
 */
function isIgnoredLocalProgress(status, path) {
  if (status !== "created" || (path !== "progress/current.md" && path !== "progress/history.md"))
    return false;
  // Ambient Git overrides must not redirect verification into another checkout.
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
  );
  const options = { cwd: target, env, encoding: "utf-8" };
  const root = spawnSync("git", ["rev-parse", "--show-toplevel"], options);
  if (root.error || root.status !== 0 || !root.stdout.trim()) return false;
  try {
    if (realpathSync(root.stdout.trim()) !== realpathSync(target)) return false;
  } catch {
    return false;
  }
  const tracked = spawnSync("git", ["ls-files", "--cached", "--", path], options);
  if (tracked.error || tracked.status !== 0 || tracked.stdout.trim()) return false;
  const ignored = spawnSync("git", ["check-ignore", "--quiet", "--", path], options);
  return !ignored.error && ignored.status === 0;
}

/**
 * Keep all mirror drift unless the exact root-local bootstrap exception applies.
 * @param {string} status
 * @param {string} path
 * @returns {void}
 */
function recordWritten(status, path) {
  if (!isIgnoredLocalProgress(status, path)) stale.push([status, path]);
}

for (const { label, scope } of scopes) {
  for (const file of scope.written ?? []) recordWritten(file.status, prefixed(label, file.path));
  for (const file of scope.skipped ?? []) blocked.push([prefixed(label, file.path), file.reason]);
  for (const engine of scope.extraEngines ?? []) {
    for (const file of engine.written ?? []) recordWritten(file.status, prefixed(label, file.path));
    for (const file of engine.skipped ?? []) blocked.push([prefixed(label, file.path), file.reason]);
  }
}
for (const engine of report.extraEngines ?? []) {
  for (const file of engine.written ?? []) recordWritten(file.status, file.path);
  for (const file of engine.skipped ?? []) blocked.push([file.path, file.reason]);
}
if (report.gitignore) {
  const status = report.gitignore.status;
  if (status === "created" || status === "updated") stale.push([status, report.gitignore.path]);
  else if (status.endsWith("-skipped")) blocked.push([report.gitignore.path, status]);
}

// The managed-block ids inside CLAUDE.md — the file itself is already listed in
// `written`, but naming the blocks says WHAT drifted inside it.
const staleBlocks = [];
for (const { label, scope } of scopes) {
  for (const entry of scope.entries ?? []) {
    if (entry.status !== "unchanged") staleBlocks.push([entry.status, prefixed(label, entry.id)]);
  }
}

const conflicts = [
  ...new Set([
    ...refusedConflicts,
    ...scanConflicts(target, null),
    ...(report.workspaces ?? [])
      .map((w) => w.path)
      .filter((path) => typeof path === "string" && path !== "")
      .flatMap((path) => scanConflicts(resolve(target, path), path)),
  ]),
];

if (stale.length === 0 && blocked.length === 0 && conflicts.length === 0) {
  console.log(`✓ harness mirror up to date — 'render --json' reports 0 pending changes`);
  process.exit(0);
}

const lines =
  stale.length > 0 || blocked.length > 0
    ? [`✗ the rendered harness mirror is OUT OF DATE (.claude/ + CLAUDE.md vs @navori/core)`]
    : [];

if (stale.length > 0) {
  lines.push(``, `  stale files (${stale.length}):`);
  for (const [status, path] of stale) lines.push(`    ${status.padEnd(9)} ${path}`);
}

if (staleBlocks.length > 0) {
  lines.push(``, `  stale CLAUDE.md blocks (${staleBlocks.length}):`);
  for (const [status, id] of staleBlocks) lines.push(`    ${status.padEnd(9)} ${id}`);
}

if (stale.length > 0) {
  const cwdArg = explicit ? ` --cwd ${target}` : "";
  lines.push(
    ``,
    `  re-render the mirror from the repo root:`,
    `    cargo build -p navori-cli --locked && ${BIN_REL} render --apply${cwdArg}`,
    ``,
    `  in THIS monorepo that whole chain is one script: bun run render:apply${cwdArg}`,
    ``,
    `  the build half is NOT optional: the binary EMBEDS the core assets at build time —`,
    `  skip it and render compares against the OLD assets, reports 'unchanged' and an`,
    `  --apply can even revert the mirror.`,
    ``,
    `  use the LOCAL binary: a globally installed 'navori' renders the PUBLISHED`,
    `  core, not this working tree's packages/core.`,
  );
}

if (blocked.length > 0) {
  lines.push(
    ``,
    `  files render refuses to overwrite (${blocked.length}) — 'render --apply' will NOT fix these:`,
  );
  for (const [path, reason] of blocked) lines.push(`    ${path} — ${reason}`);
  // Naming the likeliest cause matters more than naming the remedy: in a repo
  // with parallel asset PRs, the usual way into this state is resolving a git
  // conflict by hand inside a managed block, which breaks its hash (#435).
  lines.push(
    ``,
    `  did you resolve a merge conflict by hand inside a managed block? that`,
    `  breaks its hash and render stops touching it. take the base version and`,
    `  re-render instead; an already-edited block needs 'navori sync'.`,
  );
}

if (conflicts.length > 0) {
  lines.push(
    ...(lines.length > 0 ? [``] : [`✗ the rendered harness mirror holds unresolved merge conflicts`, ``]),
    `  conflict markers (${conflicts.length}) — resolve, then re-render`,
  );
  for (const entry of conflicts) lines.push(`    ${entry}`);
  lines.push(``, `  resolve the conflict with git and run 'navori render --apply' again.`);
}

console.error(lines.join("\n"));
process.exit(1);
