#!/usr/bin/env bash
#
# PreToolUse(Bash): a `gh pr create` that did NOT come from the
# `publisher` is raised to a user confirmation.
#
# WHY (#705): the publisher is the single owner of commit+PR, and it is invoked on
# 15% of the PRs this harness opens. The rate is not uniform — one park repo
# runs at 48%, and the repo that PUBLISHES the publisher sat at 0 of 101. The
# confound was checked and does not hold: in the sessions where subagents were
# demonstrably available and used, the publisher was still never called. The publisher
# is not skipped; its antechamber is never entered, because `gh pr create` falls
# out of whatever the main agent was already doing and nothing interrupts it.
#
# So this hook interrupts, and does no more than that. It does NOT block: a
# session where the operator forbids subagents has no way to reach the publisher,
# and a hook that made PRs impossible there would be worse than the deviation it
# corrects. `ask` keeps the decision with the human while removing the one thing
# measured to fail — a layer that only suggests.
# Blocking classification (#1117):
#   - an unreadable `tool_input.command` or invalid UTF-8 (#1895, #1874): hard — fail closed, nothing was
#     evaluated, and the call would otherwise pass as allowed; the message says to confirm it manually. Claude
#     in default/acceptEdits/auto gets an `ask` instead; Codex, Pi and the no-ask modes exit 2.
set -euo pipefail

# Command extraction (payload → $cmd). Shared body, single source of truth.
nv_payload_fields="agent_id permission_mode subagent_id tool_input.command"
payload_load() { :; }
# navori:include extract-cmd

# Gate to `gh pr create` only. $TRIGGER_RE is consumed by the shared detector
# inlined below, which splits compound commands on && || ; | and matches at a
# segment START — so `git push … && gh pr create …` is caught and an
# `echo "gh pr create"` is not.
TRIGGER_RE='^gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$)'
# Literal substring every branch of $TRIGGER_RE needs, read by the fast path in
# the shared detector (spec 0016). `create` rather than `gh`: both are necessary
# conditions, and the rarer one skips the fork on more commands. Keep NEXT to
# the regex — a branch added there without its token here loses the shortcut.
TRIGGER_TOKENS='create'
# navori:include gate-trigger

# THE CHEAP GATE, and it comes before everything that costs a process.
#
# This hook fires on EVERY Bash call and does real work on almost none of them,
# and until this line it paid for that privilege twice: `extract_cmd` forks jq
# (or node) to read the command, and the `skip` record forks jq again to write
# "I ran and it was not a PR". Measured on a `git status` payload: 24.8 ms per
# Bash call, half of the ~48 ms that already forced `audit-log.sh` to be
# redesigned.
#
# `has_trigger_token` answers from the payload navori already has in memory,
# with no fork at all, and its answer is a proof rather than a guess: the
# command is a substring of the payload, and JSON escaping cannot break a token
# apart. No token in the payload → no segment can match → nothing here concerns
# this hook.
#
# WHAT IS GIVEN UP: the `skip` record for those calls. It says "the hook ran and
# the command was not a PR" — 99.9% of its firings — and it cost two forks to
# produce. Every record that carries information (`ask`, `allow`) is still
# written below. Same trade as #696, for the same reason.
has_trigger_token "${payload:-}" || exit 0

payload_load
cmd=$(extract_cmd)

navori_audit_name="pr-publisher-confirm"
navori_audit_phase="PreToolUse"
navori_audit_tool="Bash"
# Fail-open no-ops, overwritten by the real definitions the include brings in.
# Same contract as the sibling gates: a recorder may never kill what it observes.
navori_audit_begin() { :; }
navori_audit_log() { :; }
# navori:include audit-repo
# navori:include audit-log
navori_audit_begin

# The verdict is derived once, in a trap, rather than by a call per branch —
# this fires on EVERY Bash call and does real work on almost none of them.
navori_audit_verdict="skip"
navori_audit_reason="el comando no abre un PR"
navori_audit_on_exit() {
  navori_audit_log "$navori_audit_verdict" "$navori_audit_reason" || true
  return 0
}
trap navori_audit_on_exit EXIT

