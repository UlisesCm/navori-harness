import { describe, it, expect, afterEach } from "vitest";
import { spawnSync, execFileSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve, dirname } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import {
  CEILINGS_SOURCE,
  COMPUTED_BLOCKS_WITHOUT_BUDGET,
  DOC_BUDGETS,
  MANAGED_ASSET_PATHSPECS,
  SESSION_CONTEXT_DELIVERY_BUDGET_CHARS,
  countWords,
  managedBlockId,
  parseCeilingTable,
  simulateContextDelivery,
} from "../../scripts/doc-budgets.ts";

/**
 * #815 — `pnpm check:doc-budgets` → `packages/cli/scripts/check-doc-budgets.mjs`.
 *
 * The script reads the whole-file ceilings from `scripts/doc-budgets.ts` (a path
 * resolved relative to itself, #917) and the managed-block ones from the Rust
 * table, then shells out to `git ls-files` in the real repo (there is no
 * `--cwd`/`--repo` override, unlike `check-render.mjs`), so these tests run it
 * against a throwaway REPO whose layout mimics the pieces it reads: a git repo
 * with a budgets module, a Rust ceiling table, a `CLAUDE.md` and the managed
 * trees it discovers — a copy of the real script per fixture, since the script
 * hardcodes its own `..`-relative REPO_ROOT from `import.meta.url`.
 *
 * The fixture's budgets module re-exports the real one, so the real parser runs,
 * and overrides `DOC_BUDGETS`: the ceilings are what each case is exercising.
 * The real tables are asserted directly in the last describe block.
 */

const __dirname = dirname(fileURLToPath(import.meta.url));
const REAL_SCRIPT = resolve(__dirname, "..", "..", "scripts", "check-doc-budgets.mjs");
const REPO_ROOT = resolve(__dirname, "..", "..", "..", "..");
const REAL_MODULE_URL = new URL("../../scripts/doc-budgets.ts", import.meta.url).href;

/** A Rust source holding a ceiling table shaped like `doc_budget.rs`. */
function rustTable(ceilings: Record<string, number>, declared = Object.keys(ceilings).length) {
  const rows = Object.entries(ceilings).map(([id, words]) => `    ("${id}", ${words}),`);
  return [
    `pub const CEILINGS: [(&str, usize); ${declared}] = [`,
    "    // a comment line",
    ...rows,
    "];",
    "",
  ].join("\n");
}

/** The real repo's managed-block ceilings. */
function realCeilings() {
  return parseCeilingTable(readFileSync(join(REPO_ROOT, CEILINGS_SOURCE), "utf-8"));
}

interface RunResult {
  status: number;
  combined: string;
}

function run(args: string[], cwd: string): RunResult {
  const script = join(cwd, "packages/cli/scripts/check-doc-budgets.mjs");
  const r = spawnSync("node", [script, ...args], { encoding: "utf-8", cwd });
  return {
    status: r.status ?? -1,
    combined: (r.stdout ?? "") + (r.stderr ?? ""),
  };
}

let dirs: string[] = [];

/**
 * Build a throwaway repo shaped like the pieces this script reads.
 *
 * A managed asset path in `budgets` becomes a row of the fixture's Rust table
 * (next to `navori-agents`, which has no source asset); any other path is a
 * whole-file ceiling. `extraFiles` maps a repo-relative path to its content, for the cases that
 * need a plugin or preset asset on top of the baseline core block (#917).
 */
