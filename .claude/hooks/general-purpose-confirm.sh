# navori:native-hook v=1 file=sha256:5ef814c420e91a78b572cb7e50194ca73d10cf7597eb83004dd666674963cc55 impl=sha256:99cd5e007e92fd558e91b3b8a7e8d4114ef61db646eba5df6b5f3b38037d3f0e
# navori:managed start id="general-purpose-confirm-base" hash="3a693149" version="0.13.1" source="@navori/core"
#!/usr/bin/env bash
# navori:native-runtime start
if [ "${NAVORI_HOOK_IMPL:-}" != shell ]; then
  if nv_native=$(command -v navori-rust 2>/dev/null); then
    nv_out=$(if "$nv_native" hook --via-script "$0" "$@"; then nv_status=0; else nv_status=$?; fi; printf '.%s' "$nv_status")
    nv_rc=${nv_out##*.}; nv_out=${nv_out%.*}
    case "$nv_rc" in
      0|1|2) printf '%s' "$nv_out" >&1 || exit 2; exit "$nv_rc" ;;
      3|126|127) if [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: general-purpose-confirm native runtime unavailable or deferred' >&2; exit 1; fi ;;
      *) printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"navori: general-purpose-confirm could not evaluate this call (native runtime failed); confirm it manually"}}' >&1 || exit 2; exit 0 ;;
    esac
  elif [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: general-purpose-confirm native runtime unavailable or deferred' >&2; exit 1; fi
fi
# navori:native-runtime end
#
# PreToolUse(Agent|spawn_agent): dispatching `general-purpose` is raised to a user
# confirmation that names the `scout` (spec 0039 R40).
#
# WHY: `general-purpose` is the host's catch-all subagent. For read-only
# exploration and web research the `scout` is the harness's own role, with
# the right tools and sandbox, and nothing interrupts the orchestrator from
# reaching for the catch-all instead. Same posture as `pr-publisher-confirm`:
# this interrupts and does no more. It never blocks — a repo without a usable
# scout, or a task that really needs `general-purpose`, stays one confirmation
# away.
#
# The registration carries no `if`: `Agent(<name>)` if-conditions don't match by
# name in Claude Code 2.1.287, so the hook would never fire. The check below is
# the only filter on `tool_input.subagent_type`.
set -euo pipefail

# Command extraction (payload → $cmd). Shared body, single source of truth.
nv_payload_fields="permission_mode tool_input.agent_type tool_input.command tool_input.subagent_type"
payload_load() { :; }
# Shared hook boilerplate — inlined into each hook at render time (see the
# include directive in the source scripts + lib/render/hook-includes.ts). Single source
# of truth for the sibling gate scripts; DO NOT copy this body back into a hook
# by hand (that is the drift #225/#261 removed).
#
# PreToolUse(Bash) passes the tool input on stdin. Read one field out of it
# WITHOUT hard-depending on jq (NOT preinstalled on macOS): try jq, then node
# (Claude Code's own runtime), then a best-effort sed unwrap on the leaf key.
# Nothing extracted → empty output, and each caller decides what that means. An
# empty value is NOT always "nothing to inspect": the sed fallback leaves a present
# string empty when it cannot decode it (`\uXXXX`), so every permission hook whose empty
# value would mean allow asks `payload_unreadable` first and fails safe (#1895).
#
# $1 is a dotted path written HERE, never user input — the payload is the data.
# Generic on purpose: `.cwd` feeds the worktree resolver of #454 through the
# SAME hardened cascade instead of a second copy of it.
#
# The sed fallback reads a JSON string through its first unescaped quote. JSON
# object member order is not a host contract: `command` can precede `cwd`, so a
# greedy capture to the last quote would swallow the rest of the payload when
# neither jq nor node is available.
# `${payload-$(cat)}` (unset test, not `:-`) rather than an unconditional
# `payload=$(cat)`: a caller that already captured stdin itself (spec 0035 —
# `managed-drift-watch.sh` needs the audit recorder's session_id/cwd even on
# tool names this hook does not otherwise read) keeps that value, empty or
# not, instead of this partial re-reading an already-drained pipe and
# clobbering it with "". The inner quotes matter: unquoted, zsh word-splits the
# substitution and rejoins it with single spaces (bash does not).
payload=${payload-"$(cat)"}
payload_field() {
  case "$1" in "" | *[!A-Za-z0-9_.]*) ;; *)
    if [ "${_nv_pf_loaded:-0}" = 1 ] && [ "$payload" = "${_nv_pf_src:-}" ]; then
      case " ${nv_payload_fields:-} " in *" $1 "*)
        # ast-grep-ignore: no-bash-eval — D3 reads only a variable name built from the validated literal path; payload values are never eval input.
        eval 'printf "%s\n" "${_nv_pf_'"${1//./__}"'-}"'
        return 0
        ;;
      esac
    fi
    ;;
  esac
  if command -v jq >/dev/null 2>&1; then
    printf '%s' "$payload" | jq -r ".$1 // empty" 2>/dev/null && return 0
  fi
  if command -v node >/dev/null 2>&1; then
    printf '%s' "$payload" | node -e 'let s="";const p=process.argv[1].split(".");process.stdin.on("data",c=>s+=c).on("end",()=>{try{let v=JSON.parse(s);for(const k of p)v=v?.[k];process.stdout.write(String(v??""))}catch{}})' "$1" 2>/dev/null && return 0
  fi
  # LC_ALL=C (#1895): BSD sed in a UTF-8 locale dies with `illegal byte sequence` on ANY invalid byte
  # of the line and prints nothing, and the bytes of a valid UTF-8 string are never 0x22 or 0x5C, so
  # the C locale reads the same strings. The group tokenizes JSON strings: every `\` opens a pair.
  # The short escapes are decoded here; `\\` goes through SOH (0x01) so `\\n` stays backslash-n.
  # A value that still holds a `\` (`\uXXXX`, an invalid escape) or a raw SOH prints nothing.
  printf '%s' "$payload" | LC_ALL=C sed -nE 's/.*"'"${1##*.}"'"[[:space:]]*:[[:space:]]*"(([^"\\]|\\.)*)".*/\1/
