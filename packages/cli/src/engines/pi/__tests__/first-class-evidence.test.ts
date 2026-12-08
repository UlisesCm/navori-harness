import { execFileSync, spawn } from "node:child_process";
import {
  appendFileSync,
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve, sep } from "node:path";
import { stripTypeScriptTypes } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import { runInNewContext } from "node:vm";
import { afterEach, describe, expect, it } from "vitest";
import { PINNED_PI_VERSION } from "./fixtures/pinned-pi-version.ts";
import { PI_EXTENSION_SOURCE } from "../extension-source.ts";
import {
  fingerprintTree,
  readEvidenceLog,
  validateEvidence,
  type DeliveryEvidenceBinding,
} from "../../../lib/plan/evidence.ts";
import { resolveStateRoot } from "../../../lib/primitives/state-root.ts";

// The pinned devDependency, not a user install: the probe must never skip silently.
const PI_DIST = resolve(
  import.meta.dirname,
  "../../../../node_modules/@earendil-works/pi-coding-agent/dist",
);
const COMMAND = "bun run --cwd packages/cli test first-class";
const DIR = ".navori/state/handoffs";
const BUILTIN = [{ name: "bash", sourceInfo: { path: "builtin:bash", source: "builtin" } }];

interface ResultEvent {
  type: "tool_result";
  toolName: string;
  toolCallId: string;
  parentToolCallId?: string;
  input: Record<string, unknown>;
  isError: boolean;
  structuredContent?: unknown;
}
type ResultHandler = (event: ResultEvent, ctx: unknown) => Promise<unknown>;

/** Every `--git-path` name the loaded extensions asked git for (the scratch index names). */
const scratchNames: string[] = [];

/** Loads the rendered extension with real fs/git/spawn and a stubbed Pi API. */
function load(
  tools: unknown[],
  env: Record<string, string> = {},
): { result: ResultHandler | undefined } {
  const modules = new Map<string, unknown>([
    [
      "node:child_process",
      {
        spawn: ((cmd: string, args: string[], ...rest: unknown[]) => {
          const at = args?.indexOf("--git-path") ?? -1;
          if (at >= 0) scratchNames.push(String(args[at + 1]));
          return (spawn as (...a: unknown[]) => unknown)(cmd, args, ...rest);
        }) as typeof spawn,
      },
    ],
    [
      "node:fs",
      {
        appendFileSync,
        existsSync,
        lstatSync,
        readdirSync,
        readFileSync,
        readlinkSync,
        realpathSync,
        unlinkSync,
      },
    ],
    ["node:path", { dirname, join, sep }],
    ["node:url", { fileURLToPath }],
    ["@earendil-works/pi-ai", { Type: new Proxy({}, { get: () => () => ({}) }) }],
    [
      "@earendil-works/pi-coding-agent",
      { VERSION: PINNED_PI_VERSION, defineTool: (value: unknown) => value },
    ],
  ]);
  const exports: Record<string, unknown> = {};
  const compiled = stripTypeScriptTypes(PI_EXTENSION_SOURCE)
    .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
    .replace("export default function", "exports.default = function");
  runInNewContext(compiled, {
    exports,
    require: (id: string): unknown => modules.get(id),
    process: {
      env: {
        ...process.env,
        NAVORI_PI_CHILD_DEPTH: "",
        NAVORI_PI_CHILD_ROLE: "",
        NAVORI_PI_CHILD_ID: "",
        NAVORI_PI_PARENT_SESSION: "",
        ...env,
      },

      platform: process.platform,
      versions: { node: "22.19.0" },
      getBuiltinModule: (id: string): unknown => process.getBuiltinModule(id as "node:crypto"),
      stderr: { write: () => true },
    },
    Buffer,
    setTimeout,
    clearTimeout,
  });
  const loaded: { result: ResultHandler | undefined } = { result: undefined };
  (exports.default as (pi: unknown) => void)({
    exec: async () => ({ code: 1, stdout: "" }),
    getAllTools: () => tools,
    on: (name: string, handler: ResultHandler) => {
      if (name === "tool_result") loaded.result = handler;
    },
    registerTool: () => {},
  });
  return loaded;
}

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** A git repo with one commit, one pending criterion and its acceptance-index. */
function project(): string {
  const cwd = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-evidence-")));
  dirs.push(cwd);
  execFileSync("git", ["init", "-b", "main"], { cwd });
  execFileSync(
    "git",
    ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--allow-empty", "-m", "init"],
    { cwd },
  );
  writeFileSync(join(cwd, "a.txt"), "a\n");
  mkdirSync(join(cwd, DIR), { recursive: true });
  const escaped = JSON.stringify(COMMAND).slice(1, -1);
  writeFileSync(join(cwd, DIR, "acceptance-index"), `${escaped}\tdemo\tA1\t${join(cwd, DIR)}\n`);
  return cwd;
}

