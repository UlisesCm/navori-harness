import { spawn } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { postCutoverBudget } from "./cutover-check.mjs";
import { exitOnHelp } from "./script-help.mjs";
import { isMain } from "./is-main.mjs";
import { frozenStepEnv } from "./frozen-ts.mjs";
import { withHeavyLock } from "../../packages/cli/src/lib/primitives/heavy-lock.ts";

/**
 * Spec 0062 T8 (R18; D17 of 0057): `bun run check:post-cutover`, the full gate with the
 * composition it keeps after the cutover, timed. Without the TS suite: cargo, the frozen hook oracle
 * (the verdict corpus replayed against `navori-rust`), the artifact suites and the docs and render
 * checks. Each step runs in order and the first red one stops the run, unless `--keep-going`
 * (to time every step on a host where one is known red; the run still counts as red). Neither
 * cargo step includes the TS oracle crate, which the cutover removes.
 *
 * The hook oracle runs as `ORACLE_SHARDS` disjoint `--shard i/n` processes at once, each with its
 * own scratch; the step is green only when every shard is.
 *
 * It writes `.navori/state/bench/post-cutover-<stamp>.json` and `post-cutover-latest.json`
 * (`{ ok, host, seconds, budgetSeconds, steps }`), which `cutover:check` reads, and exits 1 when a
 * step fails, or on CI (`GITHUB_ACTIONS=true`) when the whole run exceeds the 1300 s R18 CI budget (900 s until #1972).
 * Locally the 400 s budget only warns (#1920): on a shared developer machine wall-clock time
 * measures the machine's load as much as the suite, and CI enforces the budget on every PR.
 *
 * With NAVORI_POST_CUTOVER_SKIP_CARGO_TEST=1 the `cargo test` step is left out: CI's `gate` job
 * sets it because the `rust-tests` jobs run the same tests in parallel partitions, and the
 * required `checks` needs both. The record names the step in `skipped`; the rest of the run, the
 * budget included, is judged the same. Without the flag (the local default) nothing changes.
 */

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
/** The binary the `cargo build` step leaves, which the later steps run. */
const BUILT_BINARY = join(REPO_ROOT, "target", "debug", "navori-rust");

/**
 * The suites that test the rendered artifact on its real host and stay after the cutover (D11 of
 * 0057, D39 of 0059): the first-class Pi suites and the other Pi suites that assert against the
 * navori-rust render (TS wave 5), the syntax of the generated Pi resources, the Rust
 * tree loaded by Pi's real loader (mandatory here) and the fail-closed matrix of native hooks (R83).
 * Paths relative to `packages/cli`.
 */
export const ARTIFACT_SUITES = [
  "src/engines/pi/__tests__/first-class-approvals.test.ts",
  "src/engines/pi/__tests__/first-class-context.test.ts",
  "src/engines/pi/__tests__/first-class-e2e.test.ts",
  "src/engines/pi/__tests__/first-class-evidence.test.ts",
  "src/engines/pi/__tests__/first-class-gate.test.ts",
  "src/engines/pi/__tests__/first-class-guards.test.ts",
  "src/engines/pi/__tests__/first-class-handoff.test.ts",
  "src/engines/pi/__tests__/first-class-latency.test.ts",
  "src/engines/pi/__tests__/first-class-lifecycle.test.ts",
  "src/engines/pi/__tests__/first-class-migration.test.ts",
  "src/engines/pi/__tests__/first-class-plugins.test.ts",
  "src/engines/pi/__tests__/first-class-receipts.test.ts",
  "src/engines/pi/__tests__/first-class-resources.test.ts",
  "src/engines/pi/__tests__/first-class-roles.test.ts",
  "src/engines/pi/__tests__/agents-md-codex-parity.test.ts",
  "src/engines/pi/__tests__/controls.test.ts",
  "src/engines/pi/__tests__/denials.test.ts",
  "src/engines/pi/__tests__/extension-load.test.ts",
  "src/engines/pi/__tests__/gated-units.test.ts",
  "src/engines/pi/__tests__/hook-bridge.test.ts",
  "src/engines/pi/__tests__/hook-placement.test.ts",
  "src/engines/pi/__tests__/knowledge-tools.test.ts",
  "src/engines/pi/__tests__/native-resources.test.ts",
  "src/engines/pi/__tests__/orchestrator-injection.test.ts",
  "src/engines/pi/__tests__/orphan-strip.test.ts",
  "src/engines/pi/__tests__/pi-owned-pin.test.ts",
  "src/engines/pi/__tests__/render.test.ts",
  "src/engines/pi/__tests__/runtime-version.test.ts",
  "src/engines/pi/__tests__/runtime.test.ts",
  "src/engines/pi/__tests__/session-state-manifest.test.ts",
  "src/engines/pi/__tests__/subagent.test.ts",
  "src/engines/pi/__tests__/trust.test.ts",
  "src/engines/pi/__tests__/render-syntax.test.ts",
  "src/engines/pi/__tests__/rust-tree.test.ts",
  "src/__tests__/native-hook-failclosed.test.ts",
];

