import { mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { EventEmitter } from "node:events";
import { stripTypeScriptTypes } from "node:module";
import { PassThrough } from "node:stream";
import { runInNewContext } from "node:vm";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PINNED_PI_VERSION } from "./fixtures/pinned-pi-version.ts";
import { renderWithRust } from "../../../__tests__/helpers/rust-bin.ts";
import { minimalConfig, renderInto } from "../../../__tests__/helpers/rust-render.ts";
import { renderedPiExtension } from "./helpers/pi-extension.ts";
import { piSkipped, piWritten } from "./helpers/pi-run.ts";

interface ChildStub extends EventEmitter {
  pid: number;
  stdin: PassThrough;
  stdout: PassThrough;
  stderr: PassThrough;
  kill: ReturnType<typeof vi.fn>;
}

interface SubagentTool {
  execute: (
    id: string,
    params: { role: "scout" | "implementer" | "reviewer"; task: string; feature?: string },
    signal: AbortSignal,
    onUpdate: () => void,
    context: {
      cwd: string;
      isProjectTrusted: () => boolean;
      model?: { provider: string; id: string };
    },
  ) => Promise<{
    content: Array<{ type: string; text: string }>;
    details: { role: string; truncated: boolean };
  }>;
}

function childStub(): ChildStub {
  return Object.assign(new EventEmitter(), {
    pid: 123,
    stdin: new PassThrough(),
    stdout: new PassThrough(),
    stderr: new PassThrough(),
    kill: vi.fn(),
  });
}

function loadRuntime(depth?: string): {
  tool: SubagentTool | undefined;
  calls: Array<{ args: string[]; child: ChildStub }>;
} {
  const calls: Array<{ args: string[]; child: ChildStub }> = [];
  let tool: SubagentTool | undefined;
  const spawn = vi.fn((program: string, args: string[]) => {
    const child = childStub();
    if (program === "navori") {
      child.stdout.write(JSON.stringify({ status: "ok", feature: "pi_engine" }));
      setImmediate(() => child.emit("close", 0));
      return child;
    }
    calls.push({ args, child });
    return child;
  });
  const schemaType = (): object => ({});
  const Type = Object.fromEntries(
    ["Object", "Union", "Literal", "String", "Optional", "Unsafe"].map((name) => [
      name,
      schemaType,
    ]),
  );
  const modules: Record<string, unknown> = {
    "node:child_process": { spawn },
    "node:fs": { existsSync, readFileSync, statSync },
    "node:path": { join },
    "node:url": { fileURLToPath: (url: string | URL): string => new URL(url).pathname },
    "@earendil-works/pi-ai": { Type },
    "@earendil-works/pi-coding-agent": {
      VERSION: PINNED_PI_VERSION,
      defineTool: (value: unknown): unknown => value,
    },
  };
  const exports: Record<string, unknown> = {};
  const compiled = stripTypeScriptTypes(renderedPiExtension())
    .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
    .replace("export default function", "exports.default = function");
  runInNewContext(compiled, {
    exports,
    require: (id: string): unknown => {
      if (!Object.hasOwn(modules, id)) throw new Error(`Unexpected extension import: ${id}`);
      return modules[id];
    },
    process: {
      env: depth ? { NAVORI_PI_CHILD_DEPTH: depth } : {},
      platform: "win32",
      versions: { node: "22.19.0" },
      stderr: { write: () => true },
    },
    Buffer,
    setTimeout,
    clearTimeout,
  });
  const factory = exports.default;
  if (typeof factory !== "function") throw new Error("Pi extension did not export a factory");
  factory({
    on: (): (() => void) => () => {},
    registerTool: (value: SubagentTool): void => {
      tool = value;
    },
  });
  return { tool, calls };
}

function execute(
  tool: SubagentTool,
  cwd: string,
  role: "scout" | "implementer" | "reviewer",
  signal = new AbortController().signal,
): ReturnType<SubagentTool["execute"]> {
  return tool.execute(
    "call-1",
    {
      role,
      task: "Check one scoped behavior",
      ...(role === "reviewer" ? { feature: "pi_engine" } : {}),
    },
    signal,
    () => {},
    { cwd, isProjectTrusted: () => true, model: { provider: "openai-codex", id: "gpt-parent" } },
  );
}

function settle(child: ChildStub, answer = "done"): void {
  child.stdout.write(
    `${JSON.stringify({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text: answer }] } })}\n`,
  );
  child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
  child.emit("close", 0);
}

