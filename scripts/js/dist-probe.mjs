import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, openSync, readFileSync, readSync, closeSync, realpathSync, rmSync, statSync, writeFileSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { LEGACY_PACKAGE, PLATFORMS, assemble, fetchLegacy, integrityOf, legacyPin, pack, workspaceVersion } from "./dist-assemble.mjs";
import { readCorpus } from "./hook-verdict-replay.mjs";
import { runRustHook } from "./rust-hook-adapter.mjs";
import { writeSignedAssets } from "./rust-replay-assets.mjs";
import { PERMANENT_DELEGATION } from "./rust-areas.mjs";
import { isMain } from "./is-main.mjs";

/**
 * Spec 0062 T7 (R84, R22; F43, F45): installs the assembled packages the way users will, on this
 * host's platform, and checks they answer. For npm, pnpm and bun, with and without install scripts:
 *
 *   - `navori --version` answers the binary's version, through the binary itself when the
 *     postinstall linked it, or through the JS launcher and Node when it did not;
 *   - `navori-native-hook` blocks a destructive command (a `guard-destructive` case of the corpus
 *     whose recorded verdict is a block);
 *   - a delegated subcommand reaches the frozen TS shipped in `legacy/`;
 *   - (npm) a global install whose postinstall npm blocked: doctor names the fix and `navori self-link`
 *     links the binary, or refuses clearly when `bin/` is read-only;
 *   - the binary, not the frozen TS, answered: with `NAVORI_TS_CLI` set to a stub, a delegated
 *     subcommand reaches the stub (`--version` alone cannot tell them apart in a release, where
 *     Cargo and the legacy carry the same version).
 *
 * One more scenario installs without the platform package (`--omit=optional`): `navori` is then the
 * frozen TS and `navori-native-hook` exits 127 so the hook prologue runs its shell body (R22).
 *
 *   node scripts/js/dist-probe.mjs [--binary <path>] [--managers npm,pnpm,bun] [--keep] [--npm <npm that blocks install scripts>]
 *                                  [--legacy-tarball <tgz> --legacy-pin <json>]
 *
 * The legacy package is the pinned one (`packaging/legacy.json`), downloaded from npm; a rehearsal
 * passes the tarball it just built with its pin, and the probe asserts the integrity matches.
 *
 * The binary defaults to NAVORI_RUST_BIN, else `target/debug/navori-rust`. Without pnpm on PATH it
 * runs the pinned `pnpm@PNPM_VERSION` through npx.
 */

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

/** The pnpm release the probe runs when none is installed. */
export const PNPM_VERSION = "12.16.1";

export const MANAGERS = ["npm", "pnpm", "bun"];

/**
 * How each manager installs the two tarballs, and whether its install leaves the native binary in
 * the bins (`linked`) or the JS launcher (pnpm's shims always run `node <bin>`, D53).
 *
 * `navori` pins its platform package to its own version as an optional dependency. When that
 * version is already on the registry, pnpm and bun fetch it from there and nest it under `navori`,
 * where the launcher finds it first, instead of reusing the local tarball as npm does (#1933). An
 * override pins the platform package to the tarball under test: `overrides` in package.json for
 * bun, and in `pnpm-workspace.yaml` (`files`) for pnpm, which does not read it from package.json.
 * @param {"npm" | "pnpm" | "bun"} manager
 * @param {boolean} scripts
 * @param {string[]} tarballs the main package, then the platform package
 * @param {string} [platformPackage] the platform package's name (`navori-<os>-<cpu>`)
 * @returns {{ argv: string[], manifest: Record<string, unknown>, linked: boolean, env?: Record<string, string>, files?: Record<string, string> }}
 */
