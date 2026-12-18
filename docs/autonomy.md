# Autonomy

Autonomy lets a project opt into orchestrated work: a director session merges what the flight
rules cover, and everything else goes to a queue for the user. This page covers the E1 surface:
the key, the consent, the flight rules, the permission overlay, the autonomy guard and the comment grant. The E3 merge
and director log are in their own section below.

Read the decision in [DIRECTION.md](DIRECTION.md), invariant 9: autonomy is a seatbelt, not a boundary.

## The key

Set it only in the project's own `navori.config.json`. The key is read from that checkout's file
only (`crates/navori-core/src/autonomy/mod.rs:303`), never from an inherited layer. `doctor` warns
about gaps in it (see "Merge and director log, E3").

```jsonc
"autonomy": {
  "mode": "orchestrated",            // "off" | "routine" | "orchestrated"
  "integrationBranches": ["dev"],    // exact names, no wildcards, never "main"
  "mergeMethod": "merge",            // "merge" | "squash" | "rebase"; default "merge"
  "delivery": "pr",                  // "commit" | "pr" | "merge"; default "pr" (see "Delivery")
  "knownReds": [
    { "workflow": "CI", "job": "e2e-macos", "issue": 1234, "expires": "2026-12-31" },
    { "job": "Workers Builds: my-app", "issue": 1240, "expires": "2026-12-31" }
  ]
}
```

