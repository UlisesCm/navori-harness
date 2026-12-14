import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  acquireHeavyLock,
  HEAVY_LOCK_REPORT_MS,
  heavyChildEnv,
  heavyWaitingMessage,
  type HeavyHolder,
} from "../../../../scripts/js/heavy-lock.mjs";

// Same cases as crates/navori-core/tests/heavy_lock.rs. Nothing sleeps: the wait hook frees the
// lock, so a waiter's timing never decides a result.

let repo: string;
const lock = (): string => join(repo, ".git/navori-heavy.lock");
const body = (pid: number, version = 1): string =>
  `${JSON.stringify({ v: version, pid, job: "oracle:rust", worktree: "/wt-a", since: "2026-12-06T10:00:00.000Z" })}\n`;
const plant = (text: string): void => {
  writeFileSync(lock(), text);
};
const noWait = (): never => {
  throw new Error("must not wait");
};
const env = (extra: Record<string, string> = {}): NodeJS.ProcessEnv => ({ ...extra });
const silent = (): void => {};

beforeEach(() => {
  repo = realpathSync(mkdtempSync(join(tmpdir(), "navori-heavy-")));
  execFileSync("git", ["init", "-q"], {
    cwd: repo,
    env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
  });
});
afterEach(() => rmSync(repo, { recursive: true, force: true }));

/** The pid of a process that has exited and been reaped. */
function deadPid(): number {
  const child = spawnSync(process.execPath, ["-e", "0"]);
  return child.pid;
}