/**
 * The hooks the frozen oracle replays natively: those `crates/ported.json` registers (all 22 at the
 * cutover; until then, a hook outside it has no native implementation to replay).
 */
export function manifestHooks(root = REPO_ROOT) {
  const manifest = JSON.parse(readFileSync(join(root, "crates", "ported.json"), "utf8"));
  return Object.keys(manifest.hooks ?? {}).sort();
}

/**
 * The crate that compares the Rust port with the TS. The cutover PR removes the TS oracle (R24,
 * D17 of 0057), so the post-cutover composition lints and tests the workspace without it.
 */
export const TS_ORACLE_CRATE = "navori-oracle-tests";

/**
 * The `cargo test` step's arguments. With NAVORI_NEXTEST=1 (CI, where the workflow installs
 * cargo-nextest) the same workspace runs under nextest, which runs every test binary at once
 * instead of one after another; the workspace has no doctests, the only thing nextest skips.
 * @param {NodeJS.ProcessEnv} env
 * @returns {string[]}
 */
export function cargoTestArgs(env = process.env) {
  const scope = ["--workspace", "--exclude", TS_ORACLE_CRATE, "--locked", "--no-fail-fast"];
  return env.NAVORI_NEXTEST === "1" ? ["nextest", "run", ...scope] : ["test", ...scope];
}

/**
 * The steps, in order. `env` is resolved when the step runs (the binary exists only after cargo).
 * A step with `sharded` runs once per oracle shard, in parallel, with `--shard i/n` appended.
 * @type {Array<{ name: string, cmd: string, args: string[], cwd?: string, env?: () => Record<string, string>, sharded?: boolean }>}
 */
export const STEPS = [
  { name: "cargo fmt", cmd: "cargo", args: ["fmt", "--all", "--check"] },
  {
    name: "cargo clippy",
    cmd: "cargo",
    args: [
      "clippy",
      "--workspace",
      "--exclude",
      TS_ORACLE_CRATE,
      "--all-targets",
      "--locked",
      "--",
      "-D",
      "warnings",
    ],
  },
  { name: "cargo test", cmd: "cargo", args: cargoTestArgs() },
  { name: "cargo build", cmd: "cargo", args: ["build", "-p", "navori-cli", "--locked"] },
  {
    name: "hook oracle",
    cmd: "node",
    args: ["scripts/js/hook-verdict-replay.mjs", "--impl", "rust", "--only", manifestHooks().join(",")],
    env: () => ({ NAVORI_RUST_BIN: BUILT_BINARY }),
    sharded: true,
  },
  {
    name: "artifact suites",
    cmd: "bun",
    args: ["run", "vitest", "run", ...ARTIFACT_SUITES],
    cwd: "packages/cli",
    env: () => ({ NAVORI_RUST_TREE: "1", NAVORI_RUST_BIN: BUILT_BINARY }),
  },
  { name: "check:links", cmd: "bun", args: ["run", "check:links"] },
  { name: "check:render", cmd: "bun", args: ["run", "check:render"] },
  { name: "check:assets", cmd: "bun", args: ["run", "check:assets"] },
  { name: "check:doc-budgets", cmd: "bun", args: ["run", "check:doc-budgets"] },
];

/** The env flag that leaves `cargo test` out of the run (CI runs it in the `rust-tests` jobs). */
export const SKIP_CARGO_TEST_ENV = "NAVORI_POST_CUTOVER_SKIP_CARGO_TEST";

/**
 * The steps a run executes: every step, or all but `cargo test` when SKIP_CARGO_TEST_ENV is "1".
 * @param {NodeJS.ProcessEnv} env
 * @returns {typeof STEPS}
 */
export function runSteps(env = process.env) {
  return env[SKIP_CARGO_TEST_ENV] === "1" ? STEPS.filter((s) => s.name !== "cargo test") : STEPS;
}

/**
 * Most hook-oracle shards at once. Each case also starts the native binary and its bash probes,
 * so one shard per core (10 on the reference machine) exhausted the native host-fact probe
 * deadline and turned cases into "native runtime deferred"; 5 shards ran clean (#1699).
 */
export const ORACLE_MAX_SHARDS = 5;

/** Parallel processes for the hook oracle: one per available core, at most `ORACLE_MAX_SHARDS`. */
export const ORACLE_SHARDS = Math.min(availableParallelism(), ORACLE_MAX_SHARDS);

/**
 * The host whose R18 budget applies.
 * @param {NodeJS.ProcessEnv} env
 * @returns {"ci" | "reference"}
 */
export function postCutoverHost(env = process.env) {
  return env.GITHUB_ACTIONS === "true" ? "ci" : "reference";
}

/**
 * The argument lists a step runs: one, or one per shard for a sharded step.
 * @param {{ args: string[], sharded?: boolean }} step
 * @param {number} shards
 * @returns {string[][]}
 */