# SAFE FAILURE (#1895). Speaks at THIS call site (a partial never carries host output; the decision
# comes from `nv_safe_failure_plan`). `$1` cause, `$2` 1 when `permission_mode` decides (an unreadable
# field), 0 when any mode on the Claude copy asks (the invalid-UTF-8 boundary). Claude: `ask` on
# stdout, exit 0; everything else: the reason on stderr, exit 2 — byte for byte like the native
# `payload::unreadable_evaluation` / `runner::safe_failure`.
nv_fail_safe() {
  nv_safe_failure_plan pr-publisher-confirm "$1" "$2"
  navori_audit_reason=""
  if [ "$nv_sf_ask" = 1 ]; then
    navori_audit_verdict="ask"
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"%s"}}\n' "$nv_sf_reason"
    exit 0
  fi
  echo "$nv_sf_reason" >&2
  navori_audit_verdict="block"
  exit 2
}

# UTF-8 BOUNDARY (#1895): see `comment-draft-confirm.sh`.
if ! nv_payload_utf8; then
  nv_fail_safe "a payload field is not valid UTF-8" 0
fi

# An EMPTY $cmd means nothing could be read from the tool input, not "some command that isn't a PR".
# Unlike the quality gate, an empty command stays quiet — a prompt on every Bash call would train the
# user to dismiss it unread — EXCEPT when the payload carries a command string the sed fallback could
# not read (`\uXXXX`, an invalid escape): that fails safe (#1895). It is reached only after
# `has_trigger_token`, so the extra prompt needs the word "create" in the payload.
if [ -z "$cmd" ] && payload_unreadable tool_input.command; then
  nv_fail_safe "tool_input.command could not be read without jq or node" 1
fi
[ -n "$cmd" ] || exit 0
is_scan_trigger "$cmd" || exit 0

# Who is running it. Inside a subagent the host sends a real `agent_id` on the
# tool phases; the main thread sends none. Measured over the park's audit logs:
# 10,879 events carried a real id and every one of them resolved to a subagent.
#
# Read HERE, not at the top: `payload_field` may spawn a process, and by this
# line we already know the command is the rare one that needs the answer.
#
# It names SOME subagent, not specifically the publisher — a `scout` opening a
# PR would pass. That is deliberate: this is a routing nudge, not a security
# boundary, and the detector cannot see through `sh -c` either.
#
# CODEX (spec 0041 R10): Codex hooks cannot emit `ask` and a `.codex/rules`
# `prompt` rule only confirms on the main thread — it is silent inside the
# publisher subagent (live probe V1) — so the Codex copy denies instead:
# deny-as-confirmation, decided by `$0` like `comment-draft-confirm.sh`. It runs
# BEFORE the subagent allow, because the publisher is exactly where the
# unconfirmed `gh pr create` happens. Fixed by construction: no jq needed.
case "$0" in
  *".codex/hooks/"*)
    navori_audit_verdict="deny"
    navori_audit_reason="gh pr create requires user confirmation (Codex)"
    # The outer process deadline also covers synchronous Git/state resolution.
    # Only a complete deny is forwarded; a missing, stale or stalled CLI falls back.
    if command -v node >/dev/null 2>&1 && command -v navori >/dev/null 2>&1; then
      if printf '%s' "$payload" | node -e '
        const {spawn}=require("node:child_process");
        let raw="", out="", failed=false;
        process.stdin.on("data", chunk => {raw+=chunk;if(Buffer.byteLength(raw)>65536)failed=true;});
        process.stdin.on("end", () => {
          if(failed){process.exitCode=1;return;}
          const child=spawn("navori",["codex","approval","request"],{detached:true,stdio:["pipe","pipe","ignore"]});
          const stop=()=>{failed=true;try{process.kill(-child.pid,"SIGKILL")}catch{}};
          const timer=setTimeout(stop,5000);
          child.on("error",()=>{clearTimeout(timer);process.exitCode=1;});
          child.stdin.on("error",()=>{});
          child.stdout.on("data",chunk=>{out+=chunk;if(Buffer.byteLength(out)>65536)stop();});
          child.on("close",code=>{
            clearTimeout(timer);
            try{
              const result=JSON.parse(out), h=result.hookSpecificOutput;
              if(failed||code!==0||Object.keys(result).length!==1||h.hookEventName!=="PreToolUse"||h.permissionDecision!=="deny"||typeof h.permissionDecisionReason!=="string")throw Error();
              process.stdout.write(JSON.stringify(result)+"\n");
            }catch{process.exitCode=1;}
          });
          child.stdin.end(raw);
        });
      ' 2>/dev/null; then
        exit 0
      fi
    fi
    printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"[navori] this `gh pr create` opens a PR and Codex hooks cannot prompt. Show the user the title and body, and let them confirm and run the command themselves."}}'
    exit 0
    ;;