function seedRepo(
  budgets: Record<string, number>,
  extraFiles: Record<string, string> = {},
): string {
  const repo = mkdtempSync(join(tmpdir(), "navori-doc-budgets-"));
  dirs.push(repo);

  mkdirSync(join(repo, "packages/cli/scripts"), { recursive: true });
  mkdirSync(join(repo, "packages/core/core-assets/managed"), { recursive: true });

  // The real script, copied verbatim so REPO_ROOT, its budgets-module import and
  // its Rust table resolve inside the fixture instead of the real checkout.
  const scriptSrc = readFileSync(REAL_SCRIPT, "utf-8");
  writeFileSync(join(repo, "packages/cli/scripts/check-doc-budgets.mjs"), scriptSrc);

  const wholeFiles: Record<string, number> = {};
  const ceilings: Record<string, number> = { "navori-agents": 1 };
  for (const [rel, ceiling] of Object.entries(budgets)) {
    const id = managedBlockId(rel);
    if (id === undefined) wholeFiles[rel] = ceiling;
    else ceilings[id] = ceiling;
  }
  writeFileSync(
    join(repo, "packages/cli/scripts/doc-budgets.ts"),
    [
      `export * from ${JSON.stringify(REAL_MODULE_URL)};`,
      `export const DOC_BUDGETS: Readonly<Record<string, number>> = ${JSON.stringify(wholeFiles)};`,
      "",
    ].join("\n"),
  );
  mkdirSync(dirname(join(repo, CEILINGS_SOURCE)), { recursive: true });
  writeFileSync(join(repo, CEILINGS_SOURCE), rustTable(ceilings));

  writeFileSync(join(repo, "CLAUDE.md"), "one two three four five\n");
  writeFileSync(join(repo, "packages/core/core-assets/managed/foo.md"), "alpha beta gamma\n");

  for (const [rel, content] of Object.entries(extraFiles)) {
    mkdirSync(dirname(join(repo, rel)), { recursive: true });
    writeFileSync(join(repo, rel), content);
  }

  execFileSync("git", ["init", "-q"], { cwd: repo });
  execFileSync("git", ["add", "-A"], { cwd: repo });
  execFileSync("git", ["-c", "user.email=t@t.com", "-c", "user.name=t", "commit", "-qm", "seed"], {
    cwd: repo,
  });
  return repo;
}

