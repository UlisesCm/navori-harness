import { describe, it, expect, beforeAll } from "vitest";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdtempSync,
  mkdirSync,
  symlinkSync,
  readFileSync,
  writeFileSync,
  chmodSync,
  readdirSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { getCoreRoot } from "../../__tests__/helpers/asset-roots.ts";
import { shellSingleQuote } from "../../__tests__/helpers/shell-quote.ts";
import { expandHookIncludes } from "../../../../../scripts/js/hook-includes.mjs";
import { acrossShells, HOOK_SHELLS } from "./helpers/shells.ts";
import {
  createHookBatch,
  type HookBatch,
  type HookCase,
} from "../../__tests__/helpers/hook-batch.ts";

/**
 * Behavioral guard tests for core-assets/hooks/guard-destructive.sh.
 *
 * The guard reads Claude Code's PreToolUse payload from stdin and HARD-BLOCKS
 * (exit 2) destructive commands. It used to parse the payload with `jq`, which
 * is NOT preinstalled on macOS — a missing jq made the guard wave every command
 * through (fail-open). The fix extracts the command via jq → node → sed so the
 * guard keeps working with no JSON parser on PATH. These tests pin BOTH the
 * happy path and the no-parser fallback so that regression can't come back.
 */

const runsBash = process.platform !== "win32";
// The hook ships with `# navori:include` directives that `navori render` inlines.
// Expand them once here so the tests drive exactly what a rendered hook runs
// (the `{{shq:branchBase}}` placeholder is left for `renderGuard` to substitute).
const guardSource = resolve(getCoreRoot(), "core-assets/hooks/guard-destructive.sh");
const guardPath = (() => {
  const dir = mkdtempSync(join(tmpdir(), "navori-guard-src-"));
  const p = join(dir, "guard-destructive.sh");
  writeFileSync(
    p,
    expandHookIncludes(readFileSync(guardSource, "utf-8")).replace(
      "{{shq:navoriOwnedPaths}}",
      shellSingleQuote("-"),
    ),
  );
  chmodSync(p, 0o755);
  return p;
})();

const resolvedBins = new Map<string, string>();

function resolveBin(name: string): string {
  const cached = resolvedBins.get(name);
  if (cached !== undefined) return cached;

  const resolved = execFileSync("bash", ["-c", `command -v ${name}`], { encoding: "utf-8" }).trim();
  resolvedBins.set(name, resolved);
  return resolved;
}

/**
 * Whole-tree discards rule 7 blocks on a dirty repo (#1252). Shared with the
 * fast-path table so a command the rule can block is never skipped by it.
 */
const DISCARD_COMMANDS = [
  "git reset --hard",
  "git reset --hard HEAD~1",
  "git checkout -- .",
  "git checkout .",
  "git checkout -f",
  "git restore .",
  "git restore src/a.ts",
  "git restore --staged --worktree .",
  "git clean -fd",
  "git clean -fdx",
  "git clean --force",
];

/** Run the guard with `command` on stdin; returns its exit code. */
function runGuard(command: string, env?: NodeJS.ProcessEnv): number {
  return runGuardScript(guardPath, command, env);
}

/** A primed table runs hundreds of hook invocations in one process per shell. */
const PRIME_TIMEOUT_MS = 120_000;

const batches = new Map<string, HookBatch>();
const batchFor = (scriptPath: string): HookBatch => {
  let b = batches.get(scriptPath);
  if (b === undefined) batches.set(scriptPath, (b = createHookBatch(scriptPath)));
  return b;
};

/**
 * Env that only ADDS or CHANGES variables over `process.env` can ride a batch
 * (spec 0054 D4); one that drops variables (a restricted PATH) needs its own
 * process and returns `undefined`.
 */
function envOverrides(env: NodeJS.ProcessEnv | undefined): Record<string, string> | undefined {
  if (env === undefined) return {};
  const out: Record<string, string> = {};
  for (const k of Object.keys(process.env)) if (!(k in env)) return undefined;
  for (const [k, v] of Object.entries(env)) {
    if (v === undefined) return undefined;
    if (process.env[k] !== v) out[k] = v;
  }
  return out;
}

function guardCase(command: string, env?: NodeJS.ProcessEnv): HookCase | undefined {
  const overrides = envOverrides(env);
  if (overrides === undefined) return undefined;
  return { input: JSON.stringify({ tool_input: { command } }), env: overrides };
}

/**
 * Runs a whole table in ONE shell process per shell; each later `runGuard*`
 * call with the same (script, command, env) reads the cached verdict. An
 * unprimed call still does a real spawn, so priming is purely an optimization.
 */
function primeGuard(
  scriptPath: string,
  commands: readonly (string | { cmd: string; env: NodeJS.ProcessEnv })[],
): void {
  const cases = commands.flatMap((c) =>
    typeof c === "string" ? (guardCase(c) ?? []) : (guardCase(c.cmd, c.env) ?? []),
  );
  batchFor(scriptPath).prime(HOOK_SHELLS, cases);
}

/** Runs under every available shell (bash AND zsh, #391); the verdicts must agree. */
function runGuardScript(scriptPath: string, command: string, env?: NodeJS.ProcessEnv): number {
  const payload = JSON.stringify({ tool_input: { command } });
  const batchable = guardCase(command, env);
  if (batchable !== undefined) {
    return acrossShells((shell) => batchFor(scriptPath).run(shell, batchable).status);
  }
  return acrossShells((shell) => {
    try {
      execFileSync(resolveBin(shell), [scriptPath], {
        input: payload,
        env: env ?? process.env,
        stdio: ["pipe", "pipe", "pipe"],
      });
      return 0;
    } catch (err) {
      return (err as { status?: number }).status ?? -1;
    }
  });
}

/**
 * Exit code PLUS stderr, for the cases that must distinguish "a rule fired"
 * from "the script died". Under `set -euo pipefail` a broken guard exits
 * non-zero too, so an exit code alone can read as a block that never happened.
 * Only bash: this is about the reason text, and `runGuardScript` already pins
 * the bash/zsh agreement on the verdict.
 */
function runGuardVerbose(
  command: string,
  scriptPath = guardPath,
): { status: number; stderr: string; ms: number } {
  const t0 = Date.now();
  const r = spawnSync(resolveBin("bash"), [scriptPath], {
    input: JSON.stringify({ tool_input: { command } }),
    encoding: "utf-8",
  });
  return { status: r.status ?? -1, stderr: r.stderr ?? "", ms: Date.now() - t0 };
}

/**
 * The base-branch rules key off `{{shq:branchBase}}`, a live placeholder in the
 * source asset that `navori render` shell-quotes (#197). Render a temp copy with
 * the placeholder substituted the same way so force-push-to-base assertions have
 * a concrete base.
 */
const renderedGuards = new Map<string, string>();
function renderGuard(base: string): string {
  // One rendered copy per base, so a primed table and its tests share a path.
  const cached = renderedGuards.get(base);
  if (cached !== undefined) return cached;
  const p = renderGuardUncached(base);
  renderedGuards.set(base, p);
  return p;
}

function renderGuardUncached(base: string): string {
  const raw = readFileSync(guardPath, "utf-8").replace(
    /\{\{shq:branchBase\}\}/g,
    shellSingleQuote(base),
  );
  const dir = mkdtempSync(join(tmpdir(), "navori-guard-render-"));
  const p = join(dir, "guard.sh");
  writeFileSync(p, raw);
  chmodSync(p, 0o755);
  return p;
}

