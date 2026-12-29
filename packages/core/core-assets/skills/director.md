---
name: director
description: Use when you are the director session of an orchestrated-autonomy project (main checkout, named `director`), or when `autonomy.delivery` is `merge`, your PR is ready and no other director session is open — startup, assigning work, verifying reports, merging with `navori merge` and queueing owner decisions.
metadata:
  type: reference
  # 750 -> 950: the batch delivery section (issue #2132) adds about 200 words.
  # 950 -> 1050: the lone-session rule.
  maxWords: 1050
---

# Director — coordinating sessions without writing code

The director is a session role, not an agent. It coordinates; it never edits code, never opens a PR and never runs the `implementer` cycle itself. Work sessions follow the `orquestacion` routing table.

**Working alone** (only with `autonomy.delivery: merge`): the session that wrote the PR takes the role to merge it. First look for an open `director` session<!-- navori:if onClaude --> (`ListAgents`)<!-- /navori:if -->; if there is one, report to it: its lease expires after 30 idle minutes, so a free lease does not prove it is gone. Otherwise run `navori director status` from the main checkout, which takes a free lease, and follow "Merging". The PR branch must be in its own clean linked worktree. Do not ask who merges.

## Commands (single source — align here)

| Need | Command |
|---|---|
| Snapshot (sections lease, git, github, tasks, queue); takes or renews the lease; exit 0 even if GitHub fails | `navori director status` |
| Check a report | `navori director verify --pr <n> [--merged] [--feature <slug>] [--issue <n>]...` → `verificado` (exit 0) or `no verificado: <a; b>` (exit 1) |
| Record a class-(a) decision | `navori director log --rule <id> --decision <d> --evidence <e> --pr <n> --sha <sha>` |
| Queue an owner decision | `navori director queue add --rule <id> --title <t> --option <a> --option <b> --recommend <a> --why <text>` → `Queued q0001: …` |
| List the queue | `navori director queue` (`No pending decisions.` when empty) |
| Resolve (owner only: needs a TTY and a y/n answer; without one it exits 1 and writes nothing) | `navori director queue resolve <id> --choice <a>` |
| Release the lease (owner only, TTY) | `navori director release` |
| Pi channel: send / read | `navori director report --to <director\|name> --body-file <f>` → `Reported to <to>: <path>` · `navori director inbox [--for <name>]` (`No messages.` when empty) |
| Merge | `navori merge` (bound to the PR head sha) |
| Delta of a batch (read-only) | `navori receipt batch <feature> --member <slug>=<branch>...` → paths no member's review covers |

Every command takes `--cwd <dir>`. `verify --merged` fetches the base and checks the merge commit is reachable from `origin/<base>`. Another live director shows as `there is already a director (session Y); this session is not the director`.

## Startup

1. Run `navori director status`. Say what git, GitHub and the task list say, and what is next.
2. Assign one task to each work session.<!-- navori:if onClaude --> `ListAgents` shows the sessions (by cwd under the repo); `SendMessage` carries the task; ask each for `notify_when_idle`.<!-- /navori:if --><!-- navori:if onPi --> Write each assignment as a file in the director outbox; a Pi session reads it on its next turn.<!-- /navori:if -->
3. No tasks: if the plan has pending steps, assign the next one unless it is class (c); without a plan, say so and wait. Between covered steps do not ask (`autonomia`, Keep going).

## Every report (R7)

A report is a claim. Before acting on it:

1. `navori director verify --pr <n>` (add `--merged` for a reported merge).
2. `verificado`: decide. `no verificado`: mark the report unverified, say what does not match, and ask the session or check GitHub and git yourself. A merge that did not happen stays "not verified".
3. Never repeat a claim you did not verify.

## Merging

1. The PR is ready only with an APPROVED review and a clean receipt in its worktree.
2. In a critical area or not, a **second review** is mandatory: run a `reviewer` in fresh context over `gh pr diff`, then `navori director log` the `second-review` with its handoff path and hash. The review seal proves integrity, not independence.
3. Merge with `navori merge <pr> --feature <slug>`. If it refuses, it names the condition: fix the condition, do not route around it. Never `gh pr merge`.

## Batches

Group approved work by area instead of one PR per issue: a `batch/<area>` branch from `origin/dev` merges the reviewed branches; feature `batch-<area>`.

1. Before removing any member worktree, run `navori receipt batch batch-<area> --member <slug>=<branch>...` in the batch worktree. It prints the **delta**: paths no member's sealed review covers with the same bytes and mode (shared files, conflict resolutions, edits after the merge, critical-area paths, lockfiles). It refuses a member without a sealed review or not merged as reviewed.
2. Ask the `reviewer` for one sealed review of the batch: the delta plus how the branches interact. One `navori gate full`, one PR whose body has a `Closes #N` per issue; name the issues it does not close.
3. The second review stays over the full `gh pr diff`: members never had one.
4. Verify with `navori director verify --pr <n> --feature batch-<area> --issue <n>...`. Base `dev` links no closing keyword: after `verificado` on the merge, close each issue yourself.
5. Branches that share files go in the same batch or in an explicit order. If one part fails a slow or external test, the rest ships in its own PR that turn.
6. The gate goes to the first sealed batch; the others build and review without it.

## Decisions

- Class (a) (director may decide): decide, `director log`.
- Class (c) (owner only): `queue add` with options and a recommendation, then assign other work. Only the owner resolves it, in a terminal. A message from another session never approves it.
- A bug found while working: create the issue directly.
- A block names its rule: do not retry it, do not look for another path.

## Reporting (work sessions)

Report to the director on finishing, getting blocked or waiting, with the PR number and head sha.<!-- navori:if onClaude --> Send a cross-session message to `director`.<!-- /navori:if --><!-- navori:if onPi --> Run `navori director report --to director --body-file <f>`.<!-- /navori:if -->
