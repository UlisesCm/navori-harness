> [English](DIRECTION.md) | [Español](DIRECTION.es.md) | [简体中文](DIRECTION.zh-CN.md)

# DIRECTION — Navori Source of Truth

> **Read this BEFORE proposing or building anything in Navori** (human or AI agent).
> It sets the project's direction: what it is, where it is going, and what it should and should not do.
> An idea that conflicts with an invariant here needs to go through "What requires discussion"
> before implementation. Formal decisions live in `specs/`; this document summarizes and links
> to them without duplicating them.

## What is navori

navori is an npm package whose CLI (`navori`) reproduces a **multi-agent harness + SDD** in any
repository. It supports multiple engines: Claude Code, native Codex (implemented in Spec 0004),
Pi (opt-in; verified controls are documented in [`docs/pi.md`](./pi.md)), AGENTS.md, Cursor, and
Copilot. The engine adapters share a rendering pipeline but do not promise identical feature sets. Navori
rebuilds each engine's resources **idempotently** from the single source of truth
(`navori.config.json`) without overwriting the user's manual work. The project is an MVP in
internal production (rolled out to 15 Bonum repositories), in a Bun workspace monorepo with `@navori/cli`,
`@navori/core`, and `apps/website`.

## North Star

**Every repository should enter an AI session with guardrails, orchestration doctrine,
memory, and quality already in place—reproducibly and without degrading the user's work.**
Navori generates the harness; it does not run agent tools. Instead, it specifies which tools
and doctrine to use through skills, permissions, and protocols materialized as managed assets.

Navori is **tool-for-self first**: each feature should help Ulises and Bonum work better,
not simply popularize the product. The MVP already covers the real workflow; the next priority
is to **harden what exists** rather than add new surface area.

## Harness status

The ephemeral state of execution is local to the checkout and neutral to the engine: handoffs in
`.navori/state/handoffs/` and hook stamps in `.navori/state/hooks/`. It is not versioned.
By contrast, `progress/current.md`, `progress/history.md` and `.navori/presets/` remain
versionable project knowledge. This separation introduces no hidden persistent configuration:
`navori.config.json` remains the harness's source of truth.

## Goals

- **Reproducibility**: `render` rebuilds the entire harness from `navori.config.json`. Zero
  hidden state; the checked-in config is the only source of truth.
- **Hybrid, non-destructive model**: managed content is synchronized; user-authored content is
  left untouched. The defining capability is regenerating the harness without destroying manual work.
- **Multi-engine with a single pipeline**: adding a provider should require roughly one
  declarative table, not a new rendering implementation (shared spine, Specs 0007/0008).
- **Quality that lasts**: the CLI and generated assets should behave predictably, backed by a
  strict quality gate.
- **Token efficiency**: the rendered harness is loaded in every session, so reducing its
  always-on footprint compounds over time (Specs 0005/0006).
- **Workspace-level foundation**: add durable knowledge shared across a workspace (Domain,
  Spec 0011) without replacing repository-specific configuration.

## Non-goals

Explicitly **out of scope** unless a strong new reason changes it:

- **Product promotion, branding, marketing, monetization, product localization.**
  Public documentation and website localization are an approved exception; CLI localization
  remains out of scope. Navori is a tool for its own team, not a market product (Spec 0003).
- **Formalized public plugin ecosystem.** Plugins are internal bundles, not a
  marketplace.
- **Selective-installation architecture** modeled on other tools.
- **Large new features while existing functionality still needs hardening.** Priority:
  quality > tokens > speed, in that order.
- **LSP / Serena (Rung 3 of the search ladder).** Discarded due to fixed overhead (~3k
  tok/session + language server); the ladder is cut in Rung 2/ast-grep (Spec 0005).
  CodeGraph (Spec 0009) was added as a low-cost local AST index, not as an LSP. It was removed from the engine
  on 2026-09-15 together with `tgrep` (Spec 0017) — **partial and temporary** withdrawal: the announcement
  was to reimplement them from scratch with an integration that made them work with each other, and
# 838 (2026-09-16) closed that cycle.

