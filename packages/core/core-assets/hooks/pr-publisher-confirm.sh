#!/usr/bin/env bash
#
# PreToolUse(Bash): a `gh pr create|ready|edit` that the hook cannot prove safe is raised to a user
# confirmation or returned to the agent.
#
# WHY (spec 0075 R10): opening a PR from the main session asks nothing when a green `full` gate
# exists for the bytes being published (`navori gate probe --full`: clean tree, record of
# `qualityGate.full`). Without it the call asks, naming the missing gate and the command that
# produces it (`navori gate full`). A subagent always asks. A prompt keeps the decision with the
# human; where the host cannot show one (bypassPermissions, dontAsk, plan, unknown mode) the call is
# refused with exit 2 and never passes silently. One exit 2 is not a refusal: a command whose
# destination is proved but whose form cannot be read goes back to the agent, to be repeated alone
# (see `navori_pr_decide`).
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
navori_pr_cd=none
navori_pr_dir=''
navori_pr_body=$cmd
# Spec 0082 R5: a leading `cd <path>` is accepted only when <path> is absolute and literal
# (A-Za-z0-9._/@+=,-, plus blanks inside one pair of quotes, no `..`), followed by `&&`, `;` or a
# newline, and its canonical form is a worktree of the repository the hook runs in (an entry of
# `git worktree list --porcelain`, canonicalized too). It then sets `navori_pr_cd=own`,
# `navori_pr_dir` (canonical) and `navori_pr_body` (the rest); the gate probes run in that directory.
# Any other leading `cd` is `stray`, which asks. Same as the native `lead_cd` and `worktree_dir`.
navori_pr_canon() { (cd -P -- "$1" 2>/dev/null && pwd -P); }
navori_pr_split_cd() {
  nv_cd_re='^[[:space:]]*cd[[:space:]]'
  [[ "$cmd" =~ $nv_cd_re ]] || return 0
  navori_pr_cd=stray
  nv_cd_re=$'^[[:space:]]*cd[ \t]+(/[A-Za-z0-9._/@+=,-]+|"/[A-Za-z0-9._/@+=, -]+"|\'/[A-Za-z0-9._/@+=, -]+\')[ \t]*(&&|;|\n)'
  [[ "$cmd" =~ $nv_cd_re ]] || return 0
  nv_cd_path=${BASH_REMATCH[1]}
  nv_cd_rest=${cmd#"${BASH_REMATCH[0]}"}
  nv_cd_path=${nv_cd_path//[\"\']/}
  case "$nv_cd_path" in *..*) return 0 ;; esac
  nv_cd_real=$(navori_pr_canon "$nv_cd_path") || return 0
  [ -n "$nv_cd_real" ] || return 0
  nv_cd_list=$(navori_pr_scrubbed git worktree list --porcelain 2>/dev/null) || return 0
  while IFS= read -r nv_cd_line; do
    case "$nv_cd_line" in
      'worktree '*)
        nv_cd_wt=$(navori_pr_canon "${nv_cd_line#worktree }") || continue
        if [ "$nv_cd_wt" = "$nv_cd_real" ]; then
          navori_pr_cd=own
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
# a literal placeholder: never `pr`/`merge` and never a branch, so nothing returns or passes as a draft.
navori_pr_delivery={{shq:autonomy.delivery}}
navori_pr_target={{shq:prTarget}}
# Whether a segment other than the `gh pr ...` ones is an allowed companion: empty, `git add ...`,
# `git commit ...`, exactly `git push -u origin HEAD`, `git status ...`, or an output filter (`tail`,
# `head`, `cat`), or a read-only `gh pr view` (no `--web`/`-w`, no `-R`/`--repo`, no URL, also inside a
# short-flag cluster). Anything else (`cd`, `builtin cd`, `declare -x`, `if ...`) is not, so the
# command is not readable. Same list as the native `companion_ok`.
navori_pr_companion_ok() {
  # zsh keeps an empty word after trailing blanks; bash does not. Only space and tab (C locale): a
  # carriage return is a word to bash.
  nv_c=${1%"${1##*[![:blank:]]}"}
  [ -n "$nv_c" ] || return 0
  nv_w=()
  if [ -n "${ZSH_VERSION:-}" ]; then
    read -rA nv_w <<EOF || :
$nv_c
EOF
  else
    read -ra nv_w <<EOF || :
$nv_c
EOF
  fi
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
# Drops the body of `cat > file <<'TAG'` (quoted tag, last on its line): text written to a file.
# Same as the native `drop_bodies`.
navori_pr_drop_bodies() {
  LC_ALL=C awk -v q="'" '
    inb { if ($0 == tag) inb = 0; next }
    { print }
    $0 ~ ("(^|[;&])[ \t]*cat[ \t]+>>?[ \t]*[^ \t;&|<>]+[ \t]*<<[ \t]*" q "[A-Za-z0-9_]+" q "[ \t]*$") {
      tag = $0; sub(q "[ \t]*$", "", tag); sub(".*" q, "", tag); inb = 1 }'
}
navori_pr_base_ok() { [ -z "$navori_pr_target" ] || [ "$1" = "$navori_pr_target" ]; }
navori_pr_head_ok() {
  # ASCII spelled out: a range follows the locale.
  case "$1" in *[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._/-]*) return 1 ;; esac
  nv_current=$(navori_pr_in_dir navori_pr_scrubbed git symbolic-ref -q --short HEAD 2>/dev/null) || return 1
  [ "$nv_current" = "$1" ]
}
# Reads the arguments of ONE `gh pr create|ready|edit` segment (quotes already blanked). Fails on
# any doubt about where it goes: only listed flags are known. Sets nv_draft, nv_head and
# nv_nobase. Same as the native `args_ok`.
navori_pr_args() {
  nv_verb=''
  nv_based=0
  nv_want=''
  nv_i=0
  nv_pos=0
  nv_skip=0
  # What bash still expands or re-reads hides where the call goes: a quote, backslash or backtick
  # left over, or a brace expansion.
  nv_re='(^|[^$])[{]'
  case "$1" in *[\"\'\`\\]*) return 1 ;; esac
  [[ "$1" =~ $nv_re ]] && return 1
  # A non-ASCII or control byte outside quotes: what counts as a blank or a comment there is not
  # certain (C locale, set by the caller).
  nv_odd='[^[:print:][:blank:]]'
  [[ "$1" =~ $nv_odd ]] && return 1
  nv_redir='^[12]?>>?[^<>&]*$'
  nv_bare='^[12]?>>?$'
  while IFS= read -r nv_tok; do
    [ -n "$nv_tok" ] || continue
    nv_i=$((nv_i + 1))
    if [ "$nv_i" -lt 4 ]; then
      nv_verb=$nv_tok
      continue
    fi
    if [ "$nv_skip" = 1 ]; then
      nv_skip=0
      case "$nv_tok" in *'<'* | *'>'*) return 1 ;; esac
      continue
    fi
    # A redirection is not an argument: the shell removes it BEFORE a flag takes its value. A token
    # with `<` or `>` that is not exactly one whole output redirection is doubt: bash splits it, and
    # a trailing `>` takes the next word as its file.
    case "$nv_tok" in
      *'<'* | *'>'*)
        [[ "$nv_tok" =~ $nv_redir ]] || return 1
        if [[ "$nv_tok" =~ $nv_bare ]]; then nv_skip=1; fi
        continue
        ;;
    esac
    # A value that looks like a flag is doubt.
    if [ -n "$nv_want" ]; then
      case "$nv_tok" in -*) return 1 ;; esac
    fi
    case "$nv_want" in
      any) nv_want=''; continue ;;
      base) nv_want=''; navori_pr_base_ok "$nv_tok" || return 1; continue ;;
      head) nv_want=''; navori_pr_head_ok "$nv_tok" || return 1; continue ;;
    esac
    case "$nv_verb:$nv_tok" in
      create:--draft | create:--draft=true | create:-d) nv_draft=1 ;;
      create:--fill | create:--fill-first | create:--fill-verbose | create:-f | create:--no-maintainer-edit) ;;
      create:--base | create:-B) nv_based=1; nv_want=base ;;
      create:--base=* | create:-B=*) nv_based=1; navori_pr_base_ok "${nv_tok#*=}" || return 1 ;;
      create:-B?*) nv_based=1; navori_pr_base_ok "${nv_tok#-B}" || return 1 ;;
      create:--head | create:-H) nv_head=1; nv_want=head ;;
      create:--head=*) nv_head=1; navori_pr_head_ok "${nv_tok#*=}" || return 1 ;;
      create:--title | create:-t | create:--body | create:-b | create:--body-file | create:-F) nv_want=any ;;
      create:--label | create:-l | create:--assignee | create:-a | create:--reviewer | create:-r) nv_want=any ;;
      create:--milestone | create:-m | create:--project | create:-p) nv_want=any ;;
      create:--title=* | create:--body=* | create:--body-file=* | create:--label=* | create:--assignee=*) ;;
      create:--reviewer=* | create:--milestone=* | create:--project=*) ;;
      edit:--title | edit:-t | edit:--body-file | edit:-F) nv_want=any ;;
      edit:--title=* | edit:--body-file=*) ;;
      # `ready|edit` take one plain number or branch.
      ready:* | edit:*)
        case "$nv_tok" in -* | *_Q_* | *[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._/-]*) return 1 ;; esac
        nv_pos=$((nv_pos + 1))
        [ "$nv_pos" = 1 ] || return 1
        ;;
      *) return 1 ;;
    esac
  done <<EOF
