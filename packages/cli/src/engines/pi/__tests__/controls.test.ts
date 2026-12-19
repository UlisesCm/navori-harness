import { spawnSync } from "node:child_process";
import { EventEmitter } from "node:events";
import * as nodeFs from "node:fs";
import { mkdtempSync, realpathSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { tmpdir } from "node:os";
import * as nodePath from "node:path";
import * as nodeUrl from "node:url";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { runInNewContext } from "node:vm";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PINNED_PI_VERSION } from "./fixtures/pinned-pi-version.ts";
import { minimalConfig, renderInto } from "../../../__tests__/helpers/rust-render.ts";
import { renderedPiExtension } from "./helpers/pi-extension.ts";
import { serializePiAgent, serializePiManifest } from "./helpers/pi-owned.ts";
import { load as loadWithScripts } from "./fixtures/load-extension.ts";

type Role = "scout" | "implementer" | "reviewer" | "scribe";
type Tool = {
  execute: (
    id: string,
    params: { role: Role; task: string; feature?: string },
    signal: AbortSignal,
    update: () => void,
    ctx: { cwd: string },
  ) => Promise<unknown>;
};
type EventHandler = (
  event: Record<string, unknown>,
  ctx: { cwd: string },
) => Promise<unknown> | unknown;
type StubProcess = EventEmitter & {
  stdin: PassThrough;
  stdout: PassThrough;
  stderr: PassThrough;
  kill: ReturnType<typeof vi.fn>;
  pid?: number;
};
type SpawnOptions = { cwd: string; stdio: string[] };
type Launch = {
  program: string;
  args: string[];
  input: string;
  child: StubProcess;
  options: SpawnOptions;
};

/** The extension navori-rust renders for a Pi-only project. */
const PI_EXTENSION_SOURCE = renderedPiExtension();

