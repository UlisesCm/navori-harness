import { afterEach, describe, expect, it } from "vitest";
import {
  chmodSync,
  existsSync,
  closeSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { spawnSync, type SpawnSyncReturns } from "node:child_process";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { loadNativeHooks, type NativeEngine, type NativeHook } from "./helpers/native-manifest.ts";
import { acrossShells, type HookShell } from "../lib/__tests__/helpers/shells.ts";
import { renderFresh, type RenderedHarness } from "./helpers/rust-render.ts";

const dirs: string[] = [];
afterEach((): void => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});
const sensitive = {
  sensitive:
    "native hook POSIX wrapper must preserve stdin, argv, exit status and trailing newlines under bash/zsh",
};

/**
 * Spawn with `stdin` read from a regular file instead of a pipe. A hook that dies or exits before
 * reading stdin (SIGSEGV, 101, closed stdout) made `spawnSync`'s `input` write hit a closed pipe
 * and fail with EPIPE depending on scheduling (#1679); a file has no reader to lose.
 */
function spawnWithStdin(
  shell: string,
  args: readonly string[],
  stdin: string,
  options: { cwd?: string; env: NodeJS.ProcessEnv; timeout: number },
): SpawnSyncReturns<string> {
  const dir = mkdtempSync(join(tmpdir(), "native-failclosed-stdin-"));
  dirs.push(dir);
  const path = join(dir, "stdin");
  writeFileSync(path, stdin);
  const fd = openSync(path, "r");
  try {
    return spawnSync(shell, args, {
      ...options,
      stdio: [fd, "pipe", "pipe"],
      encoding: "utf8",
    });
  } finally {
    closeSync(fd);
  }
}

function project(body: string): string {
  const dir = mkdtempSync(join(tmpdir(), "native-failclosed-"));
  dirs.push(dir);
  writeFileSync(join(dir, "navori-rust"), `#!/bin/sh\n${body}\n`);
  chmodSync(join(dir, "navori-rust"), 0o755);
  return dir;
}

function run(
  shell: HookShell,
  dir: string,
  engine: NativeEngine,
  gating = true,
  forced?: "rust" | "shell",
  mode: NativeHook["mode"] = "active",
): { code: number | null; stdout: string; stderr: string } {
  const fragment = shippedWrapper(engine, gating, mode);
  const result = spawnWithStdin(
    shell,
    ["-c", `set -e\n${fragment}\nprintf 'shell:%s' "$(cat)"`, "fixture.sh", "first", "second"],
    "payload",
    {
      env: {
        ...process.env,
        PATH: `${dir}:${process.env.PATH ?? ""}`,
        NAVORI_HOOK_IMPL: forced ?? "",
      },
      timeout: 5000,
    },
  );
  if (result.error) throw result.error;
  return { code: result.status, stdout: result.stdout, stderr: result.stderr };
}

const QUALITY_GATE = "quality-gate-pre-commit";
const targetsOf = (hook: string): Readonly<Record<NativeEngine, string>> => ({
  claude: `.claude/hooks/${hook}.sh`,
  codex: `.codex/hooks/${hook}.sh`,
  pi: `.pi/navori/hooks/${hook}.sh`,
});

const CONFIG = {
  name: "failclosed",
  version: "1.0.0",
  engines: ["claude", "codex", "pi"],
  preset: "custom",
  language: "es",
  branchBase: "main",
  commits: "conventional-es",
  qualityGate: { full: "exit 0", fast: "exit 0" },
  project: { codeLanguage: "js" },
};

let rendered: RenderedHarness | undefined;
/**
 * The harness the Rust binary ships for the three engines, rendered once per file: the hook files
 * carry the native wrapper and `.claude/settings.json` / `.codex/config.toml` the registered
 * commands, exactly what a host runs. Git-initialised because the Codex command asks git for the
 * project root.
 */
function harness(): RenderedHarness {
  if (rendered !== undefined) return rendered;
  rendered = renderFresh(CONFIG, {});
  spawnSync("git", ["init", "-q"], { cwd: rendered.cwd });
  return rendered;
}

/**
 * The native-runtime wrapper the Rust render writes into the `engine` copy of a shipped hook with
 * this `gating`, cut from the file between its start and end lines. Codex and Pi get the same
 * wrapper (only Claude's gating verdict differs, `native_safe_failure`), so a shape one of them
 * does not render (Pi ships no advisory hook) is read from the other. No shipped hook is in
 * shadow, so that variant is derived with the one edit the renderer makes for it: `--shadow`
 * after the script argument.
 */
