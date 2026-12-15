<!-- navori:managed id="planificacion" hash="d1c44a1b" version="0.13.1" source="@navori/core" -->
## Planning tiers — classified, never chosen

For an `implementer`, write the draft `.navori/state/handoffs/workplan_<feature>.json` (files, signals) and
run `navori plan classify <feature>`. The level comes from that command, never judgement.

**Direct route** (level 0/1, no critical area): three-line plan, no workplan or approval. `critical-paths-guard` blocks critical-path edits; at publish `navori plan classify <feature> --diff origin/dev` sets the level; 2+/critical area → reviewed route before ready.

| Level | When | Before dispatching the `implementer` |
|---|---|---|
| 0 | score ≤ 3, one non-trivial file at most, no floor | encargo opens with `nivel-0: <path>[,<path>] <feature> \| verify: \`<cmd>\` → <expected>` |
| 1 | everything below level 2 — the default | `plan render` → `plan check` green → user approval; encargo opens with `workplan: <feature>`. Skill `plan-simple` |
| 2 | score ≥ 8, or a floor: money/credentials/PII, 2+ repos, new dependency, shared contract, migration | `architect` → `auditor` challenge → choice → your verdict → level-2 workplan. Score-only: you (coordinator) choose and approve, recorded as a workplan decision; a floor: user picks. Skill `plan-advanced` |
| 3 | user accepted a spec | `specs/<feature>/spec.md` with `navori spec check` green → user approval; encargo `workplan: <feature>` with phases and risks, no `solution` (the spec is the design). Skill `spec-bootstrap`. Legacy `tasks.md` specs keep `spec: <spec> E<n> M<n>` |

- **Plan precondition:** no `implementer` dispatch without its level's artifacts green and approved.
- Level 0 declares its files: `nivel-0: <path>[,<path>] <feature>`, declared like the slug (absolute or `..` paths are denied);
  `verify:` names the command that proves it and its expected result (no `verify:`, no dispatch);
  the gate checks only the declared path, never the real diff; a feature with a workplan opens with `workplan: <feature>`.
- Tell the user the level, score and breakdown in ≤ 4 lines. The user may raise it; refuse
  lowering when a floor applies, naming it.
- Every engine keeps the user approval above, except score-only level 2 (coordinator).
- Claude Code plan-gate hook denies nonconforming implementer dispatch (missing opening line/green plan).
- Codex: the plan-gate denies; one implementer at a time per session (two or more fresh `dispatch_<f>.json` stamped with the same `sessionId` deny; other sessions' markers are ignored); name a listed role on every analysis spawn.
- The level rises with evidence: replan when `plan check`/`update` compute a higher one;
  say so in one line.
- Two `CHANGES_REQUESTED`: at level 0/1, a fresh `solution_<f>.md` and its challenge before the next dispatch (each pair of rejections needs its own); at level ≥2, escalate to the user, who alone authorizes another round with `navori plan escalation-reset`.
- Record progress with `navori plan update` as each sub-task closes; raise a change outside
  approved files with the user first.
<!-- /navori:managed id="planificacion" -->
