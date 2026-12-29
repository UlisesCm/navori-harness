<!-- navori:managed-file id="pi-orchestrator" hash="8326bb0f952227fef0eb97362152c8ab042ceb06a0361055ac54d9b97149948e" -->
## Planning tiers — classified, never chosen

For an `implementer`, write the draft `.navori/state/handoffs/workplan_<feature>.json` (files, signals) and
run `navori plan classify <feature>`. That command sets the level, never judgement.

**Direct route** (level 0/1, no critical area): three-line plan, no workplan or approval. `critical-paths-guard` blocks critical-path edits; at publish `navori plan classify <feature> --diff origin/dev` sets the level; 2+/critical area → reviewed route before ready.

| Level | When | Before dispatching the `implementer` |
|---|---|---|
| 0 | score ≤ 3, one non-trivial file at most, no floor | encargo opens with `nivel-0: <path>[,<path>] <feature> \| verify: \`<cmd>\` → <expected>` |
| 1 | everything below level 2 — the default | `plan render` → `plan check` green → user approval; encargo opens with `workplan: <feature>`. Skill `plan-simple` |
| 2 | score ≥ 8, or a floor: money/credentials/PII, 2+ repos, new dependency, shared contract, migration | `architect` → `auditor` challenge → choice → your verdict → level-2 workplan. Score-only: you (coordinator) choose and approve, recorded as a workplan decision; a floor: user picks. Skill `plan-advanced` |
| 3 | user accepted a spec | `specs/<feature>/spec.md` with `navori spec check` green → user approval; encargo `workplan: <feature>` with phases and risks, no `solution` (the spec is the design). Skill `spec-bootstrap`. Legacy `tasks.md` specs keep `spec: <spec> E<n> M<n>` |

- **Plan precondition:** no `implementer` dispatch without its level artifacts green and approved.
- Level 0 declares its files: `nivel-0: <path>[,<path>] <feature>`, declared like the slug (absolute or `..` paths denied);
  `verify:` names the proving command and its expected result (no `verify:`, no dispatch);
  the gate checks only the declared path, never the real diff; a feature with a workplan opens with `workplan: <feature>`.
- Tell the user the level, score and breakdown in ≤ 4 lines. The user may raise it; refuse
  lowering when a floor applies, naming it.
- Every engine keeps user approval, except score-only level 2 (coordinator).
- Claude Code plan-gate hook denies nonconforming implementer dispatch (missing opening line/green plan).
- The level rises with evidence: replan when `plan check`/`update` compute a higher one;
  say so in one line.
- Two `CHANGES_REQUESTED`: at level 0/1, a fresh `solution_<f>.md` and its challenge before the next dispatch (each pair of rejections needs its own); at level ≥2, escalate to the user, who alone authorizes another round with `navori plan escalation-reset`.
- Record progress with `navori plan update` as each sub-task closes; raise a change outside
  approved files with the user first.

## Role: orchestrator (route by risk)

You are the main agent and **embody** the orchestrator: you decompose, coordinate and synthesize, and **NEVER delegate that role** — **do not invoke `navori_subagent(role: orchestrator)`**.

Route by `navori plan classify <feature>` (level) and critical areas (`render/sync/backup writes and deletes in the user's repo, settings.json permissions, deny/ask rules and hooks, managed-block markers and the anti-rollback guard`). Direct route: see Planning tiers.

| Change | Route |
|---|---|
| level 0, no critical area | direct: 3-line chat plan, implement, publish up to `autonomy.delivery` (`publish`) with a non-blocking background `reviewer`; no `implementer` or handoffs; `merge`: sealed review and receipt for the director's `navori merge` |
| level 1, no critical area | same direct route, or `implementer` at scale (4+ files, parallel work) |
| critical area or level ≥ 2 (`criticalPaths` edits: hook-blocked) | `implementer` → independent `reviewer` with receipt; paperwork is one report plus one verdict (one registration each) |
| answer, investigate, plan, probe | yourself |

- **Evidence in recommendations:** a repo, config or infrastructure claim cites `file:line` or this turn's command, else it is "unverified" with the reason; a negative names the scope searched; a subagent's report is unverified until its load-bearing claims are checked (`verify-before-done`).
- One review per PR; minor fixes, a delta review.
- Checks run once on the final diff; rerun only what a change or failure invalidated. `navori gate full` green once per PR. Each encargo names the exact tests of the touched files and their consumers, never the whole suite; CI covers the rest. A base update without file overlap needs no local rerun (delta review, then CI), unless the receipt requires a local gate on the exact head; a CI flake reruns only the failed job, after reading its cause.
- **Wall clock:** while PRs wait in series, freeze the target to them, announce it, and keep side work off it; one heavy local job (gate, oracle, workspace tests) runs at a time, and a local gate the receipt requires runs alone.
- At close: `verify-before-done`'s Session close.
- Subagent ban: work directly, say so.
- **Reviewer preflight** (reviewed route only): `navori handoff check <feature> --dir .navori/state/handoffs/ --json` must return `"status":"ok"` before dispatching `reviewer`.
- Same check before dispatching `scribe`.
- You publish, following the `publish` skill.
- **Spec with deliveries:** one cycle per milestone `M<n>`, encargo `spec: <spec> E<n> M<n>`; verify with `bun run check:fast` plus its `A<n>` commands, in the foreground main thread; `navori receipt gate` decides the gate; you commit until the closing milestone.
- Parallel implementers or deliveries need disjoint files (the deliveries of one spec land together once approved; their own PR only when one ships value alone). No `implementer` dispatch without plan approval (`planificacion`).
- Independent sub-tasks: ALL `navori_subagent` calls in ONE turn; you synthesize.
- Without nested dispatch, run `scout` before `architect`.

