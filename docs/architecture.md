> [English](architecture.md) | [Español](architecture.es.md) | [简体中文](architecture.zh-CN.md)

# navori architecture — how it works (v0.13.0)

> Navigable diagrams: on GitHub, **click nodes** to jump to the source file. navori rebuilds
> engine-specific resources idempotently from a single source of truth (`navori.config.json`),
> without overwriting your manual work.

## CLI runtime (0.13): Rust binary and frozen TypeScript

- **The CLI is `navori-rust`** ([crates/navori-cli](../crates/navori-cli)), published as the
  `navori` npm package. Its postinstall puts the platform binary (`navori-<os>-<cpu>`, or `@buleex/navori-win32-<cpu>` on Windows) in place of the
  `navori`, `navori-native-hook` and `navori-rust` bins when it answers `--version` with the package
  version ([packaging/npm/lib/install.js](../packaging/npm/lib/install.js)); otherwise the JS bins
  stay and launch it through Node.
- **The frozen TypeScript CLI** (its commit pinned in
  [packaging/legacy.json](../packaging/legacy.json)) no longer ships: it is the oracle's reference
  and supports the artifact suites. No command delegates to it:
  `PERMANENT_DELEGATION` and `TRANSITIONAL_DELEGATION` in
  [scripts/js/rust-areas.mjs](../scripts/js/rust-areas.mjs) are empty. The commands retired by the port are answered by
  [crates/navori-cli/src/retired.rs](../crates/navori-cli/src/retired.rs), and their oracle cases sit in
  `retiredOracleCases` of [scripts/js/test-preservation.config.json](../scripts/js/test-preservation.config.json).
  `NAVORI_TS_CLI` is ignored silently.
- **Unmodeled cases stop.** A case the binary does not model exits 69 with a message that names the command
  and its cause, and says `Nothing was written`. It exits 72 when it may have written something. `WROTE` is
  raised only by `navori_core::fs_write`, and only when something lasting is written: a directory that
  already exists, or the transient registry lock, does not count. The declared divergences that exit 69 with
  a specific message are: codex plugin hooks; a codex plugin script navori does not own; an invalid
  `~/.codex/config.toml` in `doctor`/`status`; and a `__proto__` key in `navori.config.json`. The title and
  workspace ordering uses an ICU-root approximation (divergence `scan-locale-collation`).
- **`doctor --json` is native.** It never delegates to the TypeScript CLI. Its report keeps the 70 top-level keys of the TS `doctor` report, in the TS order, and the run is decided before its first byte, so it never prints a partial document. A refusal prints a JSON body and exits 1: an invalid config (`config-invalid`, without the TS `issues` array) and a relative `CODEX_HOME` on a Codex repo whose registration is rendered (`codex-home-relative`). A case the port does not model exits 69 with `{"ok":false,"error":"unmodeled","cause":"<id>"}`, where `<id>` is one of the kebab-case `CauseId`s of [crates/navori-cli/src/cause.rs](../crates/navori-cli/src/cause.rs) (for example a plugin that declares hooks). `masterPlan` is always an empty array: v1 registries are no longer scanned, and an open v1 stage only gets the `navori master migrate` hint. Otherwise the exit code is 0, 1 (`--strict` with drift) or 2 (unhealthy). `provenance` describes the running binary: `invokedCli`, `resolvedCli` and `entrypointSha256` describe the file that answered, and `host` carries no `node` or `bun`.
- **Native hooks.** A hook rendered for a native implementation starts with a signed header,
  `# navori:native-hook v=1 file=sha256:<rendered script> impl=sha256:<implementation>`, where `impl`
  hashes the hook's sources under [crates/navori-hooks/src](../crates/navori-hooks/src). The
  `navori:native-runtime` block that follows runs `navori-rust hook --via-script "$0"` when the binary
  is on `PATH` and `NAVORI_HOOK_IMPL` is not `shell`:
  - exit 0, 1 or 2 is the native verdict;
  - 3, 126 or 127 (deferred, or no binary) falls through to the shell body below, except with
    `NAVORI_HOOK_IMPL=rust`, which fails instead;
  - any other exit gives the hook's safe verdict, so a gating hook never allows on a crash.

  - **Fail closed.** An unmodeled case or a hook failure asks only in Claude Code's `default`,
    `acceptEdits` and `auto` permission modes. Elsewhere (`plan`, `bypassPermissions`, `dontAsk`, no mode,
    or another engine) it blocks with exit 2; advisory hooks exit 1.
  - **Unmeasured calls get the shell's verdict.** `guard-destructive` cannot measure its PII lane on macOS
    with a UTF-8 locale. Such a call (one with a URL, for example) runs the shell body once with the payload
    already read. Only its exit 0 or 2 counts, running out of time blocks, and `NAVORI_HOOK_IMPL=rust`
    never starts the shell.
  - **Language.** A bash that translates its messages is eligible. Native diagnostics are always in English.
    Such a host also gets the other safe failures of the native form, which can be stricter than the shell.

  No hook ships in `shadow` today, the mode in which the call carries `--shadow`: the shell body decides
  and nothing is recorded. A hook therefore leaves `shadow` on evidence, not on traffic: corpus rows for
  the repository facts and a hook-specific fuzz grammar, identical in both lanes. The shadow journal under `.navori/state/rust-shadow/` and
  `tools rust-shadow` are gone. `crates/ported.json` holds each hook's mode;
  `rust-manifest-check.mjs` validates every `shadow` → `active` change against an `activate` line in
  the append-only `crates/ported-history.jsonl`. Headers and hashes are regenerated with
  `bun run rust:hooks-sync`.