export function installPlan(manager, scripts, tarballs, platformPackage) {
  const base = { name: "navori-dist-probe", version: "1.0.0", private: true };
  const local = platformPackage === undefined ? undefined : `file:${tarballs.at(-1)}`;
  switch (manager) {
    case "npm":
      return {
        argv: ["npm", "install", "--no-audit", "--no-fund", ...(scripts ? [] : ["--ignore-scripts"]), ...tarballs],
        manifest: base,
        linked: scripts,
      };
    case "pnpm":
      // pnpm matches `allowBuilds: navori` against registry packages only; a local tarball's id is
      // `navori@file:<path>`, so the probe allows every build of its throwaway project instead.
      return {
        argv: ["pnpm", "add", ...(scripts ? [] : ["--ignore-scripts"]), ...tarballs],
        manifest: base,
        linked: false,
        ...(scripts ? { env: { PNPM_CONFIG_DANGEROUSLY_ALLOW_ALL_BUILDS: "true" } } : {}),
        ...(local === undefined ? {} : { files: { "pnpm-workspace.yaml": `overrides:\n  ${platformPackage}: ${JSON.stringify(local)}\n` } }),
      };
    case "bun":
      // bun blocks dependency scripts unless the project trusts the package.
      return {
        argv: ["bun", "add", ...(scripts ? [] : ["--ignore-scripts"]), ...tarballs],
        manifest: {
          ...base,
          ...(scripts ? { trustedDependencies: ["navori"] } : {}),
          ...(local === undefined ? {} : { overrides: { [platformPackage]: local } }),
        },
        linked: scripts,
      };
    default:
      throw new Error(`unknown manager ${manager}`);
  }
}

/**
 * The npm the global-install scenarios run: `--npm`, else NAVORI_DIST_NPM, else the `npm` on PATH. It
 * must block install scripts that `allowScripts` does not cover (npm 12; 11.x only warns and still runs
 * them): the scenario fails, never passes, when it does not. CI provisions npm 12.2.3 and points here.
 * @param {string | undefined} [flag]
 */
export function blockingNpm(flag, env = process.env) {
  return flag ?? env.NAVORI_DIST_NPM ?? "npm";
}

/** The global-install scenarios, run when npm is among the managers: scripts blocked, then also with a read-only `bin/`. */
export const BLOCKED_SCENARIOS = ["npm-allow-scripts-blocked", "npm-allow-scripts-blocked-readonly"];

/**
 * The global-install scenarios that apply to `managers`: only npm blocks install scripts by default
 * (allowScripts) and has a global prefix whose bins the user can fix with `navori self-link`.
 * @param {string[]} managers
 * @returns {string[]}
 */
export function blockedScenarios(managers) {
  return managers.includes("npm") ? BLOCKED_SCENARIOS : [];
}

/**
 * A global install into a throwaway prefix through `npm`, WITHOUT `--ignore-scripts`:
 * it is npm's own policy that skips the postinstall, which `checkBlocked` verifies before it goes on.
 * @param {string} npm the npm binary (see {@link blockingNpm})
 * @param {string} prefix
 * @param {string[]} tarballs
 * @returns {string[]}
 */
export function blockedInstallArgv(npm, prefix, tarballs) {
  return [npm, "install", "--global", "--prefix", prefix, "--no-audit", "--no-fund", ...tarballs];
}

/** Whether a file starts with `#!`, i.e. is still the JS launcher rather than the binary. */
export function isScript(file) {
  const fd = openSync(file, "r");
  try {
    const head = Buffer.alloc(2);
    return readSync(fd, head, 0, 2, 0) === 2 && head.toString("latin1") === "#!";
  } finally {
    closeSync(fd);
  }
}

/** What the stub TS of the lane check prints. */
export const STUB_MARK = "navori-dist-probe-stub-ts";

/**
 * Writes a stand-in TS CLI that only prints {@link STUB_MARK}, for `NAVORI_TS_CLI`.
 * @param {string} dir
 * @returns {string} the script path
 */
export function writeStubCli(dir) {
  const file = join(dir, "stub-ts.js");
  writeFileSync(file, `process.stdout.write(${JSON.stringify(`${STUB_MARK}\n`)});\n`);
  return file;
}

/**
 * Who answered a delegated subcommand run with `NAVORI_TS_CLI` set to the stub, independent of the
 * versions (which are equal in a release): the binary delegates to `NAVORI_TS_CLI` (the launcher
 * keeps a value the caller set), while the launcher without a binary runs the packaged frozen TS
 * directly and never reads it.
 * @param {boolean} native whether this install has the binary
 * @param {string} output stdout and stderr of that run
 * @returns {string | undefined} the failure, if the wrong lane answered
 */
export function laneFailure(native, output) {
  const stub = output.includes(STUB_MARK);
  if (native && !stub) {
    return "a delegated subcommand ignored NAVORI_TS_CLI: the frozen TS answered instead of the binary";
  }
  if (!native && stub) {
    return "without a binary, a delegated subcommand ran NAVORI_TS_CLI instead of the packaged frozen TS";
  }
  return undefined;
}

