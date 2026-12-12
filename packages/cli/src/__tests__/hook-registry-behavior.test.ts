import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { expandHookIncludes } from "../lib/render/hook-includes.ts";
import { buildClaudeSettings } from "../engines/claude/build-settings.ts";
import { getCoreRoot, listBundledPluginIds } from "../lib/render/bundled-assets.ts";
import { loadPlugin } from "../lib/config/plugins.ts";
import { NavoriConfigSchema, type NavoriConfig } from "../lib/config/schema.ts";

/**
 * The hooks the harness REGISTERS still resolve to a source asset, and the two
 * blocking/advisory behaviours that used to be asserted next to the audit
 * recorder keep their exit code and output (spec 0039 R25, R26).
 *
 * It reads the REGISTRY, not a directory listing: what matters is what
 * `settings.json` wires up, whether it comes from core, from a plugin's
 * `hooks[]`, or from a `settingsFragment` that merges hooks in directly.
 */

/** A config that turns on every optional hook, so nothing escapes by being off. */
function fullConfig(pluginIds: string[]): NavoriConfig {
  return NavoriConfigSchema.parse({
    name: "fx",
    engines: ["claude"],
    preset: "custom",
    branchBase: "main",
    qualityGate: { fast: "pnpm test", full: "pnpm test" },
    // `verifyOnStop` gates `stop-verify-reminder.sh`, which is opt-in and would
    // otherwise never appear in a settings object built from a default config.
    hooks: { verifyOnStop: true, modelAdvisor: true },
    // `plan-gate.sh` is only registered under `harness.planTiers` (spec 0032).
    harness: { planTiers: true },
    plugins: Object.fromEntries(pluginIds.map((id) => [id, { enabled: true }])),
  });
}

/** Every `command` string under `settings.hooks`, whatever its event shape. */
function registeredCommands(settings: Record<string, unknown>): string[] {
  const out: string[] = [];
  const walk = (node: unknown): void => {
    if (Array.isArray(node)) {
      for (const item of node) walk(item);
      return;
    }
    if (!node || typeof node !== "object") return;
    const record = node as Record<string, unknown>;
    if (typeof record.command === "string") out.push(record.command);
    for (const value of Object.values(record)) walk(value);
  };
  walk(settings.hooks);
  return out;
}

describe("every registered hook resolves to a source asset", () => {
  it("exits capture-start before the historical handoff recorder and stamp", () => {
    const hook = expandHookIncludes(
      readFileSync(join(getCoreRoot(), "core-assets/hooks/subagent-stop-handoff.sh"), "utf-8"),
    );
    const exit = hook.indexOf('[ "${2:-}" != capture-start ] || exit 0');
    expect(exit).toBeGreaterThan(hook.indexOf("nv_engine=codex"));
    expect(exit).toBeLessThan(hook.indexOf("navori_handoff_key="));
  });

  const pluginIds = listBundledPluginIds();
  const plugins = pluginIds.map((id) => loadPlugin(id));
  const settings = buildClaudeSettings(fullConfig(pluginIds), plugins);
  const commands = registeredCommands(settings);

  /** `bash "$CLAUDE_PROJECT_DIR/.claude/hooks/x.sh"` → `x.sh`. */
  const scriptNames = [
    ...new Set(
      commands
        .map((c) => /\.claude\/(?:hooks|scripts)\/([A-Za-z0-9._-]+\.sh)/.exec(c)?.[1])
        .filter((n): n is string => Boolean(n)),
    ),
  ].sort();

  /** Where each registered script's SOURCE asset lives (`scriptAssets[].src` is absolute). */
  function sourcePath(name: string): string | null {
    const core = join(getCoreRoot(), "core-assets/hooks", name);
    if (existsSync(core)) return core;
    for (const plugin of plugins) {
      const script = plugin.scriptAssets.find((s) => basename(s.dest) === name);
      if (script && existsSync(script.src)) return script.src;
    }
    return null;
  }

  it("registers the hooks this harness is known to wire", () => {
    // A guard on the guard: if the extraction regex ever stops matching, every
    // assertion below would pass over an EMPTY list.
    expect(scriptNames.length).toBeGreaterThanOrEqual(12);
    expect(scriptNames).toContain("guard-destructive.sh");
    // Covers: R25 — the gate that can deny a dispatch stays registered.
    expect(scriptNames).toContain("plan-gate.sh");
    // The retired audit hooks are never wired again.
    expect(scriptNames.filter((n) => n.startsWith("audit-mode-"))).toEqual([]);
  });

  it("resolves every registered hook to a source asset", () => {
    const unresolved = scriptNames.filter((name) => sourcePath(name) === null);
    expect(unresolved, "registered hooks with no source asset on disk").toEqual([]);
  });
});