const dirs: string[] = [];
afterEach(() => {
  vi.useRealTimers();
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** Creates a control fixture with the real ownership hook whenever its policy is enabled. */
function fixture(
  flags: { planTiers?: boolean; masterPlan?: boolean; scribeOwnsMarkdown?: boolean } = {},
): string {
  const cwd = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-controls-")));
  dirs.push(cwd);
  if (flags.scribeOwnsMarkdown) {
    // The ownership policy needs the rendered manifest and the real hook copy.
    renderInto(cwd, minimalConfig({ name: "pi-controls", engines: ["pi"], harness: flags }));
  } else {
    mkdirSync(join(cwd, ".pi/agents"), { recursive: true });
    writeFileSync(
      join(cwd, ".pi/navori.json"),
      serializePiManifest({
        schemaVersion: 2,
        agents: ["scout", "implementer", "reviewer"],
        controls: {
          planTiers: flags.planTiers ?? false,
          masterPlan: flags.masterPlan ?? false,
          scribeOwnsMarkdown: false,
        },
        hooks: [],
        ownedPaths: [],
        permissionRules: { ask: [], deny: [] },
      }),
    );
  }
  for (const role of ["scout", "implementer", "reviewer"] as const) {
    writeFileSync(
      join(cwd, `.pi/agents/${role}.md`),
      serializePiAgent({
        name: role,
        description: role,
        instructions: `# ${role}`,
        tools: ["read"],
      }),
    );
  }
  return cwd;
}

function processStub(): StubProcess {
  return Object.assign(new EventEmitter(), {
    stdin: new PassThrough(),
    stdout: new PassThrough(),
    stderr: new PassThrough(),
    kill: vi.fn(),
    pid: 123,
  });
}

function loadRuntime(
  env: Record<string, string> = {},
  version: string = PINNED_PI_VERSION,
): {
  tool?: Tool;
  handlers: Map<string, EventHandler>;
  launches: Launch[];
  spawn: ReturnType<typeof vi.fn>;
  exec: ReturnType<typeof vi.fn>;
} {
  const handlers = new Map<string, EventHandler>();
  const launches: Launch[] = [];
  let tool: Tool | undefined;
  const spawn = vi.fn((program: string, args: string[], options: SpawnOptions): StubProcess => {
    const child = processStub();
    const launch = { program, args, input: "", child, options };
    child.stdin.on("data", (chunk: Buffer) => {
      launch.input += chunk.toString();
    });
    launches.push(launch);
    return child;
  });
  const exec = vi.fn(async () => ({ code: 0, stdout: "Plan maestro — etapa activa", stderr: "" }));
  const schemaType = (): object => ({});
  const Type = Object.fromEntries(
    ["Object", "Union", "Literal", "String", "Optional", "Unsafe"].map((name) => [
      name,
      schemaType,
    ]),
  );
  const exports: Record<string, unknown> = {};
  const compiled = stripTypeScriptTypes(PI_EXTENSION_SOURCE)
    .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
    .replace("export default function", "exports.default = function");
  // The fail-closed trust precondition is embedded in the rendered extension.
  expect(PI_EXTENSION_SOURCE).toContain("function assertTrustedPiParent");
  expect(PI_EXTENSION_SOURCE).toContain("trusted = ctx.isProjectTrusted?.() === true;");
  expect(PI_EXTENSION_SOURCE).toContain(
    'throw new Error("Navori Pi subagent requires a trusted parent project");',
  );
  runInNewContext(compiled, {
    exports,
    require: (id: string): unknown => {
      // spawnSync is real: the doctrine lane asks git about sibling worktrees (#1330), and on Linux
      // (no /var symlink in the tmp path) the "../elsewhere" case reaches it.
      if (id === "node:child_process") return { spawn, spawnSync };
      // The edit/write lane (spec 0048 T5) resolves real paths, so fs and path are the real ones.
      if (id === "node:fs") return nodeFs;
      if (id === "node:path") return nodePath;
      if (id === "node:url") return nodeUrl;
      if (id === "@earendil-works/pi-ai") return { Type };
      if (id === "@earendil-works/pi-coding-agent")
        return { VERSION: version, defineTool: (value: unknown): unknown => value };
      throw new Error(`Unexpected import: ${id}`);
    },
    process: {
      env,
      platform: "win32",
      versions: { node: "22.19.0" },
      stderr: { write: () => true },
    },
    Buffer,
    AbortController,
    setTimeout,
    clearTimeout,
  });
  const factory = exports.default;
  if (typeof factory !== "function") throw new Error("Missing Pi extension factory");
  factory({
    on: (name: string, handler: EventHandler): (() => void) => {
      handlers.set(name, handler);
      return () => {};
    },
    registerTool: (value: Tool): void => {
      tool = value;
    },
    exec,
  });
  return { tool, handlers, launches, spawn, exec };
}

const PARENT_MODEL = { provider: "openai-codex", id: "gpt-parent" };

function invoke(
  tool: Tool,
  cwd: string,
  role: Role,
  feature?: string,
  signal: AbortSignal = new AbortController().signal,
  task: string = "workplan: pi_engine\nImplement scoped task",
): Promise<unknown> {
  return tool.execute("call-1", { role, task, feature }, signal, () => {}, {
    cwd,
    isProjectTrusted: () => true,
    model: PARENT_MODEL,
  } as { cwd: string });
}

const workplanReason = (slug: string = "demo"): string =>
  `[navori] BLOCKED by plan-gate: feature "${slug}" already has a workplan — open with \`workplan: ${slug}\`, not nivel-0.\n`;

describe("Pi control mappings", () => {
  // Covers: R4
  it.each(["ENOENT", "EACCES"])(
    "classifies a pre-spawn %s without exposing OS details",
    async (code: string) => {
      const runtime = loadRuntime();
      const pending = invoke(runtime.tool!, fixture({ planTiers: true }), "implementer", "demo");
      const child = runtime.launches[0]!.child;
      delete child.pid;
      child.emit("error", Object.assign(new Error("/private/path synthetic-secret"), { code }));
      child.emit("close", -2);
      const message = await pending.then(
        (): string => "unexpected success",
        (error: Error): string => error.message,
      );
      expect(message).toBe(
        code === "ENOENT"
          ? "Navori executable not found on PATH; plan gate unavailable; subagent blocked"
          : "Navori plan gate unavailable; subagent blocked",
      );
      expect(runtime.launches).toHaveLength(1);
      expect(child.kill).not.toHaveBeenCalled();
    },
  );

  // Pi may call execute without a signal: the default must not crash the plan gate.
  it("runs with an undefined signal", async () => {
    const runtime = loadRuntime();
    const pending = (runtime.tool!.execute as unknown as (...args: unknown[]) => Promise<unknown>)(
      "call-1",
      { role: "implementer", task: "nivel-0: README.md demo", feature: "demo" },
      undefined,
      () => {},
      { cwd: fixture({ planTiers: true }), isProjectTrusted: () => true, model: PARENT_MODEL },
    );
    const launch = runtime.launches[0]!;
    launch.child.stderr.write(workplanReason());
    launch.child.emit("close", 2);
    await expect(pending).rejects.toThrow(/workplan/);
  });

  it.each(["demo", undefined, "other"])(
    "shows only a bound workplan identifier (%s)",
    async (feature: string | undefined) => {
      const cwd = fixture({ planTiers: true });
      const runtime = loadRuntime();
      const controller = new AbortController();
      const remove = vi.spyOn(controller.signal, "removeEventListener");
      const task = "nivel-0: README.md demo";
      const pending = invoke(runtime.tool!, cwd, "implementer", feature, controller.signal, task);
      const launch = runtime.launches[0]!;
      expect(launch.options).toEqual({ cwd, stdio: ["pipe", "pipe", "pipe"] });
      expect(JSON.parse(launch.input).tool_input.message).toBe(task);
      const bytes = Buffer.from(workplanReason());
      const split = bytes.indexOf(Buffer.from("—")) + 1;
      launch.child.stderr.write(bytes.subarray(0, split));
      launch.child.stderr.write(bytes.subarray(split));
      launch.child.emit("close", 2);
      await expect(pending).rejects.toThrow(
        `workplan: ${feature === "demo" ? "demo" : "<feature>"}`,
      );
      expect(remove).toHaveBeenCalledWith("abort", expect.any(Function));
      expect(runtime.launches.map((entry: Launch): string => entry.program)).toEqual(["navori"]);
    },
  );

  it.each([
    "",
    "[navori] BLOCKED by plan-gate: configuration changed during validation\n",
    "[navori] BLOCKED by plan-gate: invalid config: /private/path token=synthetic-secret person@example.test\n",
    workplanReason() + "extra",
    "\u001b[31m" + workplanReason(),
    "\u001b]0;private\u0007" + workplanReason(),
    workplanReason().replaceAll("\n", "\r\n"),
    workplanReason() + "\0",
    workplanReason().replace("workplan: demo", "workplan: other"),
    workplanReason("x".repeat(129)),
    workplanReason() + "\n",
    "x".repeat(65_536),
  ])("uses a safe denial fallback for unrecognized stderr %#", async (stderr: string) => {
    const cwd = fixture({ planTiers: true });
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
    runtime.launches[0]!.child.stderr.write(stderr);
    runtime.launches[0]!.child.emit("close", 2);
    const message = await pending.then(
      (): string => "unexpected success",
      (error: Error): string => error.message,
    );
    expect(message).toContain("denial reason is unavailable or not safe to display");
    expect(message.length).toBeLessThanOrEqual(2000);
    expect(message).not.toMatch(/synthetic-secret|person@|private|extra|workplan: demo/);
    expect(runtime.launches.map((entry: Launch): string => entry.program)).toEqual(["navori"]);
  });

  it.each([1, 3, null, "error", "throw"])(
    "treats %s as operational, never as a denial",
    async (code: number | null | string) => {
      const cwd = fixture({ planTiers: true });
      const runtime = loadRuntime();
      if (code === "throw") {
        runtime.spawn.mockImplementationOnce((): never => {
          throw new Error("synthetic-secret");
        });
      }
      const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
      if (code !== "throw") {
        const child = runtime.launches[0]!.child;
        child.stderr.write(workplanReason());
        if (code === "error")
          child.emit("error", Object.assign(new Error("synthetic-secret"), { code: "ENOENT" }));
        child.emit("close", typeof code === "number" ? code : null);
      }
      await expect(pending).rejects.toThrow("Navori plan gate unavailable; subagent blocked");
      expect(runtime.launches.every((entry: Launch): boolean => entry.program === "navori")).toBe(
        true,
      );
    },
  );

  it("never uses stdout as a denial diagnostic", async () => {
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, fixture({ planTiers: true }), "implementer", "demo");
    runtime.launches[0]!.child.stdout.write(workplanReason());
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow("denial reason is unavailable");
    expect(runtime.launches).toHaveLength(1);
  });

  it.each(["stdout", "stderr", "combined"] as const)(
    "blocks oversized %s before a late successful close",
    async (stream: "stdout" | "stderr" | "combined") => {
      vi.useFakeTimers();
      const runtime = loadRuntime();
      const pending = invoke(runtime.tool!, fixture({ planTiers: true }), "implementer", "demo");
      const rejected = expect(pending).rejects.toThrow("plan gate unavailable");
      const child = runtime.launches[0]!.child;
      if (stream === "combined") {
        child.stdout.write(Buffer.alloc(32_768));
        child.stderr.write(Buffer.alloc(32_769));
      } else child[stream].write(Buffer.alloc(65_537));
      child.stderr.write(workplanReason());
      child.emit("close", 0);
      await rejected;
      expect(child.kill.mock.calls).toEqual([["SIGTERM"]]);
      expect(vi.getTimerCount()).toBe(0);
      expect(runtime.launches).toHaveLength(1);
    },
  );

  it.each(["prior-abort", "abort", "timeout", "early-close"])(
    "cleans up %s without launching Pi",
    async (mode: string) => {
      vi.useFakeTimers();
      const controller = new AbortController();
      if (mode === "prior-abort") controller.abort();
      const runtime = loadRuntime();
      const pending = invoke(
        runtime.tool!,
        fixture({ planTiers: true }),
        "implementer",
        "demo",
        controller.signal,
      );
      const rejected = expect(pending).rejects.toThrow("plan gate unavailable");
      const child = runtime.launches[0]!.child;
      child.stdin.emit("error", new Error("synthetic EPIPE"));
      if (mode === "timeout") await vi.advanceTimersByTimeAsync(10_000);
      else controller.abort();
      expect(child.kill.mock.calls).toEqual([["SIGTERM"]]);
      if (mode === "early-close") child.emit("close", 0);
      await vi.advanceTimersByTimeAsync(5_000);
      await rejected;
      expect(child.kill.mock.calls).toEqual(
        mode === "early-close" ? [["SIGTERM"]] : [["SIGTERM"], ["SIGKILL"]],
      );
      child.emit("error", new Error("late error"));
      child.emit("close", 0);
      expect(vi.getTimerCount()).toBe(0);
      expect(runtime.launches).toHaveLength(1);
    },
  );

  it.each(["error", "timeout"])("preserves handoff fail-closed on %s", async (mode: string) => {
    vi.useFakeTimers();
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, fixture(), "reviewer", "demo");
    const rejected = expect(pending).rejects.toThrow("handoff check unavailable");
    const launch = runtime.launches[0]!;
    expect(launch.options.stdio).toEqual(["pipe", "pipe", "ignore"]);
    if (mode === "error") {
      delete launch.child.pid;
      launch.child.emit("error", new Error("synthetic-secret"));
    } else await vi.advanceTimersByTimeAsync(15_000);
    await rejected;
    expect(vi.getTimerCount()).toBe(0);
    expect(runtime.launches).toHaveLength(1);
  });

  it("accepts the exact combined capture budget without treating denial as operational", async () => {
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, fixture({ planTiers: true }), "implementer", "demo");
    const child = runtime.launches[0]!.child;
    child.stdout.write(Buffer.alloc(32_768));
    child.stderr.write(Buffer.alloc(32_768));
    child.emit("close", 2);
    await expect(pending).rejects.toThrow("denial reason is unavailable");
    expect(child.kill).not.toHaveBeenCalled();
    expect(runtime.launches).toHaveLength(1);
  });

  it("preserves split UTF-8 handoff JSON and keeps stderr capture disabled", async () => {
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, fixture(), "reviewer", "demo");
    const launch = runtime.launches[0]!;
    expect(launch.options.stdio).toEqual(["pipe", "pipe", "ignore"]);
    const json = Buffer.from(JSON.stringify({ status: "ok", feature: "demo", detail: "—" }));
    const split = json.indexOf(Buffer.from("—")) + 1;
    launch.child.stdout.write(json.subarray(0, split));
    launch.child.stdout.write(json.subarray(split));
    launch.child.emit("close", 0);
    await new Promise<void>((resolve): void => {
      setImmediate(resolve);
    });
    expect(runtime.launches.map((entry: Launch): string => entry.program)).toEqual([
      "navori",
      "pi",
    ]);
    runtime.launches[1]!.child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
    runtime.launches[1]!.child.emit("close", 0);
    await expect(pending).resolves.toMatchObject({ details: { role: "reviewer" } });
  });

  it("releases the active slot after repeated denials", async () => {
    const runtime = loadRuntime();
    const cwd = fixture({ planTiers: true });
    for (let index = 0; index < 5; index++) {
      const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
      runtime.launches[index]!.child.emit("close", 2);
      await expect(pending).rejects.toThrow("plan gate blocked");
    }
    expect(runtime.launches.map((entry: Launch): string => entry.program)).toEqual(
      Array<string>(5).fill("navori"),
    );
  });

  // Covers: R3
  it("gates implementer dispatch with exact Codex payload and fails closed on deny", async () => {
    const cwd = fixture({ planTiers: true });
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer");
    expect(runtime.launches).toHaveLength(1);
    expect(runtime.launches[0]).toMatchObject({ program: "navori", args: ["plan", "gate"] });
    expect(JSON.parse(runtime.launches[0]!.input)).toEqual({
      cwd,
      tool_input: {
        agent_type: "implementer",
        message: "workplan: pi_engine\nImplement scoped task",
      },
    });
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow("plan gate blocked");
    expect(runtime.launches).toHaveLength(1);
  });

  // Covers: R3
  it("allows an approved implementer only after gate success and skips the gate when disabled", async () => {
    const cwd = fixture({ planTiers: true });
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer", "pi_engine");
    runtime.launches[0]!.child.emit("close", 0);
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(runtime.launches.map((launch) => launch.program)).toEqual(["navori", "pi"]);
    runtime.launches[1]!.child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
    runtime.launches[1]!.child.emit("close", 0);
    await expect(pending).resolves.toMatchObject({ details: { role: "implementer" } });

    const disabled = fixture();
    const direct = loadRuntime();
    const directPending = invoke(direct.tool!, disabled, "implementer", "pi_engine");
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(direct.launches.map((launch) => launch.program)).toEqual(["pi"]);
    direct.launches[0]!.child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
    direct.launches[0]!.child.emit("close", 0);
    await expect(directPending).resolves.toMatchObject({ details: { role: "implementer" } });
  });

  // Covers: R3
  it("skips disabled plan gate and blocks a reviewer without explicit feature or valid handoff", async () => {
    const cwd = fixture();
    const runtime = loadRuntime();
    await expect(invoke(runtime.tool!, cwd, "reviewer")).rejects.toThrow(
      "explicit Navori feature slug",
    );
    const pending = invoke(runtime.tool!, cwd, "reviewer", "pi_engine");
    expect(runtime.launches[0]).toMatchObject({
      program: "navori",
      args: [
        "handoff",
        "check",
        "pi_engine",
        "--for",
        "orchestrator",
        "--cwd",
        cwd,
        "--dir",
        ".navori/state/handoffs",
        "--json",
      ],
    });
    runtime.launches[0]!.child.stdout.write('{"status":"findings","feature":"pi_engine"}');
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow("handoff check did not pass");
    expect(runtime.launches).toHaveLength(1);
  });

  // Covers: R3
  it("fails closed on malformed handoff JSON and permits a valid explicit-feature reviewer", async () => {
    const cwd = fixture();
    const runtime = loadRuntime();
    const malformed = invoke(runtime.tool!, cwd, "reviewer", "pi_engine");
    runtime.launches[0]!.child.stdout.write("not-json");
    runtime.launches[0]!.child.emit("close", 0);
    await expect(malformed).rejects.toThrow("Invalid Navori handoff check JSON");
    const allowed = invoke(runtime.tool!, cwd, "reviewer", "pi_engine");
    runtime.launches[1]!.child.stdout.write(JSON.stringify({ status: "ok", feature: "pi_engine" }));
    runtime.launches[1]!.child.emit("close", 0);
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(runtime.launches[2]!.program).toBe("pi");
    runtime.launches[2]!.child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
    runtime.launches[2]!.child.emit("close", 0);
    await expect(allowed).resolves.toMatchObject({ details: { role: "reviewer" } });
  });

  // Covers: R3
  it("injects master-plan context only when configured and blocks direct Markdown writes in implementer child", async () => {
    const cwd = fixture({ masterPlan: true, scribeOwnsMarkdown: true });
    const parent = loadRuntime();
    const before = parent.handlers.get("before_agent_start")!;
    // Additive (spec 0047 D6): a prompt section, never a full systemPrompt replacement.
    const event = { systemPrompt: "Original", systemPromptOptions: { sections: { keep: "x" } } };
    expect(await before(event, { cwd })).toBeUndefined();
    expect(event.systemPromptOptions.sections).toEqual({
      keep: "x",
      "navori-master-plan": "Plan maestro — etapa activa",
      "navori-orchestrator": expect.stringContaining("navori_subagent"),
    });
    const child = loadWithScripts({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "implementer" },
    });
    expect(
      loadRuntime({ NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "implementer" }).tool,
    ).toBeUndefined();
    const call = child.get("tool_call")!;
    expect(
      await call({ toolName: "write", input: { path: "specs/task.md" } }, { cwd }),
    ).toMatchObject({ block: true });
    expect(
      await call({ toolName: "edit", input: { path: "src/code.ts" } }, { cwd }),
    ).toBeUndefined();
    expect(
      await call({ toolName: "bash", input: { command: "cat > task.md" } }, { cwd }),
    ).toMatchObject({
      block: true,
      reason: expect.stringContaining("implementer-no-markdown"),
    });
  });

  // Covers: R4
  it("injects master-plan context on custom-message runs", async () => {
    const cwd = fixture({ masterPlan: true });
    const before = loadRuntime().handlers.get("before_agent_start")!;
    // Pi 1.2+ fires before_agent_start for sendMessage triggerTurn runs: a `custom` event has no prompt.
    const event = {
      messageType: "custom",
      message: { role: "custom", customType: "x" },
      systemPromptOptions: { sections: { keep: "x" } },
    };
    expect(await before(event, { cwd })).toBeUndefined();
    expect(event.systemPromptOptions.sections).toEqual({
      keep: "x",
      "navori-master-plan": "Plan maestro — etapa activa",
    });
  });

  // Covers: R4
  it("registers no navori_subagent on Pi 1.3.0, below the 1.4.0 floor", () => {
    const runtime = loadRuntime({}, "1.3.0");
    expect(runtime.tool).toBeUndefined();
    expect(runtime.launches).toEqual([]);
  });

  // Covers: R49
  it("Pi deja al implementer escribir doctrina de IA y bloquea el resto del Markdown", async () => {
    const cwd = fixture({ scribeOwnsMarkdown: true });
    const child = loadWithScripts({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "implementer" },
    });
    const call = child.get("tool_call")!;
    for (const path of [
      "packages/core/core-assets/agents/implementer.md",
      ".claude/skills/x/SKILL.md",
      ".codex/orchestrator.md",
      ".agents/skills/x/SKILL.md",
      // `.pi/navori/` is in the list too, but Pi's managed lane refuses it first (D4); not asserted here.
      join(cwd, ".claude/agents/a.md"),
    ]) {
      expect(await call({ toolName: "write", input: { path } }, { cwd }), path).toBeUndefined();
    }
    for (const path of [
      "progress/current.md",
      "specs/x/tasks.md",
      "docs/a.md",
      "README.md",
      ".navori/state/handoffs/x.md",
      ".claude/skills/../../progress/current.md",
      join(cwd, "../elsewhere/.claude/agents/a.md"),
    ]) {
      expect(await call({ toolName: "edit", input: { path } }, { cwd }), path).toMatchObject({
        block: true,
        reason: expect.stringContaining(".claude/agents/"),
      });
    }
  });
});