describe("check-doc-budgets (#815)", () => {
  afterEach(() => {
    for (const d of dirs) {
      try {
        rmSync(d, { recursive: true, force: true });
      } catch {
        // best-effort
      }
    }
    dirs = [];
  });

  it("exits 0 when every budgeted file is within its ceiling", () => {
    const repo = seedRepo({
      "CLAUDE.md": 10,
      "packages/core/core-assets/managed/foo.md": 10,
    });
    const result = run([], repo);
    expect(result.status).toBe(0);
    expect(result.combined).toContain("within their word ceiling");
  });

  it("fails when a budgeted file exceeds its word ceiling", () => {
    const repo = seedRepo({
      "CLAUDE.md": 2, // "one two three four five" is 5 words > 2
      "packages/core/core-assets/managed/foo.md": 10,
    });
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("over their word ceiling");
    expect(result.combined).toContain("CLAUDE.md: 5 words > 2 ceiling");
  });

  it("fails when a budgeted file no longer exists, naming the manifest to fix", () => {
    const repo = seedRepo({
      "CLAUDE.md": 10,
      "packages/core/core-assets/managed/foo.md": 10,
      "packages/core/core-assets/managed/ghost.md": 10,
    });
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("match no managed file");
    expect(result.combined).toContain("ghost");
    expect(result.combined).toContain(CEILINGS_SOURCE);
    expect(result.combined).not.toContain("navori-agents");
  });

  it("fails when a whole-file entry no longer exists, naming the module to fix", () => {
    const repo = seedRepo({
      "CLAUDE.md": 10,
      "AGENTS.md": 10,
      "packages/core/core-assets/managed/foo.md": 10,
    });
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("no longer exist");
    expect(result.combined).toContain("AGENTS.md");
    expect(result.combined).toContain("update packages/cli/scripts/doc-budgets.ts");
  });

  it("fails when a ceiling lowered in the Rust table no longer fits the asset", () => {
    const repo = seedRepo({ "CLAUDE.md": 10 }, { [CEILINGS_SOURCE]: rustTable({ foo: 2 }) });
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain(
      "packages/core/core-assets/managed/foo.md: 3 words > 2 ceiling",
    );
    expect(result.combined).toContain(CEILINGS_SOURCE);
  });

  it("fails instead of reading in part a table that disagrees with its declared length", () => {
    const repo = seedRepo({ "CLAUDE.md": 10 }, { [CEILINGS_SOURCE]: rustTable({ foo: 10 }, 2) });
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("declares 2 rows but 1 were read");
    expect(result.combined).toContain(CEILINGS_SOURCE);
  });

  it("fails when a managed .md exists but is missing from the manifest", () => {
    const repo = seedRepo({
      "CLAUDE.md": 10,
      // "foo.md" intentionally omitted
    });
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("without a ceiling");
    expect(result.combined).toContain("packages/core/core-assets/managed/foo.md");
    expect(result.combined).toContain(CEILINGS_SOURCE);
  });

  // #908 — the ≥5% headroom policy from #815 lived only in prose and eroded
  // silently across two ceiling raises. This warns (doesn't fail) when a
  // budgeted file's margin drops below 5% of its actual word count.
  it("warns (without failing) when a file's headroom drops below 5%", () => {
    const repo = seedRepo({
      "CLAUDE.md": 10, // "one two three four five" = 5 words, margin 5/5 = 100% headroom, fine
      "packages/core/core-assets/managed/foo.md": 4, // "alpha beta gamma" = 3 words, margin 1/3 = 33%, fine
    });
    const result = run([], repo);
    expect(result.status).toBe(0);
    expect(result.combined).not.toContain("below 5% headroom");
  });

  it("emits a WARNING when margin is under 5% of the actual word count, still exits 0", () => {
    const repo = seedRepo({
      // "one two three four five" = 5 words; ceiling 5 -> margin 0 -> 0% headroom
      "CLAUDE.md": 5,
      "packages/core/core-assets/managed/foo.md": 10,
    });
    const result = run([], repo);
    expect(result.status).toBe(0);
    expect(result.combined).toContain("below 5% headroom");
    expect(result.combined).toContain("CLAUDE.md: 5/5 words (0.0% headroom, < 5%)");
  });

  it("--list prints words/ceiling/margin per file and exits 0, even over budget", () => {
    const repo = seedRepo({
      "CLAUDE.md": 2,
      "packages/core/core-assets/managed/foo.md": 10,
    });
    const result = run(["--list"], repo);
    expect(result.status).toBe(0);
    expect(result.combined).toContain("CLAUDE.md: 5/2 words (margin -3)");
    expect(result.combined).toContain(
      "packages/core/core-assets/managed/foo.md: 3/10 words (margin 7)",
    );
  });

  // #917 — discovery used to sweep `core-assets/managed/` only, so 18 static
  // assets (6 plugin blocks + 12 preset `stack.md`) shipped with no ceiling.
  const PLUGIN_ASSET = "packages/plugins/demo/managed/demo-protocol.md";
  const PRESET_ASSET = "packages/core/core-assets/presets/demo/managed/stack.md";

  it("fails when a plugin managed block is missing from the budgets module", () => {
    const repo = seedRepo(
      { "CLAUDE.md": 10, "packages/core/core-assets/managed/foo.md": 10 },
      { [PLUGIN_ASSET]: "delta epsilon\n" },
    );
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("without a ceiling");
    expect(result.combined).toContain(PLUGIN_ASSET);
    expect(result.combined).toContain(
      `add a "demo-protocol" row to CEILINGS in ${CEILINGS_SOURCE}`,
    );
  });

  // A new asset must not inherit the ceiling of a block that already has its id (#2207).
  it.each(["foo", "navori-agents"])("fails when an asset repeats the block id %s", (id) => {
    const asset = `packages/plugins/demo/managed/${id}.md`;
    const repo = seedRepo(
      { "CLAUDE.md": 10, "packages/core/core-assets/managed/foo.md": 10 },
      { [asset]: "delta\n" },
    );
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("repeat a block id");
    expect(result.combined).toContain(`${asset} ("${id}" is already taken`);
  });

  it("fails when a preset stack.md is missing from the budgets module", () => {
    const repo = seedRepo(
      { "CLAUDE.md": 10, "packages/core/core-assets/managed/foo.md": 10 },
      { [PRESET_ASSET]: "zeta eta theta\n" },
    );
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("without a ceiling");
    expect(result.combined).toContain(PRESET_ASSET);
  });

  it("measures plugin and preset assets once they carry a ceiling", () => {
    const repo = seedRepo(
      {
        "CLAUDE.md": 10,
        "packages/core/core-assets/managed/foo.md": 10,
        [PLUGIN_ASSET]: 1, // "delta epsilon" is 2 words > 1
        [PRESET_ASSET]: 10,
      },
      { [PLUGIN_ASSET]: "delta epsilon\n", [PRESET_ASSET]: "zeta eta theta\n" },
    );
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("over their word ceiling");
    expect(result.combined).toContain(`${PLUGIN_ASSET}: 2 words > 1 ceiling`);
  });

  /**
   * #930 — the prose surface navori self-hosts. `AGENTS.md` matches no
   * `MANAGED_ASSET_PATHSPECS` glob (it is a rendered FILE, not a source
   * asset), so it is listed explicitly in `DOC_BUDGETS` — same standing as
   * `CLAUDE.md` — and the plain per-path loop hard-fails on it exactly the
   * same way. Closes the defect: before #930 nothing here even looked at
   * `AGENTS.md`, so it was "green" only because it was never checked.
   */
  it("fails when the self-hosted AGENTS.md exceeds its word ceiling", () => {
    const repo = seedRepo(
      {
        "CLAUDE.md": 10,
        "packages/core/core-assets/managed/foo.md": 10,
        "AGENTS.md": 2, // "one two three four five" is 5 words > 2
      },
      { "AGENTS.md": "one two three four five\n" },
    );
    const result = run([], repo);
    expect(result.status).toBe(1);
    expect(result.combined).toContain("over their word ceiling");
    expect(result.combined).toContain("AGENTS.md: 5 words > 2 ceiling");
  });

  /**
   * #919 — `.claude/context/` is delivered by the SessionStart hook under its
   * OWN accumulated, in-order budget (`SESSION_CONTEXT_DELIVERY_BUDGET_CHARS`),
   * not a per-file word ceiling. This is a WARNING, never a failure — this
   * repo's own surface is already over the delivery budget today, so a hard
   * fail here would turn the gate red from the day this ships.
   */
  it("warns when a .claude/context/ file would deliver as a pointer, still exits 0", () => {
    const first = "a".repeat(7889); // fits alone: 1 (separator) + 7889 = 7890 <= 8000
    const second = "b".repeat(189); // 7892 (separator after first) + 189 = 8081 > 8000
    const repo = seedRepo(
      { "CLAUDE.md": 10, "packages/core/core-assets/managed/foo.md": 10 },
      {
        ".claude/context/10-orquestacion.md": first,
        ".claude/context/40-cierre-sesion.md": second,
      },
    );
    const result = run([], repo);
    expect(result.status).toBe(0);
    expect(result.combined).toContain("would deliver as a POINTER");
    expect(result.combined).toContain(".claude/context/40-cierre-sesion.md");
    expect(result.combined).toContain("7892 chars");
    // The file that fits stays unmentioned as a culprit — only the degraded
    // one gets a line, and it names what came before it, not its own size.
    expect(result.combined).not.toContain(".claude/context/10-orquestacion.md: files ahead");
  });

  it("stays silent about .claude/context/ when every file delivers inline", () => {
    const repo = seedRepo(
      { "CLAUDE.md": 10, "packages/core/core-assets/managed/foo.md": 10 },
      { ".claude/context/10-orquestacion.md": "a".repeat(100) },
    );
    const result = run([], repo);
    expect(result.status).toBe(0);
    expect(result.combined).not.toContain("would deliver as a POINTER");
  });

  it("says nothing about .claude/context/ when the repo has no context dir", () => {
    const repo = seedRepo({
      "CLAUDE.md": 10,
      "packages/core/core-assets/managed/foo.md": 10,
    });
    const result = run([], repo);
    expect(result.status).toBe(0);
    expect(result.combined).not.toContain(".claude/context/");
  });

  /**
   * Confirms this repo's OWN `.claude/context/` is the live case the warning
   * exists for (#919's audit measured it at 12681 bytes against an 8000-char
   * budget) — this runs the REAL script against the REAL repo, not a
   * synthetic fixture, so a fix that shrinks the surface below the budget is
   * meant to flip this test green-without-the-warning, not break it: the
   * assertion that must survive is "degrades without failing", not the
   * specific file name.
   */
  it("warns about navori-harness's own .claude/context/ surface without failing the gate", () => {
    const result = run([], REPO_ROOT);
    expect(result.status).toBe(0);
    const files = readdirSync(join(REPO_ROOT, ".claude", "context"))
      .filter((name) => name.endsWith(".md"))
      .sort()
      .map((name) => ({
        path: `.claude/context/${name}`,
        chars: readFileSync(join(REPO_ROOT, ".claude", "context", name), "utf-8").length,
      }));
    const delivery = simulateContextDelivery(files, SESSION_CONTEXT_DELIVERY_BUDGET_CHARS);
    const pointers = delivery.filter((f) => f.delivered === "pointer");
    if (pointers.length > 0) {
      expect(result.combined).toContain("would deliver as a POINTER");
      for (const f of pointers) expect(result.combined).toContain(f.path);
    } else {
      expect(result.combined).not.toContain("would deliver as a POINTER");
    }
  });

  it("passes when the self-hosted AGENTS.md is within its word ceiling", () => {
    const repo = seedRepo(
      {
        "CLAUDE.md": 10,
        "packages/core/core-assets/managed/foo.md": 10,
        "AGENTS.md": 10,
      },
      { "AGENTS.md": "one two three four five\n" },
    );
    const result = run([], repo);
    expect(result.status).toBe(0);
    expect(result.combined).toContain("within their word ceiling");
  });
});

