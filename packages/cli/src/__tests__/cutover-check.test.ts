import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/** Spec 0062 T8 (R20, R17, R18): `scripts/js/cutover-check.mjs` and `post-cutover-check.mjs`. */

interface Finding {
  check: string;
  detail: string;
}
interface Delegation {
  path: string[];
  flags?: string[];
  subtree?: boolean;
  unless?: string[];
  reason: string;
}
interface ShellHook {
  hook: string;
  reason: string;
}
interface Transitional {
  commands: Delegation[];
  hooks: ShellHook[];
}
interface Input {
  manifest: {
    commands: Array<{ path: string[]; flags?: string[]; requires?: string[][] }>;
    hooks: Record<string, { mode?: string }>;
  };
  commands: Array<{ path: string[]; flags: string[] }>;
  hooks: string[];
  history: Array<{ date: string; op: string; id: string }>;
  delegation?: Delegation[];
  shellHooks?: ShellHook[];
  transitional?: Transitional;
  r17Debt?: R17Debt[];
  bench: {
    comparable?: boolean;
    measurements?: Array<{ engine?: string; scenario?: string; hook?: string; wallMsP95: number }>;
  } | null;
  versionMs: number | null;
  postCutover: { ok: boolean; seconds: number; host?: string } | null;
}
interface R17Debt {
  engine: string;
  scenario: string;
  hook: string;
  maxMs: number;
  reason: string;
}
interface Cutover {
  cutoverFindings: (input: Input) => Finding[];
  R17_DEBT: R17Debt[];
  validateR17Debt: (list: R17Debt[]) => void;
  VERSION_BUDGET_MS: number;
  HOOK_P95_BUDGET_MS: number;
  POST_CUTOVER_BUDGET_S: number;
  POST_CUTOVER_CI_BUDGET_S: number;
  postCutoverBudget: (host: string | undefined) => number;
}
interface PostCutover {
  STEPS: Array<{ name: string; cmd: string; args: string[]; sharded?: boolean }>;
  ARTIFACT_SUITES: string[];
  postCutoverHost: (env: Record<string, string | undefined>) => "ci" | "reference";
  stepInvocations: (step: { args: string[]; sharded?: boolean }, shards: number) => string[][];
  TS_ORACLE_CRATE: string;
  cargoTestArgs: (env: Record<string, string | undefined>) => string[];
  SKIP_CARGO_TEST_ENV: string;
  runSteps: (env: Record<string, string | undefined>) => PostCutover["STEPS"];
  ORACLE_SHARDS: number;
  ORACLE_MAX_SHARDS: number;
  postCutoverOk: (
    steps: Array<{ status: number }>,
    seconds: number,
    budget?: number,
    host?: "ci" | "reference",
  ) => boolean;
}
interface Areas {
  PERMANENT_DELEGATION: Delegation[];
  RETIRED_COMMANDS: Delegation[];
  permanentlyDelegated: (path: string[], flag?: string, list?: Delegation[]) => boolean;
  validateDelegation: (list: Delegation[]) => void;
  PERMANENT_SHELL_HOOKS: ShellHook[];
  permanentShellHook: (id: string, list?: ShellHook[]) => boolean;
  hookInventory: () => string[];
  commandInventory: (root: unknown) => Promise<Array<{ path: string[]; flags: string[] }>>;
  TRANSITIONAL_DELEGATION: Transitional;
  validateTransitional: (list: Transitional) => void;
}

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..");
const load = async <T>(name: string): Promise<T> =>
  (await import(pathToFileURL(join(root, "scripts", "js", name)).href)) as T;
const cutover = await load<Cutover>("cutover-check.mjs");
const post = await load<PostCutover>("post-cutover-check.mjs");
const areas = await load<Areas>("rust-areas.mjs");
const frozen = await load<{ frozenRoot: () => string }>("frozen-ts.mjs");

/** A cutover-ready input: everything declared, active, measured and within budget. */
const ready = (): Input => ({
  manifest: {
    commands: [
      { path: ["render"], flags: ["apply", "json"] },
      { path: ["spec", "check"], flags: ["json"] },
    ],
    hooks: { "guard-destructive": { mode: "active" }, "plan-gate": { mode: "active" } },
  },
  commands: [
    { path: ["render"], flags: ["apply", "json"] },
    { path: ["spec", "check"], flags: ["json"] },
  ],
  hooks: ["guard-destructive", "plan-gate"],
  history: [{ date: "2026-10-29", op: "port", id: "render" }],
  delegation: [],
  shellHooks: [],
  transitional: { commands: [], hooks: [] },
  bench: {
    comparable: true,
    measurements: [{ engine: "claude", hook: "plan-gate", wallMsP95: 2 }],
  },
  versionMs: 3,
  postCutover: { ok: true, seconds: 200 },
});

const MASTER_RETIRED = [
  "mode",
  "ux",
  "advance",
  "part",
  "close",
  "delivery-slice",
  "delivery-baseline",
  "delivery-queue",
  "delivery-revoke",
  "delivery-criterion",
  "delivery-review",
  "delivery-present",
  "delivery-decision",
  "delivery-publication",
  "delivery-check",
  "template",
];