## 1. Layer model — where content comes from

The five cascading layers (a project design decision) each compose on top of the previous one. `navori.config.json` is the checked-in source of truth and materializes **layer 4 (Project config)**: it declares which preset to use, which workspace to inherit from, and which **plugins** to enable. Plugins are opt-in add-ons *within* Project config, not a separate layer. Layer 5 (Engine adapters) renders resources for the selected engine. The CLI currently includes adapters for Claude Code, Codex, Pi, AGENTS.md, Cursor, and Copilot; each adapter has its own output and supported controls, so this architecture guide does not imply feature parity. (In monorepos, `monorepo.workspaces[]` applies an override per app inside the Project layer.)

```mermaid
flowchart TD
    CORE["Layer 1 · Core<br/>baseline: agents, skills, managed blocks"]
    PRESET["Layer 2 · Preset (by stack)<br/>nextjs / nestjs / medusa / astro / mantine"]
    WS["Layer 3 · Workspace<br/>shared org defaults ('workspace init')"]
    PROJ["Layer 4 · Project config<br/>repo navori.config.json + opt-in plugins"]
    ENGINE["Layer 5 · Engine adapters<br/>Claude Code · Codex · Pi · AGENTS.md · Cursor · Copilot"]
    OUT["Resources for the selected engine"]

    CORE --> PRESET --> WS --> PROJ --> ENGINE --> OUT

    click CORE "../packages/core/core-assets" "Core assets"
    click PRESET "../packages/core/core-assets/presets" "Presets"
    click WS "../crates/navori-cli/src/workspace.rs" "Workspace defaults"
    click PROJ "../crates/navori-core/src/config.rs" "Config schema (serde)"
    click ENGINE "../crates/navori-core/src/render" "Engine adapters"
```

> **Plugins** (engram / gh / acli / tgrep / codegraph / cognitive) are declared in Project config
> and render applies them with core + preset — see the pipeline below. [packages/plugins/](../packages/plugins)

### Monorepo workspace harness (`monorepo.workspaceHarness`)

`monorepo.workspaceHarness` (`lib/config/schema.ts`) decides how much harness navori writes into each workspace. It is one value for the whole monorepo:

| Value | What the workspace receives |
|---|---|
| `minimal` (default) | Its context file plus skills the root does not already have. A workspace skill identical to the root one (normalized comparison, without frontmatter drift) is not duplicated. |
| `full` | Everything, as before the reduction. Restores the previous behavior byte for byte. |
| `root` | Only its context file (`CLAUDE.md`, and `AGENTS.md` under Codex). The root also writes library and preset skills that declare workspaces. |