const ctx = (cwd: string): unknown => ({ cwd, sessionManager: { getSessionId: () => "sess-1" } });
const ok = (over: Partial<ResultEvent> = {}): ResultEvent => ({
  type: "tool_result",
  toolName: "bash",
  toolCallId: "call-1",
  input: { command: COMMAND },
  isError: false,
  structuredContent: { output: "", truncated: false, exit_code: 0, wall_time_seconds: 0.1 },
  ...over,
});
const lines = (cwd: string) => readEvidenceLog(join(cwd, DIR, "workplan_demo.evidence.jsonl"));

// Covers: R7
describe("Pi 1.1.0 terminal success contract (probe)", () => {
  // Covers: R7
  it("bash reports its exit code in structuredContent and a non-zero exit as isError", async () => {
    const { createBashToolDefinition } = (await import(
      pathToFileURL(join(PI_DIST, "core/tools/bash.js")).href
    )) as {
      createBashToolDefinition: (cwd: string) => {
        execute: (
          ...args: unknown[]
        ) => Promise<{ isError?: boolean; structuredContent?: { exit_code: number } }>;
      };
    };
    const cwd = realpathSync(tmpdir());
    const bash = createBashToolDefinition(cwd);
    const callCtx = {
      cwd,
      sessionManager: { getSessionId: () => "s", getSessionFile: () => undefined },
    };
    const pass = await bash.execute("1", { command: "true" }, undefined, undefined, callCtx);
    expect(pass.isError).toBeFalsy();
    expect(pass.structuredContent?.exit_code).toBe(0);
    const fail = await bash.execute("2", { command: "exit 3" }, undefined, undefined, callCtx);
    expect(fail.isError).toBe(true);
    expect(fail.structuredContent?.exit_code).toBe(3);
  });

  // Covers: R7
  it("bash rejects on abort and on timeout, never returning an exit_code result", async () => {
    const { createBashToolDefinition } = (await import(
      pathToFileURL(join(PI_DIST, "core/tools/bash.js")).href
    )) as {
      createBashToolDefinition: (cwd: string) => {
        execute: (...args: unknown[]) => Promise<unknown>;
      };
    };
    const cwd = realpathSync(tmpdir());
    const bash = createBashToolDefinition(cwd);
    const callCtx = {
      cwd,
      sessionManager: { getSessionId: () => "s", getSessionFile: () => undefined },
    };
    const controller = new AbortController();
    const aborted = bash.execute(
      "3",
      { command: "sleep 5" },
      controller.signal,
      undefined,
      callCtx,
    );
    setTimeout(() => controller.abort(), 200);
    await expect(aborted).rejects.toThrow(/aborted/);
    await expect(
      bash.execute("4", { command: "sleep 5", timeout: 0.2 }, undefined, undefined, callCtx),
    ).rejects.toThrow(/timed out/);
  });

  // Covers: R7
  it("builtin tools carry builtin: source info and nested calls carry parentToolCallId", () => {
    const loader = readFileSync(join(PI_DIST, "core/agent-session.js"), "utf8");
    expect(loader).toContain(
      'createSyntheticSourceInfo(`${BUILTIN_PATH_PREFIX}${name}`, { source: "builtin" })',
    );
    const types = readFileSync(join(PI_DIST, "core/extensions/types.d.ts"), "utf8");
    expect(types).toMatch(
      /interface ToolResultEventBase[\s\S]*parentToolCallId\?: string;[\s\S]*structuredContent\?: JsonValue;/,
    );
    expect(readFileSync(join(PI_DIST, "core/tools/bash.d.ts"), "utf8")).toContain(
      "exit_code: Type.TNumber",
    );
  });
});