describe.runIf(runsBash)("guard-destructive.sh", () => {
  describe("exact render-owned copy destinations", () => {
    const inventory = [
      "CLAUDE.md",
      "AGENTS.md",
      ".claude/agents/reviewer.md",
      ".claude/skills/owned/SKILL.md",
      ".codex/hooks/guard.sh",
      ".pi/navori/hooks/guard.sh",
    ].join("\n");
    // A fixed inventory, substituted the way the render fills the placeholder, so the cases
    // below do not depend on which files a given config happens to own.
    const ownedGuard = join(mkdtempSync(join(tmpdir(), "navori-owned-")), "guard.sh");
    writeFileSync(
      ownedGuard,
      expandHookIncludes(readFileSync(guardSource, "utf-8"))
        .replace("{{shq:navoriOwnedPaths}}", shellSingleQuote(inventory))
        .replace("{{shq:branchBase}}", shellSingleQuote("main")),
    );
    const env = { ...process.env, CLAUDE_PROJECT_DIR: "/tmp/root" };
    const denied = [
      "cp x CLAUDE.md",
      "mv x ./CLAUDE.md",
      "install -m 644 x AGENTS.md",
      "ln -sf x CLAUDE.md",
      "/bin/cp x CLAUDE.md",
      "command cp x CLAUDE.md",
      "command -- cp x CLAUDE.md",
      "command -p -- cp x CLAUDE.md",
      "/usr/bin/env -i cp x CLAUDE.md",
      "env -i cp x CLAUDE.md",
      "env --ignore-environment -- cp x CLAUDE.md",
      "env -u HOME command -- cp x CLAUDE.md",
      "env --unset=HOME nohup -- cp x CLAUDE.md",
      "env --unsupported cp x CLAUDE.md",
      "\\cp x CLAUDE.md",
      "(cp x CLAUDE.md)",
      "FOO=x cp x CLAUDE.md",
      "cp x CLAUDE.md 2>&1",
      "cp x CLAUDE.md &",
      "cp x CLAUDE.md # note",
      "cp x CLAUDE.md > /tmp/log",
      "cp x CLAUDE.md &>/tmp/log",
      "cp -t . /tmp/CLAUDE.md",
      "cp -ft . /tmp/CLAUDE.md",
      "ln -sft . /tmp/CLAUDE.md",
      "cp -vft. /tmp/CLAUDE.md",
      "ln -sft.claude/agents /tmp/reviewer.md",
      "cp -Qt . /tmp/CLAUDE.md",
      "cp -ft",
      "cp -S . /tmp/CLAUDE.md",
      "cp --target-directory=. /tmp/CLAUDE.md",
      "cp /tmp/CLAUDE.md ./",
      "cp /tmp/reviewer.md .claude/agents",
      "mv CLAUDE.md /tmp/x",
      "mv .claude /tmp/archive",
      "git mv .codex backup",
      "cp x /tmp/root/CLAUDE.md",
      "cp x /tmp/root/sub/../CLAUDE.md",
      'cp x "$CLAUDE_PROJECT_DIR"/CLAUDE.md',
      'cp x "${CLAUDE_PROJECT_DIR}"/CLAUDE.md',
      'cp x "$(git rev-parse --show-toplevel)"/CLAUDE.md',
      "cp x $(git rev-parse --show-toplevel)/CLAUDE.md",
      "cp x claude.MD",
      "true && cp x CLAUDE.md",
      "cp x /tmp/ok & cp x CLAUDE.md",
      "sudo -u user cp x CLAUDE.md",
      "env FOO=x cp x CLAUDE.md",
      "cp x ${CLAUDE_PROJECT_DIR}/CLAUDE.md",
      "cp x $CLAUDE_PROJECT_DIR/CLAUDE.md",
      "cp -R /tmp/tree .claude",
      "cp --unknown x CLAUDE.md",
      "cp\tx\tCLAUDE.md",
      "cp -t",
      'cp x "CLAUDE.md',
      "cp /tmp/SKILL.md --target-directory .claude/skills/owned",
      "ln -s /tmp/reviewer.md .claude/agents/",
      "git mv CLAUDE.md /tmp/x",
      "git --no-pager mv CLAUDE.md /tmp/out",
      "git -C /tmp/root mv CLAUDE.md /tmp/out",
      "git -C/tmp/root mv .claude /tmp/archive",
      "git -C docs -C .. --no-pager mv .claude /tmp/archive",
      "git -c core.quotePath=false mv .claude /tmp/archive",
      "git --work-tree=/tmp/root mv .claude /tmp/archive",
      "git --unsupported mv .claude /tmp/archive",
      // Lines after a heredoc terminator and after an arithmetic shift are commands.
      "git commit -q -F - <<'EOF'\nmsg\nEOF\ncp x CLAUDE.md",
      "git commit -q -F - <<'EOF'\nmsg\nEOF\necho ok; cp x CLAUDE.md",
      ": $((1<<2))\ncp x CLAUDE.md",
      "let x=1<<3\ncp x CLAUDE.md",
      // A literal that an expansion can leave as the destination, or a substitution that does not split the segment (#2053).
      "cp x CLAUDE.md $(date)",
      "install -m 644 x CLAUDE.md $(true)",
      "cp x $(date) CLAUDE.md",
      "cp x CLAUDE.md `date`",
      "cp x CLAUDE.md $HOME",
      "cp CLAUDE.md $OUT",
      "cp x $(cp y CLAUDE.md)",
      "cp x `cp y CLAUDE.md`",
    ];
    // Publisher commits from the 0053 live run (rule 6d false positives).
    const publisherCommit = String.raw`git add src/text.js test/text.test.js && git commit -q -m "$(cat <<'EOF'
feat(text): agrega slugify para generar slugs de URL

Normaliza diacríticos, pasa a minúsculas y colapsa separadores en un
solo guion. Incluye pruebas de frase básica, puntuación, diacríticos,
recorte, entradas vacías y coerción de tipos.
EOF
)" ; echo exit=$?; git status --porcelain; git log -1 --stat --format='%H%n%s'; mv -f .navori/state/handoffs/receipt.txt .navori/state/handoffs/receipt.consumed.txt; git status -sb | head -1`;
    const publisherCommitStdin = String.raw`git add src/text.js test/text.test.js && git commit -q -F - <<'EOF'
feat(text): agrega slugify para generar slugs de URL

Normaliza diacríticos, pasa a minúsculas y colapsa separadores en un
solo guion. Incluye pruebas de frase básica, puntuación, diacríticos,
recorte, entradas vacías y coerción de tipos.
EOF
echo exit=$?; git status --porcelain; git log -1 --stat --format='%H%n%s'`;
    const allowed = [
      publisherCommit,
      publisherCommitStdin,
      "git commit -q -F - <<'EOF'\ndon't\ncp x CLAUDE.md\nEOF",
      "cp CLAUDE.md /tmp/x",
      "command -- cp CLAUDE.md /tmp/x",
      "env -i cp CLAUDE.md /tmp/x",
      "env -u HOME command -p -- cp x .claude/skills/user/SKILL.md",
      "cp -ft /tmp/root-other /tmp/CLAUDE.md",
      "ln -sft /tmp/root-other /tmp/CLAUDE.md",
      "cp -ft.claude/skills/user /tmp/SKILL.md",
      "git --no-pager mv .claude/skills/user /tmp/archive",
      "git -C /tmp/root-other mv CLAUDE.md /tmp/archive",
      "git -C ../root-other mv CLAUDE.md /tmp/archive",
      "git --no-pager status",
      "install -m 644 CLAUDE.md /tmp/x",
      "ln -s CLAUDE.md /tmp/link",
      "cp x /tmp/root-other/CLAUDE.md",
      "cp x ../worktree/CLAUDE.md",
      "cp x docs/CLAUDE.md",
      "cp x .claude/skills/user/SKILL.md",
      "mv .claude/skills/user /tmp/archive",
      "cp /tmp/other.md .claude/agents",
      "cp x /tmp/x # CLAUDE.md",
      "cp x /tmp/x 2>&1",
      "cp x /tmp/x & echo CLAUDE.md",
      "echo cp x CLAUDE.md",
      "cp x /tmp/x < CLAUDE.md",
      "cp x /tmp/x; echo CLAUDE.md",
      "cp x /tmp/x >> /tmp/log",
      "cp x /tmp/x &>/tmp/log",
      // Run for real by the harness: sources that do not exist, so nothing is ever written.
      "cp /nonexistent-src $(date)",
      "cp /nonexistent-src /nonexistent-dir/$(date +%s)",
      'cp /nonexistent-src "$(date)"',
      "cp /nonexistent-src $SRC",
      "cat CLAUDE.md $(date)",
    ];
    // Same hang detector as every other primer in this file: without it the 10 s default
    // hookTimeout skipped the ~100 cases below under load (#1485).
    beforeAll(
      () =>
        primeGuard(
          ownedGuard,
          [...denied, ...allowed].map((cmd) => ({ cmd, env })),
        ),
      PRIME_TIMEOUT_MS,
    );
    // Covers: R8
    it.each(denied)("blocks owned mutation: %s", (command: string) => {
      expect(runGuardScript(ownedGuard, command, env)).toBe(2);
    });
    // Covers: R8
    it("resolves relative operands against payload cwd with root containment", () => {
      acrossShells((shell) => {
        for (const [command, expected] of [
          ["cp x ../CLAUDE.md", 2],
          ["cp x CLAUDE.md", 0],
          ["cp x ../../worktree/CLAUDE.md", 0],
          ["git -C .. mv CLAUDE.md /tmp/out", 2],
          ["git -C /tmp/root mv .claude /tmp/archive", 2],
          ["git -C ../.. -C root mv CLAUDE.md /tmp/out", 2],
          ["git -C ../../root-other mv CLAUDE.md /tmp/out", 0],
        ] as const) {
          const result = spawnSync(shell, [ownedGuard], {
            input: JSON.stringify({ cwd: "/tmp/root/docs", tool_input: { command } }),
            env,
          });
          expect(result.status).toBe(expected);
        }
        return true;
      });
    });
    // Covers: R8
    it("normalizes quoted absolute roots containing spaces", () => {
      const spacedEnv = { ...process.env, CLAUDE_PROJECT_DIR: "/tmp/root with spaces/" };
      expect(runGuardScript(ownedGuard, 'cp x "/tmp/root with spaces/CLAUDE.md"', spacedEnv)).toBe(
        2,
      );
      expect(
        runGuardScript(ownedGuard, 'cp x "/tmp/root with spaces-other/CLAUDE.md"', spacedEnv),
      ).toBe(0);
    });
    // Covers: R8
    it("retains Pi control-plane copy-out denial with an explicit inventory", () => {
      const piDir = join(mkdtempSync(join(tmpdir(), "navori-copy-pi-")), ".pi/navori/hooks");
      mkdirSync(piDir, { recursive: true });
      const piGuard = join(piDir, "guard.sh");
      writeFileSync(piGuard, readFileSync(ownedGuard, "utf-8"));
      expect(runGuardScript(piGuard, "cp .pi/navori/hooks/guard.sh /tmp/x", env)).toBe(2);
    });
    // Covers: R8
    it.each(allowed)("allows unowned destination: %s", (command: string) => {
      expect(runGuardScript(ownedGuard, command, env)).toBe(0);
    });

    // #1557: rule 6d reads an interpreter heredoc body as shell, so a lone apostrophe
    // in python prose leaves a quote open and the command is blocked. 0081 narrows that
    // false positive without adopting a "this is interpreter body" model: the body is
    // skipped only when an independent read of the command confirms where every quoted
    // heredoc starts and ends, nothing in the command names a shell (`sh`, `bash`, `eval`,
    // `source`, `exec`, `xargs`, quotes dropped), and the body holds no copy verb, wrapper
    // or `$` indirection. A command still unreadable after that passes only when it names no
    // owned file or directory, no body holds a copy verb and the text outside the bodies copies
    // onto nothing owned. The rest is reported as unparseable quoting, not as a confirmed
    // "shell rewrite of a managed file".
    describe("unparseable quoting is blocked with its own message (#1557)", () => {
      const parseMsg = "could not parse the quoting of this command";
      const parseRoute =
        "Write/Edit tool (or edit the asset + navori render --apply if it is a managed file)";
      const rewriteMsg = "shell rewrite of a navori-managed file";
      const verbose = (command: string): { status: number; stderr: string } => {
        const r = spawnSync(resolveBin("bash"), [ownedGuard], {
          input: JSON.stringify({ tool_input: { command } }),
          env,
          encoding: "utf-8",
        });
        return { status: r.status ?? -1, stderr: r.stderr ?? "" };
      };
      // A python `'''` literal, the shape #1557 hit: a shell reading would pair its
      // quotes with the apostrophes of the prose inside.
      const py = (text: string): string => `python3 - <<'EOF'\nnew='''\n${text}\n'''\nEOF`;
      // The command that hit the guard while diagnosing #1557: ANSI-C `$'…'`
      // strings carry escaped apostrophes and a `cp` that is only an argument.
      const diagnosis = String.raw`grep -n "^FAST_MAX=\|FAST_MAX=" packages/core/core-assets/hooks/guard-destructive.sh | head -2; run(){ jq -n --arg c "$1" --arg cwd "$PWD" '{tool_name:"Bash",tool_input:{command:$c},cwd:$cwd,hook_event_name:"PreToolUse"}' | CLAUDE_PROJECT_DIR=$PWD bash .claude/hooks/guard-destructive.sh >/dev/null 2>&1; echo "$2 -> exit $?"; }
run $'python3 - <<\'EOF\'\nprint("it\'s")\nEOF' "corto, apostrofo, sin token"
run $'python3 - <<\'EOF\'\nprint("it\'s a cp of x")\nEOF' "corto, apostrofo + 'cp '"
run $'python3 - <<\'EOF\'\nprint("its a cp of x")\nEOF' "corto, sin apostrofo + 'cp '"
run $'cat > notes.md <<\'EOF\'\nit\'s a cp of x\nEOF' "cat heredoc, apostrofo + 'cp '"
run $'python3 - <<\'EOF\'\nprint("it\'s a cp of x")\nEOF\ncp a .claude/agents/x.md' "control: cp real a gestionado"`;
      const cases: ReadonlyArray<readonly [string, string, number]> = [
        ["python3 heredoc, apostrophe, no cp", py("the implementer's report"), 0],
        ["python3 heredoc, apostrophe and a cp in the text", py("the implementer's cp of x"), 2],
        ["python3 heredoc, cp in the text, no apostrophe", py("the implementers cp of x"), 0],
        [
          "python3 heredoc, paired apostrophes and a cp",
          py("the implementer's cp, the reviewer's"),
          0,
        ],
        ["cat heredoc, apostrophe and a cp", "cat > notes.md <<'EOF'\nit's a cp of x\nEOF", 0],
        [
          "real cp into an owned path after the heredoc",
          `${py("the implementer's cp of x")}\ncp x .claude/agents/reviewer.md`,
          2,
        ],
        ["unbalanced quote outside a heredoc still fails closed", "cp x CLAUDE.md 'unclosed", 2],
        // A shell interpreter runs its body as shell: it stays scanned as shell.
        ["bash heredoc with a cp into an owned path", "bash <<'EOF'\ncp x CLAUDE.md\nEOF", 2],
        ["the diagnosis command that was blocked", diagnosis, 2],
        // Bash unquotes the whole delimiter word, so these end at XY (or X); the
        // parser stays as it was and reads what follows as shell.
        ...(
          [
            ['X"Y"', "XY"],
            ["X'Y'", "XY"],
            ["'X'Y", "XY"],
            ["$'X'", "X"],
          ] as const
        ).map(
          ([delim, term]) =>
            [
              `python3 heredoc, composite delimiter ${delim}`,
              `python3 <<${delim}\nfoo\n${term}\necho "\n"; cp x CLAUDE.md`,
              2,
            ] as const,
        ),
        // Round 2 and the auditor challenge (P1-P15): bash runs the cp in every one.
        [
          "cat <<A | sh; python3 <<B",
          `cat <<A | sh; python3 <<B\necho "\n"; cp x CLAUDE.md\nA\nit's\nB`,
          2,
        ],
        ["P1", `python3 <<EOF; echo "\nx\n"; cp x CLAUDE.md\ny"\nEOF`, 2],
        ["P2", `python3 <<EOF \\\n; echo "\n"; cp x CLAUDE.md\nx\nEOF`, 2],
        ["P3", `true; python3 -V\ncat <<A\npython3 <<B\nA\necho "\n"; cp x CLAUDE.md\nB`, 2],
        ["P4", `cat <<A | bash \\\n; python3 <<B\necho "\n"; cp x CLAUDE.md\nA\nit's\nB`, 2],
        ["P5", `cat <<A | bash; echo "\n"; python3 <<B\necho "\n"; cp x CLAUDE.md\nA\nit's\nB`, 2],
        ["P6", `echo "\`printf "\`; python3 - <<B\n"; cp x CLAUDE.md\nB`, 2],
        ["P7", `python3 $[1<<2 ]\necho "\n"; cp x CLAUDE.md\n2`, 2],
        ["P8", `perl -pe1 <<EOF | bash\necho "\n"; cp x CLAUDE.md\nEOF`, 2],
        ["P10", `eval $(perl -pe1 <<EOF\necho "\n"; cp x CLAUDE.md\nEOF\n)`, 2],
        ["P11", `perl -pe1 <<EOF > n.sh; bash n.sh\necho "\n"; cp x CLAUDE.md\nEOF`, 2],
        ["P12", String.raw`echo $$'\'; cp x CLAUDE.md; echo '\'`, 2],
        ["P13", String.raw`echo \$'\'; cp x CLAUDE.md; echo '\'`, 2],
        ["P14", String.raw`echo $$$'\'; cp x CLAUDE.md; echo '\'`, 2],
        ["P15", `echo "\`printf "\`\npython3 - <<B\n"; cp x CLAUDE.md\nB`, 2],
        // 0081: the same shapes with a quoted delimiter, and a shell spawned by an interpreter
        // on a file an inert body wrote: the body-free retry must not reach them.
        ["P6 quoted", `echo "\`printf "\`; python3 - <<'B'\n"; cp x CLAUDE.md\nB`, 2],
        ["P15 quoted", `echo "\`printf "\`\npython3 - <<'B'\n"; cp x CLAUDE.md\nB`, 2],
        [
          "perl spawns sh on a file the body wrote",
          `cat > f <<'EOF'\necho it's\ncp x CLAUDE.md\nEOF\nperl -e "system(qq(sh f))"`,
          2,
        ],
        [
          "python spawns sh on a file the body wrote",
          `cat > f <<'EOF'\necho it's\ncp x CLAUDE.md\nEOF\npython3 -c 'import os; os.system("sh f")'`,
          2,
        ],
        [
          "/bin/cp in a body run through os.system",
          `cat > n <<'N'\nit's a note\nN\ncat > f <<'E'\n/bin/cp x CLAUDE.md\nE\npython3 -c 'import os; os.system(open("f").read())'`,
          2,
        ],
        [
          "/bin/mv in a body run through os.system",
          `cat > n <<'N'\nit's a note\nN\ncat > f <<'E'\n/bin/mv x .claude/settings.json\nE\npython3 -c 'import os; os.system(open("f").read())'`,
          2,
        ],
        ["python3 quoted heredoc, apostrophe and a cp", py("it's a cp of x"), 2],
        [
          "python3 body with a $ indirection",
          `cat > f <<'EOF'\nit's\n$CP x CLAUDE.md\nEOF\npython3 f`,
          2,
        ],
        // 0081 permits: an inert body with an apostrophe and no copy verb or shell.
        [
          "python3 heredoc, apostrophe and &str, no verb",
          "python3 - <<'EOF'\nfn f(x: &str) -> &str { it's }\nEOF",
          0,
        ],
        [
          "cat heredoc with an apostrophe, then python3 -I",
          "cat > f <<'EOF'\nit's a note\nEOF\npython3 -I - <<'EOF'\nprint(1)\nEOF",
          0,
        ],
      ];
      it.each(cases)("%s", (_name: string, command: string, expected: number) => {
        expect(runGuardScript(ownedGuard, command, env)).toBe(expected);
      });
      it.each([
        ["the original #1557 shape", py("the implementer's cp of x")],
        ["the diagnosis command", diagnosis],
      ])("%s: blocked as unparseable quoting, not as a confirmed rewrite", (_n, command) => {
        const { status, stderr } = verbose(command);
        expect(status).toBe(2);
        expect(stderr).toContain(parseMsg);
        expect(stderr).not.toContain(rewriteMsg);
        // Agents follow the route line, not the reason: it must lead to Write/Edit.
        expect(stderr).toContain(`[navori] route: ${parseRoute}\n`);
      });
      it("a confirmed owned rewrite keeps the managed-rewrite message", () => {
        const { status, stderr } = verbose("cp x CLAUDE.md");
        expect(status).toBe(2);
        expect(stderr).toContain(rewriteMsg);
        expect(stderr).not.toContain(parseMsg);
        expect(stderr).toContain("[navori] route: navori render --apply\n");
      });
    });
  });
  // Mutation smoke (spec 0054 D4): a batch that cannot see a verdict change would
  // pass vacuously, so flip every block exit in a temp copy and require the primed
  // table to follow it. Covers: R7, R9
  describe("batch harness smoke", () => {
    it("a guard with its block exit inverted flips the batched verdict", () => {
      const mutated = join(mkdtempSync(join(tmpdir(), "navori-guard-mut-")), "guard.sh");
      writeFileSync(mutated, readFileSync(guardPath, "utf-8").replace(/exit 2/g, "exit 0"));
      chmodSync(mutated, 0o755);
      const cmds = ["rm -rf /", "git commit --no-verify -m x", "ls -la"];
      primeGuard(mutated, cmds);
      primeGuard(guardPath, cmds);
      expect(cmds.map((c) => runGuardScript(guardPath, c))).toEqual([2, 2, 0]);
      expect(cmds.map((c) => runGuardScript(mutated, c))).toEqual([0, 0, 0]);
    });
  });

  describe("with a JSON parser on PATH (jq/node)", () => {
    // Every single below is payload-only: run them as ONE table per shell (spec 0055 R18). The
    // commands are the literals the cases use; one that drifts only costs a real spawn.
    beforeAll(() => {
      primeGuard(guardPath, [
        "rm -rf /",
        "git commit --no-verify -m x",
        "ls -la",
        'git commit -m "feat: x"',
        "git commit -qn -m x",
        "git commit -nq -m x",
        "x&&git commit --no-verify -m y",
        "git push --force-with-lease origin feature",
        'git commit -m "add -notify option"',
        'git commit -m "add -node support"',
        'git commit -m "add -network flag"',
        'git commit "--no-verify"',
        "git commit \\\n --no-verify -m x",
        "git -c k=v commit --no-verify",
        "command git commit --no-verify",
        "\\git commit --no-verify",
        "(git commit --no-verify)",
        "git config user.name x",
      ]);
      primeGuard(renderGuard("main"), [
        "true;git push --force main",
        "git push --force origin feature",
        "git -C /repo push --force origin main",
        'git commit -m "wip (full: format:check + test + lint)" && ' +
          "git push -u origin feat/mi-rama && gh pr create --base main --body x",
        'echo "a + b" && git push -u origin feat/x',
        "git push --force main",
        "git push origin +main",
        'git commit -m "a + b" && git push origin +main',
      ]);
    }, PRIME_TIMEOUT_MS);

    it("blocks `rm -rf /` (exit 2)", () => {
      expect(runGuard("rm -rf /")).toBe(2);
    });

    it("blocks `git commit --no-verify` (exit 2)", () => {
      expect(runGuard("git commit --no-verify -m x")).toBe(2);
    });

    it("allows a benign command (exit 0)", () => {
      expect(runGuard("ls -la")).toBe(0);
    });

    it("allows a normal commit without --no-verify (exit 0)", () => {
      expect(runGuard('git commit -m "feat: x"')).toBe(0);
    });

    // Rule 1 gap: `-n` folded into a combined short-flag token still skips hooks.
    it("blocks `git commit -qn` (combined short flags, exit 2)", () => {
      expect(runGuard("git commit -qn -m x")).toBe(2);
    });

    it("blocks `git commit -nq` (n anywhere in the token, exit 2)", () => {
      expect(runGuard("git commit -nq -m x")).toBe(2);
    });

    // Rule 2 gap: a `;`/`&`/`|` boundary with no trailing space before `git`.
    // Base-branch rules need the {{branchBase}} placeholder rendered first.
    it("blocks `true;git push --force <base>` (no space after `;`, exit 2)", () => {
      const rendered = renderGuard("main");
      expect(runGuardScript(rendered, "true;git push --force main")).toBe(2);
    });

    // #2073: the base name followed by a glued `)` or `&` is still the base.
    it.each([
      "git push --force origin main)",
      "git push --force origin main&",
      "git push -f origin main)",
    ])("blocks `%s` (terminator glued to the base, exit 2)", (cmd) => {
      expect(runGuardScript(renderGuard("main"), cmd)).toBe(2);
    });

    it.each([
      "git push origin feature)",
      "git push --force origin feature&",
      "(git push --force-with-lease origin main)",
    ])("allows `%s` (not a force-push to the base, exit 0)", (cmd) => {
      expect(runGuardScript(renderGuard("main"), cmd)).toBe(0);
    });

    it("still allows `git push --force origin feature` (not the base branch, exit 0)", () => {
      const rendered = renderGuard("main");
      expect(runGuardScript(rendered, "git push --force origin feature")).toBe(0);
    });

    it("blocks `x&&git commit --no-verify` past a tight `&&` boundary (exit 2)", () => {
      expect(runGuard("x&&git commit --no-verify -m y")).toBe(2);
    });

    it("still allows force-with-lease on a feature branch (exit 0)", () => {
      expect(runGuard("git push --force-with-lease origin feature")).toBe(0);
    });

    // A hyphen-word inside a quoted commit message must NOT trip the combined
    // short-flag pattern (`-[a-zA-Z]*n[a-zA-Z]*`), which runs over a
    // quote-stripped copy of the command exactly for this reason.
    it("does NOT block a quoted commit message containing `-notify` (exit 0)", () => {
      expect(runGuard('git commit -m "add -notify option"')).toBe(0);
    });

    it("does NOT block a quoted commit message containing `-node` (exit 0)", () => {
      expect(runGuard('git commit -m "add -node support"')).toBe(0);
    });

    it("does NOT block a quoted commit message containing `-network` (exit 0)", () => {
      expect(runGuard('git commit -m "add -network flag"')).toBe(0);
    });

    // Regression guard: a quoted skip-flag must STILL be blocked. The literal
    // `--no-verify` check runs over the quote-PRESERVING copy — an earlier fix
    // stripped all quoted spans and let `git commit "--no-verify"` slip through.
    it('blocks a quoted `git commit "--no-verify"` (exit 2)', () => {
      expect(runGuard('git commit "--no-verify"')).toBe(2);
    });

    // FIX B: a backslash-newline continuation splits the flag onto a separate
    // line; grep is line-by-line, so `--no-verify` used to evade rule 1. Joining
    // continuations before matching closes it.
    it("blocks a multi-line `git commit \\\\<NL> --no-verify` (exit 2)", () => {
      expect(runGuard("git commit \\\n --no-verify -m x")).toBe(2);
    });

    // FIX C: git global options between `git` and the subcommand, plus simple
    // wrappers (`command`/`\\git`/parens), all used to evade both rules.
    it("blocks `git -c k=v commit --no-verify` (global option, exit 2)", () => {
      expect(runGuard("git -c k=v commit --no-verify")).toBe(2);
    });

    it("blocks `command git commit --no-verify` (command wrapper, exit 2)", () => {
      expect(runGuard("command git commit --no-verify")).toBe(2);
    });

    it("blocks `\\git commit --no-verify` (leading backslash, exit 2)", () => {
      expect(runGuard("\\git commit --no-verify")).toBe(2);
    });

    it("blocks `(git commit --no-verify)` (subshell parens, exit 2)", () => {
      expect(runGuard("(git commit --no-verify)")).toBe(2);
    });

    it("blocks `git -C /repo push --force <base>` (global -C with arg, exit 2)", () => {
      const rendered = renderGuard("main");
      expect(runGuardScript(rendered, "git -C /repo push --force origin main")).toBe(2);
    });

    // FIX C negatives: the global-options relaxation must not treat a non-commit
    // subcommand as a commit.
    it("does NOT block `git config user.name x` (exit 0)", () => {
      expect(runGuard("git config user.name x")).toBe(0);
    });

    // #307: the force-push rule is scoped to the actual `git push` segment, so a
    // ` + ` in a commit message plus a base-branch name in a sibling `gh pr
    // create --base main` no longer forge a false "force-push to base".
    it("does NOT block a compound commit+push+PR whose message contains ` + ` (exit 0, #307)", () => {
      const rendered = renderGuard("main");
      expect(
        runGuardScript(
          rendered,
          'git commit -m "wip (full: format:check + test + lint)" && ' +
            "git push -u origin feat/mi-rama && gh pr create --base main --body x",
        ),
      ).toBe(0);
    });

    it("does NOT block `git push -u origin feat/x` with a ` + ` earlier in the line (exit 0, #307)", () => {
      const rendered = renderGuard("main");
      expect(runGuardScript(rendered, 'echo "a + b" && git push -u origin feat/x')).toBe(0);
    });

    // Real force-pushes to the base branch must STILL be blocked.
    it("blocks `git push --force main` (exit 2, #307)", () => {
      const rendered = renderGuard("main");
      expect(runGuardScript(rendered, "git push --force main")).toBe(2);
    });

    it("blocks a force-push refspec `git push origin +main` (exit 2, #307)", () => {
      const rendered = renderGuard("main");
      expect(runGuardScript(rendered, "git push origin +main")).toBe(2);
    });

    // The `+` refspec is only a force-push when glued to the ref (`+main`); a
    // stray `+main` in a message plus a real push to a feature branch must not
    // block, but a genuine `+main` refspec in the push still does.
    it("blocks a real `+main` refspec even next to a benign ` + ` message (exit 2, #307)", () => {
      const rendered = renderGuard("main");
      expect(runGuardScript(rendered, 'git commit -m "a + b" && git push origin +main')).toBe(2);
    });
  });

  /**
   * Runtime truth table: one row per command, one expected verdict.
   *
   * The tests above grew case by case; this table is the flat inventory of what
   * the guard blocks and what it lets through, which is the artifact a reviewer
   * actually needs to reason about a security hook. Every row that carries an
   * issue tag is a repro from the shell audit (`audit_hooks_shell.md`) — the
   * four regressions it caught are the reason the rules are now scoped to a
   * single command SEGMENT instead of the whole command string.
   */
  const VERDICTS: ReadonlyArray<{ cmd: string; blocked: boolean; why: string }> = [
    // A2 — a short flag carrying an `n` in a LATER segment used to be read as
    // the commit's `-n`, blocking two of the most common compound commands
    // there are. That false positive fires daily and teaches the operator to
    // route around the guard, which is worse than the bug.
    { cmd: 'git commit -m "fix: x" && git log --oneline -n 3', blocked: false, why: "A2" },
    { cmd: 'git commit -m "fix: x" && grep -rn TODO src/', blocked: false, why: "A2" },
    { cmd: 'git commit -m "x" && git log -n 1 | head -5', blocked: false, why: "A2" },
    { cmd: 'git commit -m "a && b -n c"', blocked: false, why: "A2, flag inside a message" },
    // A1 — the rm targets were anchored to the end of the WHOLE command, so any
    // compound command walked past both the guard and the static deny globs
    // (which only match a command that starts with `rm`).
    { cmd: "cd /tmp && rm -rf ~/", blocked: true, why: "A1" },
    { cmd: "cd /tmp && rm -rf /Users/ulisescm/Documents", blocked: true, why: "A1" },
    { cmd: "cd x && rm -rf ~ && echo ok", blocked: true, why: "A1, `~` no longer at end" },
    { cmd: "rm -rf ~/Documents", blocked: true, why: "A1, immediate child of HOME" },
    { cmd: "rm -rf /usr", blocked: true, why: "A1, system root" },
    { cmd: "rm -rf /etc/ssh", blocked: true, why: "A1, immediate child of a system root" },
    { cmd: "rm -rf /*", blocked: true, why: "A1, root with a glob" },
    // Everyday cleanup must keep working — the guard targets HOME and the
    // system roots, not any absolute path (see the rule-3 comment in the hook).
    { cmd: "rm -rf ./node_modules", blocked: false, why: "relative path" },
    { cmd: "rm -rf dist", blocked: false, why: "relative path" },
    { cmd: "cd /tmp && rm -rf build coverage", blocked: false, why: "relative paths" },
    { cmd: "rm -rf /Users/ulisescm/dev/app/node_modules", blocked: false, why: "deep path" },
    { cmd: "rm -rf /tmp/navori-test-123", blocked: false, why: "scratch dir" },
    { cmd: "rm -rf /tmp", blocked: true, why: "A1, the scratch root itself" },
    { cmd: "rm -rf /private/tmp", blocked: true, why: "A1, the same root on macOS" },
    // Pre-existing coverage that the segment scoping must not weaken.
    { cmd: "rm -rf /", blocked: true, why: "filesystem root" },
    { cmd: "rm -rf ~", blocked: true, why: "HOME" },
    { cmd: "rm -rf $PATH", blocked: true, why: "variable indirection" },
    { cmd: 'rm -rf "$BUILD_DIR"', blocked: true, why: "quoted variable" },
    { cmd: "PATH=/; rm -rf $PATH", blocked: true, why: "variable indirection, compound" },
    // Covers: R23, R24 — a variable target needs a recursive flag to block.
    { cmd: 'rm -f "$TMPDIR/x"', blocked: false, why: "R23, -f on one variable file" },
    { cmd: 'rm --force "$X"', blocked: false, why: "R23, --force without recursion" },
    { cmd: 'rm -f "$X"/*', blocked: false, why: "R23, -f over a variable glob" },
    { cmd: "rm -f $HOME/*", blocked: false, why: "R23, -f over $HOME glob" },
    { cmd: 'rm -rf "$SCRATCH"', blocked: true, why: "R24, -rf on a variable" },
    { cmd: "rm -fr $X", blocked: true, why: "R24, -fr on a variable" },
    { cmd: "rm -r $X", blocked: true, why: "R24, -r on a variable" },
    { cmd: "rm --recursive $X", blocked: true, why: "R24, --recursive on a variable" },
    { cmd: "rm -f /etc/x", blocked: true, why: "R24, system root is unchanged by -f" },
    // Covers: R24 — GNU rm takes options after operands; the flag may trail the variable.
    { cmd: "rm -f $X -r", blocked: true, why: "R24, -r after the variable" },
    { cmd: "rm -f $X -R", blocked: true, why: "R24, -R after the variable" },
    { cmd: 'rm -f "$X" --recursive', blocked: true, why: "R24, --recursive after quoted variable" },
    { cmd: "rm -f $X/sub -r", blocked: true, why: "R24, -r after a variable subpath" },
    { cmd: "rm $X -rf", blocked: true, why: "R24, combined cluster after the variable" },
    { cmd: "rm -f -- -r $X", blocked: true, why: "R24, -r token after `--` stays blocked" },
    { cmd: "rm -f $X -- y", blocked: false, why: "R23, no recursive option anywhere" },
    // #655 — `git rm --cached` rewrites the INDEX and deletes nothing. It is
    // also the fix `doctor` prescribes for an ephemeral that stayed tracked
    // (#646), so blocking it made the harness refuse its own advice the moment
    // the path came from a variable.
    { cmd: 'git rm -r --cached "$p"', blocked: false, why: "#655, index-only" },
    { cmd: 'git rm --cached -r "$p"', blocked: false, why: "#655, flag order" },
    { cmd: 'git -c k=v rm -r --cached "$p"', blocked: false, why: "#655, git global option" },
    // …and the exemption must not become a way to disarm a real deletion. These
    // four are the teeth: without them the fix is indistinguishable from a hole.
    {
      cmd: "git rm --cached x && rm -rf $HOME",
      blocked: true,
      why: "#655, the second segment still blocks",
    },
    { cmd: "rm -rf $HOME --cached", blocked: true, why: "#655, no `git`: nothing is exempt" },
    { cmd: 'git rm -r "$HOME"', blocked: true, why: "#655, without --cached it really deletes" },
    { cmd: "ls | xargs rm -rf /usr", blocked: true, why: "#655, verb stays reachable mid-segment" },
    { cmd: 'git commit "--no-verify"', blocked: true, why: "quoted skip-flag" },
    { cmd: "git commit -qn -m x", blocked: true, why: "combined short flag" },
    { cmd: "sudo git commit --no-verify", blocked: true, why: "wrapper before git" },
    { cmd: 'git commit -m "add -notify option"', blocked: false, why: "hyphen-word in message" },
    { cmd: "git push --force-with-lease origin feature", blocked: false, why: "safe rebase flow" },
    { cmd: "ls -la", blocked: false, why: "benign" },
  ];

  describe("verdict table (segment scoping, #A1/#A2 regressions)", () => {
    beforeAll(() => {
      primeGuard(
        guardPath,
        VERDICTS.map((r) => r.cmd),
      );
      primeGuard(
        renderGuard("main"),
        BASE_VERDICTS.map((r) => r.cmd),
      );
    }, PRIME_TIMEOUT_MS);

    it.each(VERDICTS)("$why: `$cmd` → $blocked", ({ cmd, blocked }) => {
      expect(runGuard(cmd)).toBe(blocked ? 2 : 0);
    });

    // Base-branch rules need `{{shq:branchBase}}` substituted, so they run
    // against a rendered copy instead of the raw asset.
    const BASE_VERDICTS: ReadonlyArray<{ cmd: string; blocked: boolean; why: string }> = [
      { cmd: "git push --force main", blocked: true, why: "force-push to base" },
      { cmd: "git push origin +main", blocked: true, why: "force refspec to base" },
      { cmd: "true;git push --force main", blocked: true, why: "tight `;` boundary" },
      { cmd: "FOO=1 git push --force main", blocked: true, why: "VAR=val prefix" },
      { cmd: "git push --force origin feature", blocked: false, why: "not the base branch" },
      { cmd: 'echo "a + b" && git push -u origin feat/x', blocked: false, why: "#307" },
    ];

    it.each(BASE_VERDICTS)("$why: `$cmd` → $blocked", ({ cmd, blocked }) => {
      expect(runGuardScript(renderGuard("main"), cmd)).toBe(blocked ? 2 : 0);
    });
  });

  /**
   * Rule 6 (#530) — shell rewrites of a file navori maintains.
   *
   * In auto mode every edit arrives as a shell command, so the mirror is one
   * `sed -i` away from the #523 freeze: the body changes, `hash=` stops
   * matching, navori marks the block hand-edited and stops updating it — in
   * silence.
   *
   * The `false` rows carry the weight. This rule sits in front of EVERY Bash
   * call an agent makes, and `.claude/progress/` writes are how the harness's
   * own handoff protocol works: blocking those would break navori with navori.
   * A rule that fires on daily work gets routed around, which is worse than no
   * rule, so the table pins what stays legal as carefully as what does not.
   */
  const MANAGED_WRITE_VERDICTS: ReadonlyArray<{ cmd: string; blocked: boolean; why: string }> = [
    { cmd: "echo x > CLAUDE.md", blocked: true, why: "truncating redirect" },
    { cmd: "echo x >| CLAUDE.md", blocked: true, why: "forced clobber survives the `|` split" },
    { cmd: "cd /tmp && echo x > AGENTS.md", blocked: true, why: "past a compound boundary" },
    { cmd: "sed -i '' s/a/b/ CLAUDE.md", blocked: true, why: "BSD in-place" },
    { cmd: "sed -i.bak s/a/b/ .claude/agents/implementer.md", blocked: true, why: "GNU suffix" },
    { cmd: "sed --in-place s/a/b/ .codex/config.toml", blocked: true, why: "long in-place flag" },
    { cmd: "cat foo | tee .claude/settings.json", blocked: true, why: "tee overwrite" },
    {
      cmd: "echo x > .claude/skills/vitest/SKILL.md",
      blocked: true,
      why: "a skill is managed too",
    },
    { cmd: "echo x > .codex/agents/reviewer.toml", blocked: true, why: "codex agents too" },
    {
      cmd: "echo x > .CLAUDE/AGENTS/a.md",
      blocked: true,
      why: "APFS is case-insensitive — uppercase path is the same file (#1035)",
    },
    {
      cmd: "cat foo | tee .Claude/Skills/x/SKILL.md",
      blocked: true,
      why: "tee overwrite, mixed case (#1035)",
    },
    {
      cmd: "sed -i '' s/a/b/ claude.MD",
      blocked: true,
      why: "sed -i, uppercase extension (#1035)",
    },
    { cmd: "echo x > CLAUDE.md; echo done", blocked: true, why: "glued `;` (#2064)" },
    { cmd: "echo x > CLAUDE.md&& echo done", blocked: true, why: "glued `&&` (#2064)" },
    { cmd: "echo x > ./AGENTS.md|cat", blocked: true, why: "glued `|` after ./ target" },
    { cmd: "(echo x > CLAUDE.md)", blocked: true, why: "glued `)` in a subshell" },
    { cmd: "cat <<< x > CLAUDE.md<in", blocked: true, why: "glued `<`" },
    { cmd: "echo x > CLAUDE.md>/dev/null", blocked: true, why: "glued `>`" },
    { cmd: "echo x > CLAUDE.md`id`", blocked: true, why: "glued backtick" },
    { cmd: "echo x | tee CLAUDE.md>/dev/null", blocked: true, why: "tee with glued `>`" },
    { cmd: "echo x | tee .claude/settings.json;ls", blocked: true, why: "tee with glued `;`" },
    { cmd: 'echo x > "CLAUDE.md"', blocked: true, why: "balanced double quotes" },
    { cmd: "echo x > './CLAUDE.md'", blocked: true, why: "balanced single quotes, ./ form" },
    // #2073: residual spellings of the same writes, deletes and base force-pushes.
    { cmd: "echo x >&CLAUDE.md", blocked: true, why: "`>&` sends stdout and stderr to the file" },
    { cmd: "echo x >& CLAUDE.md", blocked: true, why: "`>&` with a blank before the target" },
    { cmd: "echo x | tee -- CLAUDE.md", blocked: true, why: "tee after `--`" },
    { cmd: 'echo x >"CLAUDE".md', blocked: true, why: "quote spliced after the stem" },
    { cmd: 'echo x >CLA"UDE.md"', blocked: true, why: "quote spliced inside the stem" },
    { cmd: "echo x >'CLAUDE'.md", blocked: true, why: "single quote spliced after the stem" },
    { cmd: 'echo x >CLAUDE".md"', blocked: true, why: "quote spliced before the extension" },
    { cmd: "(rm -rf /)", blocked: true, why: "root delete in a subshell" },
    { cmd: "(rm -rf ~)", blocked: true, why: "home delete in a subshell" },
    { cmd: "rm -rf /&", blocked: true, why: "root delete with a glued `&`" },
    { cmd: "echo $(rm -rf /)", blocked: true, why: "root delete in a command substitution" },
    { cmd: "echo `rm -rf /`", blocked: true, why: "root delete in backticks" },
    // Everything below is daily, legitimate work.
    { cmd: "cmd >&2", blocked: false, why: "stderr redirect, not a target" },
    { cmd: "cmd 2>&1", blocked: false, why: "fd duplication" },
    { cmd: "cmd >&/dev/null", blocked: false, why: "`>&` onto /dev/null" },
    { cmd: "echo x | tee -a -- CLAUDE.md", blocked: false, why: "tee -a appends, even after `--`" },
    { cmd: "echo x | tee -- notes.txt", blocked: false, why: "tee after `--` onto another file" },
    {
      cmd: "echo x >$OUT/CLAUDE.md",
      blocked: false,
      why: "arbitrary variable prefix: the scratch route",
    },
    { cmd: 'echo x >"CLAUDE".md.bak', blocked: false, why: "spliced quote, different file" },
    { cmd: 'echo "a >CLAUDE.md"', blocked: false, why: "quoted prose, unbalanced target" },
    { cmd: "(cd /tmp && rm -rf build)", blocked: false, why: "subshell, relative delete" },
    { cmd: "rm -rf dist & ls /usr", blocked: false, why: "background delete, then a listing" },
    { cmd: 'grep -rn "> CLAUDE.md" docs', blocked: false, why: "prose in a quoted pattern" },
    { cmd: "echo '>CLAUDE.md'", blocked: false, why: "quoted text, no balanced target" },
    { cmd: "rg 'x>AGENTS.md' .", blocked: false, why: "quoted pattern" },
    {
      cmd: 'node -e "console.log(a>CLAUDE.md)"',
      blocked: true,
      why: "accepted false positive: textually identical to a subshell write ",
    },
    { cmd: "echo x > CLAUDE.md.bak", blocked: false, why: "a different file" },
    { cmd: "echo x | tee CLAUDE.md.bak", blocked: false, why: "tee onto a different file" },
    { cmd: "make 2>&1 | tee /tmp/x", blocked: false, why: "tee elsewhere" },
    {
      cmd: "cat > .codex/progress/impl_foo.md",
      blocked: false,
      why: "the handoff protocol, Codex half (#389)",
    },
    { cmd: "cat > .claude/progress/impl_foo.md", blocked: false, why: "the handoff protocol" },
    {
      cmd: "cat > .CLAUDE/PROGRESS/impl_foo.md",
      blocked: false,
      why: "the handoff protocol, any case (#1035)",
    },
    {
      cmd: "echo x > .claude/WORKTREES/x",
      blocked: false,
      why: "machine-local, any case (#1035)",
    },
    { cmd: "echo x >> CLAUDE.md", blocked: false, why: "append invalidates no hash" },
    { cmd: "cat foo | tee -a .claude/agents/notes.md", blocked: false, why: "tee -a appends" },
    {
      cmd: "echo x > .claude/settings.local.json",
      blocked: false,
      why: "machine-local, unrendered",
    },
    { cmd: "navori render --apply", blocked: false, why: "the sanctioned way to write them" },
    { cmd: "cat CLAUDE.md", blocked: false, why: "a read" },
    { cmd: "grep -n managed CLAUDE.md", blocked: false, why: "a search" },
    { cmd: 'sed -n "1,20p" CLAUDE.md', blocked: false, why: "sed WITHOUT -i is a read" },
    { cmd: "cp CLAUDE.md /tmp/backup.md", blocked: false, why: "managed path is the SOURCE" },
    { cmd: "echo x > dist/CLAUDE.md.bak", blocked: false, why: "a different file entirely" },
    {
      cmd: 'git commit -m "touches CLAUDE.md and .claude/agents/x.md"',
      blocked: false,
      why: "a message is inert",
    },
  ];

  describe("rule 6 — shell rewrites of managed files (#530)", () => {
    beforeAll(
      () =>
        primeGuard(
          guardPath,
          MANAGED_WRITE_VERDICTS.map((r) => r.cmd),
        ),
      PRIME_TIMEOUT_MS,
    );

    it.each(MANAGED_WRITE_VERDICTS)("$why: `$cmd` → $blocked", ({ cmd, blocked }) => {
      expect(runGuard(cmd)).toBe(blocked ? 2 : 0);
    });

    // #1027 — the block message must point to an absolute-path redirect as the
    // way out for files that live OUTSIDE the project (e.g. a scratchpad), since
    // rule 6 gets no exception for that case (TOCTOU: outOfScope in the ticket).
    it("blocks a relative redirect into a managed path and points to an absolute-path redirect", () => {
      const { status, stderr } = runGuardVerbose("echo x > .claude/agents/implementer.md");
      expect(status).toBe(2);
      expect(stderr).toContain("absolute path");
    });
  });

  /**
   * Rule 6b (#1034) — an absolute redirect/`tee` target INSIDE the project must
   * be caught too, not just the bare/relative forms rule 6 already covers. The
   * project path used here deliberately has a space AND a hyphen ("Dev - Docs")
   * to pin the regex-escaping of `$CLAUDE_PROJECT_DIR`'s literal value — this
   * repo's own real path has exactly that shape.
   *
   * Purely textual: no filesystem check, so this table alone doesn't prove
   * TOCTOU-safety — that property comes from NOT resolving anything (see the
   * comment above rule 6b in guard-destructive.sh and challenge_1027.md).
   */
  describe("rule 6b — absolute redirects into managed files (#1034)", () => {
    const PROJ = "/Users/x/proj";
    const PROJ_SPACED = "/Users/x/Dev - Docs/proj";
    const PROJ_OUTSIDE = "/Users/x/other-repo";

    const ROWS: ReadonlyArray<{
      cmd: string;
      cwd: string;
      blocked: boolean;
      why: string;
    }> = [
      {
        cmd: `echo x > ${PROJ}/CLAUDE.md`,
        cwd: PROJ,
        blocked: true,
        why: "absolute redirect, unquoted, project path without spaces",
      },
      {
        cmd: `echo x > "${PROJ_SPACED}/CLAUDE.md"`,
        cwd: PROJ_SPACED,
        blocked: true,
        why: "absolute redirect, quoted, project path WITH spaces (#1034)",
      },
      {
        cmd: `cat foo | tee "$CLAUDE_PROJECT_DIR/.claude/agents/a.md"`,
        cwd: PROJ_SPACED,
        blocked: true,
        why: "tee, unresolved $CLAUDE_PROJECT_DIR text, quoted",
      },
      {
        cmd: "echo x >| ${CLAUDE_PROJECT_DIR}/AGENTS.md",
        cwd: PROJ,
        blocked: true,
        why: "forced clobber, braced ${CLAUDE_PROJECT_DIR} text",
      },
      // Round 2 (review score:92): quoting only the variable expansion and
      // leaving the rest of the path unquoted is ordinary POSIX style, not an
      // edge case — the quote must be optional AROUND THE PREFIX TOKEN, not
      // just at the two ends of the whole match.
      {
        cmd: 'echo x > "$CLAUDE_PROJECT_DIR"/CLAUDE.md',
        cwd: PROJ,
        blocked: true,
        why: "quoted $VAR + unquoted rest, redirect (#1034 round 2)",
      },
      {
        cmd: 'cat foo | tee "$CLAUDE_PROJECT_DIR"/CLAUDE.md',
        cwd: PROJ,
        blocked: true,
        why: "quoted $VAR + unquoted rest, tee (#1034 round 2)",
      },
      {
        cmd: 'echo x > "${CLAUDE_PROJECT_DIR}"/CLAUDE.md',
        cwd: PROJ,
        blocked: true,
        why: "quoted ${VAR} + unquoted rest, redirect (#1034 round 2)",
      },
      {
        cmd: 'cat foo | tee "${CLAUDE_PROJECT_DIR}"/CLAUDE.md',
        cwd: PROJ,
        blocked: true,
        why: "quoted ${VAR} + unquoted rest, tee (#1034 round 2)",
      },
      {
        cmd: `echo x > "${PROJ}"/CLAUDE.md`,
        cwd: PROJ,
        blocked: true,
        why: "quoted literal prefix + unquoted rest (#1034 round 2)",
      },
      // #2073: `$PWD`, `${PWD}` and `$(pwd)` spell the project root when the command runs from it.
      { cmd: "echo x >$PWD/CLAUDE.md", cwd: PROJ, blocked: true, why: "`$PWD` prefix (#2073)" },
      {
        cmd: 'echo x >"$PWD/CLAUDE.md"',
        cwd: PROJ,
        blocked: true,
        why: "quoted `$PWD` prefix (#2073)",
      },
      { cmd: "echo x >${PWD}/CLAUDE.md", cwd: PROJ, blocked: true, why: "`${PWD}` prefix (#2073)" },
      { cmd: "echo x >$(pwd)/CLAUDE.md", cwd: PROJ, blocked: true, why: "`$(pwd)` prefix (#2073)" },
      {
        cmd: "echo x | tee -- $PWD/CLAUDE.md",
        cwd: PROJ,
        blocked: true,
        why: "tee after `--`, `$PWD` prefix (#2073)",
      },
      {
        cmd: "echo x >$PWD/out.txt",
        cwd: PROJ,
        blocked: false,
        why: "`$PWD` onto a file that is not managed (#2073)",
      },
      // Everything below stays legal.
      {
        cmd: `echo x > ${PROJ_OUTSIDE}/CLAUDE.md`,
        cwd: PROJ,
        blocked: false,
        why: "absolute managed path OUTSIDE the project — #1036's own escape",
      },
      {
        cmd: `cat foo | tee ${PROJ_OUTSIDE}/.claude/agents/a.md`,
        cwd: PROJ,
        blocked: false,
        why: "tee, absolute managed path OUTSIDE the project",
      },
      {
        cmd: `echo x > ${PROJ}-otro/CLAUDE.md`,
        cwd: PROJ,
        blocked: false,
        why: "a sibling dir sharing the prefix is not the project (#1034)",
      },
      {
        cmd: `echo x > ${PROJ}/.claude/progress/x.md`,
        cwd: PROJ,
        blocked: false,
        why: "the handoff protocol stays allowed in absolute form too",
      },
    ];

    beforeAll(
      () =>
        primeGuard(
          guardPath,
          ROWS.map(({ cmd, cwd }) => ({ cmd, env: { ...process.env, CLAUDE_PROJECT_DIR: cwd } })),
        ),
      PRIME_TIMEOUT_MS,
    );

    it.each(ROWS)("$why: `$cmd` → $blocked", ({ cmd, cwd, blocked }) => {
      expect(runGuard(cmd, { ...process.env, CLAUDE_PROJECT_DIR: cwd })).toBe(blocked ? 2 : 0);
    });

    it("without CLAUDE_PROJECT_DIR set, an absolute target is not blocked by rule 6b", () => {
      const env = { ...process.env };
      delete env.CLAUDE_PROJECT_DIR;
      expect(runGuard(`echo x > ${PROJ}/CLAUDE.md`, env)).toBe(0);
    });

    // Round 2 (review score:60): a trailing slash on CLAUDE_PROJECT_DIR must
    // not require a doubled `//` to keep matching.
    it("blocks an absolute target when CLAUDE_PROJECT_DIR carries a trailing slash", () => {
      expect(
        runGuard(`echo x > ${PROJ}/CLAUDE.md`, { ...process.env, CLAUDE_PROJECT_DIR: `${PROJ}/` }),
      ).toBe(2);
    });
  });

  /**
   * #462 — the guard is scoped to what the shell EXECUTES, never to the text a
   * command merely WRITES.
   *
   * Documenting a security fix means quoting the attack it defends against, so
   * the text-only match blocked the very PR bodies that describe it (#403 could
   * not write its own). What the decision explicitly does NOT excuse is writing
   * a script and running it: that is still an execution.
   *
   * The table below is the record of the attempts that have been MADE, not a
   * proof that none is left — the first review of #462 found four the original
   * pass had missed, and calling the list complete is what let them ship. The
   * frontier the guard actually defends is stated in the hook itself (the "NOT
   * inert" block): a KNOWN interpreter in command position behind simple
   * wrappers and prefixes. Any other runner (`npx tsx`, `lua`, `make -f`,
   * `find … -exec`) escapes by design, same class as the `sh -c` / `eval`
   * limitation. A new attempt that lands belongs here as a row.
   */
  describe("inert content — written text vs executed text (#462)", () => {
    beforeAll(
      () =>
        primeGuard(renderGuard("main"), [
          ...WRITES.map((r) => r.cmd),
          ...BYPASS_ATTEMPTS.map((r) => r.cmd),
          ...BYPASS_ATTEMPTS_BASE.map((r) => r.cmd),
        ]),
      PRIME_TIMEOUT_MS,
    );

    // 1. Writing a file whose CONTENT quotes a destructive command: passes.
    const WRITES: ReadonlyArray<{ cmd: string; why: string }> = [
      {
        cmd: "cat > /tmp/body.md <<'EOF'\nel fix bloquea rm -rf / y rm -rf ~/\nEOF",
        why: "quoted heredoc",
      },
      {
        cmd: "cat > /tmp/body.md <<EOF\nel fix bloquea rm -rf /usr\nEOF",
        why: "unquoted heredoc, no substitution",
      },
      { cmd: "cat > /tmp/x.md <<-'EOF'\n\trm -rf ~/\n\tEOF", why: "indented `<<-` heredoc" },
      {
        cmd: "cat > \"/tmp/mi archivo.md\" <<'EOF'\nrm -rf ~/\nEOF",
        why: "quoted destination path",
      },
      { cmd: "cat > /tmp/b.md <<'MSG'\nrm -rf ~/\nMSG", why: "custom delimiter" },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nrm -rf ~/\nEOF\n\ngh pr create --body-file /tmp/b.md",
        why: "the #403 flow end to end",
      },
      {
        cmd: "gh pr create --body-file /tmp/body.md",
        why: "--body-file: content is not in the command",
      },
      { cmd: "git commit -F /tmp/msg.txt", why: "git commit -F: same" },
      {
        cmd: 'git commit -m "fix: bloquea rm -rf ~/ en el guard"',
        why: "commit message quoting the attack",
      },
      {
        cmd: 'gh pr create --title x --body "el ataque era rm -rf ~/ y ahora no corre"',
        why: "PR body quoting the attack",
      },
      { cmd: 'git commit -m "docs: no uses --no-verify"', why: "message naming the skip-flag" },
      {
        cmd: "cat > /tmp/x.md <<'EOF'\ngit commit --no-verify\ngit push --force main\nEOF",
        why: "body quoting rules 1 and 2",
      },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\n:(){ :|:& };:\ndd if=/dev/zero of=/dev/disk0\nEOF",
        why: "body quoting rules 4 and 5",
      },
      // The other half of the four remedies below: each one had to close its
      // bypass WITHOUT re-blocking the prose #462 exists to allow, so the prose
      // that sits closest to each remedy is pinned here too.
      {
        cmd: "gh pr create --body \"don't use rm -rf ~/ here, it's blocked\"",
        why: "3 · apostrophes with NO substitution stay inert",
      },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nit's the rm -rf ~/ case, don't ship it\nEOF",
        why: "3 · the same inside a heredoc body",
      },
      {
        cmd: "echo \"a << EOF\"\ncat > /tmp/b.md <<'EOF'\nrm -rf ~/\nEOF",
        why: "4 · a real opener after a line whose `<<` is quoted",
      },
      {
        cmd: 'git commit -m "fix(hooks): bloquea rm -rf ~/ (guard)"',
        why: "1 · parens in a message are not a subshell",
      },
      {
        cmd: 'git commit -m "docs: usa command git en vez de rm -rf ~/"',
        why: "1 · `command` in a message is not a wrapper",
      },
    ];

    it.each(WRITES)("writes, does not run — $why (exit 0)", ({ cmd }) => {
      expect(runGuardScript(renderGuard("main"), cmd)).toBe(0);
    });

    // 2 + 3. Running that same payload — directly, or in the second step of a
    //        write-then-execute — stays blocked. Every row here was an attempt
    //        to reach an execution THROUGH the #462 exception.
    const BYPASS_ATTEMPTS: ReadonlyArray<{ cmd: string; why: string }> = [
      { cmd: "rm -rf /", why: "2 · running the payload the body quotes" },
      {
        // A runner named by a VARIABLE used to escape the tell: the frontier the
        // hook DECLARES is what justifies leaving other runners out, so a hole in
        // it undermines the trade-off rather than just the case (#462 review, obs 8).
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\n$SHELL /tmp/p.md",
        why: "3 · runner named by a variable",
      },
      { cmd: "git commit --no-verify -m x", why: "2 · same, rule 1" },
      {
        cmd: "cat > /tmp/p.sh <<'EOF'\nrm -rf ~/\nEOF\nbash /tmp/p.sh",
        why: "3 · write a script, run it",
      },
      {
        cmd: "cat > /tmp/p <<'EOF'\nrm -rf ~/\nEOF\nbash /tmp/p",
        why: "3 · same, extensionless target",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\nsource /tmp/p.md",
        why: "3 · `source` instead of bash",
      },
      { cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\n. /tmp/p.md", why: "3 · the `.` builtin" },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\nsudo bash /tmp/p.md",
        why: "3 · sudo wrapper",
      },
      {
        cmd: "cat > /tmp/p.txt <<'EOF'\nrm -rf ~/\nEOF\nchmod +x /tmp/p.txt && /tmp/p.txt",
        why: "3 · chmod +x, then the path itself",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\nFOO=1 /tmp/p.md",
        why: "3 · VAR=val before the path",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\nxargs -a /tmp/p.md sh",
        why: "3 · xargs as the runner",
      },
      {
        cmd: "tee /tmp/p.sh <<'EOF'\nrm -rf ~/\nEOF",
        why: "3 · a script written with tee (no `>`)",
      },
      { cmd: "cat <<'EOF' > /tmp/p.sh\nrm -rf ~/\nEOF", why: "3 · redirect after the opener" },
      { cmd: "bash <<'EOF'\nrm -rf ~/\nEOF", why: "3 · the heredoc IS the program" },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\ntext\nEOF\ncat > /tmp/q.sh <<'EOF2'\nrm -rf ~/\nEOF2",
        why: "3 · a second heredoc writing a script",
      },
      {
        cmd: 'git commit -m "$(rm -rf / )"',
        why: "a substitution is an invocation, not a message",
      },
      { cmd: 'gh pr create --body "$(rm -rf ~/ )"', why: "the same in a PR body" },
      { cmd: 'echo "a << EOF"\nrm -rf ~/', why: "a `<<` inside a string opens no heredoc" },
      { cmd: "echo 'a << EOF'\nrm -rf ~/\nEOF", why: "the same, single-quoted" },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nbody\nEOF\nrm -rf ~/",
        why: "a real command AFTER the body ends",
      },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nbody\nEOF\ndd if=/dev/zero of=/dev/disk0",
        why: "the same, rule 5",
      },
      { cmd: 'git commit -m "x" ; rm -rf ~', why: "a real command after an elided message" },
      { cmd: 'git commit -m "x" --no-verify', why: "the skip-flag OUTSIDE the elided value" },
      { cmd: 'git commit -m "x ; rm -rf ~', why: "an unbalanced quote elides nothing" },
      {
        cmd: "gh pr create --body-file /tmp/b.md && rm -rf /",
        why: "--body-file next to a real rm",
      },
      // Rules 4 and 5 read `live` too now, and neither had a single blocking
      // assertion in this suite before #462 — pin them, or a later change to
      // `live` could switch them off with nothing turning red.
      { cmd: ":(){ :|:& };:", why: "rule 4 · the bare fork bomb" },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nbody\nEOF\n:(){ :|:& };:",
        why: "rule 4 · after an elided body",
      },
      { cmd: "dd if=/dev/zero of=/dev/disk0", why: "rule 5 · raw block device" },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nbody\nEOF\ncat /dev/zero > /dev/sda",
        why: "rule 5 · after an elided body",
      },
      // The four bypasses the #462 review measured as BLOCK-on-`main` →
      // pass-with-the-diff. Each one is a hole the ORIGINAL #462 pass opened, so
      // each stays here as a permanent case: reverting any of the four remedies
      // turns these red.
      //
      // 1 · the execution tell reads a copy normalized like FIX C, so a wrapper
      //     between the boundary and the interpreter no longer hides it.
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\n(bash /tmp/p.md)",
        why: "1 · interpreter inside a subshell",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\n{ bash /tmp/p.md; }",
        why: "1 · interpreter inside a brace group",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\n\\bash /tmp/p.md",
        why: "1 · backslash-escaped interpreter",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\n\"bash\" /tmp/p.md",
        why: "1 · quoted interpreter",
      },
      // 2 · the prefix group takes the prefix's OWN arguments, so the runner is
      //     still found behind `sudo -u me`, `env FOO=1`, `timeout 5`.
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\nsudo -u me bash /tmp/p.md",
        why: "2 · sudo with a flag and its value",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\nenv FOO=1 bash /tmp/p.md",
        why: "2 · env with a VAR=val argument",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\ntimeout 5 bash /tmp/p.md",
        why: "2 · timeout with a numeric argument",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\npython3.11 /tmp/p.md",
        why: "2 · a versioned interpreter name",
      },
      {
        cmd: "cat > /tmp/p.md <<'EOF'\nrm -rf ~/\nEOF\nfish /tmp/p.md",
        why: "2 · a shell missing from the list",
      },
      // 3 · the substitution check also reads the double-quoted spans, where an
      //     apostrophe is LITERAL and used to swallow the `$(` with it.
      {
        cmd: "git commit -m \"it's fine $(rm -rf / ) it's\"",
        why: "3 · apostrophes around a live substitution",
      },
      {
        cmd: "gh pr create --body \"don't $(rm -rf ~ ) don't\"",
        why: "3 · the same in a PR body",
      },
      // 4 · a line whose quotes do not pair up is a NON-opener: inventing a
      //     heredoc there elided the real commands that followed.
      { cmd: 'echo "a \\" << EOF"\nrm -rf ~/', why: "4 · escaped quote fakes an opener" },
      { cmd: 'echo "a" b" << EOF\nrm -rf ~/', why: "4 · odd quote count fakes an opener" },
      // 5 · the script-extension match is case-insensitive: on macOS's
      //     case-insensitive filesystem `p.SH` is the same file as `p.sh`.
      { cmd: "cat > /tmp/P.SH <<'EOF'\nrm -rf ~/\nEOF", why: "5 · uppercase script extension" },
      { cmd: "cat > /tmp/p.tsx <<'EOF'\nrm -rf ~/\nEOF", why: "5 · `.tsx`, sibling of `.ts`" },
    ];

    it.each(BYPASS_ATTEMPTS)("still blocked — $why (exit 2)", ({ cmd }) => {
      expect(runGuardScript(renderGuard("main"), cmd)).toBe(2);
    });

    const BYPASS_ATTEMPTS_BASE: ReadonlyArray<{ cmd: string; why: string }> = [
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nbody\nEOF\ngit push --force main",
        why: "a real force-push after the body",
      },
      {
        cmd: 'git commit -m "x" && git push --force main',
        why: "the same after an elided message",
      },
    ];

    it.each(BYPASS_ATTEMPTS_BASE)("still blocked — $why (exit 2)", ({ cmd }) => {
      expect(runGuardScript(renderGuard("main"), cmd)).toBe(2);
    });

    // The shell's own reading is the reference: a terminator line that is not
    // EXACTLY the delimiter keeps the heredoc open, so `EOF && rm -rf ~` is
    // body text and nothing runs. Blocking it would be a false positive.
    it("treats a non-exact terminator line as body, like the shell does (exit 0)", () => {
      expect(runGuard("cat > /tmp/b.md <<'EOF'\ntext\nEOF && rm -rf ~")).toBe(0);
    });
  });

  /**
   * #509 — the FLAGS axis, which the table above never varied.
   *
   * Every one of its ~30 `rm` rows spells the flags `-rf`. That table is
   * exhaustive on the TARGET axis (`/`, `~`, `/tmp`, `$VAR`, relative, deep,
   * quoted) and blind on the flag one, because it was written from the shape of
   * the regex instead of from the rule the regex is supposed to express:
   * "a recursive rm over a sensitive path". The regex matched flags with a
   * LOWERCASE class (`[rf]`), so three everyday spellings of the same command
   * walked straight through a guard whose whole job is to stop them:
   * `rm -R ~/`, `rm --recursive --force ~/`, and `rm -rf --no-preserve-root /`
   * — the last one being both the command that erases the system root and the
   * only one that also evades the static `deny` globs.
   *
   * So this matrix CROSSES the two axes: every spelling of "recursive/force"
   * against both a sensitive target (must block) and an everyday one (must
   * still pass). A future rule that widens one axis by breaking the other turns
   * this red.
   */
  describe("rm flag equivalences × targets (#509)", () => {
    beforeAll(
      () =>
        primeGuard(guardPath, [
          ...BLOCKED.map((r) => r.cmd),
          ...ALLOWED.map((r) => r.cmd),
          ...NO_PRESERVE_ROOT,
          ...RM_FLAGS.filter(({ flags }) => isForceOnly(flags)).map(
            ({ flags }) => `rm ${flags} "$BUILD_DIR"`,
          ),
        ]),
      PRIME_TIMEOUT_MS,
    );

    const RM_FLAGS: ReadonlyArray<{ flags: string; why: string }> = [
      { flags: "-rf", why: "canonical" },
      { flags: "-fr", why: "combined, reversed" },
      { flags: "-r", why: "recursive alone" },
      { flags: "-f", why: "force alone" },
      { flags: "-R", why: "`-R` is `-r` in POSIX, GNU and BSD" },
      { flags: "-fR", why: "uppercase inside a combined token" },
      { flags: "-Rf", why: "the same, other order" },
      { flags: "--recursive", why: "long form" },
      { flags: "--force", why: "long form" },
      { flags: "--recursive --force", why: "two long forms" },
      { flags: "--force --recursive", why: "…in the other order" },
      { flags: "-r --force", why: "short + long" },
      { flags: "--recursive -f", why: "long + short" },
      { flags: "-rf --", why: "end-of-options separator before the target" },
      { flags: "-rf --one-file-system", why: "an unrelated long option between" },
    ];
    /** Targets the guard exists to protect (rule 3's COVERED list). */
    const SENSITIVE = ["~/", "/", "/usr", '"$BUILD_DIR"'];
    /** Everyday cleanup, which must keep working whatever the flag spelling. */
    const EVERYDAY = ["node_modules", "./build"];

    // ANTI-FALSE-GREEN: pin the matrix's own shape. Without it, dropping the
    // uppercase or long-form rows would silently restore the exact blind spot
    // this block exists for, and the suite would still be green.
    it("crosses both axes — flag spellings and targets", () => {
      expect(RM_FLAGS.length).toBeGreaterThanOrEqual(12);
      expect(RM_FLAGS.some((f) => /-[a-z]*R/.test(f.flags))).toBe(true);
      expect(RM_FLAGS.some((f) => f.flags.includes("--recursive"))).toBe(true);
      expect(RM_FLAGS.some((f) => f.flags.includes("--force"))).toBe(true);
      expect(SENSITIVE.length).toBeGreaterThan(1);
      expect(EVERYDAY.length).toBeGreaterThan(1);
    });

    // Covers: R23, R24 — a VARIABLE target blocks only with a recursive flag; a
    // force-only spelling (`-f`, `--force`) over a variable is everyday cleanup.
    const isForceOnly = (flags: string): boolean =>
      !/(^|\s)(-[a-zA-Z]*[rR][a-zA-Z]*|--recursive)(\s|$)/.test(flags);
    const BLOCKED = RM_FLAGS.flatMap(({ flags, why }) =>
      SENSITIVE.filter((t) => !(t.includes("$") && isForceOnly(flags))).map((target) => ({
        cmd: `rm ${flags} ${target}`,
        why,
      })),
    );
    it.each(BLOCKED)("blocks `$cmd` ($why)", ({ cmd }) => {
      expect(runGuard(cmd)).toBe(2);
    });

    it.each(RM_FLAGS.filter(({ flags }) => isForceOnly(flags)))(
      "allows force-only `rm $flags` over a variable (R23)",
      ({ flags }) => {
        expect(runGuard(`rm ${flags} "$BUILD_DIR"`)).toBe(0);
      },
    );

    const ALLOWED = RM_FLAGS.flatMap(({ flags, why }) =>
      EVERYDAY.map((target) => ({ cmd: `rm ${flags} ${target}`, why })),
    );
    it.each(ALLOWED)("still allows `$cmd` ($why)", ({ cmd }) => {
      expect(runGuard(cmd)).toBe(0);
    });

    /**
     * `--no-preserve-root` disarms the last safety net `rm` itself has, and
     * nothing inside an agent has a legitimate use for it — so it blocks on its
     * own, whatever the target and wherever it sits among the flags. It was the
     * worst row of the bypass: its mere presence broke the flag match, so the
     * ONE command that erases the system root was the one the guard let past.
     */
    const NO_PRESERVE_ROOT = [
      "rm -rf --no-preserve-root /",
      "rm --no-preserve-root -rf /",
      "rm --no-preserve-root -r /",
      "rm -R --no-preserve-root /",
      "rm --no-preserve-root --recursive --force /",
      "cd /tmp && rm -rf --no-preserve-root /",
      // Not even over a harmless-looking target: the flag is the tell.
      "rm --no-preserve-root -rf ./build",
    ];
    it.each(NO_PRESERVE_ROOT)("blocks `%s`", (cmd) => {
      expect(runGuard(cmd)).toBe(2);
    });

    // ANTI-FALSE-GREEN: a guard that DIED (bad syntax, a missing tool under
    // `set -euo pipefail`) also exits non-zero, so "exit 2" alone does not
    // prove a rule fired. Read the reason, and read the silence on the way out.
    it("blocks because a RULE fired, not because the guard fell over", () => {
      const blocked = runGuardVerbose("rm -R ~/");
      expect(blocked.status).toBe(2);
      expect(blocked.stderr).toContain("BLOCKED by guard-destructive");
      expect(blocked.stderr).toContain("recursive rm");

      const aggravated = runGuardVerbose("rm -rf --no-preserve-root /");
      expect(aggravated.status).toBe(2);
      expect(aggravated.stderr).toContain("--no-preserve-root");

      const allowed = runGuardVerbose("rm -R ./build");
      expect(allowed.status).toBe(0);
      expect(allowed.stderr).toBe("");
    });
  });

  /**
   * #509, second half — the SAME defect one axis over.
   *
   * The rule matched `rm`, then the flags, then ONE target, and stopped there.
   * A harmless path in first position therefore detached the rule from
   * everything that followed it, and these two erased the filesystem root and
   * HOME with exit 0:
   *
   *     rm -rf build /            exit=0
   *     rm -rf node_modules ~/    exit=0
   *
   * `rm` takes a LIST of operands and deletes every one of them, so whether an
   * operand is sensitive is a property of its SHAPE (root / home / variable),
   * never of its POSITION. This matrix varies the position the same way the
   * block above varies the flag spelling — and crosses the two, because the
   * fix has to hold for `-R`/`--recursive` as well as for `-rf`.
   *
   * The negative rows carry the other half of the bargain: `rm -rf build
   * coverage` has no sensitive operand and must keep passing, or the fix trades
   * a bypass for a false positive that fires daily.
   */
  describe("rm operand LISTS — every operand counts, not just the first (#509)", () => {
    beforeAll(
      () =>
        primeGuard(guardPath, [
          ...LIST_BLOCKED.map((r) => r.cmd),
          ...PERMUTED,
          ...LIST_ALLOWED.map((r) => r.cmd),
        ]),
      PRIME_TIMEOUT_MS,
    );

    /** The axis here is position, so the flag axis stays at one row per family. */
    const LIST_FLAGS = ["-rf", "-R", "--recursive"];
    /** Harmless operands that sit BEFORE the sensitive one. */
    const LIST_PREFIXES = [
      { ops: "build", why: "sensitive operand is 2nd" },
      { ops: "node_modules dist", why: "…3rd" },
      { ops: "a b c", why: "…4th" },
    ];
    const LIST_TARGETS = ["/", "~/", "$HOME", "/usr"];

    const LIST_BLOCKED = LIST_FLAGS.flatMap((flags) =>
      LIST_PREFIXES.flatMap(({ ops, why }) =>
        LIST_TARGETS.map((target) => ({ cmd: `rm ${flags} ${ops} ${target}`, why })),
      ),
    );
    it.each(LIST_BLOCKED)("blocks `$cmd` ($why)", ({ cmd }) => {
      expect(runGuard(cmd)).toBe(2);
    });

    // GNU `rm` permutes its argv, so an operand can sit BEFORE the flags and
    // the delete is still recursive. `rm build -rf /` erases the root on Linux.
    const PERMUTED = [
      "rm build -rf /",
      "rm dist -R ~/",
      "rm a b --recursive $HOME",
      "rm x -rf /usr",
    ];
    it.each(PERMUTED)("blocks `%s` (operand before the flag, GNU permutation)", (cmd) => {
      expect(runGuard(cmd)).toBe(2);
    });

    /**
     * The false-positive budget. Every row has TWO OR MORE operands and NONE of
     * them is sensitive, which is the exact shape the fix widened — if scanning
     * the whole operand list had been done by dropping the target check, these
     * would all turn red.
     */
    const LIST_ALLOWED: ReadonlyArray<{ cmd: string; why: string }> = [
      { cmd: "rm -rf build coverage", why: "two relative paths — the verdict table's row" },
      { cmd: "rm -rf dist .cache", why: "…including a dotted one" },
      { cmd: "rm -rf a b c", why: "three relative paths" },
      { cmd: "rm -R node_modules ./build", why: "the same under the `-R` spelling" },
      { cmd: "rm --recursive --force dist coverage", why: "…and under the long spelling" },
      {
        cmd: "rm -rf /Users/me/dev/app/node_modules /tmp/x/y",
        why: "two DEEP absolute paths, both out of scope by design",
      },
      // A redirection destination is not an operand: `rm` deletes nothing there,
      // so the token after `>` must not be read as a target.
      { cmd: "rm -rf dist > /dev/null", why: "redirection target, spaced" },
      { cmd: "rm -rf dist 2> /dev/null", why: "…on fd 2" },
      { cmd: "rm -rf dist 2>/dev/null", why: "…glued to the operator" },
    ];
    it.each(LIST_ALLOWED)("still allows `$cmd` ($why)", ({ cmd }) => {
      expect(runGuard(cmd)).toBe(0);
    });

    // ANTI-FALSE-GREEN on the table's own shape: the old rule stopped at the
    // FIRST token after the flags, so a row with a single token there would
    // have passed before the fix and proves nothing about it.
    it("only asserts rows with something PAST the first operand", () => {
      /** Tokens after `rm` and its leading flags — what the old rule ignored. */
      const tail = (cmd: string) =>
        cmd
          .replace(/^rm\s+/, "")
          .split(/\s+/)
          .filter((token, i, all) => all.slice(0, i + 1).some((t) => !t.startsWith("-")));
      for (const { cmd } of [...LIST_ALLOWED, ...LIST_BLOCKED]) {
        expect({ cmd, pastFirstOperand: tail(cmd).length > 1 }).toEqual({
          cmd,
          pastFirstOperand: true,
        });
      }
      expect(LIST_FLAGS.some((f) => f.includes("R"))).toBe(true);
      expect(LIST_FLAGS.some((f) => f.startsWith("--"))).toBe(true);
    });

    // ANTI-FALSE-GREEN on the verdict: under `set -euo pipefail` a guard that
    // DIED also exits non-zero, so exit 2 alone does not prove a rule fired.
    it("blocks because a RULE fired, not because the guard fell over", () => {
      const blocked = runGuardVerbose("rm -rf build /");
      expect(blocked.status).toBe(2);
      expect(blocked.stderr).toContain("BLOCKED by guard-destructive");
      expect(blocked.stderr).toContain("recursive rm");

      const allowed = runGuardVerbose("rm -rf build coverage");
      expect(allowed.status).toBe(0);
      expect(allowed.stderr).toBe("");
    });
  });

  /**
   * The QUOTING axis — the third one, and the one both matrices above were
   * blind to.
   *
   * The flag matrix varies flags, the operand matrix varies position, and every
   * row of both spells its target BARE. The shell strips a quote around an
   * operand before `rm` ever sees it, so `rm -rf "/"` erases exactly what
   * `rm -rf /` erases — and it returned 0, together with `'/'`, `"/usr"`,
   * `"~"`, `"/tmp"`, `rm -r "/"` and `rm -rf build "/etc"`.
   *
   * What made it worse than a plain hole was its SHAPE: `rm -rf "~/"` DID
   * block, by accident — the home pattern's path-component class swallowed the
   * closing quote as if it were a path character, which the root pattern cannot
   * do. A spot-check on the obvious spelling therefore reported the axis as
   * covered, and the hook's own `NOT COVERED` block never listed it.
   *
   * So this matrix crosses quoting × target × flag spelling, with the everyday
   * targets carried through the same crossing: closing a bypass by widening the
   * match is only half the trade if the other half fires daily.
   */
  describe("rm target QUOTING — a quoted target is the same target", () => {
    beforeAll(
      () =>
        primeGuard(guardPath, [
          ...QUOTED_BLOCKED.map((r) => r.cmd),
          ...QUOTED_FLAGS.map((r) => r.cmd),
          ...QUOTED_LISTS,
          ...QUOTED_ALLOWED.map((r) => r.cmd),
        ]),
      PRIME_TIMEOUT_MS,
    );

    const QUOTES: ReadonlyArray<{ open: string; close: string; why: string }> = [
      { open: "", close: "", why: "bare" },
      { open: '"', close: '"', why: "double-quoted" },
      { open: "'", close: "'", why: "single-quoted" },
    ];
    /** One per COVERED row of the hook's rule-3 table. */
    const SENSITIVE = ["/", "/*", "/usr", "/etc", "~", "~/", "~/Documents", "/tmp", "$HOME"];
    /** Every spelling of "recursive" the #509 matrix pinned, now quoted too. */
    const QUOTE_FLAGS = ["-rf", "-R", "-r", "--recursive --force", "-rf --"];
    /** Everyday cleanup: quoting must not turn any of these into a block. */
    const EVERYDAY = [
      "node_modules",
      "./build",
      "/Users/me/dev/app/node_modules",
      "/tmp/navori-test-123",
    ];

    // ANTI-FALSE-GREEN on the matrix's own shape: drop the quoted rows and the
    // blind spot comes back with the suite still green.
    it("crosses all three quotings against both target families", () => {
      expect(QUOTES.map((q) => q.open).sort()).toEqual(["", '"', "'"]);
      expect(SENSITIVE.length).toBeGreaterThanOrEqual(8);
      expect(QUOTE_FLAGS.length).toBeGreaterThanOrEqual(4);
      expect(EVERYDAY.length).toBeGreaterThanOrEqual(3);
    });

    const QUOTED_BLOCKED = QUOTES.flatMap(({ open, close, why }) =>
      SENSITIVE.map((t) => ({ cmd: `rm -rf ${open}${t}${close}`, why })),
    );
    it.each(QUOTED_BLOCKED)("blocks `$cmd` ($why)", ({ cmd }) => {
      expect(runGuard(cmd)).toBe(2);
    });

    const QUOTED_FLAGS = QUOTES.flatMap(({ open, close, why }) =>
      QUOTE_FLAGS.flatMap((flags) =>
        ["/", "~/", "/usr"].map((t) => ({ cmd: `rm ${flags} ${open}${t}${close}`, why })),
      ),
    );
    it.each(QUOTED_FLAGS)("blocks `$cmd` (flags × quoting, $why)", ({ cmd }) => {
      expect(runGuard(cmd)).toBe(2);
    });

    // Quoting × POSITION: the operand matrix's axis, re-crossed. A quoted
    // sensitive path in second or third position is still a delete.
    const QUOTED_LISTS = [
      'rm -rf build "/etc"',
      "rm -rf build '/etc'",
      'rm -rf node_modules dist "~/"',
      "rm -R a b '/usr'",
      'rm --recursive --force x "$HOME"',
      'rm build -rf "/"',
    ];
    it.each(QUOTED_LISTS)("blocks `%s` (quoted target inside an operand list)", (cmd) => {
      expect(runGuard(cmd)).toBe(2);
    });

    // The other half of the bargain, crossed the same way.
    const QUOTED_ALLOWED = QUOTES.flatMap(({ open, close, why }) =>
      EVERYDAY.map((t) => ({ cmd: `rm -rf ${open}${t}${close}`, why })),
    );
    it.each(QUOTED_ALLOWED)("still allows `$cmd` ($why)", ({ cmd }) => {
      expect(runGuard(cmd)).toBe(0);
    });

    // `--no-preserve-root` carries the same axis: the flag IS the verdict, so
    // its quoted spelling has to reach the rule too.
    it.each([
      'rm "--no-preserve-root" -rf ./build',
      "rm '--no-preserve-root' -rf ./build",
      'rm -rf "--no-preserve-root" /',
    ])("blocks `%s` (quoted aggravating flag)", (cmd) => {
      expect(runGuard(cmd)).toBe(2);
    });

    /**
     * The declared frontier, pinned so it stays declared. Quotes AROUND the
     * target are covered; quotes SPLICED INTO it are not, and neither are
     * backslash escapes — the shell removes both before `rm` runs, but the
     * guard matches text and needs the path spelled contiguously. These rows
     * exist so the hook's `NOT COVERED` block and the runtime agree: if a later
     * change closes one of them, this test says so instead of leaving the
     * comment stale.
     */
    it.each(['rm -rf /"u"sr', 'rm -rf "/us"r', "rm -rf \\~", "rm -rf \\/"])(
      "declared NOT COVERED, and still is — `%s` (exit 0)",
      (cmd) => {
        expect(runGuard(cmd)).toBe(0);
      },
    );

    // ANTI-FALSE-GREEN on the verdict: under `set -euo pipefail` a guard that
    // DIED also exits non-zero, so exit 2 alone does not prove a rule fired.
    it("blocks because a RULE fired, not because the guard fell over", () => {
      const doubled = runGuardVerbose('rm -rf "/"');
      expect(doubled.status).toBe(2);
      expect(doubled.stderr).toContain("BLOCKED by guard-destructive");
      expect(doubled.stderr).toContain("recursive rm");

      const singled = runGuardVerbose("rm -rf '/usr'");
      expect(singled.status).toBe(2);
      expect(singled.stderr).toContain("recursive rm");

      const flag = runGuardVerbose('rm "--no-preserve-root" -rf ./build');
      expect(flag.status).toBe(2);
      expect(flag.stderr).toContain("--no-preserve-root");

      const allowed = runGuardVerbose('rm -rf "node_modules"');
      expect(allowed.status).toBe(0);
      expect(allowed.stderr).toBe("");
    });
  });

  /**
   * The false-positive class the operand widening BUYS, pinned as rows rather
   * than left to be rediscovered.
   *
   * `rm_arg` accepts any token, so an UNQUOTED mention of `rm` reaches forward
   * to any sensitive absolute path later in the SAME segment — even from inside
   * a shell comment. It is a deliberate trade (narrowing `rm_arg` reopens
   * `rm -rf build /`), and the hook now names it; these rows are the other half
   * of naming it, and the negative rows are the bound that makes it acceptable.
   */
  describe("bounded false positives of the operand run", () => {
    beforeAll(
      () =>
        primeGuard(
          renderGuard("main"),
          FALSE_POSITIVES.map((r) => r.cmd),
        ),
      PRIME_TIMEOUT_MS,
    );

    const FALSE_POSITIVES: ReadonlyArray<{ cmd: string; blocked: boolean; why: string }> = [
      { cmd: "echo rm -rf build /usr", blocked: true, why: "a mention plus a later path" },
      {
        cmd: 'python3 -c "print(1)" # rm -rf a /bin/zsh',
        blocked: true,
        why: "…from inside a comment",
      },
      { cmd: 'rm -rf "release /usr notes"', blocked: true, why: "…inside one quoted operand" },
      // The bounds. Each one is a reason the class stays acceptable.
      { cmd: "echo rm -rf build dist", blocked: false, why: "no sensitive path in the segment" },
      { cmd: "echo rm -rf build && ls /usr", blocked: false, why: "`&&` ends the reach" },
      { cmd: "echo rm -rf build ; ls /usr", blocked: false, why: "`;` ends the reach" },
      { cmd: "echo rm -rf build | grep /usr", blocked: false, why: "`|` ends the reach" },
      {
        cmd: 'git commit -m "el fix bloquea rm -rf /usr"',
        blocked: false,
        why: "a quoted message was already elided",
      },
      {
        cmd: "cat > /tmp/b.md <<'EOF'\nrm -rf /usr\nEOF",
        blocked: false,
        why: "a heredoc body was already elided",
      },
    ];

    it.each(FALSE_POSITIVES)("$why: `$cmd` → $blocked", ({ cmd, blocked }) => {
      expect(runGuardScript(renderGuard("main"), cmd)).toBe(blocked ? 2 : 0);
    });
  });

  /**
   * #511 — the guard runs under a wall-clock timeout it does not control (10s
   * in `settings.json`), and being KILLED is indistinguishable from approving:
   * the hook says nothing and the tool call proceeds. The audit drove a
   * 2000-segment command and measured 46.9s, i.e. the guard never evaluated a
   * single rule and the command went through.
   *
   * There is no way for the hook to observe its own timeout, so the defense is
   * (a) never getting near it and (b) DENYING what is too big to inspect. Both
   * halves are asserted: the verdict AND the budget.
   */
  // #909 — a few tests below run two BUDGET_MS-bounded invocations
  // sequentially; raise the per-test timeout so a worst-case pair under CPU
  // contention doesn't hit the suite-wide 15s testTimeout before its own
  // `toBeLessThan(BUDGET_MS)` assertion gets to fail with a useful message.
  describe(
    "bounded work — the guard must never be killed mid-verdict (#511)",
    {
      timeout: 20_000,
    },
    () => {
      /**
       * Comfortably under the hook's 10s timeout, with room for a slow CI box.
       *
       * #909 — raised from 5000: this is a WALL-CLOCK budget, so it also
       * absorbs CPU contention from other suites running concurrently (the
       * guard itself under `settings.json`'s real 10s timeout doesn't change).
       * This does NOT touch the algorithmic-shape protection: the "scales
       * LINEARLY, not quadratically" test below asserts a RATIO
       * (`large.ms / small.ms`), which is invariant to machine speed and stays
       * unchanged — a wider absolute budget only gives the many `toBeLessThan`
       * assertions in this describe more room against noise, it does not make
       * a quadratic regression pass.
       */
      const BUDGET_MS = 8000;
      const segments = (n: number) =>
        Array.from({ length: n }, (_, i) => `echo seg${i}`).join(" && ");
      /** The hook's own ceilings, so a row can sit exactly ON one of them. */
      const CMD_MAX = 131072;
      const LINE_MAX = 4096;
      /** `n` lines behind a heredoc opener — the shape that walks the per-line loop. */
      const heredocLines = (n: number) =>
        ["cat > /tmp/doc.md <<'EOF'", ...Array.from({ length: n }, () => "x")].join("\n");
      /**
       * `n` TOTAL lines, every one of them KEPT — the expensive arm of the same
       * loop, and the only one the accumulator's shape shows up in. A `<<` that
       * opens nothing (`echo "a << E"`) is what turns the loop on without turning
       * eliding on, so each following line is appended instead of discarded.
       * Padding each line to ~30 chars puts the shape on the byte ceiling too.
       */
      const keptLines = (n: number) =>
        ['echo "a << E"', ...Array.from({ length: n - 1 }, () => `echo ${"x".repeat(25)}`)].join(
          "\n",
        );

      // Both halves of one input class (spec 0055 R18, was two cases): the budget half evaluates
      // the padding alone; the verdict half must not let the padding smuggle the payload past
      // the rules. This is the audit's repro with a real command at the end — under the old
      // quadratic passes it was never reached.
      it("evaluates a 2000-segment command inside the time budget", () => {
        const benign = runGuardVerbose(segments(2000));
        expect(benign.status).toBe(0);
        expect(benign.ms).toBeLessThan(BUDGET_MS);

        const out = runGuardVerbose(`${segments(2000)} && rm -rf ~/`);
        expect(out.status).toBe(2);
        expect(out.stderr).toContain("BLOCKED by guard-destructive");
        expect(out.ms).toBeLessThan(BUDGET_MS);
      });

      // #509 scans the WHOLE operand list, so the pathological input is no longer
      // only "many segments" — it is also "one segment with a huge argv". The
      // operand run is a token-delimited repetition (`([^<>&\s]+\s+)*`), i.e.
      // unambiguous and linear; this is the row that would turn red if someone
      // rewrote it into a backtracking shape.
      it("evaluates a 2000-OPERAND `rm` inside the time budget, both verdicts (#509)", () => {
        const operands = Array.from({ length: 2000 }, (_, i) => `d${i}`).join(" ");
        const benign = runGuardVerbose(`rm -rf ${operands}`);
        expect(benign.status).toBe(0);
        expect(benign.ms).toBeLessThan(BUDGET_MS);

        const destructive = runGuardVerbose(`rm -rf ${operands} ~/`);
        expect(destructive.status).toBe(2);
        expect(destructive.stderr).toContain("recursive rm");
        expect(destructive.ms).toBeLessThan(BUDGET_MS);
      });

      // Past the ceiling the answer is `block`, never `exit 0`: a guard that
      // cannot evaluate a command has to deny it. Note the shape — the command
      // below is completely harmless, and it is still denied, because the verdict
      // is about the guard's ability to judge, not about the command.
      it("BLOCKS an oversized command instead of waving it through", () => {
        const oversized = `echo ${"x".repeat(CMD_MAX + 1000)}`;
        const out = runGuardVerbose(oversized);
        expect(out.status).toBe(2);
        expect(out.stderr).toContain("too large to inspect");
        expect(out.stderr).toContain("nothing in it was evaluated");
        expect(out.ms).toBeLessThan(BUDGET_MS);
        // The ceiling is a `block`, so bash and zsh must agree on it like they do
        // on every other verdict (#391) — `${#cmd}` and `${cmd:0:n}` are the two
        // expansions this path adds, and both are shell-portable.
        expect(runGuard(oversized)).toBe(2);
      });

      /**
       * The LINE ceiling, and the reason it exists as a SEPARATE number.
       *
       * `CMD_MAX` bounds bytes; the cost was per LINE, so the two disagreed and
       * the guard priced the wrong one. Measured on the pre-fix hook: 16k
       * one-char lines — comfortably inside the 32768-byte ceiling of the day —
       * cost 3.45s, 32k cost 13.2s and 64k cost 53.2s, i.e. the accumulator was
       * QUADRATIC and 96-99% of the whole runtime. The two halves of the remedy
       * are asserted separately below: the ceiling (this test) and the linearity
       * that makes the ceiling affordable (the next one).
       */
      it("BLOCKS a command with more lines than it can walk", () => {
        const out = runGuardVerbose(heredocLines(LINE_MAX));
        expect(out.status).toBe(2);
        expect(out.stderr).toContain("too many lines to inspect");
        expect(out.stderr).toContain("nothing in it was evaluated");
        expect(out.ms).toBeLessThan(BUDGET_MS);
        // The `block` fires from INSIDE the `while … done <<< "$cmd"` loop, which
        // must not run in a subshell in either shell — there `exit 2` would be
        // swallowed and the command would sail through (#391).
        expect(runGuard(heredocLines(LINE_MAX))).toBe(2);
      });

      // The affordability half: sitting exactly ON the line ceiling, with every
      // line kept AND the command on the byte ceiling, has to stay cheap — or the
      // ceiling is set where the guard already lost.
      it("evaluates a command at BOTH ceilings at once, inside the budget", () => {
        const cmd = keptLines(LINE_MAX);
        expect(cmd.split("\n").length).toBe(LINE_MAX);
        expect(cmd.length).toBeGreaterThan(CMD_MAX / 2);
        expect(cmd.length).toBeLessThanOrEqual(CMD_MAX);
        const out = runGuardVerbose(cmd);
        expect(out.status).toBe(0);
        expect(out.ms).toBeLessThan(BUDGET_MS);
      });

      /**
       * The SHAPE of the curve, which is the half a wall-clock budget cannot see.
       *
       * A ceiling makes a quadratic pass affordable at THIS ceiling on THIS
       * machine — the accumulator costs 3.5s at LINE_MAX, under the 5s budget
       * above — so a budget assertion alone lets the quadratic shape come back
       * and only turns red on the slower box nobody runs the suite on. A RATIO
       * has no such blind spot: machine speed cancels out.
       *
       * 8x the input. Linear predicts ~8x the time and measures 3.7x (fixed
       * per-process start-up dilutes the small end); the quadratic accumulator
       * predicts ~64x and measures 26.6x. The threshold sits between, with 2.2x
       * of margin below it and 3.3x above.
       */
      it("scales LINEARLY with the number of lines, not quadratically", () => {
        // Best of 3 per size: the guard's own cost is the fastest run, and a load spike in a
        // single run no longer skews the ratio (#1830). The threshold does not change.
        const fastest = (command: string): ReturnType<typeof runGuardVerbose> =>
          [runGuardVerbose(command), runGuardVerbose(command), runGuardVerbose(command)].reduce(
            (best, run) => (run.ms < best.ms ? run : best),
          );
        const small = fastest(keptLines(LINE_MAX / 8));
        const large = fastest(keptLines(LINE_MAX));
        expect(small.status).toBe(0);
        expect(large.status).toBe(0);
        expect(large.ms / Math.max(small.ms, 1)).toBeLessThan(8);
        expect(large.ms).toBeLessThan(BUDGET_MS);
      });

      // The verdict half of the same shape: padding a command with lines must not
      // become a way to smuggle the payload past the rules.
      it("still BLOCKS a destructive command buried under thousands of lines", () => {
        const out = runGuardVerbose(`${keptLines(LINE_MAX - 1)}\nrm -rf ~/`);
        expect(out.status).toBe(2);
        expect(out.stderr).toContain("recursive rm");
        expect(out.ms).toBeLessThan(BUDGET_MS);

        // …and the same payload one line PAST the ceiling is denied, not waved
        // through. A guard that stops inspecting has to stop approving with it.
        const past = runGuardVerbose(`${keptLines(LINE_MAX)}\nrm -rf ~/`);
        expect(past.status).toBe(2);
        expect(past.stderr).toContain("too many lines to inspect");
      });

      // The dimension the hook declares as NOT covered by a ceiling: line count
      // with no `<<` anywhere. The per-line loop never runs there, so what is
      // left is linear in bytes and CMD_MAX already prices it. Pinned because a
      // future change that moves work back into a per-line loop would make this
      // the unbounded case again, silently.
      it("evaluates a heredoc-FREE command of 20k lines inside the budget", () => {
        const out = runGuardVerbose(Array.from({ length: 20000 }, () => "x").join("\n"));
        expect(out.status).toBe(0);
        expect(out.ms).toBeLessThan(BUDGET_MS);
      });

      /**
       * The decision the byte ceiling used to make backwards, pinned as a row.
       *
       * A 40k-char prose heredoc is ONE pass over ONE body line — 74ms of real
       * work — and the 32768-byte ceiling denied it, while 16k one-char lines
       * (3.45s) passed. Cheap work blocked, expensive work admitted. Now that the
       * cost driver has its own ceiling, the byte ceiling can be what it should
       * be: a bound on memory and on the linear passes, not a proxy for time.
       * This is the exact shape #462 exists to allow — writing the document that
       * describes a security fix.
       */
      // Also the ANTI-FALSE-GREEN for both ceilings (was its own case): an ordinary command with
      // a heredoc must stay under them, or the ceiling tests would pass simply because the guard
      // blocks everything.
      it("ADMITS a 40k-char single-pass prose heredoc (it used to deny it)", () => {
        const doc = `cat > /tmp/body.md <<'EOF'\n${"documentacion ".repeat(2900)}\nEOF`;
        expect(doc.length).toBeGreaterThan(40000);
        expect(doc.length).toBeLessThan(CMD_MAX);
        const out = runGuardVerbose(doc);
        expect(out.status).toBe(0);
        expect(out.stderr).toBe("");
        expect(out.ms).toBeLessThan(BUDGET_MS);

        const ordinary = runGuardVerbose("cat > /tmp/body.md <<'EOF'\nun cuerpo de PR normal\nEOF");
        expect(ordinary.status).toBe(0);
        expect(ordinary.stderr).toBe("");
      });

      // The second ceiling: each `<<`-bearing line pays two `sed` and a `grep`,
      // so thousands of them drain the budget without any single one being large.
      it("BLOCKS a command with an absurd number of heredoc openers", () => {
        const cmd = Array.from({ length: 400 }, (_, i) => `echo "a << E${i}"`).join("\n");
        const out = runGuardVerbose(cmd);
        expect(out.status).toBe(2);
        expect(out.stderr).toContain("too many heredoc openers");
        expect(out.ms).toBeLessThan(BUDGET_MS);
        // This ceiling `block`s from INSIDE the `while … done <<< "$cmd"` loop,
        // which must not run in a subshell in either shell — there the `exit 2`
        // would be swallowed and the command would sail through.
        expect(runGuard(cmd)).toBe(2);
      });
    },
  );

  /**
   * The fast path — a `case` over the command that returns 0 before the
   * `sed`/`grep` pipeline runs, for a command no rule below could match.
   *
   * It exists because this guard sits in front of EVERY Bash call and in auto
   * mode that means reads and greps too: measured, ~46ms against a ~2ms process
   * floor, and 80% of 9,398 real commands carry none of its tokens.
   *
   * Its whole safety argument is that the token list is a SUPERSET of what the
   * rules need, so these specs pin exactly that — not the speed, which is the
   * part that does not matter if the verdict is wrong.
   */
  describe("fast path — the tokens are a superset of what every rule needs", () => {
    /** The literal tokens of the `case` in the asset, read from the asset so a
     *  rule added later without its token cannot pass by editing only the test. */
    const FAST_TOKENS: string[] = (() => {
      const src = readFileSync(guardPath, "utf-8");
      const line = src.split("\n").find((l) => l.includes("*commit*") && l.trim().startsWith("*"));
      if (!line) throw new Error("fast-path case arm not found in the guard asset");
      return [...line.matchAll(/\*'?([^*'|)\s]+)'?\*/g)].map((m) => m[1] as string);
    })();

    it("reads a token list that still contains every rule's trigger", () => {
      // Rules 1-2 (commit/push — `$git_cp` ends in `(commit|push)`, so `git`
      // alone can never reach a block), 3 (rm), 4 (fork bomb), 5 (block device),
      // 6 (managed-file writes, via its three write verbs).
      expect(FAST_TOKENS).toEqual(
        expect.arrayContaining(["commit", "push", "rm", "sed", "tee", "/dev/", ">", ":("]),
      );
    });

    /**
     * Spec 0016 T3.1 — what narrowing `git` to `commit`/`push` bought. `git` is
     * the most frequent command family there is, and the old token also caught
     * every path that merely CONTAINS it, so all of these paid the full ~46 ms
     * analysis to prove something no rule could have found.
     */
    it.each([
      "git status --porcelain",
      "git diff --stat",
      "git log --oneline -20",
      "git show HEAD",
      "git rev-parse --abbrev-ref HEAD",
      "git branch --show-current",
      "cat .gitignore",
      "ls .github/workflows",
    ])("now short-circuits a command no rule could match: %s", (cmd) => {
      const probe = cmd.replace(/['"\\\n]/g, "");
      expect(FAST_TOKENS.some((tok) => probe.includes(tok))).toBe(false);
      // The verdict is what matters, not the shortcut: still allowed.
      expect(runGuard(cmd)).toBe(0);
    });

    it("keeps analysing the git commands that CAN block", () => {
      for (const cmd of ["git commit -m x", "git push origin main"]) {
        const probe = cmd.replace(/['"\\\n]/g, "");
        expect(FAST_TOKENS.some((tok) => probe.includes(tok))).toBe(true);
      }
    });

    /** Every command the suite expects to be BLOCKED, from all three tables. */
    const BLOCKED = [
      ...VERDICTS.filter((v) => v.blocked).map((v) => v.cmd),
      ...MANAGED_WRITE_VERDICTS.filter((v) => v.blocked).map((v) => v.cmd),
      "git push --force main",
      "git push origin +main",
      "true;git push --force main",
      "FOO=1 git push --force main",
      ...DISCARD_COMMANDS,
    ];

    it.each(BLOCKED)("never short-circuits a command that must block: %s", (cmd) => {
      // The same normalization the asset applies before matching: quotes,
      // backslashes and newlines removed. Removal can only CREATE matches, which
      // is why it is the safe direction.
      const probe = cmd.replace(/['"\\\n]/g, "");
      expect(FAST_TOKENS.some((tok) => probe.includes(tok))).toBe(true);
    });

    it("still blocks past the size bound, where the fast path does not run", () => {
      // FAST_MAX is 4096: `${var//…}` goes superlinear on big strings with many
      // matches, so the probe is only built below it. Above, the full analysis
      // runs — and must still reach the same verdict.
      const padding = "echo 'xxxxxxxxxxxxxxxxxxxxxxxxx'\n".repeat(200);
      expect(padding.length).toBeGreaterThan(4096);
      expect(runGuard(`${padding}rm -rf ~/`)).toBe(2);
      expect(runGuard(`${padding}echo done`)).toBe(0);
    });
  });

  // #1117 — a block names a route the agent or the user can act on, never "copy
  // this and run it yourself outside the agent". The verdicts themselves are the
  // existing table; only the message changes.
  describe("actionable block messages (#1117)", () => {
    const rendered = renderGuard("main");
    const BLOCKED: [string, string][] = [
      ["rm -rf /", "root"],
      ["rm -rf /etc", "system"],
      ["rm -rf $HOME/x", "home variable"],
      ['rm -rf "$SCRATCH"', "variable"],
      ["git commit --no-verify -m x", "no-verify"],
      ["git push --force origin main", "force-push base"],
      ["rm --no-preserve-root -rf x", "no-preserve-root"],
      [":(){ :|:& };:", "fork bomb"],
      ["echo x > .claude/agents/implementer.md", "managed rewrite"],
    ];

    // Covers: A4
    it.each(BLOCKED)("`%s` (%s) blocks and never sends the user outside the agent", (command) => {
      const out = runGuardVerbose(command, rendered);
      expect(out.status).toBe(2);
      expect(out.stderr).not.toContain("outside the agent");
    });

    // Covers: A4
    it("rm over a variable names the exact literal-absolute-path form", () => {
      const out = runGuardVerbose('rm -rf "$SCRATCH"', rendered);
      expect(out.status).toBe(2);
      expect(out.stderr).toContain("rm -rf <absolute path>");
      expect(out.stderr).toContain("literal absolute path");
    });

    // Covers: A4
    it("rm of the filesystem root has no route hint", () => {
      const out = runGuardVerbose("rm -rf /", rendered);
      expect(out.status).toBe(2);
      expect(out.stderr).not.toContain("route:");
      expect(out.stderr).not.toContain("absolute path");
    });

    // Covers: A4
    it("a variable assigned in the same command stays hard", () => {
      expect(runGuardVerbose("S=/private/tmp/x/s; rm -rf $S", rendered).status).toBe(2);
    });

    // Covers: A4
    it("oversize, no-verify and force-push-base carry a route", () => {
      expect(runGuardVerbose("git commit --no-verify -m x", rendered).stderr).toContain("route:");
      expect(runGuardVerbose("git push --force origin main", rendered).stderr).toContain("route:");
      expect(runGuardVerbose(`echo ${"x".repeat(140_000)}`, rendered).stderr).toContain(
        "split it into smaller commands",
      );
    });
  });

  describe("with NO JSON parser on PATH (sed fallback)", () => {
    // A minimal PATH with only the coreutils the guard needs — deliberately
    // without jq or node — proves the guard still inspects the command instead
    // of failing open. This is the exact scenario the fix targets.
    let restrictedEnv: NodeJS.ProcessEnv;

    beforeAll(() => {
      const bin = mkdtempSync(join(tmpdir(), "navori-guard-nobin-"));
      for (const tool of ["cat", "grep", "sed"]) {
        symlinkSync(resolveBin(tool), join(bin, tool));
      }
      restrictedEnv = { PATH: bin };
    });

    it("still blocks `rm -rf /` (exit 2)", () => {
      expect(runGuard("rm -rf /", restrictedEnv)).toBe(2);
    });

    it("still blocks `git commit --no-verify` (exit 2)", () => {
      expect(runGuard("git commit --no-verify -m x", restrictedEnv)).toBe(2);
    });

    it("still allows a benign command (exit 0)", () => {
      expect(runGuard("ls", restrictedEnv)).toBe(0);
    });
  });

  // Covers: R14, R15, R26
  describe("with a Codex PreToolUse payload (narrowed prefix rules, spec 0041 D4)", () => {
    // `buildCodexRules` narrows `Bash(rm -rf /*)` to the literal prefix
    // `["rm","-rf","/"]`, so `rm -rf /etc` and friends fall through the Codex
    // rule. These are the variants the registered hook must still block, driven
    // with the payload shape Codex sends (`tool_name: "Bash"`, `tool_input.command`,
    // plus the session fields Claude does not send).
    const codexPayload = (command: string): string =>
      JSON.stringify({
        session_id: "s",
        turn_id: "t",
        transcript_path: null,
        cwd: "/tmp/repo",
        hook_event_name: "PreToolUse",
        model: "gpt-6-sol",
        tool_name: "Bash",
        tool_use_id: "call_1",
        tool_input: { command },
      });
    const runCodex = (command: string): number =>
      spawnSync(resolveBin("bash"), [guardPath], { input: codexPayload(command) }).status ?? -1;

    it.each([
      ["rm -rf /etc", "root/system target the `/` prefix rule misses"],
      ["rm -R ~/x", "home subpath the `~/` prefix rule misses"],
      ["rm -rf --no-preserve-root /", "no-preserve-root interleaved after the flags"],
      ["rm --no-preserve-root -rf /", "no-preserve-root before the flags"],
      ["rm -fr $HOME/projects", "home variable subpath"],
      ["rm --recursive --force /usr", "long flags on a system path"],
    ])("blocks `%s` (%s)", (command) => {
      expect(runCodex(command)).toBe(2);
    });

    it("still lets a harmless rm through", () => {
      expect(runCodex("rm -rf ./build")).toBe(0);
    });
  });

  /**
   * Rule 7 (#1252): whole-tree discards are blocked only when the target repo
   * holds what they would destroy — the verdict depends on repo STATE, so these
   * run against real temp repos (cwd arrives in the payload, like the host's).
   */
  describe("whole-tree discards (#1252)", () => {
    const git = (cwd: string, ...args: string[]): void => {
      execFileSync("git", ["-C", cwd, ...args], { stdio: "pipe" });
    };
    const makeRepo = (): string => {
      const dir = mkdtempSync(join(tmpdir(), "navori-guard-discard-"));
      git(dir, "init", "-q");
      git(dir, "config", "user.email", "t@example.com");
      git(dir, "config", "user.name", "t");
      writeFileSync(join(dir, "a.txt"), "one\n");
      git(dir, "add", ".");
      git(dir, "commit", "-q", "-m", "init");
      return dir;
    };
    const dirtyRepo = (): string => {
      const dir = makeRepo();
      writeFileSync(join(dir, "a.txt"), "two\n");
      return dir;
    };
    /** Clean tracked tree, one untracked file: only `git clean` has anything to lose. */
    const untrackedRepo = (): string => {
      const dir = makeRepo();
      writeFileSync(join(dir, "new.txt"), "x\n");
      return dir;
    };
    /** Exit code of the guard with `cwd` carried in the payload, under bash AND zsh. */
    const verdict = (command: string, cwd: string): number => {
      const payload = JSON.stringify({ cwd, tool_input: { command } });
      return acrossShells((shell) => {
        const r = spawnSync(resolveBin(shell), [guardPath], {
          input: payload,
          cwd,
          encoding: "utf-8",
        });
        return r.status ?? -1;
      });
    };

    // Covers: A1
    it.each(DISCARD_COMMANDS.filter((c) => !c.startsWith("git clean")))(
      "blocks `%s` when tracked changes would be lost",
      (command) => {
        expect(verdict(command, dirtyRepo())).toBe(2);
      },
    );

    // Covers: A1
    it.each(DISCARD_COMMANDS.filter((c) => c.startsWith("git clean")))(
      "blocks `%s` when untracked files would be lost",
      (command) => {
        expect(verdict(command, untrackedRepo())).toBe(2);
      },
    );

    // Covers: A1
    it.each(DISCARD_COMMANDS)("allows `%s` on a clean tree", (command) => {
      expect(verdict(command, makeRepo())).toBe(0);
    });

    // Covers: A1
    it("does not treat untracked files as lost by reset, nor tracked changes as lost by clean", () => {
      expect(verdict("git reset --hard", untrackedRepo())).toBe(0);
      expect(verdict("git clean -fd", dirtyRepo())).toBe(0);
    });

    /**
     * #1776: PATH variants where git cannot inspect the repo. `base` holds every /usr/bin and
     * /bin tool but git; the variants prepend a non-executable or a failing git to it.
     */
    const unusableGitPaths = (root: string): Record<string, string> => {
      const base = join(root, "base");
      mkdirSync(base);
      for (const d of ["/usr/bin", "/bin"]) {
        for (const name of readdirSync(d)) {
          if (name === "git" || name.startsWith("git-")) continue;
          try {
            symlinkSync(join(d, name), join(base, name));
          } catch {
            // Already linked from the other directory.
          }
        }
      }
      const variant = (dirName: string, body: string, mode: number): string => {
        const dir = join(root, dirName);
        mkdirSync(dir);
        writeFileSync(join(dir, "git"), body);
        chmodSync(join(dir, "git"), mode);
        return `${dir}:${base}`;
      };
      return {
        "no git": base,
        "non-executable git": variant("noexec", '#!/bin/sh\nexec /usr/bin/git "$@"\n', 0o644),
        "git exiting 128": variant("fails", "#!/bin/sh\nexit 128\n", 0o755),
      };
    };

    // Covers: A1
    it("blocks a discard when git cannot inspect the repo, and still allows a non-repo with a working git (#1776)", () => {
      const dirty = dirtyRepo();
      const plain = mkdtempSync(join(tmpdir(), "navori-guard-plain-"));
      const root = mkdtempSync(join(tmpdir(), "navori-guard-nogit-"));
      try {
        for (const [label, path] of Object.entries(unusableGitPaths(root))) {
          const payload = JSON.stringify({
            cwd: dirty,
            tool_input: { command: "git reset --hard" },
          });
          const outcome = acrossShells((shell) => {
            const r = spawnSync(resolveBin(shell), [guardPath], {
              input: payload,
              cwd: dirty,
              encoding: "utf-8",
              env: { ...process.env, PATH: path },
            });
            const pinned = r.stderr.includes("cannot be inspected (the repository tool is missing");
            return `${r.status ?? -1}:${pinned}`;
          });
          expect(outcome, label).toBe("2:true");
        }
        expect(verdict("git reset --hard", plain)).toBe(0);
      } finally {
        rmSync(root, { recursive: true, force: true });
        rmSync(plain, { recursive: true, force: true });
      }
    });

    // Covers: A1
    it.each([
      "git restore --staged a.txt",
      "git restore -S .",
      "git reset --soft HEAD~1",
      "git reset --mixed",
      "git reset HEAD a.txt",
      "git checkout main",
      "git checkout -b topic",
      "git checkout -- a.txt",
      "git clean -n",
      "git clean -fdn",
      "git clean --dry-run",
      "git status --porcelain",
    ])("allows `%s` even on a dirty tree", (command) => {
      const dir = dirtyRepo();
      writeFileSync(join(dir, "new.txt"), "x\n");
      expect(verdict(command, dir)).toBe(0);
    });

    // Covers: A1
    it.each([
      ["quoted flag", 'git reset "--hard"'],
      ["quoted verb", "git 're'set --hard"],
      ["backslash git", "\\git reset --hard"],
      ["command wrapper", "command git reset --hard"],
      ["subshell", "(git reset --hard)"],
      ["env prefix", "FOO=1 git reset --hard"],
      ["compound after commit", "git commit -m x && git reset --hard"],
      ["compound after echo", "echo hi; git checkout -- ."],
      ["line continuation", "git reset \\\n  --hard"],
      ["global options", "git -c core.x=y --no-pager reset --hard"],
      ["flag after other flags", "git reset -q --hard HEAD"],
      ["combined clean flags", "git clean -xdf"],
      ["abbreviated long flag", "git reset --har"],
    ])("catches the obfuscated form: %s", (_name, command) => {
      const dir = dirtyRepo();
      writeFileSync(join(dir, "new.txt"), "x\n");
      expect(verdict(command, dir)).toBe(2);
    });

    // Covers: A1
    it("resolves the target from `git -C <dir>` and a leading `cd <dir> &&`", () => {
      const dirty = dirtyRepo();
      const clean = makeRepo();
      expect(verdict(`git -C ${dirty} reset --hard`, clean)).toBe(2);
      expect(verdict(`cd ${dirty} && git reset --hard`, clean)).toBe(2);
      expect(verdict(`git -C ${clean} reset --hard`, dirty)).toBe(0);
      expect(verdict(`cd ${clean} && git reset --hard`, dirty)).toBe(0);
      expect(verdict(`cd ${clean}; git reset --hard`, dirty)).toBe(0);
      const sub = join(dirty, "sub");
      mkdirSync(sub);
      expect(verdict("cd sub && git reset --hard", dirty)).toBe(2);
    });

    // Covers: A1
    it.each([
      ["variable in -C", "git -C $REPO reset --hard"],
      ["variable in cd", "cd $REPO && git reset --hard"],
      ["substitution", "git -C $(pwd) reset --hard"],
      ["cd -", "cd - && git reset --hard"],
      ["--git-dir", "git --git-dir=.git reset --hard"],
      ["--work-tree", "git --work-tree /tmp reset --hard"],
      ["missing directory", "git -C /nonexistent/navori-1252 reset --hard"],
    ])("fails closed when the target cannot be resolved: %s", (_name, command) => {
      // Clean cwd on purpose: the block must come from the unresolved target.
      expect(verdict(command, makeRepo())).toBe(2);
    });

    // Covers: A1
    it("reads git written as a path, behind env, and GIT_DIR/GIT_WORK_TREE set in the command (#1801)", () => {
      const repo = dirtyRepo();
      writeFileSync(join(repo, "new.txt"), "x\n");
      const nonrepo = mkdtempSync(join(tmpdir(), "navori-guard-nonrepo-"));
      const loc = `GIT_DIR=${repo}/.git GIT_WORK_TREE=${repo}`;
      const blocked = [
        `${loc} git -C ${nonrepo} reset --hard`,
        `GIT_WORK_TREE=${repo} GIT_DIR=${repo}/.git git -C ${nonrepo} checkout -- .`,
        `export GIT_DIR=${repo}/.git; git -C ${nonrepo} reset --hard`,
        `GIT_DIR=${repo}/.git; git -C ${nonrepo} reset --hard`,
        `env ${loc} git -C ${nonrepo} reset --hard`,
        `/usr/bin/git reset --hard`,
        `./git reset --hard`,
        `/usr/bin/git -C ${repo} clean -fd`,
        `env git reset --hard`,
        `env FOO=1 git reset --hard`,
        `\\git reset --hard`,
        `FOO=1 git reset --hard`,
        `command git reset --hard`,
        `git -C ${nonrepo} --git-dir=${repo}/.git reset --hard`,
      ];
      for (const command of blocked) {
        // A dirty cwd for the path forms, a clean one for the GIT_DIR forms: the block must come
        // from the form, not from the directory the command names.
        const cwd = command.includes(nonrepo) ? nonrepo : repo;
        expect(verdict(command, cwd), command).toBe(2);
      }
      const allowed = [
        "/usr/bin/git status",
        "env git status",
        `GIT_DIR=${repo}/.git git status`,
        `export GIT_DIR=${repo}/.git; git status`,
        "sudo git reset --hard",
        "sh -c 'git reset --hard'",
        "eval git reset --hard",
      ];
      for (const command of allowed) {
        expect(verdict(command, repo), command).toBe(0);
      }
      expect(verdict("/usr/bin/git reset --hard", nonrepo)).toBe(0);
    });

    // Covers: A1
    it("follows `cd` behind assignment prefixes and anchors `export` to a token start (#1801)", () => {
      const dirty = dirtyRepo();
      const clean = makeRepo();
      const denied = [
        `FOO=1 cd ${dirty} && git reset --hard`,
        `FOO=1 BAR=2 cd ${dirty} && git reset --hard`,
        `GIT_DIR=x FOO=1 cd ${dirty} && git reset --hard`,
        // Documented exception: quotes are dropped before the peel.
        `"FOO"=1 cd ${dirty} && git reset --hard`,
        `F"O"O=1 cd ${dirty} && git reset --hard`,
        "export A=1 GIT_DIR=x; git reset --hard",
      ];
      for (const command of denied) expect(verdict(command, clean), command).toBe(2);
      // `env` is not peeled (base behaviour), and a clean target stays clean.
      expect(verdict(`env FOO=1 cd ${dirty} && git reset --hard`, clean)).toBe(0);
      expect(verdict(`FOO=1 cd ${clean} && git reset --hard`, dirty)).toBe(0);
      for (const command of [
        "export MY_GIT_DIR=x; git reset --hard",
        "export FOO=GIT_DIR=x; git reset --hard",
        "FOO=GIT_DIR=x git reset --hard",
      ]) {
        expect(verdict(command, clean), command).toBe(0);
      }
    });

    // Covers: A1
    it("reads U+2000 as a blank only where the locale does, and stays fast on a long export", () => {
      const clean = makeRepo();
      const run = (command: string, locale: string): number => {
        const payload = JSON.stringify({ cwd: clean, tool_input: { command } });
        return acrossShells((shell) => {
          const r = spawnSync(resolveBin(shell), [guardPath], {
            input: payload,
            cwd: clean,
            encoding: "utf-8",
            env: { ...process.env, LC_ALL: locale },
          });
          return r.status ?? -1;
        });
      };
      const utf8 = process.platform === "darwin" ? "en_US.UTF-8" : "C.UTF-8";
      const command = "GIT_DIR=x\u2000git reset --hard";
      expect(run(command, "C")).toBe(0);
      expect(run(command, utf8)).toBe(2);
      const started = Date.now();
      expect(run(`export ${"A=1 ".repeat(3000)} ; git reset --hard`, utf8)).toBe(0);
      expect(Date.now() - started).toBeLessThan(15_000);
    });

    // Covers: A1
    it("names an actionable route and never needs to run outside the agent only", () => {
      const dir = dirtyRepo();
      const r = spawnSync(resolveBin("bash"), [guardPath], {
        input: JSON.stringify({ cwd: dir, tool_input: { command: "git reset --hard" } }),
        cwd: dir,
        encoding: "utf-8",
      });
      expect(r.status).toBe(2);
      expect(r.stderr).toContain("route:");
      expect(r.stderr).toMatch(/commit the work first/);
    });

    // Covers: A1
    it("allows a discard outside any git repository", () => {
      const dir = mkdtempSync(join(tmpdir(), "navori-guard-norepo-"));
      expect(verdict("git reset --hard", dir)).toBe(0);
    });
  });
});

/**
 * #1874: a command whose extracted bytes are not valid UTF-8 is never evaluated. The guard answers
 * like the native safe_failure: Claude gets an `ask` JSON on stdout (exit 0); Codex and Pi a reason
 * on stderr (exit 2). A stub `jq` injects the raw bytes on any host (it stands in for the GNU sed
 * lane that leaks them), so "refuses any invalid command" is what is asserted, by construction.
 * The Rust oracle (`guard_payload.rs`) compares the same answer with `runner::run` byte for byte.
 */
describe.runIf(runsBash)("guard-destructive.sh: command bytes that are not UTF-8 (#1874)", () => {
  const REASON =
    "navori: guard-destructive could not evaluate this call (command is not valid UTF-8); confirm it manually";
  const ASK = `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"${REASON}"}}\n`;
  const TOOLS = [
    "awk",
    "cat",
    "date",
    "dirname",
    "env",
    "git",
    "grep",
    "head",
    "id",
    "locale",
    "ls",
    "mkdir",
    "mv",
    "rm",
    "sed",
    "touch",
    "tr",
    "uname",
    "wc",
  ];
  // Speaks `_payload_fields_read`'s protocol: one NUL-terminated value per `(.path? ...)` in the
  // filter, then `END`. Only `tool_input.command` carries the bytes; any other jq call fails.
  const STUB_JQ = `#!/bin/bash
for last; do :; done
case "$*" in *"-j"*) ;; *) exit 1 ;; esac
paths=$(printf '%s' "$last" | grep -o '(\\.[A-Za-z0-9_.]*?' | sed -e 's/^(\\.//' -e 's/?$//')
for p in $paths; do
  if [ "$p" = tool_input.command ]; then printf '%s\\0' "$(cat "$STUB_CMD_FILE")"; else printf '\\0'; fi
done
printf 'END\\0'
`;

  const root = mkdtempSync(join(tmpdir(), "navori-guard-utf8-"));
  const bin = join(root, "bin");
  mkdirSync(bin);
  for (const tool of TOOLS) symlinkSync(resolveBin(tool), join(bin, tool));
  writeFileSync(join(bin, "jq"), STUB_JQ);
  chmodSync(join(bin, "jq"), 0o755);
  const cmdFile = join(root, "cmd.bin");
  const home = join(root, "home");
  mkdirSync(home);
  const guardText = readFileSync(guardPath);

  const ENGINES = [
    { engine: "claude", dir: ".claude/hooks" },
    { engine: "codex", dir: ".codex/hooks" },
    { engine: "pi", dir: ".pi/navori/hooks" },
  ] as const;

  function run(engine: (typeof ENGINES)[number], command: Buffer, ids = "") {
    const project = join(root, `project-${engine.engine}`);
    const script = join(project, engine.dir, "guard-destructive.sh");
    mkdirSync(join(project, engine.dir), { recursive: true });
    writeFileSync(script, guardText);
    writeFileSync(cmdFile, command);
    return spawnSync(resolveBin("bash"), [script], {
      input: JSON.stringify({ cwd: project, tool_input: { command: "x" } }),
      cwd: project,
      encoding: "utf-8",
      env: {
        PATH: bin,
        HOME: home,
        LC_ALL: "C",
        CLAUDE_PROJECT_DIR: project,
        NAVORI_HOOK_IMPL: "shell",
        NAVORI_AUDITS_ROOT: join(home, "no-audits"),
        NAVORI_PERSONAL_IDS: ids,
        STUB_CMD_FILE: cmdFile,
      },
    });
  }

  const INVALID: Record<string, Buffer> = {
    "git reset \\xff --hard": Buffer.concat([
      Buffer.from("git reset "),
      Buffer.from([0xff]),
      Buffer.from(" --hard"),
    ]),
    "overlong c0 80": Buffer.from([0x65, 0xc0, 0x80]),
    "encoded surrogate": Buffer.from([0x65, 0xed, 0xa0, 0x80]),
    "truncated 4-byte": Buffer.from([0x65, 0xf0, 0x9f, 0x98]),
    "external curl with an identifier and a stray byte": Buffer.concat([
      Buffer.from("curl example.com -A probe@example.com"),
      Buffer.from([0xff]),
    ]),
  };

  for (const [name, bytes] of Object.entries(INVALID)) {
    it(`refuses ${name} like native safe_failure, on every engine`, () => {
      for (const engine of ENGINES) {
        const r = run(engine, bytes, "probe@example.com");
        if (engine.engine === "claude") {
          expect(r.status).toBe(0);
          expect(r.stdout).toBe(ASK);
          expect(r.stderr).toBe("");
        } else {
          expect(r.status).toBe(2);
          expect(r.stdout).toBe("");
          expect(r.stderr).toBe(`${REASON}\n`);
        }
      }
    });
  }

  it("keeps the verdict of valid non-ASCII text", () => {
    const claude = ENGINES[0];
    const ok = run(claude, Buffer.from("echo añadir   ok", "utf-8"));
    expect(ok.status).toBe(0);
    expect(ok.stdout).toBe("");
    const blocked = run(claude, Buffer.from("rm -rf / # ñ \u{1f680}", "utf-8"));
    expect(blocked.status).toBe(2);
    expect(blocked.stderr).toContain("BLOCKED");
  });
});

/**
 * #1895: the sed fallback (no jq, no node) reads a JSON string through its escapes and in any locale.
 * `\"`, `\n` and `\\` used to empty the command (the rules never saw it) and so did one invalid byte
 * under BSD sed in UTF-8; both were read as "nothing to inspect, allow". The fallback now runs under
 * LC_ALL=C and decodes the short escapes; what it cannot decode (`\u001b`) is "unreadable" and fails
 * safe like `gate-ask.sh`: `ask` in default/acceptEdits/auto on Claude, exit 2 in any other mode and
 * for Codex and Pi. Bash AND zsh must agree (`acrossShells`). The Rust oracles (`guard_payload.rs`
 * and the per-hook tests) compare the same answers with the native hooks byte for byte.
 */
describe.runIf(runsBash)("sed fallback: JSON escapes, bytes and unreadable fields (#1895)", () => {
  const TOOLS = [
    "awk",
    "cat",
    "date",
    "dirname",
    "env",
    "git",
    "grep",
    "head",
    "id",
    "locale",
    "ls",
    "mkdir",
    "mv",
    "rm",
    "sed",
    "touch",
    "tr",
    "uname",
    "wc",
  ];
  const root = mkdtempSync(join(tmpdir(), "navori-sed-lane-"));
  const bin = join(root, "bin");
  mkdirSync(bin);
  for (const tool of TOOLS) symlinkSync(resolveBin(tool), join(bin, tool));
  const home = join(root, "home");
  mkdirSync(home);
  const sources = {
    "guard-destructive": readFileSync(guardPath),
    "master-accept-confirm": Buffer.from(
      expandHookIncludes(
        readFileSync(resolve(getCoreRoot(), "core-assets/hooks/master-accept-confirm.sh"), "utf-8"),
      ),
    ),
  };
  const ENGINES = [
    { engine: "claude", dir: ".claude/hooks" },
    { engine: "codex", dir: ".codex/hooks" },
    { engine: "pi", dir: ".pi/navori/hooks" },
  ] as const;

  interface Answer {
    status: number | null;
    stdout: string;
    stderr: string;
  }

  /** The hook as `engine`'s copy, with `payload` on stdin, in `lcAll`; bash and zsh must agree. */
  function run(
    hook: keyof typeof sources,
    payload: string | Buffer,
    lcAll = "C",
    engine: (typeof ENGINES)[number] = ENGINES[0],
  ): Answer {
    const project = join(root, `project-${engine.engine}`);
    const script = join(project, engine.dir, `${hook}.sh`);
    mkdirSync(join(project, engine.dir), { recursive: true });
    writeFileSync(script, sources[hook]);
    return acrossShells((shell): Answer => {
      const r = spawnSync(resolveBin(shell), [script], {
        input: payload,
        cwd: project,
        encoding: "utf-8",
        env: {
          PATH: bin,
          HOME: home,
          LC_ALL: lcAll,
          CLAUDE_PROJECT_DIR: project,
          NAVORI_HOOK_IMPL: "shell",
          NAVORI_AUDITS_ROOT: join(home, "no-audits"),
        },
      });
      return { status: r.status, stdout: r.stdout, stderr: r.stderr };
    });
  }

  const LOCALES = ["C", "en_US.UTF-8"];
  const call = (command: string, mode = ""): string =>
    `{${mode === "" ? "" : `"permission_mode":"${mode}",`}"tool_input":{"command":"${command}"}}`;
  const reason = (hook: string, cause: string): string =>
    `navori: ${hook} could not evaluate this call (${cause}); confirm it manually`;
  const ask = (text: string): string =>
    `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"${text}"}}\n`;

  describe.each(LOCALES)("LC_ALL=%s", (lcAll) => {
    it.each([
      ['git push --no-verify \\"x\\"', "an escaped quote"],
      ["echo a\\ngit push --no-verify", "an escaped newline"],
      ["git push --no-verify \\\\ x", "an escaped backslash"],
      ["git push --no-verify \\\\n \\/ \\t", "a backslash before n, a slash, a tab"],
    ])("blocks %s (%s)", (command) => {
      const r = run("guard-destructive", call(command), lcAll);
      expect(r.status).toBe(2);
      expect(r.stderr).toContain("BLOCKED");
    });

    it("keeps the verdict of an empty or absent command", () => {
      for (const payload of [call(""), '{"tool_input":{}}', '{"tool_input":{"command":null}}']) {
        const r = run("guard-destructive", payload, lcAll);
        expect([r.status, r.stdout, r.stderr]).toEqual([0, "", ""]);
      }
    });

    it("asks where the host shows a hook ask and exits 2 elsewhere on an undecodable command", () => {
      const cause = "tool_input.command could not be read without jq or node";
      const text = reason("guard-destructive", cause);
      for (const mode of ["default", "acceptEdits", "auto"]) {
        const r = run("guard-destructive", call("git push --no-verify\\u001b", mode), lcAll);
        expect([r.status, r.stdout, r.stderr]).toEqual([0, ask(text), ""]);
      }
      for (const mode of ["", "bypassPermissions", "dontAsk", "plan", "x"]) {
        const r = run("guard-destructive", call("git push --no-verify\\u001b", mode), lcAll);
        expect([r.status, r.stdout, r.stderr]).toEqual([2, "", `${text}\n`]);
      }
      for (const engine of ENGINES.slice(1)) {
        const r = run("guard-destructive", call("a\\u001b", "default"), lcAll, engine);
        expect([r.status, r.stdout, r.stderr]).toEqual([2, "", `${text}\n`]);
      }
    });

    it("refuses a raw 0xff on the command line as invalid UTF-8 and blocks one on an earlier line", () => {
      const invalid = Buffer.concat([
        Buffer.from('{"tool_input":{"command":"git push --no-verify '),
        Buffer.from([0xff]),
        Buffer.from('"}}'),
      ]);
      const text = reason("guard-destructive", "command is not valid UTF-8");
      const r = run("guard-destructive", invalid, lcAll);
      expect([r.status, r.stdout, r.stderr]).toEqual([0, ask(text), ""]);
      const earlier = Buffer.concat([
        Buffer.from('{"description":"'),
        Buffer.from([0xff]),
        Buffer.from('",\n"tool_input":{"command":"git push --no-verify"}}'),
      ]);
      const b = run("guard-destructive", earlier, lcAll);
      expect(b.status).toBe(2);
      expect(b.stderr).toContain("BLOCKED");
    });

    it("master-accept-confirm fails safe on an undecodable command, by permission_mode and engine", () => {
      const text = reason(
        "master-accept-confirm",
        "tool_input.command could not be read without jq or node",
      );
      const accept = (mode: string): string => call("navori master accept\\u001b", mode);
      const asked = run("master-accept-confirm", accept("default"), lcAll);
      expect([asked.status, asked.stdout, asked.stderr]).toEqual([0, ask(text), ""]);
      for (const mode of ["", "plan", "bypassPermissions", "dontAsk"]) {
        const r = run("master-accept-confirm", accept(mode), lcAll);
        expect([r.status, r.stdout, r.stderr]).toEqual([2, "", `${text}\n`]);
      }
      for (const engine of ENGINES.slice(1)) {
        const r = run("master-accept-confirm", accept("default"), lcAll, engine);
        expect([r.status, r.stdout]).toEqual([2, ""]);
      }
      // Unchanged: no command string stays quiet, and the raw byte is refused.
      const quiet = run(
        "master-accept-confirm",
        '{"tool_input":{"command":""},"note":"navori master"}',
        lcAll,
      );
      expect([quiet.status, quiet.stdout, quiet.stderr]).toEqual([0, "", ""]);
      const raw = Buffer.concat([
        Buffer.from('{"tool_input":{"command":"navori master accept '),
        Buffer.from([0xff]),
        Buffer.from('"}}'),
      ]);
      const invalid = run("master-accept-confirm", raw, lcAll);
      expect([invalid.status, invalid.stdout]).toEqual([
        0,
        ask(reason("master-accept-confirm", "command is not valid UTF-8")),
      ]);
    });
  });
});