t ok
d
:ok
/'$'\001''/d
s/\\\\/'$'\001''/g
s/\\"/"/g
s/\\\//\//g
s/\\t/'$'\t''/g
s/\\r/'$'\r''/g
s/\\b/'$'\b''/g
s/\\f/'$'\f''/g
s/\\n/\
/g
/\\/d
s/'$'\001''/\\/g
p'
}
extract_cmd() {
  payload_field tool_input.command
}

# True when the dotted path `$1` (written by the caller) is present in `$payload` as a NON-EMPTY JSON
# string. Call it only for a value that came out EMPTY: the field was there and this lane could not
# read it (`\uXXXX`, an invalid escape, a raw SOH, or a jq/node that failed on a payload the sed
# fallback cannot decode either), and "empty" must not read as "nothing to inspect, allow". It
# looks at `$payload`, not at an exit code or a cached value, so it holds under `payload_load`'s cache
# and in subshells, and it does not ask which extractor ran (a failing jq falls to sed too).
# The leaf name alone, like the extraction. No host output here: each hook speaks at its call site.
payload_unreadable() {
  [ -n "$(printf '%s' "$payload" | LC_ALL=C sed -nE '/"'"${1##*.}"'"[[:space:]]*:[[:space:]]*"[^"]/{s/.*/1/p;q;}')" ]
}

# Decide-only: is this script the Claude copy, the only engine whose hook can answer `ask`? A Codex
# copy drops `permissionDecision`, and Pi blocks on exit 2 (the native `safe_failure` rule). Decided by
# WHERE THE SCRIPT LIVES, like `gate-ask.sh` and the hook-input partial.
nv_ask_engine() {
  case "$0" in
    *".codex/hooks/"* | *".codex/scripts/"* | *"/.pi/navori/"*) return 1 ;;
  esac
  return 0
}

