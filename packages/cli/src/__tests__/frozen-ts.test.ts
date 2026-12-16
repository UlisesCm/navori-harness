import { afterEach, describe, expect, it } from "vitest";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/**
 * `scripts/js/frozen-ts.mjs`: the preparer of the frozen TS reference. The real build (bun install
 * + tsdown of the pin) is exercised by `bun run frozen-ts`; here only throw-away git repos and
 * pre-stamped trees, so nothing installs or builds.
 */

interface Prepared {
  root: string;
  commit: string;
  cli: string;
  src: string;
  version: string;
  built: boolean;
}
interface Frozen {
  readPin: (path?: string) => string;
  overlayRoots: (repo: string) => string[];
  overlayHash: (repo: string) => string;
  overlay: (root: string, repo?: string, commit?: string) => boolean;
  prepare: (opts?: { commit?: string; dir?: string; repo?: string }) => Prepared;
  formatEnv: (result: { root: string; cli: string }) => string;
  frozenStepEnv: (prepareFn?: () => { root: string; cli: string }) => Record<string, string>;
  PATCH_FILE: string;
  PATCH_DECLARATION: string;
  patchedFiles: (patch: string) => string[];
  validatePatch: (decl: PatchDeclaration, ctx: { pin: string; patch: string }) => string[];
  readPatch: (repo: string) => { decl: PatchDeclaration; patch: string; hash: string } | null;
  applyPatch: (root: string, patch: string) => void;
}
interface PatchDeclaration {
  pin: string;
  introducedBy: string;
  reason: string;
  files: string[];
}

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, "..", "..", "..", "..");
const frozen = (await import(
  pathToFileURL(join(repoRoot, "scripts", "js", "frozen-ts.mjs")).href
)) as Frozen;

const dirs: string[] = [];
const tmp = (): string => {
  const dir = mkdtempSync(join(tmpdir(), "navori-frozen-test-"));
  dirs.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const write = (path: string, content: string): void => {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, content);
};

/** A minimal repo with the overlay inputs `build.rs` embeds. */
function fakeRepo(): string {
  const repo = tmp();
  write(join(repo, "packages", "core", "core-assets", "a.txt"), "a1");
  write(join(repo, "packages", "plugins", "p1", "plugin.json"), "{}");
  write(join(repo, "packages", "plugins", "p1", "skills", "s.md"), "s1");
  write(join(repo, "packages", "plugins", "p1", "node_modules", "x", "i.js"), "ignored");
  write(join(repo, "crates", "ported.json"), "{}");
  return repo;
}

/** A frozen tree whose `copy-assets.mjs` only counts how many times it ran. */
function fakeFrozenTree(): string {
  const root = tmp();
  write(
    join(root, "packages", "cli", "scripts", "copy-assets.mjs"),
    `import { appendFileSync } from "node:fs";\nappendFileSync("copy-count", "x");\n`,
  );
  write(
    join(root, "packages", "cli", "package.json"),
    JSON.stringify({ name: "navori", version: "9.9.9" }),
  );
  write(join(root, "packages", "core", "core-assets", "stale.txt"), "stale");
  return root;
}

const sha = (n: string): string => n.repeat(40);

describe("readPin", () => {
  it("reads the commit of packaging/legacy.json", () => {
    const pin = frozen.readPin(join(repoRoot, "packaging", "legacy.json"));
    expect(pin).toMatch(/^[0-9a-f]{40}$/);
  });

  it("rejects a commit that is not a 40-hex sha", () => {
    const file = join(tmp(), "legacy.json");
    writeFileSync(file, JSON.stringify({ commit: "HEAD" }));
    expect(() => frozen.readPin(file)).toThrow(/40-hex/);
  });
});

describe("overlay roots", () => {
  it("are exactly the roots crates/navori-core/build.rs embeds, plus ported.json", () => {
    const plugins = readdirSync(join(repoRoot, "packages", "plugins"), { withFileTypes: true })
      .filter((e) => e.isDirectory())
      .map((e) => join("packages", "plugins", e.name))
      .sort();
    expect(frozen.overlayRoots(repoRoot)).toEqual([
      join("packages", "core", "core-assets"),
      ...plugins,
      join("crates", "ported.json"),
    ]);
    const buildRs = readFileSync(join(repoRoot, "crates", "navori-core", "build.rs"), "utf8");
    expect(buildRs).toContain('repo.join("packages/core/core-assets")');
    expect(buildRs).toContain('repo.join("packages/plugins")');
  });

  it("hash changes with any input byte and ignores node_modules", () => {
    const repo = fakeRepo();
    const before = frozen.overlayHash(repo);
    write(join(repo, "packages", "plugins", "p1", "node_modules", "x", "i.js"), "still ignored");
    expect(frozen.overlayHash(repo)).toBe(before);
    write(join(repo, "crates", "ported.json"), '{"changed":true}');
    expect(frozen.overlayHash(repo)).not.toBe(before);
  });
});

