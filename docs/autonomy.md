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
  with `workflow` are read like the others. A 0.13.1 binary requires `workflow`, so it reads such a
  config as invalid and refuses the merge; it never misreads it.
- `off`: nothing is granted. Without the key, render and behaviour are unchanged.
- `routine`: accepted and validated, but in E1 it grants nothing beyond `off`. Its Pi extension
  behaviour belongs to Spec 0065 and is not shipped here.
- `orchestrated`: the permission overlay (see "Permission overlay") and `navori merge` (E3, see
  below) act on this level.
- The effective level is the consented level while consent is `Valid`. Otherwise it is `off`
  (`effective` in `crates/navori-core/src/autonomy/consent.rs:585`; the level and policy checks are in
  `check_policy`, `:462`).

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
the full gate green, with the same repo and base. A subagent always asks.

What the hook cannot read is split in two. Doubt about the destination goes to the person: another
repo, base, head or directory, or a flag the hook does not know, asks even with a green gate. A
destination that is proved inside a form it cannot read (other steps in the same call, a variable, a
`--head` equal to the current branch) goes back to the agent: the call exits 2, nothing runs, and the
reason says to repeat the same `gh pr` command alone. A `gh pr create` whose only gap is `--base`
also goes back, to name the base. In the same call, a `git` or `gh` step outside a short list (`unlisted`
in `pr_publisher_confirm/mod.rs`: reads, `git add`, `git commit`, `git fetch` and a push to `origin`) also
asks: it may change the remote, repo or branch, and that change would outlive the call. Text that the hook had to drop to read the command (a heredoc
body, a comment) never lets it pass, and neither does a `$(`, `${` or backtick inside double quotes. An
argument with `<` or `>` that is not one whole output redirection asks, and so does a non-ASCII or
control character outside quotes. With delivery `commit` nothing goes back; it asks.

Known limits, sent back to the agent although they may change the destination: a program named through
a variable, a zsh autocd, `c\d`, `hub`, `echo remote add x y | xargs git`, `git diff --output=.git/config`,
a `git` split by a backslash-newline when a comment keeps the lines from being joined, and a step that
writes into `.git/` or runs a script.