describe("spec 0039 hook behavior (R25, R26)", () => {
  const HOOKS = join(getCoreRoot(), "core-assets/hooks");
  let root: string;

  function install(name: string): string {
    const path = join(root, `installed-${name}`);
    writeFileSync(path, expandHookIncludes(readFileSync(join(HOOKS, name), "utf-8")));
    chmodSync(path, 0o755);
    return path;
  }

  function run(script: string, input: string, extraPath = ""): { out: string; code: number } {
    try {
      const out = execFileSync("bash", [script], {
        input,
        encoding: "utf-8",
        cwd: root,
        env: {
          ...process.env,
          CLAUDE_PROJECT_DIR: root,
          TMPDIR: root,
          PATH: `${extraPath}${extraPath ? ":" : ""}${dirname(process.execPath)}:/usr/bin:/bin`,
        },
      });
      return { out, code: 0 };
    } catch (err) {
      const e = err as { stdout?: string; status?: number };
      return { out: e.stdout ?? "", code: e.status ?? -1 };
    }
  }

  /** A fake `navori` whose `plan gate` exits with `code` after draining stdin. */
  function fakeNavori(code: number): string {
    const bin = join(root, `bin${code}`);
    mkdirSync(bin, { recursive: true });
    writeFileSync(
      join(bin, "navori"),
      `#!${process.execPath}\nrequire("node:fs").readFileSync(0);\nprocess.exit(${code});\n`,
    );
    chmodSync(join(bin, "navori"), 0o755);
    return bin;
  }

  const gatePayload = (): string =>
    JSON.stringify({
      session_id: "sess1",
      cwd: root,
      tool_input: { subagent_type: "implementer" },
    });

  beforeEach(() => {
    root = mkdtempSync(join(tmpdir(), "navori-0039-"));
    const named = join(root, "fx");
    mkdirSync(named);
    root = named;
  });
  afterEach(() => {
    rmSync(dirname(root), { recursive: true, force: true });
  });

  // Covers: R25
  it("plan-gate keeps exit 2 when the gate blocks", () => {
    expect(run(install("plan-gate.sh"), gatePayload(), fakeNavori(2)).code).toBe(2);
  });

  // Covers: R25
  it("plan-gate keeps exit 0 when the gate allows", () => {
    expect(run(install("plan-gate.sh"), gatePayload(), fakeNavori(0)).code).toBe(0);
  });

  const stopPayload = (): string => JSON.stringify({ session_id: "sess1", cwd: root });
  function handoff(body: string): void {
    mkdirSync(join(root, ".claude", "progress"), { recursive: true });
    writeFileSync(join(root, ".claude", "progress", "impl_f.md"), body);
  }

  // Covers: R26
  it("subagent-stop-handoff warns once per (path, content) and again when content changes", () => {
    const hook = install("subagent-stop-handoff.sh");
    handoff("# report\n\nwork done\n");
    expect(run(hook, stopPayload()).out).toContain("systemMessage");
    expect(run(hook, stopPayload()).out).toBe("");
    // Same problem, different bytes: a rewrite is news.
    handoff("# report\n\nwork done, rewritten\n");
    expect(run(hook, stopPayload()).out).toContain("systemMessage");
    expect(run(hook, stopPayload()).out).toBe("");
  });

  // The handoff note is said once per problem, and the check is bounded to the 48h window (#606).
  // Live behaviour the retired audit suite also asserted.
  const progressDir = (): string => join(root, ".claude", "progress");
  const brokenHandoff = (name = "impl_feature.md"): void => {
    mkdirSync(progressDir(), { recursive: true });
    writeFileSync(join(progressDir(), name), "# report\n\nwork done\n");
  };
  const fixHandoff = (name = "impl_feature.md"): void => {
    writeFileSync(join(progressDir(), name), "# report\n\nStatus: done\n");
  };
  const ageFile = (name: string, daysOld: number): void => {
    const when = new Date(Date.now() - daysOld * 86_400_000);
    utimesSync(join(progressDir(), name), when, when);
  };

  it("subagent-stop-handoff speaks again when a new problem appears", () => {
    const hook = install("subagent-stop-handoff.sh");
    brokenHandoff();
    expect(run(hook, stopPayload()).out).toContain("systemMessage");
    brokenHandoff("impl_second.md");
    const out = run(hook, stopPayload()).out;
    expect(out).toContain("systemMessage");
    expect(out).toContain("impl_second.md");
  });

  it("subagent-stop-handoff speaks again when a fixed handoff breaks a second time", () => {
    const hook = install("subagent-stop-handoff.sh");
    brokenHandoff();
    run(hook, stopPayload());
    fixHandoff();
    // A clean run clears what was remembered, so a recurrence is news.
    expect(run(hook, stopPayload()).out).toBe("");
    brokenHandoff();
    expect(run(hook, stopPayload()).out).toContain("systemMessage");
  });

  it("subagent-stop-handoff never silences a different session", () => {
    const hook = install("subagent-stop-handoff.sh");
    brokenHandoff();
    run(hook, stopPayload());
    const other = JSON.stringify({ session_id: "sess2", cwd: root });
    expect(run(hook, other).out).toContain("systemMessage");
  });

  it("subagent-stop-handoff still reports when the payload carries no session id", () => {
    // Fail-open: a firing that cannot be keyed must warn rather than stay quiet.
    const hook = install("subagent-stop-handoff.sh");
    brokenHandoff();
    expect(run(hook, JSON.stringify({ cwd: root })).out).toContain("systemMessage");
  });

  it("subagent-stop-handoff ignores a broken handoff older than 48h", () => {
    const hook = install("subagent-stop-handoff.sh");
    brokenHandoff("impl_agosto.md");
    ageFile("impl_agosto.md", 30);
    expect(run(hook, stopPayload()).out).toBe("");
  });

  it("subagent-stop-handoff keeps checking a handoff written earlier in a long session", () => {
    // The window is 48h, so a handoff from a day ago is still policed.
    const hook = install("subagent-stop-handoff.sh");
    brokenHandoff("impl_temprano.md");
    ageFile("impl_temprano.md", 1);
    expect(run(hook, stopPayload()).out).toContain("impl_temprano.md");
  });

  it("subagent-stop-handoff does not let a stale file bury the warning about a fresh one", () => {
    const hook = install("subagent-stop-handoff.sh");
    brokenHandoff("impl_agosto.md");
    ageFile("impl_agosto.md", 30);
    brokenHandoff("impl_hoy.md");
    const out = run(hook, stopPayload()).out;
    expect(out).toContain("impl_hoy.md");
    expect(out).not.toContain("impl_agosto.md");
  });

  it("subagent-stop-handoff survives being run with its includes unexpanded", () => {
    // A raw asset copy, or a render that half-finished: the include directives are comments, so
    // the payload helpers do not exist. Under `set -e` an undefined function would be exit 127 and
    // kill the hook; the fallback no-ops keep it advisory.
    brokenHandoff();
    const raw = join(root, "raw-subagent-stop-handoff.sh");
    writeFileSync(raw, readFileSync(join(HOOKS, "subagent-stop-handoff.sh"), "utf-8"));
    chmodSync(raw, 0o755);
    const result = run(raw, stopPayload());
    expect(result.code).toBe(0);
    expect(result.out).toContain("additionalContext");
  });
});
