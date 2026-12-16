import {
  appendFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { EventEmitter } from "node:events";
import { stripTypeScriptTypes } from "node:module";
import { PassThrough } from "node:stream";
import { runInNewContext } from "node:vm";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PINNED_PI_VERSION } from "./fixtures/pinned-pi-version.ts";
import { minimalConfig, renderInto } from "../../../__tests__/helpers/rust-render.ts";
import { load as loadExtension } from "./fixtures/load-extension.ts";
import { piDocsRuntimeAdmissions } from "./helpers/pi-docs.ts";
import { renderedPiExtension } from "./helpers/pi-extension.ts";
import { piWritten } from "./helpers/pi-run.ts";

interface Tool {
  execute: (
    id: string,
    params: { role: string; task: string; feature?: string },
    signal: AbortSignal,
    onUpdate: () => void,
    context: { cwd: string; isProjectTrusted: () => boolean; model: object },
  ) => Promise<{ details: { role: string } }>;
}
interface Spawned {
  args: string[];
  child: FakeChild;
}

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** A fresh scratch directory, removed after the case. */
function scratchDir(label: string): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), `navori-pi-${label}-`)));
  dirs.push(dir);
  return dir;
}

/** The Pi-only config the cases render, with `plugins` and any other top-level field on top. */
const piConfig = (
  plugins: Record<string, { enabled: boolean }>,
  extra: Record<string, unknown> = {},
): Record<string, unknown> =>
  minimalConfig({
    name: "pi-plugins",
    engines: ["pi"],
    qualityGate: { fast: "bun test", full: "bun test" },
    plugins,
    ...extra,
  });

/** Runs `render` with Pi's agent directory (where its global MCP config lives) pointed at `agentDir`. */
function withAgentDir<T>(agentDir: string, render: () => T): T {
  const previous = process.env.PI_CODING_AGENT_DIR;
  process.env.PI_CODING_AGENT_DIR = agentDir;
  try {
    return render();
  } finally {
    if (previous === undefined) delete process.env.PI_CODING_AGENT_DIR;
    else process.env.PI_CODING_AGENT_DIR = previous;
  }
}

/** A child process stand-in that only exposes what the extension touches. */
class FakeChild extends EventEmitter {
  readonly pid = 1;
  readonly stdin = new PassThrough();
  readonly stdout = new PassThrough();
  readonly stderr = new PassThrough();
  kill = vi.fn();
}

/** Loads the rendered extension against stubs: no Pi, no MCP server, no credentials. */
function load(source: string): {
  tool: Tool;
  children: Spawned[];
} {
  const children: Spawned[] = [];
  let registered: Tool | undefined;
  const sandbox = {
    exports: {} as { default?: (pi: unknown) => void },
    require: (id: string): unknown => {
      if (id === "node:child_process") {
        return {
          spawn: (program: string, args: string[]): FakeChild => {
            const child = new FakeChild();
            if (program !== "navori") children.push({ args, child });
            else {
              // The handoff preflight answers ok immediately; only `pi` spawns are recorded.
              child.stdout.write(JSON.stringify({ status: "ok", feature: args[2] }));
              setImmediate(() => child.emit("close", 0));
            }
            return child;
          },
        };
      }
      if (id === "@earendil-works/pi-ai") return { Type: new Proxy({}, { get: () => () => ({}) }) };
      if (id === "@earendil-works/pi-coding-agent") {
        return { VERSION: PINNED_PI_VERSION, defineTool: (value: unknown) => value };
      }
      return id === "node:path" ? { join } : { existsSync, readFileSync, statSync };
    },
    process: {
      env: {},
      platform: "win32",
      versions: { node: "22.19.0" },
      stderr: { write: () => true },
    },
    Buffer,
    setTimeout,
    clearTimeout,
  };
  runInNewContext(
    stripTypeScriptTypes(source)
      .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
      .replace("export default function", "exports.default = function"),
    sandbox,
  );
  sandbox.exports.default?.({
    on: () => {},
    registerTool: (value: Tool) => {
      registered = value;
    },
  });
  return { tool: registered!, children };
}

function run(tool: Tool, dir: string, role: string): ReturnType<Tool["execute"]> {
  return tool.execute(
    "c",
    { role, task: "Do the scoped work", feature: "pi_first" },
    new AbortController().signal,
    () => {},
    { cwd: dir, isProjectTrusted: () => true, model: { provider: "p", id: "m" } },
  );
}