The hook does not fire at all, as before, when `gh pr` follows a shell keyword or a wrapper (`if …; then
gh pr …`, a loop, `{ …; }`, `! …`, `time`, `env`, `timeout`, `bash -c`), nor for `gh pr new` or a `-R` before
the verb (#2218).

A first segment `cd <path>`, followed by `&&`, `;` or a newline, is accepted only when the path is
absolute and literal (no `$`, backtick, backslash, `~` or `..`; blanks only inside one pair of quotes)
and its canonical form is the canonical form of an entry of `git worktree list --porcelain` run from
the hook's cwd. The gates are then probed in that directory. A relative path, another repo, a `cd`
later in the chain or `cd -` asks.

In every engine, `guard-destructive` blocks a push to `main`, and a push with no refspec or with
`HEAD` while the current branch is `main` or the base branch (reason `push-base`).

The `gh` plugin allows `gh pr ready` and `gh pr edit`, which flip the draft and write the review
verdict into its body. On Claude, `pr-publisher-confirm` gates them: they pass only in the main
session at delivery `pr` or `merge`, without a repo flag, and `gh pr edit` only with `--title` or
`--body-file`. Anything else asks, and a subagent always asks.

With `merge`, the work session delivers the PR ready, with a sealed review and its receipt. A
level 0/1 PR from the direct route qualifies once its background review is sealed. The session
reports to the director, which runs its second review and merges with `navori merge` (see "Merge
and director log, E3"). There is no merge without the director role.
A session that works alone, with no other `director` session open, takes the role itself from the main
checkout with `navori director status` and merges its own PR; the second review by a fresh `reviewer`
is still mandatory (spec 0076 R4, decided 2026-12-29).

## Repo identity

`repoId = sha256(realpath(git common dir) + "\n" + normalised origin remote)[..16]`.

- Worktrees share the common dir, so they share the identity.
- A second clone or a fork does not inherit consent.
- No `origin` means no autonomy: the state is `Missing` and `consent` refuses.

## Consent

Store: `~/.navori/autonomy/<repoId>/consent.v2.json` (`crates/navori-core/src/autonomy/consent.rs:39`),
schema 2:

```json
{ "v": 2, "repo": { "commonDir": "...", "remote": "github.com/owner/name" },
  "level": "orchestrated", "directorCheckout": "/abs/main/checkout", "navoriVersion": "0.13.2",
  "policy": {
    "integrationBranches": ["dev"],
    "directorRules": { "merge-integration": "sha256 of the rule text" },
    "ownerFloor": { "main": "sha256 of the rule text" },
    "knownReds": { "dev": [ { "workflow": "CI", "job": "e2e-macos", "expires": "2026-12-31" } ] }
  },
  "at": "2026-12-04T...Z" }
```

The consent binds the repo (common dir, remote, main checkout), the navori version and the policy as
it was consented, as values, not as hashes. `knownReds` is read from `origin/<integration branch>`;
the local checkout's list does not count. `mergeMethod` and `delivery` do not bind, and `delivery`
needs no consent.

A checkout is granted only what fits inside the consent. Each component is checked in this order:

| Component | Checked against | Stale deletes the file |
|---|---|---|
| `file` | the file reads as schema 2 | only when malformed, from the main checkout with an identity resolved without degrading; a read error other than not-found (permissions, I/O) never deletes |
| `remote`, `commonDir` | the origin remote and the git common dir are the stored ones | yes |
| `checkout` | the main checkout is the stored one | only from the main checkout with an identity resolved without degrading; a linked worktree, or a `git worktree list` that failed, never deletes |
| `version` | the running navori version is `navoriVersion` | no |
| `level` | the config level is not below the consented one | only when lowered in the director checkout (the key is declared and the checkout is the main one) |
| `autonomy` | every `integrationBranches` entry was consented | no |
| `flightRules` | every class (a) rule was consented with the same text, and the text of each owner floor rule is unchanged; a missing file is narrower, an invalid file is stale | no |
| `knownReds` | every entry on `origin/<branch>` was consented and does not expire later | no |

Narrowing stays valid: removing or shortening a `knownReds` entry, or removing a flight rule. Form-only
edits stay valid too: whitespace, a re-dated origin, and the text of a non-floor owner rule. A rule or
entry that is new, changed, or expires later is wider and grants nothing in the checkout that holds it.

The legacy `consent.json` (schema 1) is never honored. It reads as `Stale(version)`, "consented with an
earlier navori", nothing deletes it, and `consent` removes it once the v2 file is written.

Accepted risk: the consent binds the navori version, not the bytes. Any build with the same version
(a dev or branch build, or `NAVORI_RUST_BIN`) inherits the consent. The owner accepted this risk.

Running `navori autonomy consent`:

- Requires interactive stdin and stdout. The Bash tools of Claude Code and Pi have neither.
- Runs only in the main checkout. Inside a linked worktree it is refused. That checkout is stored as
  `directorCheckout`.
- Always asks. It shows the level, the integration branch, the director checkout and every flight
  rule with its dated origin and class.
- Refuses an integration branch that is the remote default branch.

Lowering takes effect at once. `effective()` compares the config level with the consented level on
every call; a config level below the consented one gives `Stale(level)` and the effective level `off`.
In the director checkout (the main checkout, with the key declared) a lowered level also deletes the
consent. In a linked worktree, or with the key missing or invalid in the main checkout, it only pauses:
nothing is granted for that call and the stored consent is kept. Raising the level, or widening any
other component, gives `Stale` too and needs new consent.

Only one consent exists per repo: the last `consent` wins. A build of another navori version reads it
as `Stale(version)` and keeps the file.

Deletion: `navori autonomy status` and the merge and director role run `reconcile`
(`crates/navori-cli/src/autonomy.rs:375`, `crates/navori-core/src/autonomy/live.rs:296`), and delete a
stale consent only when the table above marks it. `doctor` and the hooks never delete it: the native
comment-draft-confirm hook calls `effective` (read-only, `autonomy_grant` in
`crates/navori-cli/src/publish_confirm_hook.rs:156`), `doctor` calls `effective` too, and no hook calls
`reconcile`. If a deletion fails, the error is reported (exit 1) and the state stays `Stale`. A stale
file left on disk grants nothing, because `effective()` never reads it as valid.

`navori autonomy revoke` deletes the v2 file and the legacy `consent.json` of the repo. Like `consent`,
it needs an interactive terminal (stdin and stdout) and refuses without one; the Bash tools of Claude
Code and Pi have neither.

`navori autonomy status` reads the state, shows the effective level and names the component that
changed:

- `consent: stale (<component>): <why>`, then `the stale consent was deleted` when it deleted the file.
- `consent: not applied here (<component>): <why>`, then `the stored consent is kept` otherwise.

A linked worktree never loses the consent for what it lacks: `.navori/` is gitignored, so a worktree has
no flight rules file, which is narrower; a branch without the `autonomy` key only pauses it there.

State-change log: `~/.navori/autonomy/<repoId>/consent-log.jsonl`, append-only JSON lines. One line per
change, written only by the paths that already write: `granted` (`consent`), `revoked` (`revoke`) and
`deleted` (a `reconcile` that deleted the file, with its `component`). Fields: `at`, `event`,
`component`, `navoriVersion` and `checkout`, relative to `HOME` as `~/...` (a path outside `HOME` keeps
only its last component); no absolute path and no remote URL. `effective()` never logs, and a failed
write never fails `consent`, `revoke` or `status`. The log is informative, not tamper-evident: the
agent cannot edit the store with a file tool, but a shell can. Read it with
`navori autonomy status --log`; with no line it prints `no consent state changes recorded`.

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
| ask `Bash(navori autonomy consent*)` | consent always asks; `navori autonomy revoke` also refuses without a terminal (it is not in this overlay) |
| ask `Bash(gh pr merge*)` | every `gh pr merge`, including `--auto` and `-R`, asks |
| ask `Edit(/.navori/flight-rules.json)`, `Write(/.navori/flight-rules.json)` | editing flight rules asks |
| ask `Edit(/navori.config.json)`, `Write(/navori.config.json)` | editing the project config asks |
| allow `Bash(navori autonomy status*)` | status is read-only |
| allow `Bash(navori director log*)`, `report*`, `queue add*` and `Bash(navori worktree reclaim*)`, only with `mode: orchestrated` | Claude Code only: the director logs, reports, queues and cleans worktrees without a dialog; `autonomy-guard` refuses them from a subagent. Pi keeps asking for the three writers |
| ask `Bash(navori director queue resolve*)`, `release*`, only with `mode: orchestrated` | owner-only commands keep asking and also check for a terminal |
| allow `Bash(gh issue create:*)`, and removed from ask, only with `mode: orchestrated` | creating an issue does not ask at the permission level; the `comment-draft-confirm` hook still runs per call (see below) |

The rules are copied as rendered (`overlay.rs:20-26`), with the leading `/`. Editing
Editing `.navori/flight-rules.json` or the `autonomy` key invalidates consent only when the edit widens
what is granted: a new or changed director rule, a changed owner floor rule text, an added integration
branch or a wider level. In that checkout such an edit grants nothing and does not delete the consent.
Narrowing either file does not matter. Editing other keys of `navori.config.json` does not. The local
`knownReds` does not count: the check reads the list on `origin`.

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

## Autonomy guard (E2)

Registered only when the key is present, and only in Claude Code and Pi (`autonomy_guard::ENGINES`).
Codex gets no hook. Shell form: `packages/core/core-assets/hooks/autonomy-guard.sh`. Native form:
`crates/navori-hooks/src/hooks/autonomy_guard/mod.rs`.

It is `active` (`crates/ported.json`, `autonomy-guard`): **the native form decides on eligible hosts.**
The shell form answers without the binary, when the native form defers (for example on Windows, or
when a host probe runs out of time) and under `NAVORI_HOOK_IMPL=shell`. Both implement the same classification and are compared on the same corpus
(`packages/cli/src/__tests__/fixtures/hook-verdict-corpus/autonomy-guard.sh.jsonl`) and on a
hook-specific fuzz (`scripts/js/hook-fuzz.mjs`).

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
- A `gh api` write to `pulls/<n>/merge` (any id, a variable included), `git/refs` or `releases`. A
  write is a method other than GET or HEAD, data flags with no method, or an expansion after `gh`, which
  may hide one.
- A GraphQL `mergePullRequest` or `enablePullRequestAutoMerge` through `gh api`.
- A `gh` call that names a repo other than origin (`-R`, `--repo`, `repos/<owner>/<name>`), unless it
  is a known read, such as `gh pr view`, `gh run list`, `gh search` or a `gh api` call with no write.
  A `gh api` call with a flag or an expansion after a quoted or escaped separator is not a known read.
- `HOME=... navori merge`.
- A shell write to the flight rules, the project config, Claude settings, hooks or the consent store.
  The writes it knows are a redirect, a write verb (`rm`, `mv`, `cp`, `tee`, `sed -i` and similar) and the
  forms listed in the net below.
- The net, when no other rule fires. It parses nothing: it reads the command as one text, with
  continuations joined, the bodies of data heredocs removed and every quote and backslash deleted. A body
  is data only when its tag is quoted or escaped (`<<'EOF'`) and `cat` reads it: the shell runs the
  backticks and `$(...)` of the others. It
  asks for a protected path in a command that also holds a write verb (rule `protected-write`), and for
  code to run (`$(...)`, a backtick, `sh -c`, `eval`) in a command that also names a guarded action, or
  a script that is itself an expansion, such as `sh -c "$X"` (rule `opaque`). A command over 1 MiB asks.
  The net never denies. It prefers a question to a gap, so a command that reads a protected file and
  writes elsewhere may ask, and so may text that only mentions a guarded action next to a `$(...)`.
- In the shell form only, a command still being judged after 6 seconds. The check runs between stages, so
  it lowers the chance of reaching the hook timeout, which does not block, but does not rule it out. On a
  loaded machine a short command may ask for this reason.
- A command string the hook cannot read without `jq` or `node` (an escape such as `\u001b`), when the
  payload names a guarded word. As in `guard-destructive` (#1895), it asks where the host shows a hook
  ask and exits 2 elsewhere, instead of passing as "no command".

Wrappers: each command is split on `;`, `|`, `&&`, `||` and `&`, and leading `VAR=value` prefixes are
removed. The rules look for the command anywhere in a segment, so `env`, `sudo`, `nohup`, `time`,
`timeout`, `xargs`, `exec` and `command` do not hide it. A quoted span without blanks is unquoted
(`"main"` is `main`). Other quoted spans are data.

Known limits, because the guard is a seatbelt and not a boundary (`docs/DIRECTION.md`, invariant 9).
These pass, and `known_limits_of_the_net_stay_open` pins them: an interpreter given a protected path
(`python3 fix.py .claude/settings.json`), `rm` of a variable assigned outside the command, a recursive
copy into the parent of a protected directory, a `gh release` whose verb is a variable, a command sent
through `ssh`, and `git` named with its path. A command built in pieces from variables can also pass.

A redirect into a protected directory asks when the command enters it with `cd` or `pushd`, or when a
variable takes its path from `=`, `for ... in` or `read` (#2220). These forms still pass, and the same test
pins them:

- The path reaches the redirect another way: `H=.claude/hooks; cd "$H"`, `set --` with `$1`, `mapfile`, a
  list kept in a temporary file, or `find ... -exec ... \; | while read`.
- The `$(...)` in the path of the `cd` holds a `;`, `&` or `|`.
- The target of a loop is more than its variable (`> "$f.new"`, `> "$dir/$f"`), or the target after a `cd`
  starts with `././` or is a dotfile.
- `prettier --write` on a protected file.
- A script written in a quoted heredoc and run by the same command, or a heredoc body piped to a shell.
- A quoted heredoc opened inside a comment or inside an unquoted heredoc, or whose last body line ends in
  `\` when the tag appears again later.
- Some guarded actions written in an unusual way: inside `bash -c`, `gh api` with a quoted `;` before its
  method; `gh api` with the merge path after a variable; `gh release $(echo create)`; `bash -c"..."` with no
  blank; `npm --prefix "$p" publish`; `GH_REPO=` before `gh issue comment`; `HOME=` exported before
  `navori merge`; and, inside a `$(...)` of several lines, `git push` with a quoted `|` in an option.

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

1. Role: a valid consent at `orchestrated` (a `knownReds` entry the consent does not cover refuses as
   `consent`), run from the director checkout (`director-checkout`), and a live lease of this session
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
   One other red is passed over: a check of a cancelled `pull_request` run, when another run of the
   same workflow and commit concluded `success` with that same job green (for a matrix job
   cancelled before it expanded, all of its expansions). This includes a job that really failed
   before its run was cancelled. The row records it as `superseded-run:<id>`.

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
- the consent grants nothing in this checkout (stale or wider than consented);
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

The permission overlay, under `mode: orchestrated`, allows on Claude Code the commands that read
(`status`, `inbox`, `verify`) and the director's writers `log`, `report` and `queue add` (spec 0082
R4). `queue resolve` and `release` stay in `ask` and also check for a terminal themselves. Pi keeps
asking for the three writers.

`autonomy-guard` denies every `navori director` call from a subagent (a hook input with `agent_id`)
except `inbox`, and `navori worktree reclaim`, with the rule `merge-from-agent`. A subagent inherits
the director's session id, so without this it could write the director's second review and
`navori merge` would accept it.

Accepted limit (spec 0082 R4, chosen by the owner): the guard is the only barrier between a subagent
and the director's writers. It protects against a subagent's mistake, not against one that evades the
hook on purpose (`sh -c`, a script file) or an engine without the hook (Codex). It also relies on
the host sending `agent_id`: Claude Code does since 2.1.69, and `navori doctor` warns in orchestrated
mode when the `claude` on PATH is older (other machines and IDE hosts are not checked). A host that
stops sending `agent_id` is not detected. The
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
the pinned TS roster and asset table have neither the block nor the skill.

## Codex

The key gives Codex nothing. The overlay is not applied to it (`overlay.rs:7`), no autonomy guard is
registered for it, and the native comment grant skips it.

The director lease taker arrives in E4 (see "Merge and director log, E3").
