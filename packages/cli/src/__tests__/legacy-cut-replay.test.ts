import { afterEach, describe, expect, it } from "vitest";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/** Legacy-cut M3: `scripts/js/legacy-cut-replay.mjs`, over a temp fixture repo and a fake binary. */

interface Result {
  command: string;
  exit: number | null;
  delegated: boolean;
  causeId: string | null;
}
interface RepoReport {
  aborted?: string;
  treeUnchanged?: boolean;
  results: Result[];
}
interface ReplayModule {
  parseCauseId(stderr: string): string | null;
  hashTree(root: string): string;
  parseArgs(argv: string[]): { repos: string[]; bin: string; out: string } | { error: string };
  replayRepo(repo: string, bin: string): RepoReport;
}

const HERE = dirname(fileURLToPath(import.meta.url));
const SCRIPT = resolve(HERE, "../../../../scripts/js/legacy-cut-replay.mjs");
const made: string[] = [];

function temp(): string {
  const dir = mkdtempSync(join(tmpdir(), "replay-test-"));
  made.push(dir);
  return dir;
}

/** A fake navori-rust: `doctor` stops unmodeled, `status` reaches the decoy, `sync` writes. */
function fakeBin(dir: string, writes: boolean): string {
  const bin = join(dir, "fake-navori");
  writeFileSync(
    bin,
    `#!/bin/sh
case "$1" in
  doctor) echo "navori: doctor: not implemented (doctor-local-scans). Nothing was written." >&2; exit 69;;
  status) exec "$NAVORI_TS_CLI";;
  sync) ${writes ? 'echo x > "$PWD/touched"' : ":"}; exit 0;;
esac
exit 0
`,
  );
  chmodSync(bin, 0o755);
  return bin;
}

async function load(): Promise<ReplayModule> {
  return (await import(pathToFileURL(SCRIPT).href)) as ReplayModule;
}

afterEach(() => {
  for (const dir of made.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("legacy-cut-replay", () => {
  it("parses the cause id of a 69/72 message", async () => {
    const mod = await load();
    expect(mod.parseCauseId("navori: doctor: x (doctor-local-scans). Nothing was written.\n")).toBe(
      "doctor-local-scans",
    );
    expect(mod.parseCauseId("plain\n")).toBeNull();
  });

  it("rejects usage errors and defaults --out to a temp file", async () => {
    const mod = await load();
    expect(mod.parseArgs([])).toEqual({ error: "give at least one repo path" });
    expect(mod.parseArgs(["--nope"])).toEqual({ error: "unknown option --nope" });
    const ok = mod.parseArgs(["/x"]);
    expect("out" in ok && ok.out.startsWith(tmpdir())).toBe(true);
  });

  it("reports exit, delegation and cause per command, and leaves the original untouched", async () => {
    const mod = await load();
    const work = temp();
    const repo = join(work, "repo");
    mkdirSync(repo);
    writeFileSync(join(repo, "navori.config.json"), "{}\n");
    const before = mod.hashTree(repo);
    const report = mod.replayRepo(repo, fakeBin(work, true));
    expect(report.aborted).toBeUndefined();
    expect(report.treeUnchanged).toBe(true);
    expect(mod.hashTree(repo)).toBe(before);
    const byCommand = new Map(report.results.map((r) => [r.command, r]));
    expect(byCommand.get("navori doctor")).toMatchObject({
      exit: 69,
      delegated: false,
      causeId: "doctor-local-scans",
    });
    expect(byCommand.get("navori status")).toMatchObject({
      exit: 97,
      delegated: true,
      causeId: null,
    });
    expect(byCommand.get("navori sync")).toMatchObject({ exit: 0, delegated: false });
    expect(readFileSync(join(repo, "navori.config.json"), "utf8")).toBe("{}\n");
  });

  it("aborts a repo whose symlink resolves outside its copy", async () => {
    const mod = await load();
    const work = temp();
    const repo = join(work, "repo");
    mkdirSync(repo);
    symlinkSync("/etc", join(repo, "outside"));
    const report = mod.replayRepo(repo, fakeBin(work, false));
    expect(report.aborted).toMatch(/symlinks resolve outside/);
    expect(report.results).toEqual([]);
  });
});
