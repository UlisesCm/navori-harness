import { afterEach, describe, expect, it } from "vitest";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/**
 * `scripts/js/rust-oracle/divergences.mjs`: the validator of the registry of declared divergences.
 * Each rule has a red case, built on a throw-away git repo so no test depends on the real history.
 */

interface Entry {
  id: string;
  ref: string;
  introducedBy: string;
  reason: string;
  kind: string;
  cases?: Record<string, string>;
  tests?: string[];
  rustTests?: string[];
  rustOnly?: boolean;
}
interface Diff {
  kind: string;
  detail: string;
}
interface Divergences {
  fingerprint: (d: Diff[]) => string;
  validate: (entries: Entry[], ctx: { repo: string; pin: string }) => string[];
  applyCli: (
    entries: Entry[],
    results: Array<{ id: string; differences: Diff[] }>,
    opts?: { partial?: boolean },
  ) => { declared: string[]; errors: string[] };
  declaredCaseIds: (entries: Entry[]) => Set<string>;
}

const here = dirname(fileURLToPath(import.meta.url));
const mod = (await import(
  pathToFileURL(
    resolve(here, "..", "..", "..", "..", "scripts", "js", "rust-oracle", "divergences.mjs"),
  ).href
)) as Divergences;

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const write = (path: string, content: string): void => {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, content);
};

interface Fixture {
  repo: string;
  pin: string;
  introduced: string;
  sideBranch: string;
}

/** pin -> introduced (HEAD), plus a commit on a side branch that is not an ancestor of HEAD. */
function fixture(): Fixture {
  const repo = mkdtempSync(join(tmpdir(), "navori-divergences-test-"));
  dirs.push(repo);
  const git = (...args: string[]): string => {
    const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...args], {
      cwd: repo,
      encoding: "utf8",
    });
    expect(r.status, r.stderr).toBe(0);
    return r.stdout.trim();
  };
  git("init", "-q", "-b", "main");
  write(join(repo, "a.txt"), "pin");
  git("add", ".");
  git("commit", "-q", "-m", "pin");
  const pin = git("rev-parse", "HEAD");
  git("checkout", "-q", "-b", "side");
  write(join(repo, "side.txt"), "side");
  git("add", ".");
  git("commit", "-q", "-m", "side");
  const sideBranch = git("rev-parse", "HEAD");
  git("checkout", "-q", "main");
  write(join(repo, "b.txt"), "change");
  git("add", ".");
  git("commit", "-q", "-m", "introduced");
  const introduced = git("rev-parse", "HEAD");
  write(
    join(repo, "crates", "navori-oracle-tests", "tests", "parity.rs"),
    'fn t() { support::declared("x-change"); }\n',
  );
  write(
    join(repo, "crates", "navori-core", "src", "lib.rs"),
    "// Divergence: x-change\n#[test]\nfn pins_the_new_behaviour() {}\n",
  );
  return { repo, pin, introduced, sideBranch };
}

const valid = (f: Fixture, over: Partial<Entry> = {}): Entry => ({
  id: "x-change",
  ref: "#1610",
  introducedBy: f.introduced,
  reason: "behaviour changed on purpose",
  kind: "module",
  tests: ["parity"],
  rustTests: ["crates/navori-core/src/lib.rs::pins_the_new_behaviour"],
  ...over,
});

const check = (f: Fixture, entry: Entry): string[] =>
  mod.validate([entry], { repo: f.repo, pin: f.pin });