// Covers: R7
describe("fingerprint parity with lib/plan/evidence.ts", () => {
  // Covers: R7
  it("the extension port yields the same tree as fingerprintTree on a mixed fixture repo", async () => {
    const cwd = project();
    const git = (...args: string[]): void => {
      execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], { cwd });
    };
    writeFileSync(join(cwd, "tracked.txt"), "one\n");
    writeFileSync(join(cwd, "gone.txt"), "bye\n");
    writeFileSync(join(cwd, "run.sh"), "#!/bin/sh\n");
    chmodSync(join(cwd, "run.sh"), 0o755);
    symlinkSync("tracked.txt", join(cwd, "link"));
    git("add", "-A");
    git("commit", "-m", "base");
    writeFileSync(join(cwd, "tracked.txt"), "two\n");
    rmSync(join(cwd, "gone.txt"));
    writeFileSync(join(cwd, "untracked.txt"), "new\n");
    mkdirSync(join(cwd, "sub"));
    writeFileSync(join(cwd, "sub/deep file.txt"), "d\n");
    symlinkSync("untracked.txt", join(cwd, "link2"));
    chmodSync(join(cwd, "untracked.txt"), 0o755);

    await load(BUILTIN).result?.(ok(), ctx(cwd));
    const recorded = lines(cwd)[0] as { worktreeTree?: string } | undefined;
    const expected = fingerprintTree(cwd);
    expect(expected.ok).toBe(true);
    expect(recorded?.worktreeTree).toBeTruthy();
    expect(recorded?.worktreeTree).toBe(expected.ok ? expected.tree : undefined);
  });

  // Divergence: pi-extension-hardening (unique scratch index per call)
  it("concurrent fingerprints agree and leave no navori-fp-index* behind", async () => {
    const cwd = project();
    scratchNames.length = 0;
    const first = load(BUILTIN);
    const second = load(BUILTIN);
    await Promise.all([
      first.result?.(ok({ toolCallId: "c1" }), ctx(cwd)),
      second.result?.(ok({ toolCallId: "c2" }), ctx(cwd)),
    ]);
    // Two loads in one process (fresh module counters) must never pick the same scratch index.
    expect(scratchNames.length).toBeGreaterThanOrEqual(2);
    expect(new Set(scratchNames).size).toBe(scratchNames.length);
    const trees = (lines(cwd) as Array<{ worktreeTree?: string }>).map((l) => l.worktreeTree);
    expect(trees.length).toBeGreaterThan(0);
    expect(new Set(trees).size).toBe(1);
    expect(trees[0]).toBeTruthy();
    const gitDir = execFileSync("git", ["rev-parse", "--path-format=absolute", "--git-dir"], {
      cwd,
      encoding: "utf8",
    }).trim();
    expect(readdirSync(gitDir).filter((n) => n.startsWith("navori-fp-index"))).toEqual([]);
  });
});