function shippedWrapper(engine: NativeEngine, gating: boolean, mode: NativeHook["mode"]): string {
  const sources: readonly NativeEngine[] =
    engine === "claude" ? ["claude"] : [engine, engine === "pi" ? "codex" : "pi"];
  for (const source of sources)
    for (const [hook, descriptor] of Object.entries(loadNativeHooks())) {
      if (descriptor.gating !== gating || descriptor.mode !== "active") continue;
      const path = harness().path(targetsOf(hook)[source]);
      if (!existsSync(path)) continue;
      const found = /^# navori:native-runtime start\n[\s\S]*?\n# navori:native-runtime end$/m.exec(
        readFileSync(path, "utf8"),
      );
      if (found === null) continue;
      if (mode === "active") return found[0];
      expect(found[0]).toContain('--via-script "$0"');
      return found[0].replace('--via-script "$0"', '--via-script "$0" --shadow');
    }
  throw new Error(`no shipped hook with gating=${String(gating)} renders for ${engine}`);
}

/** The command a host runs for `hook` on `engine`, from the rendered registration; undefined when not rendered. */
function registeredCommand(hook: string, engine: NativeEngine): string | undefined {
  const rendered = harness();
  if (engine === "pi")
    return existsSync(rendered.path(targetsOf(hook).pi))
      ? `bash "${targetsOf(hook).pi}"`
      : undefined;
  if (engine === "codex") {
    const toml = existsSync(rendered.path(".codex/config.toml"))
      ? rendered.read(".codex/config.toml")
      : "";
    const line = toml
      .split("\n")
      .find((l: string): boolean => l.startsWith("command = ") && l.includes(`/hooks/${hook}.sh`));
    return line === undefined ? undefined : (JSON.parse(line.slice("command = ".length)) as string);
  }
  const hooks = rendered.json<{
    hooks: Record<string, { hooks: { command: string }[] }[]>;
  }>(".claude/settings.json").hooks;
  return Object.values(hooks)
    .flat()
    .flatMap((bucket) => bucket.hooks)
    .find((entry) => entry.command.includes(`/hooks/${hook}.sh"`))?.command;
}

/** A `navori-rust` stand-in dir with `body` as its script, to put first on PATH. */
function shim(body: string): string {
  return project(body);
}

/** Runs the command each engine registers for the hook, with a commit payload on stdin. */
function runRegistered(
  hook: string,
  shell: HookShell,
  shimDir: string,
  engine: NativeEngine,
  closeStdout: boolean,
): { code: number | null; stdout: string } {
  const root = harness().cwd;
  const command = registeredCommand(hook, engine);
  if (command === undefined) throw new Error(`${hook} is not registered for ${engine}`);
  const value = spawnWithStdin(
    shell,
    ["-c", `${closeStdout ? "exec 1>&-\n" : ""}${command}`],
    JSON.stringify({
      session_id: "failclosed",
      cwd: root,
      hook_event_name: "PreToolUse",
      tool_name: "Bash",
      tool_input: { command: 'git commit -m "x"' },
    }),
    {
      cwd: root,
      env: {
        ...process.env,
        PATH: `${shimDir}:${process.env.PATH ?? ""}`,
        CLAUDE_PROJECT_DIR: root,
        NAVORI_HOOK_IMPL: "",
      },
      timeout: 10000,
    },
  );
  if (value.error) throw value.error;
  return { code: value.status, stdout: value.stdout };
}

