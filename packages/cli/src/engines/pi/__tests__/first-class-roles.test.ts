import * as nodeFs from "node:fs";
import { fileURLToPath } from "node:url";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import * as nodePath from "node:path";
import { join } from "node:path";
import { EventEmitter } from "node:events";
import { stripTypeScriptTypes } from "node:module";
import { PassThrough } from "node:stream";
import { runInNewContext } from "node:vm";
import { afterEach, describe, expect, it, vi, beforeAll, afterAll } from "vitest";
import { PINNED_PI_VERSION } from "./fixtures/pinned-pi-version.ts";
import { minimalConfig, renderFresh, renderInto } from "../../../__tests__/helpers/rust-render.ts";
import { piDocsRuntimeAdmissions } from "./helpers/pi-docs.ts";
import { renderedPiExtension } from "./helpers/pi-extension.ts";
import { load as loadWithScripts } from "./fixtures/load-extension.ts";
import { emptyRepo, type RepoTemplate } from "../../../__tests__/helpers/repo-template.ts";

/** The extension navori-rust renders for a Pi-only project. */
const PI_EXTENSION_SOURCE = renderedPiExtension();

/** The dispatchable child roles, in the order the rendered `ROLE_SCHEMA` lists them. */
const PI_ROLE_NAMES = JSON.parse(
  /const ROLE_SCHEMA = .*enum: (\[.*\]) \}\)/.exec(PI_EXTENSION_SOURCE)?.[1] ?? "null",
) as string[];

/** The per-role child deadlines the rendered extension embeds. */
const PI_ROLE_TIMEOUT_MS = JSON.parse(
  /const ROLE_TIMEOUT_MS: Record<Role, number> = (\{.*\});/.exec(PI_EXTENSION_SOURCE)?.[1] ??
    "null",
) as Record<string, number>;

/** The quality-gate deadline (600 s, `docs/pi.md`) every role with bash must outlive. */
const PI_GATE_TIMEOUT_MS = 600_000;

/** Repos built once per file and copied per case (spec 0055 D7). */
let repoTplMaster: RepoTemplate;
beforeAll(() => {
  repoTplMaster = emptyRepo({ branch: "master" });
});
afterAll(() => {
  repoTplMaster.dispose();
});

type Role = "scout" | "implementer" | "reviewer" | "scribe";
type AnalyticRole = "auditor" | "architect";
interface Model {
  provider: string;
  id: string;
}
interface Child extends EventEmitter {
  pid: number;
  stdin: PassThrough;
  stdout: PassThrough;
  stderr: PassThrough;
  kill: ReturnType<typeof vi.fn>;
}
interface Tool {
  execute: (
    id: string,
    params: { role: string; task: string; feature?: string },
    signal: AbortSignal,
    onUpdate: () => void,
    context: {
      cwd: string;
      isProjectTrusted: () => boolean;
      model?: Model;
      modelRegistry?: object;
    },
  ) => Promise<{ content: Array<{ text: string }>; details: { role: string } }>;
}
type ToolHandler = (
  event: { toolName: string; input: unknown },
  ctx: { cwd: string },
) => Promise<{ block: boolean; reason: string } | undefined> | undefined;

const PARENT: Model = { provider: "openai-codex", id: "gpt-parent" };
const SECRET = "sk-test-secret-value";

interface Runtime {
  tool: Tool | undefined;
  handlers: Map<string, ToolHandler>;
  children: Array<{ args: string[]; child: Child }>;
  navori: string[][];
}