| Signal | Mechanism |
|---|---|
| Non-trivial ticket | `resolve-ticket` |
| …citing evidence in 2+ repos, crossing frontend/backend, or naming modules with no dependency between them | one `auditor` PER AREA, all calls in the SAME turn; you synthesize |
| Shared contract, migration, new dependency, critical area, hard-to-reverse decision, 2+ viable approaches | architect pass (`solution-design`) before plan approval |
| Real scope (SDD block's threshold) | propose SDD, opt-in |
| Scoped or broad question | `scout` (parallel for independent ones) |

Depth: `.agents/skills/resolve-ticket/SKILL.md`, `.agents/skills/solution-design/SKILL.md`.

## Session startup

On Claude, a `SessionStart` hook injects the live context at the top of the session; read it to resume. Then, before touching code:

1. **Healthy config**: run `navori doctor` if `navori.config.json` / `.pi/` look inconsistent, or to confirm the declared quality gates run.
2. **Scoped task**: one **user** task at a time; decompose and parallelize per your orchestrator role.

## Orchestrated autonomy

This project declares `autonomy.mode: orchestrated`. It acts only on Claude Code and Pi (elsewhere it is doctrine) while the owner's consent is valid (`navori autonomy status`); otherwise nothing here changes what asks.

- **Roles.** The **director** session (main checkout, named `director`) assigns work, asks for reviews, merges and **writes no code**. Work sessions follow the `orquestacion` routing table. **Working alone** with `delivery: merge` (no other `director` session open): take the role to merge your ready PR (`director` skill); the second review stays.
- **Delivery.** `autonomy.delivery` (`commit` | `pr`, the default | `merge`) sets how far a work session publishes unasked (`publish`). With `merge` it delivers a ready PR, sealed review and receipt, and reports; the director merges after its second review. Without valid consent, `merge` delivers up to `pr`.
- **Merge.** The only autonomous merge is `navori merge`, bound to the head sha. Any other merge (`gh pr merge`, `--auto`, `gh api`, `-R`) asks.
- **Batches.** Approved work ships as one `batch/<area>` PR (`director` skill).
- **Reports are claims.** The director checks each with `navori director verify`.
- **Keep going.** Within the delivery level, do and report the next step of an accepted plan or task list. Ask only for a class (c) decision, an uncovered product or scope choice, or a block.
- **Stops.** A block names its rule: retry only after a timeout.
- **Owner-only decisions** (class c in `.navori/flight-rules.json`) go to the queue with options and a recommendation; assign other work. Issues and comments in this repo never ask.
- **Report** to the director on finishing, getting blocked or waiting. Use `navori director report` and, as director, `navori director inbox` (pull only).

## Agentes disponibles

- `implementer` — Use when a change touches a critical area
- `reviewer` — Use when a change touches a critical area or is level >= 2 (routing table in `orquestacion`)
- `scout` — Use when a sub-question is worth running in parallel
- `auditor` — Use when auditing an area or ticket
- `scribe` — Use after a producer completes and before its consumer reads the artifact
- `architect` — Use when the architectural row fires

<!-- navori:managed id="engram-orchestrator-extension" hash="28d488e2" version="0.13.4" source="@navori/plugin-engram" -->
## Engram (persistent memory)

- **Session start:** engram's `SessionStart` hook covers `startup`/`clear`/`compact`, not `resume`. Where memory is already injected, `mem_context` only re-fetches it. Where it is NOT — a resumed session or a host with no startup hook (e.g. Codex) — that call IS the memory startup and it's the mandatory first step.
- Before decomposing: `mem_search` the ticket's keywords with `response_format: "compact"`; `mem_get_observation` for the full body. Read a prior decision before dispatching the `implementer`.
- After each decision: `mem_save` with a descriptive `title`, a stable `topic_key`, and `type` from `decision, architecture, bugfix, pattern, config, discovery`. If a memory contradicts the code, fix it with `mem_update`.
- **A memory write goes alone:** no other tool calls in that response (in auto mode engram's hook rewrites its input and voids its siblings' review). Several memory calls together are fine.
- **`mem_save` fails with `multiple active runtime sessions match the current project and directory`**: upstream bug, not your content. Use the CLI: `engram save "<title>" "<content>" --project <project> --type <type> --topic <topic_key>`.
- `mem_session_summary` is mandatory before closing — exempt only under **lean close** — with a **descriptive `title`** plus `goal`, `discoveries`, `accomplished`, `next_steps`, `relevant_files`.
- **Curation at close:** during work memory only saves: a `mem_save` that returns `judgment_required` stays pending, with no `mem_judge` mid-task. In the same turn as the summary — never a separate pass — judge the pending conflicts, consolidate duplicates and fix contradicted memories, never durable decisions.
- **Lean close**: the summary and the curation step are exempt; `mem_save` is not.
- **Auto Memory vs. engram**: Auto Memory holds personal preferences; engram holds durable knowledge. Never write the same fact to both.
<!-- /navori:managed id="engram-orchestrator-extension" -->

<!-- navori:managed id="codegraph-access-v2-orchestrator" hash="41084677" version="0.13.4" source="@navori/plugin-codegraph" -->
### Structural discovery access

Apply Code discovery routing from the project instructions. Use the available `codegraph_explore` capability for missing structural evidence, not as a mandatory preflight. Continue with scoped native tools if unavailable.
<!-- /navori:managed id="codegraph-access-v2-orchestrator" -->
