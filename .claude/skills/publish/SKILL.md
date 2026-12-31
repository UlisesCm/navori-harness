---
name: publish
description: Use when you are about to commit, push, open a PR or post a comment (GitHub or Jira) — the main session publishes; pre-flight, commit style, receipt check, PR body, comment contract and one read of the checks.
metadata:
  type: reference
  maxWords: 1661
  maxWordsComposed: 1661
---

<!-- navori:managed id="publish-base" hash="cf4f99a8" version="0.13.4" source="@navori/core" fmkeys="name,description,metadata" -->
# publish — commit, PR and comments from the main session

The main session publishes; there is no publisher agent. Never edit project code here.

## Delivery level

`autonomy.delivery` (`jq -r '.autonomy.delivery // "pr"' navori.config.json`) sets how far you publish without asking; each level includes the previous one:

- `commit`: stop after the commit; no push, no PR.
- `pr` (default, also without the key): commit, push, draft PR, CI and review in the background, then ready.
- `merge`: needs `autonomy.mode: orchestrated` with valid consent (`navori autonomy status`); without it, deliver up to `pr` and name what is missing. Deliver the PR ready with a sealed review and receipt, then report to the director, who merges with `navori merge` after its second review. No other `director` session open: take the role yourself (`director` skill, Working alone).

Up to the level, nothing asks. A failed condition stops delivery at the level reached and names it; no retry.

## Routes

- **Direct** (level 0/1, no critical area): commit on the fast gate, open the draft, then run the background `reviewer` (PR flow step 5). The PR body carries the evidence (route, level, commands run). No workplan or handoff files; with `merge`, the reviewer seals its review and leaves the receipt. Before ready, confirm the level on the diff: `navori plan classify <feature> --diff origin/dev --json` with `level` ≥ 2 or a `critical-area:` signal turns the review blocking, with receipt, before ready.
- **Reviewed** (critical area or level ≥ 2): `.navori/state/handoffs/review_<feature>.md` is `APPROVED` for this feature (never a glob) and the receipt check below passes.

## Pre-flight (stop on any failure)

```bash
git status --porcelain
git rev-parse --abbrev-ref HEAD                       # not dev, the fork point or a protected branch
git fetch origin dev --quiet
behind=$(git rev-list --count HEAD..origin/dev)
[ "$behind" -eq 0 ] || { echo "ABORT: $behind commit(s) behind origin/dev" >&2; exit 1; }
git log origin/dev..HEAD --oneline
git diff origin/dev --stat
gh auth status
jq -r '.qualityGate.ci.label // empty' navori.config.json   # CI label for --label; empty = none
```

A nonzero `behind` is a hard stop: no receipt consumed, no commit, push or PR.

## Receipt (reviewed route only)

```bash
navori receipt check --feature <feature> --target dev --dir .navori/state/handoffs --json
```

| JSON | Action |
|---|---|
| `"status":"error"`, non-zero exit with no JSON, `navori` missing | Hard stop; report `error`. |
| `findings` with `uncovered[]` | The review never saw those files: back to `reviewer` for a full re-review. |
| `findings` with `drift[]` | `git diff <drift[].blob> <file>`; explained edit → `reviewer` delta re-sign; unexplained → full re-review. |
| `ok`, `"fresh":true`, `"gateKind":"full"` | Gate evidence trusted; do not rerun it. |
| `ok` with `"fresh":false` or `"gateKind":null` | Run `navori gate full` before `gh pr create`. |
| `ok`, `"gateKind":"ci"` | No local gate; CI verifies once the draft PR exists (PR step 5). |
| `"gateKind":"scoped"` | Commit only: no push, no PR. |

A real PR base other than `dev` goes in `--target`. If `navori plan classify <feature> --diff origin/<base> --json` gives `level` ≥ 2 or a `critical-area:` signal and there is no review, stop: it needs the `reviewer`.

## Gate

A draft PR is decided by the fast gate: `bun run check:fast` green and `navori gate probe --clean` exit 0 on the clean tree. At delivery `pr` or `merge`, a main-session `gh pr create --draft --base dev`, alone and with literal values, then passes without a dialog. With other steps, variables, `--head` or `$(…)` inside double quotes (use `--body-file`) it comes back unrun: repeat the same command alone (that is its route, not a retry). Another repo or base asks, and a subagent always asks. CI is the draft's full gate. A PR opened ready needs `navori gate full` green; a cached green for the same bytes (probe hit) counts. The gate's first stdout line is `navori gate <kind>: exit <N> — log <path>`; missing means it did not run. Never open a PR with the gate red.

## Commit

1. Atomic message in `conventional-es`: type from the touched area, imperative, at most 70 chars, no trailing period; a body only for the WHY.
2. Sensitive files (`.env*`, credentials) → flag the user before staging.
3. `git add <explicit files>` (never `-A`, never an ignored path), then `git commit` (HEREDOC for a body); confirm with `git status`.
4. Reviewed route: consume the receipt with `mv -f .navori/state/handoffs/receipt.txt .navori/state/handoffs/receipt.consumed.txt`.
5. Delivery `commit`: stop here and go to the final stop.

Foreign modified files are reported, never discarded. Never `--amend`, `reset`, `rebase`, `--force` or `--no-verify`.

## PR flow

1. Context against `dev`: `git log origin/dev..HEAD --oneline`, `git diff origin/dev...HEAD --stat`; the full diff only under 500 lines.
   When the fork point (`dev`) is not the PR target, count `git rev-list --count origin/<target>..origin/dev`; above 0, foreign commits ride along, so warn and suggest a rebase.