export function stepInvocations(step, shards = ORACLE_SHARDS) {
  if (!step.sharded) return [step.args];
  return Array.from({ length: shards }, (_, i) => [...step.args, "--shard", `${i + 1}/${shards}`]);
}

/**
 * Whether a run passes R18: every step green and, on CI, the total under the budget. Off CI the
 * budget does not decide the verdict (#1920); `main` prints a warning instead.
 * @param {{ status: number }[]} steps
 * @param {number} seconds
 * @param {number} budget
 * @param {"ci" | "reference"} host
 */
export function postCutoverOk(steps, seconds, budget = postCutoverBudget("reference"), host = "reference") {
  return steps.every((s) => s.status === 0) && (host !== "ci" || seconds <= budget);
}

/**
 * Runs one invocation with inherited stdio; resolves to its exit status (1 when it cannot start
 * or ends on a signal).
 * @param {string} cmd
 * @param {string[]} args
 * @param {{ cwd: string, env: NodeJS.ProcessEnv }} options
 * @returns {Promise<number>}
 */
function runOnce(cmd, args, options) {
  return new Promise((done) => {
    const child = spawn(cmd, args, { ...options, stdio: "inherit" });
    child.on("error", () => done(1));
    child.on("close", (code) => done(code ?? 1));
  });
}

async function main(argv) {
  const keepGoing = argv.includes("--keep-going");
  const host = postCutoverHost();
  const budget = postCutoverBudget(host);
  // Prepare the frozen TS before cargo and outside the R18 clock (CI restores it from cache).
  let frozenEnv;
  try {
    frozenEnv = frozenStepEnv();
  } catch (err) {
    process.stderr.write(`frozen-ts: ${err instanceof Error ? err.message : String(err)}\n`);
    return 1;
  }
  const plan = runSteps();
  const skipped = STEPS.filter((s) => !plan.includes(s)).map((s) => s.name);
  const started = process.hrtime.bigint();
  const steps = [];
  for (const step of plan) {
    const invocations = stepInvocations(step);
    const shardNote = invocations.length > 1 ? ` (${invocations.length} shards)` : "";
    process.stdout.write(`check:post-cutover: ${step.name}${shardNote}\n`);
    const t0 = process.hrtime.bigint();
    const options = { cwd: join(REPO_ROOT, step.cwd ?? "."), env: { ...process.env, ...frozenEnv, ...step.env?.() } };
    const statuses = await Promise.all(invocations.map((args) => runOnce(step.cmd, args, options)));
    const status = statuses.find((code) => code !== 0) ?? 0;
    steps.push({ name: step.name, status, seconds: Number(process.hrtime.bigint() - t0) / 1e9 });
    if (status !== 0 && !keepGoing) break;
  }
  const seconds = Number(process.hrtime.bigint() - started) / 1e9;
  const complete = steps.length === plan.length;
  const ok = postCutoverOk(steps, seconds, budget, host) && complete;
  const result = {
    generatedAt: new Date().toISOString(),
    ok,
    host,
    seconds,
    budgetSeconds: budget,
    steps,
    skipped,
  };
  const dir = join(REPO_ROOT, ".navori", "state", "bench");
  mkdirSync(dir, { recursive: true });
  const stamped = join(dir, `post-cutover-${result.generatedAt.replace(/[:.]/g, "-")}.json`);
  writeFileSync(stamped, `${JSON.stringify(result, null, 2)}\n`);
  copyFileSync(stamped, join(dir, "post-cutover-latest.json"));
  for (const s of steps)
    process.stdout.write(`  ${s.status === 0 ? "ok  " : "FAIL"} ${s.name} ${s.seconds.toFixed(1)} s\n`);
  for (const name of skipped) process.stdout.write(`  skip ${name} (${SKIP_CARGO_TEST_ENV}=1)\n`);
  process.stdout.write(
    `check:post-cutover: ${ok ? "green" : "red"} in ${seconds.toFixed(1)} s (budget ${budget} s)\n`,
  );
  if (host !== "ci" && seconds > budget)
    process.stdout.write(
      `check:post-cutover: warning: over the ${budget} s local budget; CI enforces R18, so check the machine's load before blaming the suite\n`,
    );
  return ok ? 0 : 1;
}

const USAGE = "usage: node scripts/js/post-cutover-check.mjs [--keep-going]\n  Runs the post-cutover gate (cargo, hook oracle, artifact suites, docs checks), timed.\n  --keep-going  keep running after a red step\n  NAVORI_POST_CUTOVER_SKIP_CARGO_TEST=1 leaves out the cargo test step (CI runs it apart)\n  -h, --help    print this text and exit";

if (isMain(import.meta.url)) {
  exitOnHelp(process.argv.slice(2), USAGE);
  // #1944: heavy local job; the shards and the cargo steps nest under this lock.
  process.exitCode = await withHeavyLock({ cwd: REPO_ROOT, job: "check:post-cutover" }, () =>
    main(process.argv.slice(2)),
  );
}