/** The warning Pi's render gives for an MCP server of a plugin that Pi's MCP config does not hold. */
const NOT_CONFIGURED =
  "Pi MCP server engram (plugin engram) is not configured in Pi's MCP config. Register it with: pi mcp add engram [-l] -- <command> <args...> (add --env KEY=<value> if it needs credentials). Navori does not write Pi MCP config.";

describe("Pi MCP in children", () => {
  // Covers: R10
  it("native MCP role grants include indirect access", async () => {
    const dir = scratchDir("plugins");
    const agentDir = scratchDir("plugins-home");
    const fixtures = new Map<string, string>([
      [join(dir, ".pi/mcp.json"), '{"mcpServers":{"project":{"command":"fixture"}}}\n'],
      [join(dir, ".pi/auth.json"), '{"fake":"project-auth-sentinel"}\n'],
      [join(agentDir, "mcp.json"), '{"mcpServers":{"parent":{"command":"personal"}}}\n'],
      [join(agentDir, "auth.json"), '{"fake":"global-auth-sentinel"}\n'],
    ]);
    for (const [path, content] of fixtures) {
      if (path.startsWith(agentDir)) writeFileSync(path, content);
    }

    // An enabled MCP plugin injecting prose into Pi roles is diagnosed at render time unless knowledge tools cover it.
    const harness = withAgentDir(agentDir, () =>
      renderInto(dir, piConfig({ engram: { enabled: true } }), {
        ".pi/mcp.json": fixtures.get(join(dir, ".pi/mcp.json"))!,
        ".pi/auth.json": fixtures.get(join(dir, ".pi/auth.json"))!,
      }),
    );
    // The roles engram reaches are covered by the navori read-only knowledge tools: no diagnostic
    // for them, and the orchestrator is not a Pi child role: no false diagnostic for it either.
    expect(harness.warnings).toEqual([NOT_CONFIGURED]);

    // Every child carries --no-mcp, allowlisted or not: --tools alone does not remove MCP.
    const { tool, children } = load(harness.read(".pi/extensions/navori.ts"));
    for (const role of ["scout", "implementer", "reviewer"]) {
      const pending = run(tool, dir, role);
      await vi.waitFor(() => expect(children.length).toBeGreaterThan(0));
      const { args, child } = children.at(-1)!;
      expect(args).toContain("--no-mcp");
      expect(args).toContain("--tools");
      // The navori read-only tools ride in --tools (Pi filters extension tools by it); never a write tool.
      const tools = args[args.indexOf("--tools") + 1]!.split(",");
      expect(tools).toEqual(
        expect.arrayContaining(["navori_mem_search", "navori_mem_get_observation"]),
      );
      expect(tools.some((name) => /mem_save|^mcp/.test(name))).toBe(false);
      child.stdout.write(`${JSON.stringify({ type: "agent_settled" })}\n`);
      child.emit("close", 0);
      await pending;
      children.length = 0;
    }

    // A role asking for direct, discovery or codemode MCP access is rejected before spawning.
    const path = join(dir, ".pi/agents/scout.md");
    for (const wanted of ["mcp__engram__mem_search", "mcp__engram__*", "codemode"]) {
      writeFileSync(
        path,
        readFileSync(path, "utf8").replace(/^(tools: \[.*)\]$/m, `$1,"${wanted}"]`),
      );
      await expect(run(tool, dir, "scout")).rejects.toThrow(
        wanted === "codemode"
          ? /Unknown or missing Pi role tool mapping: scout/
          : /scout requires MCP tools .* is unavailable.*--no-mcp/,
      );
      writeFileSync(path, readFileSync(path, "utf8").replace(`,"${wanted}"]`, "]"));
    }
    expect(children).toEqual([]);

    // User MCP config and credentials stay byte-for-byte; the grant stays deferred with a reason.
    for (const [file, content] of fixtures) expect(readFileSync(file, "utf8")).toBe(content);
    const grants = piDocsRuntimeAdmissions().find((row) => row.id === "child-mcp-grants");
    expect(grants).toMatchObject({ decision: "deferred" });
    expect(grants?.text).toMatch(/connects every enabled MCP server/);
  });
});