// Covers: R7
describe("parent and child evidence", () => {
  // Covers: R7
  it("records a verified exact run in the parent, accepted by the shared validateEvidence", async () => {
    const cwd = project();
    const { result } = load(BUILTIN);
    expect(await result?.(ok(), ctx(cwd))).toBeUndefined();
    expect(lines(cwd)).toHaveLength(1);
    expect(lines(cwd)[0]).toMatchObject({
      feature: "demo",
      id: "A1",
      command: COMMAND,
      tree: cwd,
      cwd,
      sessionId: "sess-1",
    });
    expect(lines(cwd)[0]?.agentId).toBeUndefined();
    const root = resolveStateRoot({ cwd, feature: "demo" });
    expect(
      validateEvidence({ root, feature: "demo", id: "A1", command: COMMAND, expected: "passes" }),
    ).toMatchObject({
      ok: true,
    });
  });

  // Covers: R7
  it("records in a child and for a nested call, not suppressed by the parent-only guard", async () => {
    const cwd = project();
    const child = load(BUILTIN, {
      NAVORI_PI_CHILD_DEPTH: "1",
      NAVORI_PI_CHILD_ROLE: "implementer",
    });
    expect(child.result).toBeTypeOf("function");
    await child.result?.(ok({ toolCallId: "top" }), ctx(cwd));
    await child.result?.(ok({ toolCallId: "top/1", parentToolCallId: "top" }), ctx(cwd));
    const recorded = lines(cwd);
    expect(recorded).toHaveLength(2);
    expect(recorded.every((line) => line.agentId === "pi-implementer")).toBe(true);
    const root = resolveStateRoot({ cwd, feature: "demo" });
    expect(
      validateEvidence({ root, feature: "demo", id: "A1", command: COMMAND, expected: "passes" }),
    ).toMatchObject({
      ok: true,
    });
  });

  // Covers: R7
  it("dedupes a repeated event for the same call", async () => {
    const cwd = project();
    const { result } = load(BUILTIN);
    await Promise.all([result?.(ok(), ctx(cwd)), result?.(ok(), ctx(cwd))]);
    await result?.(ok(), ctx(cwd));
    expect(lines(cwd)).toHaveLength(1);
  });

  // #1575: Pi's bash keeps no cd, so a session at the root runs a worktree's criterion as `cd <worktree> && <cmd>`.
  it("records a `cd <linked worktree> && <criterion>` run in that worktree, accepted there", async () => {
    const cwd = project();
    execFileSync("git", ["worktree", "add", "-q", "-b", "wt", ".claude/worktrees/wt"], { cwd });
    const worktree = join(cwd, ".claude/worktrees/wt");
    mkdirSync(join(worktree, DIR), { recursive: true });
    const escaped = JSON.stringify(COMMAND).slice(1, -1);
    writeFileSync(
      join(worktree, DIR, "acceptance-index"),
      `${escaped}\tdemo\tA1\t${join(worktree, DIR)}\n`,
    );
    rmSync(join(cwd, DIR, "acceptance-index"));
    const { result } = load(BUILTIN);
    await result?.(ok({ input: { command: `cd ${worktree} && ${COMMAND}` } }), ctx(cwd));
    expect(lines(worktree)).toHaveLength(1);
    expect(lines(worktree)[0]).toMatchObject({ command: COMMAND, tree: worktree, cwd: worktree });
    expect(existsSync(join(cwd, DIR, "workplan_demo.evidence.jsonl"))).toBe(false);
    const root = resolveStateRoot({ cwd: worktree, feature: "demo" });
    expect(
      validateEvidence({ root, feature: "demo", id: "A1", command: COMMAND, expected: "passes" }),
    ).toMatchObject({ ok: true });
  });

  it("records nothing for a cd into a directory that is not a linked worktree of this repo", async () => {
    const cwd = project();
    const other = project();
    const { result } = load(BUILTIN);
    for (const [id, command] of [
      ["plain", `cd ${other} && ${COMMAND}`],
      ["quoted", `cd "${cwd}" && ${COMMAND}`],
      ["relative", `cd . && ${COMMAND}`],
    ] as const) {
      await result?.(ok({ toolCallId: id, input: { command } }), ctx(cwd));
    }
    expect(existsSync(join(cwd, DIR, "workplan_demo.evidence.jsonl"))).toBe(false);
    expect(existsSync(join(other, DIR, "workplan_demo.evidence.jsonl"))).toBe(false);
  });

  // Covers: R7
  it("records nothing unless success is established by the built-in bash contract", async () => {
    const cwd = project();
    const strict = load(BUILTIN);
    const cases: Array<[string, ResultEvent, unknown[]?]> = [
      ["isError alone without exit_code", ok({ structuredContent: undefined })],
      ["isError with exit 0", ok({ isError: true })],
      ["non-zero exit", ok({ structuredContent: { exit_code: 1 }, isError: true })],
      ["non-zero exit not flagged", ok({ structuredContent: { exit_code: 1 } })],
      ["text claiming success", ok({ structuredContent: undefined, input: { command: COMMAND } })],
      ["a different command", ok({ input: { command: `${COMMAND} --other` } })],
      ["another tool", ok({ toolName: "write" })],
      [
        "replaced bash tool",
        ok(),
        [{ name: "bash", sourceInfo: { path: "/x/ext.ts", source: "extension" } }],
      ],
      ["no tool registry entry", ok(), []],
    ];
    for (const [label, event, tools] of cases) {
      const { result } = tools ? load(tools) : strict;
      await result?.({ ...event, toolCallId: label }, ctx(cwd));
      expect(lines(cwd), label).toHaveLength(0);
    }
  });

  // Covers: R7
  it("never writes outside the criterion's state dir and leaves a symlinked log alone", async () => {
    const cwd = project();
    const target = join(cwd, "elsewhere.jsonl");
    writeFileSync(target, "");
    execFileSync("ln", ["-s", target, join(cwd, DIR, "workplan_demo.evidence.jsonl")]);
    await load(BUILTIN).result?.(ok(), ctx(cwd));
    expect(readFileSync(target, "utf8")).toBe("");
  });
});