describe("acquireHeavyLock", () => {
  it("holds a free lock with a JSON body and releases it", async () => {
    const got = await acquireHeavyLock({ cwd: repo, job: "gate full", env: env(), wait: noWait });
    if (got.kind !== "held") throw new Error(got.kind);
    const value = JSON.parse(readFileSync(lock(), "utf8")) as Record<string, unknown>;
    expect(value).toMatchObject({ v: 1, pid: process.pid, job: "gate full", worktree: repo });
    expect(String(value.since)).toMatch(/Z$/);
    expect(got.pid).toBe(process.pid);
    got.release();
    expect(existsSync(lock())).toBe(false);
    expect(readdirSync(join(repo, ".git")).filter((name) => name.startsWith("navori"))).toEqual([]);
  });

  it("with `file`, uses that lock alone: a held machine-wide lock does not block it", async () => {
    plant(body(process.pid));
    const own = join(repo, "own.lock");
    const got = await acquireHeavyLock({
      cwd: repo,
      job: "oracle:rust",
      env: env(),
      file: own,
      wait: noWait,
    });
    if (got.kind !== "held") throw new Error(got.kind);
    expect(JSON.parse(readFileSync(own, "utf8"))).toMatchObject({ pid: process.pid });
    got.release();
    expect(existsSync(own)).toBe(false);
    // The machine-wide lock is untouched.
    expect(readFileSync(lock(), "utf8")).toBe(body(process.pid));
  });

  it("names a live holder to the wait hook and takes the lock once freed", async () => {
    plant(body(process.pid));
    const seen: HeavyHolder[] = [];
    const lines: string[] = [];
    const got = await acquireHeavyLock({
      cwd: repo,
      job: "gate full",
      env: env(),
      log: (line) => lines.push(line),
      wait: (holder) => {
        seen.push(holder);
        rmSync(lock());
      },
    });
    expect(got.kind).toBe("held");
    expect(seen).toEqual([
      {
        pid: process.pid,
        job: "oracle:rust",
        worktree: "/wt-a",
        since: "2026-12-06T10:00:00.000Z",
      },
    ]);
    const message = `navori heavy-lock: waiting for "oracle:rust" (pid ${process.pid}, worktree /wt-a, since 10:00:00) — NAVORI_HEAVY_LOCK=off to skip`;
    expect(heavyWaitingMessage(seen[0]!)).toBe(message);
    expect(lines).toEqual([message]);
  });

  it("announces again only when the holder changes", async () => {
    plant(body(process.pid));
    const lines: string[] = [];
    let polls = 0;
    await acquireHeavyLock({
      cwd: repo,
      job: "gate full",
      env: env(),
      log: (line) => lines.push(line),
      wait: () => {
        polls += 1;
        if (polls === 3) rmSync(lock());
        // Same holder twice, then a different one.
        else if (polls === 2) plant(body(process.pid).replace("oracle:rust", "hook oracle"));
      },
    });
    expect(lines).toHaveLength(2);
    expect(lines[1]).toContain('"hook oracle"');
  });

  it("reports every five minutes how long it has waited for the same holder", async () => {
    plant(body(process.pid));
    const lines: string[] = [];
    let clock = 0;
    let polls = 0;
    await acquireHeavyLock({
      cwd: repo,
      job: "oracle:rust",
      env: env(),
      log: (line) => lines.push(line),
      now: () => clock,
      wait: () => {
        polls += 1;
        clock += 2 * 60_000;
        if (polls === 6) rmSync(lock());
      },
    });
    // Waited 0, 2, 4 (no report), 6 (report), 8, 10 (no report), then free at 12.
    expect(lines).toEqual([
      expect.stringContaining("waiting for"),
      `navori heavy-lock: still waiting for "oracle:rust" (pid ${process.pid}) after 6 min`,
    ]);
    expect(HEAVY_LOCK_REPORT_MS).toBe(5 * 60_000);
  });

  it("steals a dead holder without waiting", async () => {
    plant(body(deadPid()));
    const got = await acquireHeavyLock({ cwd: repo, job: "gate full", env: env(), wait: noWait });
    expect(got.kind).toBe("held");
    expect(readFileSync(lock(), "utf8")).toContain(`"pid":${process.pid}`);
  });

  it("treats an unparseable body and a foreign version as stale", async () => {
    plant("garbage\n");
    expect((await acquireHeavyLock({ cwd: repo, job: "j", env: env(), wait: noWait })).kind).toBe(
      "held",
    );
    rmSync(lock());
    plant(body(process.pid, 2));
    expect((await acquireHeavyLock({ cwd: repo, job: "j", env: env(), wait: noWait })).kind).toBe(
      "held",
    );
  });

  it("passes through when the holder variable matches the file, leaving it untouched", async () => {
    const text = body(process.pid);
    plant(text);
    const got = await acquireHeavyLock({
      cwd: repo,
      job: "j",
      env: env({ NAVORI_HEAVY_LOCK_HOLDER: String(process.pid) }),
      wait: noWait,
    });
    expect(got.kind).toBe("nested");
    expect(readFileSync(lock(), "utf8")).toBe(text);
  });

  it("ignores a holder variable that does not match the file or finds the lock free", async () => {
    plant(body(process.pid));
    let waited = false;
    const got = await acquireHeavyLock({
      cwd: repo,
      job: "j",
      env: env({ NAVORI_HEAVY_LOCK_HOLDER: "1" }),
      log: silent,
      wait: () => {
        waited = true;
        rmSync(lock());
      },
    });
    expect(got.kind).toBe("held");
    expect(waited).toBe(true);
    if (got.kind === "held") got.release();
    const free = await acquireHeavyLock({
      cwd: repo,
      job: "j",
      env: env({ NAVORI_HEAVY_LOCK_HOLDER: "1" }),
      wait: noWait,
    });
    expect(free.kind).toBe("held");
  });

  it("is bypassed by NAVORI_HEAVY_LOCK=off and GITHUB_ACTIONS=true", async () => {
    plant(body(process.pid));
    const bypasses: Record<string, string>[] = [
      { NAVORI_HEAVY_LOCK: "off" },
      { GITHUB_ACTIONS: "true" },
    ];
    for (const vars of bypasses) {
      const got = await acquireHeavyLock({ cwd: repo, job: "j", env: env(vars), wait: noWait });
      expect(got.kind).toBe("unlocked");
    }
  });

  it("runs unlocked outside a git checkout", async () => {
    const dir = mkdtempSync(join(tmpdir(), "navori-heavy-nogit-"));
    try {
      const got = await acquireHeavyLock({
        cwd: dir,
        job: "j",
        env: env({ GIT_CEILING_DIRECTORIES: "/" }),
        wait: noWait,
      });
      expect(got.kind).toBe("unlocked");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("does not release a file owned by another pid", async () => {
    const got = await acquireHeavyLock({ cwd: repo, job: "j", env: env(), wait: noWait });
    if (got.kind !== "held") throw new Error(got.kind);
    const theirs = body(process.pid + 1);
    writeFileSync(lock(), theirs);
    got.release();
    expect(readFileSync(lock(), "utf8")).toBe(theirs);
  });
});

describe("heavyChildEnv", () => {
  it("sets the holder variable only when the lock is held", () => {
    const base = { A: "1", NAVORI_HEAVY_LOCK_HOLDER: "9" };
    expect(heavyChildEnv({ kind: "held", pid: 42, release: silent }, base)).toEqual({
      A: "1",
      NAVORI_HEAVY_LOCK_HOLDER: "42",
    });
    expect(heavyChildEnv({ kind: "nested" }, base)).toBe(base);
    expect(heavyChildEnv({ kind: "unlocked" }, base)).toBe(base);
  });
});