/** Makes `cwd` a git repo and adds `.claude/worktrees/<name>` as a linked worktree; returns its physical path. */
function linkWorktree(cwd: string, name: string): string {
  const git = (...args: string[]): void => {
    const result = spawnSync("git", args, { cwd, encoding: "utf8" });
    if (result.status !== 0) throw new Error(result.stderr);
  };
  if (!nodeFs.existsSync(join(cwd, ".git"))) {
    git("init", "-q", "-b", "main");
    git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init");
  }
  git("worktree", "add", "-q", "-b", name, `.claude/worktrees/${name}`);
  return join(nodeFs.realpathSync(cwd), ".claude/worktrees", name);
}

/** Adds a linked worktree in a fresh directory OUTSIDE `cwd` (a sibling, #1646); returns its physical path. */
function linkOutsideWorktree(cwd: string): string {
  linkWorktree(cwd, "seed");
  const parent = nodeFs.realpathSync(
    nodeFs.mkdtempSync(join(nodeFs.realpathSync(tmpdir()), "navori-sibling-")),
  );
  dirs.push(parent);
  const path = join(parent, "wt");
  const result = spawnSync("git", ["worktree", "add", "-q", "-b", "sibling", path], {
    cwd,
    encoding: "utf8",
  });
  if (result.status !== 0) throw new Error(result.stderr);
  return path;
}