Today both are opt-in plugins again, with routing
  *Code discovery* choosing between structural (CodeGraph) and textual (tgrep/native) discovery
  by the type of question, not by prose doctrine. What was measured before reimplementation
  —codegraph with correct wiring and zero calls; tgrep at 7.4% by doctrine and 40.7% with
  mechanical guard—remains as history of the previous design in
  [`docs/research/tgrep-como-funcionaba.md`](research/tgrep-como-funcionaba.md); the rejection
  LSP/Serena is not re-litigated for this.
- **Have Navori execute agent tools.** Navori generates the harness (skills, allowlists,
  plugins, and protocols); the agent runs grep, ast-grep, tests, and other tools.
- **"Voice of Navori" / app-builder / review 4R** — parked (Spec 0010, superseded by 0046).
- **Doctrine floor per machine in `~/.claude`** (global layer, Spec 0010). It was not adopted: it cost
  ~5.5-6k LOC and retired with Spec 0046; sessions outside a repo with Navori are left without
  harness on purpose.

## Rust migration (after the 0.13 cutover)

From the 0.13 cutover on, `dev` builds the CLI as the Rust binary (`crates/navori-cli`), and 0.13.0
is the first release that ships it
([spec 0057](../specs/0057-migracion-rust/requirements.md),
[spec 0062](../specs/0062-rust-activacion-corte/requirements.md)). The earlier non-goal "Rust control
plane" no longer applies. These rules hold after the cutover:

- **The TS in `packages/cli/src` is frozen.** The TS CLI entry, the dist build and the Pi generator are deleted. No product module remains: the asset suites read the assets through test helpers (`packages/cli/src/__tests__/helpers`) and repo tooling (`scripts/js`, `packages/cli/scripts`) (#2183). The Pi extension's single source is `crates/navori-core/assets/pi/extension.ts.in`. navori ends without TypeScript except that source (decided 2026-12-02); each deletion declares the tests it retires under `retired` in `scripts/js/test-preservation.config.json`.
- **The TS oracle survives the deletion of dev TS.** It compares Rust against the TS of the pin in
  `packaging/legacy.json`, with the current assets, `crates/ported.json` and word ceilings (`doc_budget.rs`) overlaid. Every post-pin
  divergence is declared in `scripts/js/rust-oracle/divergences.json`, citing the PR that introduced
  it, with a Rust test or golden that covers it; the independent reviewer validates each entry. A
  stale or changed entry fails CI. The last legal pin is the parent of the first TS-deletion merge.
  The only change to the pin's code is the declared patch (`scripts/js/rust-oracle/frozen-ts.patch`
  and `frozen-ts-patch.json`), for a retirement decided after the pin that every case would
  otherwise show (`audit`, decided 2026-12-02). It names a closed list of files under
  `packages/cli/src`, a reason and its origin; it expires when the pin moves, a patch that does not
  apply fails the preparation, and its hash rebuilds the reference. The reference commit in
  `packaging/legacy.json` is used only by the oracle.
- **npm ships only what `scripts/js/dist-assemble.mjs` assembles:** `navori` and the six `navori-<os>-<cpu>` platform packages (Windows in beta since 0.13.4, as `@buleex/navori-win32-<cpu>`), with no TypeScript. Platforms without a binary get an error from the launcher: pin `navori@0.13.1` exactly. `packaging/legacy.json` is `{ commit, purpose }`, the oracle's reference commit only; the owner keeps the tag `oracle-ref/0.13.1` on it. `packages/cli` is private: it is the source of the version (`STAMP_VERSION`, the release tag), not a package.
- **`crates/ported.json` decides what runs natively,** and `crates/ported-history.jsonl` records
  every port and activation. The history is append-only (`scripts/js/rust-manifest-check.mjs`).
- **A change to `crates/ported.json` no longer forces a release because of the legacy,** since navori-legacy is no longer shipped (spec 0062 D53, D54).

**Decision (2026-12-11):** 0.13.2 ships without `navori-legacy`. On platforms without a native binary the launcher errors: use WSL2 on Windows, or pin `navori@0.13.1` exactly. 0.13.1 is the last release that ships the TypeScript CLI.