const dirs: string[] = [];
/** A secret-shaped token the extension must hide from a child's stderr tail. */
const FAKE_TOKEN = "sk-abcdefghijklmnopqrstuvwxyz";
function freshDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "navori-pi-subagent-"));
  dirs.push(dir);
  return dir;
}
const config = minimalConfig({
  name: "pi-roles",
  engines: ["pi"],
  qualityGate: { fast: "bun test", full: "bun test" },
  models: { scout: "haiku", piMap: { haiku: "openai-codex/gpt-5" } },
});

afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("Pi subagent resources", () => {
  // Covers: R32
  it("ignores codexMap: a Pi role without a piMap entry inherits the parent model", () => {
    const dir = freshDir();
    const family = { ...config, models: { scout: "haiku", codexMap: { haiku: "luna" } } };
    renderInto(dir, family);
    const scout = readFileSync(join(dir, ".pi/agents/scout.md"), "utf8");
    expect(scout).not.toContain("model:");
  });

  // Covers: R2, R8
  it("renders owned roles with descriptions, instructions, concrete model and explicit tools", () => {
    const dir = freshDir();
    renderInto(dir, config);
    const scout = readFileSync(join(dir, ".pi/agents/scout.md"), "utf8");
    expect(scout).toMatch(/^---\n# navori:managed-file id="pi-agent-scout" hash="[0-9a-f]{64}"\n/);
    expect(scout).toContain('model: "openai-codex/gpt-5"');
    expect(scout).toContain('tools: ["read","grep","find","ls","write"]');
    expect(scout).toContain("Read-only reconnaissance");
    expect(scout).toContain("# Scout Agent");
    const implementer = readFileSync(join(dir, ".pi/agents/implementer.md"), "utf8");
    expect(implementer).toContain('tools: ["read","grep","find","ls","bash","edit","write"]');
    const reviewer = readFileSync(join(dir, ".pi/agents/reviewer.md"), "utf8");
    expect(reviewer).not.toContain('"edit"');
  });

  // Covers: R2, R8
  it("keeps an edited role file and validates extension ownership and policy", () => {
    const dir = freshDir();
    renderInto(dir, config);
    const path = join(dir, ".pi/agents/scout.md");
    const edited = readFileSync(path, "utf8") + "local edit\n";
    writeFileSync(path, edited);
    const result = renderWithRust(dir);
    expect(piSkipped(result)).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          path: ".pi/agents/scout.md",
          reason: "Pi resource ownership mismatch; preserved user file.",
        }),
      ]),
    );
    expect(readFileSync(path, "utf8")).toBe(edited);
    const extension = readFileSync(join(dir, ".pi/extensions/navori.ts"), "utf8");
    expect(extension).toMatch(/^\/\/ navori:managed-file id="pi-extension" hash="[0-9a-f]{64}"\n/);
    expect(extension).toContain('args.push("--no-tools")');
    expect(extension).toContain('args.push("--tools", role.tools.join(","))');
    expect(extension).toContain("const MAX_CHILDREN = 3");
    expect(extension).toContain("const ROLE_TIMEOUT_MS: Record<Role, number> =");
    expect(extension).toContain("const GRACE_MS = 5_000");
    expect(extension).toContain("if (process.env.NAVORI_PI_CHILD_DEPTH) return");
    expect(extension).not.toContain("/Users/ulisescm/");
  });

  // Covers: R2, R8
  it("does not publish a new generation when one role collides", () => {
    const dir = freshDir();
    renderInto(dir, config);
    const path = join(dir, ".pi/agents/scout.md");
    const manifestPath = join(dir, ".pi/navori.json");
    const previousManifest = readFileSync(manifestPath, "utf8");
    writeFileSync(path, readFileSync(path, "utf8") + "user note\n");
    const result = renderInto(dir, { ...config, harness: { scout: false } });
    // AGENTS.md is the shared marker lane, outside the vetoed whole-file generation (#1512).
    expect(piWritten(result.run).filter((w) => w.path.startsWith(".pi/"))).toEqual([]);
    expect(result.warnings).toContain(
      "Pi generation was not committed because at least one owned destination collides or was edited.",
    );
    expect(readFileSync(manifestPath, "utf8")).toBe(previousManifest);
  });
});