const STAGE = "specs/_master/02-demo";
const OTHER = "specs/_master/03-other";
const HASH = "a".repeat(64);
const binding = (over: Partial<DeliveryEvidenceBinding> = {}): DeliveryEvidenceBinding => ({
  policy: "deliveries-content-v1",
  authorityGeneration: 1,
  stagePath: STAGE,
  sourceIdentity: HASH,
  baselineIdentity: HASH,
  queueIdentity: HASH,
  qualifiedId: "P1.A2",
  criterionIdentity: HASH,
  ...over,
});

/** A stage directory with valid lifecycle files, so a rejection can only come from the rule under test. */
function stage(cwd: string, path: string): void {
  mkdirSync(join(cwd, path), { recursive: true });
  writeFileSync(join(cwd, path, "state.json"), "{}\n");
  writeFileSync(join(cwd, path, "STATUS.md"), "# status\n");
}

/** project() whose only index row is delivery-bound (6 fields); both STAGE and OTHER exist on disk. */
function deliveryProject(row: { binding?: unknown; stage?: string } = {}): string {
  const cwd = project();
  stage(cwd, STAGE);
  stage(cwd, OTHER);
  const escaped = JSON.stringify(COMMAND).slice(1, -1);
  writeFileSync(
    join(cwd, DIR, "acceptance-index"),
    `${escaped}\tdemo\tA1\t${join(cwd, DIR)}\t${JSON.stringify(row.binding ?? binding())}\t${row.stage ?? STAGE}\n`,
  );
  return cwd;
}

/** The evidence log exactly as written, without readEvidenceLog's silent filtering of invalid lines. */
function rawLog(cwd: string): string {
  const file = join(cwd, DIR, "workplan_demo.evidence.jsonl");
  return existsSync(file) ? readFileSync(file, "utf8") : "";
}

