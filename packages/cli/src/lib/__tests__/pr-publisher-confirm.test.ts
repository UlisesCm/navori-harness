import { describe, it, expect } from "vitest";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { getCoreRoot } from "../../__tests__/helpers/asset-roots.ts";
import { expandHookIncludes } from "../../../../../scripts/js/hook-includes.mjs";
import { RUST_BIN, writeRustShim } from "../../__tests__/helpers/rust-bin.ts";
import { acrossShells, type HookShell } from "./helpers/shells.ts";
import { hookRegistration, minimalConfig } from "../../__tests__/helpers/rust-render.ts";

/**
 * Behavioral tests for core-assets/hooks/pr-publisher-confirm.sh (#705).
 *
 * The hook exists because the `publisher` is invoked on 15% of the PRs
 * this harness opens, and the repo that publishes it sat at 0 of 101 — while a
 * sibling repo runs at 48%, so the publisher works when it is reached. What was
 * missing is anything that INTERRUPTS `gh pr create`; doctrine alone is the
 * layer measured to fail.
 *
 * So the value under test is not the script's shape: it is that a real payload
 * produces an `ask` for a hand-opened PR, stays silent for the publisher's own, and
 * — the part that decides whether this can ship at all — never blocks.
 */

const runsBash = process.platform !== "win32";
// The `ask` payload is built with jq; without it the hook stays deliberately
// silent rather than emit malformed JSON, so those rows would assert nothing.
const hasJq = spawnSync("jq", ["--version"]).status === 0;

/** The hook as a RENDERED repo runs it — includes expanded, as `render` does. */
const hookPath = (() => {
  const dir = mkdtempSync(join(tmpdir(), "navori-prpilot-src-"));
  const p = join(dir, "pr-publisher-confirm.sh");
  writeFileSync(
    p,
    expandHookIncludes(
      readFileSync(resolve(getCoreRoot(), "core-assets/hooks/pr-publisher-confirm.sh"), "utf-8"),
    ),
  );
  chmodSync(p, 0o755);
  return p;
})();

const SESSION = "sess-prpilot-1";

interface HookRun {
  code: number;
  stdout: string;
}

/** A `PreToolUse` Bash payload from the MAIN thread: no `agent_id`. */
function bash(command: string, permissionMode = "default"): Record<string, unknown> {
  return {
    session_id: SESSION,
    tool_name: "Bash",
    permission_mode: permissionMode,
    tool_input: { command },
  };
}

/** The same command fired from INSIDE a subagent: the host sends a real id. */
function fromSubagent(command: string): Record<string, unknown> {
  return { ...bash(command), agent_id: "a1613f237ec433d42", agent_type: "publisher" };
}

