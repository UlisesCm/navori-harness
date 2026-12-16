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
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderedPiExtension } from "./helpers/pi-extension.ts";
import { load, type Handler } from "./fixtures/load-extension.ts";

/**
 * A fake stdio MCP server (newline-delimited JSON-RPC). The behaviour (`__MODE__`) is baked into
 * the script of each fake binary, because the extension filters the server's environment; every
 * start and every received message is appended to `<cwd>/fake.log`.
 */
const FAKE_SERVER = String.raw`
const fs = require("node:fs");
const path = require("node:path");
const mode = "__MODE__";
const log = path.join(process.cwd(), "fake.log");
const note = (value) => fs.appendFileSync(log, JSON.stringify(value) + "\n");
note({ event: "start", pid: process.pid, argv: process.argv.slice(2), cwd: process.cwd(),
  env: { codegraphTools: process.env.CODEGRAPH_MCP_TOOLS ?? null, codegraphDedup: process.env.CODEGRAPH_EXPLORE_DEDUP ?? null,
    secret: process.env.SECRET_TOKEN ?? null, child: process.env.NAVORI_PI_CHILD_ROLE ?? null } });
const send = (value) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...value }) + "\n");
const sendSlowly = (value) => {
  const text = JSON.stringify({ jsonrpc: "2.0", ...value }) + "\n";
  const cut = Math.floor(text.length / 3);
  process.stdout.write(text.slice(0, cut));
  setTimeout(() => process.stdout.write(text.slice(cut, cut * 2)), 30);
  setTimeout(() => process.stdout.write(text.slice(cut * 2)), 60);
};
if (["ok", "partial", "big"].includes(mode)) fs.writeSync(2, "x".repeat(200000) + "\n"); // a noisy stderr must be drained, never block the server
let buffered = "";
process.stdin.on("data", (chunk) => {
  buffered += chunk;
  for (let at = buffered.indexOf("\n"); at >= 0; at = buffered.indexOf("\n")) {
    const line = buffered.slice(0, at);
    buffered = buffered.slice(at + 1);
    if (line.trim()) handle(JSON.parse(line));
  }
});
process.stdin.on("end", () => process.exit(0));
function handle(message) {
  note({ event: "recv", method: message.method, id: message.id, errorCode: message.error ? message.error.code : undefined,
    params: message.params });
  if (message.method === "initialize" && mode === "noinit") return;
  if (message.method === "initialize") {
    send({ id: message.id, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "fake", version: "1" } } });
    return;
  }
  if (message.method !== "tools/call") return;
  if (mode === "crash") { fs.writeSync(2, "index missing: run codegraph init\n"); process.exit(3); }
  if (mode === "slow") return;
  if (mode === "big") { send({ id: message.id, result: { content: [{ type: "text", text: "é".repeat(100) }] } }); return; }
  const result = { content: [{ type: "text", text: "echo:" + JSON.stringify(message.params.arguments) }] };
  if (mode === "partial") {
    process.stdout.write("starting up, not json\n");
    send({ method: "notifications/message", params: { level: "info", data: "hello" } });
    send({ id: "srv-1", method: "roots/list" });
    sendSlowly({ id: message.id, result });
    return;
  }
  send({ id: message.id, result });
}
`;

const dirs: string[] = [];

/** Shutdown handlers of every child extension a test loaded: they kill the servers it started. */
const shutdowns: Handler[] = [];

