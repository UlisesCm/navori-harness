import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { describe, expect, it } from "vitest";

/**
 * Spec 0054 T15 — the preservation check. Fixed text fixtures only: the repo
 * run at the bottom reads the working tree and git, it never runs the suite.
 */

interface Preservation {
  compareFile: (input: {
    label: string;
    baseTexts: string[];
    nowText: string;
    removedCases?: string[];
    rowIds?: boolean;
  }) => string[];
  checkPreservation: (input: {
    config: Record<string, unknown>;
    changes: { modified: string[]; deleted: string[] };
    readBase: (path: string) => string | null;
    readNow: (path: string) => string | null;
    survivors?: string[];
    suites?: string[];
    baseSuites?: string[] | null;
    notes?: string[];
  }) => string[];
  parseNameStatus: (output: string) => { modified: string[]; deleted: string[] };
  rustTestExists: (spec: string) => boolean;
  rustTestFns: (text: string) => Set<string>;
  retiredOracleViolations: (
    entries: unknown[],
    liveIds: Set<string> | null,
    surfaceIds?: Set<string> | null,
  ) => string[];
  baseSuiteLists: (readBase: (path: string) => string | null) => string[] | null;
  compareLiteralBaseline: (input: {
    baseline: { positive?: unknown[]; negative?: unknown[] };
    expected: { positive: number; negative: number; equivalenceCase: string };
    nowText: string;
  }) => string[];
}

const here = dirname(fileURLToPath(import.meta.url));
const SCRIPT = resolve(
  here,
  "..",
  "..",
  "..",
  "..",
  "scripts",
  "js",
  "check-test-preservation.mjs",
);
// Loaded by computed URL: a static import would pull the root script under this package's rootDir.
const {
  compareFile,
  compareLiteralBaseline,
  checkPreservation,
  parseNameStatus,
  rustTestExists,
  rustTestFns,
  baseSuiteLists,
  retiredOracleViolations,
} = (await import(pathToFileURL(SCRIPT).href)) as Preservation;

const BASE = [
  "// Covers: R1, R2",
  'it("a", () => {});',
  'it("b", () => {});',
  "// Covers: #12",
  'it("c", () => {});',
].join("\n");