describe("overlay", () => {
  it("replaces the data roots, runs the frozen copy-assets, and re-applies only when the hash changed", () => {
    const repo = fakeRepo();
    const root = fakeFrozenTree();
    const runs = (): number =>
      readFileSync(join(root, "packages", "cli", "copy-count"), "utf8").length;

    expect(frozen.overlay(root, repo)).toBe(true);
    expect(readFileSync(join(root, "packages", "core", "core-assets", "a.txt"), "utf8")).toBe("a1");
    // The pin's own asset that dev does not have is kept (see the next test).
    expect(existsSync(join(root, "packages", "core", "core-assets", "stale.txt"))).toBe(true);
    expect(existsSync(join(root, "packages", "plugins", "p1", "skills", "s.md"))).toBe(true);
    expect(existsSync(join(root, "packages", "plugins", "p1", "node_modules"))).toBe(false);
    expect(readFileSync(join(root, "crates", "ported.json"), "utf8")).toBe("{}");
    expect(runs()).toBe(1);

    expect(frozen.overlay(root, repo)).toBe(false);
    expect(runs()).toBe(1);

    write(join(repo, "packages", "core", "core-assets", "a.txt"), "a2");
    expect(frozen.overlay(root, repo)).toBe(true);
    expect(readFileSync(join(root, "packages", "core", "core-assets", "a.txt"), "utf8")).toBe("a2");
    expect(runs()).toBe(2);
  });
});

describe("overlay never deletes", () => {
  it("keeps a pin asset that dev retired, also on a re-apply after the source file is gone", () => {
    const repo = fakeRepo();
    const root = fakeFrozenTree();
    write(join(repo, "packages", "core", "core-assets", "hooks", "audit-mode-x.sh"), "dev");
    write(join(root, "packages", "core", "core-assets", "hooks", "audit-mode-x.sh"), "pin");
    write(join(root, "packages", "plugins", "gone", "plugin.json"), "{}");
    frozen.overlay(root, repo);
    // dev retires the asset and the plugin: the overlay source changes, so it is re-applied.
    rmSync(join(repo, "packages", "core", "core-assets", "hooks", "audit-mode-x.sh"));
    write(join(repo, "packages", "core", "core-assets", "a.txt"), "a3");
    expect(frozen.overlay(root, repo)).toBe(true);
    expect(
      readFileSync(
        join(root, "packages", "core", "core-assets", "hooks", "audit-mode-x.sh"),
        "utf8",
      ),
    ).toBe("dev");
    expect(existsSync(join(root, "packages", "plugins", "gone", "plugin.json"))).toBe(true);
  });
});

/** Commits everything under `repo` (a git repo is created if needed); returns the commit. */
function commitAll(repo: string): string {
  const git = (...args: string[]): string => {
    const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...args], {
      cwd: repo,
      encoding: "utf8",
    });
    expect(r.status, r.stderr).toBe(0);
    return r.stdout.trim();
  };
  git("init", "-q");
  git("add", "-f", ".");
  git("commit", "-q", "-m", "pin");
  return git("rev-parse", "HEAD");
}