describe("Pi MCP server diagnosis", () => {
  const SECRET = "sk-secret-sentinel";

  /** Renders with the engram plugin against the given Pi MCP config files; returns MCP warnings. */
  function diagnose(
    globalJson?: string,
    projectJson?: string,
  ): { warnings: string[]; agentDir: string } {
    const dir = scratchDir("mcp");
    const agentDir = scratchDir("mcp-home");
    if (globalJson !== undefined) writeFileSync(join(agentDir, "mcp.json"), globalJson);
    const harness = withAgentDir(agentDir, () =>
      renderInto(
        dir,
        piConfig({ engram: { enabled: true } }),
        projectJson === undefined ? {} : { ".pi/mcp.json": projectJson },
      ),
    );
    const files = [join(agentDir, "mcp.json"), join(dir, ".pi/mcp.json")].map((f) =>
      existsSync(f) ? readFileSync(f, "utf8") : "",
    );
    // The files are never rewritten.
    expect(files).toEqual([globalJson ?? "", projectJson ?? ""]);
    return {
      warnings: harness.warnings.filter((w) => /Pi MCP server|Could not read/.test(w)),
      agentDir,
    };
  }

  // Covers: R13
  it("missing mcp server diagnosed without echo", () => {
    const { warnings } = diagnose(
      `{"mcpServers":{"other":{"command":"x","env":{"TOKEN":"${SECRET}"}}}}`,
    );
    expect(warnings).toEqual([NOT_CONFIGURED]);
  });

  // Covers: R13
  it("a configured and enabled server passes, with - and _ equivalent", () => {
    expect(diagnose('{"mcpServers":{"engram":{"command":"x"}}}').warnings).toEqual([]);
    expect(diagnose('{"mcpServers":{"engram":{"command":"x","enabled":true}}}').warnings).toEqual(
      [],
    );
  });

  // Covers: R13
  it("a disabled server is flagged", () => {
    const { warnings } = diagnose(
      `{"mcpServers":{"engram":{"command":"x","enabled":false,"env":{"T":"${SECRET}"}}}}`,
    );
    expect(warnings).toEqual([
      "Pi MCP server engram (plugin engram) is disabled in Pi's MCP config. Register it with: pi mcp add engram [-l] -- <command> <args...> (add --env KEY=<value> if it needs credentials). Navori does not write Pi MCP config.",
    ]);
  });

  // Covers: R13
  it("a server only in the project file is effective only if trusted", () => {
    const { warnings } = diagnose(undefined, '{"mcpServers":{"engram":{"command":"x"}}}');
    expect(warnings).toEqual([
      "Pi MCP server engram (plugin engram) is configured only in .pi/mcp.json: it takes effect only if you trust the project (/trust).",
    ]);
  });

  // Covers: R13
  it("malformed json is handled without a crash or echo", () => {
    const { warnings, agentDir } = diagnose(`{"mcpServers": {"engram": ${SECRET} oops`);
    expect(warnings).toEqual([
      `Could not read ${join(agentDir, "mcp.json")}; check its JSON.`,
      NOT_CONFIGURED,
    ]);
  });
});