esac

# PI (spec 0048 D5, R4-R6): Pi has no host permission prompt, so its copy asks ALWAYS, for the main
# thread and for a subagent alike, BEFORE the subagent allow below: the publisher is exactly where the
# unconfirmed `gh pr create` happens. Decided by `$0`, like the Codex arm. The Pi extension resolves
# the `ask`: a confirmation showing the title/body in the interactive parent, refusal plus relay to the
# parent (R6) in a child or without UI. The body file is named in `navoriBodyFiles` so the approval is
# bound to its content. No parser at all still asks, with a fixed reason: this arm never goes quiet.
case "$0" in
  *"/.pi/navori/"*)
    navori_audit_verdict="ask"
    navori_audit_reason="gh pr create requires user confirmation (Pi)"
    nv_kind="gh-pr-open"
    nv_label="a GitHub pull request"
    NV_FALLBACK_REASON="[navori] this call opens a GitHub pull request and its draft could not be read or rendered (no readable body, or no jq/node on PATH to parse it). Review the exact command above before confirming."
    nv_have_jq=0
    command -v jq >/dev/null 2>&1 && nv_have_jq=1
    nv_have_node=0
    command -v node >/dev/null 2>&1 && nv_have_node=1
    if [ "$nv_have_jq" = 0 ] && [ "$nv_have_node" = 0 ]; then
      printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"%s"}}\n' "$NV_FALLBACK_REASON"
      exit 0
    fi
    # navori:include draft-body
    navori_draft_body
    nv_pi_files=0
    [ -z "$nv_bound_file" ] || nv_pi_files=1
    if [ "$nv_have_jq" = 1 ]; then
      jq -cn --arg r "$nv_reason" --arg f "$nv_pi_files:$nv_bound_file" \
        '{hookSpecificOutput:{hookEventName:"PreToolUse",permissionDecision:"ask",permissionDecisionReason:$r}}
          + (if ($f | startswith("1:")) then {navoriBodyFiles: [$f[2:]]} else {} end)'
    else
      NV_R="$nv_reason" NV_F="$nv_pi_files:$nv_bound_file" node -e 'const out={hookSpecificOutput:{hookEventName:"PreToolUse",permissionDecision:"ask",permissionDecisionReason:process.env.NV_R}};if(process.env.NV_F.startsWith("1:"))out.navoriBodyFiles=[process.env.NV_F.slice(2)];process.stdout.write(JSON.stringify(out))'
    fi
    exit 0
    ;;
esac

navori_pr_agent=$(payload_field agent_id)
[ -n "$navori_pr_agent" ] || navori_pr_agent=$(payload_field subagent_id)
if [ -n "$navori_pr_agent" ]; then
  navori_audit_verdict="allow"
  navori_audit_reason="el PR viene de un subagente"
  exit 0
fi

navori_audit_verdict="ask"
navori_audit_reason="PR abierto fuera del publisher"

# `ask` routes the call to the user instead of resolving it. The reason is what
# they read, so it says what the publisher adds and how to get it — a prompt that
# only says "are you sure" is a tax, not a routing signal.
#
# jq builds it: the reason travels inside JSON and a hand-rolled string would
# break on the first quote. No jq (not preinstalled on macOS) → stay silent
# rather than emit malformed JSON, which the host rejects with a wall of schema
# text that teaches the user to ignore this hook.
command -v jq >/dev/null 2>&1 || exit 0

# The message lands in its own assignment rather than inline in the jq call.
# A heredoc nested inside `"$( ... )"` is parsed by the shell BEFORE the quoted
# delimiter takes effect for the outer context, so the apostrophe in "repo's"
# and the backticks around `gh pr create` opened quotes that were never closed
# and the file failed `bash -n` outright. Caught by the syntax check; it would
# have shipped a hook that cannot run to every repo in the park.
navori_pr_reason=$(cat <<'MSG'
[navori] this `gh pr create` does not come from the publisher.

The publisher is the single owner of commit+PR: it applies the title/body format
this repo uses and runs the git/gh pre-flight before opening anything.

Delegate it with the Agent tool (subagent_type: publisher), or confirm to
open this PR by hand — a rollout PR, a revert, or a session where subagents are
unavailable are all legitimate reasons to do so.
MSG
)

jq -cn --arg reason "$navori_pr_reason" '{hookSpecificOutput:{hookEventName:"PreToolUse",permissionDecision:"ask",permissionDecisionReason:$reason}}'
exit 0
