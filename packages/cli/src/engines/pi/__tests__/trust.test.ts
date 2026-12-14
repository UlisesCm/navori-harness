import { EventEmitter } from "node:events";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { runInNewContext } from "node:vm";
import { describe, expect, it, vi } from "vitest";
import { minimalConfig, renderHarness } from "../../../__tests__/helpers/rust-render.ts";
import { PINNED_PI_VERSION } from "./fixtures/pinned-pi-version.ts";
import { renderedPiExtension } from "./helpers/pi-extension.ts";

const PI_CONFIG = minimalConfig({
  name: "pi-trust",
  engines: ["pi"],
  qualityGate: { fast: "bun test", full: "bun test" },
});
/** The extension navori-rust renders for the suite's Pi project. */
const PI_EXTENSION_SOURCE = renderedPiExtension(PI_CONFIG);

interface StubChild extends EventEmitter {
  pid: number;
  stdout: PassThrough;
  stderr: PassThrough;
  kill: ReturnType<typeof vi.fn>;
}

interface PiTool {
  execute: (
    id: string,
    params: { role: "scout"; task: string },
    signal: AbortSignal,
    onUpdate: () => void,
    ctx: { cwd: string; isProjectTrusted?: () => boolean },
  ) => Promise<{ content: Array<{ type: string; text: string }> }>;
}

/** The rendered Pi project (cached: the trust guard never writes into it). */
function project(): string {
  return renderHarness(PI_CONFIG).cwd;
}

function runtime(depth?: string): {
  tool: PiTool | undefined;
  calls: Array<{ program: string; args: string[]; child: StubChild }>;
  reads: string[];
} {
  const calls: Array<{ program: string; args: string[]; child: StubChild }> = [];
  const reads: string[] = [];
  let tool: PiTool | undefined;
  const spawn = (program: string, args: string[]): StubChild => {
    const child = Object.assign(new EventEmitter(), {
      pid: 100,
      stdout: new PassThrough(),
      stderr: new PassThrough(),
      kill: vi.fn(),
    });
    calls.push({ program, args, child });
    return child;
  };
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
  const runtimeProcess = {
    env: depth ? { NAVORI_PI_CHILD_DEPTH: depth } : {},
    platform: "win32",
    versions: { node: "22.19.0" },
    stderr: { write: () => true },
  };
  runInNewContext(compiled, {
    exports,
    require: (id: string): unknown => {
      if (id === "node:child_process") return { spawn };
      if (id === "node:fs")
        return {
          readFileSync: (path: string, encoding: BufferEncoding): string => {
            reads.push(path);
            return readFileSync(path, encoding);
          },
        };
      if (id === "node:path") return { join };
      if (id === "node:url")
        return { fileURLToPath: (url: string | URL): string => new URL(url).pathname };
      if (id === "@earendil-works/pi-ai") return { Type };
      if (id === "@earendil-works/pi-coding-agent")
        return { VERSION: PINNED_PI_VERSION, defineTool: (value: unknown): unknown => value };
      throw new Error(`Unexpected extension import: ${id}`);
    },
    process: runtimeProcess,
    Buffer,
    setTimeout,
    clearTimeout,
  });
  const factory = exports.default;
  if (typeof factory !== "function") throw new Error("Pi extension did not export a factory");
  factory({
    on: (): (() => void) => () => {},
    registerTool: (value: PiTool): void => {
      tool = value;
    },
  });
  return { tool, calls, reads };
}

function execute(
  tool: PiTool,
  cwd: string,
  ctx: { isProjectTrusted?: () => boolean; model?: { provider: string; id: string } },
): ReturnType<PiTool["execute"]> {
  return tool.execute(
    "trust-test",
    { role: "scout", task: "Inspect the project" },
    new AbortController().signal,
    () => {},
    { cwd, ...ctx },
  );
}

describe("Pi trusted-parent handoff", () => {
  // Covers: R7
  it("embeds the fail-closed guard in the extension before resource reads", () => {
    expect(PI_EXTENSION_SOURCE).toContain("ctx.isProjectTrusted?.() === true");
    expect(PI_EXTENSION_SOURCE).toContain("function assertTrustedPiParent");
    const executeStart = PI_EXTENSION_SOURCE.indexOf("async execute(");
    const guard = PI_EXTENSION_SOURCE.indexOf("assertTrustedPiParent(ctx)", executeStart);
    const role = PI_EXTENSION_SOURCE.indexOf("roleSpec(ctx.cwd", executeStart);
    expect(guard).toBeGreaterThan(executeStart);
    expect(role).toBeGreaterThan(guard);
  });

  // Covers: R7
  it("rejects untrusted, absent, and failing trust APIs before reads, gates, or child spawn", async () => {
    const cwd = project();
    const rt = runtime();
    expect(rt.tool).toBeDefined();
    for (const ctx of [
      { isProjectTrusted: (): boolean => false },
      {},
      {
        isProjectTrusted: (): boolean => {
          throw new Error("Pi trust API failed");
        },
      },
    ]) {
      await expect(execute(rt.tool!, cwd, ctx)).rejects.toThrow(
        "requires a trusted parent project",
      );
    }
    expect(rt.reads).toEqual([]);
    expect(rt.calls).toEqual([]);
  });

  // Covers: R7
  it("allows an ephemeral trusted parent to pass process-scoped --approve, never -e", async () => {
    const cwd = project();
    const rt = runtime();
    const pending = execute(rt.tool!, cwd, {
      isProjectTrusted: (): boolean => true,
      model: { provider: "openai-codex", id: "gpt-parent" },
    });
    await vi.waitFor(() => expect(rt.calls).toHaveLength(1));
    expect(rt.calls[0]!.program).toBe("pi");
    expect(rt.calls[0]!.args).toContain("--approve");
    expect(rt.calls[0]!.args).not.toContain("-e");
    rt.calls[0]!.child.stdout.write(
      `${JSON.stringify({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text: "done" }] } })}\n`,
    );
    rt.calls[0]!.child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
    rt.calls[0]!.child.emit("close", 0);
    await expect(pending).resolves.toMatchObject({ content: [{ type: "text", text: "done" }] });
  });

  // Covers: R7
  it("does not expose a nested orchestration tool or write trust/auth state", () => {
    const rt = runtime("1");
    expect(rt.tool).toBeUndefined();
    expect(rt.reads).toEqual([]);
    expect(rt.calls).toEqual([]);
    expect(PI_EXTENSION_SOURCE).not.toContain("auth.json");
    expect(PI_EXTENSION_SOURCE).not.toContain("trust.json");
  });
});