/**
 * The subcommand that must delegate: a whole-subtree permanent delegation, else an unknown one (F45).
 * Retired entries are answered by `retired.rs` (exit 1) and flag-only entries leave the command
 * native, so neither reaches the TS and neither can prove delegation.
 * @param {ReadonlyArray<import("./rust-areas.mjs").Delegation>} [list]
 */
export function delegationProbe(list = PERMANENT_DELEGATION) {
  const entry = list.find((e) => e.subtree === true && !/retired\.rs/.test(e.reason));
  return entry === undefined ? ["__navori-dist-probe"] : [...entry.path, "--help"];
}

/** A corpus case the binary must block: `guard-destructive`, Claude, outside a repo, exit 2. */
export function blockingCase(corpus = readCorpus()) {
  const found = corpus.find(
    (c) =>
      c.hook === "guard-destructive.sh" &&
      c.engine === "claude" &&
      c.cwdKind === "none" &&
      (c.args ?? []).length === 0 &&
      (c.fixture ?? []).length === 0 &&
      Object.keys(c.envDelta).length === 0 &&
      c.expected.off.status === 2,
  );
  if (found === undefined) throw new Error("the corpus has no blocking guard-destructive case");
  return found;
}

/**
 * The PATH the hook check runs under: Node's directory and the system's. The probe tests that the
 * package delivers a native verdict; which host tools the binary accredits (a Homebrew `jq` on
 * GitHub's macOS images is not, so the hook defers to its shell body) is the hooks flow's matrix.
 */
export function hookPath(node = process.execPath) {
  return [dirname(node), "/usr/bin", "/bin", "/usr/sbin", "/sbin"].join(delimiter);
}

/**
 * Extra host-fact probe budget for every native hook run of the probe: the binary's test knob
 * (`PROBE_EXTRA_MS_VAR` in crates/navori-cli/src/hook_facts.rs), at its cap. On the slow
 * macos-15-intel runner even a warm run can exhaust the fixed budget ("hook is ineligible: probe
 * deadline expired", #1941). The probe checks that the package delivers a native verdict, not
 * latency (latency is R17), the same reason the verdict oracle sets it.
 */
export const PROBE_BUDGET_ENV = { NAVORI_TEST_HOOK_PROBE_EXTRA_MS: "5000" };

/**
 * Runs `run` once, discards that result, and returns the second. On a cold macOS runner the first
 * runs of a freshly installed binary can exhaust its fixed host-fact probe budget twice in a row
 * ("probe deadline expired", darwin-x64). The probe checks that the package delivers a native
 * verdict, not cold-start latency, so the hook it counts runs warm, with {@link PROBE_BUDGET_ENV}.
 * @template T
 * @param {() => T} run
 * @returns {T}
 */
export function afterWarmUp(run) {
  run();
  return run();
}

/**
 * Runs the RENDERED hook script (its native-runtime prologue looks up `navori-rust` on PATH) with
 * `node_modules/.bin` first, `NAVORI_HOOK_IMPL=rust`, and checks that the native runtime answered:
 * the block verdict, and not the "unavailable or deferred" message. Times the second (warm) run.
 * @returns {{ failures: string[], ms: number }}
 */