function runHook(
  shell: HookShell,
  payload: Record<string, unknown>,
  green: boolean = false,
): HookRun {
  const cwd = mkdtempSync(join(tmpdir(), "navori-prpilot-"));
  mkdirSync(join(cwd, ".claude"), { recursive: true });
  // Spec 0075 R10: the hook asks `navori gate probe --full`. A shim first on PATH makes the answer
  // deterministic: exit 0 is a green full gate for these bytes, anything else is a miss.
  const bin = join(cwd, "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, "navori"), `#!/bin/sh\nexit ${green ? 0 : 1}\n`, { mode: 0o755 });
  const r = spawnSync(shell, [hookPath], {
    input: JSON.stringify(payload),
    encoding: "utf-8",
    env: { ...process.env, CLAUDE_PROJECT_DIR: cwd, PATH: `${bin}:${process.env.PATH ?? ""}` },
  });
  return { code: r.status ?? -1, stdout: r.stdout ?? "" };
}

/** Run under every available shell and assert they agree (#391). */
function run(payload: Record<string, unknown>, green: boolean = false): HookRun {
  return acrossShells((shell) => runHook(shell, payload, green));
}

/** The `ask` verdict as the host would parse it. */
function verdictOf(r: HookRun): { decision?: string; reason: string } {
  const parsed = JSON.parse(r.stdout) as {
    hookSpecificOutput?: {
      hookEventName?: string;
      permissionDecision?: string;
      permissionDecisionReason?: string;
    };
  };
  expect(parsed.hookSpecificOutput?.hookEventName).toBe("PreToolUse");
  return {
    decision: parsed.hookSpecificOutput?.permissionDecision,
    reason: parsed.hookSpecificOutput?.permissionDecisionReason ?? "",
  };
}

describe.runIf(runsBash && hasJq)("pr-publisher-confirm.sh — eleva el PR abierto a mano", () => {
  it("pide confirmación sin verde del gate completo y nombra el comando que lo produce", () => {
    const r = run(bash('gh pr create --base main --title "fix: x" --body "y"'));
    expect(r.code).toBe(0);
    const v = verdictOf(r);
    expect(v.decision).toBe("ask");
    // El texto ES la señal de ruteo: un "¿estás seguro?" sin el cómo es un
    // impuesto, y el usuario aprende a descartarlo sin leer.
    expect(v.reason).toContain("navori gate full");
    expect(v.reason).not.toContain("publisher");
  });

  it("ve el `gh pr create` detrás de un `git push &&`", () => {
    // La forma real: 225 de los 225 PRs a mano del parque salieron encadenados
    // a un push en el mismo comando.
    const r = run(
      bash('git push -u origin feat/x 2>&1 | tail -3 && gh pr create --base main --title "t"'),
    );
    expect(verdictOf(r).decision).toBe("ask");
  });

  it("deja pasar en silencio a la sesión principal con el verde completo (spec 0075 R10)", () => {
    const r = run(bash('gh pr create --base main --title "t"'), true);
    expect(r.code).toBe(0);
    expect(r.stdout.trim()).toBe("");
  });

  it("el verde no cubre a un subagente ni a `--head`: ahí sigue preguntando", () => {
    expect(verdictOf(run(fromSubagent("gh pr create --title t"), true)).decision).toBe("ask");
    expect(verdictOf(run(bash("gh pr create --head other --title t"), true)).decision).toBe("ask");
    expect(verdictOf(run(bash("gh pr create -H other --title t"), true)).decision).toBe("ask");
  });

  it("no bloquea donde el host puede preguntar; sin prompt y sin verde rechaza con exit 2", () => {
    // La condición que decide si esto puede existir: donde hay prompt la decisión es del humano
    // (exit 0 + ask). Donde no lo hay (bypassPermissions, dontAsk, plan, modo desconocido) un PR sin
    // verde no pasa en silencio.
    for (const cmd of ["gh pr create", 'gh pr create --title "x"']) {
      expect(run(bash(cmd)).code).toBe(0);
      for (const mode of ["bypassPermissions", "dontAsk", "plan", "unknown-mode"]) {
        const r = run(bash(cmd, mode));
        expect(r.code, mode).toBe(2);
        expect(r.stdout.trim()).toBe("");
      }
    }
  });
});

/** The same rendered script, placed where Codex installs it (`$0` selects the branch). */
function runCodex(payload: Record<string, unknown>): HookRun {
  const dir = mkdtempSync(join(tmpdir(), "navori-prpilot-codex-"));
  mkdirSync(join(dir, ".codex/hooks"), { recursive: true });
  const p = join(dir, ".codex/hooks/pr-publisher-confirm.sh");
  writeFileSync(p, readFileSync(hookPath, "utf-8"));
  chmodSync(p, 0o755);
  const r = spawnSync("bash", [p], { input: JSON.stringify(payload), encoding: "utf-8", cwd: dir });
  return { code: r.status ?? -1, stdout: r.stdout ?? "" };
}

describe.runIf(runsBash)("pr-publisher-confirm.sh — Codex copy (spec 0041 R10)", () => {
  // Covers: R10
  it("denies `gh pr create` from the main thread AND from the publisher subagent", () => {
    for (const payload of [
      bash("gh pr create --title x"),
      fromSubagent("gh pr create --title x"),
    ]) {
      const r = runCodex(payload);
      expect(r.code).toBe(0);
      expect(verdictOf(r).decision).toBe("deny");
      expect(r.stdout).not.toContain('"ask"');
    }
  });

  // Covers: R10
  it("stays silent for any other command", () => {
    const r = runCodex(bash("git status"));
    expect(r.code).toBe(0);
    expect(r.stdout.trim()).toBe("");
  });

  // Covers: R10
  it("stays silent when the trigger text is only quoted, past the fast filter", () => {
    const r = runCodex(bash('echo "gh pr create"'));
    expect(r.code).toBe(0);
    expect(r.stdout.trim()).toBe("");
  });
});

/** Frozen CLI behind the rendered Codex hook, with checkout-local shims. */
function codexRouteFixture(): {
  cwd: string;
  hook: string;
  bin: string;
  payload: string;
  env: NodeJS.ProcessEnv;
} {
  const cwd = realpathSync(mkdtempSync(join(tmpdir(), "navori-real-pr-route-")));
  const git = (...args: string[]): void => {
    const result = spawnSync("git", args, { cwd, encoding: "utf8" });
    expect(result.status, result.stderr).toBe(0);
  };
  git("init", "-q", "-b", "feat/request");
  git("config", "user.email", "fixture@example.test");
  git("config", "user.name", "Fixture");
  const dir = join(cwd, ".codex/hooks");
  mkdirSync(dir, { recursive: true });
  const hook = join(dir, "pr-publisher-confirm.sh");
  writeFileSync(hook, readFileSync(hookPath));
  writeFileSync(join(cwd, "body.txt"), "Review body\n");
  git("add", ".");
  git("commit", "-qm", "fixture");
  const bin = join(cwd, ".navori/state/bin");
  mkdirSync(bin, { recursive: true });
  writeRustShim(bin);
  writeFileSync(join(bin, "gh"), "#!/bin/sh\ntouch effect\nexit 99\n", { mode: 0o755 });
  const command =
    "gh pr create --repo owner/repository --base main --head feat/request --title 'feat: concrete title' --body-file body.txt --draft";
  const payload = JSON.stringify({
    cwd,
    tool_name: "Bash",
    tool_input: { command },
    agent_id: "publisher-child",
    session_id: "session-fixture",
  });
  return {
    cwd,
    hook,
    bin,
    payload,
    env: {
      ...process.env,
      PATH: `${bin}:${process.env.PATH}`,
      HOME: cwd,
      CODEX_HOME: cwd,
      CODEX_THREAD_ID: undefined,
      NAVORI_AUDIT_SESSION_ID: undefined,
    },
  };
}

describe.runIf(runsBash)("Codex actual hook-to-principal mediation (0050 E3)", () => {
  // Covers: R6, R7, R16
  it("always denies and relays a usable bound summary without executing gh", () => {
    const f = codexRouteFixture();
    try {
      const result = spawnSync("bash", [f.hook], {
        cwd: f.cwd,
        env: f.env,
        input: f.payload,
        encoding: "utf8",
        timeout: 8_000,
      });
      expect(result.status, result.stderr).toBe(0);
      const verdict = verdictOf({ code: 0, stdout: result.stdout });
      expect(verdict.decision).toBe("deny");
      const id = verdict.reason.match(/Pending request ([a-f0-9-]+)/)?.[1];
      expect(id).toBeTruthy();
      const relay = spawnSync(
        join(f.bin, "navori"),
        ["codex", "approval", "relay", id!, "--cwd", f.cwd],
        { cwd: f.cwd, env: f.env, encoding: "utf8", timeout: 8_000 },
      );
      expect(relay.status, relay.stderr).toBe(0);
      const summary = JSON.parse(relay.stdout) as {
        status: string;
        fields: Record<string, string>;
        reviewCommand: string;
        remoteState: string;
      };
      expect(summary.status).toBe("pending");
      expect(summary.fields).toMatchObject({
        repo: "owner/repository",
        base: "main",
        head: "feat/request",
        title: "feat: concrete title",
        bodyFile: "body.txt",
      });
      expect(summary.reviewCommand).toContain("--title 'feat: concrete title'");
      expect(summary.remoteState).toBe("unverified");
      expect(existsSync(join(f.cwd, "effect"))).toBe(false);
    } finally {
      rmSync(f.cwd, { recursive: true, force: true });
    }
  });

  // Covers: R6, R7, R16
  it("outer deadline kills a Git stall before identity and preserves fixed deny", () => {
    const f = codexRouteFixture();
    try {
      const realGit = spawnSync("which", ["git"], { encoding: "utf8" }).stdout.trim();
      writeFileSync(
        join(f.bin, "git"),
        `#!/bin/sh\ncase "$*" in\n  *--show-toplevel*) echo $$ > '${f.bin}/stalled-pid'; sleep 20; exit 1 ;;\nesac\nexec '${realGit}' "$@"\n`,
        { mode: 0o755 },
      );
      const start = Date.now();
      const result = spawnSync("bash", [f.hook], {
        cwd: f.cwd,
        env: f.env,
        input: f.payload,
        encoding: "utf8",
        timeout: 8_000,
      });
      expect(Date.now() - start).toBeLessThan(7_000);
      expect(result.status, result.stderr).toBe(0);
      expect(verdictOf({ code: 0, stdout: result.stdout }).decision).toBe("deny");
      expect(result.stdout).not.toContain("Pending request");
      const pid = Number(readFileSync(join(f.bin, "stalled-pid"), "utf8"));
      expect(() => process.kill(pid, 0)).toThrow();
      expect(existsSync(join(f.cwd, "effect"))).toBe(false);
    } finally {
      rmSync(f.cwd, { recursive: true, force: true });
    }
  }, 12_000);

  // Covers: R6, R7
  it.each([
    "exit 1",
    "printf invalid",
    'printf \'%s\' \'{"hookSpecificOutput":{"permissionDecision":"allow"}}\'',
  ])("broken/untrusted handler stays denied: %s", (script) => {
    const f = codexRouteFixture();
    try {
      writeFileSync(join(f.bin, "navori"), `#!/bin/sh\n${script}\n`, { mode: 0o755 });
      const result = spawnSync("bash", [f.hook], {
        cwd: f.cwd,
        env: f.env,
        input: f.payload,
        encoding: "utf8",
      });
      expect(result.status).toBe(0);
      expect(verdictOf({ code: 0, stdout: result.stdout }).decision).toBe("deny");
      expect(existsSync(join(f.cwd, "effect"))).toBe(false);
    } finally {
      rmSync(f.cwd, { recursive: true, force: true });
    }
  });
});

describe.runIf(runsBash)("pr-publisher-confirm.sh — y se calla en todo lo demás", () => {
  it.each([
    ["gh pr view 703 --json state", "otro subcomando de gh pr"],
    ["gh issue create --title x", "crear un issue no es abrir un PR"],
    ['git commit -m "x"', "el commit ya lo cubre el quality gate"],
    ["gh pr list --state open", "solo lectura"],
    ['echo "gh pr create"', "una mención citada no es una invocación"],
    ["npm create vite@latest", "lleva el token del fast path pero no es gh"],
  ])("se calla en `%s` (%s)", (cmd) => {
    const r = run(bash(cmd));
    expect(r.code).toBe(0);
    expect(r.stdout.trim()).toBe("");
  });

  it("se calla cuando no se pudo leer el comando", () => {
    // Fail-open hacia el silencio, al revés que el quality gate: el peor caso
    // de este hook es un prompt en CADA llamada Bash, y un prompt que nadie lee
    // vale menos que ninguno.
    const r = run({ session_id: SESSION, tool_name: "Bash", tool_input: {} });
    expect(r.code).toBe(0);
    expect(r.stdout.trim()).toBe("");
  });
});

/**
 * The cheap gate (#705 follow-up).
 *
 * The hook fires on EVERY Bash call and does real work on almost none of them.
 * Until this gate it paid twice for that: `extract_cmd` forks jq (or node) to
 * read the command, and the `skip` record forks jq again to write "I ran and it
 * was not a PR". Measured on a `git status` payload: 16.7 ms per Bash call,
 * against 4.8 ms with the gate — and the first sample of the old shape was
 * 24.8 ms, half of the ~48 ms that already forced `audit-log.sh` to be redesigned.
 *
 * The property under test is not the timing, which is a machine's opinion. It is
 * that the shortcut is SAFE: it may only skip work for a payload that provably
 * carries no gated command, and every case that matters still reaches the same
 * verdict it did before.
 */
describe.runIf(runsBash && hasJq)("pr-publisher-confirm — el portón barato (#705)", () => {
  it("sigue disparando sobre un compuesto, que es donde el atajo podría equivocarse", () => {
    // `git push && gh pr create` is the shape the issue measured: the PR opens
    // as a continuation of what was already being done by hand. The token scan
    // runs over the WHOLE payload, so the segment split still has to happen.
    const r = run(bash('git push -u origin HEAD && gh pr create --title "x" --body "y"'));
    expect(r.code).toBe(0);
    expect(r.stdout).toContain('"permissionDecision":"ask"');
  });

  it("no se deja engañar por el token suelto en el payload", () => {
    // `create` appears — in another field, and in a command that is not opening
    // a PR. The fast path is a NECESSARY condition, never a sufficient one: the
    // segment matcher still has the last word.
    const r = run({
      ...bash("pnpm create vite my-app"),
      prompt: "create the PR when you finish",
    });
    expect(r.code).toBe(0);
    expect(r.stdout.trim()).toBe("");
  });

  it("calla —y no registra nada— cuando el payload no puede contener un PR", () => {
    // What is given up: the `skip` record for these calls, which said "the hook
    // ran and the command was not a PR" and cost two forks to produce. Every
    // record that carries information (`ask`, `allow`) is still written.
    const auditsRoot = mkdtempSync(join(tmpdir(), "navori-prpilot-audits-"));
    const repo = mkdtempSync(join(tmpdir(), "navori-prpilot-repo-"));
    mkdirSync(join(auditsRoot, "demo"), { recursive: true });
    const log = join(auditsRoot, "demo", `session-${SESSION}.log`);
    writeFileSync(log, "", "utf-8");

    const r = spawnSync("bash", [hookPath], {
      input: JSON.stringify({ ...bash("git status --short"), cwd: repo }),
      encoding: "utf-8",
      env: { ...process.env, CLAUDE_PROJECT_DIR: repo, NAVORI_AUDITS_ROOT: auditsRoot },
    });
    expect(r.status).toBe(0);
    expect(r.stdout.trim()).toBe("");
    expect(readFileSync(log, "utf-8")).toBe("");
  });
});

describe("pr-publisher-confirm — wiring (#705)", () => {
  // Covers: R27
  it("queda registrado en PreToolUse(Bash) y se materializa en cada repo", () => {
    // Sin condición de config: la desviación se midió en todo el parque, no en
    // los repos que configuraron algo.
    const registration = hookRegistration(minimalConfig(), "PreToolUse", "pr-publisher-confirm.sh");
    expect(registration).toBeDefined();
    expect(registration?.matcher).toBe("Bash");
    expect(registration?.installed).toBe(true);
  });
});

/**
 * pr-publisher-formas: pass, ask or return. Runs the repo's rendered copy (delivery `merge`, target
 * `dev`) under bash and zsh, and the native hook on the same bytes. The native gates come from the
 * real cache, so it is compared with a red gate only.
 */
type Verdict = "allow" | "ask" | "return";
const RENDERED = resolve(getCoreRoot(), "..", "..", ".claude/hooks/pr-publisher-confirm.sh");
const DRAFT = "gh pr create --draft --base dev --title x --body-file b.md";
const HIDDEN = "gh pr ready 5 -R other/repo";
/** A heredoc writing `body` to a text file, then `after`. */
const written = (body: string, after: string): string =>
  ["cat > notes.txt <<'EOF'", body, "EOF", after].join("\n");

/** `[command, verdict with a green gate, verdict with a red one]`; `{wt}` is an own worktree. */
const TABLE: readonly (readonly [string, Verdict, Verdict])[] = [
  [DRAFT, "allow", "ask"],
  [`git push -u origin HEAD && ${DRAFT}`, "allow", "ask"],
  [`cd "{wt}" && ${DRAFT}`, "allow", "ask"],
  [`cd '{wt}'; ${DRAFT}`, "allow", "ask"],
  [`cd "{wt}"\ngh pr ready 5`, "allow", "allow"],
  ["gh pr create --draft --base dev \\\n  --title x --body-file b.md", "allow", "ask"],
  ["gh pr ready 5 2>&1 | tail -3", "allow", "allow"],
  ['gh pr edit 5 --title "a: -R b" --body-file b.md', "allow", "allow"],
  // Returned: proved destination, unreadable form.
  [`S=1; ${DRAFT}`, "return", "return"],
  [`${DRAFT}; ${DRAFT}`, "return", "return"],
  ["gh pr create --draft --base dev --head feat/x --title x", "return", "return"],
  [`git push && ${written("body", DRAFT)}`, "return", "return"],
  ["gh pr create --draft --title x", "return", "return"],
  ["git fetch && gh pr create --fill", "return", "return"],
  [`git status  # ; ${written("gh pr merge 5", DRAFT)}`, "ask", "ask"],
  // Doubt about the destination.
  ["gh pr create --draft --base dev --head other --title x", "ask", "ask"],
  ["gh pr create --draft --base develop --title x", "ask", "ask"],
  ["S=1; gh pr create --base develop --title x", "ask", "ask"],
  ["S=1; gh pr create -B main --title x", "ask", "ask"],
  ["git fetch origin && gh pr create --base main --head dev --title x", "ask", "ask"],
  ['gh pr create --draft --base dev "-R" o/r --title x', "ask", "ask"],
  ['gh pr create --draft --base dev --re"po" o/r --title x', "ask", "ask"],
  ["gh pr create --draft --title x # --base dev", "ask", "ask"],
  [`cd /x; ${DRAFT}`, "ask", "ask"],
  ["cd ../other && gh pr ready", "ask", "ask"],
  [`source ./e.sh && ${DRAFT}`, "ask", "ask"],
  [`git status  # ; ${written(HIDDEN, DRAFT)}`, "ask", "ask"],
  [`${DRAFT} # n \\\n${HIDDEN}`, "ask", "ask"],
  [`gh pr edit 5 --body-file b.md # n \\\n${HIDDEN}`, "ask", "ask"],
  ['gh pr create --draft --base dev --title "no --head here"', "ask", "ask"],
  // Both reviews of PR #2217.
  ["gh pr ready 5 && gh pr merge 5 --merge", "ask", "ask"],
  ["gh pr create --draft --base dev --title >f --body --repo=x/y", "ask", "ask"],
  ["gh pr create --draft --base dev --title 2>err --body --base=main", "ask", "ask"],
  [`cd '{wt}'; gh pr edit 5 --title >f --title --repo=x/y`, "ask", "ask"],
  [`gh repo set-default other/repo && ${DRAFT}`, "ask", "ask"],
  ["gh repo set-default other/repo && gh pr ready 5", "ask", "ask"],
  ["gh repo set-default x/y; gh pr edit 5 --title t", "ask", "ask"],
  [`git remote set-url origin https://github.com/x/y && ${DRAFT}`, "ask", "ask"],
  [`git remote add up https://github.com/x/y && ${DRAFT}`, "ask", "ask"],
  [`git config remote.origin.url x && ${DRAFT}`, "ask", "ask"],
  [`gh auth switch && ${DRAFT}`, "ask", "ask"],
  ["gh pr checkout 7 && gh pr ready", "ask", "ask"],
  ["git switch other; gh pr ready", "ask", "ask"],
  ["chdir /other && gh pr ready 5", "ask", "ask"],
  [`git switch other && ${DRAFT} --head feat/x`, "ask", "ask"],
  ['gh pr create --draft --base dev --title "fix: \\"foo\\" bug"', "ask", "ask"],
  ['gh pr edit 5 --title "say \\"hi\\""', "ask", "ask"],
  ["gh pr edit 5 --title 'don'\\''t'", "ask", "ask"],
  ['gh pr edit 5 --title "don\'t say \\"x\\""', "ask", "ask"],
  [`gh pr edit 5 --title "\\"" ; ${HIDDEN} # "`, "ask", "ask"],
  [`cd '{wt}'; gh pr edit 5 --title "\\"" ; ${HIDDEN} # "`, "ask", "ask"],
  [`gh pr edit 5 --title "a\\"" --repo=o/r --title 'b"' --title \\'`, "ask", "ask"],
  ["gh pr edit 5 --title {a,-R,other/repo}", "ask", "ask"],
  ["gh pr edit 5 --title {a,--repo=x/y}", "ask", "ask"],
  [`${DRAFT} --label {a,--repo=x/y}`, "ask", "ask"],
  ["gh pr edit 5 --title x\u0001cat --repo=o/r", "ask", "ask"],
  ["gh pr ready \u00f1", "ask", "ask"],
  ["gh pr create --draft --base dev2>&1 --title x", "ask", "ask"],
  [written("use --base develop", DRAFT), "ask", "ask"],
  // A credential helper only signs in; any other `-c` key or remote asks.
  [
    `git -c credential.helper= -c credential.helper='!gh auth git-credential' push -u origin HEAD && ${DRAFT}`,
    "return",
    "return",
  ],
  [`git -c credential.helper= -c remote.origin.url=x push && ${DRAFT}`, "ask", "ask"],
  [`git -c credential.helperx= push && ${DRAFT}`, "ask", "ask"],
  [`git push other HEAD && ${DRAFT}`, "ask", "ask"],
  [`git push >f other HEAD && ${DRAFT}`, "ask", "ask"],
  // Round 3: substitutions in double quotes, glued redirections, lane cases.
  [`cd '{wt}'; gh pr edit 5 --title "$(echo '"')" --repo=x/y --title "$(echo '"')"`, "ask", "ask"],
  ['gh pr edit 5 --title "$(gh pr ready 6 -R o/r)"', "ask", "ask"],
  ['gh pr edit 5 --title "${a[@]}"', "return", "return"],
  ['gh pr edit 5 --title "`id`"', "return", "return"],
  [`cd '{wt}'; gh pr create --base dev --title=t --body=b> --draft`, "ask", "ask"],
  ["gh pr create --base dev --title t --body b >f> --draft", "ask", "ask"],
  ["gh pr edit 5 --title=a> -F 6", "ask", "ask"],
  ["gh pr edit 5 --title a\u3000#b", "ask", "ask"],
  ["2>&1 \r && gh pr edit 5 --title t", "return", "return"],
  [
    `echo "; git -c credential.helper='"; gh repo set-default o/r; echo "' push"; gh pr ready 5`,
    "ask",
    "ask",
  ],
  ['gh pr edit 5 --title "plain text"', "allow", "allow"],
  ["gh pr edit 5 --title '$(x) `y`'", "allow", "allow"],
  ["gh pr edit 5 --body-file f 2>&1 > out.log", "allow", "allow"],
  // Text only: as before.
  ['git commit -m "fix: x; gh pr create notes"', "allow", "ask"],
  [written("gh pr create -R o/r --base main", "true"), "allow", "ask"],
  ['echo "run: git push && gh pr ready 5"', "ask", "ask"],
];

/** A repo on `feat/x` with a linked worktree and a `navori` stub whose exit code is the gate. */
function formsRepo(): { root: string; wt: string; path: string } {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "navori-prforms-")));
  const wt = join(root, "w t");
  const main = join(root, "main");
  mkdirSync(main);
  const git = (...args: string[]): void => {
    const r = spawnSync("git", args, { cwd: main, encoding: "utf8" });
    expect(r.status, r.stderr).toBe(0);
  };
  const who = ["-c", "user.name=t", "-c", "user.email=t@example.test"];
  git("init", "-q", "-b", "feat/x");
  git(...who, "commit", "-q", "--allow-empty", "-m", "x");
  git("worktree", "add", "-q", "--detach", wt);
  // The native runtime only evaluates a hook that lives in the project it runs in.
  mkdirSync(join(main, ".claude/hooks"), { recursive: true });
  writeFileSync(join(main, ".claude/hooks/pr-publisher-confirm.sh"), readFileSync(RENDERED));
  const bin = join(root, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "navori"), '#!/bin/sh\nexit "${NV_GATE:-1}"\n', { mode: 0o755 });
  return { root: main, wt, path: `${bin}:${process.env.PATH ?? ""}` };
}

