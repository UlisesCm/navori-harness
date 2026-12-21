#!/usr/bin/env bash
#
# PreToolUse(Bash): a `gh pr create` without a green full gate for
# the bytes it publishes is raised to a user confirmation.
#
# WHY (spec 0075 R10): opening a PR from the main session asks nothing when a green `full` gate
# exists for the bytes being published (`navori gate probe --full`: clean tree, record of
# `qualityGate.full`). Without it the call asks, naming the missing gate and the command that
# produces it (`navori gate full`). A subagent always asks. It does NOT block where the host can
# show a prompt: `ask` keeps the decision with the human. Where it cannot (bypassPermissions,
# dontAsk, plan, unknown mode) a missing green is refused with exit 2 and never passes silently.
# The hook id stays `pr-publisher-confirm` (the publisher it was named after is retired).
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
TRIGGER_RE='^gh[[:space:]]+pr[[:space:]]+(create|ready|edit)([[:space:]]|$)'
# Literal substring every branch of $TRIGGER_RE needs, read by the fast path in
# the shared detector (spec 0016). `create` rather than `gh`: both are necessary
# conditions, and the rarer one skips the fork on more commands. Keep NEXT to
# the regex — a branch added there without its token here loses the shortcut.
TRIGGER_TOKENS='create ready edit'
# navori:include gate-trigger

# THE CHEAP GATE, and it comes before everything that costs a process.
#
# This hook fires on EVERY Bash call and does real work on almost none of them,
# and until this line it paid for that privilege twice: `extract_cmd` forks jq
# (or node) to read the command, and the `skip` record forks jq again to write
# "I ran and it was not a PR". Measured on a `git status` payload: 24.8 ms per
# Bash call.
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

# SAFE FAILURE (#1895). Speaks at THIS call site (a partial never carries host output; the decision
# comes from `nv_safe_failure_plan`). `$1` cause, `$2` 1 when `permission_mode` decides (an unreadable
# field), 0 when any mode on the Claude copy asks (the invalid-UTF-8 boundary). Claude: `ask` on
# stdout, exit 0; everything else: the reason on stderr, exit 2 — byte for byte like the native
# `payload::unreadable_evaluation` / `runner::safe_failure`.
nv_fail_safe() {
  nv_safe_failure_plan pr-publisher-confirm "$1" "$2"
  if [ "$nv_sf_ask" = 1 ]; then
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"%s"}}\n' "$nv_sf_reason"
    exit 0
  fi
  echo "$nv_sf_reason" >&2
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
# Spec 0076 R9: `gh pr ready`/`gh pr edit` are a Claude-only arm. Codex and Pi stay scoped to
# `gh pr create`: for them a ready/edit is not a trigger (skip), exactly as before.
navori_pr_creates=1
TRIGGER_RE='^gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$)'
TRIGGER_TOKENS='create'
is_scan_trigger "$cmd" || navori_pr_creates=0
case "$0" in
  *".codex/hooks/"* | *"/.pi/navori/"*) [ "$navori_pr_creates" = 1 ] || exit 0 ;;
esac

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

