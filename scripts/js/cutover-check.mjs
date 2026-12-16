import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  AREAS,
  PERMANENT_DELEGATION,
  RETIRED_COMMANDS,
  PERMANENT_SHELL_HOOKS,
  TRANSITIONAL_DELEGATION,
  areaOf,
  commandInventory,
  hookInventory,
  permanentShellHook,
  permanentlyDelegated,
} from "./rust-areas.mjs";
import { frozenRoot } from "./frozen-ts.mjs";
import { isMain } from "./is-main.mjs";

/**
 * Spec 0062 T8 (R20, with R17 and R18): is `migration/rust` ready for the cutover to `dev`?
 *
 *   bun run cutover:check                       exit 1 while anything is missing (the gate of E3)
 *   bun scripts/js/cutover-check.mjs --report   the same findings, exit 0 (while the long tail runs)
 *
 * Findings, one per line:
 *   - a subcommand or flag of `cli.ts` neither in `crates/ported.json` nor in the permanent
 *     delegation list of `rust-areas.mjs` (D41, D48 of 0060);
 *   - a hook of `core-assets` missing from the manifest and from the permanent shell hooks of
 *     `rust-areas.mjs` (amendment of R20), or still in `shadow`;
 *   - an open unport in `crates/ported-history.jsonl`, unless it retired a permanent shell hook;
 *   - R17: the last `bench:hooks --impl rust` report missing, not comparable or over its p95 budget,
 *     or `navori-rust --version` slower than 10 ms;
 *   - R18: the last `check:post-cutover` missing, red, or a CI run over the 900 s CI budget (a
 *     local run over 400 s only warns since #1920).
 *
 * What the transitional delegation of `rust-areas.mjs` covers (amendment of R20 and T10, 23 Nov)
 * is reported apart as `transitional`, with its reason, and does not block: it is debt of 0.13.x.
 * Likewise, a p95 cell that `R17_DEBT` declares (24 Nov) is reported apart as `r17-debt`.
 *
 * The command tree is read from `packages/cli/src/cli.ts` of the frozen TS (`bun run frozen-ts`), as the per-area inventory test does
 * (`dist/index.js` runs the CLI on import), so it runs under bun.
 */

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const BENCH_DIR = join(REPO_ROOT, ".navori", "state", "bench");

/** R17: `navori-rust --version`, cold, in milliseconds. */
export const VERSION_BUDGET_MS = 10;
/** R17: direct native hook invocation, wall p95, in milliseconds. */
export const HOOK_P95_BUDGET_MS = 5;

/** Reason of the `session-start-context` cell: it runs once per session, not per tool call. */
const ONCE_PER_SESSION =
  "corre una vez por sesión; tras 0072 quedan tres git en paralelo y el arranque del proceso (~2,5 ms)";
/** Reason of the long-command cells of `guard-destructive`. */
const GUARD_LONG_COMMANDS =
  "comandos largos: tras los prefiltros de 0072 quedan el arranque (~2,5 ms) y el texto inerte compartido de shell/ (1-2 ms)";

/**
 * R17 debt, cell by cell (decision of Ulises through S2, 24 Nov; own budgets of spec 0072 R1, 7
 * Dec). One entry is one cell (engine, scenario and hook, exactly); `cutover:check` reports a
 * covered cell apart as `r17-debt` and does not block. Everything else of R17 still blocks: no
 * report, a report that is not comparable, `--version`, any uncovered cell, and a declared cell
 * over its own ceiling `maxMs`, so the debt cannot grow unnoticed.
 *
 * `maxMs` is the worst p95 of six comparable CI runs after 0072 (runs 47982066028 and
 * 47985394260, two runners, three runs each) × 1.5, rounded up, on the slower scenario of each pair
 * (Grep and NoGrep of one command size share a ceiling): session-start-context 7.6 → 12 (75.7 on
 * H); guard in claude 6k 8.7 → 14 and 40k 11.9 → 18; in pi 6k 8.0 → 13 and 40k 12.3 → 19. No cell
 * measured within 5 ms in three consecutive runs (R6), so none left the list.
 * @type {ReadonlyArray<{ engine: string, scenario: string, hook: string, maxMs: number, reason: string }>}
 */