/** Loads the rendered extension against deterministic stubs: no Pi, no network, no credentials. */
function load(
  options: { version?: string; env?: Record<string, string>; handoff?: string } = {},
): Runtime {
  const children: Runtime["children"] = [];
  const navori: string[][] = [];
  const handlers = new Map<string, ToolHandler>();
  let tool: Tool | undefined;
  const spawn = (program: string, args: string[]): Child => {
    const child = Object.assign(new EventEmitter(), {
      pid: 321,
      stdin: new PassThrough(),
      stdout: new PassThrough(),
      stderr: new PassThrough(),
      kill: vi.fn(),
    });
    if (program === "navori") {
      navori.push(args);
      child.stdout.write(JSON.stringify({ status: options.handoff ?? "ok", feature: args[2] }));
      setImmediate(() => child.emit("close", 0));
    } else {
      children.push({ args, child });
    }
    return child;
  };
  const modules: Record<string, unknown> = {
    "node:child_process": { spawn },
    // The edit/write lane (spec 0048 T5) resolves real paths, so fs and path are the real ones.
    "node:fs": nodeFs,
    "node:url": { fileURLToPath },
    "node:path": nodePath,
    "@earendil-works/pi-ai": {
      Type: Object.fromEntries(
        ["Object", "Union", "Literal", "String", "Optional", "Unsafe"].map((name) => [
          name,
          () => ({}),
        ]),
      ),
    },
    "@earendil-works/pi-coding-agent": {
      VERSION: options.version ?? PINNED_PI_VERSION,
      defineTool: (value: unknown) => value,
    },
  };
  const exports: Record<string, unknown> = {};
  const compiled = stripTypeScriptTypes(PI_EXTENSION_SOURCE)
    .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
    .replace("export default function", "exports.default = function");
  runInNewContext(compiled, {
    exports,
    require: (id: string): unknown => modules[id],
    process: {
      env: { OPENAI_API_KEY: SECRET, ...options.env },
      platform: "win32",
      versions: { node: "22.19.0" },
      stderr: { write: () => true },
    },
    Buffer,
    setTimeout,
    clearTimeout,
  });
  (exports.default as (pi: unknown) => void)({
    on: (name: string, handler: ToolHandler) => {
      handlers.set(name, handler);
    },
    registerTool: (value: Tool) => {
      tool = value;
    },
  });
  return { tool, handlers, children, navori };
}

const dirs: string[] = [];
function project(harness: Record<string, unknown> = { scribeOwnsMarkdown: true }): {
  dir: string;
  warnings: string[];
} {
  const { cwd: dir, warnings } = renderFresh(
    minimalConfig({
      name: "pi-roles",
      engines: ["pi"],
      branchBase: "main",
      qualityGate: { fast: "bun test", full: "bun test" },
      models: { scout: "haiku", piMap: { haiku: "openai-codex/gpt-5" } },
      harness,
    }),
  );
  dirs.push(dir);
  return { dir, warnings };
}

function run(
  rt: Runtime,
  dir: string,
  role: string,
  context: Partial<Parameters<Tool["execute"]>[4]> = {},
): ReturnType<Tool["execute"]> {
  return rt.tool!.execute(
    "c",
    { role, task: "Do the scoped work", feature: "pi_first" },
    new AbortController().signal,
    () => {},
    { cwd: dir, isProjectTrusted: () => true, model: PARENT, ...context },
  );
}

/** Dispatches a role, settles its child like Pi would and returns the dispatch result. */
async function dispatch(
  rt: Runtime,
  dir: string,
  role: string,
  context: Partial<Parameters<Tool["execute"]>[4]> = {},
): ReturnType<Tool["execute"]> {
  const before = rt.children.length;
  const pending = run(rt, dir, role, context);
  await vi.waitFor(() => expect(rt.children.length).toBeGreaterThan(before));
  const { child } = rt.children.at(-1)!;
  child.stdout.write(
    `${JSON.stringify({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text: "done" }] } })}\n${JSON.stringify({ type: "agent_settled" })}\n`,
  );
  child.emit("close", 0);
  return pending;
}

function flag(args: string[], name: string): string | undefined {
  return args[args.indexOf(name) + 1];
}

afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("Pi first-class roles", () => {
  // Covers: R1, R2
  it("native admission and incompatible runtime", async () => {
    const rows = piDocsRuntimeAdmissions();
    const admitted = rows.filter((row) => row.decision === "admitted");
    expect(admitted.map((row) => row.id)).toEqual([
      "child-mcp-off",
      "child-model-selection",
      "child-tool-allowlist",
      "child-ipc-relay",
      "session-end-event",
      "settle-boundary-entries",
    ]);
    // The rendered runtime check carries the same admitted capabilities, each with the Pi version
    // it was verified from. `source` and `probe` have no home in the docs table nor in the render.
    const embedded = JSON.parse(
      /\}\)\("[\d.]+", "[\d.]+", (\[.*\])\);/.exec(PI_EXTENSION_SOURCE)?.[1] ?? "null",
    ) as Array<{ capability: string; verifiedFrom: string }>;
    expect(embedded.map((row) => row.capability)).toEqual(admitted.map((row) => row.id));
    for (const row of embedded) expect(row.verifiedFrom).toMatch(/^\d+\.\d+\.\d+$/);
    for (const row of rows) expect(row.text.length).toBeGreaterThan(0);
    // MCP in children is documented as NOT admitted, never as enforced.
    expect(rows.find((row) => row.id === "child-mcp-grants")?.decision).toBe("deferred");

    // Every child flag the admitted rows document is on the args a dispatched child spawns with.
    const flags = admitted.flatMap((row) => /`(--[\w-]+)/.exec(row.text)?.[1] ?? []);
    expect(flags).toEqual(["--no-mcp", "--model", "--tools"]);
    const { dir } = project();
    const rt = load();
    await dispatch(rt, dir, "scout");
    for (const flagName of flags) expect(rt.children.at(-1)!.args, flagName).toContain(flagName);

    // A runtime older than the probed version never gets navori_subagent, so it can never spawn a child
    // (spec 0048 D10: it only keeps the write block, covered in runtime-version.test.ts).
    const old = load({ version: "0.87.1" });
    expect(old.tool).toBeUndefined();
    expect(old.children).toEqual([]);
  });

  it("dispatches a role file saved with CRLF line endings", async () => {
    const { dir } = project();
    const path = join(dir, ".pi/agents/scout.md");
    writeFileSync(path, readFileSync(path, "utf8").replace(/\r?\n/g, "\r\n"));
    const result = await dispatch(load(), dir, "scout");
    expect(result.details.role).toBe("scout");
  });

  // Covers: R3
  it("configured role cycle", async () => {
    const { dir } = project();
    const rt = load();
    const wanted: Record<Role, string> = {
      scout: "read,grep,find,ls,write",
      implementer: "read,grep,find,ls,bash,edit,write",
      reviewer: "read,grep,find,ls,bash,write",
      scribe: "read,grep,find,ls,bash,edit,write",
    };
    for (const role of ["scout", "implementer", "scribe", "reviewer"] as const) {
      const result = await dispatch(rt, dir, role);
      expect(result.details.role).toBe(role);
      const { args } = rt.children.at(-1)!;
      expect(args).toContain("--no-mcp");
      expect(flag(args, "--tools")).toBe(wanted[role]);
      expect(args.at(-1)).toContain(`# ${role[0]!.toUpperCase()}${role.slice(1)} Agent`);
    }
    // No orchestrator or broad default: only the configured core roles dispatch.
    for (const role of ["orchestrator", "general-purpose"]) {
      await expect(run(rt, dir, role)).rejects.toThrow("Unsupported Navori Pi role");
    }
    expect(rt.children).toHaveLength(4);

    // A configured role that depends on MCP is explicitly unavailable, with an action.
    const path = join(dir, ".pi/agents/scout.md");
    writeFileSync(
      path,
      readFileSync(path, "utf8").replace('"write"]', '"write","mcp__engram__mem_search"]'),
    );
    await expect(run(rt, dir, "scout")).rejects.toThrow(
      /scout requires MCP tools \(mcp__engram__mem_search\) and is unavailable.*--no-mcp.*role file/,
    );
    expect(rt.children).toHaveLength(4);
  });

  // Covers: R17
  it("explicit model and exact parent inheritance", async () => {
    const { dir } = project();
    const rt = load();

    // Explicit role override wins over the parent's identity.
    await dispatch(rt, dir, "scout");
    expect(flag(rt.children.at(-1)!.args, "--model")).toBe("openai-codex/gpt-5");

    // No override: the parent's exact provider/model is passed even when it differs from any default.
    await dispatch(rt, dir, "implementer", { model: { provider: "anthropic", id: "claude-x" } });
    const { args } = rt.children.at(-1)!;
    expect(flag(args, "--model")).toBe("anthropic/claude-x");
    expect(args.join(" ")).not.toContain(SECRET); // credentials never travel in args

    // Missing identity is a diagnostic, never a silent fallback.
    await expect(run(rt, dir, "implementer", { model: undefined })).rejects.toThrow(
      /cannot determine the parent Pi model for role implementer/,
    );
    // An unavailable model is a diagnostic too.
    const registry = { getAvailable: () => [{ provider: "openai-codex", id: "gpt-other" }] };
    await expect(run(rt, dir, "implementer", { modelRegistry: registry })).rejects.toThrow(
      /Pi model openai-codex\/gpt-parent is not available for role implementer/,
    );
    await expect(run(rt, dir, "scout", { modelRegistry: registry })).rejects.toThrow(
      /openai-codex\/gpt-5 is not available/,
    );
    expect(rt.children).toHaveLength(2);
  });

  // Covers: R18, R6
  it("code and documentation reviewed together", async () => {
    const { dir } = project({ scribeOwnsMarkdown: true });
    const rt = load();
    await dispatch(rt, dir, "implementer");
    await dispatch(rt, dir, "scribe");
    await dispatch(rt, dir, "reviewer");

    // The scribe produces Markdown through its own role; handoff is validated before each consumer.
    expect(rt.navori.map((args) => args[args.indexOf("--for") + 1])).toEqual([
      "scribe",
      "orchestrator",
    ]);
    expect(rt.navori.every((args) => args[2] === "pi_first")).toBe(true);
    const scribe = rt.children[1]!.args;
    expect(scribe.at(-1)).toContain("author of the status and deliverable Markdown");
    expect(flag(scribe, "--tools")).toContain("write");

    // The implementer cannot write Markdown directly; the scribe's child is not blocked.
    const implementer = loadWithScripts({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "implementer" },
    });
    const block = await implementer.get("tool_call")!(
      { toolName: "write", input: { path: "docs/a.md" } },
      { cwd: dir },
    );
    expect(block).toMatchObject({
      block: true,
      reason: expect.stringContaining("implementer-no-markdown"),
    });
    const asScribe = loadWithScripts({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "scribe" },
    });
    expect(
      await asScribe.get("tool_call")!(
        { toolName: "write", input: { path: "docs/a.md" } },
        { cwd: dir },
      ),
    ).toBeUndefined();

    // An invalid handoff blocks the consumer before any child starts.
    const bad = load({ handoff: "invalid" });
    await expect(run(bad, dir, "scribe")).rejects.toThrow(
      "Navori handoff check did not pass; scribe blocked",
    );
    expect(bad.children).toEqual([]);

    // Forbidding Markdown without enabling its producer is diagnosed before the task starts.
    const broken = project({ scribeOwnsMarkdown: true, scribe: false });
    expect(broken.warnings.join("\n")).toMatch(/scribe role is disabled/);
    const nobody = load();
    await expect(run(nobody, broken.dir, "implementer")).rejects.toThrow(
      /scribe role is not enabled/,
    );
    expect(nobody.children).toEqual([]);

    // Without ownership the scribe is not admitted at all.
    const plain = project({ scribeOwnsMarkdown: false });
    await expect(run(load(), plain.dir, "scribe")).rejects.toThrow(
      /scribe is admitted only when harness.scribeOwnsMarkdown/,
    );
  });

  // Covers: R14
  it("auditor architect dispatchable with explicit tools", async () => {
    const { dir, warnings } = project({ scribeOwnsMarkdown: true });
    expect(warnings.join("\n")).not.toMatch(/unsupported and was not rendered/);
    // The analytic roles are rendered, not declared unsupported.
    for (const role of ["auditor", "architect"]) {
      expect(existsSync(join(dir, `.pi/agents/${role}.md`))).toBe(true);
    }
    const wanted: Record<AnalyticRole, string> = {
      auditor: "read,grep,find,ls,bash,write",
      architect: "read,grep,find,ls,bash,write",
    };
    const rt = load();
    for (const role of ["auditor", "architect"] as const) {
      const file = readFileSync(join(dir, `.pi/agents/${role}.md`), "utf8");
      const result = await dispatch(rt, dir, role);
      expect(result.details.role).toBe(role);
      const { args } = rt.children.at(-1)!;
      expect(args).toContain("--no-mcp");
      expect(flag(args, "--tools")).toBe(wanted[role]);
      expect(flag(args, "--model")).toBe("openai-codex/gpt-parent");
      // Instructions travel verbatim from the rendered role file.
      const body = file.split("\n---\n").slice(1).join("\n---\n").trim();
      expect(args.at(-1)).toContain(body.slice(0, 200));
    }
    // A tool outside the role's list is refused.
    const path = join(dir, ".pi/agents/auditor.md");
    writeFileSync(path, readFileSync(path, "utf8").replace('"write"]', '"write","edit"]'));
    await expect(run(rt, dir, "auditor")).rejects.toThrow(
      /Unknown or missing Pi role tool mapping/,
    );
  });

  // Covers: R14
  it("publisher is a parent role: rendered without tools, never dispatched (#1496)", async () => {
    const { dir } = project({ scribeOwnsMarkdown: true });
    const rt = load();
    await expect(run(rt, dir, "publisher")).rejects.toThrow(/Unsupported Navori Pi role/);
    expect(rt.children).toEqual([]);
    for (const role of ["auditor", "architect"] as const) {
      expect((await dispatch(rt, dir, role)).details.role).toBe(role);
    }
    // Spec 0075 R9: no role file and no manifest entry; publishing is the publish skill.
    expect(existsSync(join(dir, ".pi/agents/publisher.md"))).toBe(false);
    const manifest = JSON.parse(readFileSync(join(dir, ".pi/navori.json"), "utf8")) as {
      agents: string[];
      ownedPaths: string[];
    };
    expect(manifest.agents).not.toContain("publisher");
    expect(manifest.ownedPaths).not.toContain(".pi/agents/publisher.md");
    // The navori_subagent schema and description offer only child roles.
    expect(PI_EXTENSION_SOURCE).toContain("role: ROLE_SCHEMA,");
    // A plain string enum (no anyOf), which every provider's tool-schema validator accepts.
    const names = PI_ROLE_NAMES.map((role) => `"${role}"`);
    expect(PI_EXTENSION_SOURCE).toContain(
      `const ROLE_SCHEMA = Type.Unsafe<${names.join(" | ")}>({ type: "string", enum: [${names.join(", ")}] })`,
    );
    expect(PI_EXTENSION_SOURCE).not.toMatch(/ROLE_SCHEMA = Type\.Union/);
    expect(PI_EXTENSION_SOURCE).toContain(
      "Publishing (commit, push, PR) is not a child: this session runs it following the publish skill.",
    );
  });

  // Covers: R4, R5, R6, R14
  it("a child's gh pr create relays to the parent and never runs in the child", async () => {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-publisher-")));
    dirs.push(dir);
    repoTplMaster.copyInto(dir);
    renderInto(
      dir,
      minimalConfig({
        name: "pi-publisher",
        engines: ["pi"],
        branchBase: "main",
        qualityGate: { fast: "true", full: "true" },
      }),
    );
    writeFileSync(join(dir, "pr-body.txt"), "Body of the pull request");
    const sent: Array<Record<string, unknown>> = [];
    const handlers = loadWithScripts({
      env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: "implementer" },
      send: (message, callback) => {
        sent.push(message);
        callback(null);
      },
    });
    const command = "gh pr create --title T --body-file pr-body.txt";
    const result = (await handlers.get("tool_call")!(
      { toolName: "bash", toolCallId: "c1", input: { command } },
      { cwd: dir, hasUI: false, sessionManager: { getSessionId: () => "s" } },
    )) as { block: boolean; reason: string };
    expect(result.block).toBe(true);
    expect(result.reason).toMatch(
      /Navori approval not granted:.*return this command to the parent/,
    );
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ kind: "parent-approval", command, bodyFiles: ["pr-body.txt"] });
    expect(String((sent[0] as { reasons: string[] }).reasons[0])).toContain(
      "Body of the pull request",
    );
  });

  // Covers: R14
  it("architect nested dispatch excluded on Pi", () => {
    // The architect role carries its nested-dispatch line under `navori:if-not onPi`: the Claude
    // render keeps it, the Pi render drops it.
    const both = renderFresh(
      minimalConfig({ engines: ["claude", "pi"], harness: { scribeOwnsMarkdown: true } }),
    );
    expect(both.read(".claude/agents/architect.md")).toContain("you may dispatch");
    expect(both.read(".pi/agents/architect.md")).not.toContain("you may dispatch");
    const { dir } = project({ scribeOwnsMarkdown: true });
    expect(readFileSync(join(dir, ".pi/agents/architect.md"), "utf8")).not.toContain(
      "you may dispatch",
    );
  });

  // Covers: R14
  it("per-role deadlines outlive the gate for commit and push roles", () => {
    expect(Object.keys(PI_ROLE_TIMEOUT_MS).sort()).toEqual([...PI_ROLE_NAMES].sort());
    expect(Object.keys(PI_ROLE_TIMEOUT_MS)).not.toContain("publisher");
    for (const role of ["implementer"] as const) {
      expect(PI_ROLE_TIMEOUT_MS[role]).toBeGreaterThanOrEqual(PI_GATE_TIMEOUT_MS + 600_000);
    }
  });

  // #1493: the reviewer runs the full gate on the round it approves, like the implementer's cycle.
  it("the reviewer's deadline matches the implementer's", () => {
    expect(PI_ROLE_TIMEOUT_MS.reviewer).toBe(PI_ROLE_TIMEOUT_MS.implementer);
  });
});
