import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { spawn } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { getCoreRoot } from "../../__tests__/helpers/asset-roots.ts";
import { expandHookIncludes } from "../../../../../scripts/js/hook-includes.mjs";
import { shellSingleQuote } from "../../__tests__/helpers/shell-quote.ts";
import { shellSensitive, type HookShell } from "./helpers/shells.ts";

/**
 * A quality gate the host CANCELS must never let the commit through.
 *
 * A `command` hook that reaches its timeout is cancelled by a signal. The hook
 * installs no trap of its own, so the signal takes its default effect: the
 * process dies FROM that signal (exit status null, never 0). A host reads exit 0
 * as "allow", so exit 0 here would be a false green for a gate aborted mid-run.
 *
 * The bench is the RENDERED hook (includes expanded, `{{shq:qualityGate.fast}}`
 * resolved) driven by a real `git commit` payload and killed with a real
 * signal once the gate child has provably started.
 */

const HOOK_SRC = resolve(getCoreRoot(), "core-assets/hooks/quality-gate-pre-commit.sh");
const REPO = "navori-kill-fixture";
/** Long enough that the kill always lands mid-gate, short enough for a suite. */
const GATE_SECONDS = 2;

let root: string;
let cwd: string;
let hookPath: string;
let gateChildWitness: string;

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "navori-kill-"));
  cwd = join(root, REPO);
  mkdirSync(cwd, { recursive: true });
  // A `navori` that answers nothing: the gate probe must miss so the gate runs.
  writeFileSync(join(root, "navori"), "#!/bin/sh\nexit 1\n", { mode: 0o700 });
  hookPath = join(root, "quality-gate-pre-commit.sh");
  // The gate command is a CHILD shell that writes a witness before it execs into
  // `sleep`: the witness being visible proves the hook is already blocked
  // waiting on that child, so the signal lands mid-gate deterministically.
  gateChildWitness = join(root, "gate-child-started");
  const childScript = `printf x > ${shellSingleQuote(gateChildWitness)}; exec sleep ${GATE_SECONDS}`;
  const gateCommand = `sh -c ${shellSingleQuote(childScript)}`;
  writeFileSync(
    hookPath,
    expandHookIncludes(readFileSync(HOOK_SRC, "utf-8")).replace(
      "{{shq:qualityGate.fast}}",
      shellSingleQuote(gateCommand),
    ),
    "utf-8",
  );
  chmodSync(hookPath, 0o755);
});

afterEach(() => rmSync(root, { recursive: true, force: true }));

const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

interface Run {
  /** Exit code, or null when the process was terminated by a signal. */
  code: number | null;
  /** The terminating signal, or null for a normal exit. */
  signal: NodeJS.Signals | null;
  stdout: string;
  /** Milliseconds from sending the signal to the hook's exit. */
  afterSignalMs: number;
}

/**
 * Run the rendered hook on a `git commit` payload and, once the gate has really
 * started, send it `signal` (or nothing, for the control row). Resolves when
 * the hook process itself has exited (`exit`, not `close`: the gate's own child
 * may outlive the kill holding the inherited pipes).
 */
async function runAndSignal(shell: HookShell, signal?: NodeJS.Signals): Promise<Run> {
  const child = spawn(shell, [hookPath], {
    cwd: root,
    env: {
      ...process.env,
      CLAUDE_PROJECT_DIR: cwd,
      PATH: `${root}:${dirname(process.execPath)}:/usr/bin:/bin:${process.env.PATH ?? ""}`,
    },
  });
  let stdout = "";
  child.stdout.on("data", (chunk: Buffer) => (stdout += chunk.toString()));
  const exited = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((done) => {
    child.on("exit", (code, sig) => done({ code, signal: sig }));
  });
  child.stdin.end(
    JSON.stringify({
      session_id: "kill1",
      cwd,
      tool_use_id: "toolu_kill1",
      tool_input: { command: "git commit -m x" },
    }),
  );

  if (signal) {
    const deadline = Date.now() + 10_000;
    while (!existsSync(gateChildWitness)) {
      if (Date.now() > deadline) throw new Error("the gate child never wrote its witness");
      await sleep(20);
    }
    child.kill(signal);
  }

  const sentAt = Date.now();
  const { code, signal: killedBy } = await exited;
  return { code, signal: killedBy, stdout, afterSignalMs: Date.now() - sentAt };
}

describe.each(
  shellSensitive("SIGTERM/SIGINT child-wait semantics of a cancelled gate differ per shell"),
)("a cancelled quality gate under %s", (shell) => {
  it("exits 0 only when nothing killed it (control)", async () => {
    const run = await runAndSignal(shell);
    expect(run.code).toBe(0);
  }, 30_000);

  it.each<NodeJS.Signals>(["SIGTERM", "SIGINT", "SIGHUP"])(
    "never exits 0 before the gate finished on %s, so the commit is not let through",
    async (signal) => {
      const run = await runAndSignal(shell, signal);
      // THE property: a gate aborted mid-run must not look green. The hook has
      // no trap of its own, so the shell's default applies: it dies from the
      // signal or exits non-zero. The one allowed exit 0 is bash's
      // wait-and-cooperative-exit on SIGINT, which only returns after the gate
      // command it was waiting on ran to completion and passed (a real green).
      if (run.code === 0) {
        expect(signal).toBe("SIGINT");
        expect(run.afterSignalMs).toBeGreaterThanOrEqual((GATE_SECONDS - 0.5) * 1000);
      } else if (shell === "bash" && signal !== "SIGINT") {
        expect(run.signal).toBe(signal);
      }
      // No allow decision was printed on the way out.
      expect(run.stdout).not.toContain("allow");
    },
    30_000,
  );
});
