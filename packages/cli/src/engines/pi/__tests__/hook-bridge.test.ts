import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi, beforeAll, afterAll } from "vitest";
import { BASH, load, type Shell } from "./fixtures/load-extension.ts";
import { serializePiManifest } from "./helpers/pi-owned.ts";
import { emptyRepo, type RepoTemplate } from "../../../__tests__/helpers/repo-template.ts";
import {
  minimalConfig,
  renderHarness,
  renderInto,
} from "../../../__tests__/helpers/rust-render.ts";

/** One hook entry of `.pi/navori.json`, as the bridge reads it. */
interface PiManifestHook {
  script: string;
  path: string;
  on: string;
  tools?: string[];
  scope: string;
  class: string;
  interactive: boolean;
  timeoutMs: number;
  skipOnError?: boolean;
}

/** The rendered `.pi/navori.json` hook rows of a Pi project the Rust render wrote. */
const renderedHooks = (cwd: string): PiManifestHook[] =>
  (JSON.parse(readFileSync(join(cwd, ".pi/navori.json"), "utf8")) as { hooks: PiManifestHook[] })
    .hooks;

/** The Pi config every rendered project of this suite uses; `overrides` go on top. */
const piConfig = (name: string, overrides: Record<string, unknown> = {}): Record<string, unknown> =>
  minimalConfig({
    name,
    engines: ["pi"],
    qualityGate: { fast: "bun test", full: "bun test" },
    ...overrides,
  });

/** Repos built once per file and copied per case (spec 0055 D7). */
let repoTplMaster: RepoTemplate;
beforeAll(() => {
  repoTplMaster = emptyRepo({ branch: "master" });
});
afterAll(() => {
  repoTplMaster.dispose();
});

interface Ctx {
  cwd: string;
  hasUI?: boolean;
  ui?: { input: ReturnType<typeof vi.fn> };
  sessionManager: { getSessionId: () => string };
}

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

type Spec = Partial<PiManifestHook> & { script: string; body: string };

/** A manifest hook row with its keys in the writer's order, as the Rust render emits them. */
function manifestHook(spec: Omit<Spec, "body">): PiManifestHook {
  return {
    script: spec.script,
    path: spec.path ?? `.pi/navori/hooks/${spec.script}.sh`,
    on: spec.on ?? "tool_call",
    ...(spec.tools === undefined && "tools" in spec ? {} : { tools: spec.tools ?? ["bash"] }),
    scope: spec.scope ?? "all",
    class: spec.class ?? "enforced",
    interactive: spec.interactive ?? false,
    timeoutMs: spec.timeoutMs ?? 10_000,
    ...(spec.skipOnError === undefined ? {} : { skipOnError: spec.skipOnError }),
  };
}

/** A project with a v2 manifest and the given hook scripts under `.pi/navori/hooks/`. */
function project(specs: Spec[]): string {
  const cwd = mkdtempSync(join(tmpdir(), "navori-pi-bridge-"));
  dirs.push(cwd);
  mkdirSync(join(cwd, ".pi/navori/hooks"), { recursive: true });
  const hooks: PiManifestHook[] = specs.map(({ body, ...spec }) => {
    writeFileSync(join(cwd, `.pi/navori/hooks/${spec.script}.sh`), body);
    return manifestHook(spec);
  });
  writeFileSync(
    join(cwd, ".pi/navori.json"),
    serializePiManifest({
      schemaVersion: 2,
      agents: [],
      hooks,
      ownedPaths: [],
      permissionRules: { ask: [], deny: [] },
    }),
  );
  return cwd;
}

const ctxFor = (cwd: string, hasUI = false, answer = true): Ctx => ({
  cwd,
  hasUI,
  ...(hasUI
    ? {
        ui: {
          input: vi.fn(async (_t: string, _p?: string) => (answer ? "yes, run it" : "")),
        },
      }
    : {}),
  sessionManager: { getSessionId: () => "sess-1" },
});
const bash = (command: string): Record<string, unknown> => ({
  toolName: "bash",
  toolCallId: "call-1",
  input: { command },
});
const reasonOf = (result: unknown): string => (result as { reason: string }).reason;
/** Whether a process still exists (signal 0 only probes it). */
const alive = (pid: number): boolean => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

/** Decide one bash call against a single enforced script. */
async function decide(
  body: string,
  spec: Partial<PiManifestHook> = {},
  options: Parameters<typeof load>[0] = {},
  ctx?: (cwd: string) => Ctx,
): Promise<unknown> {
  const cwd = project([{ script: "probe", body, ...spec }]);
  return load(options).get("tool_call")!(bash("git status"), (ctx ?? ctxFor)(cwd));
}