describe("validate", () => {
  it("accepts a post-pin entry pinned by a Rust test", () => {
    const f = fixture();
    expect(check(f, valid(f))).toEqual([]);
  });

  it("rejects an introducedBy that is already in the pin", () => {
    const f = fixture();
    expect(check(f, valid(f, { introducedBy: f.pin })).join("\n")).toMatch(/already in the pin/);
  });

  it("accepts a rustOnly entry whose introducedBy is already in the pin", () => {
    const f = fixture();
    expect(check(f, valid(f, { introducedBy: f.pin, rustOnly: true }))).toEqual([]);
  });

  it("keeps the other rules for a rustOnly entry", () => {
    const f = fixture();
    const errors = check(
      f,
      valid(f, { introducedBy: f.sideBranch, rustOnly: true, rustTests: [] }),
    ).join("\n");
    expect(errors).toMatch(/not an ancestor of HEAD/);
    expect(errors).toMatch(/rustTests is empty/);
    expect(check(f, valid(f, { rustOnly: "yes" as unknown as boolean })).join("\n")).toMatch(
      /rustOnly must be a boolean/,
    );
  });

  it("rejects an introducedBy that is not an ancestor of HEAD", () => {
    const f = fixture();
    expect(check(f, valid(f, { introducedBy: f.sideBranch })).join("\n")).toMatch(
      /not an ancestor of HEAD/,
    );
  });

  it("accepts an introducedBy reached through MERGE_HEAD while a merge is being concluded", () => {
    const f = fixture();
    const merge = spawnSync(
      "git",
      [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.com",
        "merge",
        "-q",
        "--no-commit",
        "--no-ff",
        "side",
      ],
      { cwd: f.repo, encoding: "utf8" },
    );
    expect(merge.status, merge.stderr).toBe(0);
    expect(check(f, valid(f, { introducedBy: f.sideBranch }))).toEqual([]);
  });

  it("rejects a non-sha introducedBy", () => {
    const f = fixture();
    expect(check(f, valid(f, { introducedBy: "main" })).join("\n")).toMatch(/40-hex/);
  });

  it("rejects an invalid ref and an empty reason", () => {
    const f = fixture();
    expect(check(f, valid(f, { ref: "see chat" })).join("\n")).toMatch(/ref must be/);
    expect(check(f, valid(f, { reason: "  " })).join("\n")).toMatch(/reason is empty/);
    expect(check(f, valid(f, { ref: "spec 0057 R24" }))).toEqual([]);
  });

  it("rejects a glob in a cli case id and a malformed fingerprint", () => {
    const f = fixture();
    const cli = valid(f, { kind: "cli", tests: undefined, cases: { "doctor:*": "sha256:abc" } });
    const errors = check(f, cli).join("\n");
    expect(errors).toMatch(/exact, no globs/);
    expect(errors).toMatch(/sha256:<hex> fingerprint/);
  });

  it("rejects a cli entry without cases and a module entry without tests", () => {
    const f = fixture();
    expect(check(f, valid(f, { kind: "cli", tests: undefined })).join("\n")).toMatch(/needs cases/);
    expect(check(f, valid(f, { tests: [] })).join("\n")).toMatch(/lists the parity tests/);
    expect(check(f, valid(f, { tests: ["missing"] })).join("\n")).toMatch(/test "missing" has no/);
  });

  it("rejects a declared() call and a module entry that do not name each other (#2014)", () => {
    const f = fixture();
    write(
      join(f.repo, "crates", "navori-oracle-tests", "tests", "other.rs"),
      'fn t() { support::declared("x-change"); support::declared("ghost"); }\n',
    );
    const errors = check(f, valid(f)).join("\n");
    expect(errors).toMatch(/other\.rs calls declared\("x-change"\) but the entry does not list it/);
    expect(errors).toMatch(/other\.rs calls declared\("ghost"\): no such registry entry/);
    write(join(f.repo, "crates", "navori-oracle-tests", "tests", "parity.rs"), "fn t() {}\n");
    expect(check(f, valid(f, { tests: ["parity", "other"] })).join("\n")).toMatch(
      /lists parity\.rs, which never calls declared\("x-change"\)/,
    );
  });

  it("rejects an entry without a Rust test", () => {
    const f = fixture();
    expect(check(f, valid(f, { rustTests: [] })).join("\n")).toMatch(
      /no Rust test pins the new behaviour/,
    );
  });

  it("rejects a Rust test that lacks the Divergence comment, or points at a missing file", () => {
    const f = fixture();
    expect(
      check(f, valid(f, { rustTests: ["crates/navori-core/src/lib.rs::other_fn"] })).join("\n"),
    ).toMatch(/lacks the "\/\/ Divergence: x-change" comment/);
    expect(check(f, valid(f, { rustTests: ["crates/none.rs::f"] })).join("\n")).toMatch(
      /existing file/,
    );
  });

  it("rejects a Rust test that cites an id the registry does not have", () => {
    const f = fixture();
    write(
      join(f.repo, "crates", "navori-core", "src", "other.rs"),
      "// Divergence: ghost-entry\n#[test]\nfn orphan() {}\n",
    );
    expect(check(f, valid(f)).join("\n")).toMatch(
      /cites "\/\/ Divergence: ghost-entry" but the registry has no such entry/,
    );
  });

  it("rejects a duplicated id and a non-slug id", () => {
    const f = fixture();
    expect(mod.validate([valid(f), valid(f)], { repo: f.repo, pin: f.pin }).join("\n")).toMatch(
      /duplicated id/,
    );
    expect(check(f, valid(f, { id: "X*" })).join("\n")).toMatch(/lowercase slug/);
  });
});