describe("cutover-check (spec 0062 T8)", () => {
  // Covers: R20
  it("falla con un hook en shadow o un subcomando fuera del manifiesto y de la lista de delegación", () => {
    expect(cutover.cutoverFindings(ready())).toEqual([]);

    const shadow = ready();
    shadow.manifest.hooks["plan-gate"] = { mode: "shadow" };
    expect(cutover.cutoverFindings(shadow)).toEqual([{ check: "shadow", detail: "plan-gate" }]);

    const missing = ready();
    missing.commands.push({ path: ["doctor"], flags: [] });
    missing.commands[0]?.flags.push("prune");
    missing.hooks.push("role-guard");
    expect(cutover.cutoverFindings(missing)).toEqual([
      { check: "flag", detail: "render --prune" },
      { check: "command", detail: "doctor" },
      { check: "hook", detail: "role-guard" },
    ]);

    // The permanent delegation list answers for a whole subcommand, or for one flag.
    missing.delegation = [
      { path: ["doctor"], reason: "r" },
      { path: ["render"], flags: ["prune"], reason: "r" },
    ];
    expect(cutover.cutoverFindings(missing)).toEqual([{ check: "hook", detail: "role-guard" }]);

    // An open unport blocks; a later port closes it.
    const unport = ready();
    unport.history.push({ date: "2026-11-01", op: "unport", id: "render" });
    expect(cutover.cutoverFindings(unport)).toEqual([
      { check: "unport", detail: "render (since 2026-11-01)" },
    ]);
    unport.history.push({ date: "2026-11-02", op: "port", id: "render" });
    expect(cutover.cutoverFindings(unport)).toEqual([]);

    // A subcommand or hook with no area fails loudly instead of slipping past the inventory.
    const stray = ready();
    stray.commands.push({ path: ["nuevo"], flags: [] });
    expect(() => cutover.cutoverFindings(stray)).toThrow(/no area/);
  });

  // Covers: R20
  it("las entradas de un path suman banderas y un requires deja pendiente lo que no lo cumple, salvo un unless igual", () => {
    const gated = ready();
    gated.manifest.commands.push(
      { path: ["audit"], flags: ["arm", "cwd"], requires: [["arm"]] },
      { path: ["audit"], flags: ["disarm", "cwd"], requires: [["disarm"]] },
    );
    gated.commands.push({ path: ["audit"], flags: ["arm", "disarm", "cwd", "start"] });
    // The second entry does not hide the first one's flags; the flag-less audit stays pending.
    expect(cutover.cutoverFindings(gated)).toEqual([
      { check: "requires", detail: "audit (sin --arm | --disarm)" },
      { check: "flag", detail: "audit --start" },
    ]);
    // One entry without requires makes the flag-less invocation native: nothing pending there.
    const open = ready();
    open.manifest.commands.push(
      { path: ["audit"], flags: ["cwd"] },
      { path: ["audit"], flags: ["arm", "cwd"], requires: [["arm"]] },
    );
    open.commands.push({ path: ["audit"], flags: ["arm", "cwd"] });
    expect(cutover.cutoverFindings(open)).toEqual([]);

    // A prompt delegated at runtime (`unless`) excuses the requires finding only with the same flags.
    const prompt = ready();
    prompt.manifest.commands.push({
      path: ["sync"],
      flags: ["apply", "yes"],
      requires: [["apply"], ["yes"]],
    });
    prompt.commands.push({ path: ["sync"], flags: ["apply", "yes"] });
    prompt.delegation = [{ path: ["sync"], unless: ["yes"], reason: "r" }];
    expect(cutover.cutoverFindings(prompt)).toEqual([
      { check: "requires", detail: "sync (sin --apply | --yes)" },
    ]);
    prompt.delegation = [{ path: ["sync"], unless: ["yes", "apply"], reason: "r" }];
    expect(cutover.cutoverFindings(prompt)).toEqual([]);
    // A multi-flag alternative is never excused by `unless` (it is an any-of list).
    prompt.manifest.commands[2] = {
      path: ["sync"],
      flags: ["apply", "yes"],
      requires: [["apply", "yes"]],
    };
    expect(cutover.cutoverFindings(prompt)).toEqual([
      { check: "requires", detail: "sync (sin --apply --yes)" },
    ]);
  });

  // Covers: R20
  it("sync y remove preguntan en nativo: sin requires en el manifiesto ni entrada en la lista; sync declara --interactive (0067)", async () => {
    const { readFileSync } = await import("node:fs");
    const manifest = JSON.parse(readFileSync(join(root, "crates", "ported.json"), "utf8")) as {
      commands: Array<{ path: string[]; flags?: string[]; requires?: string[][] }>;
    };
    for (const path of ["sync", "remove"]) {
      const entry = manifest.commands.find((c) => c.path.join(" ") === path);
      expect(entry?.requires).toBeUndefined();
      expect(areas.RETIRED_COMMANDS.some((e) => e.path.join(" ") === path)).toBe(false);
    }
    const sync = manifest.commands.find((c) => c.path.join(" ") === "sync");
    expect(sync?.flags).toEqual(expect.arrayContaining(["interactive", "workspace"]));
    // --workspace is native since 0078 E2: sync owes nothing to the TS.
    const debt = areas.TRANSITIONAL_DELEGATION.commands.find((c) => c.path.join(" ") === "sync");
    expect(debt).toBeUndefined();
  });

  // Covers: R20 (enmienda: hooks shell permanentes)
  it("un hook shell permanente no falta ni deja un unport abierto; cualquier otro sí", () => {
    const input = ready();
    input.hooks.push("role-guard", "model-advisor");
    input.history.push(
      { date: "2026-11-10", op: "unport", id: "role-guard" },
      { date: "2026-11-10", op: "unport", id: "model-advisor" },
    );
    input.shellHooks = [{ hook: "role-guard", reason: "r" }];
    expect(cutover.cutoverFindings(input)).toEqual([
      { check: "hook", detail: "model-advisor" },
      { check: "unport", detail: "model-advisor (since 2026-11-10)" },
    ]);

    // The list is explicit: the five hooks frozen by #1503, the two Codex-only guards, the two
    // kept in shell for good by the cutover's point 9 and the two deferred past 0.13 (#1701),
    // every one a real core hook with a reason.
    expect(areas.PERMANENT_SHELL_HOOKS.map((e) => e.hook).sort()).toEqual([
      "bash-outcome-watch",
      "critical-paths-guard",
      "engram-write-guard",
      "managed-drift-watch",
      "master-accept-confirm",
      "master-plan-context",
      "role-guard",
      "routing-watch",
      "stop-verify-reminder",
      "worktree-reclaim",
    ]);
    const inventory = areas.hookInventory();
    const decidedIn1701 = ["bash-outcome-watch", "routing-watch"];
    for (const entry of areas.PERMANENT_SHELL_HOOKS) {
      expect(inventory).toContain(entry.hook);
      expect(entry.reason).not.toBe("");
      // #1701 settled these two as permanent shell: the reason says so and cites the decision.
      if (decidedIn1701.includes(entry.hook)) {
        expect(entry.reason).toMatch(/^shell permanente \(#1701\):/);
      }
    }
    expect(areas.permanentShellHook("guard-destructive")).toBe(false);
  });

  // Covers: R17, R18
  it("exige la evidencia de R17 y R18 dentro de su presupuesto", () => {
    const input = ready();
    input.bench = null;
    input.versionMs = null;
    input.postCutover = null;
    expect(cutover.cutoverFindings(input).map((f) => f.check)).toEqual(["R17", "R17", "R18"]);

    const over = ready();
    over.bench = {
      comparable: false,
      measurements: [
        { engine: "pi", hook: "role-guard", wallMsP95: cutover.HOOK_P95_BUDGET_MS + 1 },
      ],
    };
    over.versionMs = cutover.VERSION_BUDGET_MS + 1;
    over.postCutover = { ok: true, seconds: cutover.POST_CUTOVER_CI_BUDGET_S + 1, host: "ci" };
    expect(cutover.cutoverFindings(over).map((f) => f.detail)).toEqual([
      "the last bench:hooks --impl rust is not comparable",
      "pi/?/role-guard p95 6.000 ms > 5 ms",
      "navori-rust --version 11.0 ms > 10 ms",
      "check:post-cutover took 1901 s > 1900 s",
    ]);
    const red = ready();
    red.postCutover = { ok: false, seconds: 10 };
    expect(cutover.cutoverFindings(red)).toEqual([
      { check: "R18", detail: "the last check:post-cutover failed" },
    ]);
  });

  // Covers: R17
  it("una celda de R17_DEBT sobre el presupuesto sale aparte como r17-debt; el resto de R17 sigue bloqueando", () => {
    const over = cutover.HOOK_P95_BUDGET_MS + 1;
    const debt: R17Debt[] = [
      {
        engine: "claude",
        scenario: "SessionStart",
        hook: "session-start-context.sh",
        maxMs: over + 1,
        reason: "una vez por sesión",
      },
    ];
    const input = ready();
    input.r17Debt = debt;
    input.bench = {
      comparable: true,
      measurements: [
        {
          engine: "claude",
          scenario: "SessionStart",
          hook: "session-start-context.sh",
          wallMsP95: over,
        },
        // the same hook in another engine or scenario is not covered
        {
          engine: "pi",
          scenario: "SessionStart",
          hook: "session-start-context.sh",
          wallMsP95: over,
        },
        { engine: "claude", scenario: "Bash", hook: "session-start-context.sh", wallMsP95: over },
      ],
    };
    expect(cutover.cutoverFindings(input)).toEqual([
      {
        check: "r17-debt",
        detail:
          "claude/SessionStart/session-start-context.sh p95 6.000 ms > 5 ms (<= 7 ms; una vez por sesión)",
      },
      { check: "R17", detail: "pi/SessionStart/session-start-context.sh p95 6.000 ms > 5 ms" },
      { check: "R17", detail: "claude/Bash/session-start-context.sh p95 6.000 ms > 5 ms" },
    ]);
    // over its own ceiling, the declared cell blocks again: the debt cannot grow unnoticed
    input.bench = {
      comparable: true,
      measurements: [
        {
          engine: "claude",
          scenario: "SessionStart",
          hook: "session-start-context.sh",
          wallMsP95: over + 2,
        },
      ],
    };
    expect(cutover.cutoverFindings(input)).toEqual([
      {
        check: "R17",
        detail:
          "claude/SessionStart/session-start-context.sh p95 8.000 ms > its R17_DEBT ceiling 7 ms",
      },
    ]);
    // a declared cell within budget reports nothing; a non-comparable report still blocks
    input.bench = {
      comparable: false,
      measurements: [
        {
          engine: "claude",
          scenario: "SessionStart",
          hook: "session-start-context.sh",
          wallMsP95: 1,
        },
      ],
    };
    expect(cutover.cutoverFindings(input)).toEqual([
      { check: "R17", detail: "the last bench:hooks --impl rust is not comparable" },
    ]);
  });

  // Covers: R17
  it("R17_DEBT declara celda por celda, con motivo, solo las que la corrida comparable de H dejó fuera", () => {
    const cells = cutover.R17_DEBT.map((d) => `${d.engine}/${d.scenario}/${d.hook}`).sort();
    expect(cells).toEqual(
      [
        "claude/SessionStart/session-start-context.sh",
        ...["claude", "pi"].flatMap((engine) =>
          ["BashLong40kGrep", "BashLong40kNoGrep", "BashLong6kGrep", "BashLong6kNoGrep"].map(
            (scenario) => `${engine}/${scenario}/guard-destructive.sh`,
          ),
        ),
      ].sort(),
    );
    for (const d of cutover.R17_DEBT) expect(d.reason.trim()).not.toBe("");
    const ceilings = Object.fromEntries(
      cutover.R17_DEBT.map((d) => [`${d.engine}/${d.scenario}/${d.hook}`, d.maxMs]),
    );
    // spec 0072 R1: worst p95 of six comparable CI runs x 1.5, rounded up, slower scenario of
    // each pair
    expect(ceilings["claude/SessionStart/session-start-context.sh"]).toBe(12);
    for (const grep of ["Grep", "NoGrep"]) {
      expect(ceilings[`claude/BashLong6k${grep}/guard-destructive.sh`]).toBe(14);
      expect(ceilings[`claude/BashLong40k${grep}/guard-destructive.sh`]).toBe(18);
      expect(ceilings[`pi/BashLong6k${grep}/guard-destructive.sh`]).toBe(13);
      expect(ceilings[`pi/BashLong40k${grep}/guard-destructive.sh`]).toBe(19);
    }
    const cell = {
      engine: "pi",
      scenario: "Bash",
      hook: "guard-destructive.sh",
      maxMs: 10,
      reason: "r",
    };
    expect(() => cutover.validateR17Debt([{ ...cell, maxMs: cutover.HOOK_P95_BUDGET_MS }])).toThrow(
      /has no maxMs above 5 ms/,
    );
    expect(() => cutover.validateR17Debt([{ ...cell, maxMs: Number.NaN }])).toThrow(/has no maxMs/);
    expect(() => cutover.validateR17Debt([{ ...cell, reason: " " }])).toThrow(/has no reason/);
    expect(() => cutover.validateR17Debt([{ ...cell, scenario: "" }])).toThrow(/has no scenario/);
    expect(() => cutover.validateR17Debt([cell, { ...cell }])).toThrow(
      /repeats pi\/Bash\/guard-destructive\.sh/,
    );
  });

  // Covers: R18
  it("R18 vale 400 s en la máquina de referencia y 1900 s en CI, según el host del registro", () => {
    expect(cutover.POST_CUTOVER_BUDGET_S).toBe(400);
    expect(cutover.POST_CUTOVER_CI_BUDGET_S).toBe(1900);
    expect(cutover.postCutoverBudget("ci")).toBe(1900);
    expect(cutover.postCutoverBudget("reference")).toBe(400);
    // a record without a host predates the field: the reference budget applies
    expect(cutover.postCutoverBudget(undefined)).toBe(400);
    const ci = ready();
    ci.postCutover = { ok: true, seconds: 1899, host: "ci" };
    expect(cutover.cutoverFindings(ci)).toEqual([]);
    ci.postCutover = { ok: true, seconds: 1901, host: "ci" };
    expect(cutover.cutoverFindings(ci).map((f) => f.detail)).toEqual([
      "check:post-cutover took 1901 s > 1900 s",
    ]);
    const local = ready();
    // off CI the budget only warns (#1920): a green local run over 400 s is no finding
    local.postCutover = { ok: true, seconds: 501, host: "reference" };
    expect(cutover.cutoverFindings(local)).toEqual([]);
    local.postCutover = { ok: true, seconds: 501 };
    expect(cutover.cutoverFindings(local)).toEqual([]);
    expect(post.postCutoverHost({ GITHUB_ACTIONS: "true" })).toBe("ci");
    expect(post.postCutoverHost({})).toBe("reference");
    expect(post.postCutoverHost({ GITHUB_ACTIONS: "false" })).toBe("reference");
  });

  // Covers: R18
  it("el oráculo de hooks corre en rebanadas --shard i/n paralelas; los demás pasos, una vez", () => {
    const oracle = post.STEPS.find((s) => s.name === "hook oracle");
    expect(oracle?.sharded).toBe(true);
    expect(post.STEPS.filter((s) => s.sharded)).toHaveLength(1);
    expect(oracle && post.stepInvocations(oracle, 3).map((args) => args.slice(-2))).toEqual([
      ["--shard", "1/3"],
      ["--shard", "2/3"],
      ["--shard", "3/3"],
    ]);
    const fmt = post.STEPS[0];
    expect(fmt && post.stepInvocations(fmt, 3)).toEqual([fmt?.args]);
  });

  // Covers: R18
  it("el oráculo de hooks corre a lo sumo 5 rebanadas a la vez, para no agotar el plazo de las sondas nativas", () => {
    expect(post.ORACLE_MAX_SHARDS).toBe(5);
    expect(post.ORACLE_SHARDS).toBe(Math.min(availableParallelism(), 5));
    expect(post.ORACLE_SHARDS).toBeGreaterThanOrEqual(1);
  });

  // Covers: R18
  it("check:post-cutover corre cargo, el oráculo de hooks, las suites de artefacto y los checks, sin la suite TS", () => {
    expect(post.STEPS.map((s) => s.name)).toEqual([
      "cargo fmt",
      "cargo clippy",
      "cargo test",
      "cargo build",
      "hook oracle",
      "artifact suites",
      "check:links",
      "check:render",
      "check:assets",
      "check:doc-budgets",
    ]);
    // the TS oracle crate leaves with the cutover (R24): neither clippy nor the tests build it
    for (const name of ["cargo clippy", "cargo test"]) {
      const args = post.STEPS.find((s) => s.name === name)?.args ?? [];
      expect(args.slice(args.indexOf("--exclude"), args.indexOf("--exclude") + 2)).toEqual([
        "--exclude",
        post.TS_ORACLE_CRATE,
      ]);
    }
    expect(post.TS_ORACLE_CRATE).toBe("navori-oracle-tests");
    const suites = post.STEPS.find((s) => s.name === "artifact suites");
    expect(suites?.args.slice(0, 3)).toEqual(["run", "vitest", "run"]);
    expect(suites?.args.slice(3)).toEqual(post.ARTIFACT_SUITES);
    // never the whole TS suite: every run names its files
    expect(post.ARTIFACT_SUITES.length).toBeGreaterThan(0);
    const tsSuite = (s: { cmd: string; args: string[] }): boolean =>
      s.cmd === "bun" && (s.args.includes("test") || s.args.includes("test:coverage"));
    expect(post.STEPS.some(tsSuite)).toBe(false);
    // CI enforces the budget; locally (#1920) it only warns, and a red step is red everywhere
    expect(post.postCutoverOk([{ status: 0 }], 600, 600, "ci")).toBe(true);
    expect(post.postCutoverOk([{ status: 0 }], 600.5, 600, "ci")).toBe(false);
    expect(post.postCutoverOk([{ status: 0 }], 400)).toBe(true);
    expect(post.postCutoverOk([{ status: 0 }], 578, 400, "reference")).toBe(true);
    expect(post.postCutoverOk([{ status: 0 }, { status: 1 }], 10)).toBe(false);
    expect(post.postCutoverOk([{ status: 0 }, { status: 1 }], 10, 600, "ci")).toBe(false);
  });

  // Covers: R20
  it("la lista de delegación permanente declara los subcomandos v1 de master y los grupos congelados de E3 como subárboles, master check por bandera, y cada entrada lleva motivo", () => {
    for (const entry of areas.RETIRED_COMMANDS) expect(entry.reason.trim()).not.toBe("");
    expect(areas.RETIRED_COMMANDS.map((e) => e.path.join(" "))).toEqual([
      ...MASTER_RETIRED.map((name) => `master ${name}`),
      "master check",
      "codex evaluation",
      "codex profile",
      "codex integration",
      "workspace rename",
      "workspace set-default",
      "workspace show",
      "workspace delete",
      "ticket",
      "audit",
      "registry",
      "tools rust-shadow",
    ]);
    const byFlag = ["master check"];
    for (const entry of areas.RETIRED_COMMANDS.filter((e) => !byFlag.includes(e.path.join(" "))))
      expect(entry.subtree).toBe(true);
    expect(areas.RETIRED_COMMANDS.find((e) => e.path.join(" ") === "master check")?.flags).toEqual([
      "stage",
      "part",
      "fit",
      "json",
    ]);
    expect(() => areas.validateDelegation(areas.RETIRED_COMMANDS)).not.toThrow();
    // the real list covers those groups and any subcommand of them, and nothing else
    expect(areas.permanentlyDelegated(["registry", "ls"])).toBe(true);
    expect(areas.permanentlyDelegated(["codex", "profile"], "yes")).toBe(true);
    // codex trust, approval and the group itself are ported: only the three retired leaves are listed
    expect(areas.permanentlyDelegated(["codex", "trust"], "yes")).toBe(false);
    expect(areas.permanentlyDelegated(["codex"])).toBe(false);
    expect(areas.permanentlyDelegated(["doctor"])).toBe(false);
    // master is native: only its retired v1 subcommands are listed, the group and its six leaves are ported
    expect(areas.permanentlyDelegated(["master"])).toBe(false);
    expect(areas.permanentlyDelegated(["master", "status"])).toBe(false);
    expect(areas.permanentlyDelegated(["master", "close"])).toBe(true);
    expect(areas.permanentlyDelegated(["master", "delivery-queue"])).toBe(true);
    expect(areas.permanentlyDelegated(["master", "template"])).toBe(true);
    expect(areas.permanentlyDelegated(["masterx"])).toBe(false);
    expect(areas.permanentlyDelegated(["plan", "master"])).toBe(false);
    // audit is retired: the binary answers it (exit 1) before the manifest, so it needs no native port
    expect(areas.permanentlyDelegated(["audit"])).toBe(true);
    // workspace, ticket and registry are retired the same way; the five ported workspace leaves are not
    expect(areas.permanentlyDelegated(["workspace", "rename"])).toBe(true);
    expect(areas.permanentlyDelegated(["workspace", "show"])).toBe(true);
    expect(areas.permanentlyDelegated(["workspace", "link"])).toBe(false);
    expect(areas.permanentlyDelegated(["workspace"])).toBe(false);
    expect(areas.permanentlyDelegated(["ticket", "new"])).toBe(true);
    // doctor --json es nativo: ni el comando ni ninguna de sus banderas siguen delegados
    expect(areas.permanentlyDelegated(["doctor"], "json")).toBe(false);
    expect(areas.permanentlyDelegated(["doctor"], "strict")).toBe(false);
    expect(areas.permanentlyDelegated(["doctor", "fix"], "json")).toBe(false);
  });

  // Covers: R20
  it("ningún comando delega en el TS: las listas permanente y transitoria de comandos están vacías", () => {
    expect(areas.PERMANENT_DELEGATION).toEqual([]);
    expect(areas.TRANSITIONAL_DELEGATION.commands).toEqual([]);
  });

  // Covers: R20 (T24)
  it("ningún prompt queda delegado en tiempo de ejecución: restore, remove y sync ya preguntan nativo (0067)", () => {
    expect(areas.RETIRED_COMMANDS.some((e) => e.unless !== undefined)).toBe(false);
    // backup restore, migrations restore, remove and sync left the list: neither delegated nor `unless`
    for (const path of ["backup restore", "migrations restore", "remove", "sync"]) {
      expect(areas.RETIRED_COMMANDS.some((e) => e.path.join(" ") === path)).toBe(false);
      for (const flag of [undefined, "yes", "cwd"]) {
        expect(areas.permanentlyDelegated(path.split(" "), flag)).toBe(false);
      }
    }
    expect(() =>
      areas.validateDelegation([{ path: ["x"], unless: ["yes"], flags: ["json"], reason: "r" }]),
    ).toThrow(/unless/);
    expect(() =>
      areas.validateDelegation([{ path: ["x"], unless: ["yes"], subtree: true, reason: "r" }]),
    ).toThrow(/unless/);
  });

  // Covers: R20
  it("un doctor portado con --json no deja bandera pendiente, y una sin portar sí", () => {
    const input = ready();
    delete input.delegation;
    input.manifest.commands.push({ path: ["doctor"], flags: ["json", "strict"] });
    input.commands.push({ path: ["doctor"], flags: ["json", "strict"] });
    expect(cutover.cutoverFindings(input)).toEqual([]);
    const extra = ready();
    delete extra.delegation;
    extra.manifest.commands.push({ path: ["doctor"], flags: ["json", "strict"] });
    extra.commands.push({ path: ["doctor"], flags: ["json", "strict", "fix"] });
    expect(cutover.cutoverFindings(extra)).toEqual([{ check: "flag", detail: "doctor --fix" }]);
  });

  // Covers: R20
  it("sin subtree la coincidencia sigue exacta; con subtree cubre segmentos completos", () => {
    const list = [{ path: ["codex", "trust"], flags: ["yes"], reason: "r" }];
    expect(areas.permanentlyDelegated(["codex", "trust"], "yes", list)).toBe(true);
    expect(areas.permanentlyDelegated(["codex", "trust"], undefined, list)).toBe(false);
    expect(areas.permanentlyDelegated(["codex"], undefined, list)).toBe(false);
    // an entry without subtree covers its exact path, not its children
    const exact = [{ path: ["doctor"], reason: "r" }];
    expect(areas.permanentlyDelegated(["doctor"], undefined, exact)).toBe(true);
    expect(areas.permanentlyDelegated(["doctor", "fix"], undefined, exact)).toBe(false);
    // a subtree covers the path and its descendants by segments, never by string prefix
    const tree = [{ path: ["codex", "trust"], subtree: true, reason: "r" }];
    expect(areas.permanentlyDelegated(["codex", "trust"], undefined, tree)).toBe(true);
    expect(areas.permanentlyDelegated(["codex", "trust", "x"], "any", tree)).toBe(true);
    expect(areas.permanentlyDelegated(["codex"], undefined, tree)).toBe(false);
    expect(areas.permanentlyDelegated(["codex", "trusted"], undefined, tree)).toBe(false);
  });

  // Covers: R20
  it("subtree junto con flags en la misma entrada falla con un error claro", () => {
    const bad = [{ path: ["master"], subtree: true, flags: ["json"], reason: "r" }];
    expect(() => areas.validateDelegation(bad)).toThrow(/sets subtree and flags/);
    expect(() => areas.permanentlyDelegated(["master"], undefined, bad)).toThrow(
      /sets subtree and flags/,
    );
  });

  // Covers: R20
  it("el unport de un comando bajo una delegación permanente no cuenta como abierto", () => {
    const input = ready();
    delete input.delegation;
    input.history.push({ date: "2026-11-10", op: "unport", id: "master close" });
    input.history.push({ date: "2026-11-10", op: "unport", id: "master delivery-queue" });
    expect(cutover.cutoverFindings(input)).toEqual([]);
    // a command outside the subtree still blocks
    input.history.push({ date: "2026-11-10", op: "unport", id: "masterx" });
    expect(cutover.cutoverFindings(input)).toEqual([
      { check: "unport", detail: "masterx (since 2026-11-10)" },
    ]);
  });

  // Covers: R20
  it("la delegación transitoria no bloquea: lo que cubre sale aparte con su motivo y lo demás sigue bloqueando", () => {
    const input = ready();
    input.manifest.hooks["plan-gate"] = { mode: "shadow" };
    input.manifest.hooks["guard-destructive"] = { mode: "shadow" };
    input.manifest.commands.push({ path: ["audit"], flags: ["arm"], requires: [["arm"]] });
    input.commands.push(
      { path: ["init"], flags: [] },
      { path: ["audit"], flags: ["arm", "session"] },
    );
    input.commands[0]?.flags.push("prune");
    input.transitional = {
      commands: [
        { path: ["init"], reason: "sin portar" },
        { path: ["render"], flags: ["prune"], reason: "flag sin portar" },
        { path: ["audit"], unless: ["arm"], reason: "solo --arm" },
        { path: ["audit"], flags: ["session"], reason: "modo sin portar" },
      ],
      hooks: [{ hook: "plan-gate", reason: "sin tráfico" }],
    };
    expect(cutover.cutoverFindings(input)).toEqual([
      { check: "transitional", detail: "flag: render --prune (flag sin portar)" },
      { check: "transitional", detail: "command: init (sin portar)" },
      { check: "transitional", detail: "requires: audit (sin --arm) (solo --arm)" },
      { check: "transitional", detail: "flag: audit --session (modo sin portar)" },
      { check: "shadow", detail: "guard-destructive" },
      { check: "transitional", detail: "shadow: plan-gate (sin tráfico)" },
    ]);

    // The window close edits only the data: dropping a hook from the list makes it block again.
    input.transitional.hooks = [];
    expect(cutover.cutoverFindings(input)).toContainEqual({ check: "shadow", detail: "plan-gate" });
  });

  // Covers: R20
  it("la lista transitoria solo nombra hooks que siguen en sombra en ported.json", async () => {
    const { readFileSync } = await import("node:fs");
    const manifest = JSON.parse(readFileSync(join(root, "crates", "ported.json"), "utf8")) as {
      hooks: Record<string, { mode: string }>;
    };
    // An activated hook left here would be stale debt that no finding reports (#1806 review).
    for (const { hook } of areas.TRANSITIONAL_DELEGATION.hooks)
      expect(manifest.hooks[hook]?.mode, hook).toBe("shadow");
  });

  // Covers: R20
  it("la lista transitoria real lleva motivo en cada entrada, no repite la permanente y deja en sombra solo hooks de Claude", () => {
    const list = areas.TRANSITIONAL_DELEGATION;
    for (const entry of [...list.commands, ...list.hooks]) expect(entry.reason.trim()).not.toBe("");
    expect(list.hooks.map((h) => h.hook).sort()).toEqual(["autonomy-guard"]);
    expect(() =>
      areas.validateTransitional({
        commands: [{ path: ["master", "close"], reason: "r" }],
        hooks: [],
      }),
    ).toThrow(/repeats PERMANENT_DELEGATION/);
    expect(() =>
      areas.validateTransitional({ commands: [], hooks: [{ hook: "routing-watch", reason: "r" }] }),
    ).toThrow(/repeats PERMANENT_SHELL_HOOKS/);
    expect(() =>
      areas.validateTransitional({ commands: [{ path: ["init"], reason: " " }], hooks: [] }),
    ).toThrow(/has no reason/);
  });

  // Covers: R20, R24
  it("el árbol de corte delega solo la lista permanente y no conserva la suite TS", async () => {
    // The command tree of the frozen TS (target/frozen-ts), not the working tree's cli.ts.
    const { main } = (await import(
      /* @vite-ignore */ pathToFileURL(
        join(frozen.frozenRoot(), "packages", "cli", "src", "cli.ts"),
      ).href
    )) as { main: unknown };
    const manifest = JSON.parse(
      readFileSync(join(root, "crates", "ported.json"), "utf8"),
    ) as Input["manifest"];
    const history = readFileSync(join(root, "crates", "ported-history.jsonl"), "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line) as Input["history"][number]);
    // (a) Only the R17/R18 evidence (bench, --version timing, the post-cutover report) is missing.
    const findings = cutover.cutoverFindings({
      manifest,
      commands: await areas.commandInventory(main),
      hooks: areas.hookInventory(),
      history,
      bench: null,
      versionMs: null,
      postCutover: null,
    });
    expect(
      findings.filter((f) => f.check !== "transitional" && !["R17", "R18"].includes(f.check)),
    ).toEqual([]);

    // (b) No gate keeps the TS suite: the full gate, the post-cutover steps and ci.yml run vitest
    // only through `test:assets` (the explicit list), the artifact suites and the `asset-suites` job.
    const config = JSON.parse(readFileSync(join(root, "navori.config.json"), "utf8")) as {
      qualityGate: { full: string };
    };
    const ci = readFileSync(join(root, ".github", "workflows", "ci.yml"), "utf8");
    const forbidden =
      /test:coverage|run-test-coverage|test-affected|vitest|bun run test(?!:assets)|--shard/;
    expect(config.qualityGate.full).not.toMatch(forbidden);
    expect(config.qualityGate.full).toContain("bun run test:assets");
    const outside = ci.replace(/\n {2}asset-suites:\n(?:(?: {3,}.*)?\n)+/, "\n");
    const runLines = outside.split("\n").filter((line) => /^\s*(?:- )?run:/.test(line));
    expect(runLines.filter((line) => forbidden.test(line))).toEqual([]);
    for (const step of post.STEPS) {
      const text = `${step.cmd} ${step.args.join(" ")}`;
      if (/vitest/.test(text)) expect(step.name).toBe("artifact suites");
      expect(text).not.toMatch(/test:coverage/);
    }

    // (c) The required `checks` runs the Rust gate (C1) and none of the TS-only gates (C3). It
    // aggregates `gate` (the post-cutover gate minus cargo test, and the cheap checks) and
    // `rust-tests` (the cargo tests, in nextest partitions), failing unless both succeeded.
    const jobText = (name: string): string =>
      new RegExp(`\\n {2}${name}:\\n((?:(?: {3,}.*)?\\n)+)`).exec(ci)?.[1] ?? ""; // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp -- `name` is a literal CI job name written in this test
    const checks = jobText("checks");
    const gate = jobText("gate");
    const rustTests = jobText("rust-tests");
    expect(checks).toMatch(/^ {4}if: always\(\)$/m);
    expect(checks).toMatch(/^ {4}needs: \[gate, rust-tests\]$/m);
    expect(checks).toContain('[ "$result" = success ] || exit 1');
    expect(gate).toContain("run: bun run check:post-cutover");
    expect(gate).toContain("run: bun run check:tests-preserved");
    for (const job of [checks, gate, rustTests])
      expect(job).not.toMatch(/check:size|typecheck|\bbun run --filter navori lint/);
    const cargoTest = post.STEPS.find((s) => s.name === "cargo test");
    expect(cargoTest?.args).toEqual(expect.arrayContaining(["test", "--workspace", "--locked"]));
    // CI runs the same scope under nextest, split across the `rust-tests` partitions, and `gate`
    // leaves the cargo test step out of its post-cutover run; locally nothing is skipped.
    const nextest = post.cargoTestArgs({ NAVORI_NEXTEST: "1" });
    expect(nextest).toEqual(["nextest", "run", ...post.cargoTestArgs({}).slice(1)]);
    expect(rustTests).toContain(
      `run: cargo ${nextest.join(" ")} --partition hash:\${{ matrix.partition }}/3`,
    );
    expect(rustTests).toContain("partition: [1, 2, 3]");
    expect(gate).toMatch(
      /NAVORI_POST_CUTOVER_SKIP_CARGO_TEST: "1"\n\s+run: bun run check:post-cutover/,
    );
    expect(post.SKIP_CARGO_TEST_ENV).toBe("NAVORI_POST_CUTOVER_SKIP_CARGO_TEST");
    expect(post.runSteps({})).toBe(post.STEPS);
    expect(post.runSteps({ NAVORI_POST_CUTOVER_SKIP_CARGO_TEST: "1" }).map((s) => s.name)).toEqual(
      post.STEPS.map((s) => s.name).filter((name) => name !== "cargo test"),
    );
  });
});