describe("hook bridge verdict contract", () => {
  // Covers: R3 — correlation never changes the child's permission mode.
  it("uses the parent session and exact invocation ID for two children of the same role", async () => {
    const cwd = project([{ script: "probe", body: 'cat > "$PWD/child-payload.json"\n' }]);
    for (const call of ["call_1", "call_2"]) {
      const agentId = "pi-scout-" + call;
      await load({
        env: {
          NAVORI_PI_CHILD_DEPTH: "1",
          NAVORI_PI_CHILD_ROLE: "scout",
          NAVORI_PI_PARENT_SESSION: "parent-session",
          NAVORI_PI_CHILD_ID: agentId,
        },
      }).get("tool_call")!(bash("git status"), ctxFor(cwd, true));
      expect(JSON.parse(readFileSync(join(cwd, "child-payload.json"), "utf8"))).toMatchObject({
        session_id: "parent-session",
        agent_id: agentId,
        agent_type: "scout",
        permission_mode: "dontAsk",
      });
    }
  });

  // Covers: R15
  it("verdict contract fails closed", async () => {
    // Allowed: exit 0 without JSON, and an explicit allow.
    expect(await decide("exit 0\n")).toBeUndefined();
    expect(
      await decide(
        `printf '%s\\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow"}}'\n`,
      ),
    ).toBeUndefined();
    // exit 2 blocks with the script's own stderr as the reason.
    const blocked = await decide("echo 'BLOCKED by probe: nope' >&2\nexit 2\n");
    expect(blocked).toMatchObject({ block: true });
    expect(reasonOf(blocked)).toContain("BLOCKED by probe: nope");
    // JSON deny blocks with its reason.
    const denied = await decide(
      `printf '%s\\n' '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"no route"}}'\n`,
    );
    expect(denied).toMatchObject({ block: true });
    expect(reasonOf(denied)).toBe("no route");
  });

  // Covers: R15
  it("noisy stdout does not block and cannot hide a verdict", async () => {
    // The gate prints its whole run on stdout and exits 0: that is noise, not a verdict.
    expect(await decide("echo 'running tests...'\necho 'all green'\nexit 0\n")).toBeUndefined();
    // Brace-looking noise that is not a verdict object is still noise.
    expect(await decide(`echo '{ not json'\necho '{"unrelated":1}'\nexit 0\n`)).toBeUndefined();
    // More than 64 KiB of noise and no decision: exit 0 keeps its meaning (a green gate prints its run on stdout), so it is allowed.
    const flood = "head -c 300000 /dev/zero | tr '\\0' x\necho\nexit 0\n";
    expect(await decide(flood)).toBeUndefined();
    expect(await decide(flood, { class: "advisory", on: "tool_result" })).toBeUndefined();
    // A large output followed by its decision still decides by that decision, in both directions.
    const verdict = (decision: string): string =>
      `head -c 300000 /dev/zero | tr '\\0' x\necho\nprintf '%s\\n' '{"hookSpecificOutput":{"permissionDecision":"${decision}","permissionDecisionReason":"tail says ${decision}"}}'\n`;
    expect(reasonOf(await decide(verdict("deny")))).toBe("tail says deny");
    expect(await decide(verdict("allow"))).toBeUndefined();
    // A verdict after noise is still read (last JSON line), and exit 2 wins over any stdout.
    const asked = await decide(
      `echo 'noise'\nprintf '%s\\n' '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"after noise"}}'\n`,
    );
    expect(reasonOf(asked)).toBe("after noise");
    expect(
      reasonOf(await decide(`echo '{"systemMessage":"hi"}'\necho 'real reason' >&2\nexit 2\n`)),
    ).toBe("real reason");
  });

  // Covers: R15
  it("unknown JSON, exit 1, signal, timeout and a missing script block an enforced control", async () => {
    const unknown = await decide(
      `printf '%s\\n' '{"hookSpecificOutput":{"permissionDecision":"maybe"}}'\n`,
    );
    expect(unknown).toMatchObject({ block: true });
    expect(reasonOf(unknown)).toMatch(/unknown decision/);
    for (const control of [
      `{"hookSpecificOutput":{"permissionDecision":"allow","updatedInput":{"command":"x"}}}`,
      `{"continue":false}`,
      `{"hookSpecificOutput":"surprise"}`,
    ]) {
      const result = await decide(`printf '%s\\n' '${control}'\n`);
      expect(result).toMatchObject({ block: true });
      expect(reasonOf(result)).toMatch(/cannot honor/);
    }
    const exit1 = await decide("echo 'boom' >&2\nexit 1\n");
    expect(exit1).toMatchObject({ block: true });
    expect(reasonOf(exit1)).toMatch(/could not evaluate.*exited with 1.*boom/);
    expect(reasonOf(await decide("exit 127\n"))).toMatch(/exited with 127/);
    expect(reasonOf(await decide("kill -9 $$\n"))).toMatch(/killed by SIGKILL/);
    const slow = await decide("sleep 30\n", { timeoutMs: 300 });
    expect(slow).toMatchObject({ block: true });
    expect(reasonOf(slow)).toMatch(/timed out after 300 ms/);
    // A hook entry whose script file is gone cannot be evaluated either.
    const cwd = project([{ script: "probe", body: "exit 0\n" }]);
    rmSync(join(cwd, ".pi/navori/hooks/probe.sh"));
    expect(await load().get("tool_call")!(bash("ls"), ctxFor(cwd))).toMatchObject({ block: true });
  });

  // Covers: R15
  it("a missing bash, or the sh fallback, blocks every enforced script with the action", async () => {
    const missing: Shell = () => {
      throw new Error("No bash shell found");
    };
    for (const shell of [
      missing,
      () => ({ shell: "sh", args: ["-c"] }),
      (() => undefined) as never,
    ]) {
      const result = await decide("exit 0\n", {}, { shell });
      expect(result).toMatchObject({ block: true });
      expect(reasonOf(result)).toMatch(/Git for Windows/);
    }
    // The legacy WSL launcher is not a bash Navori can hand a script path to.
    const wsl = await decide(
      "exit 0\n",
      {},
      {
        shell: () => ({ shell: "C:\\Windows\\System32\\bash.exe", args: ["-s"] }),
      },
    );
    expect(wsl).toMatchObject({ block: true });
    // Advisory scripts are skipped, never blocked, when bash is missing.
    const cwd = project([{ script: "probe", body: "exit 0\n", class: "advisory" }]);
    expect(
      await load({ shell: missing }).get("tool_call")!(bash("ls"), ctxFor(cwd)),
    ).toBeUndefined();
    // Reads and other tools never need bash.
    expect(
      await load({ shell: missing }).get("tool_call")!(
        { toolName: "read", toolCallId: "c", input: { path: "a" } },
        ctxFor(cwd),
      ),
    ).toBeUndefined();
  });

  // Covers: R15
  it("an unreadable or incompatible manifest blocks guarded tools and spares reads", async () => {
    const cwd = mkdtempSync(join(tmpdir(), "navori-pi-bridge-none-"));
    dirs.push(cwd);
    const tool_call = load().get("tool_call")!;
    for (const toolName of ["bash", "edit", "write"]) {
      const result = await tool_call({ toolName, toolCallId: "c", input: {} }, ctxFor(cwd));
      expect(result).toMatchObject({ block: true });
      expect(reasonOf(result)).toMatch(/navori render --apply/);
    }
    // A v1 manifest (an older render) is "cannot evaluate" for a v2 extension.
    mkdirSync(join(cwd, ".pi"), { recursive: true });
    writeFileSync(
      join(cwd, ".pi/navori.json"),
      serializePiManifest({ schemaVersion: 1, agents: [] }),
    );
    expect(await tool_call(bash("ls"), ctxFor(cwd))).toMatchObject({ block: true });
    // A binding with a path outside Navori's hook directory is malformed, never executed.
    const evil = project([{ script: "probe", body: "exit 0\n" }]);
    const manifest = readFileSync(join(evil, ".pi/navori.json"), "utf8").replace(
      ".pi/navori/hooks/probe.sh",
      "../../evil.sh",
    );
    writeFileSync(join(evil, ".pi/navori.json"), manifest);
    expect(await tool_call(bash("ls"), ctxFor(evil))).toMatchObject({ block: true });
  });

  // Covers: R15
  it("advisory failures stay silent and advisory warnings are bounded", async () => {
    const cwd = (body: string, spec: Partial<PiManifestHook> = {}): string =>
      project([
        { script: "probe", body, on: "tool_result", class: "advisory", timeoutMs: 10_000, ...spec },
      ]);
    const result = async (dir: string, shell: Shell = BASH): Promise<unknown> =>
      load({ shell }).get("tool_result")!(
        {
          toolName: "bash",
          toolCallId: "call-1",
          input: { command: "ls" },
          content: [{ type: "text", text: "out" }],
          structuredContent: { exit_code: 0 },
          isError: false,
        },
        ctxFor(dir),
      );
    const texts = (value: unknown): string[] =>
      (value as { content: Array<{ text: string }> }).content.map((part) => part.text);
    // exit 2 (the drift channel): stderr becomes one extra block, the original result and structure stay.
    const warned = await result(cwd("echo 'drift in CLAUDE.md' >&2\nexit 2\n"));
    expect(texts(warned)).toEqual(["out", "drift in CLAUDE.md"]);
    expect((warned as { structuredContent: unknown }).structuredContent).toEqual({ exit_code: 0 });
    // JSON context is a warning too.
    expect(
      texts(
        await result(
          cwd(`printf '%s\\n' '{"hookSpecificOutput":{"additionalContext":"heads up"}}'\n`),
        ),
      ),
    ).toEqual(["out", "heads up"]);
    // Oversized advisory text is cut to about 1 KiB, keeping head and tail.
    const long = texts(await result(cwd("head -c 5000 /dev/zero | tr '\\0' y >&2\nexit 2\n")))[1]!;
    expect(long.length).toBeLessThan(1_200);
    expect(long).toContain("[truncated]");
    // Every failure mode is silent: the result goes through untouched.
    for (const body of [
      "exit 1\n",
      "exit 127\n",
      "kill -9 $$\n",
      `printf '%s\\n' '{"hookSpecificOutput":{"permissionDecision":"deny"}}'\n`,
      `printf '%s\\n' '{"hookSpecificOutput":{"permissionDecision":"maybe"}}'\n`,
      `printf '%s\\n' '{"continue":false}'\n`,
      "echo noise\nexit 0\n",
    ]) {
      expect(await result(cwd(body))).toBeUndefined();
    }
    expect(await result(cwd("sleep 30\n", { timeoutMs: 300 }))).toBeUndefined();
    expect(
      await result(cwd("exit 2\n"), () => {
        throw new Error("no bash");
      }),
    ).toBeUndefined();
    // An unreadable manifest is silent for advisory trouble (the tool_call lane is the one that blocks).
    const bare = mkdtempSync(join(tmpdir(), "navori-pi-bridge-none-"));
    dirs.push(bare);
    expect(await result(bare)).toBeUndefined();
  });

  // Covers: R15
  it("keeps stderr head and tail in diagnostics", async () => {
    const result = await decide(
      "printf 'HEAD-%s' \"$(head -c 6000 /dev/zero | tr '\\0' a)\" >&2\nprintf 'TAIL-%s' \"$(head -c 3000 /dev/zero | tr '\\0' b)\" >&2\nexit 2\n",
    );
    const reason = reasonOf(result);
    expect(reason.startsWith("HEAD-aaaa")).toBe(true);
    expect(reason.endsWith("bbbb")).toBe(true);
    expect(reason).toContain("[truncated]");
    expect(reason.length).toBeLessThan(5_000);
  });

  // Covers: R2, R15
  it("sends a Claude-shaped payload and identifies the copy by its path", async () => {
    const cwd = project([
      {
        script: "probe",
        body:
          `cat > "$PWD/payload.json"\n` +
          `printf '%s' "$0" > "$PWD/self.txt"\n` +
          `printf '%s' "\${NODE_CHANNEL_FD:-unset}" > "$PWD/channel.txt"\n`,
      },
    ]);
    const tool_call = load({ env: { NODE_CHANNEL_FD: "3" } }).get("tool_call")!;
    expect(await tool_call(bash("git status"), ctxFor(cwd, true))).toBeUndefined();
    const payload = JSON.parse(readFileSync(join(cwd, "payload.json"), "utf8")) as Record<
      string,
      unknown
    >;
    expect(payload).toMatchObject({
      hook_event_name: "PreToolUse",
      tool_name: "Bash",
      tool_input: { command: "git status" },
      cwd,
      session_id: "sess-1",
      permission_mode: "default",
    });
    expect(payload).not.toHaveProperty("agent_id");
    expect(readFileSync(join(cwd, "self.txt"), "utf8")).toBe(
      join(cwd, ".pi/navori/hooks/probe.sh"),
    );
    // Pi's IPC descriptor never reaches the scripts (spec 0048 D6).
    expect(readFileSync(join(cwd, "channel.txt"), "utf8")).toBe("unset");
    // No UI -> nobody to ask; a child never asks either.
    await load().get("tool_call")!(bash("ls"), ctxFor(cwd, false));
    expect(JSON.parse(readFileSync(join(cwd, "payload.json"), "utf8"))).toMatchObject({
      permission_mode: "dontAsk",
    });
    await load({ env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "reviewer" } }).get(
      "tool_call",
    )!(bash("ls"), ctxFor(cwd, true));
    expect(JSON.parse(readFileSync(join(cwd, "payload.json"), "utf8"))).toMatchObject({
      permission_mode: "dontAsk",
      agent_id: "pi-reviewer",
      agent_type: "reviewer",
    });
    // edit/write calls carry the Claude `file_path` and the Claude tool name.
    await load().get("tool_call")!(
      { toolName: "write", toolCallId: "w1", input: { path: "@src/a.ts", content: "x" } },
      ctxFor(cwd),
    );
    expect(existsSync(join(cwd, "payload.json"))).toBe(true);
  });

  it("sends file_path as the absolute path Pi writes", async () => {
    const cwd = project([
      { script: "probe", tools: ["bash", "write"], body: `cat > "$PWD/payload.json"\n` },
    ]);
    const home = process.env.HOME ?? "";
    const cases: Array<[string, string]> = [
      ["src/a.ts", join(cwd, "src/a.ts")],
      ["@x", join(cwd, "x")],
      ["~/x", join(home, "x")],
      ["file://" + join(cwd, "notes/a%2Emd"), join(cwd, "notes/a.md")],
    ];
    for (const [path, expected] of cases) {
      rmSync(join(cwd, "payload.json"), { force: true });
      await load().get("tool_call")!(
        { toolName: "write", toolCallId: "w1", input: { path, content: "x" } },
        ctxFor(cwd),
      );
      const payload = JSON.parse(readFileSync(join(cwd, "payload.json"), "utf8")) as {
        tool_input: { file_path: string };
      };
      expect(payload.tool_input.file_path, path).toBe(expected);
    }
  });

  // Covers: R15
  it("runs matching scripts concurrently, scoped by thread and tool", async () => {
    // Each script only succeeds when the other one is running at the same time.
    const wait = (me: string, other: string): string =>
      `touch "$PWD/${me}.started"\nfor i in $(seq 1 100); do [ -e "$PWD/${other}.started" ] && exit 0; sleep 0.05; done\nexit 2\n`;
    const cwd = project([
      { script: "one", body: wait("one", "two") },
      { script: "two", body: wait("two", "one") },
    ]);
    expect(await load().get("tool_call")!(bash("ls"), ctxFor(cwd))).toBeUndefined();
    // The first block wins and kills the rest: no waiting for a slow sibling.
    const killed = project([
      { script: "fast", body: "echo stop >&2\nexit 2\n" },
      { script: "slow", body: `echo $$ > "$PWD/slow.pid"\nsleep 30\n`, timeoutMs: 60_000 },
    ]);
    const started = Date.now();
    const result = await load().get("tool_call")!(bash("ls"), ctxFor(killed));
    expect(reasonOf(result)).toBe("stop");
    expect(Date.now() - started).toBeLessThan(8_000);
    // The slow sibling is still stopped, after the sibling grace plus the kill grace.
    const pidFile = join(killed, "slow.pid");
    await vi.waitFor(() => expect(readFileSync(pidFile, "utf8")).toMatch(/^\d+\n$/), {
      timeout: 5_000,
    });
    const slowPid = Number(readFileSync(pidFile, "utf8"));
    await vi.waitFor(() => expect(alive(slowPid)).toBe(false), { timeout: 8_000 });
    // Scope and tool filters: a parent-only script never runs in a child, a bash script never runs for edit.
    const scoped = project([
      { script: "parent-only", scope: "parent", body: `touch "$PWD/parent.ran"\n` },
      { script: "child-only", scope: "child", body: `touch "$PWD/child.ran"\n` },
    ]);
    await load({ env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "scout" } }).get(
      "tool_call",
    )!(bash("ls"), ctxFor(scoped));
    expect(existsSync(join(scoped, "child.ran"))).toBe(true);
    expect(existsSync(join(scoped, "parent.ran"))).toBe(false);
    await load().get("tool_call")!(
      { toolName: "edit", toolCallId: "e", input: { path: "a" } },
      ctxFor(scoped),
    );
    expect(existsSync(join(scoped, "parent.ran"))).toBe(false);
  });

  // Covers: R15 — reproduction of the R81 loss (19 Nov): a block killed a sibling in shadow before it
  // wrote its completion. The blocked call still returns at once; the sibling now finishes its work.
  it("a block returns at once and lets a sibling that is about to finish complete", async () => {
    const cwd = project([
      { script: "blocker", body: "echo stop >&2\nexit 2\n" },
      { script: "sibling", body: `sleep 1\ntouch "$PWD/sibling.completed"\n` },
    ]);
    const result = await load().get("tool_call")!(bash("ls"), ctxFor(cwd));
    expect(reasonOf(result)).toBe("stop");
    // Returned before the sibling finished: the block does not wait for it.
    expect(existsSync(join(cwd, "sibling.completed"))).toBe(false);
    await vi.waitFor(() => expect(existsSync(join(cwd, "sibling.completed"))).toBe(true), {
      timeout: 5_000,
    });
  });

  // Covers: R5, R15
  it("resolves an ask with one confirmation showing every reason, and refuses without a user", async () => {
    const ask = (reason: string): string =>
      `printf '%s\\n' '{"hookSpecificOutput":{"permissionDecision":"ask","permissionDecisionReason":"${reason}"}}'\n`;
    const cwd = project([
      { script: "one", body: ask("first reason"), interactive: true },
      { script: "two", body: ask("second reason"), interactive: true },
    ]);
    const approved = ctxFor(cwd, true, true);
    expect(await load().get("tool_call")!(bash("git reset --hard"), approved)).toBeUndefined();
    expect(approved.ui!.input).toHaveBeenCalledOnce();
    const message = String(approved.ui!.input.mock.calls[0]![0]);
    expect(message).toContain("first reason");
    expect(message).toContain("second reason");
    expect(message).toContain("git reset --hard");
    const denied = await load().get("tool_call")!(
      bash("git reset --hard"),
      ctxFor(cwd, true, false),
    );
    expect(reasonOf(denied)).toMatch(/denied or cancelled/);
    const headless = await load().get("tool_call")!(bash("git reset --hard"), ctxFor(cwd, false));
    expect(reasonOf(headless)).toMatch(/no interactive UI/);
    const child = await load({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "scout" },
    }).get("tool_call")!(bash("git reset --hard"), ctxFor(cwd, true));
    expect(reasonOf(child)).toMatch(/children cannot approve/);
  });

  // Covers: R2, R15, R16
  it("runs the shared guard copy rendered for Pi through the bridge", async () => {
    const dir = mkdtempSync(join(tmpdir(), "navori-pi-bridge-real-"));
    dirs.push(dir);
    renderInto(dir, piConfig("pi-bridge-real"));
    const script = readFileSync(join(dir, ".pi/navori/hooks/guard-destructive.sh"), "utf8");
    expect(script).toContain('*"/.pi/navori/"*) nv_engine=pi ;;');
    const tool_call = load().get("tool_call")!;
    const blocked = await tool_call(bash("rm -rf /"), ctxFor(dir));
    expect(blocked).toMatchObject({ block: true });
    expect(reasonOf(blocked)).toContain("BLOCKED by guard-destructive");
    // The same copy lets a benign command through, from the parent and from a child.
    expect(await tool_call(bash("git status"), ctxFor(dir))).toBeUndefined();
    const child = load({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "implementer" },
    });
    expect(await child.get("tool_call")!(bash("git status"), ctxFor(dir))).toBeUndefined();
    expect(await child.get("tool_call")!(bash("rm -rf /"), ctxFor(dir))).toMatchObject({
      block: true,
    });
  });
});