$(printf '%s\n' "$1" | tr -s ' \t' '\n\n')
EOF
  [ -z "$nv_want" ] && [ "$nv_skip" = 0 ] || return 1
  if [ "$nv_verb" = create ] && [ "$nv_based" = 0 ] && [ "$nv_deliver" = 1 ] && [ -n "$navori_pr_target" ]; then
    nv_nobase=1
  fi
  return 0
}
# Reads the command after its leading `cd`: drops file heredoc bodies, joins continuations, blanks
# quoted spans and comments, splits into segments. Sets nv_n (segments that start with
# `gh pr create|ready|edit`), nv_hidden (one that does not), nv_doubt, nv_nobase, nv_read (nothing
# but allowed companions and one segment without `--head`, nothing unreadable), nv_whole (no quote
# or backslash left over), nv_draft, nv_dropped (a comment or body was left out), nv_text and nv_raw.
# Same as the native `read_command`.
navori_pr_read() {
  nv_text=$navori_pr_body
  nv_raw=$navori_pr_body
  nv_dropped=0
  case "$nv_text" in
    *'<<'*)
      nv_kept=$(printf '%s\n' "$nv_text" | navori_pr_drop_bodies 2>/dev/null) || nv_kept=$nv_text
      if [ "$nv_kept" != "$(printf '%s\n' "$nv_text")" ]; then
        nv_dropped=1
        nv_text=$nv_kept
      fi
      ;;
  esac
  # A backslash-newline is joined as bash does, unless a `#` outside quotes may make the backslash
  # part of a comment: then the command is unreadable.
  nv_commented=0
  case "$navori_pr_body" in
    *\\"$navori_pr_nl"*)
      case "$(printf '%s' "$nv_text" | tr '\n' '\001' | sed -E "s/\"[^\"]*\"|'[^']*'//g")" in
        *'#'*) nv_commented=1 ;;
        *)
          nv_text=${nv_text//\\$navori_pr_nl/}
          nv_raw=${nv_raw//\\$navori_pr_nl/}
          ;;
      esac
      ;;
  esac
  # A substitution inside double quotes opens its own quoting, so the pairing below cannot be
  # trusted, and it may publish by itself: such a command never passes. The double-quoted spans are listed one per line, paired
  # as the blanking pairs them.
  nv_subst=0
  printf '%s' "$nv_text" | tr '\n' '\001' |
    sed -E "s/(\"[^\"]*\")|('[^']*')|(^|[[:space:];&|($navori_pr_soh])#[^$navori_pr_soh]*/$navori_pr_stx\\1$navori_pr_stx/g" |
    tr '\002' '\n' | grep -E '^".*(\$\(|\$\{|`).*"$' >/dev/null && nv_subst=1
  nv_s=$(printf '%s' "$nv_text" | tr '\n' '\001' | sed -E \
    -e "s/(^|[[:space:]])(--base|-B|--head|-H)[[:space:]=]+(\"([A-Za-z0-9._\/-]+)\"|'([A-Za-z0-9._\/-]+)')/\\1\\2 \\4\\5/g" \
    -e "s/(\"[^\"]*\"|'[^']*')|(^|[[:space:];&|($navori_pr_soh])(#)[^$navori_pr_soh]*/\\2\\3_Q_/g" \
    -e "s/(^|[[:space:]$navori_pr_soh])2>&1/\\1 /g") # a stderr merge is no companion segment
  nv_re="(^|[[:space:];&|($navori_pr_soh])#_Q_"
  [[ "$nv_s" =~ $nv_re ]] && nv_dropped=1
  nv_n=0
  nv_hidden=0
  nv_doubt=0
  nv_nobase=0
  nv_read=1
  nv_whole=1
  nv_draft=0
  nv_head=0
  [ "$nv_commented" = 0 ] || nv_read=0
  case "$nv_s" in *[\"\'\`\\\$\(\)]* | *'<<'*) nv_read=0 ;; esac
  case "$nv_s" in *[\"\'\`\\]*) nv_whole=0 ;; esac
  nv_s=${nv_s//[\;\&\|$navori_pr_soh]/$navori_pr_nl}
  nv_any='gh[[:space:]]+pr[[:space:]]+(create|ready|edit)'
  nv_at='^[[:space:]]*gh[[:space:]]+pr[[:space:]]+(create|ready|edit)([[:space:]]|$)'
  while IFS= read -r nv_seg; do
    if [[ "$nv_seg" =~ $nv_any ]]; then
      if [[ "$nv_seg" =~ $nv_at ]]; then
        nv_n=$((nv_n + 1))
        navori_pr_args "$nv_seg" || nv_doubt=1
      else
        nv_hidden=1
      fi
    elif ! navori_pr_companion_ok "$nv_seg"; then
      nv_read=0
    fi
  done <<EOF
$nv_s
EOF
  # An escaped quote makes the quote pairing above unreliable: it may have swallowed a flag.
  case "$nv_text" in *\\\"* | *\\\'*) nv_doubt=1 ;; esac
  [ "$nv_subst" = 0 ] || nv_read=0
  [ "$nv_n" = 1 ] && [ "$nv_head" = 0 ] || nv_read=0
}
# Whether `$1` (dropped bodies and comments included, quotes removed) may name another destination:
# another directory, repo or base. Same as the native `marker`.
navori_pr_marker() {
  nv_q=$(printf '%s' "$1" | tr -d "\"'")
  nv_m='(^|[^A-Za-z0-9_./-])(cd|chdir|pushd|popd|eval|source|GH_REPO|GH_HOST|GIT_DIR|GIT_WORK_TREE)([^A-Za-z0-9_./-]|$)'
  [[ "$nv_q" =~ $nv_m ]] && return 0
  nv_m='(^|[^A-Za-z0-9_])(-R|--repo)|(^|[;&|(]|[[:space:]])[.][[:space:]]'
  [[ "$nv_q" =~ $nv_m ]] && return 0
  [ -n "$navori_pr_target" ] || return 1
  # Every `--base`/`-B` naming exactly the target is removed; any other one is a marker.
  nv_t=${navori_pr_target//./[.]}
  nv_q=$(printf '%s' "$nv_q" | sed -E "s#(--base[ =]|-B[ =]?)$nv_t(\$|[^A-Za-z0-9._/-])#\\2#g")
  nv_m='--base|(^|[^A-Za-z0-9_-])-B'
  [[ "$nv_q" =~ $nv_m ]]
}
# Whether `$1` (dropped text included, quotes and backslashes removed) holds a `git`/`gh` call
# outside the harmless list: it may change the remote, repo, branch or base, and that change stays
# after the call, so running it alone first would hide it. A list, so anything new asks. `git push`
# only to `origin`, `git fetch` only with plain names. `-c credential.helper=<value>` before them
# changes only how git signs in, so it is removed first, while the quotes still tell a key from its
# value. The prefix counts only at a segment start and with no separator in the value, so it cannot
# span another step. Same as the native `unlisted`.
# Known limits, returned rather than asked: a program named through a variable, a zsh autocd,
# `c\d`, `hub`, `echo remote add x y | xargs git`, `git diff --output=.git/config`, and `git` split
# by a backslash-newline in a command whose comment keeps the lines from being joined.
navori_pr_unlisted() {
  nv_key='[Cc][Rr][Ee][Dd][Ee][Nn][Tt][Ii][Aa][Ll][.][Hh][Ee][Ll][Pp][Ee][Rr]'
  nv_value='('\''[^'\'';&|]*'\''|"[^"$`\\;&|]*"|[A-Za-z0-9_./!=-])*'
  nv_cred="(^|[;&|(])[[:blank:]]*git([[:blank:]]+-c[[:blank:]]+$nv_key=$nv_value)+[[:blank:]]+(push|fetch)"'($|[^A-Za-z0-9_-])'
  ! printf '%s\n' "$1" | sed -E "s%$nv_cred%\\1 git \\4\\5%g" | tr -d "\"'\\\\" | LC_ALL=C awk '
    BEGIN {
      # Redirections may follow, but no further argument: the shell removes them.
      end = "([ \t]*[0-9]*(>>|>|<<|<)(&[0-9-]|[ \t]*[^ \t;&|<>()]+))*[ \t]*(&&|&([^>]|$)|[;|)#`]|$)"
      name = "[A-Za-z0-9_][A-Za-z0-9_./-]*"
      git = "^((add|commit|status|diff|log|show|rev-parse|rev-list|ls-files)([^A-Za-z0-9_-]|$)" \
        "|push([ \t]+(-u|-q|--quiet|--set-upstream))*([ \t]+origin([ \t]+" name ")?)?" end \
        "|fetch([ \t]+(-q|--quiet|-p|--prune|--tags|" name "))*" end \
        "|branch[ \t]+--show-current" end ")"
      gh = "^(pr[ \t]+(create|ready|edit|view|list|checks|diff)|run[ \t]+(view|list|watch)|issue[ \t]+(view|list))([^A-Za-z0-9_-]|$)"
    }
    {
      s = $0
      while (match(s, /(^|[^A-Za-z0-9_.-])(git|gh)[ \t]+/)) {
        head = substr(s, RSTART, RLENGTH)
        s = substr(s, RSTART + RLENGTH)
        if (s !~ (head ~ /git[ \t]+$/ ? git : gh)) exit 1
      }
    }'
}
# The main-session decision (spec 0075 R10, 0076 R3/R9, 0082 R5): doubt about the destination asks
# the person, a proved destination in a form that cannot be read goes back to the agent (exit 2),
# and nothing left out of the reading passes silently. Exits on a pass or a return; otherwise sets
# `navori_pr_reason`. Same as the native `decide`.
navori_pr_decide() {
  # Blanks, comments and ranges are ASCII, as in the native lane, whatever locale the host has.
  local -x LC_ALL=C
  navori_pr_split_cd
  case "$navori_pr_target" in '<not configured'* | *[!A-Za-z0-9._/-]*) navori_pr_target='' ;; esac
  nv_deliver=0
  case "$navori_pr_delivery" in pr | merge) nv_deliver=1 ;; esac
  nv_place='outside this repo'
  [ -z "$navori_pr_target" ] || nv_place='outside `'"$navori_pr_target"'` of this repo'
  nv_dest="[navori] this call may publish $nv_place (another repo, base, head or directory, or a flag the hook does not know). Confirm to run it."
  nv_gate='[navori] no green gate covers this PR. A draft needs `navori gate fast` (delivery pr or merge); any other PR needs `navori gate full`, on a clean tree. Run it and repeat, or confirm to open it without that green.'
  nv_commit='[navori] delivery `commit` stops before the PR. Confirm to run it.'
  navori_pr_reason=$nv_dest
  # A literal 0x01 or 0x02 byte would read as a line break below.
  case "$cmd" in *"$navori_pr_soh"* | *"$navori_pr_stx"*) return 0 ;; esac
  [ "$navori_pr_cd" != stray ] || return 0
  navori_pr_read
  # Whether the full green of the hook's directory may still cover the call.
  nv_coverable=0
  [ "$navori_pr_creates" = 1 ] && [ "$navori_pr_cd" = none ] && [ "$navori_pr_names_head" = 0 ] && nv_coverable=1
  if [ "$nv_n" = 0 ] && [ "$nv_hidden" = 0 ]; then
    # The text only mentions the command: as before, a full green passes.
    if [ "$nv_coverable" = 1 ] && [ "$nv_subst" = 0 ] && { [ "$nv_whole" = 1 ] || ! navori_pr_marker "$nv_text"; } && navori_pr_full_green; then exit 0; fi
    navori_pr_reason='[navori] this command mentions `gh pr` in its text and the hook cannot rule out that it publishes. Confirm to run it.'
    return 0
  fi
  [ "$nv_hidden" = 0 ] && [ "$nv_doubt" = 0 ] || return 0
  if [ "$nv_read" = 1 ] && [ "$nv_dropped" = 0 ] && [ "$nv_nobase" = 0 ]; then
    if [ "$navori_pr_creates" = 0 ]; then
      [ "$nv_deliver" = 0 ] || exit 0
      navori_pr_reason=$nv_commit
      return 0
    fi
    # No green covers a command that names `--head`, a title included.
    if [ "$navori_pr_names_head" = 0 ]; then
      if navori_pr_full_green; then exit 0; fi
      if [ "$nv_deliver" = 1 ] && [ "$nv_draft" = 1 ] && [ -n "$navori_pr_target" ] && navori_pr_fast_green; then exit 0; fi
    fi
    navori_pr_reason=$nv_gate
    return 0
  fi
  if navori_pr_marker "$nv_raw"; then return 0; fi
  if [ "$nv_deliver" = 1 ] && [ -n "$navori_pr_target" ]; then
    if navori_pr_unlisted "$nv_raw"; then return 0; fi
    if [ "$nv_nobase" = 1 ]; then
      echo '[navori] Nothing ran; this is not a refusal. This `gh pr create` names no base, so it would open against the default branch. Run the same `gh pr create` alone, on one line, with literal values and without --head, adding --base with the branch you intend; keep its leading cd if it has one. Do not put it in a script.' >&2
    else
      echo '[navori] Nothing ran; this is not a refusal. Other steps, variables or quoting hide what this call publishes. Run the other steps in their own calls (push first), then the same `gh pr` command alone, on one line, with literal values and without --head; keep its leading cd if it has one. Example: `gh pr create --draft --base '"$navori_pr_target"' --title "..." --body-file <file>`. A draft needs only the fast gate. Do not put it in a script.' >&2
    fi
    exit 2
  fi
  # Delivery `commit` or no target: never returns.
  if [ "$nv_coverable" = 1 ] && [ "$nv_dropped" = 0 ] && [ "$nv_subst" = 0 ]; then
    if navori_pr_full_green; then exit 0; fi
    navori_pr_reason=$nv_gate
  elif [ "$nv_deliver" = 0 ]; then
    navori_pr_reason=$nv_commit
  fi
}
# `--head`/`-H` (any spelling, deliberately loose: a false positive only asks) may name a branch whose
# bytes are not the local tree, so no green covers it. Same pattern as the native `names_head`.
navori_pr_head_re=$'(^|[ \t\n])(--head([= \t\n]|$)|-[A-Za-z]*H)'
navori_pr_names_head=0
[[ "$cmd" =~ $navori_pr_head_re ]] && navori_pr_names_head=1
# A subagent asks first, before any reading.
navori_pr_reason='[navori] a subagent does not publish a PR without confirmation.'
if [ -z "$navori_pr_agent" ]; then
  # zsh reads arrays and `BASH_REMATCH` like bash only with these options.
  [ -z "${ZSH_VERSION:-}" ] || setopt KSH_ARRAYS BASH_REMATCH
  navori_pr_nl=$'\n'
  navori_pr_soh=$'\x01'
  navori_pr_stx=$'\x02'
  navori_pr_decide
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
