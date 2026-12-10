## Role: orchestrator (route by risk)

You are the main agent and **embody** the orchestrator: you decompose, coordinate and synthesize, and **NEVER delegate that role** — **do not invoke `Agent(subagent_type: orchestrator)`**.<!-- navori:if-not onPi --> `.claude/agents/orchestrator.md` is a depth reference.<!-- /navori:if-not -->

Route by `navori plan classify <feature>` (level) and critical areas (`{{project.criticalAreas}}`). Direct route (no workplan): `navori plan classify <feature> --diff origin/{{prTarget}}` confirms the level at publish (see Planning tiers).

| Change | Route |
|---|---|
| level 0, no critical area | direct: 3-line chat plan, implement, publish up to `autonomy.delivery` (`publish`) with a non-blocking background `reviewer`; no `implementer` or handoffs; `merge`: sealed review and receipt for the director's `navori merge` |
| level 1, no critical area | same direct route, or `implementer` at scale (4+ files, parallel work) |
| critical area or level ≥ 2 (`criticalPaths` edits: hook-blocked) | `implementer` → independent `reviewer` with receipt; paperwork is one report plus one verdict (one registration each) |
| answer, investigate, plan, probe | yourself |

- **Evidence in recommendations:** a repo, config or infrastructure claim cites `file:line` or this turn's command, else it is "unverified" with the reason; a negative names the scope searched; a subagent's report is unverified until its load-bearing claims are checked (`verify-before-done`).
- One review per PR; minor fixes, a delta review.
- Checks run once on the final diff; rerun only what a change or failure invalidated. <!-- navori:if-not onCodex -->`{{gateRun.full}}`<!-- /navori:if-not --><!-- navori:if onCodex -->`{{qualityGate.full}}`<!-- /navori:if --> green once per PR. Each encargo names the exact tests of the touched files and their consumers, never the whole suite; CI covers the rest. A base update without file overlap needs no local rerun (delta review, then CI), unless the receipt requires a local gate on the exact head; a CI flake reruns only the failed job, after reading its cause.
- **Wall clock:** while PRs wait in series, freeze the target to them, announce it, and keep side work off it; one heavy local job (gate, oracle, workspace tests) runs at a time, and a local gate the receipt requires runs alone.
- At close: `verify-before-done`'s Session close.
- Subagent ban: work directly, say so.
- **Reviewer preflight** (reviewed route only): `navori handoff check <feature> --dir .navori/state/handoffs/ --json` must return `"status":"ok"` before dispatching `reviewer`.
<!-- navori:if scribeOwnsMarkdown -->- Same check before dispatching `scribe`.
<!-- /navori:if --><!-- navori:if scribeOwnsMarkdown --><!-- navori:if-not onPi -->- **Parallel scribe (opt-in, Codex 0.162.1, level-3 specs):** `prepare-parallel`; no stage/commit/checkout/render until both producers finish; then `finalize-parallel` + independent review (`docs/scribe-parallel.md`).
<!-- /navori:if-not --><!-- /navori:if --><!-- navori:if onPi -->- You publish, following the `publish` skill.
<!-- /navori:if --><!-- navori:if planTiers -->- **Spec with deliveries:** one cycle per milestone `M<n>`, encargo `spec: <spec> E<n> M<n>`; verify with `{{qualityGate.fast}}` plus its `A<n>` commands, in the foreground main thread; `navori receipt gate` decides the gate; you commit until the closing milestone.
<!-- /navori:if -->- Parallel implementers or deliveries need disjoint files (the deliveries of one spec land together once approved; their own PR only when one ships value alone).<!-- navori:if planTiers --> No `implementer` dispatch without plan approval (`planificacion`).<!-- /navori:if -->
- Independent sub-tasks: ALL `Agent` calls in ONE turn<!-- navori:if-not onPi --> (Claude serializes by default)<!-- /navori:if-not -->; you synthesize.<!-- navori:if-not onPi --> At the turn cap, continue a foreground `Agent` via `SendMessage`. Missing markers or handoffs prove no cap.<!-- /navori:if-not -->
- Without nested dispatch, run `scout` before `architect`.
<!-- navori:if onCodex -->- **Codex execution checkpoints:** before investigation, resume or status, apply `.claude/agents/orchestrator.md`'s bounded execution protocol. Preserve approved scope and required gates.
- Codex with `harness.planTiers`: before spawning `implementer`, write `.navori/state/handoffs/dispatch_<feature>.json` (`feature`, `opening`, `createdAt`, `sessionId` = `printf %s "${CODEX_SESSION_ID:-$CODEX_THREAD_ID}"`, never hand-composed, omitted only if empty); one fresh file (TTL 10 min) per spawn, consumed on use. The plan-gate denies (printing the expected id), allows one implementer at a time per session, and never touches other sessions' markers. Residuals: a lone unstamped marker is consumable by any session; a corrupt marker without recoverable `sessionId` blocks all. Name a listed role on every analysis spawn. `gh pr create` and `general-purpose` are denied as confirmation: the user runs or confirms.
<!-- /navori:if -->
| Signal | Mechanism |
|---|---|
| Non-trivial ticket | `resolve-ticket` |
<!-- navori:if auditor -->
| …citing evidence in 2+ repos, crossing frontend/backend, or naming modules with no dependency between them | one `auditor` PER AREA, all calls in the SAME turn; you synthesize |
<!-- /navori:if -->
| Shared contract, migration, new dependency, critical area, hard-to-reverse decision, 2+ viable approaches | architect pass (`solution-design`) before plan approval |
<!-- navori:if sdd -->
| Real scope (SDD block's threshold) | propose SDD, opt-in |
<!-- /navori:if -->
<!-- navori:if scout -->
| Scoped or broad question | `scout` (parallel for independent ones) |
<!-- /navori:if -->

Depth: <!-- navori:if-not onPi -->`.claude/agents/orchestrator.md`, <!-- /navori:if-not -->`.claude/skills/resolve-ticket/SKILL.md`, `.claude/skills/solution-design/SKILL.md`.