export const R17_DEBT = [
  {
    engine: "claude",
    scenario: "SessionStart",
    hook: "session-start-context.sh",
    maxMs: 12,
    reason: ONCE_PER_SESSION,
  },
  ...[
    ["claude", "6k", 14],
    ["claude", "40k", 18],
    ["pi", "6k", 13],
    ["pi", "40k", 19],
  ].flatMap(([engine, size, maxMs]) =>
    ["Grep", "NoGrep"].map((grep) => ({
      engine,
      scenario: `BashLong${size}${grep}`,
      hook: "guard-destructive.sh",
      maxMs,
      reason: GUARD_LONG_COMMANDS,
    })),
  ),
];
validateR17Debt(R17_DEBT);

/**
 * Throws when an R17 debt entry lacks a field or a reason, has no ceiling above the budget, or
 * repeats a cell: debt is declared cell by cell, each with its why and its limit.
 * @param {ReadonlyArray<{ engine: string, scenario: string, hook: string, maxMs: number, reason: string }>} list
 */
export function validateR17Debt(list) {
  const seen = new Set();
  for (const entry of list) {
    for (const field of ["engine", "scenario", "hook", "reason"])
      if (typeof entry[field] !== "string" || entry[field].trim() === "")
        throw new Error(`R17_DEBT entry ${JSON.stringify(entry)} has no ${field}`);
    if (!Number.isFinite(entry.maxMs) || entry.maxMs <= HOOK_P95_BUDGET_MS)
      throw new Error(`R17_DEBT entry ${JSON.stringify(entry)} has no maxMs above ${HOOK_P95_BUDGET_MS} ms`);
    const cell = `${entry.engine}/${entry.scenario}/${entry.hook}`;
    if (seen.has(cell)) throw new Error(`R17_DEBT repeats ${cell}`);
    seen.add(cell);
  }
}
/**
 * R18: `check:post-cutover`, in seconds, on the reference machine (a developer machine at rest).
 * 400 since #1881. The temporary 500 of #1891 expired: with the #1901 probe fix and the oracle
 * shard cap in, the gate full on dev 6d9b40b93 measured 391.6 s (`cargo test` 267 s). Since #1920
 * it only warns in `check:post-cutover`: a shared machine is rarely at rest (578 s at load ~11
 * with every step green), so the CI budget below is the one that turns the gate red.
 */
export const POST_CUTOVER_BUDGET_S = 400;
/**
 * R18: the same gate on the CI runner (GitHub's `ubuntu-latest`), the budget the gate enforces.
 * 1900 since #2099 (1300 since #1972, 900 since #1928, 600 before). The `post-cutover` job of the
 * Rust workflow lands on two runner classes: 15 green jobs of 14-16 Dec 2026 took 882-906 s on one
 * and 1162-1342 s on the other, with nothing between, and a run of #2082 went red at 1315.6 s with
 * every step green (`cargo test` 924.9 s). The budget measured the runner class, not the suite.
 * 1900 s keeps the ~1.45x margin over the worst run measured (1315.6 s), the rule of #1972, so it
 * still catches a gross regression without failing on the slow class.
 */
export const POST_CUTOVER_CI_BUDGET_S = 1900;

/**
 * The R18 budget of the host that produced a `check:post-cutover` record.
 * @param {string | undefined} host `"ci"` or `"reference"`; a record without one is the reference
 * @returns {number}
 */
export function postCutoverBudget(host) {
  return host === "ci" ? POST_CUTOVER_CI_BUDGET_S : POST_CUTOVER_BUDGET_S;
}

