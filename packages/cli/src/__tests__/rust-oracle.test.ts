import { afterEach, describe, expect, it } from "vitest";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createHash } from "node:crypto";

/**
 * Spec 0057 R8-R10 / D5 - the differential oracle (`scripts/js/rust-oracle.mjs`). The real
 * TS-vs-Rust run is `bun run oracle:rust`; here only stub runners and fixed strings, so nothing
 * needs `dist/` or a Rust build.
 */

interface Runner {
  cmd: string;
  args: string[];
  version: string;
}
interface Difference {
  kind: string;
  detail: string;
}
interface OracleCase {
  id: string;
  fixture: string;
  args: string[];
  env?: Record<string, string>;
  mask?: string[];
  native?: boolean;
  files?: Record<string, string>;
  setup?: unknown[];
  readonly?: string[];
  note?: string;
  known?: { issue: string; kinds: string[]; why: string };
}
interface Rule {
  name: string;
  token: string;
}
interface Oracle {
  RULES: Rule[];
  EMBEDDED_CORE: string;
  FIXTURES_DIR: string;
  REPO_SPECS_FIXTURE: string;
  selectsNative: (
    manifest: { commands: Array<{ path: string[]; flags?: string[] }> },
    args: string[],
  ) => boolean;
  CASES_DIR: string;
  RECORDINGS_DIR: string;
  stubEnv: (work: string, tools: string[], pathValue: string) => Record<string, string>;
  readAreaCases: (dir: string) => OracleCase[];
  normalizeText: (text: string, workDirs?: readonly string[]) => string;
  maskSide: (
    text: string,
    side: "ts" | "rust",
    ctx: { tsVersion: string; rustVersion: string; tsCli: string; selfCheck?: boolean },
    where: { stream: "stdout" | "stderr" | "file"; mask: string[] },
  ) => string;
  compareOutcomes: (
    ts: {
      status: number | null;
      signal: string | null;
      stdout: Buffer;
      stderr: Buffer;
      trees: Record<string, never>;
    },
    rust: {
      status: number | null;
      signal: string | null;
      stdout: Buffer;
      stderr: Buffer;
      trees: Record<string, never>;
    },
    ctx: { tsVersion: string; rustVersion: string; tsCli: string },
    mask?: string[],
  ) => Difference[];
  loadCases: () => OracleCase[];
  copyFixture: (from: string, to: string) => void;
  applyFixtureManifest: (fixtureDir: string, work: string, now: number) => void;
  relativeTime: (relative: string, now: number) => number;
  FIXTURE_MANIFEST: string;
  snapshotTree: (
    root: string,
    skip?: (rel: string, type: "file" | "dir" | "symlink") => boolean,
  ) => Map<string, unknown>;
  dropEmptyCodexDir: (home: Map<string, unknown>) => Map<string, unknown>;
  skipHomeNoise: (rel: string) => boolean;
  dropEmptyHomeDirs: (home: Map<string, unknown>) => Map<string, unknown>;
  antiRollbackCases: (cliVersion: string) => OracleCase[];
  ANTI_ROLLBACK_LEVELS: string[];
  ANTI_ROLLBACK_OPS: string[];
  runCase: (
    testCase: OracleCase,
    opts: {
      ts: Runner;
      rust: Runner;
      tsCli: string;
      base: string;
      selfCheck?: boolean;
      binDir?: string;
    },
  ) => { id: string; exit: number | null; differences: Difference[]; known: Difference[] };
  runCaseOrSetupFailure: (
    testCase: OracleCase,
    opts: {
      ts: Runner;
      rust: Runner;
      tsCli: string;
      base: string;
    },
  ) => { id: string; exit: number | null; differences: Difference[] };
  isSmallRun: (argv: string[], cases?: OracleCase[]) => boolean;
  SMALL_RUN_CASES: number;
  withWorktreeLock: <T>(
    fn: () => Promise<T> | T,
    opts?: { file?: string; cwd?: string; env?: NodeJS.ProcessEnv; wait?: () => Promise<void> },
  ) => Promise<T>;
  runCases: (
    cases: OracleCase[],
    opts: { ts: Runner; rust: Runner; tsCli: string; tmpRoot?: string },
  ) => Array<{ id: string; exit: number | null; differences: Difference[] }>;
}

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..", "..", "..", "..");
const oracle = (await import(
  pathToFileURL(resolve(here, "..", "..", "..", "..", "scripts", "js", "rust-oracle.mjs")).href
)) as Oracle;

