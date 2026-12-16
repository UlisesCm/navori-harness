import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, beforeAll, afterAll } from "vitest";
import { emptyRepo, type RepoTemplate } from "../../../__tests__/helpers/repo-template.ts";
import { planUpdateCloses, shellTreeFingerprint } from "./helpers/pi-evidence.ts";

/** Repos built once per file and copied per case (spec 0055 D7). */
let repoTpl: RepoTemplate;
beforeAll(() => {
  repoTpl = emptyRepo({ branch: "main" });
});
afterAll(() => {
  repoTpl.dispose();
});

const DIR = ".navori/state/handoffs";
const COMMAND = "bun run --cwd packages/cli test first-class";
const SAVED = ["CLAUDE_CODE_CHILD_SESSION", "PI_SESSION_ID"] as const;

let cwd: string;
let saved: Record<string, string | undefined>;

beforeEach(() => {
  saved = Object.fromEntries(SAVED.map((name) => [name, process.env[name]]));
  for (const name of SAVED) delete process.env[name];
  cwd = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-receipts-")));
  execFileSync("git", ["init", "-b", "main"], { cwd });
  writeFileSync(
    join(cwd, "navori.config.json"),
    JSON.stringify({ name: "pi", engines: ["pi"], preset: "custom" }),
  );
  mkdirSync(join(cwd, DIR), { recursive: true });
  writeFileSync(
    join(cwd, DIR, "workplan_demo.json"),
    JSON.stringify({
      feature: "demo",
      level: 1,
      classification: { score: 2, level: 1, signals: [] },
      objective: "Close from Pi.",
      acceptance: [{ id: "A1", description: "d", command: COMMAND, expected: "exit0" }],
      outOfScope: [],
      files: [],
      progress: { A1: "pendiente" },
      decisions: [],
    }),
  );
});

afterEach(() => {
  for (const name of SAVED) {
    if (saved[name] === undefined) delete process.env[name];
    else process.env[name] = saved[name];
  }
  rmSync(cwd, { recursive: true, force: true });
});

/** `git rev-parse HEAD`, empty when the repo has no commit (what the recorder stamps). */
function readHead(dir: string): string {
  try {
    return execFileSync("git", ["rev-parse", "HEAD"], {
      cwd: dir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    return "";
  }
}

/** The exact line the Pi extension appends after a verified exit-0 run. */
function recordRun(overrides: Record<string, unknown> = {}): void {
  const line = {
    ts: "2026-10-09T10:00:00Z",
    feature: "demo",
    id: "A1",
    command: COMMAND,
    tree: cwd,
    cwd,
    head: readHead(cwd),
    worktreeTree: shellTreeFingerprint(cwd),
    dirty: true,
    sessionId: "pi-session-1",
    ...overrides,
  };
  writeFileSync(join(cwd, DIR, "workplan_demo.evidence.jsonl"), `${JSON.stringify(line)}\n`);
}

/** `navori-rust plan update` closing A1: the validator the product ships. */
function update(): { stderr: string; status: number } {
  const run = planUpdateCloses(cwd);
  return { stderr: run.stderr, status: run.status };
}

const planBytes = (): string => readFileSync(join(cwd, DIR, "workplan_demo.json"), "utf8");

// Covers: R8
describe("Pi closure through the shared receipts", () => {
  // Covers: R8
  it("reject missing failed and stale evidence", () => {
    process.env.PI_SESSION_ID = "pi-session-1";
    const before = planBytes();
    const other = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-other-")));
    try {
      repoTpl.copyInto(other);
      // A failed run is never recorded by the extension, so "failed" and "missing" both leave an empty log.
      const cases: Array<[string, (() => void) | undefined]> = [
        ["no run recorded", undefined],
        ["recorded for a different command", () => recordRun({ command: "something else" })],
        ["tree changed", () => recordRun({ head: "deadbeef" })],
        ["not this feature's checkout", () => recordRun({ tree: other, cwd: other })],
      ];
      for (const [why, arrange] of cases) {
        arrange?.();
        const run = update();
        expect(run.status).toBe(1);
        expect(run.stderr).toContain(why);
        expect(planBytes()).toBe(before);
      }
      // Stale tree: valid line, then the tree changes after the run.
      recordRun();
      writeFileSync(join(cwd, "edited.txt"), "after the run\n");
      const stale = update();
      expect(stale.stderr).toContain("tree changed since the run");
      expect(stale.status).toBe(1);
      expect(planBytes()).toBe(before);
    } finally {
      rmSync(other, { recursive: true, force: true });
    }
  });

  // Covers: R8
  it("accepts the current evidence of an exact run from an identified Pi session", () => {
    process.env.PI_SESSION_ID = "pi-session-1";
    recordRun();
    expect(update().status).toBe(0);
    const written = JSON.parse(planBytes());
    expect(written.progress.A1).toBe("cumplido");
    expect(written.evidence.A1).toMatchObject({ kind: "recorded", command: COMMAND });
  });

  // Covers: R8
  it("keeps human terminals unevidenced and Claude sessions on their own branch", () => {
    // No Pi signal: unchanged behaviour (warning, unevidenced).
    expect(update().stderr).toContain("WARNING: A1 marked cumplido without evidence");
    expect(JSON.parse(planBytes()).evidence.A1.kind).toBe("unevidenced");
    // A stray PI_SESSION_ID in a Claude child session does not turn a claude-less repo into a Pi one.
    process.env.CLAUDE_CODE_CHILD_SESSION = "1";
    process.env.PI_SESSION_ID = "pi-session-1";
    expect(update().status).toBe(0);
    // A Pi session of a repo that does not render pi is not held to Pi evidence either.
    delete process.env.CLAUDE_CODE_CHILD_SESSION;
    writeFileSync(
      join(cwd, "navori.config.json"),
      JSON.stringify({ name: "pi", engines: ["codex"], preset: "custom" }),
    );
    expect(update().status).toBe(0);
  });
});