afterEach(async () => {
  for (const handler of shutdowns.splice(0)) await handler({ reason: "quit" }, {});
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function scratch(): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-knowledge-")));
  dirs.push(dir);
  return dir;
}

interface RegisteredTool {
  name: string;
  execute: (
    id: string,
    params: unknown,
    signal: AbortSignal,
    update: () => void,
    ctx: { cwd: string },
  ) => Promise<{ isError?: boolean; content: Array<{ text: string }> }>;
}

/** The Rust render's Pi extension with codegraph and engram enabled, so the grants are the product's. */
const knowledgeExtension = (): string =>
  renderedPiExtension({ plugins: { codegraph: { enabled: true }, engram: { enabled: true } } });

/**
 * The rendered extension with a literal replaced, to shorten a limit a case would otherwise have
 * to wait out (a server timeout, the output cap) or to point a tool at a target the client must
 * refuse. Fails loudly when the rendered text no longer holds the literal, so a drifted edit never
 * turns a case into a no-op.
 */
function tuned(edits: ReadonlyArray<readonly [string, string]>): string {
  let source = knowledgeExtension();
  for (const [from, to] of edits) {
    if (!source.includes(from)) throw new Error(`the rendered extension lacks: ${from}`);
    source = source.replace(from, to);
  }
  return source;
}

const CODEGRAPH_SPEC_TAIL = '"tools":["codegraph_explore"],"timeoutMs":60000';

/**
 * `bin/codegraph` and `bin/engram`: Node scripts speaking the fake MCP protocol in `modes`. With
 * `logSpawns` each binary is a shell that records its pid in `<cwd>/pids.log` before it becomes the
 * server, so a spawn is counted even when it is killed before Node boots.
 */
function fakeBin(
  dir: string,
  modes: { codegraph?: string; engram?: string },
  logSpawns = false,
): string {
  const bin = join(dir, "bin");
  mkdirSync(bin, { recursive: true });
  for (const name of ["codegraph", "engram"] as const) {
    const script = FAKE_SERVER.replace("__MODE__", modes[name] ?? "ok");
    const file = join(bin, name);
    if (logSpawns) {
      writeFileSync(join(bin, `${name}.cjs`), script);
      writeFileSync(
        file,
        `#!/bin/sh\necho $$ >> "$PWD/pids.log"\nexec "${process.execPath}" "${join(bin, `${name}.cjs`)}" "$@"\n`,
      );
    } else {
      writeFileSync(file, `#!${process.execPath}\n${script}`);
    }
    chmodSync(file, 0o755);
  }
  return bin;
}

/** The rendered extension loaded as a child of `role`; its knowledge tools by name. */
function child(
  role: string,
  options: {
    source?: string;
    env?: Record<string, string>;
    liveEnv?: Record<string, string>;
  } = {},
): Map<string, RegisteredTool> {
  const tools = new Map<string, RegisteredTool>();
  const collect = new Map<string, Handler[]>();
  load({
    collect,
    source: options.source ?? knowledgeExtension(),
    tools: tools as Map<string, unknown>,
    env: { NAVORI_PI_CHILD_DEPTH: "1", NAVORI_PI_CHILD_ROLE: role, ...options.env },
    ...(options.liveEnv ? { liveEnv: options.liveEnv } : {}),
  });
  // In a child the only shutdown handler is the knowledge client's own.
  if (tools.size && role) shutdowns.push(...(collect.get("session_shutdown") ?? []));
  return tools;
}

/** A reviewer child whose `codegraph` binary behaves as `mode`, on a PATH that holds only the fakes. */
function reviewer(
  dir: string,
  mode: string,
  options: { edits?: ReadonlyArray<readonly [string, string]>; logSpawns?: boolean } = {},
): RegisteredTool {
  const bin = fakeBin(dir, { codegraph: mode }, options.logSpawns);
  const tools = child("reviewer", {
    source: options.edits ? tuned(options.edits) : undefined,
    env: { PATH: `${bin}:${process.env.PATH ?? ""}`, SECRET_TOKEN: "s3cret" },
  });
  return tools.get("navori_codegraph_explore")!;
}

function explore(
  tool: RegisteredTool,
  dir: string,
  params: unknown = { query: "q" },
  signal: AbortSignal = new AbortController().signal,
): ReturnType<RegisteredTool["execute"]> {
  return tool.execute("c", params, signal, () => {}, { cwd: dir });
}

function events(dir: string): Array<Record<string, unknown>> {
  const file = join(dir, "fake.log");
  if (!existsSync(file)) return [];
  return readFileSync(file, "utf8")
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line) as Record<string, unknown>);
}

/** The pids the logging fake binaries recorded, oldest first. */
function spawnedPids(dir: string): number[] {
  const file = join(dir, "pids.log");
  if (!existsSync(file)) return [];
  return readFileSync(file, "utf8")
    .trim()
    .split("\n")
    .map((line) => Number(line));
}

/** Settles on the child's real exit; no clock decides it. */
async function exited(pid: number | undefined): Promise<void> {
  expect(pid).toBeDefined();
  await vi.waitFor(
    () => {
      try {
        process.kill(pid!, 0);
      } catch (cause) {
        if ((cause as NodeJS.ErrnoException).code === "ESRCH") return;
        throw cause;
      }
      throw new Error(`pid ${pid} is still running`);
    },
    { timeout: 5_000 },
  );
}