describe("overlay resets to the pin", () => {
  it("drops a post-pin asset dev retired, keeps a pin asset dev retired, in a reused tree", () => {
    const repo = fakeRepo();
    write(join(repo, "packages", "core", "core-assets", "pin-only.txt"), "pin");
    const commit = commitAll(repo);
    const root = fakeFrozenTree();
    // A previous apply left a post-pin asset (dev has since retired it) in the tree.
    write(join(root, "packages", "core", "core-assets", "post-pin.txt"), "later");
    write(join(root, "packages", "plugins", "late", "plugin.json"), "{}");
    rmSync(join(repo, "packages", "core", "core-assets", "pin-only.txt"));

    expect(frozen.overlay(root, repo, commit)).toBe(true);
    const assets = join(root, "packages", "core", "core-assets");
    expect(existsSync(join(assets, "post-pin.txt"))).toBe(false);
    expect(existsSync(join(root, "packages", "plugins", "late"))).toBe(false);
    expect(existsSync(join(assets, "stale.txt"))).toBe(false);
    expect(readFileSync(join(assets, "pin-only.txt"), "utf8")).toBe("pin");
    expect(readFileSync(join(assets, "a.txt"), "utf8")).toBe("a1");
  });

  it("resets a tree whose stamp predates the reset, even when its hash matches the current data", () => {
    const repo = fakeRepo();
    const commit = commitAll(repo);
    const root = fakeFrozenTree();
    // The code before #1894 overlaid without deleting and stamped the bare data hash.
    write(join(root, "packages", "core", "core-assets", "retired.txt"), "left over");
    write(join(root, ".overlay"), frozen.overlayHash(repo));

    expect(frozen.overlay(root, repo, commit)).toBe(true);
    expect(existsSync(join(root, "packages", "core", "core-assets", "retired.txt"))).toBe(false);
    expect(frozen.overlay(root, repo, commit)).toBe(false);
  });
});

describe("frozenStepEnv", () => {
  it("returns the two variables of the prepared tree and lets a prepare error through", () => {
    expect(frozen.frozenStepEnv(() => ({ root: "/r", cli: "/r/cli.js" }))).toEqual({
      NAVORI_FROZEN_TS: "/r",
      NAVORI_TS_CLI: "/r/cli.js",
    });
    expect(() =>
      frozen.frozenStepEnv(() => {
        throw new Error("commit x is not available");
      }),
    ).toThrow(/not available/);
  });
});

/** A throw-away git repo with one commit that has no TS tree. */
function repoWithoutTs(): { repo: string; commit: string } {
  const repo = tmp();
  const git = (...args: string[]): string => {
    const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...args], {
      cwd: repo,
      encoding: "utf8",
    });
    expect(r.status, r.stderr).toBe(0);
    return r.stdout.trim();
  };
  git("init", "-q");
  write(join(repo, "README.txt"), "no TS here");
  git("add", ".");
  git("commit", "-q", "-m", "init");
  const commit = git("rev-parse", "HEAD");
  return { repo, commit };
}

describe("prepare", () => {
  const bunVersion = (): string =>
    spawnSync("bun", ["--version"], { encoding: "utf8" }).stdout.trim();
  const stamp = (commit: string, extra: object = {}): string =>
    `${JSON.stringify({ commit, bunVersion: bunVersion(), nodeMajor: Number(process.versions.node.split(".")[0]), ...extra })}\n`;

  it("fails naming the oracle-ref tag when the commit is in no remote", () => {
    const { repo } = repoWithoutTs();
    expect(() => frozen.prepare({ commit: sha("a"), dir: tmp(), repo })).toThrow(
      /oracle-ref\/0\.13\.1/,
    );
  });

  it("fetches the commit itself when origin has no tag", () => {
    const { repo, commit } = repoWithoutTs();
    const clone = tmp();
    expect(spawnSync("git", ["clone", "-q", "--no-local", repo, clone]).status).toBe(0);
    // an object the clone lacks: a second commit pushed to the origin after the clone
    write(join(repo, "later.txt"), "x");
    const git = (...args: string[]): string =>
      spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...args], {
        cwd: repo,
        encoding: "utf8",
      }).stdout.trim();
    git("add", ".");
    git("commit", "-q", "-m", "later");
    const later = git("rev-parse", "HEAD");
    expect(later).not.toBe(commit);
    // no TS entry there, so a successful fetch ends in the "not a TS tree" error, not "not available"
    expect(() => frozen.prepare({ commit: later, dir: tmp(), repo: clone })).toThrow(
      /not a TS tree/,
    );
  });

  it("reuses a tree whose stamp matches, without fetching or building", () => {
    const repo = fakeRepo();
    const commit = commitAll(repo);
    const dir = tmp();
    const root = join(dir, commit);
    write(join(root, ".ready"), stamp(commit));
    write(join(root, "packages", "cli", "scripts", "copy-assets.mjs"), "");
    write(
      join(root, "packages", "cli", "package.json"),
      JSON.stringify({ name: "navori", version: "9.9.9" }),
    );

    const result = frozen.prepare({ commit, dir, repo });
    expect(result.built).toBe(false);
    expect(result.root).toBe(root);
    expect(result.cli).toBe(join(root, "packages", "cli", "dist", "index.js"));
    expect(result.src).toBe(join(root, "packages", "cli", "src"));
    expect(result.version).toBe("9.9.9");
    expect(existsSync(join(root, "packages", "core", "core-assets", "a.txt"))).toBe(true);
  });

  it("gives the tree the workspace version of Cargo.toml", () => {
    const repo = fakeRepo();
    const commit = commitAll(repo);
    write(join(repo, "packaging", "legacy.json"), JSON.stringify({ commit }));
    write(join(repo, "Cargo.toml"), '[workspace.package]\nversion = "9.9.10"\n');
    const dir = tmp();
    const root = join(dir, commit);
    write(join(root, ".ready"), stamp(commit));
    write(join(root, "packages", "cli", "scripts", "copy-assets.mjs"), "");
    write(
      join(root, "packages", "cli", "package.json"),
      JSON.stringify({ name: "navori", version: "9.9.9" }),
    );

    expect(frozen.prepare({ commit, dir, repo }).version).toBe("9.9.10");
    expect(
      JSON.parse(readFileSync(join(root, "packages", "cli", "package.json"), "utf8")).version,
    ).toBe("9.9.10");
  });

  it("refuses a commit without packages/cli/src/index.ts, also when the stamp differs", () => {
    const { repo, commit } = repoWithoutTs();
    const dir = tmp();

    expect(() => frozen.prepare({ commit, dir, repo })).toThrow(/no packages\/cli\/src\/index\.ts/);

    // A tree stamped with another bun is not reused: it goes down the same refusal path.
    write(join(dir, commit, ".ready"), stamp(commit, { bunVersion: "0.0.0" }));
    expect(() => frozen.prepare({ commit, dir, repo })).toThrow(/no packages\/cli\/src\/index\.ts/);
  });

  it("rejects a value that is not a sha", () => {
    expect(() => frozen.prepare({ commit: "main", dir: tmp(), repo: tmp() })).toThrow(/40-hex/);
  });
});