## Design principles and invariants (do not revisit without a new reason)

1. **5 cascading layers** — Core → Preset → Workspace → Project config (`navori.config.json` +
   plugins opt-in) → Engine adapters. Each layer builds on the previous one. *Why*: separate
   a universal baseline from stack-, organization-, repository-, and engine-specific
   configuration without duplication.
2. **Multi-engine from day one** — the core is engine-agnostic even when only some engines
   are rendered. *Why*: adding a provider should not require rewriting the pipeline.
   Engines may build on the `agents-md` base layer: `AGENTS.md` carries the doctrine every
   engine shares, and each engine adds only what is its own (Spec 0064).
3. **Source of truth = checked-in `navori.config.json`** — `render` rebuilds from this file.
   *Why*: complete reproducibility without hidden state. Every rendered engine is listed in
   `engines`, including `agents-md`; the only implicit engine is the existing fallback to `claude`
   when no value in `engines` is valid. `engines` alone decides the shape: with `agents-md`,
   `CLAUDE.md` imports `AGENTS.md`; without it, or with `codex`, the previous shape stays and render
   warns (Spec 0064).
4. **Hybrid sync model with markers** — `<!-- navori:managed ... -->` syncs;
   Everything outside the markers belongs to the user and remains untouched. `hash` detects
   content drift; `version` records the Navori version that last changed the block's content
   (not the version that rendered it). Re-rendering unchanged content with a newer CLI therefore
   does not touch the file.
   `harnessVersion` in `navori.config.json` is the repo-level record of the latest version that
   applied a real change and supports anti-rollback (#1262). *Why*: regenerate idempotently
   without overwriting manual work or adding noise to the diff.
   When a block moves to another file, it leaves the old one only if it is intact; a
   hand-edited block stays where it is (`retired-kept`), and render and doctor report it without
   turning green. Without `pi`, `AGENTS.md` omits that id: the only output that depends on another
   file rather than on the config. A moved block leaves an empty marker so an older CLI does not
   reinject it, and doctor reports a block duplicated in `AGENTS.md` and `CLAUDE.md` (Spec 0064).
5. **Render preview by default** — `render` does not write to disk; `--apply` writes atomically
   (with fsync) after creating a backup. *Why*: never surprise the user with changes on disk.
6. **Plugins as bundles** — each plugin comes with optional pieces (settings fragment,
   claude-md block, skill, hook, doctor check) and is declared within the Project config layer.
   *Why*: cohesive opt-in additions without introducing another layer.
7. **A single render pipeline (shared spine)** — inventory resolution, placement, backup,
   writes, and pruning happen once; engines are declarative tables on that shared pipeline
   (Specs 0007/0008). *Why*: a pipeline fix reaches every engine and prevents silent divergence.
8. **Zero footprint without opt-in** — the Domain is **additive**: it steps aside when a
   repository has its own Navori config and never degrades what that repository already has.
   *Why*: a workspace-level foundation must not disrupt existing repositories.
9. **Navori generates; it does not execute** — the harness teaches agents which tools to use.
   A human decision for each publication remains the rule above the project's delivery level.
   `autonomy.delivery` ([Spec 0076](../specs/0076-una-parada/spec.md)) sets how far the main
   session of Claude Code delivers without asking: `commit`, `pr` (the default, also without the
   key) or `merge`. With `pr` it commits, pushes the work branch and opens a draft PR into
   `prTarget` of its own repository once `qualityGate.fast` is green for those bytes; it marks the
   PR ready only when CI has no red outside `knownReds` and an independent background review has
   no open high or critical finding. A PR into another base or repository, a PR born ready
   without a full green, a subagent and every merge still ask. `merge` requires
   `autonomy.mode: "orchestrated"` with valid consent, and the director merges as below.
   A project may opt into
   `autonomy.mode: "routine"`, designed for the Pi extension in [Spec 0065](../specs/0065-autonomia/spec.md) and not
   shipped yet: today it is validated and grants nothing beyond `off`. As designed, with the
   user's standing consent, the Pi extension will answer the confirmation itself for four operations in
   the project's own repository (opening a PR into a declared integration branch, commenting,
   reviewing without approving, creating an issue), only in the interactive session, only with a
   body file it read, and recording the session before the command runs. Consent lapses when the
   policy, the installed Pi harness, the host's Pi extensions or the navori version change.
   Merging and every other publication keep the per-operation decision; with the key present,
   publishing packages, releases, tags, administrator merges and writes to `main` are blocked.
   The project sets its level per project, in `autonomy.mode` of its own `navori.config.json`:
   `off` (the default: no director and no autonomous merge), `routine` or `orchestrated`. The user gives consent once
   with `navori autonomy consent`, only from an interactive terminal and only in the main checkout.
   The consent is stored outside the tree and asked once per repo and per navori version. It is bound
   to the git common directory, the origin remote, the main checkout and the navori version, and it
   records the consented policy as values: the level, the integration branches, the director's flight
   rules and the text of the owner floor rules, and the `knownReds` read from the integration branches.
   A checkout is granted only what fits inside that consent: a level above the consented one, wider
   integration branches, wider director rules or `knownReds` (a new entry or a later expiry), or another
   navori version need new consent. Changes that do not widen do not. A checkout that widens grants
   nothing for itself and does not delete the shared consent. Lowering the level applies at once and,
   in the director checkout, deletes the consent; `navori autonomy revoke` deletes it explicitly.
   Accepted risk: any build carrying the same version (a dev or branch build, `NAVORI_RUST_BIN`)
   inherits the consent, because it binds the version and not the bytes. The flight rules live in `.navori/flight-rules.json`; each
   rule carries a dated origin and a class: (a) for the director or (c) for the repository owner. The class (c)
   floor (`main`, `npm`, `tags`, `releases`, `accept-spec`, `change-invariant`, `level2-design`,
   `escalation-reset`, `irreversible-or-scope`) cannot be removed or downgraded. Editing the flight
   rules or the project config always asks. With `autonomy.mode: "orchestrated"` and valid consent, `navori merge <pr> --feature <slug>` is the only autonomous merge: it re-reads the base (an integration branch), requires the PR head to be the reviewed commit in a clean linked worktree, a sealed APPROVED review and a receipt that covers the delivery, a PR that touches neither the flight rules nor the autonomy key, and every red check in the base's `knownReds`; then it runs `gh pr merge --match-head-commit`. Only the director (the main checkout recorded at consent, with a live session lease) runs it, and every other merge form still asks. The review seal proves integrity, not independence, so every autonomous merge also needs the director's second review, logged with `navori director log --rule second-review`. With `autonomy.delivery: "merge"` and no other `director` session open, the session that wrote the PR may take the role and merge it under the same conditions; the owner accepts that its author also picks the fresh second reviewer (decided 2026-12-29). Nothing in E3 takes the director lease: merge and log only renew it. In E4, `navori director status` or `navori director verify` takes it (`lease:` in the status output). With `autonomy.mode: orchestrated` the director is a session role, not an agent: the main checkout, named `director`, holding that lease. Work sessions report when they finish, get blocked or wait. The channel is the engine's own: on Claude Code, cross-session messages (`ListAgents`, `SendMessage`) and `notify_when_idle`; on Pi, files under `<director checkout>/.navori/state/director/{inbox,outbox}/`, written by `navori director report` and read by `navori director inbox` (pull only: an idle Pi session is not woken). The director verifies every report against GitHub and git (`navori director verify`) and never trusts it. Class (c) decisions go to the owner queue (`navori director queue`), and only the owner resolves them, in a terminal (`queue resolve`, `release`). The effect exists only on Claude Code and Pi; every other engine receives the doctrine (the `autonomia` block and the `director` skill, rendered only with `orchestrated`). The `autonomy-guard` hook is active: the native form decides on eligible hosts and the shell form elsewhere.
   This is a seatbelt against skipping a step by accident, not a boundary: the agent runs as the
   same user and can forge a marker or publish through a script; a process that forges `HOME`,
   `GIT_DIR` or `GIT_COMMON_DIR` can read another consent store or another repository. Rulesets
   and credentials remain the boundary. Navori may run the
   `qualityGate.fast` of **another** repository only when the user registered it with
   `navori workspace link`, the chain is flat (`isSafeGateChain`), and it runs without a shell
   (`navori gate foreign`); otherwise the commit only warns (#1097). *Why*: keep the CLI simple and
   the harness portable.
10. **Self-hosting** — this repository and all non-Bonum repositories commit the harness
    (`.claude/`, `CLAUDE.md`, and `navori.config.json`): Navori uses its own tooling. Repositories
    under `/bonum` ignore the local harness by convention.
11. **A cached gate is a time-saving shortcut, never review evidence** — a cached green only avoids
    rerunning the gate on the same bytes; it does not replace verification by the `reviewer` in a
    fresh context. *Why*: treating a cache hit as approval saves minutes at the expense of quality,
    which has higher priority.

## PR and verification unit

The functional delivery is the unit of a PR; the milestone is the unit of verification and
commit. A small spec fits in one PR. A larger spec is split into up to
`sdd.deliveries.maxPrsPerSpec` PRs according to `sdd.deliveries`. Run the full gate once per PR
against the exact contents to be published. By default no integration branch exists; branches
exist only when declared in `autonomy.integrationBranches` (never `main`). Each delivery merges
into `prTarget` in its own PR; merging in order is recommended, not required. Master plans follow the same rules. Details and evidence: [`docs/research/distribucion-entregas-agentes.md`](research/distribucion-entregas-agentes.md).

## Admission criterion by surface

Before adding a new surface (plugin, MCP server, managed block or skill), the
admission order by mechanism is: always-on rules → on-demand skill → MCP → local CLI → direct
API. Prefer the smallest runtime surface, lowest token overhead, and fewest moving parts. This
is a different axis from [`docs/EXTENDING.md`](./EXTENDING.md), which orders where repository
knowledge belongs by ownership: user section → project-local skill → local preset → plugin →
core. On that axis, the always-on core block is the most expensive, last step. The axes are
independent: one selects the mechanism; the other selects where the knowledge lives.

Claude first, native first: use a driver only when the host no longer provides that capability.
The typed inventory, not prose, determines that decision. The generated table is in
[`native-overlap.md`](./native-overlap.md).

An MCP server earns a place only if it meets **both** conditions: (1) **universal**—it applies
to virtually every session, not just a niche case; and (2) **MCP is better than a skill-wrapped
CLI or API**—the job needs a capability only MCP provides, such as interactive session state,
streaming, an authentication handshake, or structured browsing. Stateless request/response work
belongs in a skill, not a server.

Other harnesses (ECC) justify this rule by saying that each default connector loads roughly 30
tool schemas into every session. That cost claim is outdated for Claude Code: the
[official context-window documentation](https://code.claude.com/docs/en/context-window) says
MCP tool schemas are **deferred by default** and loaded on demand through tool search; only the
tool-name list is always loaded. Navori's criterion is architectural (stateless work belongs in
a skill, with fewer moving parts), not ECC's token-cost argument.

`packages/core/core-assets/` does not declare any `mcpServers` today — zero connectors
default. This rule is a criterion for what is to come, not an audit of what already exists.

**Withdrawn** (surface, verdict, and replacement, so a decision is not repeated without its
evidence): none today. `tgrep` and `codegraph` passed through this table between 2026-09-15 and
#838 (2026-09-16). The earlier measurements and why they do not count as a low-value rejection
are documented in [`docs/research/tgrep-como-funcionaba.md`](./research/tgrep-como-funcionaba.md).

## Agent admission criteria

An agent (from the core or from a preset) is admissible **only if it guarantees at least one**
of these three things. If it does not guarantee any, it is **expendable** and is proposed for withdrawal
([Spec 0031](../specs/0031-admision-de-agentes/requirements.md)).

- **Quality:** a result that is verifiably better than the main thread could produce—for
  example, independent verification in a fresh context, a model tier the orchestrator cannot
  assign to itself, or specialized context the main thread should not load.
- **Speed:** less total time for parallel fan-out over independent work.
- **Tokens:** **net** savings after cold-start cost (about 25k tokens at the `cache_creation`
  price, measured in Spec 0027). For example, keep bulky output out of the main context when it
  will not be read there, or delegate mechanical work to a cheaper tier.

Application rules:

- **The priority order applies across all axes:** a lower-priority gain cannot come at the
  expense of a higher-priority goal (quality > tokens > speed). For example, faster parallel
  implementation does not justify lower quality.
- **Every proposal states** its guarantee, the signal used to measure it, its startup cost
  relative to its output, and a dated retirement criterion (for example, no invocations for N
  days → `RETIRED_AGENTS`).
- **A new agent is turned off by default** until its signal supports it. Exception: `architect`
  (spec 0032 R35) — the user decided to always enable it, without a flag, because the level that activates it
  (2/3) is decided by `navori plan classify`, not the model, so the cost is limited without
  need for a separate switch.
- **Expanding the work of an existing agent** goes through the same testing before being deployed,
  with the cold start of each delegation counted in the token axis.

The local skill `author-agent` in this repo applies the criteria when proposing or reviewing an agent.

## What requires discussion before switching

These decisions have already been made and should not be revisited without a new reason. Changing
one requires a **new spec or an amendment to the current spec**, not a standalone PR:

- Any of the 10 invariants above.
- The list of Non-goals (reconsidering branding, a plugin marketplace, LSP, and similar items
  requires a documented reason that the context has changed).
- The order of priority of goals: **quality > tokens > speed**.
- The admission criteria for agents (Spec 0031).
- The lean scope of the Domain (Spec 0011; 0010 superseded by 0046): expansion into "voice",
  app-builder, or review 4R is deliberately parked.
- The form of the managed assets (markers, `hash`/`version`, managed zone vs user zone):
  breaking this contract breaks `sync` on all already installed repos.

Rule of thumb: if your idea contradicts an invariant or reopens a Non-goal, **open/edit first
a spec** on `specs/` and get it approved; only then is it implemented.

## How to contribute within the constraints (humans and agents)

1. **Read this document first**, then `docs/architecture.md` (how rendering and the layers
   work), and the spec or specs for the area you plan to change (`specs/000X-*.md`).

   Before writing, **identify the layer where the change has the greatest effect** by reading
   [`docs/EXTENDING.md`](./EXTENDING.md). Its five destinations run from least to most
   expensive; the least expensive is often the most effective. Adding a rule to an existing
   skill gets it in front of the agent sooner and carries the right authority. The guide also
   gives four questions that make a proposal stronger.
2. **Formal decisions belong in `specs/`.** Do not introduce new direction through a PR. If a
   change needs an architectural decision, document it in a spec. Respect the status in the
   header (`proposed`, `planning only — NO implementar`, or `EJECUTADA`) **and verify it against
   the code**, the more current source (see "References").
3. **Quality gate (required before closing changes in `packages/cli`)** — `pnpm check` from
   the root of monorepo. This is what validates the CI job `quality`, or the PR fails.

   The gate is defined in **one place**: `qualityGate.full` in `navori.config.json`. `pnpm check`
   is its alias, and the managed blocks in `CLAUDE.md` are generated from that configuration.
   This document deliberately does not repeat the command list: a second copy can drift out of
   sync, as happened once before (#508).

   Details not apparent from the command—the mirror re-render triggers, golden snapshots, and
   what qualifies as a documentation-only change—are in `CONTRIBUTING.md`.
4. **Commits**: use Conventional Commits, write them in neutral Spanish, and keep each commit atomic.
5. **Branches and PRs**: start each ticket on a new branch based on `dev` and open a PR to `dev`.
   Only release PRs from `dev` go to `main`, using a merge commit (`branchBase`/`prTarget` in
   `navori.config.json`). Never commit a `/bonum` repository's local harness.
6. **Memory (engram)**: `mem_search` at the beginning if the message references navori; `mem_save`
   proactive following a design decision; `mem_session_summary` before closing.

## Convention: self-sufficient rule with typed binding (issue #816)

Write the obligation in the rule itself and link its rationale to a single owner instead of
repeating it inline. This convention comes from the dsh pattern
([source](research/deepseek-harness-lessons.md#32--el-patrón-canónico)):

```
- **<obligación>**: <condición o excepción, si hace falta> (`[<ancla>](<ruta>)`).
```
The anchor vocabulary is limited to four terms, each pointing to a different kind of owner
Navori already has; it does not create a new destination:

| Anchor | Owner of the other side |
|---|---|
| `[rule]` | the formal spec in `specs/` that governs the behavior |
| `[why]` | the invariant or section in `docs/DIRECTION.md`, `docs/architecture.md`, or `docs/research/` that explains the full trade-off |
| `[decision]` | the GitHub issue or PR recording the decision, when no spec or document exists yet |
| `[scope]` | the skill or section of `CLAUDE.md` that defines where the rule applies and where it does not |

Pattern rules:

- **One owner per rule.** If the rationale already lives in `docs/DIRECTION.md` or a spec, the
  rule links to that source instead of repeating it. Duplication is the drift this pattern is
  designed to prevent.
- **No header fragments between files.** Today there is no gate that verifies anchors `#slug`
  (see the finding in [`deepseek-harness-lessons.md`§3.3](research/deepseek-harness-lessons.md#33--qué-significa-para-navori)). A file-level link
  is checked with `test -f` and remains valid if the destination heading changes. A fragment
  within the **same** file, such as one in this section, is different: Markdown resolves it
  without relying on another renderer's slug-generation rules.
- **Before applying this pattern to managed blocks, add `verify-md-links`** — this is already
  identified as a prerequisite in the cited `§3.3`. Until that gate exists, apply the pattern
  selectively at low-risk points rather than broadly.

## References

- `docs/architecture.md` — how the render works, the 5 layers and the managed blocks.
- `docs/EXTENDING.md` — which layer is the best home for a proposed addition (user section / project-local skill / local preset / plugin / core), and the four questions that strengthen a proposal.
- `docs/recipes/skill-authoring.md` — the contract for a `SKILL.md`: frontmatter, types, caps and
  triggers.
- `specs/` — formal architectural decisions. The current set covers 0001–0021 plus
  `gitignore-harness`: 0001 workspace rendering,
  0002 engine Claude, 0003 v0.2 quality/tokens, 0004 engine Codex, 0005 efficient reading, 0006
  context reduction, 0007/0008 unified render-plan, 0009 codegraph, 0010 (superseeded by 0046),
  0011 Domain, 0012 solutioning layer, 0013 redefinition of `audit`, 0014 foreign harness, 0015
  orchestration outside of always-on, 0016 permission mode parity, 0017 tgrep search layer
  (retired 2026-09-15, reintroduced by #838 on 2026-09-16 with new integration — its banner and
  0009 remain as minutes of the design of that first round, not of the current code; detail in
  `docs/research/tgrep-como-funcionaba.md`),
  0018 harness by workspace, 0019 orchestration that fits at boot, 0020 delegation by
  native mechanism, 0021 OTel events as third source.

  **How to read them accurately.** Each spec header records the intent at the time it was written;
  the code shows what was ultimately implemented. Some specs were written before implementation
  and retain their original status: 0001 and 0002 still say `proposed` even though their content
  is in production. Eleven specs still have no `Status` field. Reading a spec alongside the code
  quickly reveals the current state. Undecided work is clearly marked `planning only — NO
  implementar hasta aprobación`, as in 0005 and 0006. Normalizing these legacy headers remains a
  worthwhile improvement because new readers see them first.
- `docs/audit-2026-07.md` — audit of the generated harness and the CLI.
- `CLAUDE.md` (root) — live repo instructions (sections "What is this project",
  "Decisions already made", "Quality gate").
## CodeGraph remains opt-in for new installations

The Spec 0039 T31 measurement concluded `quitar-del-default`: CodeGraph did not meet the
pre-registered threshold for the measured Claude discovery workload. Therefore, `navori init --full`
no longer enables it by default, though it remains available by explicit opt-in. Existing
configurations are unchanged, and `navori doctor` reports the policy. This result does not
establish savings across other repositories, engines, or subagent payloads. Evidence and limits:
[`codegraph-costo-neto.md`](./research/codegraph-costo-neto.md).
