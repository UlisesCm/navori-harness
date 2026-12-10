---
name: verify-before-done
description: 'Use when about to declare a task done — the Iron Law of task closure: no success claim without fresh evidence from the command that backs it. Applies to implementer, reviewer, the publishing main session and any response that declares "done".'
metadata:
  type: behavior
  maxWords: 712
---

# Verify Before Done

## The Iron Law

```
NO COMPLETION CLAIMS WITHOUT FRESH VERIFICATION EVIDENCE
```

No fresh run, no claim; a cached green for the same bytes (`PASS (cached …)`, reported as cached) is fresh. "Should work", "previous run was green", "trivial" and "the subagent said done" are inference.

## Gate function

BEFORE claiming "done / ready / approved" (`implementer`: `done -> impl_<feature>.<!-- navori:if-not scribeOwnsMarkdown -->md<!-- /navori:if-not --><!-- navori:if scribeOwnsMarkdown -->json<!-- /navori:if -->`): IDENTIFY the proving command → RUN it this turn → READ output, exit code, failures → VERIFY it confirms the claim (NO → declare the real state; YES → claim it WITH evidence, naming any sub-claim you COULD NOT verify).

## Table: claim → required output → not sufficient

| Claim | Required output | Not sufficient |
|---|---|---|
| `{{qualityGate.fast}}` / `{{qualityGate.full}}` green | Full command run for these bytes (or its cached green, reported as cached), exit 0; reviewed route at session close, `navori receipt check --feature <feature> --include-consumed --json` with `"status":"ok"` and `"fresh":true` | "ran it before" |
| Gate answered `PASS (cached <date> … sha256 <hash>)` | Report it as cached, with date and log hash: a time shortcut, never review evidence | Claiming it as a fresh run |
| Bug fixed | Reproduce the original symptom and see it NOT happen | "code changed, assumed fixed" |
| PR creatable | Pre-flight THIS TURN: not on the protected base branch, `gh auth status`, receipt `"status":"ok"` (`navori receipt check …`; if the installed CLI lacks it, use the repository-built CLI); direct change, your own run (draft; ready after clean review). No clean working tree required | "the branch has commits" |
| A shell edit landed (`sed -i`, `>`) | Re-read the changed span | The exit code |
| Suites, builds or coverage in the same checkout | One at a time: parallel runs fight over `dist` and shared artifacts. Worktrees with their own `dist` may run together | Parallel runs |
| Active `dist` lock | Identify the owner, wait. Only a verified-dead owner's lock may be reclaimed | Deleting the lock, killing another session's process |
| Full gate red | Fix with focal tests; rerun the full gate once the fix set is stable. Mandatory before sign/ship | Rerunning after every edit |
| Gate outlives Bash timeout, main session | <!-- navori:if onClaude -->`run_in_background`, wait on completion or `Monitor`; `TaskStop` unneeded tasks first<!-- /navori:if --><!-- navori:if-not onClaude -->run the chained steps one by one in the foreground<!-- /navori:if-not --> | Polling (`pgrep`, `ps \| grep`) |
| Gate outlives Bash timeout, subagent | Its `&&` steps one by one, foreground | Backgrounding |

## Failure attribution

A failure is **introduced (demonstrated)**, **pre-existing (demonstrated)**, or **origin not determined**. Diff location only orients; it never proves origin. Only the **same command** over the comparable base and the change demonstrates it: runs disagree → introduced; agree → pre-existing; no comparable run → origin not determined. Never `git stash` to measure — it empties the shared tree.
## Red flags (STOP)

- Trusting a subagent's report without verifying its **load-bearing claims** (cited `file:line`s plus the diff it touched)<!-- navori:if-not onPi -->: `.claude/agents/orchestrator.md` § Anti-broken-telephone<!-- /navori:if-not -->.

## Session close (session owner only)

A subagent's `done -> <file>` closes no session. **Direct path** (level 0/1, no critical area): no `progress/` or history write-up, evidence in the PR body; steps 2-4 do not apply. Reviewed route, owner, before closing:

1. **Gate**: cite a fresh receipt, else rerun the full gate or record the debt.
2. **<!-- navori:if sessionState -->History<!-- /navori:if --><!-- navori:if-not sessionState -->Summary<!-- /navori:if-not -->**: <!-- navori:if sessionState -->`progress/history.md` entry `## YYYY-MM-DD HH:MM <agent> — <summary>` + changes + gate status; one redaction for every destination (memory included).<!-- /navori:if --><!-- navori:if-not sessionState -->session summary in memory: changes + gate status.<!-- /navori:if-not -->
3. **Clear**<!-- navori:if sessionState --> `progress/current.md` to `idle` or the next step; drop<!-- /navori:if --><!-- navori:if-not sessionState -->: drop<!-- /navori:if-not --> scratch files and commented-out code.
4. **Commit** inside the work PR before it opens<!-- navori:if sessionState -->, never a `progress/`-only PR; no work PR → `progress/` alone<!-- /navori:if -->.
5. **Park on base** once pushed: `git switch {{branchBase}}`, `git pull --ff-only`. Never delete the feature branch. Skip, saying so, with an unclean working tree, unpushed commits, or another session that may be alive.

**Lean close**: one user task AND no critical area → skip step 2 when nothing was committed. It never exempts the quality gate, nor the <!-- navori:if sessionState -->`history.md` entry<!-- /navori:if --><!-- navori:if-not sessionState -->summary<!-- /navori:if-not --> whenever there WAS a commit.

<!-- navori:user-section -->
## Project-specific checks

<!-- user: add here claims specific to your repo and their required evidence. Suggestions:
     - DB migrations: command to validate the state (e.g. your ORM's migration status).
     - Critical areas: {{project.criticalAreas}} → specific checks per area.
     - Repo scripts that count as "valid evidence" (e.g. `pnpm e2e:smoke`).
     - Commands forbidden as evidence (e.g. "the Vercel preview" if it's not a real repro).
     - Recurring bug patterns of the repo where inference has historically failed.
-->