describe("Pi MCP check at session start", () => {
  const SECRET = "mcp-runtime-secret-sentinel";

  /** Runs every `session_start` handler of the parent extension and returns the notices shown. */
  async function sessionStart(opts: {
    projectJson?: string;
    trusted: boolean;
    throwOnTrust?: boolean;
    child?: boolean;
  }): Promise<string[]> {
    const dir = scratchDir("mcp-rt");
    const agentDir = scratchDir("mcp-rt-home");
    mkdirSync(join(dir, ".pi"));
    if (opts.projectJson !== undefined) writeFileSync(join(dir, ".pi/mcp.json"), opts.projectJson);
    const handlers: Array<(event: unknown, ctx: unknown) => Promise<void> | void> = [];
    const notices: string[] = [];
    const sandbox = {
      exports: {} as { default?: (pi: unknown) => void },
      require: (id: string): unknown => {
        if (id === "node:child_process") {
          // The context injector's `navori` call fails fast; it is irrelevant here.
          return {
            spawn: (): FakeChild => {
              const child = new FakeChild();
              setImmediate(() => child.emit("close", 1));
              return child;
            },
          };
        }
        if (id === "@earendil-works/pi-ai")
          return { Type: new Proxy({}, { get: () => () => ({}) }) };
        if (id === "@earendil-works/pi-coding-agent") {
          return { VERSION: PINNED_PI_VERSION, defineTool: (value: unknown) => value };
        }
        return id === "node:path"
          ? { join }
          : { readFileSync, existsSync, appendFileSync, lstatSync, readlinkSync };
      },
      process: {
        env: {
          PI_CODING_AGENT_DIR: agentDir,
          ...(opts.child ? { NAVORI_PI_CHILD_DEPTH: "1" } : {}),
        },
        platform: "linux",
        versions: { node: "22.19.0" },
        stderr: { write: () => true },
      },
      Buffer,
      setTimeout,
      clearTimeout,
    };
    runInNewContext(
      stripTypeScriptTypes(renderedPiExtension({ plugins: { engram: { enabled: true } } }))
        .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
        .replace("export default function", "exports.default = function"),
      sandbox,
    );
    sandbox.exports.default?.({
      on: (name: string, handler: (event: unknown, ctx: unknown) => Promise<void> | void) => {
        if (name === "session_start") handlers.push(handler);
      },
      registerTool: () => {},
    });
    const ctx = {
      cwd: dir,
      isProjectTrusted: () => {
        if (opts.throwOnTrust) throw new Error(SECRET);
        return opts.trusted;
      },
      ui: { notify: (message: string) => notices.push(message) },
    };
    for (const handler of handlers) await handler({}, ctx);
    return notices;
  }

  // Covers: R13
  it("untrusted project mcp server reported at session start", async () => {
    const project = '{"mcpServers":{"engram":{"command":"x","env":{"T":"' + SECRET + '"}}}}';
    const notices = await sessionStart({ projectJson: project, trusted: false });
    const mcp = notices.filter((n) => /Pi MCP server/.test(n));
    expect(mcp).toEqual([
      "Pi MCP server engram is configured only in .pi/mcp.json and is not effective: the project is not trusted (/trust).",
    ]);
    // Trusted projects and children stay silent.
    expect(await sessionStart({ projectJson: project, trusted: true })).toEqual([]);
    expect(await sessionStart({ projectJson: project, trusted: false, child: true })).toEqual([]);
  });

  // Covers: R13, R15
  it("runtime mcp check failure stays silent", async () => {
    expect(await sessionStart({ trusted: false, throwOnTrust: true })).toEqual([]);
    expect(
      await sessionStart({
        projectJson: '{"mcpServers": {"engram": ' + SECRET + " oops",
        trusted: false,
      }),
    ).toEqual([]);
  });
});