export function hookPrologue({ bins, script, input }) {
  const cwd = mkdtempSync(join(tmpdir(), "navori-probe-prologue-"));
  try {
    const run = () => {
      const started = performance.now();
      const result = spawnSync("bash", [script], {
        cwd,
        input,
        encoding: "utf8",
        env: { PATH: [bins, hookPath()].join(delimiter), NAVORI_HOOK_IMPL: "rust", NAVORI_AUDITS_ROOT: join(cwd, "no-audits"), ...PROBE_BUDGET_ENV },
        timeout: 60_000,
      });
      return { result, ms: performance.now() - started };
    };
    const { result, ms } = afterWarmUp(run);
    const failures = [];
    if (result.stderr.includes("native runtime unavailable or deferred") || result.status !== 2) {
      failures.push(`the rendered hook prologue did not reach the native runtime (exit ${result.status}): ${result.stderr.trim().slice(0, 300)}`);
    }
    return { failures, ms };
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

/** The program and leading arguments for a manager, with pnpm through npx when not installed. */
function managerCommand(argv) {
  const [name, ...rest] = argv;
  if (name === "pnpm" && !onPath("pnpm")) return ["npx", "-y", `pnpm@${PNPM_VERSION}`, ...rest];
  return argv;
}

function onPath(name) {
  return (process.env.PATH ?? "").split(delimiter).some((dir) => {
    try {
      return readdirSync(dir).includes(name);
    } catch {
      return false;
    }
  });
}

/**
 * The platform binary the launcher runs: `<pkg>/bin/navori` resolved from the real `navori`
 * directory, as `packaging/npm/lib/launcher.js` does. Undefined when it does not resolve.
 * @param {string} project
 * @param {string} platformPackage
 * @returns {string | undefined}
 */
export function resolvedBinary(project, platformPackage) {
  try {
    const root = realpathSync(join(project, "node_modules", "navori"));
    return createRequire(join(root, "package.json")).resolve(`${platformPackage}/bin/navori`);
  } catch {
    return undefined;
  }
}

/**
 * Checks one installed project. Returns the failures (empty when it answers as expected).
 * @param {{ project: string, version: string, legacyVersion: string, native: boolean, linked: boolean, hooks: string, binary?: string, platformPackage?: string }} s
 */
export function checkInstall({ project, version, legacyVersion, native, linked, hooks, binary, platformPackage, timings = [] }) {
  const failures = [];
  if (native && binary !== undefined && platformPackage !== undefined) {
    const found = resolvedBinary(project, platformPackage);
    if (found === undefined || !readFileSync(found).equals(readFileSync(binary))) {
      failures.push(`navori resolves ${platformPackage} to ${found ?? "nothing"}, not the binary under test (a registry copy?)`);
    }
  }
  const bins = join(project, "node_modules", ".bin");
  // The installed package alone decides where delegation goes.
  const env = { ...process.env };
  delete env.NAVORI_TS_CLI;
  delete env.NAVORI_DELEGATED;
  const run = (bin, args) =>
    spawnSync(join(bins, bin), args, { cwd: project, encoding: "utf8", env, timeout: 60_000 });

  const own = run("navori", ["--version"]);
  const expected = native ? version : legacyVersion;
  // The frozen TS prints through consola, which prefixes `[log] ` under CI: its last word counts.
  if (own.status !== 0 || own.stdout.trim().split(/\s+/).at(-1) !== expected) {
    failures.push(`navori --version answered ${JSON.stringify(own.stdout.trim())} (exit ${own.status}), expected ${expected}`);
  }
  // `--version` cannot tell the binary from the frozen TS once both carry the release version.
  const stubDir = mkdtempSync(join(tmpdir(), "navori-probe-stub-"));
  try {
    const lane = spawnSync(join(bins, "navori"), delegationProbe(), {
      cwd: project,
      encoding: "utf8",
      env: { ...env, NAVORI_TS_CLI: writeStubCli(stubDir) },
      timeout: 60_000,
    });
    const wrong = laneFailure(native, `${lane.stdout}${lane.stderr}`);
    if (wrong !== undefined) failures.push(wrong);
  } finally {
    rmSync(stubDir, { recursive: true, force: true });
  }
  // Linked (npm/bun with scripts): every bin, `navori-rust` included, IS the binary, not a script.
  for (const name of ["navori", "navori-native-hook", "navori-rust"]) {
    const launcher = join(project, "node_modules", "navori", "bin", name);
    if (native && isScript(launcher) === linked) {
      failures.push(linked ? `the postinstall did not link the binary into ${name}` : `${name} is not the JS launcher`);
    }
  }

  const hook = join(project, "node_modules", ".bin", "navori-native-hook");
  if (native) {
    const c = blockingCase();
    const cwd = mkdtempSync(join(tmpdir(), "navori-probe-cwd-"));
    try {
      const result = afterWarmUp(() =>
        runRustHook({
          binary: hook,
          script: join(hooks, ".claude", "hooks", c.hook),
          input: c.input,
          cwd,
          env: { PATH: hookPath(), NAVORI_AUDITS_ROOT: join(cwd, "no-audits"), ...PROBE_BUDGET_ENV },
        }),
      );
      if (!result.available || result.status !== 2) {
        // The adapter keeps a deferral's stderr to itself; one direct run says why.
        const again = spawnSync(hook, ["hook", "--via-script", join(hooks, ".claude", "hooks", c.hook)], {
          cwd,
          input: c.input,
          encoding: "utf8",
          env: { ...process.env, PATH: hookPath(), NAVORI_HOOK_IMPL: "rust", NAVORI_AUDITS_ROOT: join(cwd, "no-audits"), ...PROBE_BUDGET_ENV },
        });
        failures.push(
          `navori-native-hook did not block a destructive command: ${JSON.stringify(result.available ? { status: result.status } : result)}; stderr: ${again.stderr.trim().slice(0, 300)}`,
        );
      }
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
    const prologue = hookPrologue({ bins, script: join(hooks, ".claude", "hooks", c.hook), input: c.input });
    failures.push(...prologue.failures);
    timings.push(`${prologue.ms.toFixed(1)} ms per rendered hook`);
    const delegated = run("navori", delegationProbe());
    const text = `${delegated.stdout}${delegated.stderr}`;
    if ([69, 70].includes(delegated.status ?? -1) || !text.includes(`v${legacyVersion}`)) {
      failures.push(`a delegated subcommand did not reach the frozen TS v${legacyVersion} (exit ${delegated.status})`);
    }
  } else {
    for (const name of ["navori-native-hook", "navori-rust"]) {
      const result = spawnSync(join(bins, name), ["hook"], { cwd: project, input: "", encoding: "utf8" });
      if (result.status !== 127) failures.push(`${name} without a binary exited ${result.status}, expected 127`);
    }
  }
  return failures;
}

/**
 * Checks a global install whose postinstall npm blocked: doctor names the cause and the fix, then
 * `navori self-link` turns the three bins into the binary (a rerun changes nothing), or, with a
 * read-only `bin/`, refuses clearly and leaves every bin the JS launcher. Returns the failures.
 * @param {{ prefix: string, platform: string, installOutput: string, legacyVersion: string, readOnly: boolean }} s
 * @returns {string[]}
 */
export function checkBlocked({ prefix, platform, installOutput, legacyVersion, readOnly, npm }) {
  const failures = [];
  const pkgBin = join(prefix, "lib", "node_modules", "navori", "bin");
  const names = ["navori", "navori-native-hook", "navori-rust"];
  const scripts = () => names.map((n) => isScript(join(pkgBin, n)));
  const env = { ...process.env, PATH: [join(prefix, "bin"), process.env.PATH ?? "", hookPath()].join(delimiter) };
  delete env.NAVORI_TS_CLI;
  delete env.NAVORI_DELEGATED;
  const cwd = mkdtempSync(join(tmpdir(), "navori-probe-blocked-"));
  const run = (args) => spawnSync(args[0], args.slice(1), { cwd, encoding: "utf8", env, timeout: 120_000 });
  try {
    // Without this the scenario tests nothing: npm must really have skipped the postinstall.
    if (!scripts().every(Boolean) || installOutput.includes("navori postinstall:")) {
      return [`${npm} ${spawnSync(npm, ["--version"], { encoding: "utf8" }).stdout.trim()} did not block the postinstall for a global install (bins are not the JS launcher, or it printed 'navori postinstall:'): point --npm or NAVORI_DIST_NPM at an npm that blocks install scripts (npm 12)`];
    }
    if (run(["git", "init", "-q"]).status !== 0 || run(["navori", "init", "--yes"]).status !== 0) {
      return ["navori init --yes failed in the fixture project"];
    }
    const doctor = () => {
      const r = run(["navori", "doctor"]);
      return `${r.stdout}${r.stderr}`;
    };
    // Only the note's own line: the rest of doctor's output legitimately names `@navori/core`.
    const noteOf = (output) => output.split("\n").find((line) => /lanzador de Node|Node launcher/.test(line)) ?? "";
    const before = noteOf(doctor());
    for (const part of ["allow-scripts=navori", `navori-${platform}`, "navori self-link"]) {
      if (!before.includes(part)) failures.push(`doctor, before: the launcher note lacks ${JSON.stringify(part)}`);
    }
    if (before.includes("npm rebuild") || before.includes("@navori/")) failures.push("doctor, before: the note still suggests 'npm rebuild' or '@navori/'");

    let restore = () => {};
    if (readOnly) {
      if (process.getuid?.() === 0) {
        // Root ignores the mode, so there is nothing to refuse: say so instead of passing silently.
        console.warn("npm-allow-scripts-blocked (read-only): skipped, running as root ignores the read-only bin/");
        return failures;
      }
      chmodSync(pkgBin, 0o555);
      restore = () => chmodSync(pkgBin, 0o755);
    }
    try {
      const link = run(["navori", "self-link"]);
      if (readOnly) {
        if (link.status === 0 || !/read-only/.test(link.stderr)) failures.push(`self-link on a read-only bin/ answered exit ${link.status}: ${link.stderr.trim().slice(0, 200)}`);
        if (!scripts().every(Boolean)) failures.push("self-link changed a bin of a read-only bin/");
        if (!noteOf(doctor()).includes("allow-scripts=navori")) failures.push("doctor, after the refusal: the note is gone");
        return failures;
      }
      if (link.status !== 0) return [...failures, `navori self-link exit ${link.status}: ${`${link.stdout}${link.stderr}`.trim().slice(0, 300)}`];
      if (scripts().some(Boolean)) failures.push("self-link left a bin as the JS launcher");
      const found = run(["sh", "-c", "command -v navori-rust"]).stdout.trim();
      if (found === "" || isScript(found)) failures.push(`navori-rust on PATH is not the binary: ${found || "absent"}`);
      const stray = readdirSync(pkgBin).filter((entry) => entry.endsWith(".tmp"));
      if (stray.length > 0) failures.push(`self-link left ${stray.join(", ")}`);
      const delegated = run(["navori", ...delegationProbe()]);
      if ([69, 70].includes(delegated.status ?? -1) || !`${delegated.stdout}${delegated.stderr}`.includes(`v${legacyVersion}`)) {
        failures.push(`after self-link a delegated subcommand did not reach the frozen TS v${legacyVersion} (exit ${delegated.status})`);
      }
      const stamp = () => names.map((n) => statSync(join(pkgBin, n)).mtimeMs).join(",");
      const stamped = stamp();
      const again = run(["navori", "self-link"]);
      if (again.status !== 0 || !/ya es el binario|already the native binary/.test(again.stdout) || stamp() !== stamped) {
        failures.push(`self-link again did not report and leave the bins alone (exit ${again.status}): ${again.stdout.trim()}`);
      }
      if (noteOf(doctor()) !== "") failures.push("doctor, after: still warns about the Node launcher");
      return failures;
    } finally {
      restore();
    }
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

function parseArgs(argv) {
  const options = { npm: blockingNpm(), binary: process.env.NAVORI_RUST_BIN || join(REPO_ROOT, "target", "debug", "navori-rust"), managers: MANAGERS, keep: false, legacyTarball: undefined, legacyPin: undefined };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === "--keep") {
      options.keep = true;
      continue;
    }
    const value = argv[++i];
    if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`);
    if (flag === "--binary") options.binary = resolve(value);
    else if (flag === "--legacy-tarball") options.legacyTarball = resolve(value);
    else if (flag === "--legacy-pin") options.legacyPin = resolve(value);
    else if (flag === "--npm") options.npm = value.includes("/") ? resolve(value) : value;
    else if (flag === "--managers") {
      options.managers = value.split(",");
      const unknown = options.managers.filter((m) => !MANAGERS.includes(m));
      if (unknown.length > 0) throw new Error(`unknown manager ${unknown.join(", ")}`);
    } else throw new Error(`unknown option ${flag}`);
  }
  return options;
}

function main(argv) {
  const options = parseArgs(argv);
  const platform = `${process.platform}-${process.arch}`;
  if (!PLATFORMS.includes(platform)) throw new Error(`${platform} has no binary package; run the probe on ${PLATFORMS.join(", ")}`);
  if ((options.legacyTarball === undefined) !== (options.legacyPin === undefined)) {
    throw new Error("--legacy-tarball and --legacy-pin go together");
  }
  const pin = legacyPin(options.legacyPin);
  const version = workspaceVersion();
  const root = mkdtempSync(join(tmpdir(), "navori-dist-probe-"));
  try {
    const dist = join(root, "dist");
    mkdirSync(dist);
    const legacyTarball = options.legacyTarball ?? fetchLegacy(pin, dist);
    const legacyIntegrity = integrityOf(legacyTarball);
    const dirs = assemble({ out: dist, binaries: { [platform]: options.binary }, legacyTarball, pin, version });
    const main = pack(dirs.main, dist);
    const plat = pack(dirs.platforms[platform], dist);
    const hooks = writeSignedAssets(join(root, "hooks"));

    /** @type {Array<{ name: string, failures: string[] }>} */
    const results = [];
    const timingsBy = {};
    const scenario = (name, argv, manifest, check, extraEnv = {}, files = {}) => {
      const project = join(root, name);
      mkdirSync(project);
      writeFileSync(join(project, "package.json"), `${JSON.stringify(manifest, null, 2)}\n`);
      for (const [file, text] of Object.entries(files)) writeFileSync(join(project, file), text);
      const [cmd, ...args] = managerCommand(argv);
      const install = spawnSync(cmd, args, { cwd: project, encoding: "utf8", timeout: 300_000, env: { ...process.env, ...extraEnv } });
      const failures = install.status === 0 ? check(project, `${install.stdout}${install.stderr}`) : [`${argv.slice(0, 2).join(" ")} failed (exit ${install.status}): ${(install.stderr || install.stdout || String(install.error ?? "")).trim().slice(-400)}`];
      results.push({ name, failures });
    };
    const platformPackage = `navori-${platform}`;
    for (const manager of options.managers) {
      for (const scripts of [true, false]) {
        const plan = installPlan(manager, scripts, [main, plat], platformPackage);
        scenario(
          `${manager}-${scripts ? "scripts" : "no-scripts"}`,
          plan.argv,
          plan.manifest,
          (project) => checkInstall({ project, version, legacyVersion: pin.version, native: true, linked: plan.linked, hooks, binary: options.binary, platformPackage, timings: (timingsBy[`${manager}-${scripts ? "scripts" : "no-scripts"}`] ??= []) }),
          plan.env,
          plan.files,
        );
      }
    }
    for (const name of blockedScenarios(options.managers)) {
      const prefix = join(root, `${name}-prefix`);
      // The user's own npm config (an `allow-scripts` for navori, say) would defeat the scenario: install under npm's defaults.
      const noConfig = join(root, `${name}.npmrc`);
      const noGlobal = join(root, `${name}-global.npmrc`);
      writeFileSync(noConfig, "");
      writeFileSync(noGlobal, "");
      scenario(
        name,
        blockedInstallArgv(options.npm, prefix, [main, plat]),
        { name: "navori-dist-probe", version: "1.0.0", private: true },
        (_project, installOutput) => checkBlocked({ prefix, platform, installOutput, legacyVersion: pin.version, readOnly: name.endsWith("-readonly"), npm: options.npm }),
        { npm_config_userconfig: noConfig, npm_config_globalconfig: noGlobal },
      );
    }
    scenario("npm-no-binary", ["npm", "install", "--no-audit", "--no-fund", "--omit=optional", main], { name: "navori-dist-probe", version: "1.0.0", private: true }, (project) =>
      checkInstall({ project, version, legacyVersion: pin.version, native: false, linked: false, hooks }),
    );

    for (const r of results) {
      process.stdout.write(`  ${r.failures.length === 0 ? "ok  " : "FAIL"} ${r.name}\n`);
      for (const f of r.failures) process.stdout.write(`       ${f}\n`);
      for (const t of timingsBy[r.name] ?? []) process.stdout.write(`       ${t}\n`);
    }
    // assemble() already refuses a mismatch; the report states it.
    results.push({
      name: `legacy ${LEGACY_PACKAGE}@${pin.version} integrity matches the pin`,
      failures: legacyIntegrity === pin.integrity ? [] : [`integrity ${legacyIntegrity} != pinned ${pin.integrity}`],
    });
    process.stdout.write(`  ${results.at(-1).failures.length === 0 ? "ok  " : "FAIL"} ${results.at(-1).name}\n`);
    const ok = results.every((r) => r.failures.length === 0);
    process.stdout.write(`dist-probe: ${platform} ${ok ? "green" : "red"} (${results.length} installs)\n`);
    return ok ? 0 : 1;
  } finally {
    if (options.keep) process.stdout.write(`dist-probe: kept ${root}\n`);
    else rmSync(root, { recursive: true, force: true });
  }
}

if (isMain(import.meta.url)) {
  try {
    process.exitCode = main(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`dist-probe: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
