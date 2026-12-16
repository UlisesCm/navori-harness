import { readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { isMain } from "./is-main.mjs";

/**
 * Spec 0060 D40/D41 (R77, R78): the one inventory of CLI subcommands, flags and hooks, and the
 * area each belongs to. The per-area tests and `cutover:check` read these functions; there is no
 * second list.
 */

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

/** Phase-4 areas (D40) plus `prior`: what phases 1-3 port. */
export const AREAS = {
  E1: {
    commands: ["spec", "master", "handoff", "plan", "dominio"],
    hooks: [
      "general-purpose-confirm",
      "comment-draft-confirm",
      "autonomy-guard",
      "pr-publisher-confirm",
      "master-plan-context",
      "master-accept-confirm",
      "implementer-no-markdown",
      "role-guard",
      "engram-write-guard",
      "critical-paths-guard",
    ],
  },
  E2: {
    // `bench` left the default CLI behind a flag in `dev` (#1502) and stays with the TS (#1503).
    commands: ["audit", "receipt", "gate", "tools"],
    hooks: ["bash-outcome-watch", "routing-watch", "stop-verify-reminder"],
  },
  E3: {
    commands: [
      "init",
      "add",
      "configure",
      "update",
      "refresh",
      "scan",
      "doctor",
      "status",
      "workspace",
      "registry",
      "ticket",
      "backup",
      "migrations",
      "preset",
      "codex",
    ],
    hooks: ["managed-drift-watch", "worktree-reclaim"],
  },
  prior: {
    commands: ["render", "sync", "remove", "adopt"],
    hooks: [
      "guard-destructive",
      // Shares guard-destructive's PII partials; ported as step 1c of the 0.13 plan.
      "pii-egress-guard",
      "subagent-no-background",
      "quality-gate-pre-commit",
      "plan-gate",
      "session-start-context",
      "subagent-stop-handoff",
      "model-advisor",
    ],
  },
};

/**
 * Spec 0060 D48 (R20 of 0062): subcommands and flags that stay delegated to the frozen TS after the
 * cutover, each with a one-line reason. An entry without `flags` delegates the whole subcommand
 * (its exact path: a child is not covered); with `flags`, only those flags of a subcommand the
 * manifest declares. `subtree: true` covers the path and every subcommand under it (compared by
 * whole segments, so `master` does not cover `masterx`); it cannot be combined with `flags`.
 * `unless` records a runtime delegation of a subcommand the manifest declares: it delegates only
 * when none of those flags is present (a command that asks with clack's prompt unless a flag answers it).
 * Such an entry excuses neither the subcommand nor its flags in `cutover:check`; when the manifest
 * gates the subcommand with `requires` of single flags and `unless` names exactly those flags, it
 * excuses the `requires` finding (the invocations left to the TS are the prompt). It cannot be
 * combined with `flags` or `subtree`.
 * Entries arrive by PR and the cross review validates them (F46).
 * @typedef {{ path: string[], flags?: string[], subtree?: boolean, unless?: string[], reason: string }} Delegation
 */

/**
 * Throws when an entry mixes `subtree` with `flags`: a subtree has no per-flag meaning.
 * @param {ReadonlyArray<Delegation>} list
 */
export function validateDelegation(list) {
  for (const entry of list) {
    if (entry.subtree === true && entry.flags !== undefined)
      throw new Error(
        `PERMANENT_DELEGATION entry "${entry.path.join(" ")}" sets subtree and flags: a subtree covers every flag, drop one of them`,
      );
    if (entry.unless !== undefined && (entry.flags !== undefined || entry.subtree === true))
      throw new Error(
        `PERMANENT_DELEGATION entry "${entry.path.join(" ")}" sets unless with flags or subtree: a runtime delegation only names the flags that keep it native`,
      );
  }
}

/**
 * The v1 subcommands of `master`, retired in the master v2 port (0063): `retired.rs` answers them.
 * @type {ReadonlyArray<string>}
 */
const RETIRED_MASTER_V1 = [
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

/**
 * Commands the binary answers itself, before the manifest (`retired.rs`: exit 1 with the
 * replacement, or the unknown-command usage). They are retirements, not delegations: there is no
 * TS to delegate to, so `--check-delegation-empty` does not count them, but `cutover:check` still
 * treats them as needing no native port.
 * @type {ReadonlyArray<Delegation>}
 */
export const RETIRED_COMMANDS = [
  ...RETIRED_MASTER_V1.map((name) => ({
    path: ["master", name],
    subtree: true,
    reason: `master ${name} retirado con la v1 del plan maestro: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS`,
  })),
  {
    path: ["master", "check"],
    flags: ["stage", "part", "fit", "json"],
    reason:
      "flags v1 de master check: el plan v2 ya las ignoraba y la v1 se retiró; el binario no las declara (D9) y las ignora como citty",
  },
  {
    path: ["codex", "evaluation"],
    subtree: true,
    reason:
      "codex evaluation retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["codex", "profile"],
    subtree: true,
    reason:
      "codex profile retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["codex", "integration"],
    subtree: true,
    reason:
      "codex integration retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["workspace", "rename"],
    subtree: true,
    reason:
      "workspace rename retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["workspace", "set-default"],
    subtree: true,
    reason:
      "workspace set-default retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["workspace", "show"],
    subtree: true,
    reason:
      "workspace show retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["workspace", "delete"],
    subtree: true,
    reason:
      "workspace delete retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["ticket"],
    subtree: true,
    reason:
      "ticket retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["audit"],
    subtree: true,
    reason:
      "audit retirado: lo responde retired.rs antes del manifiesto (exit 1), no delega en el TS",
  },
  {
    path: ["registry"],
    subtree: true,
    reason:
      "registry retirado: lo responde retired.rs antes del manifiesto (exit 1 con el reemplazo), no delega en el TS",
  },
  {
    path: ["tools", "rust-shadow"],
    subtree: true,
    reason:
      "tools rust-shadow retirado con el journal de la sombra: el grupo tools lo responde como comando desconocido (exit 1), no delega en el TS",
  },
];
validateDelegation(RETIRED_COMMANDS);

/**
 * Legacy-cut C4: no command delegates to the TS any more (there is no TS CLI). Kept, empty, as the
 * list the checks and `permanentlyDelegated` accept.
 * @type {ReadonlyArray<Delegation>}
 */
export const PERMANENT_DELEGATION = [];

/**
 * Amendment of R20 (0062): hooks that keep their shell body in every engine after the cutover,
 * outside the manifest. Their Rust leaves the binary (#1503); `cutover:check` does not count them
 * as missing nor their unport as open. Any other hook or unport still blocks. An entry whose reason
 * says "diferido" stays in shell for 0.13 only and is revisited after it (its issue tracks it).
 * @type {ReadonlyArray<{ hook: string, reason: string }>}
 */
export const PERMANENT_SHELL_HOOKS = [
  {
    hook: "master-plan-context",
    reason:
      "shell only (0063): the master plan is native, this hook stays shell as a confirmation guard with no native port planned",
  },
  {
    hook: "master-accept-confirm",
    reason:
      "shell only (0063): the master plan is native, this hook stays shell as a confirmation guard with no native port planned",
  },
  { hook: "stop-verify-reminder", reason: "frozen behind its flag in dev (#1503)" },
  { hook: "role-guard", reason: "Codex only, frozen; its Rust leaves the binary (#1503)" },
  { hook: "engram-write-guard", reason: "Codex only, frozen; its Rust leaves the binary (#1503)" },
  {
    hook: "critical-paths-guard",
    reason:
      "shell only (spec 0076): a path guard on edit tools with no native port planned; a port is risk without gain in a critical area",
  },
  {
    hook: "managed-drift-watch",
    reason:
      "advisory and cheap (~15 ms); a port would duplicate the render's managed-block hash in a critical area (0.13 cutover, point 9)",
  },
  {
    hook: "worktree-reclaim",
    reason:
      "SessionEnd, bound by gh and git; deletes worktrees in the user's repo, so a port is risk without gain (0.13 cutover, point 9)",
  },
  {
    hook: "routing-watch",
    reason:
      "shell permanente (#1701): mide 13,5-22,9 ms por llamada (docs/research/routing-watch-costo.md), es consultivo y portarlo exige paridad byte a byte con lib/plan/evidence.ts en un área crítica; no hay ganancia que justifique el riesgo",
  },
  {
    hook: "bash-outcome-watch",
    reason:
      "shell permanente (#1701): comparte con routing-watch el parcial bash-outcome (13,5-22,9 ms por llamada, docs/research/routing-watch-costo.md), que exige paridad byte a byte con lib/plan/evidence.ts; portarlo es riesgo sin ganancia",
  },
];

/**
 * Amendment of R20 and T10 (0062; decision of 23 Nov 2026, 16:30): what the 0.13.0 cutover leaves
 * on the frozen TS (`commands`, with the semantics of {@link Delegation}) or in shadow (`hooks`)
 * for now, each with its reason. Unlike `PERMANENT_DELEGATION` it is debt that gets ported or
 * activated in 0.13.x or later: `cutover:check` does not block on it but lists it apart
 * (`transitional`). It is data on purpose: the close of the R81 window edits `hooks` (keeps the
 * Claude-only hooks without traffic, drops the ones it activates) without touching T10.
 * An entry may not repeat a permanent one.
 * @type {{ commands: ReadonlyArray<Delegation>, hooks: ReadonlyArray<{ hook: string, reason: string }> }}
 */
export const TRANSITIONAL_DELEGATION = {
  commands: [],
  // Batch C (plan-gate, general-purpose-confirm, session-start-context, model-advisor and
  // pii-egress-guard) left this list when #1811 activated it; subagent-stop-handoff, the last
  // one, left with its activation (Ulises, 24 Nov). autonomy-guard (spec 0073 E2) ships in
  // shadow and leaves this list when its activation PR merges.
  hooks: [
    {
      hook: "autonomy-guard",
      reason: "port nativo en sombra (spec 0073 E2); se activa tras el tráfico de sombra",
    },
  ],
};
validateTransitional(TRANSITIONAL_DELEGATION);

/**
 * Throws when a transitional entry is malformed, lacks a reason or repeats a permanent one: debt
 * and a permanent decision never share an entry.
 * @param {{ commands: ReadonlyArray<Delegation>, hooks: ReadonlyArray<{ hook: string, reason: string }> }} list
 */
export function validateTransitional(list) {
  validateDelegation(list.commands);
  for (const entry of list.commands) {
    const key = entry.path.join(" ");
    if (typeof entry.reason !== "string" || entry.reason.trim() === "")
      throw new Error(`TRANSITIONAL_DELEGATION entry "${key}" has no reason`);
    const repeated =
      entry.flags === undefined
        ? entry.unless === undefined && permanentlyDelegated(entry.path, undefined)
        : entry.flags.some((flag) => permanentlyDelegated(entry.path, flag));
    if (repeated)
      throw new Error(`TRANSITIONAL_DELEGATION entry "${key}" repeats PERMANENT_DELEGATION`);
  }
  for (const entry of list.hooks) {
    if (typeof entry.reason !== "string" || entry.reason.trim() === "")
      throw new Error(`TRANSITIONAL_DELEGATION hook "${entry.hook}" has no reason`);
    if (permanentShellHook(entry.hook))
      throw new Error(`TRANSITIONAL_DELEGATION hook "${entry.hook}" repeats PERMANENT_SHELL_HOOKS`);
  }
}

/**
 * Whether `PERMANENT_SHELL_HOOKS` (or `list`) keeps hook `id` in shell for good.
 * @param {string} id
 * @param {ReadonlyArray<{ hook: string, reason: string }>} [list]
 */
export function permanentShellHook(id, list = PERMANENT_SHELL_HOOKS) {
  return list.some((entry) => entry.hook === id);
}

/**
 * Whether `PERMANENT_DELEGATION` (or `list`) covers a subcommand, or one of its flags. An
 * `unless` entry never covers anything: it only records a runtime delegation.
 * @param {string[]} path
 * @param {string} [flag]
 * @param {ReadonlyArray<Delegation>} [list]
 */
export function permanentlyDelegated(path, flag, list = RETIRED_COMMANDS) {
  validateDelegation(list);
  const key = path.join(" ");
  return list.some(
    (entry) =>
      entry.unless === undefined &&
      (entry.subtree === true
        ? entry.path.length <= path.length && entry.path.every((segment, i) => path[i] === segment)
        : entry.path.join(" ") === key) &&
      (entry.flags === undefined || (flag !== undefined && entry.flags.includes(flag))),
  );
}

/**
 * Area of a command path (by its root) or of a hook id. Fails on anything without an area, so a
 * subcommand or hook that arrives from `dev` cannot slip past the inventory (D40).
 * @param {{ command?: string[], hook?: string }} item
 * @returns {keyof typeof AREAS}
 */
export function areaOf({ command, hook }) {
  for (const [area, owned] of Object.entries(AREAS)) {
    if (command !== undefined && owned.commands.includes(command[0])) return area;
    if (hook !== undefined && owned.hooks.includes(hook)) return area;
  }
  const what = command !== undefined ? `command ${command.join(" ")}` : `hook ${hook}`;
  throw new Error(`${what} has no area in scripts/js/rust-areas.mjs (spec 0060 D40)`);
}

/** citty values may be plain, functions or promises. */
async function resolveValue(value) {
  const resolved = typeof value === "function" ? value() : value;
  return await resolved;
}

/**
 * Every command node under `root` (the citty `main` of `cli.ts`) with its own flags, depth-first.
 * Positional args are not flags: the manifest selects by option names (D3), never by positionals.
 * @param {unknown} root
 * @returns {Promise<Array<{ path: string[], flags: string[] }>>}
 */
export async function commandInventory(root) {
  /** @type {Array<{ path: string[], flags: string[] }>} */
  const found = [];
  async function walk(command, path) {
    const args = (await resolveValue(command.args)) ?? {};
    const flags = Object.entries(args)
      .filter(([, def]) => def?.type !== "positional")
      .map(([name]) => name)
      .sort();
    if (path.length > 0) found.push({ path, flags });
    const subCommands = (await resolveValue(command.subCommands)) ?? {};
    for (const name of Object.keys(subCommands).sort()) {
      await walk(await resolveValue(subCommands[name]), [...path, name]);
    }
  }
  await walk(root, []);
  return found;
}

/**
 * Hook ids of `core-assets/hooks`. Plugin hook extensions are blocks of these hooks, hashed in
 * the manifest entry of the hook that hosts them.
 * @param {string} [root]
 * @returns {string[]}
 */
export function hookInventory(root = REPO_ROOT) {
  return readdirSync(join(root, "packages/core/core-assets/hooks"))
    .filter((name) => name.endsWith(".sh"))
    .map((name) => name.slice(0, -3))
    .sort();
}

/**
 * The manifest without the entries of `areas` (R78: an area must stand without the others).
 * @param {{ commands: Array<{ path: string[] }>, hooks: Record<string, unknown> }} manifest
 * @param {string[]} areas
 */
export function withoutAreas(manifest, areas) {
  return {
    ...manifest,
    commands: manifest.commands.filter(
      (entry) => !areas.some((area) => AREAS[area].commands.includes(entry.path[0])),
    ),
    hooks: Object.fromEntries(
      Object.entries(manifest.hooks).filter(
        ([id]) => !areas.some((area) => AREAS[area].hooks.includes(id)),
      ),
    ),
  };
}

/**
 * What an area still lacks in the manifest: command paths, flags of declared paths, and hooks.
 * @param {keyof typeof AREAS} area
 * @param {{ commands: Array<{ path: string[], flags?: string[] }>, hooks: Record<string, unknown> }} manifest
 * @param {Array<{ path: string[], flags: string[] }>} commands
 * @param {string[]} hooks
 */
export function areaInventoryCheck(area, manifest, commands, hooks) {
  const declared = new Map(
    manifest.commands.map((entry) => [entry.path.join(" "), entry.flags ?? []]),
  );
  const mine = commands.filter((entry) => areaOf({ command: entry.path }) === area);
  return {
    commands: mine
      .filter((entry) => !declared.has(entry.path.join(" ")))
      .map((entry) => entry.path.join(" ")),
    flags: mine.flatMap((entry) => {
      const flags = declared.get(entry.path.join(" "));
      return flags === undefined
        ? []
        : entry.flags
            .filter((flag) => !flags.includes(flag))
            .map((flag) => `${entry.path.join(" ")} --${flag}`);
    }),
    hooks: hooks.filter((id) => areaOf({ hook: id }) === area && !(id in manifest.hooks)),
  };
}

/**
 * Legacy-cut C4: the delegation entries PR A itself removes (its P5/P9 delete `configure` without
 * subcommand and `tools rust-shadow`). Anything else left in the lists is another PR's debt.
 */
export const REMOVED_BY_LEGACY_CUT_A = ["configure", "tools rust-shadow"];

/**
 * Command delegation entries (permanent and transitional) outside `allowed`.
 * @param {ReadonlyArray<string>} allowed space-joined command paths still tolerated.
 * @returns {{ remaining: string[], unexpected: string[] }} every entry, and those not allowed.
 */
export function delegationEntries(allowed) {
  const remaining = [
    ...PERMANENT_DELEGATION.map((entry) => entry.path.join(" ")),
    ...TRANSITIONAL_DELEGATION.commands.map((entry) => entry.path.join(" ")),
  ];
  return { remaining, unexpected: remaining.filter((path) => !allowed.includes(path)) };
}

if (isMain(import.meta.url)) {
  const argv = process.argv.slice(2);
  if (argv.includes("--check-delegation-empty")) {
    // `--final` is the check after PR A's P9: nothing may remain.
    const { remaining, unexpected } = delegationEntries(
      argv.includes("--final") ? [] : REMOVED_BY_LEGACY_CUT_A,
    );
    process.stdout.write(`delegation entries left: ${remaining.join(", ") || "(none)"}\n`);
    for (const path of unexpected) {
      process.stdout.write(`  not removed by this PR: ${path}\n`);
    }
    process.exit(unexpected.length === 0 ? 0 : 1);
  }
}