describe("hook bridge: managed drift", () => {
  // Covers: R9
  it("drift exit 2 becomes advisory", async () => {
    const dir = mkdtempSync(join(tmpdir(), "navori-pi-drift-"));
    dirs.push(dir);
    repoTplMaster.copyInto(dir);
    renderInto(dir, piConfig("pi-drift"));
    expect(renderedHooks(dir).filter((hook) => hook.script === "managed-drift-watch")).toHaveLength(
      1,
    );
    const tool_result = load().get("tool_result")!;
    const event = (toolName: string): Record<string, unknown> => ({
      toolName,
      toolCallId: "call-d",
      input: { command: "ls", path: "src/a.ts" },
      content: [{ type: "text", text: "out" }],
      structuredContent: { exit_code: 0 },
      isError: false,
    });
    // The first run only adopts the baseline: a healthy project is never reported.
    expect(await tool_result(event("bash"), ctxFor(dir))).toBeUndefined();
    const context = join(dir, "AGENTS.md");
    writeFileSync(
      context,
      readFileSync(context, "utf8").replace(
        "Project context generated by navori",
        "Edited by hand",
      ),
    );
    // Any write tool surfaces it: the script audits state, not the command.
    const warned = (await tool_result(event("edit"), ctxFor(dir))) as {
      content: Array<{ text: string }>;
      structuredContent: unknown;
    };
    expect(warned.content.map((part) => part.text)[0]).toBe("out");
    expect(warned.content).toHaveLength(2);
    expect(warned.content[1]!.text).toContain("navori-agents");
    expect(warned.content[1]!.text).toMatch(/no longer matches/);
    expect(warned.content[1]!.text.length).toBeLessThan(1_200);
    // The result stays intact, and the same drift is reported once.
    expect(warned.structuredContent).toEqual({ exit_code: 0 });
    expect(await tool_result(event("bash"), ctxFor(dir))).toBeUndefined();
    // Pi keeps its own stamp, so it never consumes the report of a concurrent Claude session.
    expect(existsSync(join(dir, ".navori/state/hooks/managed-drift-stamp-pi"))).toBe(true);
    expect(existsSync(join(dir, ".navori/state/hooks/managed-drift-stamp"))).toBe(false);
    // The tool itself is never blocked by drift.
    expect(await load().get("tool_call")!(bash("ls"), ctxFor(dir))).toBeUndefined();
  });
});