describe("formatEnv", () => {
  it("prints NAVORI_FROZEN_TS and NAVORI_TS_CLI", () => {
    expect(frozen.formatEnv({ root: "/r", cli: "/r/packages/cli/dist/index.js" })).toBe(
      "NAVORI_FROZEN_TS=/r\nNAVORI_TS_CLI=/r/packages/cli/dist/index.js\n",
    );
  });
});

/** A one-file git patch that turns `before` into `after` in `path`. */
const onePatch = (path: string, before: string, after: string): string =>
  [
    `diff --git a/${path} b/${path}`,
    `--- a/${path}`,
    `+++ b/${path}`,
    "@@ -1 +1 @@",
    `-${before}`,
    `+${after}`,
    "",
  ].join("\n");

const SRC = "packages/cli/src/index.ts";
const decl = (extra: Partial<PatchDeclaration> = {}): PatchDeclaration => ({
  pin: sha("a"),
  introducedBy: "test",
  reason: "a retirement after the pin",
  files: [SRC],
  ...extra,
});

/** A repo whose pin has `packages/cli/src/index.ts` = "a" and declares `patch` for `pinFor(commit)`. */
function repoWithPatch(
  patch: string,
  pinFor: (commit: string) => string = (c) => c,
): { repo: string; commit: string } {
  const repo = fakeRepo();
  write(join(repo, SRC), "a\n");
  const commit = commitAll(repo);
  write(join(repo, "packaging", "legacy.json"), JSON.stringify({ version: "9.9.9", commit }));
  write(join(repo, frozen.PATCH_FILE), patch);
  write(join(repo, frozen.PATCH_DECLARATION), JSON.stringify(decl({ pin: pinFor(commit) })));
  return { repo, commit };
}