/**
 * @typedef {{ path: string[], flags?: string[], requires?: string[][] }} ManifestCommand
 * @typedef {{ commands: ManifestCommand[], hooks: Record<string, { mode?: string }> }} Manifest
 * @typedef {{ date: string, op: string, id: string }} HistoryEvent
 * @typedef {{ comparable?: boolean, measurements?: Array<{ engine?: string, scenario?: string, hook?: string, wallMsP95: number }> }} BenchReport
 * @typedef {{ ok: boolean, seconds: number, host?: string }} PostCutoverReport
 * @typedef {{ check: string, detail: string }} Finding
 */

/**
 * Whether a runtime delegation (`unless`) covers the invocations a `requires` leaves to the TS: the
 * entry names exactly the flags of the single-flag alternatives, so "none of them" is the same set
 * of invocations on both sides.
 * @param {string[]} path
 * @param {string[][]} requires
 * @param {ReadonlyArray<import("./rust-areas.mjs").Delegation>} delegation
 * @returns {boolean}
 */
function excusedRequires(path, requires, delegation) {
  if (requires.some((needed) => needed.length !== 1)) return false;
  const wanted = new Set(requires.flat());
  return delegation.some(
    (entry) =>
      entry.unless !== undefined &&
      entry.path.join(" ") === path.join(" ") &&
      entry.unless.length === wanted.size &&
      entry.unless.every((flag) => wanted.has(flag)),
  );
}

/**
 * What still blocks the cutover. Pure: every input is passed in.
 *
 * @param {{
 *   manifest: Manifest,
 *   commands: Array<{ path: string[], flags: string[] }>,
 *   hooks: string[],
 *   history: HistoryEvent[],
 *   delegation?: ReadonlyArray<import("./rust-areas.mjs").Delegation>,
 *   shellHooks?: ReadonlyArray<{ hook: string, reason: string }>,
 *   transitional?: typeof TRANSITIONAL_DELEGATION,
 *   r17Debt?: typeof R17_DEBT,
 *   bench: BenchReport | null,
 *   versionMs: number | null,
 *   postCutover: PostCutoverReport | null,
 * }} input
 * @returns {Finding[]}
 */