describe("knowledge client (as the Rust-rendered extension embeds it, against a fake MCP server)", () => {
  // Covers: A1
  it("spawns with the fixed argv and a filtered env, and keeps a model query out of argv", async () => {
    const dir = scratch();
    const result = await explore(reviewer(dir, "ok"), dir, { query: "--dangerous -p /etc" });
    expect(result.isError).toBeUndefined();
    expect(result.content).toEqual([
      {
        type: "text",
        text: `echo:${JSON.stringify({ query: "--dangerous -p /etc", projectPath: dir })}`,
      },
    ]);
    const [start] = events(dir);
    expect(start).toMatchObject({
      event: "start",
      argv: ["serve", "--mcp", "--no-watch", "-p", dir],
      cwd: dir,
    });
    // Only the allowlisted keys reach the server: the parent's secret and child identity do not.
    expect(start!.env).toEqual({
      codegraphTools: "explore",
      codegraphDedup: "0",
      secret: null,
      child: null,
    });
    const call = events(dir).find((e) => e.method === "tools/call");
    expect(call).toMatchObject({
      params: {
        name: "codegraph_explore",
        arguments: { query: "--dangerous -p /etc", projectPath: dir },
      },
    });
    expect(JSON.stringify(start)).not.toContain("dangerous");
  });

  // Covers: A1
  it("survives partial lines, banners, notifications and server requests (answered -32601)", async () => {
    const dir = scratch();
    const result = await explore(reviewer(dir, "partial"), dir, { query: "q" });
    expect(result.content).toEqual([
      { type: "text", text: `echo:${JSON.stringify({ query: "q", projectPath: dir })}` },
    ]);
    expect(events(dir)).toContainEqual(
      expect.objectContaining({ event: "recv", id: "srv-1", errorCode: -32601 }),
    );
    expect(events(dir).map((e) => e.method)).toContain("notifications/initialized");
  });

  // Covers: A1
  it("refuses a tool outside the closed allowlist before any process starts", async () => {
    const dir = scratch();
    // The only way to name another tool is to repoint a registered one: the client must refuse it.
    const bin = fakeBin(dir, {});
    const env = { PATH: `${bin}:${process.env.PATH ?? ""}` };
    const write = child("reviewer", {
      source: tuned([
        [
          '"navori_mem_search":["engram","mem_search"]',
          '"navori_mem_search":["engram","mem_save"]',
        ],
      ]),
      env,
    }).get("navori_mem_search")!;
    const refused = await write.execute(
      "c",
      { query: "x" },
      new AbortController().signal,
      () => {},
      {
        cwd: dir,
      },
    );
    expect(refused.isError).toBe(true);
    expect(refused.content[0]!.text).toBe(
      "Navori refuses engram/mem_save: it is not a read-only tool granted to Pi children.",
    );
    const unknown = child("reviewer", {
      source: tuned([
        [
          '"navori_mem_search":["engram","mem_search"]',
          '"navori_mem_search":["nope","mem_search"]',
        ],
      ]),
      env,
    }).get("navori_mem_search")!;
    const nope = await unknown.execute(
      "c",
      { query: "x" },
      new AbortController().signal,
      () => {},
      {
        cwd: dir,
      },
    );
    expect(nope.isError).toBe(true);
    expect(nope.content[0]!.text).toBe(
      "Navori refuses nope/mem_search: it is not a read-only tool granted to Pi children.",
    );
    expect(events(dir)).toEqual([]);
  });

  // Covers: A1
  it("starts one server for concurrent first calls", async () => {
    const dir = scratch();
    const tool = reviewer(dir, "ok");
    const results = await Promise.all(
      [1, 2, 3, 4].map((n) => explore(tool, dir, { query: `q${n}` })),
    );
    expect(results.map((r) => r.isError)).toEqual([undefined, undefined, undefined, undefined]);
    expect(events(dir).filter((e) => e.event === "start")).toHaveLength(1);
    expect(events(dir).filter((e) => e.method === "initialize")).toHaveLength(1);
  });

  // Covers: A1
  it("reports a crash mid-call as a tool error with the stderr tail, respawns once, then gives up", async () => {
    const dir = scratch();
    const tool = reviewer(dir, "crash");
    const first = await explore(tool, dir);
    expect(first.isError).toBe(true);
    expect(first.content[0]!.text).toBe(
      "codegraph is unavailable: codegraph exited (code 3)\nserver stderr (tail): index missing: run codegraph init. Continue with read/grep/find.",
    );
    expect((await explore(tool, dir)).isError).toBe(true);
    const third = await explore(tool, dir);
    expect(third.content[0]!.text).toBe(
      "codegraph failed repeatedly in this child; continue with read/grep/find.",
    );
    expect(events(dir).filter((e) => e.event === "start")).toHaveLength(2);
  });

  // Covers: A1
  it("times out a silent server, tells it to cancel, and honors an abort signal", async () => {
    const dir = scratch();
    const tool = reviewer(dir, "slow", {
      edits: [[CODEGRAPH_SPEC_TAIL, '"tools":["codegraph_explore"],"timeoutMs":1000']],
    });
    const slow = await explore(tool, dir);
    expect(slow.isError).toBe(true);
    expect(slow.content[0]!.text).toBe(
      "codegraph is unavailable: timed out after 1 s. Continue with read/grep/find.",
    );
    await vi.waitFor(() =>
      expect(events(dir).some((e) => e.method === "notifications/cancelled")).toBe(true),
    );

    const controller = new AbortController();
    const aborted = explore(tool, dir, { query: "q" }, controller.signal);
    setTimeout(() => controller.abort(), 50);
    expect((await aborted).content[0]!.text).toBe(
      "codegraph is unavailable: call aborted. Continue with read/grep/find.",
    );
  });

  // Covers: A1
  it("a server that never answers initialize times out, is killed, and a later call respawns up to the limit", async () => {
    const dir = scratch();
    // The spawns are counted by the fake binary itself, before Node boots: under load the init
    // deadline can kill the server before it writes its `start` line, and a missing pid read as 0
    // made `process.kill(0, 0)` (the whole process group) never throw (#1485).
    const tool = reviewer(dir, "noinit", {
      logSpawns: true,
      edits: [
        [
          CODEGRAPH_SPEC_TAIL,
          '"tools":["codegraph_explore"],"initTimeoutMs":1000,"timeoutMs":60000',
        ],
      ],
    });
    const first = await explore(tool, dir);
    expect(first.isError).toBe(true);
    expect(first.content[0]!.text).toBe(
      "codegraph is unavailable: timed out after 1 s. Continue with read/grep/find.",
    );
    expect(spawnedPids(dir)).toHaveLength(1);
    await exited(spawnedPids(dir)[0]);
    expect((await explore(tool, dir)).isError).toBe(true);
    const third = await explore(tool, dir);
    expect(third.content[0]!.text).toBe(
      "codegraph failed repeatedly in this child; continue with read/grep/find.",
    );
    expect(spawnedPids(dir)).toHaveLength(2);
    await exited(spawnedPids(dir)[1]);
  });

  // Covers: A1
  it("cuts output by bytes without splitting a UTF-8 sequence", async () => {
    const dir = scratch();
    const tool = reviewer(dir, "big", {
      edits: [["const MAX_OUTPUT_BYTES = 65_536;", "const MAX_OUTPUT_BYTES = 7;"]],
    });
    const result = await explore(tool, dir);
    expect(result.isError).toBeUndefined();
    // 7 bytes of 2-byte characters: 3 whole characters (6 bytes), never a half one.
    expect(result.content[0]!.text).toBe("ééé\n[output truncated at 7 bytes]");
  });

  // Covers: A1
  it("turns a missing binary into a clean tool error", async () => {
    const dir = scratch();
    const tools = child("reviewer", { env: { PATH: join(dir, "empty") } });
    const result = await explore(tools.get("navori_codegraph_explore")!, dir);
    expect(result.isError).toBe(true);
    expect(result.content[0]!.text).toBe(
      "codegraph is unavailable: codegraph is not on PATH. Continue with read/grep/find.",
    );
  });

  // Covers: A1
  it("shutdown kills the server and a pending call fails instead of hanging", async () => {
    const dir = scratch();
    const tool = reviewer(dir, "slow");
    const pending = explore(tool, dir);
    await vi.waitFor(() => expect(events(dir).some((e) => e.method === "tools/call")).toBe(true));
    for (const handler of shutdowns.splice(0)) await handler({ reason: "quit" }, {});
    const result = await pending;
    expect(result.isError).toBe(true);
    expect(result.content[0]!.text).toBe(
      "codegraph is unavailable: shut down. Continue with read/grep/find.",
    );
  });
});