- Any invalid value fails and names its key path, for example `autonomy.mode`.
- `knownReds[].workflow` is optional (spec 0081). Leave it out for a check that has no workflow: a
  check run posted by a GitHub app (for example Cloudflare's "Workers Builds") or a commit status.
  Such an entry tolerates only a red check with no workflow and that exact name; an entry with
  `workflow` never tolerates a check without one, and the other way round. When present, `workflow`
  must be a non-empty string (`""` and `null` fail). The residual: any workflow-less check with that
  exact name is tolerated, whichever app posts it; the open issue and the expiry still apply. Entries
  with `workflow` keep their consent hash. A 0.13.1 binary requires `workflow`, so it reads such a
  config as invalid and refuses the merge; it never misreads it.
- `off`: nothing is granted. Without the key, render and behaviour are unchanged.
- `routine`: accepted and validated, but in E1 it grants nothing beyond `off`. Its Pi extension
  behaviour belongs to Spec 0065 and is not shipped here.
- `orchestrated`: the permission overlay (see "Permission overlay") and `navori merge` (E3, see
  below) act on this level.
- The effective level is the consented level while consent is `Valid`. Otherwise it is `off`
  (`crates/navori-core/src/autonomy/consent.rs:263-264` for the level check, `:290-297` for the valid result).

## Delivery

`autonomy.delivery` sets how far a session publishes a change without asking (spec 0076). Each
level includes the previous ones:

- `commit`: the session stops after the local commit. No push, no PR.
- `pr`: the default, also when the key or the whole `autonomy` key is absent
  (`effective_delivery`, `crates/navori-core/src/autonomy/mod.rs:372`). Commit, push and a draft PR;
  the PR turns ready when CI and the review finish clean.
- `merge`: the PR is also merged, but only through the director. It needs `mode: orchestrated` and a
  valid consent; without them the session delivers up to `pr` and says what is missing.

Any other value fails and names `autonomy.delivery`.

At `pr` or `merge`, the `pr-publisher-confirm` hook lets a main-session `gh pr create --draft` pass
without a dialog when the fast gate is green for the clean tree (`navori gate probe --clean`), the
command passes an explicit `--base` equal to `prTarget`, targets the own repo (no `-R`/`--repo`,
no `--head`) and has no segment that changes the cwd or the repo. A PR opened ready still needs
the full gate green. Anything else asks, and a subagent always asks.

In every engine, `guard-destructive` blocks a push to `main`, and a push with no refspec or with
`HEAD` while the current branch is `main` or the base branch (reason `push-base`).

The `gh` plugin allows `gh pr ready` and `gh pr edit`, which flip the draft and write the review
verdict into its body. On Claude, `pr-publisher-confirm` gates them: they pass only in the main
session at delivery `pr` or `merge`, without a repo flag, and `gh pr edit` only with `--title` or
`--body-file`. Anything else asks, and a subagent always asks.

With `merge`, the work session delivers the PR ready, with a sealed review and its receipt. A
level 0/1 PR from the direct route qualifies once its background review is sealed. The session
reports to the director, which runs its second review and merges with `navori merge` (see "Merge
and director log, E3"). There is no merge without the director.

The consent hash covers `delivery` only when the key declares it (`hash_autonomy`,
`crates/navori-core/src/autonomy/mod.rs:424`): consents given before the key existed keep their
hash. Declaring it, or changing it, makes the consent `Stale` until `navori autonomy consent` runs
again.

## Repo identity

`repoId = sha256(realpath(git common dir) + "\n" + normalised origin remote)[..16]`.

- Worktrees share the common dir, so they share the identity.
- A second clone or a fork does not inherit consent.
- No `origin` means no autonomy: the state is `Missing` and `consent` refuses.

## Consent

Store: `~/.navori/autonomy/<repoId>/consent.json`.

```json
{ "v": 1, "repo": { "commonDir": "...", "remote": "github.com/owner/name" },
  "level": "orchestrated", "directorCheckout": "/abs/main/checkout",
  "hashes": { "autonomy": "...", "knownReds": "...", "flightRules": "...", "binary": "..." },
  "at": "2026-12-04T...Z" }
```

Hashes:

- `autonomy`: canonical JSON of the `autonomy` subtree without `knownReds`; `delivery` enters it
  only when declared (see "Delivery").
- `knownReds`: canonical JSON of the list read from `origin/<integration branch>:navori.config.json`.
  The `knownReds` in the local checkout does not count.
- `flightRules`: bytes of `.navori/flight-rules.json`.
- `binary`: sha256 of the running `navori-rust` executable.

Validity: all four hashes match, and the common dir, the remote and the main checkout are the stored
ones. Otherwise the state is `Stale(component)` and nothing is granted.

Running `navori autonomy consent`:

- Requires interactive stdin and stdout. The Bash tools of Claude Code and Pi have neither.
- Runs only in the main checkout. Inside a linked worktree it is refused. That checkout is stored as
  `directorCheckout`.
- Always asks. It shows the level, the integration branch, the director checkout and every flight
  rule with its dated origin and class.
- Refuses an integration branch that is the remote default branch.

Lowering takes effect at once. `effective()` compares the config level with the consented level on
every call; a config level below the consented one gives `Stale(level)` and the effective level `off`.
Raising the level, or any other hash change, gives `Stale` too and needs new consent.

Stale consent file: `navori autonomy status` deletes it through `reconcile`
(`crates/navori-cli/src/autonomy.rs:341`). `doctor`, `render` and the hooks do not delete it (no hook
calls `effective` or `reconcile`). If the deletion fails, the error is reported (exit 1) and the state
stays `Stale`. A stale file left on disk grants nothing, because `effective()` never reads it as valid.

`navori autonomy status` reads the state, shows the effective level and names the component that
changed.

## Flight rules

File: `.navori/flight-rules.json`, versioned in the repository.

```json
{ "v": 1, "rules": [
  { "id": "merge-integration", "class": "director", "text": "...", "origin": { "date": "2026-12-04", "source": "spec 0073 R3" } },
  { "id": "main", "class": "owner", "text": "Any change to main", "origin": { "date": "2026-12-04", "source": "spec 0073 R3" } }
] }
```

- `class` is `director` (a) or `owner` (c).
- Class (c) floor, fixed in Rust: `main`, `npm`, `tags`, `releases`, `accept-spec`,
  `change-invariant`, `level2-design`, `escalation-reset`, `irreversible-or-scope`. A missing floor
  rule, or one with another class, makes the file invalid and the error names the id. A floor rule
  cannot be moved to class (a) without a code change.
- `navori autonomy init` writes the file once and refuses to overwrite it.

## Permission overlay

The overlay is added whenever the key is present, in any `mode` and with or without valid consent. It
is added only to Claude Code and Pi (`claude_settings.rs:1005`, `pi_engine.rs:337`). Claude Code applies
it through its settings. Pi applies the `Edit` and `Write` rules through the extension's file lane (see
"Pi file lane" below). It adds deny and ask rules and read-only allow rules. Under `mode: orchestrated` it also moves `gh issue create` from ask to
allow. Without the key nothing is added.

| Rule | Effect |
|---|---|
| deny `Edit(~/.navori/autonomy/**)`, `Write(~/.navori/autonomy/**)` | agents cannot edit the consent store |
| ask `Bash(navori autonomy consent*)` | consent always asks |
| ask `Bash(gh pr merge*)` | every `gh pr merge`, including `--auto` and `-R`, asks |
| ask `Edit(/.navori/flight-rules.json)`, `Write(/.navori/flight-rules.json)` | editing flight rules asks |
| ask `Edit(/navori.config.json)`, `Write(/navori.config.json)` | editing the project config asks |
| allow `Bash(navori autonomy status*)` | status is read-only |
| allow `Bash(gh issue create:*)`, and removed from ask, only with `mode: orchestrated` | creating an issue does not ask at the permission level; the `comment-draft-confirm` hook still runs per call (see below) |

The rules are copied as rendered (`overlay.rs:20-26`), with the leading `/`. Editing
`.navori/flight-rules.json` invalidates consent through its hash. Editing the `autonomy` key does too.
Editing other keys of `navori.config.json` does not. The local `knownReds` does not count: the hash
uses the list on `origin`.

### Pi file lane

With the key, the render injects a lane into `.pi/extensions/navori.ts`
(`crates/navori-core/assets/pi/autonomy-file-lane.ts.in`). Without the key the extension does not
change. The lane carries only the overlay's `Edit(` and `Write(` rules, never the user's own
permissions (`pi_file_rules` in `crates/navori-core/src/render/pi_engine.rs`).

- It runs on every `edit` and `write` call. It expands the path the way Pi does (`@`, `~`, `file://`),
  resolves it against the session cwd and follows symlinks before it compares.
- `..` is resolved textually before links are followed, as Pi does. NFC and case folding apply only
  to the compared strings.
- A deny rule blocks the call with "Do not retry". An ask rule goes to the operator approval: a typed
  phrase in an interactive session. A headless child or a session without UI is refused.
- It fails closed. A missing path, malformed rules, an unknown rule shape or an unset `HOME` block the
  call.
- `/` rules (`/navori.config.json`, `/.navori/flight-rules.json`) resolve against the session cwd. In a
  child worktree they name that worktree's copy, not the main checkout's.

Residual risks:

- A hard link to a guarded file is a different path, so the lane does not see it.
- Symlinks are resolved when the call is checked. A link changed between the check and the write is
  not seen (TOCTOU).
- An extension rendered before this lane does not enforce the rules until `navori render --apply`
  runs again. When `engines` lists `pi`, `doctor` warns if `.pi/navori.json` lacks its single
  `autonomy-guard` row or `.pi/extensions/navori.ts` lacks the lane (`pi_lane_problem` in
  `crates/navori-core/src/diagnose/doctor_local/autonomy.rs`).

## Seatbelt limits

This is a seatbelt against skipping a step by accident, not a boundary.

- The agent runs as the same user. It can write files indirectly, or publish through a script, and
  the overlay does not see that.
- A process that forges `HOME`, `GIT_DIR` or `GIT_COMMON_DIR` can read another consent store or
  another repository.
- The autonomy guard and the comment grant are seatbelts too. `npx`, `corepack`, `node -e` and a
  script that publishes are out of their reach, and so is `git` or `gh` called by an absolute or
  escaped path (`/usr/bin/git`, `\git`, `/opt/homebrew/bin/gh`). `guard-destructive` shares that
  limit. `navori merge` and `navori director` are caught by path too; a variable program behind a
  wrapper (`env $n merge`, `command $n`, `sudo $n`, `xargs`) still passes the guard, and the
  permission prompt is what stops it.
- Rulesets and credentials are the real boundary.

## Autonomy guard (E2, ships in shadow)

Registered only when the key is present, and only in Claude Code and Pi (`autonomy_guard::ENGINES`).
Codex gets no hook. Shell form: `packages/core/core-assets/hooks/autonomy-guard.sh`. Native form:
`crates/navori-hooks/src/hooks/autonomy_guard/mod.rs`.

It ships in `shadow` (`crates/ported.json`, `autonomy-guard`). **The shell form decides in production.**
The native port implements the same classification and both are compared on the same corpus
(`packages/cli/src/__tests__/fixtures/hook-verdict-corpus/autonomy-guard.sh.jsonl`), but it does not
decide yet. Activating the native port is a later delivery, in E3 or E4.

Deny (exit 2, "do not retry"):

- `npm`, `pnpm`, `bun` or `yarn publish`.
- `gh release create`, `edit`, `upload` or `delete`.
- `git tag <name>`, which creates, moves or deletes a tag. `git tag -l` and `--list` pass.
- `git push --tags` and `git push --follow-tags`.
- A push to `main`: an explicit refspec, `--all`, `--mirror`, or an implicit destination that
  resolves to `main`.
- `gh pr merge --admin`.
- `navori merge` from a subagent (the payload carries an `agent_id`).

Ask:

- Every `gh pr merge`.
- A push to an integration branch, or to a destination that cannot be told: a branch that holds
  `$`, a backslash or a quote; `-c push.*` or `-c remote.*` before `push`; an implicit push under a
  `push.default` other than simple, current, upstream or tracking; or an implicit push to a remote
  with `remote.<name>.push` configured.
- A `gh api` write to `pulls/<n>/merge`, `git/refs` or `releases`. A write is a method other than
  GET or HEAD, or data flags with no method.
- A GraphQL `mergePullRequest` or `enablePullRequestAutoMerge` through `gh api`.
- A `gh` call that names a repo other than origin (`-R`, `--repo`, `repos/<owner>/<name>`).
- `HOME=... navori merge`.
- A shell write (`>`, `tee`, `cp`, `mv`, `rm`, `sed -i` and similar) to the flight rules, the project
  config, Claude settings, hooks or the consent store.
- `sh -c`, `eval`, `$(...)` or backticks in a command that also names a guarded command.
- A command string the hook cannot read without `jq` or `node` (an escape such as `\u001b`), when the
  payload names a guarded word. As in `guard-destructive` (#1895), it asks where the host shows a hook
  ask and exits 2 elsewhere, instead of passing as "no command".

Wrappers: each command is split on `;`, `|`, `&&`, `||` and `&`, and leading `VAR=value` prefixes are
removed. The rules look for the command anywhere in a segment, so `env`, `sudo`, `nohup`, `time`,
`timeout`, `xargs`, `exec` and `command` do not hide it. A quoted span without blanks is unquoted
(`"main"` is `main`). Other quoted spans are data.

## Comment grant (E2, native only)

`comment-draft-confirm` gives no verdict, instead of asking, for a call that meets all of these:

- The project declares `autonomy.mode: orchestrated`, and consent is valid for this checkout
  (`autonomy_grant` in `crates/navori-cli/src/publish_confirm_hook.rs`).
- The main session: the payload has no `agent_id`. Subagents ask.
- Not Codex.
- One plain `gh issue create`, `gh issue comment` or `gh pr comment`, with `-F` or `--body-file`.
  No inline body (`-b`, `--body`), and no `-e`, `--editor`, `-w` or `--web`.
- The target is the granted origin repo. `-R` or `--repo` must name it, or be absent. URLs must not
  appear.
- No chaining, substitution or redirection: no newline and none of `; & | \` $ < > ( ) \`.

The grant is native only. The shell form never grants, so without `navori-rust` the call still asks.

These still ask: `gh pr review`, `gh api` (REST and GraphQL comments and issues), Jira through `acli`,
any other repo, and every subagent.

## Merge and director log, E3

`navori merge <pr> --feature <slug> [--cwd <dir>]` (`crates/navori-cli/src/merge.rs`, native only) is
the only autonomous merge. There is no `--force` and no retry. A refusal names the first condition
that fails, as `[condition-id] message`, and nothing is merged. When `gh` or the fetch does not
answer, the message starts with `Sin conexion` and nothing is merged.

The conditions run in this order (`run` in `crates/navori-core/src/autonomy/merge.rs`):

1. Role: a valid consent at `orchestrated`, unchanged `knownReds` of the base (`known-reds-hash`),
   run from the director checkout (`director-checkout`), and a live lease of this session
   (`director-lease`). The lease is renewed, never taken.
2. Config: a valid key (`config`).
3. PR: open, not a draft, not from a fork (`pr-state`). Base is an integration branch
   (`integration-base`).
4. Worktree: exactly one clean linked worktree on the PR head branch, at the PR head (`worktree`).
5. Review: `review_<feature>.json` is APPROVED and sealed against the PR base (`review`,
   `review-target`, `review-content`).
6. Receipt: covers the delivery and is ok and not stale (`receipt`). The gate that governs is the
   base's `qualityGate.full` (`origin/<base>`), never the branch's: a branch that changes its own
   gate is merged by the owner, and a base that changed its gate after the fork leaves the receipt
   stale until the branch is updated. A full receipt also needs a green `navori gate full` record
   on the same bytes; that record is a guard against mistakes, not a security boundary.
7. Second review: a `second-review` row for this PR and head sha (`second-review`).
8. Policy: the PR touches neither the flight rules nor the autonomy key (`policy`). The changed
   paths come from git, not from `gh pr view --json files` (capped at 100 files): `git fetch origin
   refs/pull/<n>/head`, a check that the fetched commit is the head sha, then `git diff --name-only
   --no-renames origin/<base>...<sha>`, so both sides of a rename count. A failed fetch, another
   commit or a failed diff refuses.
9. Checks: every red is an exact, unexpired `knownReds` entry of the base whose issue is open
   (`red-outside-known-reds`, `red-expired`, `red-issue-closed`). A refusal names the check as
   `workflow/job`, or by its job alone when it has no workflow. Pending checks (`pending-checks`)
   and a PR with no checks (`no-checks`) refuse. So does a list of 100 checks or more
   (`checks-unreadable`): `gh pr view` pages `statusCheckRollup`, and a red could be past the page.

After the checks, the row is appended to the decision log under the store lock, before any merge.
If the row cannot be written (`decision-log`), nothing merges. After the row, the PR is read again:
a head or base that moved refuses (`changed`), and the run must be repeated. Last, `gh pr merge <n>
--<method> --match-head-commit <sha>` runs; if it fails, the refusal is `merge-failed`. When the run
refuses after the row was written, a second row with the evidence `outcome:not-merged` and the
condition records it, so the log never claims a merge that did not happen.

**In E3 no production command takes the director lease.** `director::take` exists in
`crates/navori-core/src/autonomy/director.rs`, but nothing outside tests calls it. `merge` and
`director log` only renew a lease that already exists. So in E3 a real `navori merge` refuses with
`[director-lease]`. The taker ships in E4.

The director role is the main checkout recorded at consent plus the lease at
`~/.navori/autonomy/<repoId>/director.lease`, stored as `{session, engine, checkout, renewedAt}`.
A lease not renewed for 30 minutes is expired. A second session in the main checkout is refused
while the lease is live.

Decision log: `~/.navori/autonomy/<repoId>/decisions.jsonl`, append-only, one JSON object per line:
`{at, rule, decision, signer: {engine, session, checkout}, evidence: [...], pr?, sha?}`. A merge row
has rule `merge-integration`, `pr` and `sha`, and evidence with the PR, sha, base, method, review and
receipt hashes, `second-review:logged` and any `known-red:` entries.

`navori director log --rule <id|second-review> --decision <text> --evidence <item> [--evidence ...]
[--pr <n> --sha <sha>] [--cwd <dir>]` (`crates/navori-cli/src/director.rs`) requires the director
checkout and a live lease of this session, which it renews. It refuses:

- an unknown rule, and a class (c) rule (`owner`), which only the owner decides;
- an empty decision, or evidence that is all blank;
- `second-review` without `--pr` and a full `--sha`.

`second-review` is a reserved id, not a flight rule. It is the director's independent review of a PR
at a sha. The review seal proves integrity, not independence, so every autonomous merge needs it.

The permission overlay allows `Bash(navori merge:*)` only under `mode: orchestrated`. The raw
`gh pr merge` stays in `ask`.

`doctor` warnings for the key (English only, `crates/navori-core/src/diagnose/doctor_local/autonomy.rs`):

- the `autonomy` key is invalid;
- an integration branch has no ruleset with `required_status_checks`, or its ruleset cannot be read;
- a layer other than the project file (a preset) declares `autonomy`, which is ignored;
- a user settings file keeps `gh issue create` in `permissions.ask`, so it keeps asking;
- `crossSessionInbound` is `hold` or `refuse`, so the work sessions' reports do not reach the director;
- the consent is stale, and grants nothing until `navori autonomy consent` runs again;
- the flight rules are missing or invalid;
- Pi's render is pending: the manifest or the extension lacks the autonomy file lane (only when
  `engines` lists `pi`).

These are warnings. `doctor` does not block anything.

## E4: director and doctrine

The director commands live in `crates/navori-cli/src/director.rs`, with the logic in
`crates/navori-core/src/autonomy/director.rs`. All of them take `--cwd <dir>`. The writing ones need
the director checkout and a live lease of this session.

- `navori director status`: prints the sections `lease:`, `git:`, `github:`, `tasks:` and `queue:`.
  It takes or renews the lease. It exits 0 even when GitHub does not answer; the `github:` section
  then says `not available (<why>)`. If another live director exists, the lease line says
  `held by another session (<session>)`. A lease with a future date is ignored and the line says
  `; lease with a future date, ignored (session <session>)`.
- `navori director verify --pr <n> [--merged] [--feature <slug>]`: checks a session's report against
  GitHub and git. It prints `verificado` and exits 0, or `no verificado: <a; b>` and exits 1, where
  `<a; b>` lists each mismatch. `--merged` checks that the report says the PR is merged and that the
  merge commit is reachable from `origin/<base>`. `--feature` also checks the sealed review and the
  receipt of the worktree.
- `navori director log`: class (a) decisions, described in the previous section.
- `navori director queue`: lists the pending class (c) decisions, or `No pending decisions.`
- `navori director queue add --rule <id> --title <t> --option <a> --option <b> --recommend <a> --why <text>`:
  queues an owner decision. It prints `Queued q0001: <title> (recommended: <option>). The owner
  resolves it with ...`.
- `navori director queue resolve <id> --choice <option>`: owner only. It needs a terminal on stdin and
  stdout and a y/n answer. Without a terminal it exits 1 and writes nothing. `n` prints
  `Aborted: nothing was written.`
- `navori director report --to <director|name> --body-file <f>`: the Pi channel. It writes a file under
  `<director checkout>/.navori/state/director/` and prints `Reported to <to>: <path>`.
- `navori director inbox [--for <name>]`: reads and clears the messages for the director, or for
  `<name>`. It prints `No messages.` when there are none. Pi sessions pull; nothing wakes them.
- `navori director release`: owner only, needs a terminal. It releases the lease after a y/n answer.
  It prints `Released the director lease.` or `There was no director lease.`

The permission overlay, under `mode: orchestrated`, allows only the commands that read:
`Bash(navori director status*)`, `Bash(navori director inbox*)` and `Bash(navori director verify*)`.
The ones that write stay in `ask`: `log`, `queue add`, `report`, `queue resolve` and `release`.
`queue resolve` and `release` also check for a terminal themselves.

`autonomy-guard` denies every `navori director` call from a subagent (a hook input with `agent_id`)
except `inbox`, with the rule `merge-from-agent`. A subagent inherits the director's session id, so
without this it could write the director's second review and `navori merge` would accept it. The
program may be named with a path (`/abs/navori`, `./target/debug/navori-rust`); a program word that
starts with `$` before `merge` or `director` asks, because the hook cannot read it.

The render depends only on the mode. The `autonomia` managed block (orchestrator audience, in the
context file) and the `director` skill (`packages/core/core-assets/skills/director.md`) render on
every engine only when `autonomy.mode=orchestrated` (`AUTONOMIA_CONDITION` in
`crates/navori-core/src/render/plan.rs`). The `autonomia` block has a ceiling of 300 words
(`crates/navori-core/src/render/doc_budget.rs`). Without the key, or with `off` or `routine`, the
render output does not change.

When the mode drops below `orchestrated`, `render --apply` retires the doctrine on Claude Code, Codex
and Pi:

- Claude Code: the `autonomia` block's context file and the `director` skill are removed.
- Codex and Pi: the `director` skill is removed by the engine's orphan-skill scan, and the
  `autonomia` block disappears because the regenerated doctrine file no longer carries it.

A skill file is removed only if it is still navori's unchanged copy. If the user edited it, the file
stays and `render` prints a note naming it.

The known divergence is `autonomia-block-and-director-skill` in `scripts/js/rust-oracle/divergences.json`:
the pinned TS roster, asset table and ceilings have neither the block nor the skill.

## Codex

The key gives Codex nothing. The overlay is not applied to it (`overlay.rs:7`), no autonomy guard is
registered for it, and the native comment grant skips it.

The director lease taker arrives in E4 (see "Merge and director log, E3").