describe("Pi extension executable policy", () => {
  // Covers: R2, R8, R9
  it("passes role instructions, model and exact tools to Pi, then returns a settled result", async () => {
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    expect(runtime.tool).toBeDefined();
    const result = execute(runtime.tool!, dir, "scout");
    expect(runtime.calls).toHaveLength(1);
    const { args, child } = runtime.calls[0]!;
    expect(args).toContain("--approve");
    expect(args).toContain("--mode");
    expect(args).toContain("json");
    expect(args).toContain("--no-session");
    expect(args.slice(args.indexOf("--model"), args.indexOf("--model") + 2)).toEqual([
      "--model",
      "openai-codex/gpt-5",
    ]);
    expect(args.slice(args.indexOf("--tools"), args.indexOf("--tools") + 2)).toEqual([
      "--tools",
      "read,grep,find,ls,write",
    ]);
    expect(args.at(-1)).toContain("# Scout Agent");
    expect(args.at(-1)).toContain("this run is stopped after 10 min");
    expect(args.at(-1)).toContain("Task: Check one scoped behavior");
    settle(child, "scout answer");
    await expect(result).resolves.toMatchObject({
      content: [{ type: "text", text: "scout answer" }],
      details: { role: "scout", truncated: false },
    });
  });

  // Covers: R2, R8
  it("fails closed when role tools are widened, unknown, or missing; empty uses --no-tools", async () => {
    const dir = freshDir();
    renderInto(dir, config);
    const path = join(dir, ".pi/agents/scout.md");
    const original = readFileSync(path, "utf8");
    const runtime = loadRuntime();
    expect(runtime.tool).toBeDefined();
    for (const invalid of ['["read","bash"]', '["read","unknown"]']) {
      writeFileSync(
        path,
        original.replace('tools: ["read","grep","find","ls","write"]', `tools: ${invalid}`),
      );
      await expect(execute(runtime.tool!, dir, "scout")).rejects.toThrow(
        "Unknown or missing Pi role tool mapping",
      );
    }
    writeFileSync(path, original.replace('tools: ["read","grep","find","ls","write"]\n', ""));
    await expect(execute(runtime.tool!, dir, "scout")).rejects.toThrow(
      "Unknown or missing Pi role tool mapping",
    );
    expect(runtime.calls).toHaveLength(0);
    writeFileSync(
      path,
      original.replace('tools: ["read","grep","find","ls","write"]', "tools: []"),
    );
    const pending = execute(runtime.tool!, dir, "scout");
    expect(runtime.calls[0]!.args).toContain("--no-tools");
    expect(runtime.calls[0]!.args).not.toContain("--tools");
    settle(runtime.calls[0]!.child);
    await expect(pending).resolves.toMatchObject({ details: { role: "scout" } });
  });

  // Covers: R8
  it("limits concurrency and removes recursive registration in a child", async () => {
    expect(loadRuntime("1").tool).toBeUndefined();
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    const pending = Array.from({ length: 3 }, () => execute(runtime.tool!, dir, "reviewer"));
    await expect(execute(runtime.tool!, dir, "reviewer")).rejects.toThrow(
      "concurrency limit reached",
    );
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(runtime.calls).toHaveLength(3);
    for (const call of runtime.calls) settle(call.child);
    await Promise.all(pending);
    const resumed = execute(runtime.tool!, dir, "reviewer");
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(runtime.calls).toHaveLength(4);
    settle(runtime.calls[3]!.child);
    await expect(resumed).resolves.toMatchObject({ details: { role: "reviewer" } });
  });

  // Covers: R8, R9
  it("terminates on abort and escalates after five seconds without orphaning a timer", async () => {
    vi.useFakeTimers();
    try {
      const dir = freshDir();
      renderInto(dir, config);
      const runtime = loadRuntime();
      const controller = new AbortController();
      const pending = execute(runtime.tool!, dir, "scout", controller.signal);
      const child = runtime.calls[0]!.child;
      controller.abort();
      expect(child.kill).toHaveBeenCalledWith("SIGTERM");
      await vi.advanceTimersByTimeAsync(4_999);
      expect(child.kill).not.toHaveBeenCalledWith("SIGKILL");
      await vi.advanceTimersByTimeAsync(1);
      expect(child.kill).toHaveBeenCalledWith("SIGKILL");
      child.emit("close", null);
      await expect(pending).resolves.toMatchObject({
        isError: true,
        content: [{ text: expect.stringContaining("Pi child cancelled by the parent") }],
        details: { outcome: "failed" },
      });
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  // Covers: R8, R9
  it("times out after ten minutes and rejects malformed or unsettled JSONL", async () => {
    vi.useFakeTimers();
    try {
      const dir = freshDir();
      renderInto(dir, config);
      const runtime = loadRuntime();
      const pending = execute(runtime.tool!, dir, "scout");
      const child = runtime.calls[0]!.child;
      await vi.advanceTimersByTimeAsync(600_000);
      expect(child.kill).toHaveBeenCalledWith("SIGTERM");
      // #1498: the role deadline names itself and keeps the child's redacted stderr tail.
      child.stderr.write(`provider stalled token=${FAKE_TOKEN}\n`);
      child.emit("close", null);
      const timedOut = await pending;
      expect(timedOut).toMatchObject({
        isError: true,
        content: [
          { text: expect.stringContaining("Pi child timed out after 10 min (scout role timeout)") },
        ],
        details: {
          outcome: "failed",
          failure: expect.stringContaining("Child stderr (tail, redacted):"),
        },
      });
      expect(JSON.stringify(timedOut)).not.toContain(FAKE_TOKEN);
      // The SIGKILL escalation outlives the leader's close, then releases itself.
      await vi.advanceTimersByTimeAsync(5_000);
      expect(vi.getTimerCount()).toBe(0);
      const malformed = execute(runtime.tool!, dir, "scout");
      runtime.calls[1]!.child.stdout.write("not JSON\n");
      runtime.calls[1]!.child.emit("close", 0);
      await expect(malformed).resolves.toMatchObject({
        isError: true,
        content: [{ text: expect.stringContaining("Invalid Pi child JSONL event") }],
        details: { outcome: "failed" },
      });
      const unsettled = execute(runtime.tool!, dir, "scout");
      runtime.calls[2]!.child.stdout.write(
        `${JSON.stringify({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text: "answer" }] } })}\n`,
      );
      runtime.calls[2]!.child.emit("close", 0);
      await expect(unsettled).resolves.toMatchObject({
        isError: true,
        content: [{ text: expect.stringContaining("before agent_settled") }],
        details: { outcome: "failed" },
      });
    } finally {
      vi.useRealTimers();
    }
  });

  // Covers: R4, R8, R9
  it("bounds a settled assistant result and rejects oversized child records", async () => {
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    const truncated = execute(runtime.tool!, dir, "scout");
    settle(runtime.calls[0]!.child, "x".repeat(70_000));
    const result = await truncated;
    expect(result.content[0]!.text).toHaveLength(65_536);
    expect(result.details.truncated).toBe(true);
    const oversized = execute(runtime.tool!, dir, "scout");
    runtime.calls[1]!.child.stdout.write("x".repeat(8 * 1024 * 1024));
    expect(runtime.calls[1]!.child.kill).not.toHaveBeenCalled();
    runtime.calls[1]!.child.stdout.write("x");
    expect(runtime.calls[1]!.child.kill).toHaveBeenCalledWith("SIGTERM");
    runtime.calls[1]!.child.emit("close", null);
    await expect(oversized).resolves.toMatchObject({
      isError: true,
      content: [{ text: expect.stringContaining("exceeded output limit") }],
      details: { outcome: "failed" },
    });
  });

  // Covers: R4
  it("rejects a single oversized raw-byte record before buffering it", async () => {
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    const pending = execute(runtime.tool!, dir, "scout");
    const child = runtime.calls[0]!.child;
    child.stdout.write(Buffer.from("é".repeat(4 * 1024 * 1024 + 1)));
    expect(child.kill).toHaveBeenCalledWith("SIGTERM");
    child.emit("close", 0);
    await expect(pending).resolves.toMatchObject({
      isError: true,
      content: [{ text: expect.stringContaining("exceeded output limit: event record") }],
      details: { outcome: "failed" },
    });
  });

  // Covers: R4
  it("bounds joined blocks and resets truncation for a newer snapshot", async () => {
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    const pending = execute(runtime.tool!, dir, "scout");
    const child = runtime.calls[0]!.child;
    child.stdout.write(
      `${JSON.stringify({
        type: "message_end",
        message: {
          role: "assistant",
          content: [
            { type: "text", text: "x".repeat(65_535) },
            { type: "text", text: "é" },
          ],
        },
      })}\n`,
    );
    child.stdout.write('{"type":"agent_settled"}\n');
    child.emit("close", 0);
    await expect(pending).resolves.toMatchObject({
      content: [{ text: "x".repeat(65_535) + "\n" }],
      details: { truncated: true },
    });
    const latest = execute(runtime.tool!, dir, "scout");
    const next = runtime.calls[1]!.child;
    next.stdout.write(
      `${JSON.stringify({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text: "x".repeat(70_000) }] } })}\n`,
    );
    settle(next, "short snapshot");
    await expect(latest).resolves.toMatchObject({
      content: [{ text: "short snapshot" }],
      details: { truncated: false },
    });
  });

  // Covers: R4
  it("accepts large cumulative output without retaining deltas or tool events", async () => {
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    const pending = execute(runtime.tool!, dir, "scout");
    const child = runtime.calls[0]!.child;
    for (let index = 0; index < 20; index++) {
      child.stdout.write(`${JSON.stringify({ type: "tool_result", text: "x".repeat(20_000) })}\n`);
      child.stdout.write(`${JSON.stringify({ type: "message_update", text: "ignored" })}\n`);
    }
    settle(child, "final answer");
    await expect(pending).resolves.toMatchObject({
      content: [{ text: "final answer" }],
      details: { truncated: false },
    });
  });

  // Covers: R4
  it("preserves UTF8 across every byte split and joins only the latest snapshot text blocks", async () => {
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    const pending = execute(runtime.tool!, dir, "scout");
    const child = runtime.calls[0]!.child;
    child.stdout.write(
      `${JSON.stringify({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text: "old" }] } })}\n`,
    );
    const output = Buffer.from(
      `${JSON.stringify({
        type: "message_end",
        message: {
          role: "assistant",
          content: [
            { type: "text", text: "México 🌮" },
            { type: "toolCall", text: "ignored" },
            { type: "text", text: "你好" },
          ],
        },
      })}\r\n${JSON.stringify({ type: "message_update", text: "ignored" })}\r\n${JSON.stringify({ type: "agent_settled" })}`,
    );
    for (const byte of output) child.stdout.write(Buffer.from([byte]));
    child.emit("close", 0);
    await expect(pending).resolves.toMatchObject({
      content: [{ text: "México 🌮\n你好" }],
      details: { truncated: false },
    });
  });

  // Covers: R4
  it.each([
    [
      "malformed after settled",
      '{"type":"agent_settled"}\nnot JSON\n',
      0,
      "Invalid Pi child JSONL",
    ],
    ["truncated EOF", '{"type":"agent_settled"}\n{"type":', 0, "Invalid Pi child JSONL"],
    ["unsettled EOF", '{"type":"message_update"}\n', 0, "before agent_settled"],
    ["nonzero exit", '{"type":"agent_settled"}\n', 1, "Pi child exited 1"],
    ["aborted settlement", '{"type":"agent_settled","aborted":true}\n', 0, "agent_settled aborted"],
    [
      "bare CR is not a delimiter",
      '{"type":"message_update"}\r{"type":"agent_settled"}\n',
      0,
      "Invalid Pi child JSONL",
    ],
  ])("rejects %s", async (_name: string, output: string, code: number, error: string) => {
    const dir = freshDir();
    renderInto(dir, config);
    const runtime = loadRuntime();
    const pending = execute(runtime.tool!, dir, "scout");
    const child = runtime.calls[0]!.child;
    child.stdout.write(output);
    child.emit("close", code);
    await expect(pending).resolves.toMatchObject({
      isError: true,
      content: [{ text: expect.stringContaining(error) }],
      details: { outcome: "failed" },
    });
  });

  // Covers: R4
  it.each([
    ["x".repeat(65_536), "x".repeat(65_536), false],
    ["é".repeat(32_768), "é".repeat(32_768), false],
    ["x".repeat(65_535) + "🌮", "x".repeat(65_535), true],
    ["x".repeat(65_534) + "🌮", "x".repeat(65_534), true],
    ["x".repeat(65_533) + "🌮", "x".repeat(65_533), true],
    ["🌮".repeat(16_385), "🌮".repeat(16_384), true],
  ])(
    "reports byte-accurate truncation (case %#)",
    async (answer: string, expected: string, truncated: boolean) => {
      const dir = freshDir();
      renderInto(dir, config);
      const runtime = loadRuntime();
      const pending = execute(runtime.tool!, dir, "scout");
      settle(runtime.calls[0]!.child, answer);
      await expect(pending).resolves.toMatchObject({
        content: [{ text: expected }],
        details: { truncated },
      });
    },
  );
});

interface Outcome {
  isError?: boolean;
  content: Array<{ type: string; text: string }>;
  details: Record<string, unknown>;
}

describe("Pi child failure diagnostics", () => {
  /** Runs one scout whose child writes `events` (JSONL) and `stderr`, then closes with `code`. */
  async function runScout(
    events: unknown[],
    { stderr = "", code = 0, model }: { stderr?: string; code?: number; model?: string } = {},
  ): Promise<Outcome> {
    const dir = freshDir();
    renderInto(
      dir,
      model ? { ...config, models: { scout: "haiku", piMap: { haiku: model } } } : config,
    );
    const runtime = loadRuntime();
    const pending = execute(runtime.tool!, dir, "scout");
    const { child } = runtime.calls[0]!;
    if (stderr) child.stderr.write(stderr);
    for (const event of events) child.stdout.write(`${JSON.stringify(event)}\n`);
    child.emit("close", code);
    return (await pending) as unknown as Outcome;
  }
  const assistant = (extra: Record<string, unknown>, text?: string): unknown => ({
    type: "message_end",
    message: {
      role: "assistant",
      content: text === undefined ? [] : [{ type: "text", text }],
      ...extra,
    },
  });
  const settled = { type: "agent_settled" };

  // Covers: R7
  it("fails an exit-0 child whose last assistant turn ended in stopReason error", async () => {
    const result = await runScout(
      [assistant({ stopReason: "error", errorMessage: "invalid_grant: refresh failed" }), settled],
      { stderr: "provider said invalid_grant\n" },
    );
    expect(result.isError).toBe(true);
    const text = result.content[0]!.text;
    expect(text).toContain("stopReason error");
    expect(text).toContain("invalid_grant: refresh failed");
    expect(text).toContain("Child stderr (tail, redacted):\nprovider said invalid_grant");
    expect(result.details).toMatchObject({
      outcome: "failed",
      childStop: { stopReason: "error", errorMessage: "invalid_grant: refresh failed" },
    });
    expect(String(result.details.failure)).toContain("invalid_grant");
    expect(text).not.toContain("Working without children");
  });

  // Covers: R7
  it("suggests another route only when the provider rejects the request (4xx other than 408/429)", async () => {
    const suggestion = async (stopReason: string, errorMessage: string): Promise<boolean> => {
      const result = await runScout([assistant({ stopReason, errorMessage }), settled]);
      expect(result.isError).toBe(true);
      return result.content[0]!.text.includes("Working without children");
    };
    expect(await suggestion("error", '400 {"type":"error"}')).toBe(true);
    expect(await suggestion("error", "403 forbidden")).toBe(true);
    expect(await suggestion("error", "429 rate limited")).toBe(false);
    expect(await suggestion("error", "408 request timeout")).toBe(false);
    expect(await suggestion("error", "529 overloaded")).toBe(false);
    expect(await suggestion("aborted", "400 aborted by user")).toBe(false);
  });

  // Covers: R7
  it("captures the stop reason even when the errored message has no content array", async () => {
    const result = await runScout([
      {
        type: "message_end",
        message: { role: "assistant", stopReason: "aborted", errorMessage: "request aborted" },
      },
      settled,
    ]);
    expect(result.isError).toBe(true);
    expect(result.content[0]!.text).toContain("stopReason aborted");
    expect(result.content[0]!.text).toContain("request aborted");
  });

  // Covers: R7
  it("does not fail on stopReason length; a later success overrides an earlier error", async () => {
    const truncated = await runScout([assistant({ stopReason: "length" }, "partial"), settled]);
    expect(truncated.isError).toBeUndefined();
    expect(truncated.content[0]!.text).toBe("partial");
    const recovered = await runScout([
      assistant({ stopReason: "error", errorMessage: "overloaded" }),
      assistant({ stopReason: "stop" }, "recovered"),
      settled,
    ]);
    expect(recovered.isError).toBeUndefined();
    expect(recovered.content[0]!.text).toBe("recovered");
  });

  // Covers: R7
  it("reports auto_retry_end.finalError when the errored message carries no text", async () => {
    const result = await runScout([
      { type: "auto_retry_end", success: false, finalError: "429 quota exhausted after 3 retries" },
      assistant({ stopReason: "error" }),
      settled,
    ]);
    expect(result.isError).toBe(true);
    expect(result.content[0]!.text).toContain("429 quota exhausted after 3 retries");
    expect(result.details).toMatchObject({
      childStop: { stopReason: "error", errorMessage: "429 quota exhausted after 3 retries" },
    });
  });

  // Covers: R7
  it("redacts secrets before slicing and bounds the stderr tail", async () => {
    const secret = "sk-abcdefghijklmnopqrstuvwxyz";
    const result = await runScout(
      [assistant({ stopReason: "error", errorMessage: `${"x".repeat(795)} ${secret}` }), settled],
      { stderr: `${"noise\n".repeat(20_000)}Authorization: Bearer abcdefgh12345678\nlast line\n` },
    );
    const text = result.content[0]!.text;
    expect(text).not.toContain("sk-");
    expect(text).not.toContain("abcdefgh12345678");
    expect(text).toContain("[redacted]");
    const tail = text.slice(text.indexOf("Child stderr (tail, redacted):\n"));
    expect(tail.endsWith("last line")).toBe(true);
    expect(tail.length).toBeLessThan(900);
  });

  // Covers: R7 (#1498): the tail reaches the parent without terminal control sequences.
  it("strips ANSI, C0/C1 control and bidi override characters from the stderr tail", async () => {
    const result = await runScout(
      [assistant({ stopReason: "error", errorMessage: "boom" }), settled],
      {
        stderr:
          "\u001b[31mred\u001b[0m bell\u0007 csi\u009b2J bidi\u202eevil\u2066x\u2069\r\nlast line\n",
      },
    );
    const text = result.content[0]!.text;
    const tail = text.slice(text.indexOf("Child stderr (tail, redacted):\n"));
    expect(tail).toContain("red bell csi2J bidievilx\nlast line");
    const unsafe = [...tail].filter((char) => {
      const code = char.charCodeAt(0);
      return (
        (code < 0x20 && char !== "\n" && char !== "\t") ||
        (code >= 0x7f && code <= 0x9f) ||
        (code >= 0x202a && code <= 0x202e) ||
        (code >= 0x2066 && code <= 0x2069)
      );
    });
    expect(unsafe).toEqual([]);
  });

  // Covers: R7
  it("names the real provider in the non-zero exit hint", async () => {
    const result = await runScout([], { code: 2, model: "anthropic/claude-sonnet-5-5" });
    expect(result.isError).toBe(true);
    expect(result.content[0]!.text).toContain("/login anthropic");
    expect(result.content[0]!.text).not.toContain("openai-codex");
  });

  // Covers: R7
  it("embeds the audit parser's redactSecrets verbatim", async () => {
    // The extension carries its own copy of the redactor: its behaviour is what the parent sees.
    const result = await runScout(
      [assistant({ stopReason: "error", errorMessage: "boom" }), settled],
      { stderr: "Bearer abcdefgh12345678 sk-abcdefghijk\nlast line\n" },
    );
    const text = result.content[0]!.text;
    expect(text).toContain("Bearer [redacted] [redacted]\nlast line");
    expect(text).not.toContain("abcdefgh12345678");
    expect(text).not.toContain("sk-abcdefghijk");
  });
});

describe("Pi child usage and identity", () => {
  type UsageTool = {
    execute: (
      ...args: unknown[]
    ) => Promise<{ isError?: boolean; details: unknown; usage?: unknown }>;
  };
  const PARENT = "0197-pi-parent";
  const usage = (input: number, output: number): Record<string, unknown> => ({
    input,
    output,
    cacheRead: 5,
    cacheWrite: 1,
    totalTokens: input + output + 6,
    cost: { input: 0.1, output: 0.2, cacheRead: 0, cacheWrite: 0, total: 0.3 },
  });
  const jsonl = (value: unknown): string => `${JSON.stringify(value)}\n`;

  // Covers: R12
  it("the extension returns the summed child usage, and none when a message lacks it", async () => {
    const roles = freshDir();
    renderInto(roles, config);
    const environments: NodeJS.ProcessEnv[] = [];
    const run = async (
      messages: unknown[],
      exitCode = 0,
      callId = "1",
    ): Promise<Awaited<ReturnType<UsageTool["execute"]>>> => {
      let tool: UsageTool | undefined;
      const spawn = (
        _program: string,
        _args: string[],
        options: { env: NodeJS.ProcessEnv },
      ): unknown => {
        environments.push(options.env);
        const child = Object.assign(new EventEmitter(), {
          pid: 1,
          stdin: new PassThrough(),
          stdout: new PassThrough(),
          stderr: new PassThrough(),
        });
        setImmediate(() => {
          for (const message of messages)
            child.stdout.write(
              jsonl({
                type: "message_end",
                message: { role: "assistant", content: [], ...(message as object) },
              }),
            );
          child.stdout.write(jsonl({ type: "agent_settled" }));
          child.emit("close", exitCode);
        });
        return child;
      };
      const exports: Record<string, unknown> = {};
      const modules: Record<string, unknown> = {
        "node:child_process": { spawn },
        "node:fs": { existsSync, readFileSync, statSync },
        "node:path": { join },
        "node:url": { fileURLToPath: (url: string | URL): string => new URL(url).pathname },
        "@earendil-works/pi-ai": { Type: new Proxy({}, { get: () => () => ({}) }) },
        "@earendil-works/pi-coding-agent": {
          VERSION: PINNED_PI_VERSION,
          defineTool: (value: unknown) => value,
        },
      };
      const code = stripTypeScriptTypes(renderedPiExtension())
        .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
        .replace("export default function", "exports.default = function");
      runInNewContext(code, {
        exports,
        require: (id: string) => modules[id],
        process: {
          env: {
            CODEX_SESSION_ID: "outer-session",
            CODEX_THREAD_ID: "outer-session",
            CLAUDE_CODE_SESSION_ID: "outer-claude",
            CLAUDE_CODE_CHILD_SESSION: "1",
          },
          platform: "win32",
          versions: { node: "22.19.0" },
          stderr: { write: () => true },
        },
        Buffer,
        setTimeout,
        clearTimeout,
      });
      (exports.default as (pi: unknown) => void)({
        on: () => {},
        registerTool: (value: UsageTool) => (tool = value),
      });
      return tool!.execute(
        callId,
        { role: "scout", task: "t" },
        new AbortController().signal,
        () => {},
        {
          cwd: roles,
          isProjectTrusted: () => true,
          model: { provider: "p", id: "m" },
          sessionManager: { getSessionId: () => PARENT },
        },
      );
    };
    const summed = await run([{ usage: usage(10, 2) }, { usage: usage(5, 1) }]);
    expect(summed.usage).toMatchObject({
      input: 15,
      output: 3,
      cacheRead: 10,
      totalTokens: 30,
      cost: { total: 0.6 },
    });
    expect(summed.details).toEqual({
      role: "scout",
      truncated: false,
      agentId: "pi-scout-1",
      parentSession: PARENT,
      outcome: "completed",
      head: null,
      worktreeTree: null,
      handoff: "none",
    });
    expect((await run([{ usage: usage(10, 2) }, {}])).usage).toBeUndefined();
    const failed = await run([], 2);
    expect(failed.isError).toBe(true);
    expect(failed.details).toEqual({
      role: "scout",
      agentId: "pi-scout-1",
      parentSession: PARENT,
      head: null,
      worktreeTree: null,
      truncated: false,
      outcome: "failed",
      failure: "Pi child exited 2 on openai-codex/gpt-5; inspect Pi auth with /login openai-codex",
      handoff: "none",
    });
    // The spawned environment and the K2 identity share one parent/invocation identity.
    const concurrent = await Promise.all([
      run([], 0, "first"),
      run([], 0, "second"),
      run([], 2, "failed"),
    ]);
    for (const [index, call] of ["first", "second", "failed"].entries()) {
      const env = environments.at(index - 3)!;
      expect(env).toMatchObject({
        NAVORI_PI_PARENT_SESSION: PARENT,
        NAVORI_PI_CHILD_ID: "pi-scout-" + call,
      });
      for (const key of [
        "CODEX_SESSION_ID",
        "CODEX_THREAD_ID",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_CHILD_SESSION",
      ])
        expect(env).not.toHaveProperty(key);
      expect(concurrent[index]!.details).toMatchObject({
        agentId: env.NAVORI_PI_CHILD_ID,
        parentSession: PARENT,
      });
    }
    const native = await run([], 2, "tool:1:native");
    expect(native.details).toMatchObject({
      outcome: "failed",
      agentId: "pi-scout-tool:1:native",
      parentSession: PARENT,
    });
  });
});