# Decide-only, like `gate-ask.sh`: may a hook that cannot read a field answer `ask` rather than exit
# 2? Only on the Claude copy and only where the host SHOWS a hook ask: default, acceptEdits or auto.
# bypassPermissions, dontAsk, plan, empty and unknown modes are "no": an ask there is undocumented or
# denied, and an unreadable field must never turn into a silent allow. No jq needed: `permission_mode`
# is a short ASCII leaf that the sed fallback reads.
nv_unreadable_asks() {
  nv_ask_engine || return 1
  case "$(payload_field permission_mode)" in
    default | acceptEdits | auto) return 0 ;;
  esac
  return 1
}

# Plan the safe failure of a hook that cannot evaluate its call (decide-only: it sets two variables and
# the HOOK emits, because a partial never speaks to the host). `$1` hook name, `$2` cause, `$3` 1 when
# `permission_mode` decides (an unreadable field: `nv_unreadable_asks`), 0 when any mode on the Claude
# copy asks (the invalid-UTF-8 boundary of #1874, like the native `runner::safe_failure`).
# Sets `nv_sf_reason` (byte for byte the native text) and `nv_sf_ask` (1 = answer `ask` on stdout and
# exit 0; 0 = the reason on stderr and exit 2).
nv_safe_failure_plan() {
  nv_sf_reason="navori: $1 could not evaluate this call ($2); confirm it manually"
  nv_sf_ask=0
  if [ "$3" = 1 ]; then
    if nv_unreadable_asks; then nv_sf_ask=1; fi
  elif nv_ask_engine; then
    nv_sf_ask=1
  fi
  return 0
}

# Is `$1` valid UTF-8? Decide-only (each hook speaks at its own call site, #1874/#1895). Every
# byte-sensitive tool misbehaves on invalid bytes: BSD `grep` returns 1 on an invalid line (the rule
# never matches), BSD `tr` truncates at the bad byte, BSD `sed` dies under `set -e` and GNU `sed`
# leaks JSON junk into the command. The sed fallback now extracts such bytes under LC_ALL=C instead
# of emptying the field, so each command hook refuses them. ASCII text costs one fork-free `case`;
# only a byte >= 0x80 pays one `sed` fork. The table is the one in `_pii_utf8` (`str::from_utf8`
# rules); a sed failure counts as invalid (fail closed).
nv_utf8_valid() {
  local LC_ALL=C _left _s=$1
  case "$_s" in *[$'\x80'-$'\xff']*) ;; *) return 0 ;; esac
  local _c=$'[\x80-\xbf]' _valid _hi=$'[\x80-\xff]'
  _valid='['$'\xc2''-'$'\xdf'']'$_c'|'$'\xe0''['$'\xa0''-'$'\xbf'']'$_c'|['$'\xe1''-'$'\xec\xee\xef'']'$_c$_c'|'$'\xed''['$'\x80''-'$'\x9f'']'$_c'|'$'\xf0''['$'\x90''-'$'\xbf'']'$_c$_c'|['$'\xf1''-'$'\xf3'']'$_c$_c$_c'|'$'\xf4''['$'\x80''-'$'\x8f'']'$_c$_c
  _left=$(printf '%s\n' "$_s" | LC_ALL=C sed -E -n "s/($_valid)//g; /$_hi/{s/.*/X/;p;q;}") || return 1
  [ -z "$_left" ]
}

# Is every field the hook declared in `nv_payload_fields` valid UTF-8? Same decide-only contract.
# The native hooks judge the raw bytes of each declared field the same way. A payload without a byte
# >= 0x80 skips the loop; on the jq and node lanes the values are decoded JSON, always valid.
nv_payload_utf8() {
  local LC_ALL=C _pu_path
  case "$payload" in *[$'\x80'-$'\xff']*) ;; *) return 0 ;; esac
  [ -z "${ZSH_VERSION:-}" ] || setopt local_options sh_word_split
  for _pu_path in ${nv_payload_fields:-}; do
    # permission_mode is a host-set enum read only against literals (an invalid value just means "no ask"), never judged here.
    [ "$_pu_path" != permission_mode ] || continue
    nv_utf8_valid "$(payload_field "$_pu_path")" || return 1
  done
  return 0
}