/**
 * #917 — the ceilings live in source files, not a JSON under `scripts/`: the
 * whole-file ones in the module, the managed-block ones in the Rust table it
 * parses. These assert that contract, independent of the gate script.
 */
describe("doc-budgets module (#917)", () => {
  it("is the single source of truth — the scripts/ manifest is gone", () => {
    expect(existsSync(join(REPO_ROOT, "packages/cli/scripts/doc-budgets.manifest.json"))).toBe(
      false,
    );
    expect(Object.keys(realCeilings()).length).toBeGreaterThan(20);
    expect(countWords("alpha beta gamma")).toBe(3);
    // #1520: render markers are not prose; other HTML comments still count.
    const open = '<!-- navori:managed id="x" hash="1" -->';
    const close = '<!-- /navori:managed id="x" -->';
    const inline = "alpha <!-- navori:if-not onPi -->beta<!-- /navori:if-not -->";
    expect(countWords(`${open}\n${inline}\ngamma\n${close}`)).toBe(3);
    expect(countWords("<!-- a comment --> alpha")).toBe(5);
  });

  it("names the computed blocks it deliberately leaves unbudgeted", () => {
    expect([...COMPUTED_BLOCKS_WITHOUT_BUDGET]).toEqual([
      "contexto-proyecto",
      "agentes-disponibles",
    ]);
    for (const id of COMPUTED_BLOCKS_WITHOUT_BUDGET) {
      expect(Object.keys(realCeilings())).not.toContain(id);
    }
  });

  it("gives every discovered managed asset a ceiling with ≥5% headroom", () => {
    const discovered = execFileSync("git", ["ls-files", "--", ...MANAGED_ASSET_PATHSPECS], {
      cwd: REPO_ROOT,
      encoding: "utf-8",
    })
      .split("\n")
      .filter(Boolean);
    expect(discovered.length).toBeGreaterThan(20);

    const ceilings = realCeilings();
    const thin: string[] = [];
    for (const rel of discovered) {
      const ceiling = ceilings[managedBlockId(rel) ?? ""];
      expect(ceiling, `${rel} has no ceiling`).toBeDefined();
      const words = countWords(readFileSync(join(REPO_ROOT, rel), "utf-8"));
      // `ceiling` is defined per the assertion above; the guard is for the type.
      if (ceiling !== undefined && (ceiling - words) / words < 0.05) thin.push(rel);
    }
    expect(thin, "managed assets below the 5% headroom policy").toEqual([]);
  });

  /**
   * The ceilings are keyed by RENDERED BLOCK ID. Preset blocks are the one
   * non-obvious case: every `presets/*.json` declares its extra as
   * `stack-<preset>`, not `stack`.
   */
  it("maps every ceiling onto the block id that renders it", () => {
    expect(managedBlockId("packages/core/core-assets/managed/operaciones-seguras.md")).toBe(
      "operaciones-seguras",
    );
    expect(managedBlockId("packages/plugins/tgrep/managed/tgrep-search-v2.md")).toBe(
      "tgrep-search-v2",
    );
    expect(
      managedBlockId("packages/core/core-assets/presets/vite-react-ts-mantine/managed/stack.md"),
    ).toBe("stack-vite-react-ts-mantine");
    // `CLAUDE.md` is a FILE ceiling, not a block: it must not map to an id.
    expect(managedBlockId("CLAUDE.md")).toBeUndefined();
  });

  it("reads rows past comments and fails on a duplicate id or a missing table", () => {
    const source = [
      "pub const CEILINGS: [(&str, usize); 2] = [",
      '    // ("commented", 1),',
      '    ("a", 1), // trailing reason',
      "",
      '    ("b", 22),',
      "];",
    ].join("\n");
    expect(parseCeilingTable(source)).toEqual({ a: 1, b: 22 });
    expect(() => parseCeilingTable(rustTable({ a: 1 }).replace("];", '    ("a", 2),\n];'))).toThrow(
      'duplicate id "a"',
    );
    expect(() => parseCeilingTable("pub const OTHER: usize = 1;\n")).toThrow("no CEILINGS table");
  });

  /**
   * The characters budget is the hook's, mirrored here so `doctor` can report
   * against it without parsing a shell script. Mirrors drift; this is the guard.
   */
  it("mirrors the SessionStart hook's own delivery budget", () => {
    const hook = readFileSync(
      join(REPO_ROOT, "packages/core/core-assets/hooks/session-start-context.sh"),
      "utf-8",
    );
    expect(hook).toContain(`NAVORI_CTX_BUDGET:-${SESSION_CONTEXT_DELIVERY_BUDGET_CHARS}`);
  });

  /**
   * #955 — `CLAUDE.md` was the ONE budgeted file with no blocking headroom
   * check: `:418` covers every discovered managed asset and the test below
   * covers `AGENTS.md`, but the rendered `CLAUDE.md` matches no
   * `MANAGED_ASSET_PATHSPECS` glob, so only the non-blocking warning in
   * `check-doc-budgets.mjs` ever looked at it — and it is the file that
   * eroded. Same policy, same enforcement, no exemption.
   */
  it("gives the self-hosted CLAUDE.md a whole-file ceiling with ≥5% headroom", () => {
    const ceiling = DOC_BUDGETS["CLAUDE.md"];
    expect(ceiling, "CLAUDE.md has no ceiling").toBeDefined();
    const words = countWords(readFileSync(join(REPO_ROOT, "CLAUDE.md"), "utf-8"));
    expect(words).toBeGreaterThan(0);
    expect((ceiling! - words) / words).toBeGreaterThanOrEqual(0.05);
  });

  /**
   * #930 — the defect the issue names literally: before this, `AGENTS.md` had
   * no whole-file ceiling at all in `DOC_BUDGETS`, so `check-doc-budgets.mjs`
   * never even looked at it. `"AGENTS.md"` must carry ≥5% headroom over this
   * repo's real file, same policy as every other explicit entry.
   */
  it("gives the self-hosted AGENTS.md a whole-file ceiling with ≥5% headroom", () => {
    const ceiling = DOC_BUDGETS["AGENTS.md"];
    expect(ceiling, "AGENTS.md has no ceiling").toBeDefined();
    const words = countWords(readFileSync(join(REPO_ROOT, "AGENTS.md"), "utf-8"));
    expect(words).toBeGreaterThan(0);
    expect((ceiling! - words) / words).toBeGreaterThanOrEqual(0.05);
  });
});