describe("hook bridge: routing-watch", () => {
  /** The routing-watch row the Rust render declares in the manifest of a plan-tiers project. */
  const binding = renderedHooks(
    renderHarness(piConfig("pi-routing", { harness: { planTiers: true } })).cwd,
  ).filter((row) => row.script === "routing-watch");

  /** A rendered Pi project that is its own git toplevel (the script is inert elsewhere). */
  function routingProject(): string {
    const dir = mkdtempSync(join(tmpdir(), "navori-pi-routing-"));
    dirs.push(dir);
    repoTplMaster.copyInto(dir);
    execFileSync("git", ["init", "-q"], { cwd: dir });
    renderInto(dir, piConfig("pi-routing", { harness: { planTiers: true } }));
    // Pi's cwd is physical and the bridge sends absolute paths: the script compares them with the git toplevel.
    return realpathSync(dir);
  }

  const result = (toolName: string, path?: string, isError = false): Record<string, unknown> => ({
    toolName,
    toolCallId: "call-r",
    input: path === undefined ? {} : { path },
    content: [{ type: "text", text: "out" }],
    isError,
  });
  type Note = { content: Array<{ text: string }> };

  /** Four distinct source writes through `tool_result`; returns the notes each one produced. */
  async function fourWrites(
    run: (event: Record<string, unknown>) => unknown,
    toolName = "edit",
  ): Promise<unknown[]> {
    const out: unknown[] = [];
    for (const name of ["a", "b", "c", "d"])
      out.push(await run(result(toolName, `src/${name}.ts`)));
    return out;
  }

  it("binds routing-watch to parent tool_result with skipOnError", () => {
    expect(binding).toHaveLength(1);
    expect(binding[0]).toMatchObject({
      on: "tool_result",
      scope: "parent",
      class: "advisory",
      timeoutMs: 10_000,
      skipOnError: true,
    });
    expect(binding[0]!.tools).toEqual(["bash", "edit", "write", "navori_subagent"]);
  });

  it("advises after four distinct source writes", async () => {
    const dir = routingProject();
    const tool_result = load().get("tool_result")!;
    const notes = await fourWrites((event) => tool_result(event, ctxFor(dir)));
    expect(notes.slice(0, 3)).toEqual([undefined, undefined, undefined]);
    const fourth = notes[3] as Note;
    expect(fourth.content[0]!.text).toBe("out");
    expect(fourth.content[1]!.text).toContain("routing check");
  });

  it("counts a write when a sibling hook wins the state mkdir race", () => {
    // Deterministic at script level: a `mkdir` shim creates the directory and then reports
    // failure, which is exactly what a concurrent managed-drift-watch causes between the
    // script's `-e` test and its own mkdir. The write must still be stamped.
    const dir = routingProject();
    const shims = mkdtempSync(join(tmpdir(), "navori-mkdir-shim-"));
    dirs.push(shims);
    const shim = join(shims, "mkdir");
    writeFileSync(shim, '#!/bin/sh\n/bin/mkdir "$@"\n[ "$1" = "-p" ] && exit 0\nexit 1\n');
    chmodSync(shim, 0o755);
    const script = join(dir, binding[0]!.path);
    const payload = JSON.stringify({
      session_id: "race",
      tool_name: "Edit",
      tool_input: { file_path: join(dir, "src/a.ts") },
    });
    execFileSync("bash", [script], {
      cwd: dir,
      input: payload,
      env: { ...process.env, PATH: `${shims}:${process.env.PATH ?? ""}` },
    });
    expect(existsSync(join(dir, ".navori/state/hooks/routing-watch/race"))).toBe(true);
  });

  it("is suppressed once a navori_subagent result delegated the work", async () => {
    const dir = routingProject();
    const tool_result = load().get("tool_result")!;
    expect(await tool_result(result("navori_subagent"), ctxFor(dir))).toBeUndefined();
    const notes = await fourWrites((event) => tool_result(event, ctxFor(dir)));
    expect(notes).toEqual([undefined, undefined, undefined, undefined]);
  });

  it("does not count a refused navori_subagent as delegation", async () => {
    const dir = routingProject();
    const tool_result = load().get("tool_result")!;
    await tool_result(result("navori_subagent", undefined, true), ctxFor(dir));
    const notes = await fourWrites((event) => tool_result(event, ctxFor(dir)));
    expect((notes[3] as Note).content[1]!.text).toContain("routing check");
  });

  it("does not count errored edit and write results", async () => {
    const dir = routingProject();
    const tool_result = load().get("tool_result")!;
    for (const [tool, name] of [
      ["edit", "a"],
      ["write", "b"],
      ["edit", "c"],
      ["write", "d"],
    ] as const) {
      expect(await tool_result(result(tool, `src/${name}.ts`, true), ctxFor(dir))).toBeUndefined();
    }
    // Four failures left the counter at zero: three real writes stay under the threshold.
    for (const name of ["e", "f", "g"]) {
      expect(await tool_result(result("edit", `src/${name}.ts`), ctxFor(dir))).toBeUndefined();
    }
  });

  it("does not run in a child session", async () => {
    const dir = routingProject();
    const child = load({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "implementer" },
    });
    const notes = await fourWrites((event) => child.get("tool_result")!(event, ctxFor(dir)));
    expect(notes).toEqual([undefined, undefined, undefined, undefined]);
  });

  it("keeps the hook well inside its timeout", async () => {
    const dir = routingProject();
    const tool_result = load().get("tool_result")!;
    const timings: number[] = [];
    for (const name of ["a", "b", "c", "d"]) {
      const started = performance.now();
      await tool_result(result("edit", `src/${name}.ts`), ctxFor(dir));
      timings.push(Math.round(performance.now() - started));
    }
    console.info(`routing-watch tool_result ms per call: ${timings.join(", ")}`);
    for (const ms of timings) expect(ms).toBeLessThan(binding[0]!.timeoutMs);
  });
});