`root` is for teams that always start the session at the repository root. The decision (`engines/shared/workspace-engine-decision.ts`) is made once before writing and shared by `render`, `sync`, and `doctor`, so preview, apply, and diagnosis use the same plan. In Claude, `sync` does not delete (`prune: false`); only `render` prunes. The Codex root destination in `sync` keeps the orphan pruning by marker that Codex already had. Anything removed by the reduction is backed up (`navori backup`).

`navori doctor` and stale-harness diagnosis (`crates/navori-core/src/diagnose/doctor_assets.rs`) treat `minimal` and `root` as reduced harness modes: they do not report as missing what the mode omits, and they do report navori-generated leftovers that the mode no longer writes. Under `full`, `doctor` adds an informational note: workspace hooks, agents, settings, and `.mcp.json` are not used if the session starts at the root; this does not change the health verdict.

Operational warnings when using `root`:

- **Update navori before setting it.** An older navori rejects `"root"` and therefore rejects the entire config (the enum is intentionally strict: silently falling back to `minimal` would recreate skills in every workspace). Update the whole team, CI, and the global CLI used by agents before editing the config.
- **Orphaned `<slug>-<id>` directories at the root.** If you rename or remove a workspace, the `<slug>-<id>` directories the root wrote for it are not detected or removed: pruning uses the current config and does not scan directories. Remove them manually.

## 2. Render pipeline — `navori render [--apply]`

`render` is **preview by default** (does not touch disk); `--apply` writes. Writing is atomic and preceded by a backup. `NAVORI_BENCH=1` instruments timing by step.

```mermaid
flowchart TD
    CMD["navori render"]
    READ["readConfig + serde validate<br/>(single-pass)"]
    ENG["renderClaudeEngine()"]
    P1["computeRenderPlan()<br/>CLAUDE.md (core+preset+plugins)"]
    P2["planSettings()<br/>.claude/settings.json"]
    P3["planManagedFile()<br/>agents · skills · quality-gate hook"]
    P4["plugin scripts + sub-block injects<br/>.claude/scripts/, engram→orchestrator.md"]
    GATE{"--apply?"}
    PREVIEW["PREVIEW<br/>shows the plan, does not write"]
    WRITE["backup → writeFileAtomic (fsync)<br/>for each pending output"]

    CMD --> READ --> ENG
    ENG --> P1
    ENG --> P2
    ENG --> P3
    ENG --> P4
    P1 --> GATE
    P2 --> GATE
    P3 --> GATE
    P4 --> GATE
    GATE -- "default" --> PREVIEW
    GATE -- "--apply" --> WRITE

    click CMD "../crates/navori-core/src/render/command.rs" "render command"
    click READ "../crates/navori-core/src/config.rs" "readConfig"
    click ENG "../crates/navori-core/src/render/claude.rs" "Claude engine"
    click P1 "../crates/navori-core/src/render/plan.rs" "computeRenderPlan"
    click P2 "../crates/navori-core/src/render/claude_settings.rs" "buildClaudeSettings"
    click P3 "../crates/navori-core/src/render/managed_file.rs" "renderManagedFile"
    click WRITE "../crates/navori-core/src/atomic.rs" "writeFileAtomic"
```

## 3. Command lifecycle — how you use it

```mermaid
flowchart LR
    INIT["navori init<br/>detects stack/preset/plugins"]
    EDIT["edit config<br/>add / configure / scan"]
    RENDER["navori render --apply<br/>writes outputs"]
    WORK["work in the repo"]
    SYNC["navori sync --interactive<br/>resolves drift by block"]
    INSPECT["doctor · status<br/>inspection"]

    INIT --> EDIT --> RENDER --> WORK
    WORK -- "bundle advances /<br/>you edited manually = drift" --> SYNC
    SYNC --> WORK
    WORK -.-> INSPECT
    INSPECT -.-> EDIT

    click INIT "../crates/navori-cli/src/init.rs" "init"
    click EDIT "../crates/navori-cli/src/add.rs" "add / configure"
    click RENDER "../crates/navori-core/src/render/command.rs" "render"
    click SYNC "../crates/navori-core/src/sync.rs" "sync"
    click INSPECT "../crates/navori-cli/src/status.rs" "status / doctor"
```

## 4. Master plan — a PLAN.md of slices (v2)

