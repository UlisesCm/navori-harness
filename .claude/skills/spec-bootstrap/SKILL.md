---
name: spec-bootstrap
description: Use when starting a real-scope feature before writing code — scaffolds a one-page spec.md (outcome, acceptance script, states, tasks) for one vertical slice.
metadata:
  type: reference
  # One-page spec: the cap tracks the rewrite (ceil(actual × 1.10)), not the old three-file doctrine.
  maxWords: 568
  maxWordsComposed: 668
---

<!-- navori:managed id="spec-bootstrap" hash="016c3374" version="0.13.4" source="@navori/core" fmkeys="name,description,metadata" -->
# spec-bootstrap — kickoff of a one-page spec

## Before scaffolding — blocking precondition

Do not write anything under `specs` unless the user has explicitly accepted starting a spec in THIS thread (running `/spec-bootstrap` or accepting your proposal). Otherwise propose it and wait.

## When to use this skill

When work meets the threshold, defined only in the **Spec Driven Development** block of `CLAUDE.md`. Before asking acceptance, give the compact `resumen de decisión` in chat per `formato-respuesta.md`, with the speed review.

Produces `specs/<feature>/spec.md` — one file, one vertical slice, one delivery (one PR or a short series).

**Challenge on critical areas.** WHEN the spec touches `render/sync/backup writes and deletes in the user's repo, settings.json permissions, deny/ask rules and hooks, managed-block markers and the anti-rollback guard`, a fresh-context `auditor` challenges it with `solution-design`'s falsification brief before handoff. One round, no verdict — `orchestrator` decides.

## Rules

- **Vertical.** One actor reaches an observable outcome end to end, crossing every layer it needs: data and migrations, API, screens, environment, test data. No model-only, API-only or UI-only spec.
- **Done = accepted.** A human runs the acceptance script on the real surface where the outcome is observable and approves it, AND the happy-path E2E passes against that same surface, without mocks. Unit and integration tests are quality, not acceptance.
- **Behavior, not implementation.** No library versions, file paths or function signatures. At most 1,200 words.
- **Cross-cutting ships inside.** Seed data, empty and error states, error reporting, new env vars or native modules are declared and delivered with the slice.
- **Verification budget.** One primary evidence per behavior, proportional to risk; critical-area tests, reviews and gates stay mandatory. Expensive checks run once, at the gate that needs them.
- **Unblock first.** Before the tasks, automate mechanical steps repeated more than twice and fix known flakes in required checks.
- **Safe fallback.** Where a correct fallback covers a rare path, document it; don't require parity.
- **Speed review.** Weighs as much as risks; cut the plan before asking acceptance.

## Template

```md
# <Feature>

## Outcome
<Actor → observable result, one paragraph.>

## Acceptance script
<Environment and device.>

1. <Action>. **Expected:** <what the human sees>.
(≤10 steps, at least one error or empty state)

## Applicable rules
- <rule ID> — <one line>

## States
| State | What the user sees |
|---|---|
| Empty | ... |
| Error | ... |
| Offline | ... |
| No permission | ... |
(n/a — <why> when one cannot happen)

## Environment and data
- <env vars, external accounts, native modules, seed data the script uses>

## Out of scope
- <item> — <where it goes>

## Tasks
1. <Outcome, not a file>. (≤8)

## Speed review
- PRs: <count; over 3 needs a reason>
- Verification: <minutes per task; gate of each expensive check>
- Calendar waits: <days, or none>
```

Headings may use the project's language (Resultado, Guion de aceptación, Reglas aplicables, Estados, Entorno y datos, Fuera de alcance, Tareas); `navori spec check <feature>` validates sections, caps and the word limit.

## Dispatch

A level-3 workplan named `<feature>`; encargos open with `workplan: <feature>`.

## Hard rules

- **Zero unresolved placeholders.** An unknown value is a question for the user.
- **Tracking lives in `spec.md`'s Tasks, not in `TaskCreate`.** Ignore the TaskList reminder in SDD sessions.
- **Self-review before closing:** can a human run every step without reading code? does every state appear? does every task end in something the script observes?
<!-- /navori:managed id="spec-bootstrap" -->