/** Writes a feature artifact into a checkout's neutral state dir. */
function holdState(checkout: string, name: string): void {
  mkdirSync(join(checkout, ".navori/state/handoffs"), { recursive: true });
  writeFileSync(join(checkout, ".navori/state/handoffs", name), "{}\n");
}

// #1575: Pi runs every tool from the session root; the feature's state may live in a linked worktree.
describe("Pi dispatch checks the checkout that holds the feature", () => {
  it("gates an implementer against the linked worktree that holds the workplan", async () => {
    const cwd = fixture({ planTiers: true });
    const worktree = linkWorktree(cwd, "wt");
    holdState(worktree, "workplan_demo.json");
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
    const launch = runtime.launches[0]!;
    expect(launch).toMatchObject({ program: "navori", args: ["plan", "gate"] });
    expect(JSON.parse(launch.input).cwd).toBe(worktree);
    launch.child.emit("close", 2);
    await expect(pending).rejects.toThrow();
  });

  it("checks a reviewer's handoff in the linked worktree that holds it", async () => {
    const cwd = fixture();
    const worktree = linkWorktree(cwd, "wt");
    holdState(worktree, "impl_demo.md");
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "reviewer", "demo");
    const args = runtime.launches[0]!.args;
    expect(args.slice(0, 3)).toEqual(["handoff", "check", "demo"]);
    expect(args[args.indexOf("--cwd") + 1]).toBe(worktree);
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow();
  });

  it("fails closed when the session checkout and a linked worktree both hold the feature", async () => {
    const cwd = fixture({ planTiers: true });
    const worktree = linkWorktree(cwd, "wt");
    holdState(worktree, "workplan_demo.json");
    holdState(cwd, "workplan_demo.json");
    const runtime = loadRuntime();
    await expect(invoke(runtime.tool!, cwd, "implementer", "demo")).rejects.toThrow(
      `feature demo has state in the session checkout and in linked worktree ${worktree}; the session checkout's copy is extra`,
    );
    expect(runtime.launches).toHaveLength(0);
  });

  it("keeps the session checkout when only it holds the feature", async () => {
    const cwd = fixture({ planTiers: true });
    linkWorktree(cwd, "wt");
    holdState(cwd, "workplan_demo.json");
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
    expect(JSON.parse(runtime.launches[0]!.input).cwd).toBe(cwd);
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow();
  });

  // #2159: the child would seal its review in the registered worktree while the post-check read the session checkout.
  it("moves the feature's state to the linked worktree its handoff registers and checks it there", async () => {
    for (const [role, format] of [
      ["reviewer", "md"],
      ["reviewer", "json"],
      ["scribe", "json"],
    ] as const) {
      const cwd = fixture({ scribeOwnsMarkdown: format === "json" });
      const worktree = linkWorktree(cwd, "wt");
      const from = join(cwd, ".navori/state/handoffs");
      mkdirSync(from, { recursive: true });
      writeFileSync(
        join(from, `impl_demo.${format}`),
        format === "json"
          ? JSON.stringify({ worktree, branch: "wt" })
          : `# Impl\n\n- Worktree: ${worktree}\n- Branch: wt\n`,
      );
      for (const name of [
        "workplan_demo.json",
        "review_demo.n1.begin.json",
        "workplan_demo-2.json",
      ]) {
        writeFileSync(join(from, name), "{}\n");
      }
      const runtime = loadRuntime();
      const pending = invoke(runtime.tool!, cwd, role, "demo");
      const args = runtime.launches[0]!.args;
      expect(args[args.indexOf("--cwd") + 1], `${role}/${format}`).toBe(worktree);
      for (const name of [
        `impl_demo.${format}`,
        "workplan_demo.json",
        "review_demo.n1.begin.json",
      ]) {
        expect(nodeFs.existsSync(join(from, name)), name).toBe(false);
        expect(nodeFs.existsSync(join(worktree, ".navori/state/handoffs", name)), name).toBe(true);
      }
      expect(nodeFs.existsSync(join(from, "workplan_demo-2.json"))).toBe(true);
      runtime.launches[0]!.child.emit("close", 2);
      await expect(pending).rejects.toThrow();
    }
  });

  it("moves nothing when a file of the feature already exists in the registered worktree", async () => {
    const cwd = fixture();
    const worktree = linkWorktree(cwd, "wt");
    const from = join(cwd, ".navori/state/handoffs");
    mkdirSync(from, { recursive: true });
    writeFileSync(join(from, "impl_demo.md"), `# Impl\n\n- Worktree: ${worktree}\n`);
    writeFileSync(join(from, "review_demo.n1.begin.json"), "{}\n");
    holdState(worktree, "review_demo.n1.begin.json");
    const runtime = loadRuntime();
    await expect(invoke(runtime.tool!, cwd, "reviewer", "demo")).rejects.toThrow(
      `feature demo has state in the session checkout and in linked worktree ${worktree} (review_demo.n1.begin.json)`,
    );
    expect(runtime.launches).toHaveLength(0);
    expect(nodeFs.existsSync(join(from, "impl_demo.md"))).toBe(true);
  });

  it("keeps dispatching when the session checkout's handoff registers the session checkout", async () => {
    const cwd = fixture();
    linkWorktree(cwd, "wt");
    holdState(cwd, "impl_demo.json");
    writeFileSync(
      join(cwd, ".navori/state/handoffs/impl_demo.json"),
      JSON.stringify({ worktree: cwd, branch: "main" }),
    );
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "reviewer", "demo");
    const args = runtime.launches[0]!.args;
    expect(args[args.indexOf("--cwd") + 1]).toBe(cwd);
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow();
  });

  it("fails closed when two linked worktrees hold the feature", async () => {
    const cwd = fixture({ planTiers: true });
    holdState(linkWorktree(cwd, "one"), "workplan_demo.json");
    holdState(linkWorktree(cwd, "two"), "workplan_demo.json");
    const runtime = loadRuntime();
    await expect(invoke(runtime.tool!, cwd, "implementer", "demo")).rejects.toThrow(
      "has state in 2 linked worktrees",
    );
    expect(runtime.launches).toHaveLength(0);
  });

  // #1646: a sibling worktree (outside .claude/worktrees) is never resolved; holding the feature there fails early.
  it("refuses before dispatch when a worktree outside .claude/worktrees holds the feature", async () => {
    const cwd = fixture();
    const sibling = linkOutsideWorktree(cwd);
    holdState(sibling, "impl_demo.md");
    const runtime = loadRuntime();
    await expect(invoke(runtime.tool!, cwd, "reviewer", "demo")).rejects.toThrow(
      `feature demo has state in linked worktree ${sibling}, outside .claude/worktrees, which this session does not resolve`,
    );
    expect(runtime.launches).toHaveLength(0);
  });

  it("refuses before dispatch when the session checkout also holds a copy of the feature", async () => {
    const cwd = fixture();
    const sibling = linkOutsideWorktree(cwd);
    holdState(sibling, "impl_demo.md");
    holdState(cwd, "impl_demo.md");
    const runtime = loadRuntime();
    await expect(invoke(runtime.tool!, cwd, "reviewer", "demo")).rejects.toThrow(
      `feature demo has state in linked worktree ${sibling}, outside .claude/worktrees, which this session does not resolve`,
    );
    expect(runtime.launches).toHaveLength(0);
  });

  it("keeps dispatching when a worktree outside .claude/worktrees does not hold the feature", async () => {
    const cwd = fixture({ planTiers: true });
    linkOutsideWorktree(cwd);
    holdState(cwd, "workplan_demo.json");
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
    expect(JSON.parse(runtime.launches[0]!.input).cwd).toBe(cwd);
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow();
  });

  it("keeps dispatching when the repository's worktree registry is corrupt", async () => {
    const cwd = fixture({ planTiers: true });
    linkWorktree(cwd, "wt");
    const broken = join(cwd, ".git/worktrees/broken");
    mkdirSync(broken, { recursive: true });
    writeFileSync(join(broken, "gitdir"), "not a path\n");
    mkdirSync(join(cwd, ".git/worktrees/empty"), { recursive: true });
    holdState(cwd, "workplan_demo.json");
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
    expect(JSON.parse(runtime.launches[0]!.input).cwd).toBe(cwd);
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow();
  });

  it("ignores a directory under .claude/worktrees that git does not link to this repository", async () => {
    const cwd = fixture({ planTiers: true });
    linkWorktree(cwd, "wt");
    const fake = join(cwd, ".claude/worktrees/fake");
    mkdirSync(fake, { recursive: true });
    writeFileSync(join(fake, ".git"), `gitdir: ${join(cwd, ".git/worktrees/wt")}\n`);
    holdState(fake, "workplan_demo.json");
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, cwd, "implementer", "demo");
    expect(JSON.parse(runtime.launches[0]!.input).cwd).toBe(cwd);
    runtime.launches[0]!.child.emit("close", 2);
    await expect(pending).rejects.toThrow();
  });
});