export function cutoverFindings(input) {
  const delegation = input.delegation ?? [...PERMANENT_DELEGATION, ...RETIRED_COMMANDS];
  const shellHooks = input.shellHooks ?? PERMANENT_SHELL_HOOKS;
  const transitional = input.transitional ?? TRANSITIONAL_DELEGATION;
  const r17Debt = input.r17Debt ?? R17_DEBT;
  /** @type {Finding[]} */
  const findings = [];
  /**
   * A finding, or its transitional twin when the transitional delegation covers it.
   * @param {string} check
   * @param {string} detail
   * @param {string | undefined} reason the covering transitional entry's reason, if any
   */
  const push = (check, detail, reason) =>
    findings.push(
      reason === undefined ? { check, detail } : { check: "transitional", detail: `${check}: ${detail} (${reason})` },
    );
  /** The reason of the transitional command entry covering `path` (and `flag`), if any. */
  const coveredBy = (path, flag) =>
    transitional.commands.find((entry) => permanentlyDelegated(path, flag, [entry]))?.reason;
  // Entries of one path differ in `requires` (manifest.rs validate): their flags add up, and the
  // path is native without flags only if one of them has no `requires`.
  /** @type {Map<string, { flags: Set<string>, requires: string[][] | null }>} */
  const declared = new Map();
  for (const c of input.manifest.commands) {
    const key = c.path.join(" ");
    const seen = declared.get(key) ?? { flags: new Set(), requires: [] };
    for (const flag of c.flags ?? []) seen.flags.add(flag);
    seen.requires = seen.requires === null || c.requires === undefined ? null : [...seen.requires, ...c.requires];
    declared.set(key, seen);
  }
  for (const entry of input.commands) {
    areaOf({ command: entry.path });
    const key = entry.path.join(" ");
    const native = declared.get(key);
    if (native === undefined) {
      if (!permanentlyDelegated(entry.path, undefined, delegation))
        push("command", key, coveredBy(entry.path, undefined));
      continue;
    }
    if (native.requires !== null && !excusedRequires(entry.path, native.requires, delegation)) {
      const excuse = transitional.commands.find((t) => excusedRequires(entry.path, native.requires ?? [], [t]));
      push(
        "requires",
        `${key} (sin ${native.requires.map((needed) => needed.map((f) => `--${f}`).join(" ")).join(" | ")})`,
        excuse?.reason,
      );
    }
    const flags = [...native.flags];
    for (const flag of entry.flags)
      if (!flags.includes(flag) && !permanentlyDelegated(entry.path, flag, delegation))
        push("flag", `${key} --${flag}`, coveredBy(entry.path, flag));
  }
  for (const id of input.hooks) {
    areaOf({ hook: id });
    const hook = input.manifest.hooks[id];
    if (hook === undefined) {
      if (!permanentShellHook(id, shellHooks)) findings.push({ check: "hook", detail: id });
    }
    else if (hook.mode === "shadow")
      push("shadow", id, transitional.hooks.find((entry) => entry.hook === id)?.reason);
  }
  const latest = new Map(
    input.history.filter((e) => e.op === "port" || e.op === "unport").map((e) => [e.id, e]),
  );
  for (const event of latest.values())
    if (
      event.op === "unport" &&
      !permanentShellHook(event.id, shellHooks) &&
      !permanentlyDelegated(event.id.split(" "), undefined, delegation)
    )
      findings.push({ check: "unport", detail: `${event.id} (since ${event.date})` });
  if (input.bench === null) {
    findings.push({ check: "R17", detail: "no bench:hooks --impl rust report" });
  } else {
    if (input.bench.comparable !== true)
      findings.push({ check: "R17", detail: "the last bench:hooks --impl rust is not comparable" });
    for (const row of input.bench.measurements ?? []) {
      if (row.wallMsP95 <= HOOK_P95_BUDGET_MS) continue;
      const over = `p95 ${row.wallMsP95.toFixed(3)} ms > ${HOOK_P95_BUDGET_MS} ms`;
      const debt = r17Debt.find(
        (d) => d.engine === row.engine && d.scenario === row.scenario && d.hook === row.hook,
      );
      const cell = `${row.engine ?? "?"}/${row.scenario ?? "?"}/${row.hook ?? "?"}`;
      if (debt === undefined) findings.push({ check: "R17", detail: `${cell} ${over}` });
      else if (row.wallMsP95 > debt.maxMs)
        findings.push({
          check: "R17",
          detail: `${cell} p95 ${row.wallMsP95.toFixed(3)} ms > its R17_DEBT ceiling ${debt.maxMs} ms`,
        });
      else findings.push({ check: "r17-debt", detail: `${cell} ${over} (<= ${debt.maxMs} ms; ${debt.reason})` });
    }
  }
  if (input.versionMs === null)
    findings.push({ check: "R17", detail: "no navori-rust binary to time --version" });
  else if (input.versionMs > VERSION_BUDGET_MS)
    findings.push({
      check: "R17",
      detail: `navori-rust --version ${input.versionMs.toFixed(1)} ms > ${VERSION_BUDGET_MS} ms`,
    });
  if (input.postCutover === null)
    findings.push({ check: "R18", detail: "no check:post-cutover report" });
  else if (!input.postCutover.ok)
    findings.push({ check: "R18", detail: "the last check:post-cutover failed" });
  // Off CI the budget only warns (#1920), the same rule check:post-cutover applies.
  else if (input.postCutover.host === "ci" && input.postCutover.seconds > postCutoverBudget("ci"))
    findings.push({
      check: "R18",
      detail: `check:post-cutover took ${input.postCutover.seconds.toFixed(0)} s > ${postCutoverBudget("ci")} s`,
    });
  return findings;
}

