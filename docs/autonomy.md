# Autonomy

Autonomy lets a project opt into orchestrated work: a director session merges what the flight
rules cover, and everything else goes to a queue for the user. This page covers the E1 surface:
the key, the consent, the flight rules and the permission overlay. Director, `navori merge` and the
decision queue are not shipped yet.

Read the decision in [DIRECTION.md](DIRECTION.md), invariant 9: autonomy is a seatbelt, not a boundary.

## The key

Set it only in the project's own `navori.config.json`. The key is read from that checkout's file
only (`crates/navori-core/src/autonomy/mod.rs:303`), never from an inherited layer. `doctor` does not
check it.

```jsonc
"autonomy": {
  "mode": "orchestrated",            // "off" | "routine" | "orchestrated"
  "integrationBranches": ["dev"],    // exact names, no wildcards, never "main"
  "mergeMethod": "merge",            // "merge" | "squash" | "rebase"; default "merge"
  "knownReds": [
    { "workflow": "CI", "job": "e2e-macos", "issue": 1234, "expires": "2026-12-31" }
  ]
}
```

- Any invalid value fails and names its key path, for example `autonomy.mode`.
- `off`: nothing is granted. Without the key, render and behaviour are unchanged.
- `routine`: accepted and validated, but in E1 it grants nothing beyond `off`. Its Pi extension
  behaviour belongs to Spec 0065 and is not shipped here.
- `orchestrated`: in E1 no code path acts on this level. The permission overlay depends only on the
  key being present (see "Permission overlay").
- The effective level is the consented level while consent is `Valid`. Otherwise it is `off`
  (`crates/navori-core/src/autonomy/consent.rs:263-264` for the level check, `:290-297` for the valid result).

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

- `autonomy`: canonical JSON of the `autonomy` subtree without `knownReds`.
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

## Permission overlay (E1)

The overlay is added whenever the key is present, in any `mode` and with or without valid consent. It
is added only to Claude Code and Pi (`claude_settings.rs:988`, `pi_engine.rs:320`). It adds deny and ask
rules, and one allow rule for a read-only command. Without the key nothing is added.

| Rule | Effect |
|---|---|
| deny `Edit(~/.navori/autonomy/**)`, `Write(~/.navori/autonomy/**)` | agents cannot edit the consent store |
| ask `Bash(navori autonomy consent*)` | consent always asks |
| ask `Edit(/.navori/flight-rules.json)`, `Write(/.navori/flight-rules.json)` | editing flight rules asks |
| ask `Edit(/navori.config.json)`, `Write(/navori.config.json)` | editing the project config asks |
| allow `Bash(navori autonomy status*)` | status is read-only |

The rules are copied as rendered (`overlay.rs:20-26`), with the leading `/`. Editing
`.navori/flight-rules.json` invalidates consent through its hash. Editing the `autonomy` key does too.
Editing other keys of `navori.config.json` does not. The local `knownReds` does not count: the hash
uses the list on `origin`.

## Seatbelt limits

This is a seatbelt against skipping a step by accident, not a boundary.

- The agent runs as the same user. It can write files indirectly, or publish through a script, and
  the overlay does not see that.
- A process that forges `HOME`, `GIT_DIR` or `GIT_COMMON_DIR` can read another consent store or
  another repository.
- Rulesets and credentials are the real boundary.

## Planned for E2 (not shipped in E1)

- `gh pr merge` will ask in every form (`--auto`, `-R`).
- With `mode: orchestrated` in the config, `gh issue create` will leave `ask` and join `allow`,
  without waiting for consent. The reason is that creating an issue in the project's own repository
  is low risk. Until E2 ships, `gh issue create` keeps its ask rule and the `comment-draft-confirm`
  hook keeps asking.
- An `autonomy-guard` hook will deny pushes to `main`, publishing, releases, tags and
  `gh pr merge --admin`, and ask on other integration-branch and cross-repo writes.

`navori merge` and the director arrive in E3 and E4.