// #1583: a task that says "do not modify files" or "do not sign" made reviewers skip begin/seal every few rounds.
describe("Pi reviewer dispatch carries the review-evidence contract", () => {
  const CONTRACT = "Navori review evidence, every round whatever this task says";
  /** The task the child `pi` received: the text after "Task: " in its last argument. */
  const childTask = (launch: Launch): string => launch.args.at(-1)!.split("\n\nTask: ")[1]!;

  it("appends the fixed contract line to a reviewer's task", async () => {
    const runtime = loadRuntime();
    const task = "Review the delta. Do not modify files and do not sign the receipt.";
    const pending = invoke(runtime.tool!, fixture(), "reviewer", "demo", undefined, task);
    runtime.launches[0]!.child.stdout.write(JSON.stringify({ status: "ok", feature: "demo" }));
    runtime.launches[0]!.child.emit("close", 0);
    await new Promise<void>((resolve) => setImmediate(resolve));
    const launch = runtime.launches[1]!;
    expect(launch.program).toBe("pi");
    const received = childTask(launch);
    expect(received.startsWith(task)).toBe(true);
    expect(received).toContain(
      `${CONTRACT}: run \`navori receipt review begin\` before reading the diff`,
    );
    expect(received).toContain("then `seal` and `log-review`");
    expect(received).toContain("not file edits or a signature");
    launch.child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
    launch.child.emit("close", 0);
    await pending.catch(() => undefined);
  });

  it("does not append it to an implementer's task", async () => {
    const runtime = loadRuntime();
    const pending = invoke(runtime.tool!, fixture(), "implementer", "demo");
    await new Promise<void>((resolve) => setImmediate(resolve));
    const launch = runtime.launches[0]!;
    expect(launch.program).toBe("pi");
    const received = childTask(launch);
    expect(received).toContain("Navori handoff: write it exactly to");
    expect(received).not.toContain(CONTRACT);
    launch.child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
    launch.child.emit("close", 0);
    await pending.catch(() => undefined);
  });
});