describe("native hook fail-closed wrapper", (): void => {
  // Every gating hook, forced to `active`: today's shadow ones are tomorrow's active ones.
  // One case per hook, so each case carries a tenth of the spawns instead of all of them.
  const gating = Object.entries(loadNativeHooks())
    .filter(([, descriptor]: [string, NativeHook]): boolean => descriptor.gating)
    .map(([hook]: [string, NativeHook]): string => hook);

  // Covers: R83
  it("el manifiesto declara hooks activos con compuerta", (): void => {
    expect(gating.length).toBeGreaterThan(0);
  });

  // Covers: R83
  it.each(gating)(
    "ningún hook activo con compuerta permite ante SIGSEGV, 101 o stdout cerrado: %s",
    (hook: string): void => {
      const failures = [
        { body: "printf 'partial'; kill -SEGV $$", closeStdout: false },
        { body: "printf 'partial'; exit 101", closeStdout: false },
        { body: "printf 'complete'; exit 0", closeStdout: true },
      ];
      // The wrapper precedes the body and never depends on plugin blocks or sibling scripts. A gating
      // hook the default render does not install (plan-gate, autonomy-guard: opt-in) has no file to run.
      for (const failure of failures) {
        const dir = shim(failure.body);
        for (const engine of ["claude", "codex", "pi"] as const) {
          if (registeredCommand(hook, engine) === undefined) continue;
          const label = `${hook} ${engine}: ${failure.body}`;
          const result = acrossShells(
            (shell: HookShell) => runRegistered(hook, shell, dir, engine, failure.closeStdout),
            sensitive,
          );
          expect(result.stdout, label).not.toContain("partial");
          expect(result.stdout, label).not.toContain("complete");
          if (!failure.closeStdout && engine === "claude") {
            expect(result.code, label).toBe(0);
            expect(JSON.parse(result.stdout) as unknown, label).toMatchObject({
              hookSpecificOutput: { permissionDecision: "ask" },
            });
          } else {
            expect(result.code, label).toBe(2);
          }
        }
      }
    },
  );

  // Covers: R50
  it("quality-gate-pre-commit nunca permite ante SIGSEGV, 101 o stdout cerrado", (): void => {
    const shipped = loadNativeHooks()[QUALITY_GATE];
    expect(shipped).toMatchObject({ gating: true });
    const failures = [
      { body: "printf 'partial'; kill -SEGV $$", closeStdout: false },
      { body: "printf 'partial'; exit 101", closeStdout: false },
      { body: "printf 'complete'; exit 0", closeStdout: true },
    ];
    for (const failure of failures) {
      const dir = shim(failure.body);
      for (const engine of ["claude", "codex", "pi"] as const) {
        const label = `${engine}: ${failure.body}`;
        const result = acrossShells(
          (shell: HookShell) =>
            runRegistered(QUALITY_GATE, shell, dir, engine, failure.closeStdout),
          sensitive,
        );
        expect(result.stdout, label).not.toContain("partial");
        if (failure.closeStdout) {
          expect(result.code, label).toBe(2);
        } else if (engine === "claude") {
          expect(result.code, label).toBe(0);
          expect(JSON.parse(result.stdout) as unknown, label).toMatchObject({
            hookSpecificOutput: { permissionDecision: "ask" },
          });
        } else {
          expect(result, label).toEqual({ code: 2, stdout: "" });
        }
      }
    }
  });

  // Covers: R12, R13
  it("Claude transmite el evento y argv y mantiene Stop advisory", (): void => {
    const root = harness().cwd;
    const env = (dir: string): NodeJS.ProcessEnv => ({
      ...process.env,
      PATH: `${dir}:${process.env.PATH ?? ""}`,
      CLAUDE_PROJECT_DIR: root,
      NAVORI_HOOK_IMPL: "",
    });
    const gate = registeredCommand("guard-destructive", "claude") ?? "";
    const dir = shim("printf '%s\\n' \"$@\"; exit 0");
    const result = acrossShells((shell: HookShell): string => {
      const value = spawnSync(shell, ["-c", gate], {
        env: env(dir),
        encoding: "utf8",
        timeout: 5000,
      });
      if (value.error) throw value.error;
      return value.stdout;
    }, sensitive);
    expect(result).toBe(
      `hook\n--via-command\nPreToolUse\n${root}/.claude/hooks/guard-destructive.sh\n`,
    );
    // An event other than PreToolUse is advisory: a native crash fails with 1, never a block.
    const advisory = registeredCommand("subagent-stop-handoff", "claude") ?? "";
    const crashed = shim("exit 101");
    const stop = acrossShells(
      (shell: HookShell): number | null =>
        spawnSync(shell, ["-c", advisory], { env: env(crashed), encoding: "utf8", timeout: 5000 })
          .status,
      sensitive,
    );
    expect(stop).toBe(1);
  });
  // Covers: R12
  it("stdout cerrado no termina con permitir, incluso si el hijo respondió 0", (): void => {
    const dir = project("printf 'complete'; exit 0");
    for (const gating of [true, false])
      for (const engine of ["claude", "codex", "pi"] as const) {
        const fragment = shippedWrapper(engine, gating, "active");
        const result = acrossShells((shell: HookShell): number | null => {
          const value = spawnSync(shell, ["-c", `exec 1>&-\n${fragment}\nexit 0`], {
            env: { ...process.env, PATH: `${dir}:${process.env.PATH ?? ""}`, NAVORI_HOOK_IMPL: "" },
            encoding: "utf8",
            timeout: 5000,
          });
          if (value.error) throw value.error;
          return value.status;
        }, sensitive);
        expect(result).toBe(gating ? 2 : 1);
      }
  });
  // Covers: R12, R13
  it("3, 126 y 127 descartan stdout nativo y conservan stdin para el shell", (): void => {
    for (const code of [3, 126, 127]) {
      const dir = project(`printf 'discard me'; exit ${code}`);
      const result = acrossShells((shell: HookShell) => run(shell, dir, "codex"), sensitive);
      expect(result).toEqual({ code: 0, stdout: "shell:payload", stderr: "" });
    }
  });

  // Covers: R12
  it("SIGKILL, SIGABRT, SIGSEGV y exit 101 nunca permiten ni publican stdout parcial", (): void => {
    for (const failure of ["kill -KILL $$", "kill -ABRT $$", "kill -SEGV $$", "exit 101"]) {
      const dir = project(`printf 'partial'; ${failure}`);
      for (const engine of ["claude", "codex", "pi"] as const) {
        const result = acrossShells((shell: HookShell) => {
          const value = run(shell, dir, engine);
          return { code: value.code, stdout: value.stdout };
        }, sensitive);
        expect(result.stdout).not.toContain("partial");
        if (engine === "claude") {
          expect(result.code).toBe(0);
          expect(JSON.parse(result.stdout) as unknown).toMatchObject({
            hookSpecificOutput: { permissionDecision: "ask" },
          });
        } else {
          expect(result.code).toBe(2);
          expect(result.stdout).toBe("");
        }
      }
    }
  });

  // Covers: R12
  it("los hooks advisory fallan con 1 y no fuerzan un bloqueo de Stop", (): void => {
    const dir = project("exit 101");
    for (const engine of ["claude", "codex", "pi"] as const) {
      const result = acrossShells((shell: HookShell) => run(shell, dir, engine, false), sensitive);
      expect(result.code).toBe(1);
      expect(result.stdout).toBe("");
      expect(result.stderr).toContain("native runtime failed");
    }
  });

  // Covers: R11, R13
  it("preserva stdout con saltos finales, exit code y orden de argumentos shadow", (): void => {
    const dir = project("printf '%s\\n' \"$@\"; printf 'end\\n\\n'; exit 2");
    const result = acrossShells(
      (shell: HookShell) => run(shell, dir, "codex", true, undefined, "shadow"),
      sensitive,
    );
    expect(result.code).toBe(2);
    expect(result.stdout).toBe("hook\n--via-script\nfixture.sh\n--shadow\nfirst\nsecond\nend\n\n");
  });

  // Covers: R13
  it("shell fuerza respaldo y rust convierte diferimiento en error", (): void => {
    const dir = project("exit 3");
    expect(
      acrossShells((shell: HookShell) => run(shell, dir, "codex", true, "shell"), sensitive).stdout,
    ).toBe("shell:payload");
    const forced = acrossShells(
      (shell: HookShell) => run(shell, dir, "codex", true, "rust"),
      sensitive,
    );
    expect(forced.code).toBe(1);
    expect(forced.stdout).toBe("");
    expect(forced.stderr).toContain("unavailable or deferred");
  });

  // Covers: R12, R13
  it("el brazo Claude usa el mismo fallback y conserva stdin, evento y argumentos", (): void => {
    const root = harness().cwd;
    const dir = shim("exit 3");
    const project = mkdtempSync(join(tmpdir(), "native-failclosed-claude-"));
    dirs.push(project);
    mkdirSync(join(project, ".claude/hooks"), { recursive: true });
    writeFileSync(
      join(project, ".claude/hooks/guard-destructive.sh"),
      "#!/bin/sh\nprintf 'shell:%s' \"$(cat)\"\n",
    );
    const command = registeredCommand("guard-destructive", "claude") ?? "";
    expect(root).not.toBe(project);
    const result = acrossShells((shell: HookShell) => {
      const run = spawnSync(shell, ["-c", command], {
        env: {
          ...process.env,
          PATH: `${dir}:${process.env.PATH ?? ""}`,
          CLAUDE_PROJECT_DIR: project,
          NAVORI_HOOK_IMPL: "",
        },
        input: "payload",
        encoding: "utf8",
        timeout: 5000,
      });
      if (run.error) throw run.error;
      return { code: run.status, stdout: run.stdout, stderr: run.stderr };
    }, sensitive);
    expect(result).toEqual({ code: 0, stdout: "shell:payload", stderr: "" });
  });
});