describe("the fixed server table", () => {
  /** The table the rendered extension carries: a JSON literal on one line. */
  function literal(name: string): unknown {
    const line = knowledgeExtension()
      .split("\n")
      .find((candidate) => candidate.startsWith(`const ${name}`));
    if (line === undefined) throw new Error(`the rendered extension has no ${name}`);
    return JSON.parse(line.slice(line.indexOf("= ") + 2).replace(/;$/, ""));
  }

  // Covers: A1
  it("spawns exactly the read-only argv, never a write tool or a model-controlled flag", () => {
    const servers = literal("KNOWLEDGE_SERVERS");
    expect(servers).toEqual({
      codegraph: {
        command: "codegraph",
        args: ["serve", "--mcp", "--no-watch", "-p", "{cwd}"],
        env: { CODEGRAPH_MCP_TOOLS: "explore", CODEGRAPH_EXPLORE_DEDUP: "0" },
        tools: ["codegraph_explore"],
        timeoutMs: 60000,
      },
      engram: {
        command: "engram",
        args: ["mcp", "--tools=mem_search,mem_get_observation"],
        env: {},
        tools: ["mem_search", "mem_get_observation"],
        timeoutMs: 15000,
      },
    });
    expect(JSON.stringify(servers)).not.toContain("mem_save");
    expect(Object.keys(literal("KNOWLEDGE_TARGETS") as object)).toEqual([
      "navori_codegraph_explore",
      "navori_mem_search",
      "navori_mem_get_observation",
    ]);
  });
});

