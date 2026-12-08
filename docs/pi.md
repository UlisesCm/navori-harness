> [English](pi.md) | [Español](pi.es.md) | [简体中文](pi.zh-CN.md)

# Pi Coding Agent

Pi is an opt-in Navori engine. It renders Navori-owned project resources for Pi and adds the
`navori_subagent` extension tool for the admitted roles. Pi remains the owner of project trust, MCP,
provider authentication, and its user-level agent resources.

This guide documents the verified state only. The machine-checked contract (versions, support matrix,
runtime admissions) is parsed by `packages/cli/src/engines/pi/__tests__/first-class-e2e.test.ts`.

## Requirements and setup

- Minimum supported Pi version: **1.1.0**
- Tested Pi version: **1.4.0**

The floor is `MIN_PI_VERSION` (`packages/cli/src/engines/pi/runtime-version.ts`). The tested version is
the pinned `@earendil-works/pi-coding-agent` devDependency of `packages/cli`. The floor also covers
acceptance evidence, which reads Pi's built-in bash `structuredContent.exit_code`, and the admitted child
runtime capabilities (see [Runtime admissions](#runtime-admissions)), which are verified only on 1.4.0. Pi 1.1–1.3 loads the full extension, but `navori_subagent` refuses
children with an "upgrade Pi" message.

A Pi is **unverified** when it is below the floor, is a prerelease (for example `1.2.0-rc.1`), or reports a
version that cannot be parsed. An unverified Pi loads the extension in write-block mode only: `bash`,
`edit`, `write` and `powershell` are blocked, `read`, `grep`, `find` and `ls` stay intact, the first blocked
call shows one notice per process, and `navori_subagent` is not registered. Stable releases above the floor
stay admitted; there is no declared upper bound yet, so a later incompatibility is handled by publishing one.

Node.js **22.19.0 or later** is the Pi runtime floor. This Navori repository currently requires Node.js
**24 or later**, so use the higher repository requirement when running its CLI. See the
[Pi quickstart](https://pi.dev/docs/latest/quickstart).

Enable Pi in the project configuration:

```json
{
  "engines": ["pi"]
}
```

Then render the project resources and review the proposed changes before applying them:

```sh
navori render
navori render --apply
```

Start Pi in the project and review/accept Pi's project-trust prompt. Rendering files does not make
untrusted project resources active. The extension checks Node.js and the imported Pi package's
`VERSION` when it loads; an unverified Pi gets the write-block mode described above. This is not a universal
host-side `pi --version` handshake; the runtime tests exercise the pinned Pi package.

## Support matrix

Each row is one Pi control from `ENGINE_CAPABILITIES.pi.controls`. `enforced` means the trusted Pi
project extension checks the boundary; `advisory` means the signal is context or a warning and never a
permission boundary; `unsupported` means Navori does not provide the control on Pi.

| Control | State | Boundary |
| --- | --- | --- |
| `plan-gate` | enforced | When `harness.planTiers` is on, the extension gates only `navori_subagent` implementer calls. Direct Pi shell and tool calls bypass it. |
| `master-plan` | advisory | When `harness.masterPlan` is on, a bounded status line is appended before each agent start. Context only, not a permission boundary. |
| `markdown-ownership` | enforced | With `harness.scribeOwnsMarkdown`, the shared hook guards implementer child bash/edit/write; incompatible bindings block. Bash inspection is a textual seatbelt, not a sandbox: dynamic paths, external scripts and ambient writes remain outside it. |
| `handoff-shape` | enforced | When an `implementer` or `reviewer` `navori_subagent` child ends, the trusted extension validates its canonical handoff (fresh against the dispatch snapshot). A missing, stale or invalid handoff returns `isError`. Direct shell/tool calls and other roles bypass it. |
| `handoff-consumer` | enforced | Reviewer `navori_subagent` calls with an explicit feature are checked. Direct shell and tool calls bypass it. |
| `analytic-write-tools` | advisory | Role tool allowlists are model-visible capabilities, not OS, filesystem, or network sandboxes. Scout and reviewer retain `write`. |
| `local-skill-discovery` | enforced | `project.localSkills` are projected as pointers under `.agents/skills/<id>`, written only when Codex is not enabled. |
| `acceptance-evidence` | enforced | The extension records host-observed exits of Pi's built-in bash (parent, child, and nested calls, Pi 1.1.0+) as workplan evidence. `plan update` refuses `cumplido` without it when `PI_SESSION_ID` is set. Fails closed: a replaced bash tool, a missing `exit_code` or an uncontained stage records nothing. |
| `repeat-failure-advice` | advisory | After three identical built-in bash failures, one advisory is appended. It never blocks, never alters the result, and is silent when `exit_code` is absent. |
| `compact-advice` | unsupported | No Pi binding runs compact-advice, so no context-size advice is injected; Pi publishes in the parent, with no publisher dispatch. |
| `general-purpose-confirm` | unsupported | Pi's `navori_subagent` roster has six fixed roles and no general-purpose role to confirm. |

Pi also natively discovers trusted project skills in `.agents/skills/`. When Pi and Codex are both
selected, Codex owns the shared destinations and Pi does not duplicate them. Claude and Codex hook
scripts are not copied or run by Pi.

When Pi writes the shared files itself (no Codex, no `agents-md`), it writes the same doctrine Codex
would, in Pi's vocabulary:

- `AGENTS.md` carries the shared doctrine only, with no skills index (Pi lists `.agents/skills` natively).
  It also carries the `project.*` rules, critical areas included, that risk routing reads. The orchestrator
  layer (planning tiers, role, session startup, agent roster) goes to `.pi/navori/orchestrator.md`; see
  the "Orchestrator doctrine" bullet above.
- `.agents/skills` includes `master-plan` and `context-intake`. The `master-plan-context` hook still does not run on Pi.
- Delegation is `navori_subagent`, a manual skill is `/skill:<name>`, and skills live under `.agents/skills/`.
- Codex-only lines (dispatch markers, execution checkpoints, `spawn_agent`) and Claude-only ones
  (`SendMessage`, `AskUserQuestion`, `TaskCreate`) are left out.

## Runtime admissions

Each row is one child runtime capability from `ENGINE_CAPABILITIES.pi.runtimeAdmissions`. `admitted`
capabilities are verified on Pi 1.4.0; `deferred` capabilities are not available.

| Capability | Decision | Boundary |
| --- | --- | --- |
| `child-mcp-off` | admitted | `--no-mcp` disables Pi built-in MCP in the child only. Not an OS sandbox; the parent keeps its MCP. |
| `child-model-selection` | admitted | `--model <provider/id>` selects the child's model. Effort and thinking are not redefined. |
| `child-tool-allowlist` | admitted | `--tools` is a model-visible allowlist, not isolation. Indirect MCP exposure is closed by `--no-mcp`. |
| `child-ipc-relay` | admitted | Node IPC (`stdio` `ipc`) from the child to the parent reports the exact refused command. It never approves anything; see [Approval relay](#approval-relay). |
| `child-mcp-grants` | deferred | Children run with `--no-mcp`. Pi 1.1.0 connects every enabled MCP server and lists all of them in the child prompt, so per-role grants of Pi's own MCP are not verifiable. Codegraph and engram reads reach children through navori-owned `navori_*` extension tools instead; see [Knowledge tools in children](#knowledge-tools-in-children). |

| `session-end-event` | admitted | `session_shutdown` runs on a clean quit or `/new` only, in the parent. A SIGKILL fires nothing, so the next close sweeps. Reload, resume and fork do not end the session. |
| `settle-boundary-entries` | admitted | `agent_before_settle` appends a visible entry at the end of the agent run. It never sets `continue`, so it cannot force another model request. |

## Session lifecycle

These run only in the parent session; children do nothing. All failures are silent and never fail the session.

- **Quit or `/new`** (`session_shutdown` with reason `quit` or `new`):
  1. `worktree-reclaim` runs with a 12 s deadline, only if `.claude/worktrees` exists. The Pi arm keeps any worktree that has unpublished work or ignored files under `.navori/state/`.
  2. `audit-mode-close` runs with a 3 s deadline and seals only an existing audit log.
- **Reload, resume and fork**: nothing runs.
- **Verification reminder** (`agent_before_settle`, only when `hooks.verifyOnStop` is set): if the tree has uncommitted changes, a fixed Spanish reminder to run the quality gate and commit is appended as a visible `custom_message`. It never triggers another model request.

**Audit-mode start.** On `session_start` (`startup` or `new`) and on a user `before_agent_start`, the parent consumes a pending `navori audit --arm` (untagged or `--host pi`) and starts its audit log. With `audit.mode: always` (emitted as the optional `controls.auditMode` in `.pi/navori.json` after `navori render`), the log starts on the first user prompt instead. The model gets a one-time notice. Children never start a log. An untagged arm is repo-wide, so a concurrent Claude or Codex session may consume it first.

**Session state off.** With `harness.sessionState: false`, `navori render` emits the optional `controls.sessionState: false` in `.pi/navori.json` (the field is omitted when the key is on), and Pi skips injecting `progress/` at startup. An older CLI treats a manifest carrying that field as foreign and won't write Pi resources; turning the key back on removes the field.

## Hook bridge

The trusted extension runs the shared Navori hook scripts through a bridge. The contract:

- **Payload.** The bridge sends a Claude-shaped payload: `hook_event_name`, `tool_name` (`Bash`, `Edit` or
  `Write`), `tool_input`, `cwd`, `session_id`, `permission_mode`, and `agent_id`/`agent_type` in children.
  The script copy identifies itself as Pi by its path under `/.pi/navori/`, not by the payload.
- **Location.** Scripts are copied to `.pi/navori/hooks/<id>.sh`, and the set comes from `PI_HOOK_BINDINGS`
  (`engines/pi/hook-bindings.ts`):
  - `guard-destructive`: `tool_call`, bash, `enforced`, parent and children.
  - `subagent-no-background`: `tool_call`, bash, `enforced`, children only.
  - `implementer-no-markdown`: `tool_call`, bash, edit and write, `enforced`, children only; installed with `harness.scribeOwnsMarkdown`. Missing, partial or downgraded bindings block guarded tools until re-rendered.
  - `managed-drift-watch`: `tool_result`, bash, edit and write, `advisory`, parent and children.
  - `worktree-reclaim` and `audit-mode-close`: `session_shutdown`, parent only, `lifecycle`.
  - `stop-verify-reminder`: `agent_before_settle`, parent only, `advisory`, installed only with `hooks.verifyOnStop`.

  The [Guards](#guards) section describes what each one blocks.
- **Shell.** Scripts run under bash from Pi's shell configuration. The project's `shellPath` is never used.
  A missing bash, or only the `sh` fallback, blocks every `enforced` script and names the action to take.
- **Execution.** Non-interactive scripts run concurrently, each with its own timeout. The first block wins.
- **Verdict.** Only a stdout JSON object with `hookSpecificOutput`, `systemMessage` or `continue` is a verdict.
  Other stdout is noise and nothing beyond 64 KiB of it is kept. Stderr is kept as head and tail.

| Script outcome | `enforced` (tool_call) | `advisory` (tool_result) | `lifecycle` |
| --- | --- | --- | --- |
| exit 0, no verdict JSON | allow | nothing | nothing |
| exit 2 | block, reason = stderr | warning = stderr | nothing |
| JSON `permissionDecision` deny | block | nothing | nothing |
| JSON `permissionDecision` ask | ask | nothing | nothing |
| JSON `permissionDecision` allow, context or message | allow | warning = context | nothing |
| JSON unknown decision, `updatedInput`, or `continue` false | block | nothing | nothing |
| exit other than 0 or 2, signal, timeout, no spawn, no bash | block | nothing | nothing |

Failures of `advisory` and `lifecycle` scripts are silent. Fail-closed applies only to `enforced` scripts.

**Manifest v2.** `.pi/navori.json` has `schemaVersion: 2` with `hooks` (the bridge bindings), `ownedPaths`
(Navori-owned paths) and `permissionRules` (`ask` and `deny`). Anti-downgrade: a v1-only Navori reads v2 as
foreign and refuses to write Pi resources, and this CLI refuses to write over a newer schema. A v1 manifest
is still recognized, and a render upgrades it. When the manifest is unreadable, malformed or not v2, the
extension blocks `bash`, `edit` and `write` because it cannot evaluate them; reads stay available.

**Powershell (D-U3).** Pi's `powershell` tool would run commands outside the shared shell policy, so Navori
removes it from the active tools at `session_start` with `setActiveTools`, and blocks any `powershell` call at
`tool_call`. On Windows, use the `bash` tool; it requires Git for Windows (Git Bash).

## Latency

Per bash call through the bridge, with all bound scripts running concurrently: p50 26.7 ms, p95 31.1 ms, max 34.6 ms (macOS, n=60). Measured by `packages/cli/src/engines/pi/__tests__/first-class-latency.test.ts`.

## Plugins

`claudePlugins` is Claude Code only: Pi ignores it.

An enabled plugin reaches Pi through `renderPiEngine` (`packages/cli/src/engines/pi/index.ts`) and
`plugin-projection.ts`. A plugin the overlap matrix marks native on Pi is skipped. What an enabled plugin
projects:

- **Skills on skills.** A plugin skill with `injectInto: .claude/skills/<id>/SKILL.md` becomes a managed
  sub-block of `.agents/skills/<id>/SKILL.md`. Pi writes it only when Codex is not in `engines`; with Codex
  active, Codex writes that skill and Pi never duplicates it.
- **Role prose.** A plugin skill with `injectInto: .claude/agents/<role>.md` is appended to
  `.pi/agents/<role>.md`, interpolated and conditioned for Pi. A plugin that declares an `mcpServer`
  contributes role prose only for the roles that hold its `navori_*` knowledge tools (see
  [Knowledge tools in children](#knowledge-tools-in-children)); there the prose names those tools instead
  of the bare MCP names. Pi children still run with `--no-mcp`.

- **Orchestrator doctrine.** A skill injected into `.claude/agents/orchestrator.md` goes to
  `.pi/navori/orchestrator.md` whenever Codex is not configured, even when `agents-md` writes `AGENTS.md`.
  With Codex configured, the block stays in Codex's `AGENTS.md`. The file is owned as a whole and listed in
  the manifest's `ownedPaths`. The extension injects it into the parent's system prompt only: a child never
  receives it. If the file is missing or unreadable, the extension warns once (`navori render --apply` restores
  it) and the session runs without it. The block is prose: Pi reads it, nothing enforces it.
- **Plugin `managed` blocks.** They become sub-blocks of the shared `AGENTS.md`. Pi writes them only when no
  other enabled engine owns that file (`ownsAgentsMd`); otherwise that owner's output stands.
- **Scripts.** Plugin scripts are copied to `.pi/navori/scripts/<dest>` as Pi's own executable copies, even
  when Codex is active. A script is installed only when a bridge row runs it, or when its plugin's hook
  extension rides inside an installed Pi hook copy. Colliding destinations are skipped.
- **Hooks.** Plugin `PreToolUse`/`Bash` hooks use the grammar Codex translates. They become manifest v2
  rows in `.pi/navori.json` that point at `.pi/navori/scripts/<dest>`: `tool_call`, `bash`, scope `all`,
  `enforced`, non-interactive, with the manifest timeout. A hook that does not translate is reported as a
  warning and is not installed.
- **Hook extensions.** A plugin `hookExtensions` entry targeting a core Claude hook becomes a managed
  sub-block of Pi's copy, `.pi/navori/hooks/<hook>`, and is stripped again when the plugin is disabled.

Ownership, backup and prune use the shared render plan, the same as the other engines: the plugin outputs
are Navori-owned paths, the plan reports its backup path, and a script in `.pi/navori/scripts/` with no
remaining binding is pruned. Disabling a plugin strips its sub-blocks from `.agents/skills/<id>/SKILL.md`
and prunes its Pi outputs.

Per unit, the states in [Parity inventory](#parity-inventory) are:

| Plugin unit | Pi state | What it means on Pi |
| --- | --- | --- |
| Skill sub-block (`.agents/skills`, `AGENTS.md`) | `advisory` | Text the model reads; nothing enforces it. |
| Plugin script run by a hook | `enforced` | Seatbelt on `bash` tool calls only, not a sandbox. |
| Plugin hook | `enforced` | Same limits as the shared guard; enforced only while the extension is loaded. |
| `settingsFragment` | `n/a` | Only `allow` rules, which Pi does not translate (as Codex). |
| MCP server | `advisory` | Render warns when the server is missing or disabled in Pi's MCP config. |
| MCP plugin skill on a child role | `advisory` | The prose names the read-only `navori_*` tools the role holds. A ceiling the model sees, not isolation: `bash` still reaches the CLIs, and the codegraph index can be stale. |

| Skill on a role Pi does not render (for example `scribe` without `harness.scribeOwnsMarkdown`) | `unsupported` | No role file exists, so the skill prose is not rendered. |
| tgrep guard script and `tgrep-search-lane` hook extension | `enforced` (seatbelt) | The script is installed under `.pi/navori/scripts/`. The lane runs inside the Pi guard copy (`.pi/navori/hooks/guard-destructive.sh`) through the bridge. It covers grep/rg only and fails open when tgrep, its server or the index is unavailable. |

Render warns when a plugin's MCP server is missing or disabled in Pi's native MCP config. Navori never writes
Pi's MCP config.

## Guards

Navori's guards are textual policy. Pi has no permission system, so each rule matches the text of a call
and is a seatbelt, not a sandbox. The rows are `enforced (seatbelt)` in [Parity inventory](#parity-inventory).

**Destructive commands and deny rules (`guard-destructive`).** The shared destructive rules and the shared
`deny` permission rules block in the parent and in every child. The `deny` rules are translated to token
prefixes at render time, the same translation Codex uses. Its `ask` rules are confirmed in the parent
(see the shared `ask` rules below). The same script carries the PII-egress lane: a bash `curl`, `wget`, `http`/`https`/`xh`/`xhs` or inline `fetch(` request to an external host that carries the git `user.email` or a `NAVORI_PERSONAL_IDS` entry is denied for the parent and every child, with a message that names the rule and the source and never echoes the value; use `navori-agent/1.0` as a generic identifier. WebFetch/WebSearch do not exist in Pi.
The Pi copy adds three rules that exist only there:

- **Control plane.** Write verbs (`>`, `>>`, `>|`, `tee`, `sed -i`, `rm`, `mv`, `cp`, `ln`, `dd`, `install`,
  `truncate`, `chmod`, `git checkout|restore`) and inline interpreters (`python -c`, `node -e`, `perl -i`,
  `ruby -e`, `php -r`) are blocked when they name `.pi/navori/**`, `.pi/extensions/**`, `.pi/settings.json` or
  `.pi/navori.json`. Reads stay allowed.
- **`pi --no-extensions`** (or `-ne`) from bash is blocked. That form starts a Pi with no extension, bridge or
  hooks.

**Copy/move protection across engines.** All three guard copies block `cp`, `mv`, `install`, `ln` and
`git mv` when their literal destination overwrites a selected Navori output. Moving an owned source or
an ancestor containing owned outputs also blocks. Render resolves the exact per-target union across
Claude, Codex and Pi before interpolating any guard; this protection inventory never grants overwrite
authority. Foreign paths and user skills outside that union remain outside this copy rule. Supported
forms include quoted/absolute paths, redirections, background separators and target-directory options.
Paths are resolved lexically against the tool cwd. Command-local directory changes, dynamic shell
destinations, arbitrary symlinks and external scripts remain outside this textual rule.

**Managed files (`edit` and `write` lane).** The extension normalizes the path the way Pi's own tools do:
it strips a leading `@`, expands `~`, turns unicode spaces into spaces, resolves against the project and follows
symlinks. Then:

- It blocks the control plane and every `ownedPaths` entry of `.pi/navori.json`, including destinations that
  do not exist yet.
- For mixed files (`AGENTS.md`, `CLAUDE.md`, skills, `.claude/`, `.codex/`, `.cursor/rules/`, Copilot
  instructions), a managed block is recognized only by the real marker grammar: an open and a close marker
  with the same id, both anchored to column 0 and outside a code fence. `write` is blocked when the file
  holds a managed block. `edit` is blocked when an `oldText` lands inside one, or when the edit arrives in a
  shape the lane does not know. Text outside the blocks, the user section included, stays editable.
- A marker quoted mid-line, or an open marker with no close, is not a block. A file that is not a regular
  file, or is over 4 MiB, is blocked when it matches a mixed-file path.
- Foreign `.pi/agents/*.md` files stay editable through `edit`. Known gap: the shell lane names all seven
  Navori role files (`scout`, `implementer`, `reviewer`, `scribe`, `auditor`, `architect`, and `publisher`,
  rendered for the parent, not as a child), a superset, so a user file with one of those names is blocked from shell writes until Navori renders that role.

**Drift advisory (`managed-drift-watch`).** After a bash, edit or write call, the watcher checks the managed
blocks under the Pi roots, including `.pi/navori/`. It keeps its own baseline in
`.navori/state/hooks/managed-drift-stamp-pi`, so it never consumes the report a concurrent Claude session
would see. Drift is a warning on the tool result. It never blocks.

**Bypass classes.** The seatbelt rows list these bypasses (`PI_SEATBELT_BYPASSES`):

- `sh -c`, `eval`, `xargs`, or an obfuscated command.
- A script written to disk and then executed.
- `pi --no-extensions` in a form the rule does not cover.
- Write-capable MCP tools of the parent (`mcp__github__*`).
- Third-party extensions that mutate the tool input after the Navori handler.

The destructive rules have their own gaps: `cd` into the control plane followed by a relative write
(`cd .pi/navori && echo x > navori.json` passes), a control-plane path assembled from variables, and
`mkfs.<fs>` spellings such as `mkfs.ext4`. The shared `mkfs` deny rule matches only the exact token, so
`mkfs /dev/sda` is blocked and `mkfs.ext4 /dev/sda` is not.

**Order of checks (`tool_call`).** For each call the extension runs, in order: (1) a `powershell` call is
blocked; (2) the manifest is read, and an unreadable or non-v2 manifest blocks `bash`, `edit` and `write`;
(3) an `edit` or `write` goes through the managed-file lane; (4) the bridge scripts run, and an `enforced`
block stops the call; (5) one merged confirmation is requested for the `--approved-by` claim and for every
`ask` verdict. The confirmation is bound to the exact input the user saw, and a changed input is refused.

**Commit and push gate (`quality-gate-pre-commit`).** Pi has no native git hooks, so the Pi copy gates
`git commit` and `git push` alike. It runs `qualityGate.fast` with a 600 s deadline. A red gate blocks the
call in the parent and in a child. A gate whose runner is missing blocks in a child or without UI; in the
parent with UI it asks instead. The script exists only when `qualityGate.fast` is set. The progress-file
size ratchet (`progress/current.md`) also applies on push, not only on commit. Role deadlines must outlive
the gate: every role with `bash` has a deadline of at least gate + 10 min (20 min). The per-role deadlines
are `PI_ROLE_TIMEOUT_MS` in `packages/cli/src/engines/pi/role-tools.ts`: `implementer` and `reviewer` 30 min each (the reviewer runs the full gate on the round it approves), `scribe`, `auditor` and `architect` 20 min each. `scout` has no `bash` and keeps 10 min.

**Publishing confirmations.** These scripts ask before any publishing operation, and the ask shows the body:

- `pr-publisher-confirm` asks on every `gh pr create` (Pi has no host prompt, so the Pi copy always asks).
- `comment-draft-confirm` asks for comment and review drafts, and `master-accept-confirm` for master
  accept and reject.
- An approval for a body file is bound to the sha256 of that file. The extension re-checks the digests after
  the confirmation and before it allows the call. A body that is changed, created or removed after the
  confirmation, or that cannot be read, is refused.
- Shell-built bodies, stdin and inline bodies are shown in the confirmation but are not hash-bound.

**Shared `ask` rules.** The bridge collects the `ask` verdicts of every script and of the shared `ask`
permission rules. The extension then shows one confirmation for the `--approved-by` claim and for all of
them, bound to the exact call.

- A block always wins over a question: enforced scripts run first, so a call that will be blocked never
  reaches the user.
- The confirmation happens in the parent. A child (`NAVORI_PI_CHILD_DEPTH` set) is refused, and the exact
  command is relayed to the parent (see [Approval relay](#approval-relay)). The typed
  confirmation works in the TUI and in RPC mode (which provides a real UI context). In headless/print mode,
  with no interactive UI, the call is refused.
- Publishing runs in the parent, which follows `.pi/agents/publisher.md`; `gh pr create` gets the parent's
  confirmation. A child's `gh pr create` is still refused and relayed to the parent.

**Confirmation dialog (deny-first).** The parent shows a typed-input dialog (`ctx.ui.input`) titled "Navori
approval required" with the exact command, its reasons, and the instruction to type `yes, run it`. Only that
exact text, trimmed of surrounding whitespace, approves. Empty Enter, Escape, any other text, a timeout, or
a failing dialog refuses the call. No selector is used, so no option can be pre-highlighted. After the
confirmation the extension re-checks the repository state and the body digests; a change in
either refuses the call and asks for approval again.

**Doctrine in registered worktrees (#1330).** The shared `implementer-no-markdown` hook accepts an edit/write
absolute Markdown target under the doctrine prefixes of another worktree registered in
`git worktree list` of `ctx.cwd`'s repo, when it shares the same `--git-common-dir` and has no `..` or symlink
component. Any git failure denies. Residual: every registered worktree of the repo is trusted for those
prefixes, the same ceiling as the hook; no per-delivery grant exists before review begins. The relation to
#1329 is the same as for the hook: shared identity primitives, earlier phase, no binding stamp. Bash and
ambient process writes have different boundaries: recognizable Bash Markdown write forms are blocked,
including doctrine paths; dynamic destinations, external scripts and ambient writes remain outside the
textual guard. Read-only Bash and writes to non-Markdown files retain their existing policy.

## Autonomy

With the `autonomy` key in `navori.config.json` (see [Autonomy](autonomy.md)), Pi receives:

- **`autonomy-guard`** on `bash` (`tool_call`, enforced, interactive, 10 s), registered only with the key. It ships in shadow: the shell form decides.
- **The file rules of the permission overlay** (#1970). A lane injected into the extension only with the key blocks `write`/`edit` to `~/.navori/autonomy/**` and asks the operator's typed confirmation for `.navori/flight-rules.json` and `navori.config.json`; the confirmation is refused in a child and without UI. The lane resolves the path as Pi does (`@`, `~`, `file://`, `..` before links). Without the key the extension is byte-identical.
- **With `mode: "orchestrated"`**, the `autonomia` block in `.pi/navori/orchestrator.md` and the `director` skill. The director channel is file-based: `navori director report` writes, `navori director inbox` reads; it is pull-only, so an idle Pi session is not woken.
- **`mode: "routine"`** is validated and grants nothing beyond `off`: the Pi behaviour of Spec 0065 is not shipped.

`doctor` warns when the key and `pi` are configured but `.pi/navori.json` lacks the `autonomy-guard` row or the extension lacks the lane; run `navori render --apply`. These are seatbelts: hard links into the store and a symlink swapped between the check and the write are out of reach of the lane.

## Doctor findings

When the engine is enabled, `navori doctor` reports these Pi findings. All are advisory: none changes doctor's
`ok`, and the extension already fails closed on each. An absent `pi` binary or an unreadable settings file is
nothing to check, not an error.

- **Unverified version**: the installed Pi is below the floor, a prerelease, or unparseable.
- **Powershell default**: the effective `defaultTools` (project `.pi/settings.json`, else user settings)
  selects `powershell`.
- **Foreign extensions**: project extension entries other than Navori's own, from `.pi/extensions/` and the
  project `extensions` setting.

## Navori subagents

Once the trusted project extension is loaded, Pi exposes the `navori_subagent` tool. Admitted roles and
their Pi tool lists (from `packages/cli/src/engines/pi/role-tools.ts`):

- `scout`: `read, grep, find, ls, write`
- `implementer`: `read, grep, find, ls, bash, edit, write`
- `reviewer`: `read, grep, find, ls, bash, write`
- `scribe`: `read, grep, find, ls, bash, edit, write`; admitted only when `harness.scribeOwnsMarkdown` is on, and then the implementer requires the `scribe` role to be enabled
- `auditor`: `read, grep, find, ls, bash, write`
- `architect`: `read, grep, find, ls, bash, write`; cannot dispatch nested subagents on Pi (`navori:if-not onPi`)
- `publisher`: not dispatchable; rendered with `tools: []` for the parent session to follow (see [Guards](#guards)). Known risk: on Pi it loses its tool limit; "does not edit code" is a text rule, mitigated by the commit/push gate and the managed-file block

The tool requires `role` and a non-empty `task`; `feature` is optional except for `reviewer`, which
requires an explicit Navori feature slug for its handoff check; `implementer`, `reviewer` and `scribe` all require `feature`. Role instructions and descriptions are
preserved. A role model comes from `models.piMap` (opus/sonnet/haiku as `provider/id`, e.g. `anthropic/claude-sonnet-5-5`, `ollama/llama3`); a tier without an entry inherits the selected Pi model. `models.codexMap` is not read by Pi. Each role has an explicit Pi tool list; missing or unknown mappings fail
closed rather than enabling default tools. Children never receive Pi MCP grants (see `child-mcp-grants`); the only
extra tools a role may hold are the read-only `navori_*` knowledge tools below.


### Model selection and failure diagnostics

- Role models come from `models.piMap` (`opus`, `sonnet`, `haiku` as `provider/id`; a `:thinking` suffix is allowed). A tier without an entry inherits the selected Pi model.
- Render and `navori doctor` warn when Pi is enabled, `models.codexMap` has at least one tier, and `models.piMap` is undefined. Setting `piMap` (even `{}`) silences the warning.
- Downgrade caveat: an older navori ignores `piMap` and reverts Pi roles to `codexMap`.
- A failed child reports `stopReason` and `errorMessage` (or `auto_retry_end.finalError`) plus a redacted, bounded stderr tail. The result also carries the additive `details.childStop {stopReason, errorMessage?}`. Exit 0 with `stopReason` `error` or `aborted` counts as a failure. Redaction is a floor, not a guarantee.
- A reviewer or scribe preflight denial appends the handoff failure detail.

## Approval relay

A headless child cannot approve an operation. When a child's Bash command claims human approval
(`--approved-by`) and is refused, the child sends the exact refused command to the parent over the Node
IPC channel. The parent validates each message: it must match the expected schema, be at most 8 KiB, and
the parent accepts at most 5 per child. Accepted requests are reported in `details.parentApprovals` of the
`navori_subagent` result, with a line in its content. The relay only reports; the refusal still stands.

Without IPC, the parent recovers the command from the `tool_execution_start` args of the same
`toolCallId`, and the call ends as an error, never as success. The model's Bash does not inherit the
channel.

## Child-end handoff validation

At dispatch the extension snapshots the child's canonical handoff: `impl_<feature>.json` for `implementer`, `review_<feature>.json` for `reviewer`. When the child ends, a handoff that is missing, or unchanged since the snapshot (same content and mtime), fails as stale.

- `implementer` runs `navori handoff check <feature> --for orchestrator`. A `head` warning also fails.
- `reviewer` runs `navori handoff check <feature> --produced-by reviewer --since <dispatch time>`. The sidecar and verdict must be valid, and the sealed evidence must check with the review begun at or after dispatch.

Any failure, including an unreadable check, returns `isError` with the reason and the child output (fail-closed). `scribe` is not validated at child end; only its `feature` requirement applies.

## Working without children

Some providers reject the child processes `navori_subagent` starts, or bill them differently from the
interactive session. The failed child then reports the provider's `errorMessage`. Two supported routes:

- **Map the roles** to a provider that accepts child processes with `models.piMap` (for example an API key,
  or a local model), then run `navori render`.
- **Run each role in its own interactive Pi session.** The parent session produces; the user opens a
  second `pi` in the same worktree for the reviewer, which follows `.pi/agents/reviewer.md` and writes its
  report. Gates that need a separate reviewer are operator
  attestations: the user states that a different session reviewed, with distinct producer and reviewer
  labels. Navori cannot verify that independence.

Acceptance evidence does not depend on children: the parent's built-in bash records it. Start Pi at the
root of the checkout that holds the workplan (a worktree included), because evidence is recorded against
the session's working directory. From a session at the main checkout, a criterion of a linked worktree
counts only when run as `cd <absolute worktree root> && <exact command>` (see
[Parallel sessions](#parallel-sessions)).

## Parallel sessions

Children run in the parent session's checkout; `navori_subagent` cannot point them at another one (#1543).
Two sessions in one checkout share its branch, its `.navori/state/` (workplans, handoffs, receipts) and its
gate cache, and a branch switch in one moves the other. Rule: **one session, one worktree, from the start.**

- Create the worktree before starting the session and start Pi at its root:

  ```sh
  git worktree add -b <branch> .claude/worktrees/<name> origin/<base>
  cd .claude/worktrees/<name> && bun install && pi
  ```

  The session's children, handoffs, receipts and gates then all resolve to that worktree: `.navori/state/`
  is per checkout, and `navori receipt check|ci` correlates a review with the checkout it runs in.
- Keep the main checkout for reviewing and merging; do not start a working session there.
- If a session at the main checkout does work in a linked worktree under `.claude/worktrees/` (#1575),
  `navori_subagent` checks the plan gate and handoffs in the checkout that holds the feature's state: the
  session's own checkout when only it has it, or the one linked worktree that does. The session checkout
  plus a worktree, or two worktrees, block the dispatch, and the message says which copy is extra. Children still start at the main checkout and get the absolute handoff path. Run
  acceptance criteria as `cd <absolute worktree root> && <exact command>`: any other shape records no
  evidence.
- `worktree-reclaim` removes a worktree only when it is clean, pushed and its PR is merged (see
  [Session lifecycle](#session-lifecycle)); the next task starts in a new one.
- A global `navori` linked to a checkout's `packages/cli/dist` (as in navori's own repo) runs that build
  from every worktree. Rebuild it after each pull of `<base>` in that checkout:
  `bun run --filter navori build`.

## Limits and headless runs

- Children are limited to one level, three concurrent processes, and ten minutes each.
- Child output is truncated to 64 KiB; the truncation is reported, not treated as cancellation.
- Cancellation sends `SIGTERM` and escalates to `SIGKILL` after five seconds. Descendants that outlive
  the leader are also escalated.
- The child does not register another `navori_subagent` tool.
- Headless children cannot approve operations. The extension refuses approval requests from a child and
  returns the command to the parent session so the user can approve it there. Trust is not approval: a
  child receives process-scoped `--approve` only after the trusted parent has loaded the extension.
- These limits, tool lists, and `--no-mcp` do not create an OS sandbox. Child processes inherit the
  user's environment, filesystem and network authority, and Pi agent directory. The same holds for the
  knowledge tools: `bash` in a child still reaches the `codegraph` and `engram` CLIs, `engram save` included.


## Knowledge tools in children

Children keep `--no-mcp`, so codegraph and engram are not reachable through Pi's MCP. The Navori extension
registers three read-only tools inside a child instead, only for roles that hold them:

| Tool | Backed by | Roles |
|---|---|---|
| `navori_codegraph_explore` | `codegraph serve --mcp --no-watch -p <cwd>` (`CODEGRAPH_MCP_TOOLS=explore`) | scout, implementer, reviewer, auditor, architect |
| `navori_mem_search` | `engram mcp --tools=mem_search,mem_get_observation` | scout, implementer, reviewer, auditor |
| `navori_mem_get_observation` | same engram server | scout, implementer, reviewer, auditor |

The scribe gets none; the publisher runs in the parent, so it needs no grants. No role gets `mem_save` or any other write tool: grants are the roles'
Claude grants (core agent `tools:` plus the enabled plugin's `skills[].mcpTools`) intersected with a closed
read-only table, and only for an enabled plugin. The names carry the `navori_` prefix so they never collide
with the native `mem_*` tools of a user-installed `gentle-engram` package (`engram setup pi`).

How it works: the extension starts each server lazily on the first call, with a fixed argument list (no model
text ever reaches it) and a filtered environment, speaks MCP over stdio, refuses any tool outside the closed
list before it reaches the server, bounds the output by bytes, and stops the server when the session shuts down.
A missing `codegraph` or `engram` binary, or a missing codegraph index, is a clear tool error and the role
continues with `read`/`grep`/`find`. The tools are registered only in children, never in the parent session, and
there is no Pi-only switch: disable the plugin to remove them.

Limits, stated plainly:

- This is a ceiling the model sees, not isolation. `bash` in a child still reaches the `codegraph` and `engram`
  CLIs (`engram save` included) and children inherit the parent's environment.
- codegraph runs with `--no-watch`, so up to three children never auto-sync one SQLite index at once. The index
  can therefore be stale relative to the child's own edits; re-read edited files directly.
- Without its own `.codegraph/` in a worktree, the server resolves the index from a parent directory.
- A user-installed `gentle-engram` package still loads in children. Its native `mem_*` tools are filtered out by
  `--tools`, but its hooks still run. Navori does not pass `--no-extensions`; that is the user's choice.

## Live comparison with Claude

The M5 reader links confirmed Pi children to their invocation IDs and preserves failures after spawn.
M6 adds `navori audit --by-engine --published-from <bare>`: unavailable Git or transcript evidence stays
unavailable, and missing minimum observations produce `inconclusive`. Correlation is descriptive;
it does not grant actor authority or establish an independent reviewer.

The repository's developer-only driver is [scripts/bench/run-live.ts](../scripts/bench/run-live.ts).
It prepares two real Git checkouts from the same fixture, 60 search files, one local bare remote,
and a local `gh` test double. Its `auth status` preflight explains that local publication requires no
GitHub authentication; it neither reads credentials nor authenticates against GitHub. Unsupported
commands still exit with status 64. The fixture uses `npm test` as the safe gate command; the package's test
script runs `node --test` without dependencies. Published refs are `claude/benchmark` and `pi/benchmark`.
The Git configuration and templates are local to the fixture. Native engines still retain their normal
filesystem/network access and native permissions; this driver is not an OS sandbox.

Preparation does not start a model:

```bash
bun scripts/bench/run-live.ts prepare
```

Copy the returned physical `root` into `NAVORI_BENCH_ROOT`. After obtaining separate authorization for
the accounts, models and spending budget, launch one engine from the operator's own POSIX terminal:

```bash
NAVORI_LIVE_BENCH=1 bun scripts/bench/run-live.ts launch --root "$NAVORI_BENCH_ROOT" --engine claude --model sonnet
NAVORI_LIVE_BENCH=1 bun scripts/bench/run-live.ts launch --root "$NAVORI_BENCH_ROOT" --engine pi --model provider/model
```

Run them sequentially. The driver requires native `--session-id` support (observed in Claude Code
2.1.309 and Pi 1.3.0); this observation does not expand the runtime admissions verified by the pinned
SDK tests. Claude's fixture roles use Sonnet; Pi inherits the explicit selected provider/model.
The execution flag is not a monetary cap. The operator controls native approvals and the authorized
spending limit. MCP tools are disabled for this comparison; native security settings remain active.

While the parent is open, use another terminal to obtain the next exact prompt:

```bash
bun scripts/bench/run-live.ts task --root "$NAVORI_BENCH_ROOT" --engine claude --task 2
```

Repeat for tasks 3–5 and for Pi, pasting each returned prompt into that engine. Task 2 activates the
existing failing pagination test in **tracked bytes**, invalidating task 1's cached gate. During task 5,
run `/compact` when the parent pauses, then send another turn. Exit each parent after its five tasks.
The driver never supplies approval responses and never uses a permission-bypass flag.

```bash
bun scripts/bench/run-live.ts collect --root "$NAVORI_BENCH_ROOT"
```

Collection runs `navori audit --by-engine --published-from` against this run's private audits directory
(`NAVORI_AUDITS_ROOT`), without `--all-repos`, because the audit reader rejects that flag together with
`--by-engine`. The scoped cohort admits only the session headers allocated to this run. Native source
verification remains with the audit reader.
Partial observations retain their metrics and failures; missing stage labels cannot earn `pass`.
Labels do not prove task execution. `comparisonVerification: unverified` keeps operator verification
of the five real tasks and actual models separate from the K1 metric result.
No launched models or missing sources yield `inconclusive`.
Record the real result, native versions, actual resolved models and scripted parity results in
`specs/0053-pi-igualar-claude/evals.md`. The comparison has n = 1, permits different models, and does
not equate correlated approval with independent review. Local preparation is not the live acceptance.

The partial live result (Claude Code only, Pi not run, `inconclusive`, no parity claim) is recorded in
[evals.md](../specs/0053-pi-igualar-claude/evals.md).

## Parity inventory

`PI_PARITY` (`packages/cli/src/engines/shared/pi-parity.ts`) lists every unit Navori emits for other
engines (core hooks, shared permission rules, plugin manifest pieces) and what Pi gives for it today.
Each row has one state:

- `enforced`: blocks or requires something Pi cannot skip by itself. A textual-policy row that blocks
  is a seatbelt, not a sandbox (Pi has no permission system), and must list its bypass classes.
- `advisory`: informs without blocking, or covers only part of the shape.
- `unsupported`: a gap, with its reason.
- `n/a`: the unit does not apply to Pi, with the reason.

A unit without a row fails the inventory test (`pi-parity.test.ts`), which names it. A row stays
`unsupported` until the change that implements it flips it together with its code and tests.

<!-- pi-parity:start -->
<!-- Generated from `PI_PARITY` (`packages/cli/src/engines/shared/pi-parity.ts`). Do not edit by hand: `first-class-e2e.test.ts` pins it. -->

Bypass classes of every seatbelt row (a seatbelt is a textual check, not a sandbox):

- sh -c / eval / xargs / obfuscated command
- a script written to disk and then executed
- pi --no-extensions outside the covered form
- write-capable MCP tools of the parent (mcp__github__*)
- third-party extensions that mutate the tool input after the Navori handler

| Unit | State | Class | Boundary |
|---|---|---|---|
| `hook:audit-mode-close` | advisory | — | seals only a log that already exists (opened by `audit-mode-trigger`), so it is a no-op until one is started. Failures are silent |
| `hook:audit-mode-trigger` | advisory | — | the shared hook script is not run: the extension calls `navori audit --start` itself. An untagged arm is repo-wide, so a concurrent Claude or Codex session may consume it first. Children never start a log; failures are silent |
| `hook:bash-outcome-watch` | advisory | control `repeat-failure-advice` | — |
| `hook:comment-draft-confirm` | enforced | seatbelt (bypass classes above) | a body that is inline or unreadable is shown only as the command; stdin (`-F -`) bodies and a path built by the shell (`$VAR`, `$(…)`) are not shown. A window remains between the check and the exec. Indirect shell forms bypass it |
| `hook:engram-write-guard` | n/a | — | Codex-only: Pi children run with `--no-mcp` and are never granted an engram write tool (only the read-only navori_mem_* tools, see the engram plugin-skill rows); bash still reaches the engram CLI, which no Pi control guards |
| `hook:general-purpose-confirm` | unsupported | control `general-purpose-confirm` | — |
| `hook:guard-destructive` | enforced | seatbelt (bypass classes above) | textual policy over the command string: the destructive rules of the shared script, its PII-egress lane (a `curl`/`wget` request to an external host that carries the git email or a `NAVORI_PERSONAL_IDS` entry; never echoes either), the shared `deny` permission rules, writes to the Pi control plane (`.pi/navori/**`, `.pi/extensions/**`, `.pi/settings.json`, `.pi/navori.json`) and `pi --no-extensions`. The shared `ask` rules answer `ask` (their own row) |
| `hook:implementer-no-markdown` | enforced | control `markdown-ownership` | Shared script via tool_call for child bash/edit/write when scribeOwnsMarkdown is enabled. Edit/write retain AI-doctrine exceptions; Bash is a textual seatbelt, not a sandbox: dynamic destinations, external scripts, ambient writes and unrecognized runners remain outside it. |
| `hook:managed-drift-watch` | advisory | — | never blocks, and only sees blocks with a hash marker (AGENTS.md, skills, hook copies); the extension, manifest and role files have no per-block hash and are protected by the guard and the edit/write lane instead. A drift it cannot evaluate is silent |
| `hook:master-accept-confirm` | enforced | seatbelt (bypass classes above) | covers `navori master accept` and `master reject`, and direct writes to `navori/acceptance`; the v1 write forms no longer write; indirect shell forms (`sh -c`, a script on disk) bypass it. The confirmation is a seatbelt, not a sandbox |
| `hook:master-plan-context` | advisory | control `master-plan` | — |
| `hook:model-advisor` | unsupported | — | A Pi port needs a Pi mode in the script and a binding; not planned (the model is chosen with `/model` and passed to children, spec 0047 R17) |
| `hook:pii-egress-guard` | n/a | — | Claude-only: it guards WebFetch and WebSearch, which Pi does not have. Pi's `bash` is covered by the PII-egress lane inside guard-destructive (its row) |
| `hook:plan-gate` | enforced | control `plan-gate` | — |
| `hook:pr-publisher-confirm` | enforced | seatbelt (bypass classes above) | installed only when the publisher role is enabled; a body that is inline or unreadable is shown only as the command. Indirect shell forms bypass it |
| `hook:quality-gate-pre-commit` | enforced | seatbelt (bypass classes above) | only with `qualityGate.fast` configured (no row otherwise, as in Claude and Codex); the result holds for the working tree at that moment. Indirect shell forms (`sh -c`, a script on disk) bypass it; a hook outside the agent (the user's own terminal) is not seen |
| `hook:role-guard` | n/a | — | Codex-only: Claude and Pi restrict roles by their tool allowlist, not a hook (HOOK_ENGINES) |
| `hook:routing-watch` | advisory | — | at most one note per session; never blocks; errored results are not forwarded, so a failed write or a refused `navori_subagent` is neither work nor delegation; like Claude it needs Pi started at the repository root, and the bash lane counts only redirect/tee/sed -i writes |
| `hook:session-start-context` | advisory | — | context only, not a boundary; the injection is skipped on any error |
| `hook:stop-verify-reminder` | advisory | — | never blocks and never sets `continue`, so no extra model request; one reminder per agent run; a failure shows nothing |
| `hook:subagent-no-background` | enforced | seatbelt (bypass classes above) | textual policy over the command string, children only: the parent may background work |
| `hook:subagent-stop-handoff` | enforced | control `handoff-shape` | — |
| `hook:worktree-reclaim` | advisory | — | same bar as Claude (clean, pushed, merged PR) plus: a worktree with ignored files under `.navori/state/` is kept. Pi creates no worktrees; a SIGKILL fires no event and the next close sweeps. Failures are silent |
| `permission-rule:class:allow-not-translated` | n/a | — | Pi has no permission system, so there is no allow list to translate (same as Codex) |
| `permission-rule:class:bash-ask` | enforced | seatbelt (bypass classes above) | token prefixes: a pattern with an inner wildcard is dropped and a `*` glued to the last token is narrowed to the exact token (`git clean -f*` asks for `git clean -f`, not `-fd`); a block rule wins over a question |
| `permission-rule:class:bash-deny` | enforced | seatbelt (bypass classes above) | token prefixes: a pattern with an inner wildcard or a non-Bash entry is dropped (its own row); a `*` glued to the last token is narrowed to the exact token |
| `permission-rule:class:prompt-amendment` | n/a | — | Codex-only persistent 'do not ask again' amendment; Pi has no prompt rules |
| `permission-rule:dropped:Agent(orchestrator)` | n/a | — | Pi's roster has no orchestrator role to dispatch, so there is nothing to forbid |
| `permission-rule:narrowed:Bash(git branch --delete*)` | enforced | seatbelt (bypass classes above) | family git-destructive-prefix: the prefix matches only the literal target (a glued trailing * is narrowed to the exact token) |
| `permission-rule:narrowed:Bash(git clean -d*)` | enforced | seatbelt (bypass classes above) | family git-destructive-prefix: the prefix matches only the literal target (a glued trailing * is narrowed to the exact token) |
| `permission-rule:narrowed:Bash(git clean -f*)` | enforced | seatbelt (bypass classes above) | family git-destructive-prefix: the prefix matches only the literal target (a glued trailing * is narrowed to the exact token) |
| `permission-rule:narrowed:Bash(git push --force*)` | enforced | seatbelt (bypass classes above) | family git-push-force: the prefix matches only the literal target (a glued trailing * is narrowed to the exact token) |
| `permission-rule:narrowed:Bash(git reset --hard*)` | enforced | seatbelt (bypass classes above) | family git-destructive-prefix: the prefix matches only the literal target (a glued trailing * is narrowed to the exact token) |
| `permission-rule:narrowed:Bash(git stash clear*)` | enforced | seatbelt (bypass classes above) | family git-destructive-prefix: the prefix matches only the literal target (a glued trailing * is narrowed to the exact token) |
| `permission-rule:narrowed:Bash(git stash drop*)` | enforced | seatbelt (bypass classes above) | family git-destructive-prefix: the prefix matches only the literal target (a glued trailing * is narrowed to the exact token) |
| `permission-rule:narrowed:Bash(mkfs*)` | enforced | seatbelt (bypass classes above) | family mkfs: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force --recursive $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force --recursive --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force --recursive /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force --recursive ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -R $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -R --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -R /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -R ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -r $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -r --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -r /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --force -r ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive --force $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive --force --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive --force /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive --force ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive -f $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive -f --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive -f /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive -f ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm --recursive ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R --force $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R --force --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R --force /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R --force ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R -f $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R -f --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R -f /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R -f ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -R ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -Rf $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -Rf --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -Rf /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -Rf ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f --recursive $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f --recursive --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f --recursive /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f --recursive ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -R $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -R --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -R /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -R ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -r $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -r --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -r /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -f -r ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fR $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fR --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fR /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fR ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fr $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fr --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fr /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -fr ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r --force $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r --force --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r --force /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r --force ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r -f $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r -f --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r -f /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r -f ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -r ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -rf $HOME/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -rf --no-preserve-root*)` | enforced | seatbelt (bypass classes above) | family rm-no-preserve-root: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -rf /*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `permission-rule:narrowed:Bash(rm -rf ~/*)` | enforced | seatbelt (bypass classes above) | family rm-recursive-root-home: the prefix matches only the literal target; the numbered rules of the same script (root/home/system rm, --no-preserve-root, mkfs variants) block the other spellings |
| `plugin-hook-extension:tgrep/tgrep-search-lane` | enforced | seatbelt (bypass classes above) | textual seatbelt over grep/rg segments; fails open (audited as fail-open) while the index is unavailable |
| `plugin-managed:acli/acli-protocol` | advisory | — | Pi writes the AGENTS file (with includePluginBlocks) only when neither Codex nor agents-md owns it; then that owner's output stands. The block is prose: Pi reads it, nothing enforces it |
| `plugin-managed:codegraph/codegraph-search-v2` | advisory | — | Pi writes the AGENTS file (with includePluginBlocks) only when neither Codex nor agents-md owns it; then that owner's output stands. The block is prose: Pi reads it, nothing enforces it |
| `plugin-managed:tgrep/tgrep-search-v2` | advisory | — | Pi writes the AGENTS file (with includePluginBlocks) only when neither Codex nor agents-md owns it; then that owner's output stands. The block is prose: Pi reads it, nothing enforces it |
| `plugin-mcp-server:codegraph` | advisory | — | configured is not connected: --no-mcp, -builtin:mcp and extensions replacing the native MCP are not detected; only server names and `enabled` are read. Navori never writes Pi MCP config |
| `plugin-mcp-server:engram` | advisory | — | configured is not connected: --no-mcp, -builtin:mcp and extensions replacing the native MCP are not detected; only server names and `enabled` are read. Navori never writes Pi MCP config |
| `plugin-script:tgrep/guard-search-routing.sh` | enforced | seatbelt (bypass classes above) | content search (grep/rg) only; fails open when tgrep is missing, its server is not running or no index exists |
| `plugin-settings:acli` | n/a | — | only `allow` rules: Pi has no permission system and does not translate allow, as Codex |
| `plugin-settings:codegraph` | n/a | — | only `allow` rules: Pi has no permission system and does not translate allow, as Codex |
| `plugin-settings:engram` | n/a | — | only `allow` rules: Pi has no permission system and does not translate allow, as Codex |
| `plugin-settings:gh` | n/a | — | only `allow` rules: Pi has no permission system and does not translate allow, as Codex |
| `plugin-settings:tgrep` | n/a | — | only `allow` rules: Pi has no permission system and does not translate allow, as Codex |
| `plugin-skill:acli/acli-comment-channel-publisher` | advisory | — | guidance only, nothing enforces it; with the publisher role disabled no role file exists and the prose is not rendered |
| `plugin-skill:codegraph/codegraph-access-v2-architect` | advisory | — | a ceiling the model sees, not isolation: bash still reaches the codegraph and engram CLIs (engram save included) and children inherit the parent's env; codegraph runs --no-watch, so its index is stale after the child's own edits; a missing binary or index is a tool error; a user-installed gentle-engram extension still loads in children (its mem_* tools stay filtered by --tools) |
| `plugin-skill:codegraph/codegraph-access-v2-auditor` | advisory | — | a ceiling the model sees, not isolation: bash still reaches the codegraph and engram CLIs (engram save included) and children inherit the parent's env; codegraph runs --no-watch, so its index is stale after the child's own edits; a missing binary or index is a tool error; a user-installed gentle-engram extension still loads in children (its mem_* tools stay filtered by --tools) |
| `plugin-skill:codegraph/codegraph-access-v2-implementer` | advisory | — | a ceiling the model sees, not isolation: bash still reaches the codegraph and engram CLIs (engram save included) and children inherit the parent's env; codegraph runs --no-watch, so its index is stale after the child's own edits; a missing binary or index is a tool error; a user-installed gentle-engram extension still loads in children (its mem_* tools stay filtered by --tools) |
| `plugin-skill:codegraph/codegraph-access-v2-orchestrator` | advisory | — | Pi writes the sub-block into `.pi/navori/orchestrator.md` (an ownedPaths entry), which the extension injects into the parent's system prompt only; a child never receives it, and if the file is missing or unreadable the extension warns once and the session runs without it. With Codex configured the block stays in Codex's AGENTS.md instead. The block is prose: Pi reads it, nothing enforces it |
| `plugin-skill:codegraph/codegraph-access-v2-reviewer` | advisory | — | a ceiling the model sees, not isolation: bash still reaches the codegraph and engram CLIs (engram save included) and children inherit the parent's env; codegraph runs --no-watch, so its index is stale after the child's own edits; a missing binary or index is a tool error; a user-installed gentle-engram extension still loads in children (its mem_* tools stay filtered by --tools) |
| `plugin-skill:engram/engram-auditor-extension` | advisory | — | a ceiling the model sees, not isolation: bash still reaches the codegraph and engram CLIs (engram save included) and children inherit the parent's env; codegraph runs --no-watch, so its index is stale after the child's own edits; a missing binary or index is a tool error; a user-installed gentle-engram extension still loads in children (its mem_* tools stay filtered by --tools) |
| `plugin-skill:engram/engram-implementer-extension` | advisory | — | a ceiling the model sees, not isolation: bash still reaches the codegraph and engram CLIs (engram save included) and children inherit the parent's env; codegraph runs --no-watch, so its index is stale after the child's own edits; a missing binary or index is a tool error; a user-installed gentle-engram extension still loads in children (its mem_* tools stay filtered by --tools) |
| `plugin-skill:engram/engram-orchestrator-extension` | advisory | — | Pi writes the sub-block into `.pi/navori/orchestrator.md` (an ownedPaths entry), which the extension injects into the parent's system prompt only; a child never receives it, and if the file is missing or unreadable the extension warns once and the session runs without it. With Codex configured the block stays in Codex's AGENTS.md instead. The block is prose: Pi reads it, nothing enforces it |
| `plugin-skill:engram/engram-reviewer-extension` | advisory | — | a ceiling the model sees, not isolation: bash still reaches the codegraph and engram CLIs (engram save included) and children inherit the parent's env; codegraph runs --no-watch, so its index is stale after the child's own edits; a missing binary or index is a tool error; a user-installed gentle-engram extension still loads in children (its mem_* tools stay filtered by --tools) |
| `plugin-skill:gh/gh-comment-channel-publisher` | advisory | — | guidance only, nothing enforces it; with the publisher role disabled no role file exists and the prose is not rendered |
<!-- pi-parity:end -->

## Cycle commands

The verified cycle, in order:

1. `navori render` then `navori render --apply` to install the Pi resources.
2. Start Pi in the trusted project. Navori context (AGENTS.md and the operational snapshot) loads at startup.
3. `navori plan update <feature> --decision approved --date <YYYY-MM-DD>` approves the workplan and refreshes
   the acceptance index the extension reads. `navori plan render <feature>` rewrites the workplan Markdown and
   also writes the acceptance index. If the index has no line for the feature, acceptance evidence fails with
   the error `run navori plan render <feature>, then rerun the command`.
4. Dispatch roles with `navori_subagent` (`role`, `task`, and `feature` where required).
5. Acceptance commands run through Pi's built-in bash. When `PI_SESSION_ID` is set, the host records each
   observed exit as evidence.
6. `navori plan update <feature> --progress <ID>=cumplido --json` closes a criterion only with recorded
   evidence. Without it the command exits non-zero and names the criterion.
7. Disable with `navori render --apply --prune` after changing `engines`. Only Navori-owned resources are
   pruned; foreign files and work product survive.

## Credential-free e2e result

Executed by automation with `bun run --cwd packages/cli test src/engines/pi/__tests__/first-class-e2e.test.ts`
on the pinned Pi 1.4.0 runtime. The test runs the compiled CLI (render, approved plan, `plan update`), the
real Pi SDK agent loop and tool pipeline in process, real `pi` child processes spawned by the rendered
extension, Pi's built-in bash and write tools, git, and the filesystem. It covers install, approval
without UI, denial, a >256 KiB child stream, implementer/scribe/reviewer dispatch on the parent's model,
evidence recording, the receipt, upgrade, and disable.

Limits, stated rather than hidden:

- No live model. The faux provider proves the pipeline, never model compliance.
- No TUI or RPC process. The parent runs in process, approval is driven through Pi's real extension runner
  with a stub `ui.input`, so dialog rendering is not exercised.
- "Receipt" is the shared `plan update ... cumplido` closure over the host-recorded evidence.
- No live OAuth. No real credentials are read, stored, or used.

## Not executed by automation

- **Always-on context comparison (RED/GREEN, live model)**: not executed. Design requires it
  (see [design.md](../specs/0047-pi-first/design.md)); it is pending.
- **Live-model smoke**: partial, see [evals.md](../specs/0047-pi-first/evals.md). The manual smoke has
  confirmed startup context loaded from `AGENTS.md` and an implementer dispatch via `navori_subagent`. It
  has not yet covered anything beyond that. The pending 0048 live smoke is recorded in
  [evals.md](../specs/0048-pi-paridad/evals.md).
- **Closure in a live Pi session**: not executed.

## Native MCP and project trust

Pi provides native MCP support, including user-level servers in `~/.pi/agent/mcp.json` and
project-level servers in `.pi/mcp.json`. Project resources are trust-gated by Pi. Review the
project before granting trust; see Pi's [MCP configuration](https://pi.dev/docs/latest/mcp),
[settings](https://pi.dev/docs/latest/settings), and [security and trust](https://pi.dev/docs/latest/security)
guides.

Navori preserves both user- and project-owned MCP configuration. It does not create or migrate
either file, add an MCP server, change Pi's `builtin:mcp` setting, or install a separate MCP
extension. Configure servers through Pi's native mechanism and keep credentials out of project
configuration.

Trust is an explicit Pi decision. Navori does not auto-approve the parent project or use `-e` to bypass
trust.

## MCP diagnosis for plugins

A plugin that declares an MCP server is checked against Pi's native MCP config. The check is read-only
and advisory: it reads `${PI_CODING_AGENT_DIR:-~/.pi/agent}/mcp.json` and `.pi/mcp.json`, and records only
server names, `enabled`, and whether an entry defines a transport (`command`, `url`, or `type`). It never
copies values such as env or tokens, and it never writes either file. Server names match with `-` and `_`
treated as equivalent. A project entry that defines a transport replaces the global entry of the same name;
an entry that only sets `enabled` toggles the global one.

At render time, a server that is not configured or is disabled produces a warning with the action
`pi mcp add <id> -- <command> <args...>`. A server enabled only in `.pi/mcp.json` also produces a warning,
which says it takes effect only if the project is trusted. If the file is not valid JSON, the warning is a fixed message
that names the path and never the parser's text.

At session start, the parent Pi extension repeats the check. If a server is enabled only in
`.pi/mcp.json` and the project is not trusted (`ctx.isProjectTrusted()`), it shows one notice for that
session start that the server is not effective until the project is trusted (`/trust`). The check is
silent on failure and does not run in child sessions.

The diagnosis reports a server as configured, not connected. It cannot detect `--no-mcp` or an MCP
extension that replaces Pi's MCP support.

## ChatGPT Plus/Pro OAuth

Pi owns the ChatGPT subscription OAuth flow and credentials. Start Pi interactively in the trusted
project, run `/login openai-codex` (or `/login` and choose the OpenAI ChatGPT Plus/Pro subscription
option), then use `/model` to select an available `openai-codex` model and send a harmless prompt.
See Pi's [provider authentication guide](https://pi.dev/docs/latest/providers) and
[model guide](https://pi.dev/docs/latest/models).

Navori does not read, copy, generate, refresh, or log Pi's `auth.json` and does not silently fall
back to an OpenAI API key. If authentication fails, use Pi's `/login` flow; do not provide
credentials to Navori. Automated runtime tests are credential-free; account authentication is a
manual user smoke test.

## Manual smoke

The live smoke is the only evidence that the TUI dialog renders and that the model complies with the
contract. The credential-free e2e proves neither. Run it in a project whose Pi resources you trust, and
record each step in [evals.md](../specs/0048-pi-paridad/evals.md).

1. Check `pi --version`; it must be 1.4.0 or newer.
2. Start Pi interactively and run `/login`, selecting the `openai-codex` ChatGPT Plus/Pro subscription
   login. Navori does not inspect credential files.
3. Run `/model` and select the model the children will use.
4. Run `navori render --apply`.
5. Approve the plan: `navori plan update <feature> --decision approved --date <YYYY-MM-DD>`.
6. Implementation: dispatch the `implementer` with `navori_subagent`; its handoff must validate.
7. Scribe docs: dispatch the `scribe` for the documentation.
8. Review: dispatch the `reviewer` with the feature.
9. Commit and push through the quality gate.
10. Confirm the PR in the TUI dialog, and check the body shown in the dialog.
11. Close the criterion: `navori plan update <feature> --progress A<n>=cumplido`. It succeeds only with
    recorded evidence.

Current status: the live smoke ran on 2026-10-12 with Pi 1.1.0 (run 4, GREEN; runs 1–3 were RED and fixed by #1301/#1302). It has not yet been repeated on the tested Pi 1.4.0. Evidence is in [evals.md](../specs/0048-pi-paridad/evals.md).

See the [Pi engine specification](../specs/0040-pi-engine/requirements.md) and the
[Pi first specification](../specs/0047-pi-first/requirements.md) for requirements and
implementation/review status.
