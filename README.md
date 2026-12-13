> [English](README.md) | [Español](README.es.md) | [简体中文](README.zh-CN.md)

<div align="center">

# navori

**Multi-agent harness and SDD scaffolder for Claude Code and other AI engines.**

[![npm](https://img.shields.io/npm/v/navori?color=8b5cf6)](https://www.npmjs.com/package/navori)
[![CI](https://github.com/UlisesCm/navori-harness/actions/workflows/ci.yml/badge.svg)](https://github.com/UlisesCm/navori-harness/actions/workflows/ci.yml)
[![node](https://img.shields.io/node/v/navori)](https://nodejs.org)
[![license](https://img.shields.io/npm/l/navori?color=8b5cf6)](./LICENSE)

</div>

`navori` brings your Claude Code setup—agents, skills, hooks, `CLAUDE.md`, and `AGENTS.md`—to any repository with a **single command**. It keeps that setup up to date without overwriting your local customizations or existing work.

```bash
npx navori init           # wizard con detección de stack
# o, sin preguntas — harness completo sin instalar nada externo:
npx navori init --recommended
# o, + proveedores externos (tgrep, acli) y política estricta:
npx navori init --full
```

`--recommended` runs the complete harness with software you already have (Engram is always active; `+gh` is enabled when the repository has a GitHub remote) and never installs anything. `--full` adds external providers (you must install their binaries; CodeGraph is opt-in), a strict policy (`posture`/`reviewRigor`/`testsForNewCode`), a required monorepo scan, and a required pre-commit hook.

> 📦 npm: [`navori`](https://www.npmjs.com/package/navori) · 📖 Full CLI reference: [`packages/cli/README.md`](./packages/cli/README.md)

---

## The problem

When you build a useful harness for an agent—specialized agents, skills, hooks, quality gates, and SDD conventions—that knowledge lives in `.claude/` and `CLAUDE.md` in **one** repository. Reusing it elsewhere means copy-pasting, and keeping copies in sync is manual work that decays over time.

`navori` makes that harness **versioned and reproducible**: a checked-in `navori.config.json` describes the repository, and the CLI rebuilds everything from it. Markers such as `<!-- navori:managed -->` separate CLI-managed content from your own edits.

## What it generates

From `navori init`:

- **`navori.config.json`** — the repository's source of truth: stack, preset, plugins, quality gate, and detected libraries.
- **`CLAUDE.md`** with versioned *managed blocks* that the CLI synchronizes while preserving anything you write outside them.
- **`.claude/`** with agents, skills, hooks, and `settings.json`—read-only by default, with guards for destructive commands.

## How it works

**Five cascading layers**—each refines the previous one, and the more specific setting wins:

```
Core  →  Preset  →  Workspace  →  Project config  →  Engine adapters
```

- **Core** — the universal baseline: agents, skills, hooks, and the SDD protocol.
- **Preset** — a stack-specific layer with neutral bases (`vite-react-ts`, `express`) and specialized variants on top (Next.js, NestJS, Express+Mongoose, Vite+Mantine, Astro, Medusa, background-worker…).
- **Library skills** — modular skills that work across presets and are injected through dependency detection. A repository gets `socketio`, `mongoose`, `redux-toolkit`, `formik`, `zod`, and similar skills when it has the matching dependency, regardless of its preset.
- **Workspace** — inheritable defaults for changes that span repositories.
- **Project config** — your overrides in `navori.config.json`.
- **Engine adapters** — Claude Code (`.claude/`) and Codex, frozen (`AGENTS.md`, `.agents/skills`, `.codex/agents`, hooks, and MCP), plus universal `AGENTS.md`, Cursor, and Copilot. Pi is opt-in (`.pi/` with an extension and agents, and skills in `.agents/skills`); its minimum version is 1.1.0 and its tested version is 1.4.0, and it requires Node.js >= 22.19. See [docs/pi.md](./docs/pi.md) for the matrix and limits.

Codex is **frozen**: the engine stays in the CLI as opt-in, unchanged and with no new features, and its parity of guarantees is no longer maintained. For Claude alongside Codex and other tools, use `["claude", "agents-md"]`; no additional `codexMode` setting is needed. The last parity mapping is in [`docs/native-overlap.md`](./docs/native-overlap.md).

- After `navori render --apply` with Codex, run `navori codex trust` to approve the hooks. Repeat when they change (for example, when enabling `masterPlan` or tgrep) and in every worktree; `navori doctor` reports missing trust by path.
- Codex >= 0.160.0 is required; `doctor` warns if the version is older.
- Hooks call the globally installed npm binary, so keep it up to date. `doctor` warns if it is older than the repository's version.
- The tgrep search guard blocks only when an index exists (`tgrep index`); without an index, searches pass through.

**Synchronization model** — managed blocks carry `hash`, `version`, and `source`. `sync` reports available updates and warns before replacing a block you edited by hand. It creates a backup before each write.

**Model profile by agent** — each agent is rendered with its own `model` and `effort`: `orchestrator` and `architect` use `opus`/`xhigh` for judgment and design; `implementer`, `reviewer`, `scout`, and `auditor` use `sonnet`/`medium` for synthesis; `scribe` uses `haiku`/`low` for mechanical work. Mechanical work does not cost as much as judgment-intensive work. Together with focused output and event-specific quality gates (only what applies, in parallel), this lowers the cost per session. See [`docs/recipes/model-tiering.md`](./docs/recipes/model-tiering.md).

## Planning by levels

`navori plan classify` measures task complexity (0–10) from repository signals (`project.criticalPaths`, a new dependency, schema migration, money/credentials/PII, and so on) and assigns a level:

| Level | What it means |
|---|---|
| 0 | Trivial — no workplan; direct exemption from the gate. |
| 1 | Standard — an `implementer`/`reviewer` workplan, with no prior design. |
| 2 | Requires design — first goes through `architect` (`opus`/`xhigh`), who delivers a `solution_<scope>.md` with at least three options and a recommendation. |
| 3 | Same as level 2, with broader scope (multiple repositories or a shared contract) — the same `architect` decides on the design before anyone writes code. |

With `harness.planTiers: true`, a `PreToolUse` hook (`navori plan gate`) denies dispatching a subagent without a valid workplan for its level. Two consecutive rejections raise the requirement to the next level (more artifacts, not just more attempts). If `navori` is not installed or has no `plan` subcommand, the hook has no verdict: in modes that show a prompt, it asks for confirmation instead of silently blocking. `navori plan classify --diff` runs the same classifier against the actual diff and warns when the work exceeds its declared level.

**Coexistence** — already have your own harness (orchestration/SDD)? `blocks.exclude` lets Navori coexist without overwriting your blocks: choose not to render `orquestacion` / `sdd` with `navori configure blocks`, and the rest of the harness stays the same.

## Commands

| Command | What it does |
|---|---|
| `init` | Bootstraps with stack detection and a wizard (or `--recommended` with no questions and no external installs, or `--full` to add external providers and a strict policy). |
| `refresh` | Redetects the repository, refreshes the config, and runs the full engine — *bring me up to date*. |
| `update` | Updates Navori from npm and runs `refresh` with the new binary (`--cli-only` stops after updating the CLI). |
| `render` | Generates native files for each configured engine (preview by default; `--apply` writes them). `--all` renders **every** repository in the global registry at once—the rollout after a Navori bump in one command. |
| `sync` | Refreshes all configured engines with conflict resolution and backups. |
| `add` / `remove` / `configure` | Enables a plugin / disables it and cleans up its blocks and scripts / adjusts a config section without re-init. `configure migrate` renames retired keys that prevent the config from loading (`--all` applies to the whole registry). |
| `doctor` / `status` | Audits config and drift, and reports external tool versions (informational; does not affect `--strict`) / quick snapshot. |
| `sync` (per file) | In addition to blocks, offers interactive per-file replacement for unmarked files (`--accept-new-files` accepts them all at once). |
| `spec <classify\|check>` | Classifies a spec as a PR or delivery PR (`classify`) and validates its `tasks.md` (`check`): milestones, criteria, coverage, and vertical deliveries. |
| `plan <sub>` | Planning by levels (`classify`, `render`, `update`, `check`, `gate`); see [Planning by levels](#planning-by-levels). |
| `gate <fast\|full>` | Runs the quality gate, writing full output to a log (`.navori/state/gate/`) and only a compact verdict to stdout. |
| `handoff <check>` | Validates the implementer's handoff before dispatching the next agent. |
| `codex trust` | Approves project hooks in `~/.codex/config.toml`. |
| `receipt <sign\|check\|gate\|review>` | Receipt for reviewed content before publishing; `gate` decides whether each milestone needs the scoped or full gate. |
| `tools notice` | Emits pending external-tool version notices for the startup hook (`--ack` marks them as delivered). |
| `master <sub>` | Master plan v2: a PLAN.md of slices the user accepts (`init`, `status`, `check --incoming --base`, `accept`/`reject`, `migrate`). The v1 stage subcommands (`mode`, `ux`, `advance`, `part`, `close`, `delivery-*`, `template`) are retired; `master migrate` moves an open v1 stage to the v2 plan. A verdict's `by: "user"` is plain text on the `navori/acceptance` branch, not a signature: the guarantee is the confirmation hook plus server-side protection of that branch. |
| `adopt` | Brings a harness file you wrote by hand under Navori management (wraps it, does not rewrite it). |
| `workspace` / `dominio` | Cross-repository config, plus the durable workspace knowledge base. |
| `preset` / `scan` / `backup` / `migrations` | Local presets, monorepos, restore, and migrations. |

→ Full command table, presets, and plugins: [`packages/cli/README.md`](./packages/cli/README.md).

## Migrating to 0.13

- Nothing to change in your repository. After `npm i -g navori@0.13`, `navori --version` must print `0.13.1`.
- From a global 0.12.x install, update with `npm i -g navori@latest`, not `navori update`: on macOS and Linux the 0.12.x `navori update` does not recognize a global install, so it re-renders the harness with the new release and leaves the CLI at 0.12.x. If that already happened, run `npm i -g navori@latest` and then `navori render --apply`. From 0.13.1 on, `navori update` updates a global install.
- The CLI is now a native binary for macOS (arm64, x64) and Linux (arm64, x64). npm installs it through an optional platform package (`navori-<os>-<cpu>`). On other platforms the package runs the frozen TypeScript CLI that ships inside it.
- With npm 12 or later, the package's postinstall is skipped unless `allow-scripts` covers `navori` (npm 11 only warns and still runs it). The three bins then stay Node launchers: navori still works, but every hook pays about 30 ms of extra Node startup, and `navori doctor` reports it. Fix A: `npm config set allow-scripts=navori --location=user` and reinstall, or `npm i -g navori --allow-scripts=navori`. Fix B: run `navori self-link` once. It copies the `navori-<os>-<cpu>` binary over the three bins (all or none); running it is the consent, so there is no prompt. It refuses, with the reason, under pnpm, in a development checkout, when `bin/` is read-only, or when a bin is a symlink or owned by another user. Hooks never run it. A later `npm i -g navori` restores the launchers, so run it again. `npm rebuild navori` does not run a blocked postinstall. With `node_modules` shared across operating systems, `self-link` links the binary of the OS that runs it.
- No command runs on the frozen TypeScript CLI where the binary is installed; you do not need to install anything else. `NAVORI_TS_CLI` is ignored: setting it prints a one-line warning. A case the binary does not model stops with exit 69 and a message that names the command and its cause and says `Nothing was written`; exit 72 means it may have written something.
- `navori doctor --json` is native and never delegates to the TS. Cases it does not model end in a JSON body and an exit code: an invalid config is refused (`config-invalid`, exit 1), a relative `CODEX_HOME` on a Codex repo whose registration is rendered is refused (`codex-home-relative`, exit 1), and a repo with a master plan registry, a plugin that declares hooks or a scan the port lacks stops with exit 69 and `{"ok":false,"error":"unmodeled","cause":"<id>"}`. `provenance` describes the running binary and carries no `host.node` or `host.bun`.
- The hooks that `crates/ported.json` marks `active` decide natively in Claude Code and Pi when the platform binary is installed; otherwise their rendered shell body runs, with the same verdicts. The other hooks keep running their shell body. A hook fails closed: an unmodeled case or a hook failure asks only in Claude Code's `default`, `acceptEdits` and `auto` permission modes; in `plan`, `bypassPermissions`, `dontAsk`, with no mode, or on another engine it blocks with exit 2 (exit 1 for advisory hooks).
- `render`, `sync` and `remove` refuse to write when a managed file has git conflict markers and name the files; `--force` does not bypass it (#1660).
- `claudePlugins` in `navori.config.json` declares Claude Code plugins, and `render` writes `enabledPlugins` into `.claude/settings.json` (#1747).

## Migrating to 0.12

- The `global` command, the launchd collector and `audit` were removed. An `audit` or `hooks.auditMode` key left in your config is ignored. `doctor --json` no longer emits `globalScope`.
- The `jscpd` and `semgrep` plugins were removed: `navori add jscpd|semgrep` reports that they are retired.
- The Pi floor rises to 1.1.0: Pi 0.87.x no longer provides `navori_subagent`. Minimum Node.js version: >= 22.12.
- `navori update` now updates the CLI (checks npm, confirms, installs, then runs `navori refresh`). The previous behavior is now `navori refresh`, with no alias: scripts that used `navori update` to resync the harness must switch to `navori refresh`.
- Migrate with `navori render --apply` (prunes retired assets managed by Navori), then run `navori doctor` (reports leftovers).

## Extend Navori in your repository

Navori installs a baseline; what makes it valuable in **your** repository is the knowledge only you have. There are four places to put it, ordered from least to most expensive. The least expensive often has the greatest impact because it puts your rule where the agent was already going to look.

| What you have | Where it goes |
|---|---|
| A repository-specific rule (your own pattern or data-layer convention) | The **user section** of the skill that already covers the topic. |
| Knowledge no installed skill covers | A **project-local skill** in `.claude/skills/<id>/SKILL.md` plus `project.localSkills`. |
| Stack knowledge reusable across repositories | A **local preset** (`navori preset init <id>`). |
| A wrapper for a binary or MCP server | A **plugin** (belongs in Navori, not your repository). |

`navori doctor` supports what you add and points out open opportunities: a declared id with no file, a skill that will activate once its `description` says when to use it, or a user section ready for your repository's rules.

→ The full guide—including four questions that make a proposal strong—is in [`docs/EXTENDING.md`](./docs/EXTENDING.md). The `SKILL.md` file contract (frontmatter, types, caps, triggers) is in [`docs/recipes/skill-authoring.md`](./docs/recipes/skill-authoring.md).

## Monorepo structure

```
navori-harness/
├─ crates/
│  ├─ navori-cli/     # the `navori-rust` binary (published as `navori`)
│  ├─ navori-core/    # render, config, manifest and embedded assets
│  ├─ navori-hooks/   # native hooks (source of their signed implementation)
│  ├─ ported.json     # what runs natively, and each hook's mode (shadow / active)
│  └─ ported-history.jsonl  # append-only port/activate history
├─ packaging/
│  ├─ npm/            # JS bins, launcher and postinstall of the `navori` package
│  └─ legacy.json     # pin of the frozen TS (`navori-legacy`)
├─ packages/
│  ├─ cli/            # the frozen TypeScript CLI (platforms without a binary)
│  ├─ core/           # @navori/core — managed assets (agents, skills, presets, hooks)
│  └─ plugins/        # acli · codegraph · engram · gh · tgrep
├─ apps/
│  └─ website/        # landing + docs (Astro, deploy a GitHub Pages)
└─ package.json      # workspaces + trustedDependencies (bun)
```

`@navori/core` and the plugins are **bundled at build time** (they are not published separately): a single `npm i -g navori` includes everything.

## Development

Local development and CI use Node 26.13.0 (pinned in `.nvmrc`) and bun 1.4.4; the published CLI keeps its declared minimum of Node >= 22.12, which CI smoke-tests against the built binary.

```bash
bun install
bun run build                 # build de todos los paquetes

bun check                     # quality gate completo (lo que corre el job checks de CI)
bun check:fast                # pasada rápida: deps, format, jscpd, ast-grep
bun hooks:install             # instala el pre-commit: check:fast (sin tests)

# probar el binario local sin publicar:
node packages/cli/dist/index.js init --cwd /ruta/a/un/repo

# CLI en Rust (toolchain fijado en rust-toolchain.toml)
cargo build --release -p navori-cli   # target/release/navori-rust
cargo test --workspace --locked
bun run rust:hooks-sync              # cabeceras firmadas de los hooks nativos + render
```

The Rust toolchain is pinned in `rust-toolchain.toml` (1.99.1, with the four release targets). After changing `crates/navori-hooks`, run `bun run rust:hooks-sync`: it rewrites the stale hashes in `crates/ported.json` and the native-hook headers, re-renders and runs `cargo install` (`--no-install` builds instead of installing); `bun run rust:hooks-sync --check` writes nothing and fails when something is stale.

**Quality gate**: run `bun check` from the repository root. It aliases `qualityGate.full` in `navori.config.json`, the **only place** where the gate is defined. The managed blocks in `CLAUDE.md` and the PR gate of the `publish` skill come from there. Do not copy it into another file: a second copy will drift.

→ How to contribute, what triggers mirror re-rendering, and the PR rules: [`CONTRIBUTING.md`](./CONTRIBUTING.md). What is and is not accepted: [`docs/DIRECTION.md`](./docs/DIRECTION.md) and [`docs/EXTENDING.md`](./docs/EXTENDING.md).

## Releases

Releases are manual and must follow **this order**. The flow is `dev` → `main`: tickets merge into `dev`, and `main` receives releases only from `dev`. Since 0.8.2, the commit in step 4 goes **through a PR**, not a direct push. The README used to document a direct release while warning in the same line that there would be no PR to review beforehand—in other words, CI would not validate the release tree until it had already landed.

1. Write the minor-version entry (a headline and 3–5 bullets, in Spanish and English) in `apps/website/src/content/releases.ts`. If the current CLI minor has no entry, the "release notes" block in `landing-inventory.test.ts` fails.
2. Bump the version in `packages/cli/package.json` **and** in `[workspace.package]` of `Cargo.toml`, then run `cargo update --workspace` (with `--locked` the build fails until the lock is updated). The binary answers the Cargo version, and the packages take it from there.
3. **Re-render the mirror; this is mandatory:**

```bash
   cargo build --release -p navori-cli && target/release/navori-rust render --apply
```

   Each managed block marker records the CLI version, so the bump in step 2 makes the rendered mirror for this **entire** repository stale. From 0.6.0 to 0.6.1, this affected **30 files** across `.claude/` and `CLAUDE.md`. Skipping this step tags an inconsistent tree and makes the first post-release CI on `main` fail (`bun run check:render`, #421). With a PR, this is caught before landing; that was the blind spot of the direct push.
4. Commit `chore(release): navori vX.Y.Z`, including the version bump **and** the re-render from step 3. Push it to `dev` and open a PR to `dev`, like any other ticket.
5. Before the `dev` → `main` PR, check `dev`'s tip in a throwaway clone under your home directory: `render --apply` reports no changes, `navori gate full` is green, and semgrep runs with CI's arguments. CI runs semgrep only on PRs and pushes to `main`, so PRs to `dev` never see its findings; in 0.12.4 they surfaced only on the PR to `main` (#1612, fixed in #1613).

```bash
   docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$PWD:/src" semgrep/semgrep \
     semgrep scan --config p/default --error --metrics=off \
     --baseline-commit "$(git merge-base HEAD origin/main)"
```

   Use a clone, not your working tree: baseline mode checks out the base and restores the files, which changes their mtimes (and, without `--user`, leaves them owned by root). Docker installed as a snap cannot mount `/tmp`.
6. Open a PR from `dev` → `main` with a **merge commit, not squash**. This keeps `dev` as an ancestor of `main`, so the next release does not bring rewritten history. After the merge, `dev` is behind the merge commit; fast-forward it to `main` so both branches match.
7. Tag `vX.Y.Z` — **automatic since 0.8.6**. `release-tag.yml` runs when `packages/cli/package.json` changes on `main` and creates and pushes an annotated tag on the HEAD of that push (the merge commit from step 6, which contains the `chore(release)` commit), if the tag does not already exist. It is idempotent, so rerunning it does nothing.

   This was automated because the step was skipped in **0.8.4 and 0.8.5**, and the second omission happened *after* the exact command had been written here. The damage is delayed and silent: `check-asset-commands.mjs` compares against the latest tag, so a release without a tag is checked against the previous one. It keeps saying "exists in v0.8.3" for a repository already on 0.8.4, and nothing fails.

   If you need to do it manually: `git tag -a vX.Y.Z <HEAD of main after step 6> && git push origin vX.Y.Z`. Tags for releases before the `dev` → `main` flow point directly to the `chore(release)` commit, as `v0.8.2` → `285fa51` and `v0.8.3` → `6f32a00`.
8. On `main` after the merge, publish from the artifacts of the `rust-release.yml` run on the release commit (`navori-<platform>`, `navori-legacy`, `npm-packages`), not from `packages/cli` (`npm login` first). Every package goes out with `--tag next`, so `npm i -g navori` gets nothing half-published; `latest` moves only at the end, in this order:
   1. `node scripts/js/dist-assemble.mjs check-pin` prints `packaging/legacy.json is complete`.
   2. `navori-legacy`: rebuild it with `node scripts/js/dist-assemble.mjs legacy --from-pin --out <dir>` (it fails if the integrity differs from the pin) and publish it. `npm view navori-legacy@X.Y.Z dist.integrity` must equal the pin's `integrity`.
   3. The four platform packages (`navori-darwin-arm64`, `navori-darwin-x64`, `navori-linux-arm64`, `navori-linux-x64`) from `npm-packages/`.
   4. `npm view <package>@X.Y.Z version` for those five. If one is missing, do not publish `navori`.
   5. `navori`: `dist-assemble.mjs --out <dir> --pack` with one `--binary <platform>=<path>` per platform downloads `navori-legacy` from npm and verifies it against the pin; publish the tarball.
   6. Smoke test in a temporary directory: `npm i navori@next`; `npx navori --version` prints `X.Y.Z`, `npx navori doctor --json` answers from the native binary, and `scripts/js/dist-legacy-smoke.mjs` passes with the installed binary and the legacy tarball from the registry.
   7. `npm dist-tag add <package>@X.Y.Z latest` in the same order (legacy, platform packages, `navori` last), then `npm view navori version`.

   Never `npm unpublish`. If something fails before step 7, fix it and publish the next patch. After step 7, `npm dist-tag add navori@<previous> latest` sends users back and `npm deprecate` marks the broken version. npm does not allow republishing a version: `navori` pins the exact version of its platform packages and of the legacy, so a broken one means publishing the next version of the whole set.

   `packaging/legacy.json` pins the frozen TypeScript CLI (`navori-legacy`) that the package runs on platforms without a binary. It is built with `dist-assemble.mjs legacy ... --write-pin` before the cutover and published first in step 8; the assembly verifies its `integrity`. Change it only with an explicit decision.

The website footer prints the version by importing the CLI's `package.json` (`apps/website/src/components/Footer.astro`), and `deploy-website.yml` watches that file in its `paths` filter, so the version bump in step 2 redeploys the site. **If the site displays an old version, check that filter first**: until 0.8.4 it did not include the CLI manifest, and the site fell two releases behind, showing `v0.8.2` while 0.8.4 was already on npm.

## Credits and inspiration

Navori did not emerge in a vacuum. These projects inspired it; credit for each belongs to its creators:

| Project | What it contributed |
|---|---|
| [gentle-ai](https://github.com/Gentleman-Programming/gentle-ai) | The project closest to Navori: an ecosystem configurator with SDD, persistent memory, and organic routing by task complexity. |
| [gstack](https://github.com/garrytan/gstack) | Role-based skills that chain together; host auto-detection with a config per host; cross-model review. |
| [harness-sdd](https://github.com/betta-tech/harness-sdd) | EARS notation, required requirement↔test traceability, and the filesystem as the spec's state machine. |
| [ejemplo-harness-subagentes](https://github.com/betta-tech/ejemplo-harness-subagentes) | The Leader/Implementer/Reviewer pattern and anti-broken-telephone principle: state on disk, references in chat. |
| [superpowers](https://github.com/obra/superpowers) | Subagent-driven development: a fresh agent per task and specs "for an enthusiastic junior." |
| [ponytail](https://github.com/DietrichGebert/ponytail) | The anti-overengineering decision ladder—"weak on the solution, never on the reading." |
| [codegraph](https://github.com/colbymchenry/codegraph) | Precise context through a pre-indexed graph instead of grep/read loops. Available by opt-in with `navori add codegraph`; not enabled by default with `init --full`. An active Navori plugin, it was briefly retired on 2026-09-15 and reintroduced on 2026-09-16 (#838) alongside `tgrep`—see the [record](./docs/research/tgrep-como-funcionaba.md). |
| [graphify](https://github.com/Graphify-Labs/graphify) | A deterministic knowledge graph (code + docs) committed to the repository, like managed assets. |
| [caveman](https://github.com/JuliusBrussee/caveman) | Token efficiency as a cross-cutting skill: concise writing without losing technical accuracy. |
| [Goose](https://goose-docs.ai/) | Portable YAML recipes for sharing workflows across a team and CI/CD. |
| [Pi](https://pi.dev/) | "Primitives, not features": on-demand skills and extensibility over baked-in workflows. |

→ Project notes, with verified details and nuances: [`docs/inspiration.md`](./docs/inspiration.md).

## License

[MIT](./LICENSE)