describe("the extension registers the granted tools only in a child", () => {
  // Covers: A1
  it("grants per role, registers nothing in the parent, and runs the tool through the serialized client", async () => {
    expect([...child("auditor").keys()].sort()).toEqual([
      "navori_codegraph_explore",
      "navori_mem_get_observation",
      "navori_mem_search",
    ]);
    expect([...child("architect").keys()]).toEqual(["navori_codegraph_explore"]);
    expect(child("scribe").size).toBe(0);
    expect(child("publisher").size).toBe(0);
    // The parent only owns navori_subagent: no knowledge tool is registered there.
    expect([...child("", { env: { NAVORI_PI_CHILD_DEPTH: "" } }).keys()]).toEqual([
      "navori_subagent",
    ]);

    const dir = scratch();
    const bin = fakeBin(dir, {});
    const tools = child("reviewer", { env: { PATH: `${bin}:${process.env.PATH ?? ""}` } });
    const found = await tools
      .get("navori_codegraph_explore")!
      .execute(
        "c1",
        { query: "login flow", maxFiles: 3, injected: "-p /etc" },
        new AbortController().signal,
        () => {},
        { cwd: dir },
      );
    // Unknown keys are dropped and projectPath is forced to the child's own cwd.
    expect(found.isError).toBeUndefined();
    expect(found.content[0]!.text).toBe(
      `echo:${JSON.stringify({ query: "login flow", maxFiles: 3, projectPath: dir })}`,
    );
    const memory = await tools
      .get("navori_mem_search")!
      .execute(
        "c2",
        { query: "auth", response_format: "compact" },
        new AbortController().signal,
        () => {},
        { cwd: dir },
      );
    expect(memory.content[0]!.text).toBe('echo:{"query":"auth","response_format":"compact"}');
    const starts = events(dir).filter((e) => e.event === "start");
    expect(starts.map((s) => s.argv)).toEqual([
      ["serve", "--mcp", "--no-watch", "-p", dir],
      ["mcp", "--tools=mem_search,mem_get_observation"],
    ]);
  });

  // Covers: A1
  it("re-checks the grant in execute() and fails cleanly without the binary", async () => {
    const dir = scratch();
    const live: Record<string, string> = {};
    const tools = child("reviewer", { env: { PATH: join(dir, "empty") }, liveEnv: live });
    const missing = await explore(tools.get("navori_codegraph_explore")!, dir, { query: "x" });
    expect(missing.isError).toBe(true);
    expect(missing.content[0]!.text).toBe(
      "codegraph is unavailable: codegraph is not on PATH. Continue with read/grep/find.",
    );

    // The role changed after registration (tool_call has no default-deny): the tool is refused, not run.
    live.NAVORI_PI_CHILD_ROLE = "architect";
    const refused = await tools
      .get("navori_mem_search")!
      .execute("c", { query: "x" }, new AbortController().signal, () => {}, { cwd: dir });
    expect(refused.isError).toBe(true);
    expect(refused.content[0]!.text).toBe(
      "Navori role architect is not granted navori_mem_search.",
    );
  });
});