# Spec 0075 R10: a main session passes when `navori gate probe --full` finds a green `full` gate for
# the clean tree. A subagent never does: it always falls through to the ask. Read only; any failure
# (no navori on PATH, an older CLI answering exit 2, a crash) is a miss, so the probe can only ever
# skip the prompt for bytes the green covers. Every GIT_* is scrubbed except GIT_INDEX_FILE.
navori_pr_scrubbed() {
  navori_pr_index=${GIT_INDEX_FILE:-}
  case "$navori_pr_index" in ''|/*) ;; *) navori_pr_index="$PWD/$navori_pr_index" ;; esac
  # In a worktree reached by `cd` (spec 0082 R5) an index file of the hook's directory means nothing.
  [ -z "$navori_pr_dir" ] || navori_pr_index=''
  env \
    -u GIT_ALTERNATE_OBJECT_DIRECTORIES -u GIT_CONFIG -u GIT_CONFIG_PARAMETERS \
    -u GIT_CONFIG_COUNT -u GIT_OBJECT_DIRECTORY -u GIT_DIR -u GIT_WORK_TREE \
    -u GIT_IMPLICIT_WORK_TREE -u GIT_GRAFT_FILE -u GIT_INDEX_FILE \
    -u GIT_NO_REPLACE_OBJECTS -u GIT_REPLACE_REF_BASE -u GIT_PREFIX \
    -u GIT_SHALLOW_FILE -u GIT_COMMON_DIR \
    ${navori_pr_index:+"GIT_INDEX_FILE=$navori_pr_index"} \
    "$@"
}
navori_pr_dir=''
navori_pr_body=$cmd
# Spec 0082 R5: a FIRST segment `cd <path> &&` is accepted only when <path> is absolute and literal
# (only A-Za-z0-9._/@+=,-, no `..`) and its canonical form is a worktree of the repository the hook
# runs in (an entry of `git worktree list --porcelain`, canonicalized too). It then sets
# `navori_pr_dir` (canonical) and `navori_pr_body` (the rest); the gate probes run in that directory.
# Every other `cd` stays in the body, where `navori_pr_companion_ok` refuses it. Same as the native
# `lead_cd` and `worktree_dir`.
navori_pr_canon() { (cd -P -- "$1" 2>/dev/null && pwd -P); }
navori_pr_split_cd() {
  nv_cd_re='^[[:space:]]*cd[[:space:]]+(/[A-Za-z0-9._/@+=,-]+)[[:space:]]*&&'
  [[ "$cmd" =~ $nv_cd_re ]] || return 0
  nv_cd_path=${BASH_REMATCH[1]}
  case "$nv_cd_path" in *..*) return 0 ;; esac
  nv_cd_rest=${cmd#"${BASH_REMATCH[0]}"}
  nv_cd_real=$(navori_pr_canon "$nv_cd_path") || return 0
  [ -n "$nv_cd_real" ] || return 0
  nv_cd_list=$(navori_pr_scrubbed git worktree list --porcelain 2>/dev/null) || return 0
  while IFS= read -r nv_cd_line; do
    case "$nv_cd_line" in
      'worktree '*)
        nv_cd_wt=$(navori_pr_canon "${nv_cd_line#worktree }") || continue
        if [ "$nv_cd_wt" = "$nv_cd_real" ]; then
          navori_pr_dir=$nv_cd_real
          navori_pr_body=$nv_cd_rest
          return 0
        fi
        ;;
    esac
  done <<EOF
$nv_cd_list
EOF
  return 0
}
# Runs the command in the worktree reached by the leading `cd`, or here.
navori_pr_in_dir() {
  if [ -n "$navori_pr_dir" ]; then
    (cd -- "$navori_pr_dir" && "$@")
  else
    "$@"
  fi
}
navori_pr_full_green() {
  command -v navori >/dev/null 2>&1 || return 1
  navori_pr_in_dir navori_pr_scrubbed navori gate probe --full >/dev/null 2>&1
}
# Spec 0076 R3: a green `fast` for the clean tree (working tree, index and record agree) whose index
# is also HEAD's tree: a PR publishes HEAD. Same reading as the native `fast_green`.
navori_pr_fast_green() {
  command -v navori >/dev/null 2>&1 || return 1
  navori_pr_in_dir navori_pr_scrubbed navori gate probe --clean >/dev/null 2>&1 || return 1
  navori_pr_in_dir navori_pr_scrubbed git diff-index --cached --quiet HEAD -- >/dev/null 2>&1
}
# Render-time facts (spec 0076 R1, R3), shell-quoted by `navori render`: `autonomy.delivery`
# (always resolved: an absent key renders its default `pr`) and the PR target. Unrendered, they stay
# a literal placeholder: never `pr`/`merge` and never a branch, so the draft arm asks.
navori_pr_delivery={{shq:autonomy.delivery}}
navori_pr_target={{shq:prTarget}}
# The draft arm: succeeds only for ONE `gh pr create` segment that is a draft (`--draft`, `--draft=true`,
# `-d`), names no repo or head, and whose EXPLICIT `--base`/`-B` equals the PR target (no base would open
# against the repo default branch), with no other segment changing the repo or cwd. Quoted spans are
# replaced by `_Q_` (a `--draft` inside a title is not a flag), a base spelled `"dev"` is unquoted
# first, and anything the parse cannot read (a leftover quote, `$`, backtick, backslash, parenthesis,
# a short cluster holding d, R, H or B) is NOT a draft. Every doubt asks: a false positive here would
# skip a prompt. Same reading as the native `draft_form`.
navori_pr_draft_form() {
  case "$navori_pr_delivery" in
    pr | merge) ;;
    *) return 1 ;;
  esac
  case "$navori_pr_target" in '' | '<not configured'* | *[!A-Za-z0-9._/-]*) navori_pr_target='' ;; esac
  nv_s=${navori_pr_body//$'\n'/$'\x01'}
  nv_s=$(printf '%s' "$nv_s" | sed -E \
    -e "s/(^|[[:space:]])(--base|-B)[[:space:]=]+(\"([A-Za-z0-9._\/-]+)\"|'([A-Za-z0-9._\/-]+)')/\\1\\2=\\4\\5/g" \
    -e "s/\"[^\"]*\"|'[^']*'/_Q_/g")
  case "$nv_s" in *[\"\'\`\\\$\(\)]*) return 1 ;; esac
  nv_s=${nv_s//'2>&1'/ } # a stderr merge is no companion segment
  nv_s=${nv_s//[\;\&\|$'\x01']/$'\n'}
  nv_count=0
  nv_hit=''
  while IFS= read -r nv_seg; do
    if [[ "$nv_seg" =~ gh[[:space:]]+pr[[:space:]]+create ]]; then
      [[ "$nv_seg" =~ ^[[:space:]]*gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$) ]] || return 1
      nv_count=$((nv_count + 1))
      nv_hit=$nv_seg
    elif ! navori_pr_companion_ok "$nv_seg"; then
      return 1
    fi
  done <<EOF
$nv_s
EOF
  [ "$nv_count" = 1 ] || return 1
  nv_draft=0
  nv_based=0
  nv_want=''
  while IFS= read -r nv_tok; do
    [ -n "$nv_tok" ] || continue
    if [ -n "$nv_want" ]; then
      nv_want=''
      [ -n "$navori_pr_target" ] && [ "$nv_tok" = "$navori_pr_target" ] || return 1
      continue
    fi
    case "$nv_tok" in
      --draft | --draft=true | -d) nv_draft=1 ;;
      --draft=*) return 1 ;;
      --base | -B) nv_want=1; nv_based=1 ;;
      --base=* | -B=*)
        nv_based=1
        nv_val=${nv_tok#*=}
        [ -n "$navori_pr_target" ] && [ "$nv_val" = "$navori_pr_target" ] || return 1
        ;;
      -B?*)
        nv_based=1
        nv_val=${nv_tok#-B}
        [ -n "$navori_pr_target" ] && [ "$nv_val" = "$navori_pr_target" ] || return 1
        ;;
      --repo | --repo=* | -R | -R?* | --head | --head=* | -H | -H?*) return 1 ;;
      -[A-Za-z][A-Za-z]*) case "$nv_tok" in *[dRHB]*) return 1 ;; esac ;;
    esac
  done <<EOF
$(printf '%s\n' "$nv_hit" | tr -s ' \t' '\n\n')
EOF
  [ -z "$nv_want" ] && [ "$nv_draft" = 1 ] && [ "$nv_based" = 1 ]
}
# Whether a segment other than the one `gh pr ...` is an allowed companion: empty, `git add ...`,
# `git commit ...`, exactly `git push -u origin HEAD`, `git status ...`, or an output filter (`tail`,
# `head`, `cat`), or a read-only `gh pr view` (no `--web`/`-w`, no `-R`/`--repo`, no URL, also inside a
# short-flag cluster). Anything else (`cd`, `builtin cd`, `declare -x`, `if ...`) is not, so the branch
# asks. Same list as the native `companion_ok`.
navori_pr_companion_ok() {
  nv_w=()
  read -ra nv_w <<EOF || :
$1
EOF
  [ "${#nv_w[@]}" = 0 ] && return 0
  case "${nv_w[0]}" in
    git)
      case "${nv_w[1]:-}" in
        add | commit | status) return 0 ;;
        push) [ "${#nv_w[@]}" = 5 ] && [ "${nv_w[2]}" = -u ] && [ "${nv_w[3]}" = origin ] && [ "${nv_w[4]}" = HEAD ] && return 0 ;;
      esac
      ;;
    tail | head | cat) return 0 ;;
    gh)
      [ "${nv_w[1]:-}" = pr ] && [ "${nv_w[2]:-}" = view ] || return 1
      for nv_a in "${nv_w[@]:3}"; do
        case "$nv_a" in
          --web* | --repo*) return 1 ;;
          --*) ;;
          -*[wR]*) return 1 ;;
          *://*) return 1 ;;
        esac
      done
      return 0
      ;;
  esac
  return 1
}
# Succeeds only when the body is ONE `gh pr create` segment at a segment start plus allowed companions,
# with no quote, `$`, backtick, backslash or parenthesis left once quoted spans are blanked: the chain
# cannot change the repo or cwd. Gates the full-green pass after a `cd` into a worktree. Same reading
# as the native `lone_create_chain`.
navori_pr_create_chain() {
  nv_s=${navori_pr_body//$'\n'/$'\x01'}
  nv_s=$(printf '%s' "$nv_s" | sed -E -e "s/\"[^\"]*\"|'[^']*'/_Q_/g")
  case "$nv_s" in *[\"\'\`\\\$\(\)]*) return 1 ;; esac
  nv_s=${nv_s//'2>&1'/ }
  nv_s=${nv_s//[\;\&\|$'\x01']/$'\n'}
  nv_count=0
  while IFS= read -r nv_seg; do
    if [[ "$nv_seg" =~ gh[[:space:]]+pr[[:space:]]+create ]]; then
      [[ "$nv_seg" =~ ^[[:space:]]*gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$) ]] || return 1
      nv_count=$((nv_count + 1))
    elif ! navori_pr_companion_ok "$nv_seg"; then
      return 1
    fi
  done <<EOF
$nv_s
EOF
  [ "$nv_count" = 1 ]
}
# `gh pr ready`/`gh pr edit` (spec 0076 R9): succeeds only at delivery `pr`/`merge` (or unset) for ONE
# such segment with no repo flag or URL (`:` in any token), no segment that changes the repo or cwd,
# and for `edit` only `--body-file`/`-F` and `--title`/`-t`. Same reading as the native `edit_form`.
navori_pr_edit_form() {
  case "$navori_pr_delivery" in
    pr | merge) ;;
    *) return 1 ;;
  esac
  nv_s=${navori_pr_body//$'\n'/$'\x01'}
  nv_s=$(printf '%s' "$nv_s" | sed -E -e "s/\"[^\"]*\"|'[^']*'/_Q_/g")
  case "$nv_s" in *[\"\'\`\\\$\(\)]*) return 1 ;; esac
  nv_s=${nv_s//'2>&1'/ } # a stderr merge is no companion segment
  nv_s=${nv_s//[\;\&\|$'\x01']/$'\n'}
  nv_count=0
  nv_hit=''
  while IFS= read -r nv_seg; do
    if [[ "$nv_seg" =~ gh[[:space:]]+pr[[:space:]]+(create|ready|edit) ]]; then
      [[ "$nv_seg" =~ ^[[:space:]]*gh[[:space:]]+pr[[:space:]]+(ready|edit)([[:space:]]|$) ]] || return 1
      nv_count=$((nv_count + 1))
      nv_hit=$nv_seg
    elif ! navori_pr_companion_ok "$nv_seg"; then
      return 1
    fi
  done <<EOF
$nv_s
EOF
  [ "$nv_count" = 1 ] || return 1
  nv_n=0
  nv_edit=''
  nv_val=''
  while IFS= read -r nv_tok; do
    [ -n "$nv_tok" ] || continue
    nv_n=$((nv_n + 1))
    [ "$nv_n" -gt 2 ] || continue
    if [ "$nv_n" = 3 ]; then
      [ "$nv_tok" = edit ] && nv_edit=1
      continue
    fi
    if [ -n "$nv_val" ]; then
      nv_val=''
      continue
    fi
    case "$nv_tok" in *:* | --repo* | -R*) return 1 ;; esac
    case "$nv_tok" in
      -*) ;;
      *) continue ;;
    esac
    [ -n "$nv_edit" ] || return 1
    case "$nv_tok" in
      --body-file | -F | --title | -t) nv_val=1 ;;
      --body-file=* | --title=*) ;;
      *) return 1 ;;
    esac
  done <<EOF
$(printf '%s\n' "$nv_hit" | tr -s ' \t' '\n\n')
EOF
  [ -z "$nv_val" ]
}
# `--head`/`-H` (any spelling, deliberately loose: a false positive only asks) may name a branch whose
# bytes are not the local tree, so the green never covers it. Same pattern as the native `names_head`.
navori_pr_head_re=$'(^|[ \t\n])(--head([= \t\n]|$)|-[A-Za-z]*H)'
navori_pr_names_head=0
[[ "$cmd" =~ $navori_pr_head_re ]] && navori_pr_names_head=1
# Main session only: a subagent never passes, so the split (a `git` call) is skipped for it.
[ -n "$navori_pr_agent" ] || navori_pr_split_cd
# A leading `cd` that is not a worktree of this repo is not covered by the green of this directory.
navori_pr_stray_cd=0
nv_cd_first='^[[:space:]]*cd[[:space:]]'
[ -n "$navori_pr_dir" ] || ! [[ "$cmd" =~ $nv_cd_first ]] || navori_pr_stray_cd=1
# Spec 0076 R9: a main-session `gh pr ready`/`gh pr edit` that retargets nothing passes; any other asks.
navori_pr_reason='[navori] this `gh pr create` has no green full gate for these bytes. Run `navori gate full` on a clean tree, then open the PR; or confirm to open it without that green.'
if [ "$navori_pr_creates" = 0 ]; then
  if [ -z "$navori_pr_agent" ] && navori_pr_edit_form; then
    exit 0
  fi
  navori_pr_reason='[navori] this `gh pr ready`/`gh pr edit` is outside what passes without asking (a subagent, another repo or directory, a base, reviewers or labels, or delivery `commit`). Confirm to run it.'
fi
if [ "$navori_pr_creates" = 1 ] && [ -z "$navori_pr_agent" ] && [ "$navori_pr_names_head" = 0 ] && [ "$navori_pr_stray_cd" = 0 ] && { [ -z "$navori_pr_dir" ] || navori_pr_create_chain; } && navori_pr_full_green; then
  exit 0
fi
# Spec 0076 R3: at delivery `pr`/`merge` a main-session DRAFT into the PR target passes on the fast
# green; a non-draft keeps the full-green rule above.
if [ "$navori_pr_creates" = 1 ] && [ -z "$navori_pr_agent" ] && [ "$navori_pr_names_head" = 0 ] && navori_pr_draft_form && navori_pr_fast_green; then
  exit 0
fi


# The reason (set above) is ONE plain line (no quote, backslash or newline), so it travels inside JSON
# without jq or node: the verdict is the same on every extraction lane.

# `ask` only where the host SHOWS a hook ask (default, acceptEdits, auto; same rule as
# `nv_unreadable_asks`). Anywhere else a missing green must not pass silently: refuse on stderr.
if nv_unreadable_asks; then
  printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"%s"}}\n' "$navori_pr_reason"
  exit 0
fi
echo "$navori_pr_reason" >&2
exit 2
