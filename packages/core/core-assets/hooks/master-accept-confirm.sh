#!/usr/bin/env bash
#
# PreToolUse(Bash): `navori master accept|reject` records the user's QA verdict
# in the acceptance log (branch navori/acceptance), whoever invokes the CLI
# (navori, npx, `node …/index.js`); any mention of that branch (a push, an
# update-ref) and any `navori plan escalation-reset` ask too (flag literal or in a
# variable), so the person whose approval it records confirms it (spec 0063, spec 0039 R58).
#
# This is deliberately an interruption, not a parser for the command. The CLI
# validates the complete flag contract; this hook keeps the human in the loop.
# The v1 write forms (`master part`, `close`, `delivery-*`) are retired (exit 1, nothing
# written), so they no longer ask.
# Blocking classification (#1117):
#   - an unreadable `tool_input.command` or invalid UTF-8 (#1895, #1874): hard — fail closed, nothing was
#     evaluated, and the call would otherwise pass as allowed; the message says to confirm it manually. Claude
#     in default/acceptEdits/auto gets an `ask` instead; Codex, Pi and the no-ask modes exit 2.
set -euo pipefail

# Command extraction (payload → $cmd). Shared body, single source of truth.
nv_payload_fields="permission_mode tool_input.command"
payload_load() { :; }
# navori:include extract-cmd

# Every matching command needs this literal token, so its absence from the raw
# payload proves this hook cannot apply and avoids parsing the payload at all.
TRIGGER_TOKENS='escalation-reset navori master'
# navori:include gate-trigger

has_trigger_token "${payload:-}" || exit 0

payload_load
cmd=$(extract_cmd)



# SAFE FAILURE (#1895). Speaks at THIS call site (a partial never carries host output; the decision
# comes from `nv_safe_failure_plan`). `$1` cause, `$2` 1 when `permission_mode` decides (an unreadable
# field), 0 when any mode on the Claude copy asks (the invalid-UTF-8 boundary). Claude: `ask` on
# stdout, exit 0; everything else: the reason on stderr, exit 2 — byte for byte like the native
# `payload::unreadable_evaluation` / `runner::safe_failure`.
nv_fail_safe() {
  nv_safe_failure_plan master-accept-confirm "$1" "$2"
  if [ "$nv_sf_ask" = 1 ]; then
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"%s"}}\n' "$nv_sf_reason"
    exit 0
  fi
  echo "$nv_sf_reason" >&2
  exit 2
}

# UTF-8 BOUNDARY (#1895): see `comment-draft-confirm.sh`.
if ! nv_payload_utf8; then
  nv_fail_safe "command is not valid UTF-8" 0
fi

# An empty command is "nothing to inspect" only when the payload carries no command string; one the
# sed fallback could not read fails safe (#1895), after `has_trigger_token` like the sibling hooks.
if [ -z "$cmd" ] && payload_unreadable tool_input.command; then
  nv_fail_safe "tool_input.command could not be read without jq or node" 1
fi
[ -n "$cmd" ] || exit 0

# Same boundary as D6/R43: a command after `&&`, `;`, `|`, in a subshell or a
# command substitution is still visible. Any `navori plan escalation-reset`
# asks, whatever its flags (#1981). `navori` may be bare, run via
# npx/bunx/pnpm exec|dlx, or a path ending in `/navori`.
BOUND='(^|[;&|(`]|[[:space:]])'
RUNNER='((npx|bunx|pnpm[[:space:]]+(exec|dlx))[[:space:]]+(-[^[:space:]]+[[:space:]]+)*)?'
NAVORI="${RUNNER}([^[:space:];&|(\`]*/)?navori(@[^[:space:]]+)?"
RESET_RE="${NAVORI}[[:space:]]+plan[[:space:]]+escalation-reset([[:space:]]|\$)"
# Any invoker: `master` just needs the boundary before it (`echo masterpiece` does not match).
# Anything may sit between `master` and the verb (`master -x accept`, `master --cwd=. accept`):
# citty runs those forms. It also asks on `git diff master accept`, the safe direction.
ACCEPT_RE="master[[:space:]]+([^;&|]*[[:space:]])?(accept|reject)([[:space:];&|)<>]|\$)"
# The verb may not be spelled in the command at all (`navori master $verb S1`, `navori master
# $(echo accept)`): the text is only known to the shell. Any `navori … master` command that
# carries `$` or a backtick asks. It reads the command as typed, before the substitution rewrite
# below, and it over-asks (`master status "$PWD"`) on purpose.
DYNAMIC_RE="${BOUND}${NAVORI}[[:space:]]+([^;&|]*[[:space:]])?master([[:space:]]|\$)"
LOG_RE='[^[:space:]]*navori/acceptance'
TRIGGER_RE=".*${BOUND}(${ACCEPT_RE}|${LOG_RE}|${RESET_RE})"
dynamic_master=0
case "$cmd" in
  *'$'* | *'`'*)
    nv_nl=$'\n'
    nv_flat=$(printf '%s' "${cmd//\\"$nv_nl"/ }" | LC_ALL=C tr -d "\"'")
    if printf '%s' "$nv_flat" | LC_ALL=C grep -qE -- "$DYNAMIC_RE"; then dynamic_master=1; fi
    ;;
esac
# A command substitution starts a new command: make it a segment of its own so
# the `VAR=$(` prefix peeling in the shared scan cannot swallow it.
navori_subst='$('
navori_semi='; '
cmd="${cmd//"$navori_subst"/$navori_semi}"
# Quotes hide the boundary from `BOUND` in wrapped forms (`sh -c 'navori master
# accept'`, `eval "…"`, `navori master "accept"`): delete ONLY `"` and `'`. Never
# `\`: `navori_count_triggers` joins a `\<newline>` continuation first, and
# removing the backslash here would split the segment (spec 0052 R36). The cost
# is asking on `echo "navori master accept"`, the safe direction. A word split by
# quotes (`navo"ri`) is deliberate obfuscation this hook does not claim to catch.
# `tr`, not `${cmd//[\"\']/}`: bash 3.2's class substitution is superlinear (44 s
# on 6.5 KB). `$(…)` trims trailing newlines, harmless: the next step splits on
# newlines and an empty segment never matches.
cmd=$(printf '%s' "$cmd" | LC_ALL=C tr -d "\"'")
approval_description="the QA verdict on these slices or decisions, written to navori/acceptance"
if is_scan_trigger "$cmd"; then
  case "$cmd" in
    *navori/acceptance*) approval_description="a direct change to the acceptance log (navori/acceptance)" ;;
    *escalation-reset*) approval_description="another review round after two rejections at level 2 or higher" ;;
  esac
elif [ "$dynamic_master" = 1 ]; then
  approval_description="a navori master command whose text is built by the shell (a variable or a substitution), which can record a QA verdict on navori/acceptance"
else
  exit 0
fi

# Fixed by construction: no repository content reaches JSON, so this still
# works when jq and node are unavailable.
# Codex parses `permissionDecision` but drops `"ask"` (the call proceeds), so
# the Codex copy denies instead: deny-as-confirmation, decided by `$0` like
# `comment-draft-confirm.sh` (spec 0041 D11). Never an allow.
case "$0" in
  *".codex/hooks/"*)
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"[navori] this records that the user approved %s, and Codex hooks cannot prompt. Show the user what it approves and let them confirm and run the command themselves."}}\n' "$approval_description"
    ;;
  *)
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"[navori] this records that you approved %s. Confirm only if you reviewed it."}}\n' "$approval_description"
    ;;
esac