function verdictFrom(r: { status: number | null; stdout: string; stderr: string }): Verdict {
  if (r.status === 2 && r.stderr.includes("Nothing ran")) return "return";
  if (r.status === 0 && r.stdout.includes('"permissionDecision":"ask"')) return "ask";
  expect([r.status, r.stdout], r.stderr).toEqual([0, ""]);
  return "allow";
}

describe.runIf(runsBash)("pr-publisher-confirm — pasa, pregunta o devuelve", () => {
  const repo = formsRepo();
  const run = (lane: string, command: string, green: boolean): Verdict => {
    // A clean environment: the native runtime defers when the runner's own variables reach it.
    const env = {
      HOME: repo.root,
      LANG: "en_US.UTF-8",
      PATH: repo.path,
      NV_GATE: green ? "0" : "1",
      CLAUDE_PROJECT_DIR: repo.root,
      // The rendered prologue would hand a shell lane to whatever `navori-rust` is on PATH.
      NAVORI_HOOK_IMPL: lane === "native" ? "rust" : "shell",
      // A loaded machine exhausts the native host-fact probe budget before the hook reads anything.
      NAVORI_TEST_HOOK_PROBE_EXTRA_MS: "4000",
    };
    const input = JSON.stringify({ ...bash(command.replaceAll("{wt}", repo.wt)), cwd: repo.root });
    const script = join(repo.root, ".claude/hooks/pr-publisher-confirm.sh");
    const [program, args] =
      lane === "native"
        ? [RUST_BIN, ["hook", "--via-command", "PreToolUse", script]]
        : [lane, [script]];
    const out = spawnSync(program, args, { cwd: repo.root, env, input, encoding: "utf8" });
    return verdictFrom(out);
  };
  const shells = spawnSync("zsh", ["-c", "exit 0"]).status === 0 ? ["bash", "zsh"] : ["bash"];

  it("usa la copia renderizada con target dev", () => {
    const source = readFileSync(RENDERED, "utf8");
    expect(source).toContain("navori_pr_target='dev'");
    expect(source).toContain("navori_pr_delivery='merge'");
  });

  it.each(TABLE)("%j", (command, green, red) => {
    for (const shell of shells) {
      expect(run(shell, command, true), `${shell} green`).toBe(green);
      expect(run(shell, command, false), `${shell} red`).toBe(red);
    }
    expect(run("native", command, false), "native red").toBe(red);
  });
});