describe("check-test-preservation", () => {
  // Covers: R7, R8, R9
  it("detecta un Covers perdido, un caso de menos y una mutación que no rompe nada", () => {
    expect(compareFile({ label: "f", baseTexts: [BASE], nowText: BASE })).toEqual([]);

    const lostCovers = BASE.replace("R2", "R9");
    expect(compareFile({ label: "f", baseTexts: [BASE], nowText: lostCovers })).toContain(
      'f: lost "Covers: R2"',
    );

    const fewer = BASE.replace('it("c", () => {});', "");
    expect(compareFile({ label: "f", baseTexts: [BASE], nowText: fewer }).join("\n")).toContain(
      "2 cases, baseline 3",
    );
    // A documented removal is allowed, an undocumented one is named.
    expect(
      compareFile({ label: "f", baseTexts: [BASE], nowText: fewer, removedCases: ["c"] }),
    ).toEqual([]);
    const renamed = fewer.replace('it("b"', 'it("z"');
    expect(
      compareFile({ label: "f", baseTexts: [BASE], nowText: renamed, removedCases: ["c"] }),
    ).toContain('f: case removed without documentation: "b"');
    expect(
      compareFile({ label: "f", baseTexts: [BASE], nowText: BASE, removedCases: ["c"] }),
    ).toContain('f: "c" is listed as removed but still exists');

    // Table rows count for a merged file.
    const table = ['it.each(ROWS)("$id", () => {});', '  id: "x",', '  id: "y",', '  id: "z",'];
    expect(
      compareFile({ label: "m", baseTexts: [BASE], nowText: table.join("\n"), rowIds: true }).join(
        "\n",
      ),
    ).toContain('lost "Covers: R1"');
    expect(
      compareFile({
        label: "m",
        baseTexts: ["it('a', () => {});"],
        nowText: table.join("\n"),
        rowIds: true,
      }),
    ).toEqual([]);

    // Literal baseline: shrunk counts or a missing equivalence case fail.
    const expected = { positive: 2, negative: 1, equivalenceCase: "same tokens" };
    const nowText = 'it("same tokens", () => {});';
    expect(
      compareLiteralBaseline({
        baseline: { positive: ["a", "b"], negative: ["c"] },
        expected,
        nowText,
      }),
    ).toEqual([]);
    expect(
      compareLiteralBaseline({
        baseline: { positive: ["a"], negative: [] },
        expected,
        nowText: "",
      }),
    ).toHaveLength(3);
  });

  // Covers: R7
  it("la config del repo sobre el árbol actual conserva casos y Covers", () => {
    const run = spawnSync("node", [SCRIPT], { encoding: "utf8" });
    expect(run.stderr).toBe("");
    expect(run.status).toBe(0);
    expect(run.stdout).toContain("preserved");
  });

  // Covers: R8
  it("una fuente ausente en el merge-base (fusión ya aterrizada) no rompe el guard", () => {
    const real = JSON.parse(
      readFileSync(resolve(SCRIPT, "..", "test-preservation.config.json"), "utf8"),
    );
    const dir = mkdtempSync(resolve(tmpdir(), "preservation-"));
    try {
      const config = resolve(dir, "config.json");
      writeFileSync(
        config,
        JSON.stringify({
          baseRef: real.baseRef,
          files: real.files,
          retired: real.retired ?? [],
          merges: [
            { ...real.merges[0], from: ["packages/cli/src/__tests__/ya-no-existe.test.ts"] },
          ],
        }),
      );
      const run = spawnSync("node", [SCRIPT, "--config", config], { encoding: "utf8" });
      expect(run.stderr).toBe("");
      expect(run.status).toBe(0);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  const TWO = ["// Covers: R1", 'it("a", () => {});', 'it("b", () => {});'].join("\n");
  const ONE = ["// Covers: R1", 'it("a", () => {});'].join("\n");
  const files = (map: Record<string, string>) => (path: string) => map[path] ?? null;

  // Covers: R21
  it("descubre los .test.ts cambiados o borrados del diff contra el merge-base", () => {
    const diff = ["M\ta.test.ts", "D\tb.test.ts", "A\tc.test.ts", "M\tnotes.txt", "M\td.mjs"];
    expect(parseNameStatus(diff.join("\n"))).toEqual({
      modified: ["a.test.ts"],
      deleted: ["b.test.ts"],
    });
  });

  // Covers: R21
  it("un caso borrado sin removedCases falla nombrando el archivo", () => {
    const run = (config: Record<string, unknown>) =>
      checkPreservation({
        config,
        changes: { modified: ["x/y.test.ts"], deleted: [] },
        readBase: files({ "x/y.test.ts": TWO }),
        readNow: files({ "x/y.test.ts": ONE }),
      });
    expect(run({}).join("\n")).toContain("x/y.test.ts: 1 cases, baseline 2");
    const declared = { path: "x/y.test.ts", removedCases: [{ title: "b", reason: "dup of a" }] };
    expect(run({ files: [declared] })).toEqual([]);
  });

  // Covers: R21
  it("un removedCases sin motivo falla", () => {
    const out = checkPreservation({
      config: {
        files: [{ path: "x/y.test.ts", removedCases: [{ title: "b", reason: " " }, "a"] }],
      },
      changes: { modified: ["x/y.test.ts"], deleted: [] },
      readBase: files({ "x/y.test.ts": TWO }),
      readNow: files({ "x/y.test.ts": ONE }),
    });
    expect(out).toContain('x/y.test.ts: removed case "b" has no reason');
    expect(out).toContain("x/y.test.ts: removedCases entries must be { title, reason }");
  });

  // Covers: R21
  it("una etiqueta Covers perdida pasa solo si removedCovers la declara con motivo", () => {
    const base = ["// Covers: R1", "// Covers: R2", 'it("a", () => {});'].join("\n");
    const run = (removedCovers?: unknown[]) =>
      checkPreservation({
        config: { files: [{ path: "x/y.test.ts", ...(removedCovers ? { removedCovers } : {}) }] },
        changes: { modified: ["x/y.test.ts"], deleted: [] },
        readBase: files({ "x/y.test.ts": base }),
        readNow: files({ "x/y.test.ts": ONE }),
      });
    expect(run()).toEqual(['x/y.test.ts: lost "Covers: R2"']);
    expect(run([{ token: "R2", reason: "requirement retired by its spec" }])).toEqual([]);
    expect(run([{ token: "R2", reason: " " }])).toEqual([
      'x/y.test.ts: removed Covers "R2" has no reason',
    ]);
    expect(run(["R2"])).toContain("x/y.test.ts: removedCovers entries must be { token, reason }");
  });

  // Covers: R21
  it("un archivo borrado exige removedCases o una fusión que lo absorba", () => {
    const run = (config: Record<string, unknown>, now: string) =>
      checkPreservation({
        config,
        changes: { modified: ["into.test.ts"], deleted: ["old.test.ts"] },
        readBase: files({ "old.test.ts": TWO, "into.test.ts": ONE }),
        readNow: files({ "into.test.ts": now }),
      });
    expect(run({}, ONE).join("\n")).toContain(
      'old.test.ts: file deleted without removedCases for "a", "b"',
    );
    const merge = { into: "into.test.ts", from: ["old.test.ts"], reason: "same class" };
    // 1 baseline case in `into` plus 2 absorbed need 3 cases (or declared removals) afterwards.
    expect(run({ merges: [merge] }, ONE).join("\n")).toContain("into.test.ts: 1 cases, baseline 3");
    const absorbed = `${TWO}\nit("c", () => {});`;
    expect(run({ merges: [merge] }, absorbed)).toEqual([]);
    const noReason = { into: "into.test.ts", from: ["old.test.ts"] };
    expect(run({ merges: [noReason] }, absorbed)).toContain("into.test.ts: merge has no reason");
  });
  describe("retired areas", () => {
    const AREA = "packages/cli/src/lib/master/";
    const OLD = `packages/cli/src/lib/master/__tests__/close.test.ts`;
    const OLD_TEXT = [
      "// Covers: R1 — spec 0054",
      "// Covers: R2",
      'it("a", () => {});',
      "it.each(ROWS)(`$id`, () => {});",
    ].join("\n");
    const KEPT = "packages/cli/src/__tests__/kept.test.ts";
    const KEPT_TEXT = ["// Covers: R1 — spec 0054", 'it("k", () => {});'].join("\n");
    const entry = {
      reason: "master moved to Rust",
      paths: [AREA],
      uncovered: ["R2"],
      rust: ["crates/navori-core/src/spec/gate.rs::scoped_only_with_pending_later_work"],
    };
    const run = (
      retired: unknown[],
      over: {
        survivors?: string[];
        suites?: string[];
        baseSuites?: string[] | null;
        now?: Record<string, string>;
      } = {},
      notes?: string[],
    ) =>
      checkPreservation({
        config: { retired },
        changes: { modified: [], deleted: [OLD] },
        readBase: files({ [OLD]: OLD_TEXT }),
        readNow: files(over.now ?? { [KEPT]: KEPT_TEXT }),
        survivors: over.survivors ?? [KEPT],
        suites: over.suites ?? ["src/__tests__/kept.test.ts"],
        baseSuites: over.baseSuites === undefined ? [] : over.baseSuites,
        notes,
      });

    // Covers: R21
    it("a deletion names the Rust test that replaces it, or says the feature was retired, not ported", () => {
      const { rust: _rust, ...bare } = entry;
      expect(run([bare]).join("\n")).toContain('names no Rust test in "rust"');
      expect(run([{ ...bare, noRust: "retired by decision" }])).toEqual([]);
      expect(run([{ ...entry, noRust: "retired by decision" }]).join("\n")).toContain(
        "alternatives",
      );
      const missing = run([
        { ...entry, rust: ["crates/navori-core/src/spec/gate.rs::no_such_test"] },
      ]);
      expect(missing.join("\n")).toContain("is not an existing .rs file or test fn");
      const escaping = run([{ ...entry, rust: ["../outside.rs"] }]);
      expect(escaping.join("\n")).toContain("is not an existing .rs file or test fn");
    });

    // Covers: R21
    it("a Rust coverage name is an exact test fn: never a pattern, a comment or a helper", () => {
      const file = "crates/navori-cli/tests/gate_contract.rs";
      expect(rustTestExists(`${file}::an_unknown_kind_exits_2_with_the_one_line_usage`)).toBe(true);
      expect(rustTestExists(file)).toBe(true);
      // Regex metacharacters and prefixes of a real name are not names.
      expect(rustTestExists(`${file}::foo|.*`)).toBe(false);
      expect(rustTestExists(`${file}::.*`)).toBe(false);
      expect(rustTestExists(`${file}::an_unknown_kind`)).toBe(false);
      // Non-test fns (here the fixture helper) and missing files do not count.
      expect(rustTestExists(`${file}::repo`)).toBe(false);
      expect(rustTestExists("crates/navori-cli/tests/no_such_file.rs")).toBe(false);
      const source = [
        "// fn commented() {}",
        "/// fn doc_comment() {}",
        "fn helper() {}",
        "#[test]",
        "fn real() {}",
        "#[tokio::test]",
        "/// doc between",
        "async fn async_real() {}",
        "#[derive(Debug)]",
        "fn derived() {}",
      ].join("\n");
      expect([...rustTestFns(source)].sort()).toEqual(["async_real", "real"]);
    });

    // Covers: R21
    it("a declared retirement passes with a non-literal case and names the file and the uncovered token", () => {
      const notes: string[] = [];
      expect(run([entry], {}, notes)).toEqual([]);
      expect(notes).toContain(`retired ${OLD}`);
      expect(notes).toContain("uncovered by any surviving test: R2");
      expect(notes).not.toContain("uncovered by any surviving test: 0054:R1");
      // The same deletion without a declaration still fails.
      expect(run([]).join("\n")).toContain("file deleted without removedCases");
    });

    // Covers: R21
    it("rejects a retirement without reason, outside packages/cli/src or with a glob", () => {
      expect(run([{ ...entry, reason: " " }])).toContain("retired[0]: retired area has no reason");
      for (const path of ["packages/core/x/", "packages/cli/src/../../x/", "packages/cli/src/*/"])
        expect(run([{ ...entry, paths: [AREA, path] }]).join("\n")).toContain(
          `is not a literal path under packages/cli/src/`,
        );
    });

    // Covers: R21
    it("rejects a retirement that leaves a test under the path or in the CI suites", () => {
      const survivor = `${AREA}__tests__/open.test.ts`;
      expect(run([entry], { survivors: [survivor, KEPT] }).join("\n")).toContain(
        `${survivor} still exists under a retired path`,
      );
      const listed = run([entry], { suites: ["src/lib/master/__tests__/close.test.ts"] });
      expect(listed.join("\n")).toContain("is still listed in the CI suites");
      const artifact = run([entry], { suites: ["src/lib/master/__tests__/close-"] });
      expect(artifact.join("\n")).toContain("is still listed in the CI suites");
    });

    // Covers: R21
    it("does not excuse an edited test", () => {
      const out = checkPreservation({
        config: { retired: [entry] },
        changes: { modified: [`${AREA}x.test.ts`], deleted: [] },
        readBase: files({ [`${AREA}x.test.ts`]: TWO }),
        readNow: files({ [`${AREA}x.test.ts`]: ONE }),
        survivors: [],
        suites: [],
      });
      expect(out.join("\n")).toContain(`${AREA}x.test.ts: 1 cases, baseline 2`);
    });

    // Covers: R21
    it("fails unless uncovered names exactly the Covers tokens no surviving test carries", () => {
      expect(run([{ ...entry, uncovered: [] }])).toContain(
        'retired[0]: Covers "R2" has no surviving CI-run test and is not in uncovered',
      );
      expect(run([{ ...entry, uncovered: ["R2", "0054:R1"] }])).toContain(
        'retired[0]: uncovered lists "0054:R1" but a surviving CI-run test covers it or no retired file carried it',
      );
    });

    // Covers: R21
    it("another spec's R<n> does not cover a lost one, and a bare token is always uncovered", () => {
      const other = ["// Covers: R1 — spec 0099", 'it("k", () => {});'].join("\n");
      const out = run([entry], { now: { [KEPT]: other } }).join("\n");
      expect(out).toContain('Covers "0054:R1" has no surviving CI-run test');
      // The bare R2 stays uncovered even when a surviving test names a bare R2 too.
      const bare = ["// Covers: R1 — spec 0054, R2", 'it("k", () => {});'].join("\n");
      expect(run([entry], { now: { [KEPT]: bare } })).toEqual([]);
      const bareKept = ["// Covers: R2", "// Covers: R1 — spec 0054"].join("\n");
      expect(
        run([{ ...entry, uncovered: [] }], { now: { [KEPT]: bareKept } }).join("\n"),
      ).toContain('Covers "R2" has no surviving CI-run test');
    });

    // Covers: R21
    it("a surviving test that CI does not run is not coverage", () => {
      const unlisted = "packages/cli/src/__tests__/unlisted.test.ts";
      const now = { [KEPT]: "it('k', () => {});", [unlisted]: KEPT_TEXT };
      const out = run([entry], { survivors: [KEPT, unlisted], now }).join("\n");
      expect(out).toContain('Covers "0054:R1" has no surviving CI-run test');
      // The same test, once a CI suite lists it, covers the token.
      const listed = run([entry], {
        survivors: [KEPT, unlisted],
        now,
        suites: ["src/__tests__/unlisted.test.ts"],
      });
      expect(listed).toEqual([]);
    });

    // Covers: R21
    it("reads the suite lists of the base from asset-suites.mjs and post-cutover-check.mjs", () => {
      const root = resolve(SCRIPT, "..");
      const lists = baseSuiteLists((path) => readFileSync(resolve(root, "..", "..", path), "utf8"));
      expect(lists).toContain("src/__tests__/check-test-preservation.test.ts");
      expect(lists).toContain("src/lib/assets/__tests__/retired-names.test.ts");
      expect(lists).toContain("src/engines/pi/__tests__/first-class-e2e.test.ts");
      expect(baseSuiteLists(() => null)).toBeNull();
      expect(baseSuiteLists(() => "export const ASSET_SUITES = [];")).toBeNull();
    });

    // Covers: R21
    it("a retired file the base's suites ran must be declared in wasInCi", () => {
      const baseSuites = ["src/lib/master/__tests__/close.test.ts"];
      const notes: string[] = [];
      expect(run([entry], { baseSuites }, notes).join("\n")).toContain(
        `${OLD} ran in CI at the merge-base and is not in wasInCi`,
      );
      expect(run([{ ...entry, wasInCi: [OLD] }], { baseSuites }, notes)).toEqual([]);
      expect(notes).toContain(`was in CI: ${OLD}`);
      expect(run([{ ...entry, wasInCi: [OLD] }]).join("\n")).toContain(
        `wasInCi lists "${OLD}" but it did not run in CI at the merge-base`,
      );
      expect(run([entry], { baseSuites: null }).join("\n")).toContain(
        "cannot read the CI suite lists at the merge-base",
      );
    });
  });
});

describe("retiredOracleCases", () => {
  it("rejects a retired surface: id that is not a case of the surface golden", () => {
    const entry = (id: string) => ({ id, disposition: "unmodeled-stop", reason: "rejected" });
    const golden = new Set(["surface:no-such-command"]);
    expect(retiredOracleViolations([entry("surface:no-such-command")], null, golden)).toEqual([]);
    expect(retiredOracleViolations([entry("surface:no-such-comand")], null, golden)).toEqual([
      "retiredOracleCases[0]: surface:no-such-comand is not a case of the CLI surface golden",
    ]);
    // other ids are not checked against the golden
    expect(retiredOracleViolations([entry("plan:x")], null, golden)).toEqual([]);
  });

  it("wants an id, a disposition and a reason, and no retired id left in the cases", () => {
    const ok = { id: "a:b", disposition: "unmodeled-stop", reason: "the TS rejected it" };
    expect(retiredOracleViolations([ok], new Set(["other"]))).toEqual([]);
    expect(retiredOracleViolations([ok], new Set(["a:b"]))).toEqual([
      "retiredOracleCases[0]: a:b is retired but still an oracle case",
    ]);
    expect(
      retiredOracleViolations([{ id: "x", disposition: "nope", reason: " " }, ok, ok], null),
    ).toEqual([
      "retiredOracleCases[0]: x needs a disposition (unmodeled-stop | obsolete | modeled)",
      "retiredOracleCases[0]: x has no reason",
      "retiredOracleCases[2]: a:b is declared twice",
    ]);
  });
});