describe("Pi plugin projection", () => {
  /** A project directory rendered for the given engines and plugin switches. */
  function render(engines: string[], plugins: Record<string, { enabled: boolean }>) {
    const dir = scratchDir("plugins");
    const harness = renderInto(dir, piConfig(plugins, { engines }));
    return { dir, harness };
  }
  const read = (dir: string, rel: string): string => readFileSync(join(dir, rel), "utf8");
  interface ManifestHook {
    script: string;
    path: string;
    on: string;
    tools?: string[];
    scope: string;
    class: string;
    interactive: boolean;
    timeoutMs: number;
  }
  const hooks = (dir: string): ManifestHook[] =>
    (JSON.parse(read(dir, ".pi/navori.json")) as { hooks: ManifestHook[] }).hooks;
  /** The role file's `tools:` entries. */
  const roleTools = (dir: string, role: string): string[] =>
    JSON.parse(/^tools: (\[.*\])$/m.exec(read(dir, `.pi/agents/${role}.md`))![1]!) as string[];
  const GH_COMMENTS = "GitHub comments and reviews (`gh`)";

  // Covers: R12
  it("plugin skills and prose projected since codex absent", () => {
    const { dir } = render(["pi"], { gh: { enabled: true }, tgrep: { enabled: true } });
    // The comment contract extends the `publish` skill (the publisher role is retired, spec 0075 R9).
    expect(read(dir, ".agents/skills/publish/SKILL.md")).toContain(GH_COMMENTS);
    // Plugin protocol blocks ride in the context file Pi writes.
    expect(read(dir, "AGENTS.md")).toContain("Textual provider: tgrep");
  });

  // Covers: R12
  it("with codex active nothing the codex owns is duplicated", () => {
    const { dir, harness } = render(["pi", "codex"], {
      gh: { enabled: true },
      tgrep: { enabled: true },
    });
    // Codex owns the shared skill root and AGENTS.md: the Pi pass writes neither.
    const piPaths = piWritten(harness.run).map((entry) => entry.path);
    expect(piPaths.filter((path) => path.startsWith(".agents/") || path === "AGENTS.md")).toEqual(
      [],
    );
    // Pi's own executable copies remain Pi's.
    expect(existsSync(join(dir, ".pi/navori/scripts/guard-search-routing.sh"))).toBe(true);
  });

  // Covers: R12
  it("plugin hook placed under .pi/navori and declared in the manifest", () => {
    const { dir } = render(["pi"], { gh: { enabled: true }, tgrep: { enabled: true } });
    expect(hooks(dir).find((hook) => hook.script === "guard-destructive")).toEqual({
      script: "guard-destructive",
      path: ".pi/navori/hooks/guard-destructive.sh",
      on: "tool_call",
      tools: ["bash"],
      scope: "all",
      class: "enforced",
      interactive: true,
      timeoutMs: 15000,
    });
    // The tgrep lane rides inside Pi's guard copy and the script it sources is installed beside it.
    expect(read(dir, ".pi/navori/hooks/guard-destructive.sh")).toContain("tgrep-search-lane");
    expect(existsSync(join(dir, ".pi/navori/scripts/guard-search-routing.sh"))).toBe(true);
    expect(statSync(join(dir, ".pi/navori/scripts/guard-search-routing.sh")).mode & 0o111).not.toBe(
      0,
    );
    // The plugin script is sourced by the guard, never a bridge row of its own.
    expect(hooks(dir).map((hook) => hook.path)).not.toContain(
      ".pi/navori/scripts/guard-search-routing.sh",
    );
  });

  // Covers: R12
  it("disabling a plugin prunes its Pi outputs", () => {
    const { dir } = render(["pi"], { gh: { enabled: true }, tgrep: { enabled: true } });
    expect(read(dir, ".agents/skills/publish/SKILL.md")).toContain(GH_COMMENTS);
    renderInto(dir, piConfig({ gh: { enabled: false }, tgrep: { enabled: false } }));
    expect(existsSync(join(dir, ".pi/navori/scripts/guard-search-routing.sh"))).toBe(false);
    expect(read(dir, ".agents/skills/publish/SKILL.md")).not.toContain(GH_COMMENTS);
    expect(read(dir, ".pi/navori/hooks/guard-destructive.sh")).not.toContain("tgrep-search-lane");
    expect(hooks(dir).map((hook) => hook.path)).toContain(".pi/navori/hooks/guard-destructive.sh");
  });

  // Covers: R12
  it("the tgrep lane is projected and executed by the bridge", async () => {
    const { dir } = render(["pi"], { tgrep: { enabled: true } });
    expect(existsSync(join(dir, ".pi/navori/scripts/guard-search-routing.sh"))).toBe(true);
    expect(read(dir, ".pi/navori/hooks/guard-destructive.sh")).toContain("tgrep-search-lane");
    const bin = join(dir, "bin");
    mkdirSync(bin);
    writeFileSync(
      join(bin, "tgrep"),
      "#!/bin/sh\nprintf 'Index status for /x\\n  Server:     running\\n'\n",
      { mode: 0o755 },
    );
    const tools = loadExtension({ env: { PATH: `${bin}:/usr/bin:/bin` } });
    const ctx = { cwd: dir, sessionManager: { getSessionId: () => "s" } };
    const event = (command: string) => ({ toolName: "bash", toolCallId: "c", input: { command } });
    const blocked = (await tools.get("tool_call")!(event('grep -rn "foo" src/'), ctx)) as {
      block: boolean;
      reason: string;
    };
    expect(blocked.block).toBe(true);
    expect(blocked.reason).toContain("tgrep search");
    expect(await tools.get("tool_call")!(event("git status"), ctx)).toBeUndefined();
  });

  // Covers: R12
  it("an MCP plugin's prose reaches a child role naming the navori tools it really holds", () => {
    const { dir } = render(["pi"], { engram: { enabled: true } });
    const reviewer = read(dir, ".pi/agents/reviewer.md");
    expect(reviewer).toContain("`navori_mem_search`");
    expect(reviewer).toContain("`navori_mem_get_observation`");
    expect(reviewer).not.toContain("`mem_search`");
    expect(reviewer).not.toContain("`mem_get_observation`");
    // The rendered role list and the rendered extension agree, and neither carries a write tool.
    expect(reviewer).toMatch(/^tools: \[.*"navori_mem_search".*\]$/m);
    expect(read(dir, ".pi/extensions/navori.ts")).toContain('"navori_mem_search"');
    expect(read(dir, ".pi/agents/auditor.md")).not.toMatch(/^tools: .*mem_save/m);
  });

  // Covers: R12
  it("grants derive from the same sources as Claude, intersected with the read-only table", () => {
    /** The knowledge tools each role's rendered tool list holds, sorted. */
    const grants = (dir: string): Record<string, string[]> =>
      Object.fromEntries(
        ["scout", "implementer", "reviewer", "auditor", "architect"].map((role) => [
          role,
          roleTools(dir, role)
            .filter((name) => name.startsWith("navori_"))
            .sort(),
        ]),
      );
    const all = ["navori_codegraph_explore", "navori_mem_get_observation", "navori_mem_search"];
    const both = render(["pi"], { codegraph: { enabled: true }, engram: { enabled: true } });
    expect(grants(both.dir)).toEqual({
      scout: all,
      implementer: all,
      reviewer: all,
      auditor: all,
      architect: ["navori_codegraph_explore"],
    });
    // The rendered extension grants the same tools per role.
    const extension = read(both.dir, ".pi/extensions/navori.ts");
    const granted = (role: string): string[] => {
      const set = new RegExp(`^  ${role}: new Set\\((\\[.*\\])\\),$`, "m").exec(extension)![1]!; // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp -- `role` is a literal role name written in this test
      return (JSON.parse(set) as string[]).filter((name) => name.startsWith("navori_")).sort();
    };
    expect(["scout", "implementer", "reviewer", "auditor", "architect"].map(granted)).toEqual([
      all,
      all,
      all,
      all,
      ["navori_codegraph_explore"],
    ]);
    // A role outside the grant has no knowledge tool: scribe is a child role of the extension only.
    expect(granted("scribe")).toEqual([]);
    // No write tool exists anywhere in the grants, whatever the Claude grant says (auditor holds mem_save there).
    expect(JSON.stringify(grants(both.dir))).not.toContain("mem_save");
    for (const role of ["scout", "implementer", "reviewer", "auditor", "architect", "scribe"]) {
      expect(granted(role).join(",")).not.toContain("mem_save");
    }
    // Publisher is retired (spec 0075 R9): no grant and no role file.
    expect(extension).not.toMatch(/^  publisher: new Set/m);
    expect(existsSync(join(both.dir, ".pi/agents/publisher.md"))).toBe(false);
    // A disabled plugin grants nothing, even when a core role's own frontmatter names its tools (scout does).
    const onlyCodegraph = grants(render(["pi"], { codegraph: { enabled: true } }).dir);
    expect(onlyCodegraph.scout).toEqual(["navori_codegraph_explore"]);
    expect(onlyCodegraph.reviewer).toEqual(["navori_codegraph_explore"]);
    expect(grants(render(["pi"], {}).dir)).toEqual({
      scout: [],
      implementer: [],
      reviewer: [],
      auditor: [],
      architect: [],
    });
  });

  // Covers: R12
  it("acli and gh comment contracts land in the rendered publish skill", () => {
    const { dir } = render(["pi"], { acli: { enabled: true }, gh: { enabled: true } });
    const publish = read(dir, ".agents/skills/publish/SKILL.md");
    expect(publish).toContain(GH_COMMENTS);
    expect(publish).toContain("acli");
  });

  it("conditions orchestrator plugin sub-blocks on harness.sessionState (#1579)", () => {
    const orchestrator = (harness: Record<string, unknown>): string => {
      const dir = scratchDir("session-state");
      renderInto(dir, piConfig({ engram: { enabled: true } }, { harness }));
      return read(dir, ".pi/navori/orchestrator.md");
    };
    const absent = orchestrator({});
    expect(absent).toBe(orchestrator({ sessionState: true }));
    expect(absent).toContain("history.md");
    const off = orchestrator({ sessionState: false });
    expect(off).toContain("mem_session_summary");
    expect(off).not.toContain("history.md");
    for (const out of [absent, off]) expect(out).not.toContain("navori:if");
  });
});