The master plan (v2) is one page, `specs/_plan/PLAN.md`: a table of slices S<n> (actor -> outcome) plus decisions D<n>. `navori master init` creates it and turns on `harness.masterPlan`; the plan is Markdown prose, validated by structure.

A slice is built on a `slice/S<n>-…` branch or marked `[S<n>]` in the PR title. `navori master check --incoming <ref> --base <branch>` is the WIP gate for the slices a PR brings: it reads `origin/<base>` (`--base` is required) and fails closed without fetch or on a shallow clone (in CI, check out with `fetch-depth: 0`). `navori master status` (`--qa`, `--line`, `--json`) derives state from the plan and git, read-only.

Acceptance belongs to the user: `navori master accept|reject S<n>|D<n> --approved-by user` records the verdict on the `navori/acceptance` branch (`reject` needs `--notes`, an open task). The `master-accept-confirm` hook asks a human to confirm and covers direct writes to that branch; an agent cannot approve itself. A verdict's `by: "user"` is plain text on that branch, not a signature: the guarantee is the confirmation hook plus server-side protection of `navori/acceptance`.

**v1 is retired.** `navori master` is native and v2-only. The stage subcommands (`mode`, `ux`, `advance`, `part`, `close`, `delivery-*`, `template`) exit 1 and point to `navori master migrate`, which prints the v2 plan from an open v1 stage (dry-run) or writes it with `--write`; the v1 files stay on disk untouched.

### 4.1 Specs in deliveries — `navori spec classify` and `check`

`navori spec classify <feature>` decides whether a spec ships in one PR or one PR per delivery by comparing tasks and estimated LOC against `sdd.deliveries` (`splitMinTasks`, `splitMinLoc`, `maxPrsPerSpec`; defaults 12, 1500, and 4). `navori spec check` validates `tasks.md`: milestones `M<n>`, criteria, `R<n>` coverage by `T<n>` tasks, and vertical `E<n>` deliveries. The full gate runs once per PR; `navori receipt gate` decides the gate by milestone.

## 5. The core: managed blocks

The whole model revolves around markers in generated files. Regeneration is idempotent and never overwrites anything outside the markers.

```text
<!-- navori:managed id="idioma-rol" hash="a1b2c3" version="0.0.1" source="@navori/core" -->
## Idioma y rol
- Código inglés. Chat español neutro.        <- zona MANAGED (navori la regenera)
<!-- /navori:managed id="idioma-rol" -->

## Mis notas del proyecto                      <- zona USUARIO (navori nunca toca)
- lo que escribas acá sobrevive a todo render
```

