---
name: resolve-ticket
description: Use when a ticket arrives (ID, URL or pasted text) and the task isn't trivial — the canonical 6-phase pipeline to process it with objective gates.
metadata:
  type: reference
  # #1273: +208 words of ticket principles moved off the always-on file (908
  # measured); ceil(908 × 1.10) = 999.
  maxWords: 999
  # Compuesto (#683): ningún plugin extiende esta skill, así que los 50 sobre el
  # cap del asset son exactamente el margen de interpolación.
  maxWordsComposed: 1049
---

# resolve-ticket — 6-phase pipeline

## Pipeline

Agents and skills chained by objective gates: what one phase pays for in tokens is written down for the next. Each phase writes to `.navori/state/handoffs/`; the gate is blocking. `scout` is used on demand inside any phase, not as a phase of its own.

| Phase | Who covers it | Artifact / Gate |
|---|---|---|
| 1 · Triage | you: `mem_search`,<!-- navori:if sessionState --> `cat progress/current.md`,<!-- /navori:if --> `git status/log` | Trivial → skip the deeper phases; route by risk. <!-- navori:if sessionState -->If `progress/current.md` is not idle with ANOTHER ticket, ask; never two in parallel.<!-- /navori:if --><!-- navori:if-not sessionState -->Never two tickets in parallel.<!-- /navori:if-not --> |
| 2 · AUDIT | `auditor` (ticket encargo) — ONE, or one per area, only when the orchestration table's disparadores fire | `audit_ticket_<ID>.md`: **verdict** (proceed / proceed-differently / split / doesn't apply / blocked), verified problem + size, assessment of the ticket's proposed fix. **Gate: only `proceed` and `proceed-differently` wait for the user's approval.** Any other verdict opens no work → it closes the cycle here, unattended, with its evidence. No trigger fires → straight to 4, the ticket's own text is the audit. |
| 3 · Design | `solution-design` skill + ONE fresh-context `auditor` challenge | Only on an architectural signal (orchestration table), a `proceed-differently` verdict<!-- navori:if planTiers -->, or level 2 → skill `plan-advanced`<!-- /navori:if -->. Produces `solution_<scope>.md` + `solution_review_<scope>.md`. **Gate: your verdict READY / CONCERNS / BLOCKED** — `CONCERNS` records the risk and moves on, only `BLOCKED` stops. No signal → straight to 4. |
| 4 · Implementation | ONE `implementer` agent, `verify-before-done` inside it<!-- navori:if scribeOwnsMarkdown -->, then `scribe` when `markdownRequests` is non-empty<!-- /navori:if --> | Reads audit (if 2 ran) → solution (if 3 ran) → applicable skill<!-- navori:if planTiers -->; the encargo opens with `workplan: <feature>`<!-- /navori:if -->. <!-- navori:if-not scribeOwnsMarkdown -->Produces `impl_<feature>.md` with fresh evidence at exit 0.<!-- /navori:if-not --><!-- navori:if scribeOwnsMarkdown -->Produces `impl_<feature>.json` with fresh evidence (R2); scribe renders `impl_<feature>.md` and applies `markdownRequests` (R5, R7). Accepted level-3 work may opt into the parallel lifecycle only under the currently supported native Codex 0.162.1 contract; serial is default. Both producers finish before serial render/checks and independent review. Corrections and accepted next milestones need fresh claims and an explicit successor run after both predecessor terminal records; see the canonical guide at https://github.com/UlisesCm/navori-harness/blob/main/docs/scribe-parallel.md.<!-- /navori:if --> **Gate: `{{qualityGate.fast}}` green in the turn.** No evidence → back here. |
| 5 · Review | `reviewer` agent + `review-diff` skill | `review_<feature>.md`<!-- navori:if scribeOwnsMarkdown --> — the complete diff, including the `scribe`'s commit when it ran<!-- /navori:if -->. Two-pass; Pass 1 fails → `CHANGES_REQUESTED`, back to 4. `APPROVED` → continue. |
| 6 · Publish | you, following the `publish` skill | Delivered up to `autonomy.delivery`, ending in its single final stop; a tracker comment only when the user asks for one — not a default step of the cycle. Then close the session per `verify-before-done` Session close. |

## Phase 2 fan-out

Only when the orchestration table's fan-out row fires, never on "it feels separable": three auditors on a one-file ticket cost more than the serial run they replace. Then one `auditor` per area, **all the `Agent` calls in the SAME turn**, each writing `audit_ticket_<ID-area>.md` (e.g. `audit_ticket_BTBS-138-webapp.md`) so none overwrites another. **You synthesize** the N reports — contradictions and gaps included — into the single `audit_ticket_<ID>.md` every later phase reads. Never delegated.

## Ticket principles

A ticket (bug or feature, from any board) describes a SYMPTOM and often ships a proposed solution. Treat them differently:

- **The problem is the contract.** Verify it in the repo with evidence (`file:line`, a repro, a query) before writing code. If you can't confirm it, that's a finding to report — not a reason to implement anyway.
- **The proposed solution is a suggestion, never the spec.** Evaluate it against the verified problem: it may solve it, mask it, or target something else. You have standing to propose a different path — cite why yours beats the ticket's.
- **Not every ticket proceeds.** Legitimate outcomes besides "implement": already solved, can't reproduce, works as intended, needs splitting into N tickets, blocked on missing info. Saying so early — with evidence — beats a polished PR for the wrong fix. **None of them opens work, so none of them waits for approval:** report the verdict with its evidence and close the cycle. The human gate stays for `proceed` and `proceed-differently`, the two that open the chequebook.
- **Size is measured, not assumed.** Before calling something small, run the command that proves it (call sites, files touched, layers crossed). A one-line description routinely hides a 13-call-site change.

## Hard rules

- For `proceed` or `proceed-differently`, give the compact `resumen de decisión` in chat per
  `formato-respuesta.md` before asking approval; no-work verdicts close with evidence, without approval.
- **Phase 2 fires only on its disparadores** — never skipped because you "already understood the ticket" when it does fire, and never invented when it doesn't: the audit is for the implementer, and for you in 3 days.
- **No ready PR without a clean review.** Reviewed route: no PR without `APPROVED`. Level 0/1 direct route: the draft opens before the background `reviewer` finishes; ready waits for its clean verdict.
- **A verdict that opens no work doesn't wait for approval:** report it with its evidence,<!-- navori:if sessionState --> leave `progress/current.md` at `idle`,<!-- /navori:if --> stop — asking permission to do nothing turns a finished pipeline into a stalled one. Only `proceed` / `proceed-differently` hold for the user, right before code gets written.
- **A tracker comment is opt-in, per cycle, on request** — the `publish` skill drafts and posts it only when the user asks; the pipeline never assumes one is wanted.

## Before declaring done

- A cycle that proceeded ends at the `publish` skill's final stop.
- A cycle closed at phase 2 ends with its verdict + evidence and no PR.
- Either way, <!-- navori:if sessionState -->`progress/current.md` at `idle`.<!-- /navori:if --><!-- navori:if-not sessionState -->the outcome saved to memory.<!-- /navori:if-not -->