/** The binary R17 times: `NAVORI_RUST_BIN`, else the release build, else the debug build. */
export function rustBinary(root = REPO_ROOT, env = process.env) {
  const candidates = [
    env.NAVORI_RUST_BIN,
    join(root, "target", "release", "navori-rust"),
    join(root, "target", "debug", "navori-rust"),
  ];
  return candidates.find((path) => path !== undefined && path !== "" && existsSync(path)) ?? null;
}

/** Median wall time of `runs` fresh `<bin> --version` processes, in milliseconds. */
export function timeVersion(bin, runs = 11) {
  const times = [];
  for (let i = 0; i < runs; i++) {
    const start = process.hrtime.bigint();
    const run = spawnSync(bin, ["--version"], { stdio: "ignore" });
    const ms = Number(process.hrtime.bigint() - start) / 1e6;
    if (run.status !== 0) throw new Error(`${bin} --version exited ${run.status}`);
    times.push(ms);
  }
  times.sort((a, b) => a - b);
  return times[Math.floor(times.length / 2)];
}

function readJson(path) {
  return existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : null;
}

async function main(argv) {
  const report = argv.includes("--report");
  if (typeof Bun === "undefined") {
    process.stderr.write("cutover-check: run it with bun (bun run cutover:check)\n");
    return 2;
  }
  // The inventory of what must be ported or delegated is the FROZEN command tree of the pin.
  const cliTs = join(frozenRoot(), "packages", "cli", "src", "cli.ts");
  if (!existsSync(cliTs)) {
    process.stderr.write(`cutover-check: ${cliTs} not found; run bun run frozen-ts\n`);
    return 2;
  }
  const { main: cli } = await import(pathToFileURL(cliTs).href);
  const historyText = readFileSync(join(REPO_ROOT, "crates", "ported-history.jsonl"), "utf8");
  const bin = rustBinary();
  const findings = cutoverFindings({
    manifest: JSON.parse(readFileSync(join(REPO_ROOT, "crates", "ported.json"), "utf8")),
    commands: await commandInventory(cli),
    hooks: hookInventory(),
    history: historyText.split("\n").filter(Boolean).map((line) => JSON.parse(line)),
    bench: readJson(join(BENCH_DIR, "hooks-rust-latest.json")),
    versionMs: bin === null ? null : timeVersion(bin),
    postCutover: readJson(join(BENCH_DIR, "post-cutover-latest.json")),
  });
  const blocking = findings.filter((f) => f.check !== "transitional" && f.check !== "r17-debt");
  const debt = findings.filter((f) => f.check === "transitional");
  const r17Debt = findings.filter((f) => f.check === "r17-debt");
  if (blocking.length === 0) {
    process.stdout.write(`cutover-check: ready (${Object.keys(AREAS).length} areas)\n`);
  } else {
    process.stdout.write(`cutover-check: ${blocking.length} finding(s)\n`);
    for (const f of blocking) process.stdout.write(`  ${f.check}: ${f.detail}\n`);
  }
  if (r17Debt.length > 0) {
    process.stdout.write(`cutover-check: ${r17Debt.length} r17-debt (not blocking; cutover-check.mjs R17_DEBT)\n`);
    for (const f of r17Debt) process.stdout.write(`  ${f.detail}\n`);
  }
  if (debt.length > 0) {
    process.stdout.write(`cutover-check: ${debt.length} transitional (not blocking; rust-areas.mjs TRANSITIONAL_DELEGATION)\n`);
    for (const f of debt) process.stdout.write(`  ${f.detail}\n`);
  }
  return blocking.length === 0 || report ? 0 : 1;
}

if (isMain(import.meta.url)) {
  process.exitCode = await main(process.argv.slice(2));
}