# payload_fields VAR=path… — several fields, ONE process (spec 0054 R22, D10).
# Each `payload_field` call forks a subshell plus jq/node; a hook that needs two
# or more fields up front pays that per field. Here a single jq (or node) emits
# every field followed by a NUL and closes with the sentinel `END` NUL.
#
# NEVER SHIFTS A FIELD (challenge B3). `tool_input.command` is model-controlled,
# and JSON `\u0000` decodes to a NUL byte, which would end that field early and
# slide the next value (`cwd`, `session_id`, a role) into the wrong variable. So
# the producer REFUSES to emit anything when any value holds a NUL, and the shell
# reads exactly N fields plus the sentinel with nothing after it. Any anomaly —
# a NUL, a missing or extra field, empty output for a non-empty payload, a
# producer that failed — discards the whole read and repeats it field by field
# with `payload_field`, i.e. exactly today's behaviour. A variable is never left
# empty "because the read went wrong" (that would read as "allowed").
#
# Values match `$(payload_field …)`: trailing newlines stripped, `null` and
# `false` empty, non-strings as compact JSON. Paths are dotted and written HERE,
# never user input. Works under bash 3.2 and zsh: no arrays, `printf -v` to assign.
_payload_fields_read() {
  local _pf_spec _pf_val _pf_end _pf_extra
  for _pf_spec in "$@"; do
    LC_ALL=C IFS= read -r -d '' _pf_val || return 1
    # Suffix removal is quadratic in bash even without a newline. Only values
    # ending in one need command substitution's native trailing-newline trim.
    case "$_pf_val" in *$'\n') _pf_val=$(printf '%s' "$_pf_val") ;; esac
    printf -v "${_pf_spec%%=*}" '%s' "$_pf_val" || return 1
  done
  LC_ALL=C IFS= read -r -d '' _pf_end || return 1
  [ "$_pf_end" = END ] || return 1
  if LC_ALL=C IFS= read -r -d '' _pf_extra; then return 1; fi
  [ -z "$_pf_extra" ] || return 1
  return 0
}
payload_fields() {
  local _pf_spec _pf_filter="" _pf_paths="" _pf_cached=1
  [ "$#" -gt 0 ] || return 0
  for _pf_spec in "$@"; do
    case " ${nv_payload_fields:-} " in *" ${_pf_spec#*=} "*) ;; *) _pf_cached=0 ;; esac
  done
  if [ "$_pf_cached" = 1 ] && [ "${_nv_pf_loaded:-0}" = 1 ] && [ "$payload" = "${_nv_pf_src:-}" ]; then
    for _pf_spec in "$@"; do
      { printf -v "${_pf_spec%%=*}" '%s' "$(payload_field "${_pf_spec#*=}")"; } 2>/dev/null
    done
    return 0
  fi
  if [ -z "$payload" ]; then
    for _pf_spec in "$@"; do printf -v "${_pf_spec%%=*}" '%s' ""; done
    return 0
  fi
  for _pf_spec in "$@"; do
    _pf_filter="$_pf_filter(.${_pf_spec#*=}? // \"\" | tostring),"
    _pf_paths="$_pf_paths ${_pf_spec#*=}"
  done
  _pf_filter="[${_pf_filter%,}] as \$v | if all(\$v[]; any(explode[]; . == 0) | not) then (\$v[] | ., \"\\u0000\"), \"END\\u0000\" else empty end"
  if command -v jq >/dev/null 2>&1; then
    _payload_fields_read "$@" < <(printf '%s' "$payload" | jq -j "$_pf_filter" 2>/dev/null) && return 0
  fi
  if command -v node >/dev/null 2>&1; then
    _payload_fields_read "$@" < <(printf '%s' "$payload" | node -e 'let s="";process.stdin.on("data",c=>s+=c).on("end",()=>{try{const j=JSON.parse(s);let o="";for(const p of process.argv[1].trim().split(" ")){let v=j;for(const k of p.split("."))v=v?.[k];const t=v==null||v===false?"":typeof v==="string"?v:JSON.stringify(v);if(t.includes("\0"))return;o+=t+"\0"}process.stdout.write(o+"END\0")}catch{}})' "$_pf_paths" 2>/dev/null) && return 0
  fi
  for _pf_spec in "$@"; do
    { printf -v "${_pf_spec%%=*}" '%s' "$(payload_field "${_pf_spec#*=}")"; } 2>/dev/null
  done
  return 0
}

# Spec 0055 D3: load once in the parent shell, inherited by command substitutions.
# Only literal, validated paths form variable names; payload values are never eval'd.
# Keep the old cache ineligible while loading, including its per-field fallback.
payload_load() {
  [ "${_nv_pf_loaded:-0}" = 1 ] && [ "$payload" = "${_nv_pf_src:-}" ] && return 0
  local _pl_path
  [ -z "${ZSH_VERSION:-}" ] || setopt local_options sh_word_split
  set --
  for _pl_path in ${nv_payload_fields:-}; do
    case "$_pl_path" in "" | *[!A-Za-z0-9_.]*) return 1 ;; esac
    set -- "$@" "_nv_pf_${_pl_path//./__}=$_pl_path"
  done
  _nv_pf_loaded=0
  payload_fields "$@"
  _nv_pf_src=$payload
  _nv_pf_loaded=1
}
# NOT called here on purpose. `payload_field` may spawn a process, and
# `routing-watch.sh` — which includes this partial and runs after EVERY tool call
# in every session — never reads `cmd`. Each consumer that wants it calls
# `extract_cmd` itself, at the point where it already knows it needs it.

# Every dispatch this hook cares about carries this literal in the payload, so
# its absence proves the hook cannot apply and skips every fork below. A plain
# `case` rather than the shared token gate: that one is for Bash command gates.
case "${payload:-}" in
  *general-purpose*) ;;
  *) exit 0 ;;