const dirs: string[] = [];
const tmp = (): string => {
  const dir = mkdtempSync(join(tmpdir(), "navori-oracle-test-"));
  dirs.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** A runner that executes `body` with `sh`, in the case's repo dir. */
function stub(dir: string, name: string, body: string): Runner {
  const path = join(dir, name);
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
  return { cmd: path, args: [], version: "1.0.0" };
}

/** The 8-hex managed-block hash of a body: sha1 over CRLF-normalised text without trailing whitespace. */
function computeManagedHash(body: string): string {
  return createHash("sha1")
    .update(body.replace(/\r\n?/g, "\n").replace(/\s+$/, ""), "utf-8")
    .digest("hex")
    .slice(0, 8);
}

describe("rust oracle: small runs skip the heavy lock (#2019)", () => {
  const cases = Array.from({ length: 12 }, (_, n) => ({
    id: `area:case-${n}`,
    fixture: "f",
    args: [],
  }));

  it("is small only with --only selecting 1 to SMALL_RUN_CASES cases", () => {
    expect(oracle.SMALL_RUN_CASES).toBe(10);
    expect(oracle.isSmallRun(["--only", "case-1,case-2"], cases)).toBe(true);
    // case-1 also matches case-10 and case-11: three cases.
    expect(oracle.isSmallRun(["--only", "case-1"], cases)).toBe(true);
    expect(oracle.isSmallRun([], cases)).toBe(false);
    expect(oracle.isSmallRun(["--only", "area:"], cases)).toBe(false);
    expect(oracle.isSmallRun(["--only", "nothing"], cases)).toBe(false);
  });

  // Two runs of one worktree share target/frozen-ts and the cargo target: the worktree lock keeps
  // them one at a time even without the machine-wide lock; other worktrees never wait on it.
  const tick = (): Promise<void> => new Promise((done) => setImmediate(done));

  it("runs two concurrent runs of one worktree one after the other", async () => {
    const file = join(tmp(), "navori-oracle.lock");
    const order: string[] = [];
    let finishFirst = (): void => {};
    let waits = 0;
    const first = oracle.withWorktreeLock(
      async () => {
        order.push("first:start");
        await new Promise<void>((done) => (finishFirst = done));
        order.push("first:end");
      },
      { file, cwd: root, env: {} },
    );
    await tick();
    const second = oracle.withWorktreeLock(
      () => {
        order.push("second");
      },
      {
        file,
        cwd: root,
        env: {},
        wait: () => {
          waits += 1;
          if (waits === 1) finishFirst();
          return tick();
        },
      },
    );
    await Promise.all([first, second]);
    expect(order).toEqual(["first:start", "first:end", "second"]);
    expect(waits).toBeGreaterThan(0);
  });

  it("lets runs of different worktrees hold their locks at the same time", async () => {
    const order: string[] = [];
    let finishFirst = (): void => {};
    const first = oracle.withWorktreeLock(
      async () => {
        order.push("a:start");
        await new Promise<void>((done) => (finishFirst = done));
        order.push("a:end");
      },
      { file: join(tmp(), "navori-oracle.lock"), cwd: root, env: {} },
    );
    await tick();
    await oracle.withWorktreeLock(
      () => {
        order.push("b");
      },
      {
        file: join(tmp(), "navori-oracle.lock"),
        cwd: root,
        env: {},
        wait: () => {
          throw new Error("must not wait");
        },
      },
    );
    finishFirst();
    await first;
    expect(order).toEqual(["a:start", "b", "a:end"]);
  });
});

describe("rust oracle", () => {
  const homeSnapshot = (home: string): string[] =>
    [
      ...oracle.dropEmptyCodexDir(oracle.snapshotTree(home, (rel) => rel === ".codex/tmp")).keys(),
    ].sort();

  it("un HOME con solo .codex/tmp no deja entrada .codex en el snapshot", () => {
    const home = tmp();
    mkdirSync(join(home, ".codex", "tmp", "arg0-abc"), { recursive: true });
    writeFileSync(join(home, ".codex", "tmp", "arg0-abc", "x"), "scratch");
    expect(homeSnapshot(home)).toEqual([]);
  });

  it("un HOME con .codex/config.toml conserva .codex y el archivo", () => {
    const home = tmp();
    mkdirSync(join(home, ".codex", "tmp"), { recursive: true });
    writeFileSync(join(home, ".codex", "config.toml"), "model = 'x'\n");
    expect(homeSnapshot(home)).toEqual([".codex", ".codex/config.toml"]);
  });

  it("un HOME con solo el estado de gh no deja .local en el snapshot", () => {
    const home = tmp();
    mkdirSync(join(home, ".local", "state", "gh"), { recursive: true });
    writeFileSync(join(home, ".local", "state", "gh", "device-id"), "abc");
    const keys = [
      ...oracle.dropEmptyHomeDirs(oracle.snapshotTree(home, oracle.skipHomeNoise)).keys(),
    ];
    expect(keys).toEqual([]);
  });

  it("un HOME con otro archivo bajo .local/state lo sigue comparando", () => {
    const home = tmp();
    mkdirSync(join(home, ".local", "state", "gh"), { recursive: true });
    writeFileSync(join(home, ".local", "state", "gh", "device-id"), "abc");
    writeFileSync(join(home, ".local", "state", "navori.log"), "x");
    const keys = [
      ...oracle.dropEmptyHomeDirs(oracle.snapshotTree(home, oracle.skipHomeNoise)).keys(),
    ].sort();
    expect(keys).toEqual([".local", ".local/state", ".local/state/navori.log"]);
  });

  it("una falla de setup es una diferencia de ese caso y el siguiente caso corre", () => {
    const dir = tmp();
    const base = tmp();
    const ts = stub(
      dir,
      "ts.sh",
      `[ "$1" = boom ] && { echo 'setup rejected' >&2; exit 1; }; printf 'out\\n'`,
    );
    const rust = stub(dir, "rust.sh", `printf 'out\\n'`);
    const opts = { ts, rust, tsCli: "/unused/index.js", base };

    const failed = oracle.runCaseOrSetupFailure(
      { id: "setup-falla", fixture: "empty", args: [], setup: [{ navori: ["boom"] }] },
      opts,
    );
    expect(failed).toMatchObject({ id: "setup-falla", exit: null });
    expect(failed.differences).toHaveLength(1);
    expect(failed.differences[0]).toMatchObject({ kind: "setup" });
    expect(failed.differences[0]?.detail).toContain("setup navori boom failed");

    const next = oracle.runCaseOrSetupFailure(
      { id: "siguiente", fixture: "empty", args: [] },
      opts,
    );
    expect(next.differences).toEqual([]);
  });

  // Covers: #2032
  it("cada caso corre en un HOME propio: lo que un proceso rezagado escribe no llega al siguiente", () => {
    const dir = tmp();
    const tmpRoot = tmp();
    // The Rust side of the first case leaves a detached process that writes into its HOME after
    // the case ends; the TS side of the second case is still running when it does. Each case has
    // its own dir, so the second never sees it (with a shared dir its TS HOME gained the file).
    const ts = stub(dir, "ts.sh", `[ "$1" = slow ] && sleep 1\nprintf 'out\\n'`);
    const rust = stub(
      dir,
      "rust.sh",
      `if [ "$1" = leave ]; then (sleep 0.3; printf x > "$HOME/straggler") </dev/null >/dev/null 2>&1 & fi\nprintf 'out\\n'`,
    );
    const results = oracle.runCases(
      [
        { id: "deja-un-proceso", fixture: "empty", args: ["leave"] },
        { id: "siguiente", fixture: "empty", args: ["slow"] },
      ],
      { ts, rust, tsCli: "/unused/index.js", tmpRoot },
    );
    expect(results.map((r) => [r.id, r.differences])).toEqual([
      ["deja-un-proceso", []],
      ["siguiente", []],
    ]);
  });

  it("los dos lados ven primero en el PATH el directorio del binario medido, antes del heredado", () => {
    const dir = tmp();
    const base = tmp();
    const binDir = tmp();
    // Each side prints its whole PATH on stdout: the same PATH on both sides, no difference.
    const body = `printf '%s\\n' "$PATH"`;
    const same = oracle.runCase(
      { id: "path", fixture: "empty", args: [] },
      {
        ts: stub(dir, "ts.sh", body),
        rust: stub(dir, "rust.sh", body),
        tsCli: "/unused/index.js",
        base,
        binDir,
      },
    );
    expect(same.differences).toEqual([]);
    // What a side saw: the measured binary's directory first, then the inherited PATH intact.
    const probe = stub(dir, "probe.sh", `printf '%s' "$PATH" > "${join(dir, "seen.txt")}"`);
    oracle.runCase(
      { id: "path-probe", fixture: "empty", args: [] },
      { ts: probe, rust: probe, tsCli: "/unused/index.js", base, binDir },
    );
    expect(readFileSync(join(dir, "seen.txt"), "utf8")).toBe(
      `${binDir}${delimiter}${process.env.PATH ?? ""}`,
    );
    // Without a binary (a self-check) the inherited PATH is untouched.
    oracle.runCase(
      { id: "path-probe", fixture: "empty", args: [] },
      { ts: probe, rust: probe, tsCli: "/unused/index.js", base },
    );
    expect(readFileSync(join(dir, "seen.txt"), "utf8")).toBe(process.env.PATH ?? "");
    // A case that sets its own PATH (a missing-tools case) keeps the binary first, before it.
    oracle.runCase(
      { id: "path-probe", fixture: "empty", args: [], env: { PATH: "/usr/bin:/bin" } },
      { ts: probe, rust: probe, tsCli: "/unused/index.js", base, binDir },
    );
    expect(readFileSync(join(dir, "seen.txt"), "utf8")).toBe(`${binDir}${delimiter}/usr/bin:/bin`);
  });

  // Covers: R8
  it("una diferencia de un byte en el árbol se reporta", () => {
    const dir = tmp();
    const base = tmp();
    const testCase: OracleCase = { id: "stub", fixture: "empty", args: [] };
    const run = (rustBody: string) =>
      oracle.runCase(testCase, {
        ts: stub(dir, "ts.sh", `printf 'out\\n'; printf 'abc' > result.txt`),
        rust: stub(dir, "rust.sh", rustBody),
        tsCli: "/unused/index.js",
        base,
      });

    const same = run(`printf 'out\\n'; printf 'abc' > result.txt`);
    expect(same.differences).toEqual([]);

    const oneByte = run(`printf 'out\\n'; printf 'abd' > result.txt`);
    expect(oneByte.differences).toHaveLength(1);
    expect(oneByte.differences[0]).toMatchObject({ kind: "tree:repo" });
    expect(oneByte.differences[0]?.detail).toContain("result.txt");
    expect(oneByte.differences[0]?.detail).toContain("byte 2");

    // exit code, stdout and stderr are compared as well
    expect(run(`printf 'out\\n'; printf 'abc' > result.txt; exit 3`).differences).toMatchObject([
      { kind: "exit" },
    ]);
    expect(run(`printf 'OUT\\n'; printf 'abc' > result.txt`).differences).toMatchObject([
      { kind: "stdout" },
    ]);
    expect(
      run(`printf 'out\\n'; printf 'abc' > result.txt; echo oops >&2`).differences,
    ).toMatchObject([{ kind: "stderr" }]);
    // a mode difference is a difference
    expect(
      run(`printf 'out\\n'; printf 'abc' > result.txt; chmod 600 result.txt`).differences,
    ).toMatchObject([{ kind: "tree:repo", detail: expect.stringContaining("mode") }]);
  });

  // Covers: R8
  it("un caso de fallo de escritura corre con el directorio en solo lectura y puede no comparar stderr", () => {
    const dir = tmp();
    const base = tmp();
    // Each side tries to write into a read-only `ro/`; the TS-like stub names its own path on
    // stderr, as an uncaught exception's stack trace would.
    const body = (who: string) =>
      `mkdir -p ro; touch ro/keep; echo ${who} >&2; printf 'x' > ro/new 2>/dev/null || exit 1`;
    const run = (mask: string[]) =>
      oracle.runCase(
        { id: "ro", fixture: "empty", args: [], readonly: ["."], mask },
        {
          ts: stub(dir, "ts.sh", body("/ts/dist/render.js:17")),
          rust: stub(dir, "rust.sh", body("rust message")),
          tsCli: "/unused/index.js",
          base,
        },
      );
    const masked = run(["stderr"]);
    expect(masked.exit).toBe(1);
    expect(masked.differences).toEqual([]);
    expect(run([]).differences).toMatchObject([{ kind: "stderr" }]);
  });

  // Covers: R8
  it("lo escrito en los roots de backup y auditoría también se compara", () => {
    const dir = tmp();
    const base = tmp();
    const testCase: OracleCase = { id: "roots", fixture: "empty", args: [] };
    const run = (body: string) =>
      oracle.runCase(testCase, {
        ts: stub(
          dir,
          "ts.sh",
          `printf 'x' > "$NAVORI_BACKUP_ROOT/b"; printf 'y' > "$NAVORI_AUDITS_ROOT/a"`,
        ),
        rust: stub(dir, "rust.sh", body),
        tsCli: "/unused/index.js",
        base,
      });
    expect(
      run(`printf 'x' > "$NAVORI_BACKUP_ROOT/b"; printf 'y' > "$NAVORI_AUDITS_ROOT/a"`).differences,
    ).toEqual([]);
    expect(
      run(`printf 'x' > "$NAVORI_BACKUP_ROOT/b"; printf 'Y' > "$NAVORI_AUDITS_ROOT/a"`).differences,
    ).toMatchObject([{ kind: "tree:audits" }]);
    expect(run(`printf 'y' > "$NAVORI_AUDITS_ROOT/a"`).differences).toMatchObject([
      { kind: "tree:backups" },
    ]);
  });

  it("@AUDITS@, el paso chmod y la máscara de ts sobre la raíz de auditorías aislada", () => {
    const dir = tmp();
    const base = tmp();
    const body = (stamp: string, extra = ""): string =>
      `test "$1" = "$NAVORI_AUDITS_ROOT" || exit 3; test "$(stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1")" = 700 || exit 4; printf '{"ts":"'%s'"}' '${stamp}' > "$1/.armed"; ${extra}`;
    const testCase: OracleCase = {
      id: "audits",
      fixture: "empty",
      args: ["@AUDITS@"],
      setup: [{ chmod: ".", mode: 0o700, in: "audits" }],
    };
    const run = (rustBody: string) =>
      oracle.runCase(testCase, {
        ts: stub(dir, "ts.sh", body("2020-01-01T00:00:00.000Z")),
        rust: stub(dir, "rust.sh", rustBody),
        tsCli: "/unused/index.js",
        base,
      });
    // The marker expands to the root, the chmod applied, and a different ts is only masked.
    expect(run(body("2031-12-31T23:59:59.999Z")).differences).toEqual([]);
    // A real difference in the audit tree still shows: another format, another mode.
    expect(run(body("2031-12-31 23:59:59")).differences).toMatchObject([{ kind: "tree:audits" }]);
    expect(
      run(body("2020-01-01T00:00:00.000Z", `chmod 600 "$1/.armed"`)).differences,
    ).toMatchObject([{ kind: "tree:audits" }]);
  });

  it("una diferencia conocida solo tolera sus tipos y falla cuando deja de diferir (#1750)", () => {
    const dir = tmp();
    const base = tmp();
    const known = { issue: "#1750", kinds: ["stdout"], why: "Rust is right" };
    const run = (
      tsBody: string,
      rustBody: string,
      entry: OracleCase["known"] = known,
      selfCheck = false,
    ) =>
      oracle.runCase(
        { id: "known", fixture: "empty", args: [], known: entry },
        {
          ts: stub(dir, "ts.sh", tsBody),
          rust: stub(dir, "rust.sh", rustBody),
          tsCli: "/unused/index.js",
          base,
          selfCheck,
        },
      );

    // --self-check runs the TS on both sides: a known TS-vs-Rust entry is not enforced there
    const self = run(`printf 'same\\n'`, `printf 'same\\n'`, known, true);
    expect(self.differences).toEqual([]);
    expect(self.known).toEqual([]);

    const tolerated = run(`printf 'updated\\n'`, `printf 'unchanged\\n'`);
    expect(tolerated.differences).toEqual([]);
    expect(tolerated.known).toMatchObject([{ kind: "stdout" }]);

    // a kind the entry does not list still counts
    const other = run(`printf 'updated\\n'`, `printf 'unchanged\\n'; printf x > extra`);
    expect(other.differences).toMatchObject([{ kind: "tree:repo" }]);
    expect(other.known).toMatchObject([{ kind: "stdout" }]);

    // once both sides agree, the entry itself is a difference
    const fixed = run(`printf 'unchanged\\n'`, `printf 'unchanged\\n'`);
    expect(fixed.differences).toMatchObject([
      { kind: "known", detail: expect.stringContaining("#1750 no longer differs in stdout") },
    ]);
    expect(fixed.known).toEqual([]);

    // a partial fix: each listed kind that stops differing is reported on its own
    const partial = run(`printf 'updated\\n'`, `printf 'unchanged\\n'`, {
      ...known,
      kinds: ["stdout", "tree:backups"],
    });
    expect(partial.known).toMatchObject([{ kind: "stdout" }]);
    expect(partial.differences).toMatchObject([
      { kind: "known", detail: expect.stringContaining("no longer differs in tree:backups") },
    ]);

    // without issue, kinds and why the entry is rejected
    expect(() =>
      run(`printf a`, `printf b`, { issue: "#1750" } as unknown as OracleCase["known"]),
    ).toThrow("needs issue, kinds and why");

    // the #1750 case is native and tolerates only the TS's `updated` report and its backups
    const surrogate = oracle
      .loadCases()
      .find((c) => c.id === "prose-engines:render-apply-surrogate-cut");
    expect(surrogate).toMatchObject({
      native: true,
      known: { issue: "#1750", kinds: ["stdout", "tree:backups"] },
    });
  });

  it("los casos aceptan una nota y retired-context es nativo con la máscara de procedencia", () => {
    const dir = mkdtempSync(join(tmpdir(), "oracle-note-"));
    try {
      const noted = { id: "x:note", fixture: "empty", args: ["status"], note: "texto libre" };
      writeFileSync(join(dir, "a.json"), JSON.stringify({ schema: 1, cases: [noted] }));
      expect(oracle.readAreaCases(dir)).toMatchObject([{ id: "x:note", note: "texto libre" }]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
    const render = JSON.parse(readFileSync(join(oracle.CASES_DIR, "render.json"), "utf8")) as {
      cases: OracleCase[];
    };
    const retired = render.cases.filter((c) => c.id.startsWith("retired-context:"));
    expect(retired.map((c) => c.id).sort()).toEqual([
      "retired-context:render-apply",
      "retired-context:render-json",
    ]);
    for (const c of retired) {
      expect(c.native, c.id).toBe(true);
      expect(c.mask, c.id).toEqual(["provenance"]);
    }
  });

  // One entry per rule of the closed table: values of the same format, a change outside the
  // pattern, and a format variant that must stay visible.
  const mutations: Record<
    string,
    { a: string; b: string; outside: string; variantA: string; variantB: string }
  > = {
    ISO: {
      a: "at 2026-01-02T03:04:05.678Z end",
      b: "at 2027-05-06T07:08:09.111Z end",
      outside: "at 2026-01-02T03:04:05.678Z enD",
      variantA: "at 2026-01-02T03:04:05.678+00:00 end",
      variantB: "at 2027-05-06T07:08:09.111+00:00 end",
    },
    EPOCHMS: {
      a: '{"tsMs":1700000000000,"n":1}',
      b: '{"tsMs":1800000000123,"n":1}',
      outside: '{"tsMs":1700000000000,"n":2}',
      variantA: '{"tsMs":170000000000,"n":1}',
      variantB: '{"tsMs":180000000000,"n":1}',
    },
    UUID: {
      a: "id 3f2b8c1e-1a2b-4c3d-8e4f-0123456789ab.",
      b: "id 9a8b7c6d-5e4f-4a3b-9c2d-1e0f9a8b7c6d.",
      outside: "id 3f2b8c1e-1a2b-4c3d-8e4f-0123456789ab!",
      variantA: "id 3F2B8C1E-1A2B-4C3D-8E4F-0123456789AB.",
      variantB: "id 9A8B7C6D-5E4F-4A3B-9C2D-1E0F9A8B7C6D.",
    },
    BACKUP: {
      a: "backups/repo-2026-01-02T03-04-05-678-p123-0/x",
      b: "backups/repo-2027-05-06T07-08-09-111-p123-0/x",
      outside: "backups/repo-2026-01-02T03-04-05-678-p123-1/x",
      variantA: "backups/repo-2026-01-02T03-04-05-67-p123-0/x",
      variantB: "backups/repo-2027-05-06T07-08-09-11-p123-0/x",
    },
    PID: {
      a: '{"pid":123,"n":1}',
      b: '{"pid":45678,"n":1}',
      outside: '{"pid":123,"n":2}',
      variantA: '{"ppid":123,"n":1}',
      variantB: '{"ppid":456,"n":1}',
    },
    MS: {
      a: "p95    1.2ms",
      b: "p95    97.5ms",
      outside: "p96    1.2ms",
      variantA: "took 1.2ms",
      variantB: "took 97.5ms",
    },
    FOREIGN_LOG: {
      a: "log /w/tmp/navori-gate-foreign-aB3dE9/fast-20261121T123456789Z.log\n",
      b: "log /w/tmp/navori-gate-foreign-Zy8xW2/fast-20271202T010203004Z.log\n",
      outside: "log /w/tmp/navori-gate-foreign-aB3dE9/fast-20261121T123456789Z.logs\n",
      variantA: "log /w/tmp/navori-gate-foreign-aB3dE9/fast-2026-11-21T12:34:56.789Z.log\n",
      variantB: "log /w/tmp/navori-gate-foreign-Zy8xW2/fast-2027-12-02T01:02:03.004Z.log\n",
    },
    GATE_LOG: {
      a: "log .navori/state/gate/full-20261121T123456789Z.log\n",
      b: "log .navori/state/gate/full-20271202T010203004Z.log\n",
      outside: "log .navori/state/gate/full-20261121T123456789Z.logs\n",
      variantA: "log .navori/state/gate/full-2026112T123456789Z.log\n",
      variantB: "log .navori/state/gate/full-2027120T010203004Z.log\n",
    },
  };

  // Covers: R8, R9
  it("cada regla de normalización tiene una mutación que la rompe", () => {
    expect(oracle.RULES.map((rule) => rule.name).sort()).toEqual(Object.keys(mutations).sort());
    for (const rule of oracle.RULES) {
      const m = mutations[rule.name];
      expect(m, `mutation entry for ${rule.name}`).toBeDefined();
      if (!m) continue;
      const n = oracle.normalizeText;
      // the rule recognises its exact format and hides only the value
      expect(n(m.a), `${rule.name} replaces its token`).toContain(rule.token);
      expect(n(m.a), `${rule.name}: values of the same format are equal`).toBe(n(m.b));
      // a difference outside the pattern still fails
      expect(n(m.a), `${rule.name}: a byte outside the pattern`).not.toBe(n(m.outside));
      // a format variant does not match, so the difference stays visible
      expect(n(m.variantA), `${rule.name}: format variant`).not.toBe(n(m.variantB));
      expect(n(m.variantA)).not.toContain(rule.token);
    }
  });

  // Covers: R8
  it("WORKDIR oculta solo el directorio base de esta corrida, en su forma real y en la cruda", () => {
    const real = "/private/var/folders/ly/_j10/T/navori-rust-oracle-aB3dE9";
    const raw = "/var/folders/ly/_j10/T/navori-rust-oracle-aB3dE9";
    const dirs = [real, raw];
    const n = (text: string): string => oracle.normalizeText(text, dirs);
    const line = (base: string, tail: string, before = "de", dir = "backups"): string =>
      `│  Se restaurarán 2 archivo(s) ${before} ${base}/${dir}/x en ${base}/repo:\n${tail}\n`;
    // the exact base and its raw form are replaced: a short and a long spelling are equal
    expect(n(line(real, "ok"))).toBe(n(line(raw, "ok")));
    expect(n(line(real, "ok"))).toBe(
      n(
        line("/tmp/navori-rust-oracle-aB3dE9", "ok").replaceAll(
          "/tmp/navori-rust-oracle-aB3dE9",
          real,
        ),
      ),
    );
    expect(n(line(real, "ok"))).toContain("@WORK@/backups/x en @WORK@/repo:");
    // without the run's dirs nothing is replaced
    expect(oracle.normalizeText(line(real, "ok"))).toContain(real);
    // another oracle-looking directory is NOT this run's: it stays visible
    const other = "/tmp/navori-rust-oracle-Zy8xW2";
    expect(n(`x ${other}/repo\n`)).toBe(`x ${other}/repo\n`);
    expect(n(`x ${real}2/repo\n`)).toBe(`x ${real}2/repo\n`);
    // a path glued before the base keeps its characters: `b=` does not disappear
    expect(n(`a/b=${real}/repo\n`)).toBe("a/b=@WORK@/repo\n");
    expect(n(`/pre${real}/repo\n`)).toBe(`/pre${real}/repo\n`);
    // a real difference next to the path (before it, after it) or in the tail still shows
    expect(n(line(real, "ok"))).not.toBe(n(line(raw, "no")));
    expect(n(line(real, "ok"))).not.toBe(n(line(raw, "ok", "del")));
    expect(n(line(real, "ok"))).not.toBe(n(line(raw, "ok", "de", "bkups")));
    // text outside the work dir keeps its own path
    expect(n("/etc/hosts\n")).toBe("/etc/hosts\n");
  });

  // Covers: R8
  it("FOREIGN_LOG no oculta una diferencia real del gate foreign", () => {
    const n = oracle.normalizeText;
    const out = (base: string, exit: number, tail: string, rand = "aB3dE9"): string =>
      `navori gate foreign: exit ${exit} — log ${base}/navori-gate-foreign-${rand}/fast-20261121T123456789Z.log\n${tail}\n`;
    const same = out("/w/tmp", 3, "--- tail ---\nboom");
    // only the mkdtemp suffix differs: equal
    expect(n(same)).toBe(n(out("/w/tmp", 3, "--- tail ---\nboom", "Zy8xW2")));
    // a different exit, a different tail line and a different base directory stay visible
    expect(n(same)).not.toBe(n(out("/w/tmp", 0, "--- tail ---\nboom")));
    expect(n(same)).not.toBe(n(out("/w/tmp", 3, "--- tail ---\nBOOM")));
    expect(n(same)).not.toBe(n(out("/w/other", 3, "--- tail ---\nboom")));
  });

  // Covers: R8
  it("una diferencia dentro de un marker sigue fallando tras normalizar", () => {
    const marker = (hash: string): string =>
      `<!-- navori:managed id="x" hash="${hash}" version="0.12.2" source="@navori/core" -->\nbody 2026-01-02T03:04:05.678Z\n`;
    expect(oracle.normalizeText(marker("5d83b387"))).not.toBe(
      oracle.normalizeText(marker("5d83b388")),
    );
  });

  // Covers: R5, R8
  it("las máscaras de lado son literales y no tocan lo demás", () => {
    const ctx = { tsVersion: "0.12.2", rustVersion: "0.13.0-rust.1", tsCli: "/w/dist/index.js" };
    const notice = `navori-rust: warning: delegating to TS navori 0.12.2 at /w/dist/index.js (navori-rust is 0.13.0-rust.1)\n`;
    const stderr = { stream: "stderr" as const, mask: [] };
    expect(oracle.maskSide(`${notice}real error\n`, "rust", ctx, stderr)).toBe("real error\n");
    // other formats, other paths and the TS side are never dropped
    expect(oracle.maskSide(notice.replace("0.12.2", "0.12.3"), "rust", ctx, stderr)).toContain(
      "warning",
    );
    expect(oracle.maskSide(notice.replace("/w/", "/x/"), "rust", ctx, stderr)).toContain("warning");
    expect(oracle.maskSide(notice, "ts", ctx, stderr)).toBe(notice);
    // the version mask applies only to stdout of the cases that ask for it
    const stdout = { stream: "stdout" as const, mask: ["version"] };
    expect(oracle.maskSide("(navori v0.13.0-rust.1)\n", "rust", ctx, stdout)).toBe(
      "(navori v@VERSION@)\n",
    );
    expect(oracle.maskSide("(navori v0.12.2)\n", "ts", ctx, stdout)).toBe("(navori v@VERSION@)\n");
    expect(oracle.maskSide("0.13.0-rust.1\n", "rust", ctx, { stream: "stdout", mask: [] })).toBe(
      "0.13.0-rust.1\n",
    );
    expect(oracle.maskSide("v0.13.0-rust.10\n", "rust", ctx, stdout)).toBe("v0.13.0-rust.10\n");
  });

  // Covers: R41
  it("la máscara de procedencia solo toca su línea literal", () => {
    const ctx = { tsVersion: "0.12.2", rustVersion: "0.13.0-rust.1", tsCli: "/w/dist/index.js" };
    const stdout = { stream: "stdout" as const, mask: ["provenance"] };
    const embedded = `│  core: ${oracle.EMBEDDED_CORE}\n`;
    const mask = (
      text: string,
      side: "ts" | "rust" = "ts",
      where: { stream: "stdout" | "stderr" | "file"; mask: string[] } = stdout,
    ): string => oracle.maskSide(text, side, ctx, where);
    // the bundled TS line, in both languages, becomes the Rust one
    expect(mask("│  core: /w/dist/assets/core (build copy)\n│  next\n")).toBe(
      `${embedded}│  next\n`,
    );
    expect(mask("│  core: /w/dist/assets/core (copia del build)\n")).toBe(embedded);
    expect(mask(`  "coreRoot": "/w/dist/assets/core",\n  "bundled": true,\n`)).toBe(
      `  "coreRoot": "(embedded)",\n  "bundled": true,\n`,
    );
    // mutations: another root, the dev sources, a stale core, another key or another
    // place in the line stay visible
    for (const visible of [
      "│  core: /x/dist/assets/core (build copy)\n",
      "│  core: /w/dist/assets/core (dev sources)\n",
      "│  core: /w/dist/assets/core (build copy) stale\n",
      `  "pluginRoot": "/w/dist/assets/core",\n`,
      `  "coreRoot": "/w/dist/assets/core/x",\n`,
    ]) {
      expect(mask(visible), visible).toBe(visible);
    }
    // only the TS side, only stdout, only the cases that ask for it
    const line = "│  core: /w/dist/assets/core (build copy)\n";
    expect(mask(line, "rust")).toBe(line);
    expect(mask(line, "ts", { stream: "stderr", mask: ["provenance"] })).toBe(line);
    expect(mask(line, "ts", { stream: "stdout", mask: [] })).toBe(line);
  });

  // Covers: R41
  it("en --self-check el lado rust (que es el TS) recibe la misma máscara de procedencia", () => {
    const ctx = {
      tsVersion: "0.12.2",
      rustVersion: "0.12.2",
      tsCli: "/w/dist/index.js",
      selfCheck: true,
    };
    const where = { stream: "stdout" as const, mask: ["provenance"] };
    const line = "│  core: /w/dist/assets/core (build copy)\n";
    expect(oracle.maskSide(line, "rust", ctx, where)).toBe(`│  core: ${oracle.EMBEDDED_CORE}\n`);
    // without self-check the rust side is untouched: a real Rust path stays a difference
    expect(oracle.maskSide(line, "rust", { ...ctx, selfCheck: false }, where)).toBe(line);
    // a root that is not the CLI's own stays visible even in self-check
    const other = "│  core: /x/dist/assets/core (build copy)\n";
    expect(oracle.maskSide(other, "rust", ctx, where)).toBe(other);
  });

  describe("máscara config-invalid-detail (texto de un config-invalid de render)", () => {
    const ctx = { tsVersion: "0.12.2", rustVersion: "0.13.0-rust.1", tsCli: "/w/dist/index.js" };
    const where = { stream: "stdout" as const, mask: ["config-invalid-detail"] };
    const json = (detail: string): string =>
      `${JSON.stringify({ command: "render", ok: false, reason: "config-invalid", detail })}\n`;
    const human = (detail: string): string => `┌  navori render\n└  ${detail}\n\n`;

    it("iguala solo el detalle, en JSON y en texto, en los dos lados", () => {
      const ts = 'Validation failed for /w/navori.config.json\n  - engines: Too small "x"';
      const rust = "/w/navori.config.json no es una configuración válida de navori.";
      for (const make of [json, human]) {
        expect(oracle.maskSide(make(ts), "ts", ctx, where)).toBe(
          oracle.maskSide(make(rust), "rust", ctx, where),
        );
      }
      expect(oracle.maskSide(human(ts), "ts", ctx, where)).toContain("┌  navori render\n");
    });

    it("deja a la vista otro reason, otro orden de claves y el stderr", () => {
      const other = `${JSON.stringify({ command: "render", ok: false, reason: "config-missing", detail: "x" })}\n`;
      expect(oracle.maskSide(other, "ts", ctx, where)).toBe(other);
      const swapped = `${JSON.stringify({ command: "render", reason: "config-invalid", ok: false, detail: "x" })}\n`;
      expect(oracle.maskSide(swapped, "ts", ctx, where)).toBe(swapped);
      expect(oracle.maskSide(json("x"), "ts", ctx, { ...where, stream: "stderr" })).toBe(json("x"));
    });
  });

  describe("máscara node-stack (pila V8 de una excepción no capturada)", () => {
    const ctx = { tsVersion: "0.12.2", rustVersion: "0.13.0-rust.1", tsCli: "/w/dist/index.js" };
    const where = { stream: "stderr" as const, mask: ["node-stack"] };
    const stack =
      "Error: Pi resource parent is a symlink: .pi\n    at preparePiEngine (file:///w/dist/index.js:1:2)\n    at async main (file:///w/dist/index.js:3:4)\n\nNode.js v22.1.0\n";

    it("quita solo las líneas `at` y el pie de Node en el lado TS", () => {
      expect(oracle.maskSide(stack, "ts", ctx, where)).toBe(
        "Error: Pi resource parent is a symlink: .pi\n",
      );
      expect(oracle.maskSide("Error: a\nsecond line\n", "ts", ctx, where)).toBe(
        "Error: a\nsecond line\n",
      );
    });

    it("no toca el lado Rust, ni stdout, y un mensaje distinto sigue siendo diferencia", () => {
      expect(oracle.maskSide(stack, "rust", ctx, where)).toBe(stack);
      expect(oracle.maskSide(stack, "ts", ctx, { ...where, stream: "stdout" })).toBe(stack);
      const out = (
        text: string,
      ): { status: number; signal: null; stdout: Buffer; stderr: Buffer; trees: object } => ({
        status: 1,
        signal: null,
        stdout: Buffer.alloc(0),
        stderr: Buffer.from(text),
        trees: {},
      });
      const same = oracle.compareOutcomes(
        out(stack) as never,
        out("Error: Pi resource parent is a symlink: .pi\n") as never,
        ctx,
        ["node-stack"],
      );
      expect(same).toEqual([]);
      const other = oracle.compareOutcomes(
        out(stack) as never,
        out("Error: another\n") as never,
        ctx,
        ["node-stack"],
      );
      expect(other.map((d: { kind: string }) => d.kind)).toEqual(["stderr"]);
    });
  });

  // Covers: R8
  describe("máscara parse-error (mensaje de error de parseo JSON)", () => {
    const ctx = { tsVersion: "0.12.2", rustVersion: "0.13.0-rust.1", tsCli: "/w/dist/index.js" };
    const where = { stream: "stdout" as const, mask: ["parse-error"] };
    const settings = (message: string, label = "JSON inválido"): string =>
      `■  Settings.json corrupto (1) — corre 'navori render --force --apply':\n│    ✗ .claude/settings.json  — ${label}: ${message}\n│\n`;
    const mcp = (message: string): string =>
      `■  .mcp.json incoherente (1):\n│    ✗ engram  — .mcp.json no parsea: ${message}\n│\n`;
    const mask = (
      text: string,
      side: "ts" | "rust" = "ts",
      at: { stream: "stdout" | "stderr" | "file"; mask: string[] } = where,
    ): string => oracle.maskSide(text, side, ctx, at);

    it("oculta solo el mensaje, en las dos lados y en los dos idiomas", () => {
      const v8 = "Expected property name or '}' in JSON at position 2 (line 1 column 3)";
      const serde = "key must be a string at line 1 column 3";
      for (const label of ["JSON inválido", "invalid JSON"]) {
        expect(mask(settings(v8, label), "ts")).toBe(mask(settings(serde, label), "rust"));
        expect(mask(settings(v8, label))).toContain(`${label}: @PARSE-ERROR@\n`);
      }
      expect(mask(mcp(v8), "ts")).toBe(mask(mcp(serde), "rust"));
      expect(mask(mcp(v8).replace("no parsea", "doesn't parse"))).toContain("@PARSE-ERROR@");
    });

    it("una línea vecina distinta, otra ruta o otra etiqueta siguen siendo diferencia", () => {
      const a = settings("x");
      // neighbouring line
      expect(mask(a.replace("Settings.json corrupto (1)", "Settings.json corrupto (2)"))).not.toBe(
        mask(a),
      );
      expect(mask(a.replace("\n│\n", "\n│ extra\n"))).not.toBe(mask(a));
      // the row itself: path, symbol, label
      expect(mask(a.replace(".claude/settings.json", ".claude/settings.local.json"))).not.toBe(
        mask(a),
      );
      expect(mask(a.replace("✗", "✓"))).not.toBe(mask(a));
      expect(mask(a.replace("JSON inválido", "JSON válido"))).toBe(
        a.replace("JSON inválido", "JSON válido"),
      );
      expect(mask(mcp("x").replace("engram", "engram two"))).toBe(
        mcp("x").replace("engram", "engram two"),
      );
      // a message that spans lines leaves its tail visible
      expect(mask(settings("first\nsecond"))).toContain("second");
    });

    it("solo stdout y solo los casos que la piden", () => {
      const text = settings("x");
      expect(mask(text, "ts", { stream: "stderr", mask: ["parse-error"] })).toBe(text);
      expect(mask(text, "rust", { stream: "stderr", mask: ["parse-error"] })).toBe(text);
      expect(mask(text, "ts", { stream: "stdout", mask: [] })).toBe(text);
      expect(mask(text, "rust", { stream: "stdout", mask: ["version"] })).toBe(text);
    });

    it("un código de salida distinto o una línea vecina distinta siguen en rojo en la comparación", () => {
      const outcome = (stdout: string, status: number) => ({
        status,
        signal: null,
        stdout: Buffer.from(stdout),
        stderr: Buffer.alloc(0),
        trees: {},
      });
      const compare = (ts: ReturnType<typeof outcome>, rust: ReturnType<typeof outcome>) =>
        oracle.compareOutcomes(ts, rust, ctx, ["parse-error"]);
      const ts = outcome(settings("V8 text"), 2);
      // same row, different message, same exit: green
      expect(compare(ts, outcome(settings("serde text"), 2))).toEqual([]);
      // the exit code is still compared
      expect(compare(ts, outcome(settings("serde text"), 0)).map((d) => d.kind)).toEqual(["exit"]);
      // so is any other line
      const other = settings("serde text").replace("corrupto (1)", "corrupto (2)");
      expect(compare(ts, outcome(other, 2)).map((d) => d.kind)).toEqual(["stdout"]);
    });

    it("solo la declaran los casos nativos de doctor con una fila de error", () => {
      const declared = oracle.loadCases().filter((c) => c.mask?.includes("parse-error"));
      expect(declared.length).toBeGreaterThan(0);
      for (const c of declared) {
        expect(c.id, c.id).toMatch(/^doctor:/);
        expect(c.native, c.id).toBe(true);
        expect(c.mask, c.id).toContain("parse-error");
        // a `doctor --json` case adds the closed JSON masks (see json-compare.mjs)
        for (const name of c.mask ?? [])
          expect(["parse-error", "doctor-provenance", "version"], c.id).toContain(name);
      }
    });
  });

  // Covers: R41, R49
  it("cada comando portado tiene caso en cada fixture aplicable", () => {
    const manifest = JSON.parse(
      readFileSync(resolve(here, "..", "..", "..", "..", "crates", "ported.json"), "utf8"),
    ) as {
      commands: Array<{ path: string[]; flags?: string[]; when?: { engines?: string[] } }>;
    };
    const cases = oracle.loadCases();
    const fixtures = readdirSync(oracle.FIXTURES_DIR);
    const ported = manifest.commands.filter((c) => c.when?.engines);
    expect(ported.map((c) => c.path.join(" "))).toContain("render");
    for (const command of ported) {
      const engines = command.when?.engines ?? [];
      const languages = new Set<string>();
      for (const fixture of fixtures) {
        const configPath = join(oracle.FIXTURES_DIR, fixture, "navori.config.json");
        if (!existsSync(configPath)) continue;
        // The fixtures of the `spec`, `master`, `handoff` and `gate` (`gate-symlink`) commands exist to exercise those
        // commands: they carry a config because every command reads one, not to cover `render`.
        // `pi-symlink-*` exist only for the `render` refusal of a symlinked Pi parent;
        // `containment-*` only for the `render --apply` refusal of a link at a destination.
        if (/^(spec|master|chk|handoff|gate|pi-symlink|containment)-/.test(fixture)) continue;
        const config = JSON.parse(readFileSync(configPath, "utf8")) as {
          engines?: string[];
          language?: string;
          monorepo?: { enabled?: boolean; workspaces?: unknown[] };
          project?: { localSkills?: unknown[] };
        };
        const workspaces =
          config.monorepo?.enabled === true && (config.monorepo.workspaces ?? []).length > 0;
        // Local-skill pointers on the shared `.agents/skills` root (Codex, Pi) stay the TS's
        // (spec 0059 T19, T20), like workspaces.
        const localSkillPointers =
          (config.project?.localSkills ?? []).length > 0 &&
          (config.engines ?? []).some((e) => e === "codex" || e === "pi");
        const applicable =
          !workspaces &&
          !localSkillPointers &&
          (config.engines ?? ["claude"]).every((e) => engines.includes(e));
        if (!applicable) continue;
        // Cases inside the native subset: the command, then positionals and its declared flags.
        const declared = (args: string[]): boolean =>
          args.every(
            (arg, i) =>
              !arg.startsWith("-") ||
              (arg.startsWith("--") && (command.flags ?? []).includes(arg.slice(2))) ||
              args[i - 1] === "--cwd",
          );
        const mine = cases.filter(
          (c) =>
            c.fixture === fixture &&
            command.path.every((part, i) => c.args[i] === part) &&
            declared(c.args.slice(command.path.length)),
        );
        const label = `${command.path.join(" ")} on ${fixture}`;
        expect(
          mine.some((c) => !c.args.includes("--json")),
          label,
        ).toBe(true);
        if (command.flags?.includes("json")) {
          expect(
            mine.some((c) => c.args.includes("--json")),
            `${label} --json`,
          ).toBe(true);
        }
        // `render` names the core it read; that line is masked on the TS side.
        if (command.path.join(" ") === "render") {
          for (const c of mine) expect(c.mask, c.id).toContain("provenance");
        }
        languages.add(config.language ?? "es");
      }
      expect([...languages].sort(), command.path.join(" ")).toEqual(["en", "es"]);
    }
  });

  // Covers: R45, R49
  it("los fixtures de escritura se copian con sus mtimes relativos", () => {
    for (const name of ["aged-backups", "foreign-blocks", "sync-conflicts", "codex-trusted"]) {
      expect(existsSync(join(oracle.FIXTURES_DIR, name)), name).toBe(true);
      expect(
        oracle.loadCases().some((c) => c.fixture === name),
        `${name} has cases`,
      ).toBe(true);
    }
    const now = Date.UTC(2026, 9, 29, 12, 0, 0);
    expect(oracle.relativeTime("-40d", now)).toBe(now - 40 * 86_400_000);
    expect(oracle.relativeTime("-2h", now)).toBe(now - 2 * 3_600_000);
    expect(oracle.relativeTime("-30m", now)).toBe(now - 30 * 60_000);
    for (const bad of ["40d", "-40", "-1w", "+1d"]) {
      expect(() => oracle.relativeTime(bad, now), bad).toThrow();
    }
    // A fixture with a manifest: the backups land in the backup root with their ages and
    // sparse sizes, and the manifest itself never reaches the repo.
    const fixture = tmp();
    writeFileSync(join(fixture, "file.txt"), "x");
    writeFileSync(
      join(fixture, oracle.FIXTURE_MANIFEST),
      JSON.stringify({
        backups: [
          { name: "old", mtime: "-40d", files: { "a/b.txt": "old" } },
          { name: "big", mtime: "-2d", sparse: { "big.bin": 3 * 1024 * 1024 * 1024 } },
        ],
        symlinks: { "sub/link": "../file.txt" },
      }),
    );
    const work = tmp();
    oracle.copyFixture(fixture, join(work, "repo"));
    expect(existsSync(join(work, "repo", oracle.FIXTURE_MANIFEST))).toBe(false);
    expect(readFileSync(join(work, "repo", "file.txt"), "utf8")).toBe("x");
    oracle.applyFixtureManifest(fixture, work, now);
    expect(readFileSync(join(work, "backups", "old", "a", "b.txt"), "utf8")).toBe("old");
    expect(statSync(join(work, "backups", "old")).mtimeMs).toBe(now - 40 * 86_400_000);
    expect(statSync(join(work, "backups", "big")).mtimeMs).toBe(now - 2 * 86_400_000);
    expect(statSync(join(work, "backups", "big", "big.bin")).size).toBe(3 * 1024 * 1024 * 1024);
    // symlinks are created in the repo copy, verbatim, not committed in the fixture
    expect(readlinkSync(join(work, "repo", "sub", "link"))).toBe("../file.txt");
    expect(readFileSync(join(work, "repo", "sub", "link"), "utf8")).toBe("x");
  });

  // Covers: R76
  it("los stubs de PATH responden por argv desde las grabaciones y registran cada llamada", () => {
    const work = mkdtempSync(join(tmpdir(), "oracle-stubs-"));
    try {
      const env = oracle.stubEnv(work, ["gh", "npm"], process.env.PATH ?? "");
      const recorded = JSON.parse(readFileSync(join(oracle.RECORDINGS_DIR, "gh.json"), "utf8")) as {
        version: string;
        responses: Array<{ args: string[]; stdout: string }>;
      };
      expect(recorded.version).toMatch(/^gh version /);
      const run = (tool: string, args: string[]) =>
        spawnSync(tool, args, { env: { ...process.env, ...env }, encoding: "utf8" });
      const version = run("gh", ["--version"]);
      expect(version.status).toBe(0);
      expect(version.stdout).toBe(recorded.responses[0]?.stdout);
      const missing = run("gh", ["api", "user"]);
      expect(missing.status).toBe(127);
      expect(missing.stderr).toBe("oracle stub: no recording for gh api user\n");
      // A tool with no recordings file answers nothing, without reaching the real one.
      expect(run("npm", ["view", "navori"]).status).toBe(127);
      expect(
        readFileSync(env.NAVORI_ORACLE_CALLS ?? "", "utf8")
          .trim()
          .split("\n"),
      ).toEqual([
        JSON.stringify({ tool: "gh", args: ["--version"] }),
        JSON.stringify({ tool: "gh", args: ["api", "user"] }),
        JSON.stringify({ tool: "npm", args: ["view", "navori"] }),
      ]);
      expect(() => oracle.stubEnv(work, ["curl"], "")).toThrow(/curl is not a stubbed tool/);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  });

  // Covers: R77
  it("los casos viven en un archivo por área y un id repetido entre archivos falla", () => {
    const names = readdirSync(oracle.CASES_DIR).filter((n) => n.endsWith(".json"));
    for (const area of ["plan", "handoff", "spec", "render"])
      expect(names, area).toContain(`${area}.json`);
    for (const name of names) {
      const area = name.slice(0, -".json".length);
      const file = JSON.parse(readFileSync(join(oracle.CASES_DIR, name), "utf8")) as {
        cases: OracleCase[];
      };
      for (const c of file.cases)
        expect(c.args[0]?.startsWith("-") ? "cli" : c.args[0], c.id).toBe(area);
    }
    const dir = mkdtempSync(join(tmpdir(), "oracle-areas-"));
    try {
      const one = { id: "x:dup", fixture: "empty", args: ["status"] };
      writeFileSync(join(dir, "a.json"), JSON.stringify({ schema: 1, cases: [one] }));
      expect(oracle.readAreaCases(dir).map((c) => c.id)).toEqual(["x:dup"]);
      writeFileSync(join(dir, "b.json"), JSON.stringify({ schema: 1, cases: [one] }));
      expect(() => oracle.readAreaCases(dir)).toThrow(/x:dup in a\.json and b\.json/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  // Covers: R37, R49, R63
  it("la matriz anti-rollback tiene cada celda y su bloque se lee como de navori", () => {
    const cells = oracle.antiRollbackCases("0.12.3");
    const levels = oracle.ANTI_ROLLBACK_LEVELS;
    expect(levels).toEqual(["absent", "lower", "equal", "higher"]);
    expect(oracle.ANTI_ROLLBACK_OPS).toEqual([
      "inject",
      "hook",
      "settings",
      "remove",
      "codex-config",
      "agents-md",
    ]);
    const ids = new Set(cells.map((c) => c.id));
    for (const op of oracle.ANTI_ROLLBACK_OPS)
      for (const floor of levels)
        for (const marker of levels)
          expect(ids.has(`anti-rollback:${op}:floor-${floor}:marker-${marker}`)).toBe(true);
    expect(cells).toHaveLength(oracle.ANTI_ROLLBACK_OPS.length * levels.length ** 2);
    // every cell runs in the oracle: a render masked like any render, or a remove of tgrep,
    // which the cell enables in the config
    const loaded = new Set(oracle.loadCases().map((c) => c.id));
    for (const c of cells) {
      expect(loaded.has(c.id), c.id).toBe(true);
      if (c.id.startsWith("anti-rollback:remove:")) {
        expect(c.args).toEqual(["remove", "tgrep", "--yes"]);
        const config = JSON.parse(c.files?.["navori.config.json"] ?? "{}");
        expect(config.plugins.tgrep).toEqual({ enabled: true });
        expect(c.files?.["CLAUDE.md"]).toContain('id="tgrep-search-v2"');
      } else if (c.id.startsWith("anti-rollback:codex-config:")) {
        // the Codex config's `#` marker, under a native `sync` (spec 0059 T21)
        expect(c.fixture).toBe("codex");
        expect(c.args).toEqual(["sync", "--apply"]);
        expect(c.native).toBe(true);
        expect(c.files?.[".codex/config.toml"]).toMatch(
          /^# navori:managed start id="codex-config-base"/,
        );
      } else {
        expect(c.args).toEqual(["render", "--apply"]);
        expect(c.mask).toEqual(["provenance"]);
        if (c.id.startsWith("anti-rollback:agents-md:")) {
          expect(c.fixture).toBe("prose-engines");
          expect(c.native).toBe(true);
          expect(c.files?.["AGENTS.md"]).toContain('id="navori-agents"');
        }
      }
    }
    // the floor lands in the config, the stamp on the block, and the block hash matches its body
    const cell = (id: string): OracleCase => {
      const found = cells.find((c) => c.id === id);
      if (!found) throw new Error(id);
      return found;
    };
    const higher = cell("anti-rollback:inject:floor-higher:marker-lower").files ?? {};
    expect(JSON.parse(higher["navori.config.json"] ?? "{}").harnessVersion).toBe("999.0.0");
    expect(higher["CLAUDE.md"]).toContain('version="0.1.0"');
    const absent = cell("anti-rollback:inject:floor-absent:marker-absent").files ?? {};
    expect(JSON.parse(absent["navori.config.json"] ?? "{}")).not.toHaveProperty("harnessVersion");
    expect(absent["CLAUDE.md"]).not.toContain("version=");
    expect(absent["CLAUDE.md"]).toContain(`hash="${computeManagedHash("Older body.")}"`);
    const hook = cell("anti-rollback:hook:floor-equal:marker-equal").files ?? {};
    expect(hook[".claude/hooks/implementer-no-markdown.sh"]).toContain(
      `hash="${computeManagedHash("#!/usr/bin/env bash\nexit 0")}" version="0.12.3"`,
    );
  });

  // Covers: R9
  // Covers: R62, R64
  it("los fixtures multi-engine cubren AGENTS.md compartido", () => {
    const cases = oracle.loadCases();
    const configOf = (c: OracleCase): { engines?: string[]; language?: string } =>
      JSON.parse(
        c.files?.["navori.config.json"] ??
          readFileSync(join(oracle.FIXTURES_DIR, c.fixture, "navori.config.json"), "utf8"),
      ) as { engines?: string[]; language?: string };
    const prose = ["agents-md", "cursor", "copilot"];
    for (const fixture of ["prose-engines", "multi-engine"]) {
      const mine = cases.filter((c) => c.fixture === fixture && c.args[0] === "render");
      // native, so a delegation is a difference; preview and apply, human and --json, es and en
      for (const c of mine) expect(c.native, c.id).toBe(true);
      for (const apply of [false, true])
        for (const json of [false, true])
          expect(
            mine.some(
              (c) => c.args.includes("--apply") === apply && c.args.includes("--json") === json,
            ),
            `${fixture} apply=${apply} json=${json}`,
          ).toBe(true);
      expect(new Set(mine.map((c) => configOf(c).language)), fixture).toEqual(
        new Set(["es", "en"]),
      );
      for (const c of mine)
        expect(configOf(c).engines, c.id).toEqual(expect.arrayContaining(prose));
    }
    // multi-engine: Claude beside the three prose engines, AGENTS.md is the user's own file, and
    // the other two cover a hand-edited block and a block from a newer navori
    const multi = JSON.parse(
      readFileSync(join(oracle.FIXTURES_DIR, "multi-engine", "navori.config.json"), "utf8"),
    ) as { engines: string[] };
    expect(multi.engines).toContain("claude");
    const fixtureFile = (rel: string): string =>
      readFileSync(join(oracle.FIXTURES_DIR, "multi-engine", `${rel}.fixture`), "utf8");
    expect(fixtureFile("AGENTS.md")).not.toContain("navori:managed");
    expect(fixtureFile(".github/copilot-instructions.md")).toContain('hash="00000000"');
    expect(fixtureFile(".cursor/rules/navori.mdc")).toContain('version="99.0.0"');
    // a re-render: the first apply makes AGENTS.md navori's, which the guard then owns
    expect(cases.some((c) => c.fixture === "multi-engine" && (c.setup ?? []).length > 0)).toBe(
      true,
    );
    // with Pi and a foreign Pi resource, Rust vetoes the Pi generation natively (spec 0059 T20)
    const foreign = cases.find((c) => c.id === "multi-engine:pi-foreign-writes-nothing");
    expect(foreign?.native).toBe(true);
    expect(configOf(foreign!).engines).toContain("pi");
    expect(Object.keys(foreign?.files ?? {})).toContain(".pi/extensions/navori.ts");
  });

  // Covers: R62, R63
  it("render, sync, remove y adopt nativos en multi-engine", () => {
    const manifest = JSON.parse(readFileSync(join(root, "crates", "ported.json"), "utf8")) as {
      commands: Array<{ path: string[]; when?: { engines?: string[] } }>;
    };
    const r62 = ["claude", "agents-md", "cursor", "copilot", "codex", "pi"];
    for (const name of ["render", "sync", "remove"]) {
      const entry = manifest.commands.find((c) => c.path.join(" ") === name);
      expect(entry?.when?.engines, name).toEqual(r62);
    }
    // `adopt` touches only `.claude/**/*.md`, so it never had an engine subset
    expect(manifest.commands.find((c) => c.path.join(" ") === "adopt")?.when).toBeUndefined();
    const cases = oracle.loadCases();
    const enginesOf = (c: OracleCase): string[] =>
      (
        JSON.parse(
          c.files?.["navori.config.json"] ??
            readFileSync(join(oracle.FIXTURES_DIR, c.fixture, "navori.config.json"), "utf8"),
        ) as { engines?: string[] }
      ).engines ?? ["claude"];
    for (const name of ["render", "sync", "remove", "adopt"]) {
      const native = cases.filter((c) => c.args[0] === name && c.native === true);
      // every engine of R62 on its own, and a fixture with several engines beside Claude
      for (const engine of r62.filter((e) => e !== "claude"))
        expect(
          native.some((c) => enginesOf(c).includes(engine)),
          `${name} native with ${engine}`,
        ).toBe(true);
      expect(
        native.some((c) => enginesOf(c).includes("claude") && enginesOf(c).length >= 4),
        `${name} native on a multi-engine fixture`,
      ).toBe(true);
    }
    const byId = new Map(cases.map((c) => [c.id, c]));
    // sync resolves a Codex file natively, and hands the TS a prose file its apply cannot bind
    expect(byId.get("codex:sync-accept-new-files")?.native).toBe(true);
    expect(byId.get("codex:sync-config-edited")?.native).toBe(true);
    expect(byId.get("sync-delegates:prose-accept-new-files")?.native).toBeUndefined();
    // the four commands, one after another, on Claude, the prose engines and Pi
    const chained = byId.get("multi-engine-pi:sync-after-adopt");
    expect(chained?.native).toBe(true);
    expect(chained?.setup).toEqual([
      ["render", "--apply"],
      ["adopt", ".claude/agents/mine.md", "--apply"],
    ]);
    expect(byId.get("multi-engine-pi:remove-yes")?.native).toBe(true);
  });

  // Covers: R19
  it("cada dimensión de config de las suites de aceptación de Pi y Codex tiene fixture", () => {
    interface Config {
      engines?: string[];
      harness?: Record<string, boolean>;
      qualityGate?: { fast?: string };
      plugins?: Record<string, { enabled?: boolean }>;
      models?: { codexMap?: Record<string, string> };
    }
    const configOf = (c: OracleCase): Config =>
      JSON.parse(
        c.files?.["navori.config.json"] ??
          readFileSync(join(oracle.FIXTURES_DIR, c.fixture, "navori.config.json"), "utf8"),
      ) as Config;
    const pluginsDir = join(root, "packages", "plugins");
    const mcp = readdirSync(pluginsDir).filter((id) => {
      const manifest = join(pluginsDir, id, "plugin.json");
      return existsSync(manifest) && "mcpServer" in JSON.parse(readFileSync(manifest, "utf8"));
    });
    expect(mcp.length).toBeGreaterThan(0);
    // A file overwritten after a first render: the user's edit the next render must respect.
    const edited = (c: OracleCase): boolean => {
      const steps = (c.setup ?? []) as unknown[];
      const rendered = steps.findIndex(
        (s) => Array.isArray(s) && s[0] === "render" && s.includes("--apply"),
      );
      return (
        rendered >= 0 &&
        steps
          .slice(rendered + 1)
          .some((s) => typeof s === "object" && s !== null && "write" in s && !("in" in s))
      );
    };
    const role = (name: string, on: boolean) => (c: Config) => (c.harness?.[name] ?? true) === on;
    // D39: the dimensions the first-class Pi suites and the Codex parity and trust suites exercise.
    const dimensions: Array<[string, string[], (config: Config, c: OracleCase) => boolean]> = [
      ["harness.planTiers", ["pi", "codex"], (c) => c.harness?.planTiers === true],
      ["harness.masterPlan", ["pi"], (c) => c.harness?.masterPlan === true],
      ["harness.scribeOwnsMarkdown", ["pi"], (c) => c.harness?.scribeOwnsMarkdown === true],
      ["qualityGate.fast", ["pi", "codex"], (c) => Boolean(c.qualityGate?.fast)],
      ["rol publisher", ["pi"], role("publisher", true)],
      ["sin rol publisher", ["pi"], role("publisher", false)],
      ["rol scout", ["pi"], role("scout", true)],
      ["sin rol scout", ["pi"], role("scout", false)],
      [
        "plugins MCP",
        ["pi", "codex"],
        (c) => Object.entries(c.plugins ?? {}).some(([id, p]) => p.enabled && mcp.includes(id)),
      ],
      ["codexMap", ["pi", "codex"], (c) => Object.keys(c.models?.codexMap ?? {}).length > 0],
      ["recurso editado por el usuario", ["pi", "codex"], (_, c) => edited(c)],
    ];
    // Tree equality needs a write: native renders with --apply.
    const applied = oracle
      .loadCases()
      .filter((c) => c.native === true && c.args[0] === "render" && c.args.includes("--apply"));
    for (const [name, engines, holds] of dimensions)
      for (const engine of engines)
        expect(
          applied.some(
            (c) => (configOf(c).engines ?? ["claude"]).includes(engine) && holds(configOf(c), c),
          ),
          `${name} with ${engine}`,
        ).toBe(true);
  });

  it("los casos cubren el repo con contenido de usuario y la superficie del golden", () => {
    const cases = oracle.loadCases();
    const user = cases.find((c) => c.id === "user-content-outside-markers");
    expect(user, "case user-content-outside-markers").toBeDefined();
    for (const c of cases) {
      if (c.fixture === oracle.REPO_SPECS_FIXTURE) continue;
      expect(existsSync(join(oracle.FIXTURES_DIR, c.fixture)), `fixture of ${c.id}`).toBe(true);
    }
    // the fixture really has hand-written content outside the markers
    const claude = readFileSync(
      join(oracle.FIXTURES_DIR, "user-content", "CLAUDE.md.fixture"),
      "utf8",
    );
    expect(claude.startsWith("# Project notes (hand-written")).toBe(true);
    expect(claude).toContain("Hand-written note between two managed blocks.");
    expect(claude).toContain("Trailing hand-written footer.");
    // one surface case per entry of cli-surface.golden.json
    const golden = JSON.parse(
      readFileSync(resolve(here, "fixtures", "cli-surface.golden.json"), "utf8"),
    ) as { cases: Array<{ args: string[] }> };
    const surface = cases.filter((c) => c.id.startsWith("surface:"));
    // minus the entries retired in `retiredOracleCases` (the TS rejects them, Rust stops unmodeled)
    expect(surface.map((c) => c.args)).toEqual(
      golden.cases.filter((c) => c.args.join("_") !== "no-such-command").map((c) => c.args),
    );
    // natively ported commands mask the Rust version; delegated ones mask nothing
    expect(surface.find((c) => c.id === "surface:--version")?.mask).toEqual(["version"]);
    expect(surface.find((c) => c.id === "surface:init_--help")?.mask).toBeUndefined();
    expect(surface.find((c) => c.id === "surface:spec_--help")?.mask).toEqual(["version"]);
  });

  // Covers: R73
  it("spec check y classify sobre las specs reales y fixtures con errores", () => {
    const cases = oracle.loadCases();
    const real = cases.filter((c) => c.fixture === oracle.REPO_SPECS_FIXTURE);
    const specs = readdirSync(join(root, "specs"), { withFileTypes: true }).filter(
      (e) => e.isDirectory() && !e.name.startsWith("_"),
    );
    expect(real.map((c) => c.args[2]).sort()).toEqual(specs.map((e) => e.name).sort());
    expect(real.every((c) => c.native === true && c.args[1] === "check")).toBe(true);
    const fixtures = cases.filter((c) => c.id.startsWith("spec:"));
    for (const sub of ["check", "classify"]) {
      expect(fixtures.some((c) => c.args[1] === sub && c.args.includes("--json") && c.native)).toBe(
        true,
      );
      expect(
        fixtures.some((c) => c.args[1] === sub && !c.args.includes("--json") && c.native),
      ).toBe(true);
    }
    expect(fixtures.find((c) => c.id === "spec:check-findings")?.native).toBe(true);
    // `spec-master` carries a master-plan layout, which no native `spec check` case asserts.
    expect(cases.find((c) => c.id === "spec-master:check-delegates")?.native).toBeUndefined();
  });

  // Covers: R73, R74
  it("handoff en todos sus subcomandos", () => {
    const cases = oracle.loadCases().filter((c) => c.id.startsWith("handoff:"));
    const manifest = JSON.parse(readFileSync(join(root, "crates", "ported.json"), "utf8"));
    const native = manifest.commands
      .filter((c: { path: string[] }) => c.path[0] === "handoff" && c.path.length === 2)
      .map((c: { path: string[] }) => c.path[1]);
    expect(native.sort()).toEqual([
      "attest",
      "begin-parallel",
      "check",
      "complete-parallel",
      "finalize-parallel",
      "log-review",
      "prepare-parallel",
      "render",
    ]);
    for (const sub of native) {
      for (const json of [true, false]) {
        expect(
          cases.some((c) => c.args[1] === sub && c.args.includes("--json") === json && c.native),
        ).toBe(true);
      }
      const help = (c: { args: string[] }) => c.args.includes("--help") || c.args.includes("-h");
      expect(cases.some((c) => c.args[1] === sub && help(c) && c.native)).toBe(true);
      expect(cases.some((c) => c.args[1] === sub && c.args.includes("--dir") && c.native)).toBe(
        true,
      );
    }
    // A config that prints warnings would print them once per `bindings` read: the producers
    // and the scribe's parallel check hand it to the TS.
    for (const sub of [
      "prepare-parallel",
      "begin-parallel",
      "complete-parallel",
      "finalize-parallel",
    ]) {
      expect(
        cases.find((c) => c.id === `handoff:${sub}-config-con-avisos`)?.native,
        sub,
      ).toBeUndefined();
    }
    for (const flag of ["--for", "--target", "--cwd"]) {
      expect(cases.some((c) => c.args[1] === "check" && c.args.includes(flag) && c.native)).toBe(
        true,
      );
    }
    for (const flag of ["--produced-by", "--since", "--parallel"]) {
      expect(cases.some((c) => c.args[1] === "check" && c.args.includes(flag) && c.native)).toBe(
        true,
      );
    }
    expect(cases.find((c) => c.id === "handoff:check-parallel-delegates")?.native).toBeUndefined();
    expect(cases.find((c) => c.id === "handoff:check-parallel-scribe")?.native).toBe(true);
    // A native Codex producer attests, as implementer and as scribe over its record.
    for (const id of ["attest-implementer", "attest-scribe-tras-implementer"]) {
      expect(cases.find((c) => c.id === `handoff:${id}`)?.native, id).toBe(true);
    }
    expect(cases.some((c) => c.args.length === 1 && c.native)).toBe(true);
    expect(cases.some((c) => c.id === "handoff:group-unknown" && c.native)).toBe(true);
  });

  // Covers: R73, R74
  it("plan classify, check, render, update, escalation-reset, acknowledge y resume nativos con sus delegaciones", () => {
    const cases = oracle.loadCases().filter((c) => c.id.startsWith("plan-cmd:"));
    const manifest = JSON.parse(readFileSync(join(root, "crates", "ported.json"), "utf8"));
    const native = manifest.commands
      .filter((c: { path: string[] }) => c.path[0] === "plan" && c.path.length === 2)
      .map((c: { path: string[] }) => c.path[1])
      .sort();
    expect(native).toEqual([
      "acknowledge",
      "check",
      "classify",
      "escalation-reset",
      "gate",
      "render",
      "resume",
      "update",
    ]);
    const help = (c: { args: string[] }) => c.args.includes("--help") || c.args.includes("-h");
    for (const sub of [
      "classify",
      "check",
      "render",
      "update",
      "escalation-reset",
      "acknowledge",
    ]) {
      for (const json of [true, false]) {
        expect(
          cases.some((c) => c.args[1] === sub && c.args.includes("--json") === json && c.native),
        ).toBe(true);
      }
      expect(cases.some((c) => c.args[1] === sub && help(c) && c.native)).toBe(true);
      expect(cases.some((c) => c.args[1] === sub && c.args.includes("--cwd") && c.native)).toBe(
        true,
      );
    }
    // `acknowledge` covers the acknowledgement, its inspection and a continuation natively; zod's
    // and citty's own errors stay with the TS.
    for (const id of [
      "acknowledge-repeat",
      "acknowledge-inspect",
      "acknowledge-continue-unconsumed",
      "acknowledge-records-the-review",
      "acknowledge-level-1",
    ]) {
      expect(cases.find((c) => c.id === `plan-cmd:${id}`)?.native, id).toBe(true);
    }
    const resume = oracle
      .loadCases()
      .filter((c) => c.args[0] === "plan" && c.args[1] === "resume" && c.native);
    for (const json of [true, false]) {
      expect(resume.some((c) => c.args.includes("--json") === json)).toBe(true);
    }
    expect(resume.some((c) => c.id === "plan-resume:recibo-firmado")).toBe(true);
    // `classify --diff` is native over git (D42); a base git cannot resolve stays with the TS.
    const diff = oracle.loadCases().filter((c) => c.id.startsWith("plan-diff:"));
    for (const json of [true, false]) {
      expect(diff.some((c) => c.args.includes("--json") === json && c.native)).toBe(true);
    }
    expect(diff.find((c) => c.id === "plan-diff:base-inexistente")?.native).toBeUndefined();
    // An audit session in the environment no longer sends update or escalation-reset to the TS.
    for (const id of ["update-audit-env-native", "reset-audit-env-native"]) {
      expect(cases.find((c) => c.id === `plan-cmd:${id}`)?.native, id).toBe(true);
    }
    // Git evidence, escalation records and acknowledge's zod and citty errors stay with the TS.
    for (const id of [
      "update-evidence-session-delegates",
      "reset-escalation-record-delegates",
      "acknowledge-invalid-reference-delegates",
      "acknowledge-extra-positional-delegates",
      "acknowledge-missing-opening-delegates",
    ]) {
      expect(cases.find((c) => c.id === `plan-cmd:${id}`)?.native, id).toBeUndefined();
    }
    for (const flag of ["--criticalArea", "--critical-area", "--files", "--dir"]) {
      expect(cases.some((c) => c.args[1] === "classify" && c.args.includes(flag) && c.native)).toBe(
        true,
      );
    }
    expect(cases.some((c) => c.args.length === 1 && c.native)).toBe(true);
  });

  // Covers: R73
  it("dominio en cada subcomando, sin workspace, con workspace ambiguo y con su salida de clack", () => {
    const cases = oracle.loadCases().filter((c) => c.id.startsWith("dominio:"));
    for (const sub of ["init", "list", "show", "reindex", "doctor"]) {
      const mine = cases.filter((c) => c.args[1] === sub && c.native);
      expect(
        mine.some((c) => c.args.includes("--help")),
        sub,
      ).toBe(true);
      expect(
        mine.some((c) => c.id.endsWith("-no-workspace")),
        sub,
      ).toBe(true);
      expect(
        mine.some((c) => !c.args.includes("--help") && (c as { setup?: unknown[] }).setup?.length),
        sub,
      ).toBe(true);
    }
    expect(cases.some((c) => c.args.some((a) => a.startsWith("--workspace")) && c.native)).toBe(
      true,
    );
    expect(cases.find((c) => c.id === "dominio:list-ambiguous")?.native).toBe(true);
    // Color, a width clack would wrap and a name the registry rejects stay with the TS.
    for (const id of [
      "list-force-color-delegates",
      "list-long-summary-delegates",
      "list-invalid-name-delegates",
    ]) {
      expect(cases.find((c) => c.id === `dominio:${id}`)?.native, id).toBeUndefined();
    }
  });

  // Covers: R73
  it("spec check mapea las entregas de una etapa en modo deliveries", () => {
    const cases = oracle.loadCases().filter((c) => c.id.startsWith("spec-deliveries:"));
    for (const id of ["mapped", "unmapped", "target-mismatch", "invalid-parts", "no-parts-file"]) {
      expect(cases.find((c) => c.id === `spec-deliveries:${id}`)?.native, id).toBe(true);
    }
    expect(
      cases.find((c) => c.id === "spec-deliveries:bad-json-parts-delegates")?.native,
    ).toBeUndefined();
  });

  // Covers: R73
  it("backup, migrations y preset nativos en cada subcomando", () => {
    const cases = oracle.loadCases();
    const groups: Record<string, string[]> = {
      backup: ["list", "restore", "prune"],
      migrations: ["list", "restore"],
      preset: ["init"],
    };
    for (const [group, subs] of Object.entries(groups)) {
      const mine = cases.filter((c) => c.id.startsWith(`${group}:`));
      expect(mine.some((c) => c.args.length === 2 && c.args[1] === "--help" && c.native)).toBe(
        true,
      );
      for (const sub of subs) {
        const native = mine.filter((c) => c.args[1] === sub && c.native);
        expect(
          native.some((c) => c.args.includes("--help") || c.args.includes("-h")),
          sub,
        ).toBe(true);
        expect(
          native.some((c) => !c.args.includes("--help") && !c.args.includes("-h")),
          sub,
        ).toBe(true);
      }
    }
    // An interactive confirm stays with the TS.
    for (const id of ["backup:restore-confirm-delegates", "migrations:restore-confirm-delegates"]) {
      expect(cases.find((c) => c.id === id)?.native, id).toBeUndefined();
    }
  });

  // Covers: R7
  it("selectsNative lee argv como el parser y el manifiesto", () => {
    const manifest = {
      commands: [{ path: ["--help"] }, { path: ["spec", "check"], flags: ["json", "help"] }],
    };
    expect(oracle.selectsNative(manifest, ["-h"])).toBe(true);
    expect(oracle.selectsNative(manifest, ["spec", "check", "x", "--json"])).toBe(true);
    expect(oracle.selectsNative(manifest, ["spec", "check", "--no-json"])).toBe(true);
    expect(oracle.selectsNative(manifest, ["spec", "check", "--cwd=x"])).toBe(false);
    expect(oracle.selectsNative(manifest, ["spec", "classify"])).toBe(false);
  });

  // Covers: R7
  it("selectsNative respeta requires como Manifest::select, entrada por entrada", () => {
    const manifest = {
      commands: [
        { path: ["sync"], flags: ["cwd", "apply", "json"], requires: [["apply"], ["json"]] },
        { path: ["remove"], flags: ["cwd", "yes"], requires: [["yes"]] },
        { path: ["audit"], flags: ["arm", "cwd", "host"], requires: [["arm"]] },
        { path: ["audit"], flags: ["disarm", "cwd"], requires: [["disarm"]] },
      ],
    };
    expect(oracle.selectsNative(manifest, ["sync"])).toBe(false);
    expect(oracle.selectsNative(manifest, ["sync", "--cwd", "x"])).toBe(false);
    expect(oracle.selectsNative(manifest, ["sync", "--apply"])).toBe(true);
    expect(oracle.selectsNative(manifest, ["remove", "x"])).toBe(false);
    expect(oracle.selectsNative(manifest, ["remove", "x", "--yes"])).toBe(true);
    // Two entries of one path: each one is checked on its own, flags and requires together.
    expect(oracle.selectsNative(manifest, ["audit"])).toBe(false);
    expect(oracle.selectsNative(manifest, ["audit", "--arm", "--host", "pi"])).toBe(true);
    expect(oracle.selectsNative(manifest, ["audit", "--disarm"])).toBe(true);
    expect(oracle.selectsNative(manifest, ["audit", "--disarm", "--host", "pi"])).toBe(false);
    expect(oracle.selectsNative(manifest, ["audit", "--arm", "--disarm"])).toBe(false);
    expect(oracle.selectsNative(manifest, ["audit", "--start", "s"])).toBe(false);
  });
});

interface JsonCompare {
  compareDoctorJson: (
    ts: string,
    rust: string,
    ctx: { tsVersion: string; rustVersion: string; tsCli: string; rustCli?: string },
    mask: string[],
  ) => Difference[];
}
const jsonCompare = (await import(
  pathToFileURL(resolve(root, "scripts", "js", "rust-oracle", "json-compare.mjs")).href
)) as JsonCompare;

describe("rust oracle: doctor --json comparison", () => {
  const sha = (file: string): string =>
    createHash("sha256").update(readFileSync(file)).digest("hex");

  /** Two entrypoints, a TS script and a Rust binary, and the reports each side would print. */
  function sides(): {
    ctx: { tsVersion: string; rustVersion: string; tsCli: string; rustCli: string };
    ts: Record<string, unknown>;
    rust: Record<string, unknown>;
    other: string;
  } {
    const dir = tmp();
    const tsCli = join(dir, "index.js");
    const rustCli = join(dir, "navori-rust");
    const other = join(dir, "other-bin");
    writeFileSync(tsCli, "ts entrypoint");
    writeFileSync(rustCli, "rust binary");
    writeFileSync(other, "some other file");
    const provenance = (cli: string, host: Record<string, unknown>, version: string) => ({
      cwd: "@WORK@/w",
      checkoutSha: null,
      invokedCli: cli,
      resolvedCli: realpathSync(cli),
      cliVersion: version,
      entrypointSha256: sha(cli),
      host,
    });
    const common = {
      ok: true,
      corruptedSettings: [{ path: ".claude/settings.json", error: "V8 text" }],
      mcpCoherenceIssues: [{ pluginId: "engram", kind: "unparseable", detail: "V8 text" }],
      codexHealth: {
        trust: {
          hooks: [
            { key: "a", status: "Trusted" },
            { key: "b", status: "Untrusted" },
          ],
        },
      },
      engineInventory: { claude: { agents: ["a", "b"], skills: [] } },
    };
    return {
      ctx: { tsVersion: "0.13.1", rustVersion: "0.13.2", tsCli, rustCli },
      ts: {
        ...common,
        provenance: provenance(
          tsCli,
          { platform: "darwin", arch: "arm64", node: "v22.1.0", bun: null },
          "0.13.1",
        ),
      },
      rust: {
        ...structuredClone(common),
        corruptedSettings: [{ path: ".claude/settings.json", error: "serde text" }],
        mcpCoherenceIssues: [{ pluginId: "engram", kind: "unparseable", detail: "serde text" }],
        provenance: provenance(rustCli, { platform: "darwin", arch: "arm64" }, "0.13.2"),
      },
      other,
    };
  }
  const mask = ["doctor-provenance", "parse-error", "version"];
  const text = (value: unknown): string => `${JSON.stringify(value, null, 2)}\n`;
  const kinds = (ds: Difference[]): string[] => ds.map((d) => d.kind);

  it("hides only the host versions, the entrypoint identity, the version and the parse text", () => {
    const { ctx, ts, rust } = sides();
    expect(jsonCompare.compareDoctorJson(text(ts), text(rust), ctx, mask)).toEqual([]);
  });

  it("a side that hashes the wrong file goes red, and so does a wrong resolved path", () => {
    const { ctx, ts, rust, other } = sides();
    const wrongHash = structuredClone(rust) as { provenance: Record<string, unknown> };
    wrongHash.provenance.entrypointSha256 = sha(other);
    expect(kinds(jsonCompare.compareDoctorJson(text(ts), text(wrongHash), ctx, mask))).toContain(
      "json-mask",
    );
    // reports and hashes some other file, consistently: resolvedCli is asserted first
    const wrongFile = structuredClone(rust) as { provenance: Record<string, unknown> };
    wrongFile.provenance.resolvedCli = realpathSync(other);
    wrongFile.provenance.entrypointSha256 = sha(other);
    const diffs = jsonCompare.compareDoctorJson(text(ts), text(wrongFile), ctx, mask);
    expect(diffs.map((d) => d.detail).join("\n")).toContain("provenance.resolvedCli");
    expect(diffs.map((d) => d.detail).join("\n")).toContain("provenance.entrypointSha256");
  });

  it("any other field, a key order, a missing row or a host.node on the Rust side stays red", () => {
    const { ctx, ts, rust } = sides();
    const run = (mutate: (r: Record<string, any>) => void): string[] => {
      const copy = structuredClone(rust) as Record<string, any>;
      mutate(copy);
      return kinds(jsonCompare.compareDoctorJson(text(ts), text(copy), ctx, mask));
    };
    expect(run((r) => (r.ok = false))).toEqual(["json:ok"]);
    expect(run((r) => (r.provenance.cwd = "@WORK@/x"))).toEqual(["json:provenance.cwd"]);
    expect(
      run((r) => {
        const { ok, ...rest } = r;
        for (const key of Object.keys(r)) delete r[key];
        Object.assign(r, rest, { ok });
      }),
    ).toContain("json-keys:(root)");
    expect(run((r) => r.codexHealth.trust.hooks.pop())).toEqual([
      "json-row:codexHealth.trust.hooks#b",
    ]);
    expect(run((r) => r.codexHealth.trust.hooks.reverse())).toEqual([
      "json-order:codexHealth.trust.hooks",
    ]);
    expect(run((r) => r.engineInventory.claude.agents.pop())).toEqual([
      "json-row:engineInventory.claude.agents#b",
    ]);
    expect(run((r) => (r.provenance.host.node = "v22.1.0"))).toEqual(["json-keys:provenance.host"]);
  });

  it("reports every difference by path, and the TS host.node must be a version", () => {
    const { ctx, ts, rust } = sides();
    const copy = structuredClone(rust) as Record<string, any>;
    copy.ok = false;
    copy.checks = 1;
    expect(kinds(jsonCompare.compareDoctorJson(text(ts), text(copy), ctx, mask))).toEqual([
      "json-keys:(root)",
      "json:ok",
    ]);
    const badNode = structuredClone(ts) as Record<string, any>;
    badNode.provenance.host.node = "22";
    expect(kinds(jsonCompare.compareDoctorJson(text(badNode), text(rust), ctx, mask))).toContain(
      "json-mask",
    );
  });

  it("the parse-error and version masks are scoped to their paths", () => {
    const { ctx, ts, rust } = sides();
    const copy = structuredClone(rust) as Record<string, any>;
    copy.codexHealth.trust.hooks[0].status = "serde text";
    expect(kinds(jsonCompare.compareDoctorJson(text(ts), text(copy), ctx, mask))).toEqual([
      "json:codexHealth.trust.hooks#a.status",
    ]);
    const version = structuredClone(rust) as Record<string, any>;
    version.provenance.cliVersion = "9.9.9";
    expect(kinds(jsonCompare.compareDoctorJson(text(ts), text(version), ctx, mask))).toEqual([
      "json:provenance.cliVersion",
    ]);
    // without the mask a real difference in the same field is not hidden either
    expect(kinds(jsonCompare.compareDoctorJson(text(ts), text(rust), ctx, []))).toContain(
      "json:corruptedSettings[0].error",
    );
  });

  it("hides the parser's message of a corrupt registration file, never an errno code", () => {
    const { ctx, ts, rust } = sides();
    const row = (reason: string, reference = "/w/.claude/settings.json") => ({
      engine: "claude",
      location: ".",
      kind: "hook",
      id: "h",
      registered: { status: "unverified", reason, reference },
    });
    const withRow = (base: Record<string, unknown>, r: unknown) => ({
      ...base,
      engineEvidence: [r],
    });
    const compare = (a: unknown, b: unknown) =>
      kinds(jsonCompare.compareDoctorJson(text(a), text(b), ctx, mask));
    expect(compare(withRow(ts, row("V8 says no")), withRow(rust, row("serde says no")))).toEqual(
      [],
    );
    // an errno code is a contract value, and so is any other file
    expect(compare(withRow(ts, row("EACCES")), withRow(rust, row("ENOTDIR")))).toEqual([
      "json:engineEvidence#claude|.|hook|h.registered.reason",
    ]);
    expect(
      compare(
        withRow(ts, row("V8 says no", "/w/notes.txt")),
        withRow(rust, row("serde says no", "/w/notes.txt")),
      ),
    ).toHaveLength(1);
  });

  it("a stdout that is not JSON.stringify's formatting is a difference of its own", () => {
    const { ctx, ts, rust } = sides();
    const compact = `${JSON.stringify(rust)}\n`;
    expect(kinds(jsonCompare.compareDoctorJson(text(ts), compact, ctx, mask))).toEqual([
      "json-format",
    ]);
    const body = `${JSON.stringify({ ok: false, error: "config-missing" })}\n`;
    expect(jsonCompare.compareDoctorJson(body, body, ctx, [])).toEqual([]);
  });
});