// Covers: R7
describe("delivery-bound evidence", () => {
  // Covers: R7
  it("records a delivery row with its binding and fp 2, accepted by validateEvidence under that binding", async () => {
    const cwd = deliveryProject();
    // progress/ is excluded only by fingerprint v2: its presence makes v2 and legacy differ.
    mkdirSync(join(cwd, "progress"));
    writeFileSync(join(cwd, "progress/current.md"), "state\n");
    await load(BUILTIN).result?.(ok(), ctx(cwd));
    const recorded = rawLog(cwd).split("\n").filter(Boolean);
    expect(recorded).toHaveLength(1);
    const line = JSON.parse(recorded[0]!) as Record<string, unknown>;
    expect(line).toMatchObject({ fp: 2, deliveryBinding: binding(), feature: "demo", id: "A1" });
    const v2 = fingerprintTree(cwd, binding());
    const legacy = fingerprintTree(cwd, binding(), { legacy: true });
    expect(v2.ok && legacy.ok && v2.tree !== legacy.tree).toBe(true);
    expect(line.worktreeTree).toBe(v2.ok ? v2.tree : undefined);
    // Lifecycle and progress writes after the run (delivery-criterion itself) must not stale the proof.
    writeFileSync(join(cwd, STAGE, "state.json"), '{"criteria":[]}\n');
    writeFileSync(join(cwd, STAGE, "STATUS.md"), "# changed\n");
    writeFileSync(join(cwd, "progress/current.md"), "next\n");
    const root = resolveStateRoot({ cwd, feature: "demo" });
    const verdict = (deliveryBinding?: DeliveryEvidenceBinding) =>
      validateEvidence({
        root,
        feature: "demo",
        id: "A1",
        command: COMMAND,
        expected: "passes",
        deliveryBinding,
      });
    expect(verdict(binding())).toMatchObject({ ok: true });
    expect(verdict(binding({ authorityGeneration: 2 }))).toMatchObject({ ok: false });
    expect(verdict()).toMatchObject({ ok: false });
  });

  // Covers: R7
  it("writes nothing to disk for a malformed or uncontained delivery row", async () => {
    const cases: Array<[string, () => string]> = [
      [
        "unknown policy",
        () => deliveryProject({ binding: binding({ policy: "other" as "deliveries-content-v1" }) }),
      ],
      ["binding not an object", () => deliveryProject({ binding: "x" })],
      // OTHER exists and is valid: only the stage == binding.stagePath rule rejects it.
      ["existing stage that differs from the binding", () => deliveryProject({ stage: OTHER })],
      [
        "parent segment resolving to a valid stage",
        () => {
          const path = "specs/_master/x/../02-demo";
          return deliveryProject({ binding: binding({ stagePath: path }), stage: path });
        },
      ],
      [
        "symlinked stage directory",
        () => {
          const cwd = deliveryProject();
          stage(cwd, "real-stage");
          rmSync(join(cwd, STAGE), { recursive: true });
          symlinkSync(join(cwd, "real-stage"), join(cwd, STAGE));
          return cwd;
        },
      ],
      [
        "missing state.json",
        () => {
          const cwd = deliveryProject();
          rmSync(join(cwd, STAGE, "state.json"));
          return cwd;
        },
      ],
      [
        "symlinked state.json",
        () => {
          const cwd = deliveryProject();
          writeFileSync(join(cwd, "real.json"), "{}\n");
          rmSync(join(cwd, STAGE, "state.json"));
          symlinkSync(join(cwd, "real.json"), join(cwd, STAGE, "state.json"));
          return cwd;
        },
      ],
      [
        "symlinked STATUS.md",
        () => {
          const cwd = deliveryProject();
          writeFileSync(join(cwd, "real.md"), "# s\n");
          rmSync(join(cwd, STAGE, "STATUS.md"));
          symlinkSync(join(cwd, "real.md"), join(cwd, STAGE, "STATUS.md"));
          return cwd;
        },
      ],
    ];
    for (const [label, make] of cases) {
      const cwd = make();
      await load(BUILTIN).result?.(ok({ toolCallId: label }), ctx(cwd));
      expect(rawLog(cwd), label).toBe("");
    }
  });
});