esac

navori_audit_name="general-purpose-confirm"
navori_audit_phase="PreToolUse"
navori_audit_tool="Agent"
navori_audit_begin() { :; }
navori_audit_log() { :; }
navori_audit_begin

navori_audit_verdict="skip"
navori_audit_reason="el subagente no es general-purpose"
navori_audit_on_exit() {
  navori_audit_log "$navori_audit_verdict" "$navori_audit_reason" || true
  return 0
}
trap navori_audit_on_exit EXIT

payload_load
# Claude names the child `subagent_type`; Codex's `spawn_agent` names it `agent_type`.
payload_fields navori_gp_type=tool_input.subagent_type navori_gp_codex_type=tool_input.agent_type
[ -n "$navori_gp_type" ] || navori_gp_type=$navori_gp_codex_type
[ "$navori_gp_type" = "general-purpose" ] || exit 0

# Codex hooks cannot emit `ask`, and a `prompt` rule does not confirm inside
# subagents (live probe V1, spec 0041 R10): the Codex copy denies instead,
# decided by `$0` like `comment-draft-confirm.sh`. Never an allow.
case "$0" in
  *".codex/hooks/"*)
    navori_audit_verdict="deny"
    navori_audit_reason="general-purpose despachado; scout cubre lectura e investigación"
    printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"[navori] general-purpose is dispatched here and Codex hooks cannot prompt. For read-only exploration or web research dispatch the scout instead; if this task really needs general-purpose, ask the user to confirm and re-dispatch."}}'
    exit 0
    ;;
esac

navori_audit_verdict="ask"
navori_audit_reason="general-purpose despachado; scout cubre lectura e investigación"

# Fixed by construction: no repository content reaches the JSON, so this works
# without jq or node.
printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"[navori] general-purpose is dispatched here. For read-only exploration or web research the scout covers it (dispatch it with the Agent tool) with the right tools. Confirm only if this task needs general-purpose."}}'
exit 0
# navori:managed end id="general-purpose-confirm-base"