- **`hash`** detects manual edits to the block (content drift). `sync` preserves it or resolves it interactively (keep-mine / accept-new).
- **`version`** is the navori version that last changed the block's content (or frontmatter), not the version that last rendered it. Re-rendering unchanged content with a newer CLI leaves the file byte-identical; unversioned blocks are stamped. The hash (sha1 of the body) does not change. `$navori.version` in `.claude/settings.json` and `.mcp.json` follows the same rule.
- **`harnessVersion`** (optional top-level key in `navori.config.json`) is the last navori version that applied a real change. It is written only by `render`/`sync`/`adopt --apply` when something was written or deleted; it never decreases, and is omitted with a warning if the file is not in the canonical JSON written by navori.
- **Anti-rollback (#79)** — per-block floor = max(`version` marker, `harnessVersion`). An older CLI skips (`downgrade-skipped`) blocks and JSON it would downgrade; `render --force` only overrides this in `settings.json`/`.mcp.json`. The full apply is not rejected. Accepted gap: an asset that goes A→B→A is protected only if the newer CLI applied another real change.
- **Outside the markers** — yours, untouched. That is the moat: idempotent regeneration without destroying your work. See [markers.rs](../crates/navori-core/src/markers.rs).

### Resolving complete files in `sync`

A complete managed file (agent, skill, hook, plugin script, `AGENTS.md`, etc.) edited manually can be resolved only if it retains the navori marker for its ID. The engine then attaches `SkippedFile.resolution` (`absPath`, `basis`, `content`, `chmodExec?`), calculated only after `user-modified-skipped` — after anti-rollback, so a `downgrade-skipped` never carries it — and only for a regular, non-symlink target. It is not attached to files without a marker, sub-block skips, settings, or Pi; nor when forced rendering would produce the same file or fails. The field's presence is the only criterion for “resolvable,” and no output JSON includes the content.

- **`sync --interactive`** (or the “resolve one by one” option offered when there are block conflicts or resolvable files) shows each file's diff and asks keep/accept. All answers are collected before writing; cancelling writes nothing.
- **Writing:** accepted files are written with `commitWrites` and a `<target>:sync` backup before normal apply. Immediately before each write, the file is checked again to confirm it is still regular and matches the displayed `basis` (TOCTOU); otherwise it is discarded with a warning and the others continue. If a write fails, earlier files remain written (with their backups printed), later writes are not attempted, and the command exits 1. Repeating the command is idempotent.
- **`--accept-new-files`** accepts every resolvable file without asking. It writes only with `--apply` or `--yes` (otherwise it previews); it combines with `--accept-new` and is rejected with `--keep-mine` (`bulk-flags-conflict`) and `--interactive` (`bulk-flags-interactive`). `--yes` still exits 1 if unanswered CLAUDE.md block conflicts remain; `--accept-new` alone never touches complete files (CI semantics stay intact, #523).
- **`sync --json`** adds `acceptNewFiles` and, per conflict, `resolvable` (`bulk` | `none`), never `basis` or content. It reports the post-resolution state: resolved files leave `conflicts[]` and `targets[].skipped`, and enter `written`/`backups`.
- **`resolution` and `markerlessResolution`:** a file retaining its complete marker has `resolution` (bulk-resolvable). One with no `navori:managed` text (plugin scripts that #1242 does not adopt, `foreign` assets) has `markerlessResolution`: complete-file replacement available only with `--interactive`, using a fresh render (`existingContent` null, #637), a neutral warning, default “keep,” and backup under `~/.navori/backups` (30 days; `navori backup restore`). Bulk flags (`--accept-new-files`, `--yes`, `--json`, `--dry-run`) never read it: `resolvable` stays `none` and the JSON shape does not change; without an interactive answer, a `sync.markerlessFilesInteractiveOnly` warning appears. A partial marker or a mention of `navori:managed` in a comment has neither field: resolve manually, move it aside, and run `navori render --apply`.

See [sync.rs](../crates/navori-core/src/sync.rs) and [commit.rs](../crates/navori-core/src/commit.rs).

## 6. Claude Code permission modes — reference table

Lookup reference, not an always-on instruction: the managed `operaciones-seguras` block only links here. The host sets the mode, not the agent. Official docs: https://code.claude.com/docs/en/permission-modes

| Mode | Runs without asking | What it changes for you |
|---|---|---|
| `default` | reads only | every edit and command prompts: batch them and explain before asking |
| `acceptEdits` | reads, edits, common FS commands | edit freely; the shell still prompts outside the read-only set |
| `plan` | reads, plus classifier-approved commands | **you do not write**: the architectural pass, `auditor`, and an SDD spec ARE this mode's work; leave the mode to execute |
| `auto` | everything, classifier-reviewed | every shell command pays a classifier round-trip; reads, in-workspace edits, and `allow`-covered MCP calls do not, so `cmd1 && cmd2` in one call beats two |
| `dontAsk` | only what is pre-approved | `Edit`/`Write` are NOT in navori's `allow`, and the mode denies `AskUserQuestion` outright: the implement/review cycle cannot run. The one mode navori does not support today — use `default`, `acceptEdits`, `plan`, or `auto` |
| `bypassPermissions` | everything | prompts are skipped and `allow` rules have no effect — but `deny` rules still block, in this and every other mode, as does the hook (`exit 2` blocks in any mode). Isolated environments only |

### 6.1 Hook blocks — hard / ask / advisory classification

Each managed script with `exit 2` declares its classification in the header `# Blocking classification (#1117):` (required by `hook-claims-vs-scripts.test.ts`).

| Class | Meaning | Hooks |
|---|---|---|
| `hard` | There is a verdict or a containment action; nothing is available to approve | `guard-destructive` (limits, `--no-verify`, force-push to base, `rm` on root/home/system, rewriting managed files, discarding a whole tree with uncommitted work: `git reset --hard`, `git checkout -f` / `git checkout .`, `git restore` paths without `--staged`, `git clean -f`, the PII-egress lane: a Bash request to an external host that carries the git email or a `NAVORI_PERSONAL_IDS` entry), `plan-gate` with a denied plan, `quality-gate-pre-commit` with invalid cwd or failing gate, `role-guard`, `implementer-no-markdown`, `subagent-no-background`, `engram-write-guard`, `pii-egress-guard` (WebFetch/WebSearch, Claude only) |
| `ask` | No verdict is available (the tool is missing); the human decides in the UI | `plan-gate` with navori missing or without the `plan` subcommand; `quality-gate-pre-commit` with missing runner |
| `advisory` | `PostToolUse`: `exit 2` reaches only the model | `managed-drift-watch` |

Block messages are actionable: when a safe route exists, the `route:` line names it (for example, a literal directory with `git -C <dir>` or splitting the command). Blocks with no safe route (`rm` on root or home, fork bomb, block devices) do not include one.

**`implementer-no-markdown` and doctrine in worktrees (#1330).** A Write/Edit of doctrine (a path
listed by the hook) with an absolute path is allowed when it falls inside another registered
worktree of the same repository: it must contain no `..`, no symlink component, appear in the
session's `git worktree list`, and have the same `--git-common-dir`. Any uncertainty (git is
unavailable or `worktree list` fails) blocks the write. Bash forms are not relaxed.

Residual: every registered worktree in the repository is trusted for those prefixes. There is no
per-delivery grant before review begins, so the boundary cannot be narrowed further today.

Relation to #1329: these are the same checkout-identity primitives (physical path, registration in
`worktree list`, and `--git-common-dir`), but used in a different phase. This guard runs before
`receipt review begin`, so it cannot require the `review-edit-binding` seal.

The Python write analyzer is a single destination-based analyzer. It parses with `ast` and never
executes code. An `.md` path appearing only as data (for example, `filesTouched` in JSON) does not
block; an `.md` destination, or a dynamic or unknown destination, does. The Node `.json` writer
allows literal file creation. Read-only git subprocesses (`rev-parse`, `diff`, `status`, `log`, and
exactly `git branch --show-current`) are allowed.

`ask` is emitted only if `navori_can_ask` ([gate-ask.sh](../packages/core/core-assets/hooks/_partials/gate-ask.sh)) allows it: non-Codex script, `jq`, `PreToolUse` payload, and `permission_mode` in `default`, `acceptEdits`, or `auto`. `plan` is excluded (it can run with prompts disabled); empty, absent, or unknown modes are excluded too. Outside the allowlist, the gate blocks with `exit 2`, so `ask` never becomes a silent allow. Codex ignores `permissionDecision`: there it is always `exit 2`. Confirmation hooks (`master-accept`, `comment-draft`, etc.) keep `ask` in every mode; their fallback is allow.

Host contract for a hook `ask` (Claude Code docs):

| Mode | Hook `ask` | `exit 2` | Settings `ask` rule |
|---|---|---|---|
| `default`, `acceptEdits`, `plan` | asks | blocks | asks |
| `auto` | forces the prompt | blocks | asks |
| `dontAsk` | denies by itself | blocks | denies |
| `bypassPermissions` | undocumented | blocks | asks |
| `-p` | denies | blocks | denies unless permission host |

`guard-destructive` does not ask. For `rm` on a variable, it blocks and its message gives the literal form `rm -rf <absolute path>`, which the `ask` rule in `settings-base.json` turns into native confirmation. Residual: that rule matches literal spellings only; other forms remain blocked.

PII egress (#1445). The rule "never send the user's personal data to an external service" has two homes, because spec 0039 R28 forbids a second hook on the Bash path: a lane inside `guard-destructive` for Bash (every engine) and `pii-egress-guard` for WebFetch/WebSearch (Claude only; Codex has no hook on its hosted web search and Pi has no such tool). Identifiers are the git `user.email` and the comma-separated `NAVORI_PERSONAL_IDS` (entries under 4 characters are ignored); no identifier resolvable means no-op. `NAVORI_PERSONAL_IDS`: comma-separated list of extra personal identifiers (a full name, a handle) the PII-egress rule must keep out of requests to external hosts, on top of the git `user.email`, which is always read. Entries shorter than 4 characters are ignored. Set it in the shell that starts the agent. Claude Code does not pass the session email to hooks, so the user has to set `NAVORI_PERSONAL_IDS` to cover it; the git `user.email` is read automatically. A "network request to an external host" is a live shell segment running curl, wget, http/https/xh/xhs or an inline node/bun/deno/python fetch to a host that is not localhost, loopback, or a private range (10/8, 172.16/12, 192.168/16). Matching is a case-insensitive literal plus the URL-encoded forms. The deny never echoes the command or the identifier: it names the rule and the source and suggests `navori-agent/1.0`. Failure contract: before the cheap gate matches, any error allows; after it matches, any error denies ("could not verify"), and the lane runs in a subshell so it can never disable the guard's other rules. Documented false negatives: git (push, commit --author), gh, ssh, scp, rsync, MCP tools, sh -c, eval, a value the hook cannot see expanded (`$EMAIL`, `--data @file`, `-K cfg`), script files. A request that legitimately needs a real contact email is run by the user.

### 6.2 Codex notes

- **Thinner `AGENTS.md`:** Codex omits the skills index (it lists skills natively), reduces the agent roster to one clause, and includes `qualityGate.full` only once, in `orquestacion.md`.
- **No model downgrade with an old catalog:** a catalog written by an older Codex client does not lower the model already rendered. A `previous` from the same family with a higher version than the catalog is preserved.
- **Engram write guard for subagents:** `engram-write-guard` applies a role policy. `auditor` reads and saves (`mem_save`); `implementer`, `reviewer`, and `scout` only read; `architect` and `scribe` have no access; all others are read-only. Denied access exits with `exit 2`. Without `jq` or `node`, the hook also blocks; in repositories without engram it is inert.

### 6.3 Windows (win32)

- **Opt-in and floor.** `win32` must be listed in `project.platforms`. `render --apply`, `init` and `sync --apply` exit 69 before any write when a Windows host does not list it, or when it is listed and Claude Code is missing or older than 2.1.295.
- **Shell lane.** Command hooks run through Git Bash (`"shell": "bash"`) with `"onFailure": "block"`, so a hook that fails to run blocks the call.
- **Native hook defers (D6).** On Windows the facts probe is off, so the native hook defers and the shell guard `guard-destructive.sh` decides. The Rust twin is tested for parity with the shell.
- **Drive-path spellings.** `C:\`, `C:/`, `/c/` and `\\?\C:\` fold to one form in the copy-destination check (on Windows hosts) and in rule 6b, redirect or `tee` onto managed paths (when the project root is a drive path), in both the shell and Rust. Rule 6b also matches quoted single-backslash spellings.
- **PowerShell and cmd.** The PowerShell tool gets an `ask` rule. `cmd`, `pwsh` and `powershell` invoked through Bash are asked, and denied where an `allow` would run them unasked.
- **`.gitattributes` block.** Rendered only under win32; user lines are kept. Removing the block when win32 is dropped is not implemented yet.
- **Declared limits.**
  - Rule `rm_drive` also blocks `rm` targets such as `a:` or `C:\Windows` on Unix, because the pattern is shared.
  - Rules `rm_root` and `rm_home` do not cover drive roots such as `C:/`. Widening them needs the shell and Rust rules changed together.
  - Rule 6b's Rust branch has no end-to-end test of its own. Its fold is tested against the hook's live `sed` line; the end-to-end test is Unix-only and needs `jq`.

## 7. Retiring plugins

A retired plugin (`RETIRED_PLUGINS`, in [render/plugins.rs](../crates/navori-core/src/render/plugins.rs)) no longer has a manifest, so nothing can re-render its scripts to compare bytes. The verdict comes from the file itself and who can still call it. The policy lives in [render/retirements.rs](../crates/navori-core/src/render/retirements.rs) and is shared by three deletion sites: the Claude sweep, the `.codex/scripts` sweep, and `render --prune`. A path is deleted only when `retiredAssetKeepReason` returns `null`; otherwise it is preserved, render warns with the reason, and `doctor` reports it.

**Ownership.** Evaluation is per file (a directory is traversed completely; a symlink anywhere preserves it). A file belongs to navori if it meets one of three conditions:

- intact managed marker (verified hash, not sealed by a newer navori) and nothing outside the managed block;
- no marker, but byte-for-byte equal to the pre-#637 render (legacy fingerprint, in [render/plugin_scripts.rs](../crates/navori-core/src/render/plugin_scripts.rs));
- no marker, and the registry entry declares `deleteForeign` (script remnants from before script markers, not listed in the fingerprint table).

An intact marker with content outside the block is preserved as `modified`.

**References.** A navori file is still preserved if something can call it:

- `native-hook-declared`: `plugins.<id>.nativeHook: true`; the user wired it manually, possibly through a path no scan follows.
- `settings-referenced`: a config containing hooks that this render did not rewrite (`settings.json` or `config.toml` omitted, or `.claude/settings.local.json`) names the script.
- `hook-referenced`: a hook source names the script.

Other preservation reasons (`foreign`, `newer`, `modified`, `ephemeral`, `symlink`) are in `KeepReason` in [render/removable.rs](../crates/navori-core/src/render/removable.rs). The search is a basename substring match and is conservative: a comment naming the script also preserves it.

**Hook sources read.** `read_hook_sources`, in [render/hook_sources.rs](../crates/navori-core/src/render/hook_sources.rs), runs lazily once per render:

- the hook directory resolved by git (respects `core.hooksPath`, excludes `.sample` files) and `.husky/**`;
- lefthook configs (`lefthook*` and `.lefthook/`, at the root and in `.config/`), `.pre-commit-config.yaml`, `.overcommit.yml`, `package.json`, `Makefile`, and `.github/workflows/*.yml|yaml`;
- one delegation hop: a repository-relative path naming a hook entry is also read.

**Not detected:** two or more delegation hops, runtime-constructed paths, callers outside the repository (IDE tasks, other CI), and lefthook `extends` or `remotes`.

**Retired blocks.** Managed blocks and sub-blocks for retired plugins are removed from `CLAUDE.md` and skills files, with a guard (#1273): a manually edited block is marked `retired-kept`, and one sealed by a newer navori is `downgrade-skipped`. Neither counts as a conflict.

**`doctor`.** `scanRetiredPluginLeftovers`, in [diagnose/doctor_local.rs](../crates/navori-core/src/diagnose/doctor_local.rs), reports retired IDs still declared in the config, retired scripts on disk with their preservation reason (or without one if the next `render --apply` will delete them), retired blocks present, and references in hook sources; it sets `scriptMissing` when the script no longer exists. These are warnings only: they do not enter `computeHealthVerdict`, so they do not change `ok`, exit 2, or `--strict`.

## Key files

| Component | File |
|---|---|
| Config + schema (serde) | [config.rs](../crates/navori-core/src/config.rs) |
| Render plan (CLAUDE.md) | [render/plan.rs](../crates/navori-core/src/render/plan.rs) |
| Managed markers (inject/diff/hash) | [markers.rs](../crates/navori-core/src/markers.rs) |
| Claude engine | [render/claude.rs](../crates/navori-core/src/render/claude.rs) |
| Settings deep merge | [render/claude_settings.rs](../crates/navori-core/src/render/claude_settings.rs) |
| Agent/skill/hook rendering | [render/managed_file.rs](../crates/navori-core/src/render/managed_file.rs) |
| Presets / Plugins | [render/presets.rs](../crates/navori-core/src/render/presets.rs) · [render/plugins.rs](../crates/navori-core/src/render/plugins.rs) |
| Health check (doctor/status) | [diagnose/health.rs](../crates/navori-core/src/diagnose/health.rs) |
| Stack detection | [diagnose/detect.rs](../crates/navori-core/src/diagnose/detect.rs) |
| Commands | [navori-cli/src/](../crates/navori-cli/src) |
| Bundled assets | [core-assets/](../packages/core/core-assets) · [plugins/](../packages/plugins) |

> The release plan that produced v0.2 is in
> [specs/0003-v0.2-quality-velocity-tokens/design.md](../specs/0003-v0.2-quality-velocity-tokens/design.md).