describe("hook bridge: direct native call", () => {
  interface Native {
    code?: number;
    signal?: NodeJS.Signals;
    stdout?: string;
    stderr?: string;
  }
  interface Call {
    args: string[];
    pwd?: string;
    shlvl?: string;
    cwd: string;
    stdin: string;
  }
  const SHELL_BODY = 'touch "$PWD/shell.ran"\necho "shell said no" >&2\nexit 2\n';

  /** A fake navori-rust in its own bin directory: records each call, then ends as `spec` says. */
  function fakeNative(spec: Native): string {
    const bin = mkdtempSync(join(tmpdir(), "navori-pi-native-"));
    dirs.push(bin);
    writeFileSync(join(bin, "spec.json"), JSON.stringify(spec));
    const fake = join(bin, "navori-rust");
    writeFileSync(
      fake,
      [
        `#!${process.execPath}`,
        'const fs = require("node:fs"); const dir = __dirname;',
        "const spec = JSON.parse(fs.readFileSync(dir + '/spec.json', 'utf8'));",
        "fs.appendFileSync(dir + '/calls', JSON.stringify({ args: process.argv.slice(2), pwd: process.env.PWD,",
        "  shlvl: process.env.SHLVL, cwd: process.cwd(), stdin: fs.readFileSync(0, 'utf8') }) + '\\n');",
        "if (spec.stdout) process.stdout.write(spec.stdout);",
        "if (spec.stderr) process.stderr.write(spec.stderr);",
        "if (spec.signal) process.kill(process.pid, spec.signal); else process.exitCode = spec.code;",
        "",
      ].join("\n"),
    );
    chmodSync(fake, 0o755);
    return bin;
  }
  const callsOf = (bin: string): Call[] =>
    existsSync(join(bin, "calls"))
      ? readFileSync(join(bin, "calls"), "utf8")
          .trim()
          .split("\n")
          .map((line) => JSON.parse(line) as Call)
      : [];
  /** A hook script with the renderer's Pi native block; `twin` breaks one space so the bridge keeps bash. */
  function wrapped(mode: "shadow" | "active", gating = true, twin = false): string {
    const block = nativeBlock(mode, gating);
    return `#!/usr/bin/env bash\n${twin ? edit(block, "      0|1|2) ", "      0|1|2)  ") : block}\n${SHELL_BODY}`;
  }
  /**
   * The native block of the guard script the Rust render writes for Pi (an active, gating hook),
   * renamed for the `probe` script. No rendered Pi hook is in shadow or non-gating today, so those
   * two variants are derived with the two edits the renderer makes for them: `--shadow` after the
   * script argument, and exit 1 instead of 2 on the answer and failure lines.
   */
  function nativeBlock(mode: "shadow" | "active", gating: boolean): string {
    const script = renderHarness(piConfig("pi-native-block")).read(
      ".pi/navori/hooks/guard-destructive.sh",
    );
    const start = script.indexOf("# navori:native-runtime start\n");
    const endMarker = "# navori:native-runtime end";
    const rendered = script.slice(start, script.indexOf(endMarker, start) + endMarker.length);
    expect(rendered.startsWith("# navori:native-runtime start")).toBe(true);
    let block = rendered.split("guard-destructive").join("probe");
    if (mode === "shadow") block = edit(block, '--via-script "$0"', '--via-script "$0" --shadow');
    if (!gating) {
      block = edit(block, ">&1 || exit 2;", ">&1 || exit 1;");
      block = edit(block, ">&2 || :; exit 2 ;;", ">&2 || :; exit 1 ;;");
    }
    return block;
  }
  /** Replaces `from` once, failing when the rendered block no longer contains it. */
  function edit(block: string, from: string, to: string): string {
    expect(block).toContain(from);
    return block.replace(from, to);
  }
  async function decideWith(
    body: string,
    bin: string,
    env: Record<string, string> = {},
  ): Promise<{ result: unknown; cwd: string }> {
    const cwd = project([{ script: "probe", body }]);
    const result = await load({ env: { PATH: `${bin}:/usr/bin:/bin`, ...env } }).get("tool_call")!(
      bash("git status"),
      ctxFor(cwd),
    );
    return { result, cwd };
  }

  it("calls the binary without bash, with the script, the shadow flag, the payload and bash's PWD and SHLVL", async () => {
    const bin = fakeNative({ code: 2, stderr: "native says stop" });
    const { result, cwd } = await decideWith(wrapped("shadow"), bin, { SHLVL: "4", PWD: "/" });
    expect(reasonOf(result)).toBe("native says stop");
    expect(existsSync(join(cwd, "shell.ran"))).toBe(false);
    const calls = callsOf(bin);
    expect(calls).toHaveLength(1);
    const script = join(cwd, ".pi/navori/hooks/probe.sh");
    expect(calls[0]!.args).toEqual(["hook", "--via-script", script, "--shadow"]);
    expect(JSON.parse(calls[0]!.stdin)).toMatchObject({ tool_input: { command: "git status" } });
    // PWD named another directory: bash, and so the bridge, hands over the physical one.
    expect(calls[0]!.pwd).toBe(realpathSync(cwd));
    expect(calls[0]!.shlvl).toBe("5");
    // bash floors a negative level at 0.
    const negative = fakeNative({ code: 0 });
    await decideWith(wrapped("shadow"), negative, { SHLVL: "-5" });
    expect(callsOf(negative)[0]!.shlvl).toBe("0");

    const active = fakeNative({ code: 0 });
    const allowed = await decideWith(wrapped("active"), active);
    expect(allowed.result).toBeUndefined();
    expect(callsOf(active)[0]!.args).toEqual([
      "hook",
      "--via-script",
      join(allowed.cwd, ".pi/navori/hooks/probe.sh"),
    ]);
  });

  it("hands over an inherited PWD that names the cwd exactly as bash exports it", async () => {
    const cwd = project([{ script: "probe", body: wrapped("shadow") }]);
    const base = cwd.slice(cwd.lastIndexOf("/") + 1);
    const variants = [
      `${cwd}/`,
      `/${cwd}`,
      cwd.replace(/\/([^/]+)$/, "//$1"),
      `${cwd}/.`,
      `${cwd}/../${base}`,
    ];
    for (const pwd of variants) {
      const bashPwd = execFileSync("bash", ["-c", 'printf %s "$PWD"'], {
        cwd,
        env: { PATH: "/usr/bin:/bin", PWD: pwd },
      }).toString();
      const bin = fakeNative({ code: 0 });
      await load({ env: { PATH: `${bin}:/usr/bin:/bin`, PWD: pwd } }).get("tool_call")!(
        bash("git status"),
        ctxFor(cwd),
      );
      expect({ pwd, got: callsOf(bin)[0]!.pwd }).toEqual({ pwd, got: bashPwd });
    }
  });

  it("falls back to the script under bash on exit 3, 126 and 127 and without the binary", async () => {
    for (const code of [3, 126, 127]) {
      const bin = fakeNative({ code });
      const { result, cwd } = await decideWith(wrapped("shadow"), bin);
      expect({ code, reason: reasonOf(result) }).toEqual({ code, reason: "shell said no" });
      expect(existsSync(join(cwd, "shell.ran"))).toBe(true);
      // The direct call, then the wrapper's own call before it defers to its shell body.
      expect(callsOf(bin)).toHaveLength(2);
    }
    const empty = mkdtempSync(join(tmpdir(), "navori-pi-native-none-"));
    dirs.push(empty);
    const { result, cwd } = await decideWith(wrapped("shadow"), empty);
    expect(reasonOf(result)).toBe("shell said no");
    expect(existsSync(join(cwd, "shell.ran"))).toBe(true);
  });

  it("answers every end of the binary as the wrapper does", async () => {
    const ends: Native[] = [
      {
        code: 0,
        stdout:
          '{"hookSpecificOutput":{"permissionDecision":"ask","permissionDecisionReason":"why"}}',
      },
      { code: 0 },
      { code: 1, stderr: "broken" },
      { code: 2, stderr: "stop" },
      { code: 3 },
      // A line, as a panic writes it: the wrapper's failure line follows on its own line.
      { code: 101, stderr: "panicked\n" },
      // No newline: the wrapper glues its failure line to it.
      { code: 101, stderr: "panicked" },
      // $(...) drops the NUL, so the deny next to it is read.
      {
        code: 0,
        stdout:
          '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"no"}}\u0000',
      },
      { code: 126 },
      { code: 127 },
      { signal: "SIGKILL" },
    ];
    for (const gating of [true, false]) {
      for (const end of ends) {
        const direct = fakeNative(end);
        const viaBash = fakeNative(end);
        const a = await decideWith(wrapped("shadow", gating), direct);
        const b = await decideWith(wrapped("shadow", gating, true), viaBash);
        expect({ gating, end, verdict: a.result }).toEqual({ gating, end, verdict: b.result });
        // Only the direct call skipped bash: one call for an answer or a failure, two for a deferral.
        const deferred = end.code === 3 || end.code === 126 || end.code === 127;
        expect(callsOf(direct)).toHaveLength(deferred ? 2 : 1);
      }
    }
  });

  it("keeps bash under NAVORI_HOOK_IMPL=shell or rust, with BASH_ENV and for a script without the exact block", async () => {
    const shell = fakeNative({ code: 0 });
    const { result, cwd } = await decideWith(wrapped("shadow"), shell, {
      NAVORI_HOOK_IMPL: "shell",
    });
    expect(reasonOf(result)).toBe("shell said no");
    expect(existsSync(join(cwd, "shell.ran"))).toBe(true);
    expect(callsOf(shell)).toEqual([]);

    // Forced Rust: the wrapper runs the binary and refuses to fall back, as before.
    const rust = fakeNative({ code: 3 });
    const forced = await decideWith(wrapped("shadow"), rust, { NAVORI_HOOK_IMPL: "rust" });
    expect(reasonOf(forced.result)).toContain(
      "navori: probe native runtime unavailable or deferred",
    );
    expect(callsOf(rust)).toHaveLength(1);

    // BASH_ENV runs before the native block: the call goes through bash, which calls the binary once.
    const bashEnv = fakeNative({ code: 3 });
    const rcFile = join(mkdtempSync(join(tmpdir(), "navori-pi-bashenv-")), "rc");
    dirs.push(join(rcFile, ".."));
    writeFileSync(rcFile, "");
    const sourced = await decideWith(wrapped("shadow"), bashEnv, { BASH_ENV: rcFile });
    expect(reasonOf(sourced.result)).toBe("shell said no");
    expect(callsOf(bashEnv)).toHaveLength(1);

    const plain = fakeNative({ code: 0 });
    const other = await decideWith(SHELL_BODY, plain);
    expect(reasonOf(other.result)).toBe("shell said no");
    expect(callsOf(plain)).toEqual([]);
  });
});