describe("declared patch", () => {
  it("the repo's own declaration is valid against the pin of packaging/legacy.json", () => {
    const declared = frozen.readPatch(repoRoot);
    if (declared === null) throw new Error("the repo declares no frozen-ts patch");
    const pin = frozen.readPin(join(repoRoot, "packaging", "legacy.json"));
    expect(frozen.validatePatch(declared.decl, { pin, patch: declared.patch })).toEqual([]);
  });

  it("expires when the pin moves", () => {
    const patch = onePatch(SRC, "a", "b");
    expect(frozen.validatePatch(decl(), { pin: sha("a"), patch })).toEqual([]);
    expect(frozen.validatePatch(decl(), { pin: sha("b"), patch }).join("\n")).toMatch(
      /the patch expired/,
    );
  });

  it("is a closed list: no undeclared, missing or outside file, and a reason", () => {
    const patch = onePatch(SRC, "a", "b");
    const errors = (d: PatchDeclaration, text = patch): string =>
      frozen.validatePatch(d, { pin: sha("a"), patch: text }).join("\n");
    expect(errors(decl({ files: [] }))).toMatch(/touches packages\/cli\/src\/index\.ts/);
    expect(errors(decl({ files: [SRC, "packages/cli/src/x.ts"] }))).toMatch(
      /declares packages\/cli\/src\/x\.ts, which the patch does not touch/,
    );
    expect(errors(decl({ files: ["scripts/x.mjs"] }), onePatch("scripts/x.mjs", "a", "b"))).toMatch(
      /outside packages\/cli\/src/,
    );
    expect(errors(decl({ files: ["packages/cli/src/z.ts", SRC] }))).toMatch(/not sorted/);
    expect(errors(decl({ reason: " " }))).toMatch(/"reason" is empty/);
  });

  it("applies cleanly to a plain tree and fails, naming the patch, when it does not apply", () => {
    const root = tmp();
    write(join(root, SRC), "a\n");
    frozen.applyPatch(root, onePatch(SRC, "a", "b"));
    expect(readFileSync(join(root, SRC), "utf8")).toBe("b\n");
    expect(() => frozen.applyPatch(root, onePatch(SRC, "a", "c"))).toThrow(
      /frozen-ts\.patch does not apply/,
    );
    expect(readFileSync(join(root, SRC), "utf8")).toBe("b\n");
  });

  it("prepare refuses an expired declaration before touching the tree", () => {
    const { repo, commit } = repoWithPatch(onePatch(SRC, "a", "b"), () => sha("b"));
    const dir = tmp();
    expect(() => frozen.prepare({ commit, dir, repo })).toThrow(/the patch expired/);
    expect(existsSync(join(dir, commit))).toBe(false);
  });

  it("prepare fails when the declared patch does not apply to the pin", () => {
    const { repo, commit } = repoWithPatch(onePatch(SRC, "z", "b"));
    expect(() => frozen.prepare({ commit, dir: tmp(), repo })).toThrow(
      /frozen-ts\.patch does not apply/,
    );
  });

  it("prepare reuses only a tree stamped with the patch's hash", () => {
    const { repo, commit } = repoWithPatch(onePatch(SRC, "z", "b"));
    const declared = frozen.readPatch(repo);
    if (declared === null) throw new Error("no declaration");
    const dir = tmp();
    const root = join(dir, commit);
    const bunVersion = spawnSync("bun", ["--version"], { encoding: "utf8" }).stdout.trim();
    const nodeMajor = Number(process.versions.node.split(".")[0]);
    write(join(root, "packages", "cli", "scripts", "copy-assets.mjs"), "");
    write(
      join(root, "packages", "cli", "package.json"),
      JSON.stringify({ name: "navori", version: "9.9.9" }),
    );
    const ready = (extra: object): void =>
      write(
        join(root, ".ready"),
        `${JSON.stringify({ commit, bunVersion, nodeMajor, ...extra })}\n`,
      );
    ready({ patch: declared.hash });
    expect(frozen.prepare({ commit, dir, repo }).built).toBe(false);
    // Stamped without it (built before the patch): rebuilt, so the patch is applied, and this one fails.
    ready({});
    expect(() => frozen.prepare({ commit, dir, repo })).toThrow(/does not apply/);
  });

  const pin = frozen.readPin(join(repoRoot, "packaging", "legacy.json"));
  const hasPin =
    spawnSync("git", ["cat-file", "-e", `${pin}^{commit}`], { cwd: repoRoot }).status === 0;
  it.runIf(hasPin)("the repo's patch applies cleanly to the files of the pin", () => {
    const declared = frozen.readPatch(repoRoot);
    if (declared === null) throw new Error("the repo declares no frozen-ts patch");
    const present = declared.decl.files.filter(
      (f) => spawnSync("git", ["cat-file", "-e", `${pin}:${f}`], { cwd: repoRoot }).status === 0,
    );
    const tar = join(tmp(), "pin.tar");
    const archive = spawnSync("git", ["archive", `--output=${tar}`, pin, "--", ...present], {
      cwd: repoRoot,
    });
    expect(archive.status).toBe(0);
    const root = tmp();
    expect(spawnSync("tar", ["-x", "-f", tar, "-C", root]).status).toBe(0);
    expect(() => frozen.applyPatch(root, declared.patch)).not.toThrow();
    expect(frozen.patchedFiles(declared.patch)).toEqual(declared.decl.files);
  });
});