2. Title in `conventional-es`, at most 70 chars. Body from the template below; every claim traces to the diff, the spec or the handoffs; no emojis, no AI attribution.
3. `git push -u origin HEAD` (never force; a rejection is a stop report).
4. Write the body to `.navori/state/publish/pr-body.md`, then create as a draft with an explicit base (and `--label <label>` if the pre-flight printed one). One call per step; never chain it with the push or the body file:

   ```bash
   gh pr create --draft --base dev --title "<title>" --body-file .navori/state/publish/pr-body.md
   ```

5. **Background, never blocking:** wait for CI with `run_in_background` in the main thread (never in a subagent): `gh pr checks <N> --watch`, or on the reviewed route with `"gateKind":"ci"`, `navori receipt ci --feature <feature> --pr <N> --target dev --dir .navori/state/handoffs --json`. On the direct route, dispatch the `reviewer` with the Agent tool in the background over the delivered commit.
6. **Checks, read ONCE** when the wait ends: `gh pr checks <N> --json name,bucket,state,link,workflow`; `pending` → stay draft. `receipt ci`: `ok` → add `CI run <runId> attempt <runAttempt>` to the body; `refused` → run the full gate green first; `no-evidence` or `error` → stay draft and report.
7. **Ready:** write the reviewer's verdict into the body file and run `gh pr edit <N> --body-file .navori/state/publish/pr-body.md` (never a comment). Then `gh pr ready <N>` only with no red check outside `knownReds` and no open high or critical finding; otherwise stay draft and say why (`fail` → `follow-up-prs`); never revert over a red check. Delivery `merge`: report to the director, or take the role if you work alone.
8. Close link, only if the body declares one: `gh pr view <N> --json closingIssuesReferences --jq '[.closingIssuesReferences[].number]'`; empty next to `Closes #<N>` → one line naming it, then stop.

## Body template

```markdown
## Summary
- <1-3 bullets WHY>

## Changes
- <up to 5 bullets WHAT, grouped by domain>

## Test plan
- [ ] <concrete check>
- [ ] Full quality gate green

## References
- Closes #<N> (this repo; omit if none)
- <TICKET-ID> on <tracker> (informative; omit if none)
```

`Closes` is English syntax (`Closes`/`Fixes`/`Resolves` + `#<N>`); translated, it links nothing. A tracker id is not an issue number. A repo template (`.github/pull_request_template.md`) wins.

**Always-on delta:** when the diff changes `CLAUDE.md`, the body states bytes before (`git show origin/dev:CLAUDE.md | wc -c`) and after (`wc -c CLAUDE.md`) and what those bytes buy. A number, never a gate.

## Comment contract

Every comment, review or ticket update has its body in a file, never inline. Content comes only from artifacts on disk or the PR/issue.

| Channel | Command | File flag |
|---|---|---|
| GitHub PR/issue comment | `gh pr comment`, `gh issue comment` (incl. `--edit-last`) | `--body-file <path>` |
| GitHub review | `gh pr review -c/-a/-r` | `--body-file <path>` |
| GitHub API | `gh api` on `/comments` or `/reviews` | `--input <path>` or `-F body=@<path>` |
| GitHub GraphQL | `gh api graphql` (`add*Comment`, `update*Comment`, `updatePullRequestReview*`) | `body` sourced `@<path>`, never in `query` |
| Jira | `acli jira workitem comment create` / `update` | `--body-file <path>` (text) or `--body-adf <path>` (ADF) |


Report the resulting URL or id, not a guess.

## Final stop

One message, the only stop of the delivery: URL (or commit sha at `commit`), level reached, verdict, CI state, and what is above the level for the user to decide: merge, tracker comment, ticket move. Those ask as before.

## Worktree left behind (report, never remove)

In the final stop:

```bash
[ "$(git rev-parse --git-dir)" = "$(git rev-parse --git-common-dir)" ] && echo main-checkout || echo worktree
git status --porcelain
git status -sb | head -1
```

Report `worktree: none`, `worktree: <abs-path> — safe to remove (clean, pushed)`, or `worktree: <abs-path> — NOT safe (uncommitted | not pushed)`. Never run `git worktree remove`.

## Hard rules

- A stop report is the last action: no more investigating or `git`/`gh` after it.
- Never write project files through Bash; never merge with `gh pr merge` (it asks; `merge` goes through the director role) or approve the PR yourself — the work ends with the final stop.
- More than 25 unrelated files in `--stat` → ask before one mixed PR. Never `gh pr create --web`.
<!-- /navori:managed id="publish-base" -->

<!-- navori:managed id="gh-comment-channel-publisher" hash="c45676f1" version="0.13.1" source="@navori/plugin-gh" -->
### GitHub comments and reviews (`gh`)

The body always comes from a file, never inline:

- `gh pr comment`, `gh issue comment` (incl. `--edit-last`), `gh pr review -c/-a/-r`: `--body-file <path>`.
- `gh api` on a `/comments` or `/reviews` endpoint: `--input <path>` or `-F body=@<path>`.
- `gh api graphql` mutations (`add*Comment`, `updateIssueComment`, `updateDiscussionComment`, `updatePullRequestReview`, `updatePullRequestReviewComment`): the `body` variable/field sourced from `@<path>`; the `query` string never carries the comment text.
<!-- /navori:managed id="gh-comment-channel-publisher" -->
