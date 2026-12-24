---
name: plan-simple
description: Use when `navori plan classify` returns level 1 or the plan gate denies an implementer dispatch — writes the level-1 workplan JSON, renders and checks it, and keeps it current while the work runs. Not for level 2 (plan-advanced) or an accepted spec (spec-bootstrap).
metadata:
  type: reference
---

<!-- navori:managed id="plan-simple" hash="3ba978a7" version="0.13.4" source="@navori/core" fmkeys="name,description,metadata" -->
# plan-simple — level-1 workplan

Only for `implementer` dispatches; the direct route (level 0/1, no critical area) has no workplan or approval.

## Steps

1. Draft `.navori/state/handoffs/workplan_<feature>.json`: a one-line observable goal; 1 to 5
   `A<n>` criteria, each with `command` and `expected`; at least one item out of scope;
   files measured against the repo (`"new": true` for new ones); declared signals
   (`floor:<name>`, `critical-area:declared`, `bug-without-root-cause`) in `classification.signals`:

   ```json
   {
     "feature": "<feature>",
     "level": 1,
     "classification": { "score": 0, "level": 1, "signals": [] },
     "objective": "<one observable line>",
     "acceptance": [{ "id": "A1", "description": "<criterion>", "command": "<exact command>", "expected": "<observable output>" }],
     "outOfScope": ["<item>"],
     "files": [{ "path": "<path>", "new": false }]
   }
   ```

   Verification budget: one primary evidence per behavior; expensive checks run once, at the gate
   that needs them. First automate mechanical steps repeated more than twice and fix known flakes
   in required checks. Where a correct fallback covers a rare path, document it instead.
2. Run `navori plan classify <feature>` → tell the user the level, score and breakdown in ≤ 4
   lines. At level 2 or higher, switch to `plan-advanced`.
3. Run `navori plan render <feature>` and `navori plan check <feature>` until green;
   give the compact `resumen de decisión` in chat per `formato-respuesta.md`, including recommendation,
   scope, risks/blockers, verification and the speed review (estimated PRs, verification
   minutes per sub-task, calendar waits), which weighs as much as
   risks; then show the rendered `.md` and wait for approval.
4. "Open every implementer encargo with `workplan: <feature>` and list the `A<n>` that sub-task covers."
5. "When a sub-task closes, record it with `navori plan update`" (each `A<n>`'s status and
   decisions). Acceptance evidence depends on the host's signal (Claude's main thread included): the routing-watch hook records it only when the host itself ran the exact `command` of that `A<n>`, verbatim from the root of the workplan's checkout: no pipe, redirection, env-var prefix or relative `cd` (on Pi, `cd <absolute worktree path> && <command>`). A rerun after a change records again, also for a `cumplido` criterion. `--progress A<n>=cumplido` is accepted only with that evidence, and `cumplido` without evidence is a `plan check` warning. A single owner runs `navori plan update` and must mark right after running the command on the same tree.
6. A change outside the approved files is a decision: record it and ask the user before
   dispatching it.
7. "Never write `workplan_<feature>.md` by hand — it is `navori plan render` output."

Level 2's `solution.verdict: BLOCKED` blocks dispatch; `bloqueado` means the criterion cannot be run or accepted until unblocked.

## Before declaring done

- [ ] Level, score and breakdown told to the user; level ≥ 2 switched to `plan-advanced`.
- [ ] Render and check green; `.md` approved by the user.
- [ ] Encargos opened per step 4.
- [ ] Each closed sub-task recorded, `cumplido` only with host evidence.
- [ ] No file outside the approved scope dispatched without the user's recorded go-ahead.

Fix any failing item and re-run the list.
<!-- /navori:managed id="plan-simple" -->

## This repo's level-1 workplans

<!-- user: add here what's specific to your repo — where the `A<n>` commands
     typically live (test runner, lint target), and any local convention for
     naming out-of-scope items. -->