describe("applyCli", () => {
  const diffs: Diff[] = [{ kind: "stdout", detail: "first difference at byte 0" }];
  const entry = (hash: string): Entry => ({
    id: "x-change",
    ref: "#1610",
    introducedBy: "a".repeat(40),
    reason: "r",
    kind: "cli",
    cases: { "doctor:one": hash },
    rustTests: [],
  });

  it("fingerprints a byte difference without its offset or stream sizes (#1938)", () => {
    const at = (offset: number, ts: number, rust: number, excerpt: string): Diff[] => [
      {
        kind: "stdout",
        detail: `first difference at byte ${offset} (ts ${ts} bytes, rust ${rust} bytes): ${excerpt}`,
      },
    ];
    const same = 'ts "◇  Next steps" vs rust "▲  Render pending"';
    // the same divergence after host-dependent text of another length
    expect(mod.fingerprint(at(9457, 11608, 11749, same))).toBe(
      mod.fingerprint(at(9012, 11163, 11304, same)),
    );
    // a different divergence is still CHANGED
    expect(mod.fingerprint(at(9457, 11608, 11749, same))).not.toBe(
      mod.fingerprint(at(9457, 11608, 11749, 'ts "◇  Next steps" vs rust "▲  Render failed"')),
    );
    // the stream is part of the fingerprint
    const detail = `first difference at byte 1 (ts 2 bytes, rust 3 bytes): ${same}`;
    expect(mod.fingerprint([{ kind: "stdout", detail }])).not.toBe(
      mod.fingerprint([{ kind: "stderr", detail }]),
    );
  });

  it("declares a case whose diff matches the fingerprint", () => {
    const out = mod.applyCli(
      [entry(mod.fingerprint(diffs))],
      [{ id: "doctor:one", differences: diffs }],
    );
    expect(out).toEqual({ declared: ["doctor:one"], errors: [] });
  });

  it("reports a case that no longer differs as STALE", () => {
    const out = mod.applyCli(
      [entry(mod.fingerprint(diffs))],
      [{ id: "doctor:one", differences: [] }],
    );
    expect(out.errors.join("\n")).toMatch(/doctor:one is STALE/);
    expect(out.declared).toEqual([]);
  });

  it("reports a case whose diff changed as CHANGED", () => {
    const other: Diff[] = [{ kind: "stdout", detail: "another difference" }];
    const out = mod.applyCli(
      [entry(mod.fingerprint(diffs))],
      [{ id: "doctor:one", differences: other }],
    );
    expect(out.errors.join("\n")).toMatch(/doctor:one CHANGED/);
  });

  it("reports a missing case unless the run is partial", () => {
    const e = entry(mod.fingerprint(diffs));
    expect(mod.applyCli([e], []).errors.join("\n")).toMatch(/does not exist/);
    expect(mod.applyCli([e], [], { partial: true }).errors).toEqual([]);
  });

  it("fingerprints the kind and detail in order", () => {
    const a = mod.fingerprint(diffs);
    expect(a).toMatch(/^sha256:[0-9a-f]{64}$/);
    expect(mod.fingerprint([...diffs, { kind: "exit", detail: "ts 0 vs rust 1" }])).not.toBe(a);
    expect(mod.declaredCaseIds([entry(a)])).toEqual(new Set(["doctor:one"]));
  });
});
