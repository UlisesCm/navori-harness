# navori:native-hook v=1 file=sha256:84ab140677ca23e6db2fa7546106643ed5b4932ddb26f7a2803e69b8a656abb3 impl=sha256:22f3ad778fdd0940f4e115e21bd74f838252c3f18da26ec780e2a99bea53bbbe
# navori:managed start id="pr-publisher-confirm-base" hash="469e2746" version="0.13.4" source="@navori/core"
#!/usr/bin/env bash
# navori:native-runtime start
if [ "${NAVORI_HOOK_IMPL:-}" != shell ]; then
  if nv_native=$(command -v navori-rust 2>/dev/null); then
    nv_out=$(if "$nv_native" hook --via-script "$0" "$@"; then nv_status=0; else nv_status=$?; fi; printf '.%s' "$nv_status")
    nv_rc=${nv_out##*.}; nv_out=${nv_out%.*}
    case "$nv_rc" in
      0|1|2) printf '%s' "$nv_out" >&1 || exit 2; exit "$nv_rc" ;;
      3|126|127) if [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: pr-publisher-confirm native runtime unavailable or deferred' >&2; exit 1; fi ;;
      *) printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"navori: pr-publisher-confirm could not evaluate this call (native runtime failed); confirm it manually"}}' >&1 || exit 2; exit 0 ;;
    esac
  elif [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: pr-publisher-confirm native runtime unavailable or deferred' >&2; exit 1; fi
fi
# navori:native-runtime end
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
# `managed-drift-watch.sh` needs the hook-input fields even on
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
# Shared gate detector — inlined into each hook at render time (see the include
# directive in the source scripts + lib/render/hook-includes.ts). The caller MUST set
# $TRIGGER_RE (an ERE) before the include; it decides which git ops this hook
# gates. Single source of truth for the FIX B/C wrapper-peeling logic; DO NOT
# copy this body into a hook by hand.
#
# Detect whether $1 (a possibly-compound command) invokes a gated operation.
# Splits $1 on the shell separators && || ; | and newlines, strips leading
# whitespace plus wrapper words (`(`, `\`, `command `) and `VAR=value` env
# prefixes from each segment, and returns 0 if ANY segment STARTS with a gated
# `git …` invocation on a word boundary (matched by $TRIGGER_RE). Replaces
# literal-prefix `case` matching, which silently skipped the gate for
# `cd x && git commit`, `echo y; git push`, or a leading space (#88: NEVER skip
# the gate silently). Matching a segment START means a quoted `echo "git commit"`
# does NOT trigger it. Known limitation: it cannot see through `sh -c`, `eval`,
# or obfuscation — a seatbelt, not a sandbox.
#
# Heredoc bodies (#1095): when the caller sets TRIGGER_STRIP_HEREDOC_BODIES=1,
# the body of a `cat <<TAG … TAG` heredoc is DATA, not commands, so a
# `git commit` line inside e.g. a `gh issue create --body "$(cat <<'EOF' …`
# no longer counts. It is an ALLOW-list on purpose: only a `cat` heredoc (bare,
# or inside `$(…)` of gh/git/echo/printf) with nothing chained after it is
# stripped; anything else — `bash <<EOF`, `while read c; do $c; done <<EOF`,
# `cat <<EOF | sh`, `python - <<EOF` — keeps its body, because a shell or
# interpreter may execute it. Opt-in because master-accept-confirm matches
# unanchored and must keep seeing bodies fed to a non-shell interpreter.
# The fast path on its own, so a caller can apply it EARLIER than the segment
# scan — before it has even paid to extract the command from the payload.
#
# Returns 0 when $1 may contain a gated operation, 1 when it provably cannot.
# The argument is the one the block below spells out: no $TRIGGER_RE can match
# without one of the caller's literal TOKENS appearing in the segment it
# matches, and every segment is a substring of the input. So the absence of
# every token is proof that no segment can match — and the same proof holds one
# level up, over the raw PAYLOAD the command was extracted from: JSON escaping
# touches `"`, `\` and control characters, never the letters of a token.
#
# Disarms when $TRIGGER_TOKENS is unset: with no tokens declared there is
# nothing to prove absent, so it answers "maybe" and the caller does the work.
# Fail-open to the SLOW path, never to a skip.
has_trigger_token() {
  [ -n "${TRIGGER_TOKENS:-}" ] || return 0
  # Token iteration goes through newline-split + `read`, NOT `for _tok in
  # $TRIGGER_TOKENS`: zsh does not word-split an unquoted expansion, so the
  # `for` form iterated ONCE with the whole list as a single token there — and
  # a token that can never match is a gate that never fires. Caught by the
  # bash×zsh differential suite.
  local _input="$1" _tok _nl=$'\n'
  local _toks="${TRIGGER_TOKENS// /$_nl}"
  while LC_ALL=C IFS= read -r _tok; do
    [ -n "$_tok" ] || continue
    case "$_input" in *"$_tok"*) return 0 ;; esac
  done <<< "$_toks"
  return 1
}

# Words that let a later part of a command re-enter git, the cwd or a shell.
# Text is reduced to alphanumeric words first, so `/usr/bin/git` and `(cd` match.
navori_mentions_shellish() {
  local t=" ${1//[!A-Za-z0-9_]/ } "
  case "$t" in
    *" git "*|*" cd "*|*" pushd "*|*" popd "*|*" sh "*|*" bash "*|*" zsh "*|*" dash "*|*" ksh "*) return 0 ;;
    *" env "*|*" eval "*|*" exec "*|*" command "*|*" builtin "*|*" source "*|*" xargs "*) return 0 ;;
  esac
  return 1
}

# Sets `navori_heredoc_stripped` to $1 minus the bodies (and terminators) of
# heredocs this hook may safely treat as data; the introducing line is KEPT, so
# `git commit -F - <<'EOF'` still triggers. Any doubt (second heredoc on the
# line, unterminated body, empty tag) leaves the text untouched: fail closed.
# All locals are declared once at the top: zsh prints a re-declared `local`.
navori_strip_heredoc_bodies() {
  local input="$1" line before rest seg pre pfirst tag after cmp="" out="" r=""
  local dash=0 inbody=0 tab=$'\t' nl=$'\n'
  navori_heredoc_stripped="$input"
  case "$input" in *'<<'*) ;; *) return 0 ;; esac
  while IFS= read -r line; do
    if [ "$inbody" = 1 ]; then
      cmp="$line"
      if [ "$dash" = 1 ]; then cmp="${cmp#"${cmp%%[!$tab]*}"}"; fi
      if [ "$cmp" = "$tag" ]; then inbody=0; fi
      continue
    fi
    out="$out$line$nl"
    case "$line" in *'<<'*) ;; *) continue ;; esac
    before="${line%%<<*}"
    rest="${line#*<<}"
    case "$rest" in '<'*) continue ;; esac                  # here-string: no body
    dash=0
    case "$rest" in -*) dash=1; rest="${rest#-}" ;; esac
    rest="${rest#"${rest%%[![:space:]]*}"}"
    tag=""; after=""
    case "$rest" in
      \'*) r="${rest#\'}"; case "$r" in *\'*) tag="${r%%\'*}"; after="${r#*\'}" ;; esac ;;
      \"*) r="${rest#\"}"; case "$r" in *\"*) tag="${r%%\"*}"; after="${r#*\"}" ;; esac ;;
      \\*) r="${rest#\\}"; tag="${r%%[!A-Za-z0-9_.-]*}"; after="${r#"$tag"}" ;;
      *) tag="${rest%%[!A-Za-z0-9_.-]*}"; after="${rest#"$tag"}" ;;
    esac
    [ -n "$tag" ] || continue
    # Nothing chained after the tag, and no second heredoc on the line.
    case "$after" in *'|'*|*';'*|*'&'*|*'<<'*) continue ;; esac
    # The word before `<<` must be `cat`. Inside `$(…)`/backticks the command
    # that receives cat's output must be a known data consumer, not an
    # interpreter (`bash -c "$(cat <<EOF`, `eval "$(cat <<EOF`).
    seg="$before"
    case "$before" in
      *'$('*) seg="${before##*\$\(}"; pre="${before%\$\(*}" ;;
      *'`'*) seg="${before##*\`}"; pre="${before%\`*}" ;;
      *) pre="" ;;
    esac
    if [ -n "$pre" ]; then
      pre="${pre##*&&}"; pre="${pre##*;}"; pre="${pre##*|}"
      pre="${pre#"${pre%%[![:space:]]*}"}"
      pfirst="${pre%%[[:space:]]*}"
      case "$pfirst" in gh|git|echo|printf) ;; *) continue ;; esac
    fi
    seg="${seg#"${seg%%[![:space:]]*}"}"
    case "$seg" in *'|'*|*';'*|*'&'*) continue ;; esac
    case "$seg" in cat|cat[[:space:]]*) ;; *) continue ;; esac
    inbody=1
  done <<< "$input"
  [ "$inbody" = 0 ] || return 0                             # unterminated: keep all
  navori_heredoc_stripped="$out"
  return 0
}

# Counts the segments of $1 that start with a gated op ($TRIGGER_RE); sets the
# global `navori_trigger_hits`. The single home of the segment normalisation, shared with
# navori_commit_landing so the two can never disagree about what a segment is.
navori_count_triggers() {
  local input="$1" segment
  navori_trigger_hits=0
  if [ "${TRIGGER_STRIP_HEREDOC_BODIES:-}" = 1 ]; then
    case "$input" in *'<<'*) navori_strip_heredoc_bodies "$input"; input="$navori_heredoc_stripped" ;; esac
  fi
  # FIX B: join `\<newline>` continuations into a space FIRST, so a command
  # split across lines with a trailing backslash stays ONE logical segment
  # (otherwise the subcommand/flag lands in a segment not starting with git).
  # Then `&&`, `||`, `;`, `|` become newlines, in that order. One awk pass:
  # bash 3.2's `${var//pat/repl}` is superlinear on long input. The `x`
  # sentinel keeps trailing newlines exact across `$(…)`. No `$'\n'` in a
  # shell replacement, which zsh does not expand (#391).
  # Without awk on PATH (a stripped-down host) fall back to the slower pure-bash
  # substitutions so the gate never silently skips; `nl` is pre-expanded for zsh.
  if command -v awk >/dev/null 2>&1; then
  input=$(printf '%sx' "$input" | LC_ALL=C awk '{ s = s sep $0; sep = "\n" } END { s = substr(s, 1, length(s) - 1); gsub(/\\\n/, " ", s); gsub(/&&/, "\n", s); gsub(/\|\|/, "\n", s); gsub(/;/, "\n", s); gsub(/\|/, "\n", s); printf "%sx", s }')
  input="${input%x}"
  else
    local nl=$'\n'
    input="${input//\\$'\n'/ }"
    input="${input//&&/$nl}"
    input="${input//||/$nl}"
    input="${input//;/$nl}"
    input="${input//|/$nl}"
  fi
  # `<<<` feeds the already-expanded value as data — no re-evaluation — so a
  # command that contains backticks/$() is inspected, never executed.
  # The peeled segments stream into ONE `grep -c` (a fork per segment made the
  # cost scale with the segment count, #1481). A segment holds no newline and
  # grep is line-based, so the matching-line count equals the per-segment count;
  # an empty segment is skipped, as an empty `printf` never produced a match.
  # grep -c exits 1 on zero matches (and pipefail may add a failure): the
  # printed count is what counts, normalised to 0 so `set -e` callers survive.
  navori_trigger_hits=$(while LC_ALL=C IFS= read -r segment; do
    segment="${segment#"${segment%%[![:space:]]*}"}"        # strip leading ws
    # FIX C: peel wrappers so `(git …`, `\git`, `command git …` and
    # `VAR=val git …` all reduce to a plain `git …` before matching.
    while [[ "$segment" == \(* ]]; do                       # strip leading ( runs
      segment="${segment#\(}"
      segment="${segment#"${segment%%[![:space:]]*}"}"
    done
    segment="${segment#\\}"                                 # strip a leading backslash (\git)
    while [[ "$segment" =~ ^[A-Za-z_][A-Za-z0-9_]*= ]]; do  # strip VAR=val prefixes
      # Patterns carry a leading `(`: bash 3.2 mis-parses a bare `pat)` inside `$( … )`.
      case "$segment" in
        (*[[:space:]]*)
          segment="${segment#*[[:space:]]}"
          segment="${segment#"${segment%%[![:space:]]*}"}"
          ;;
        (*) segment=""; break ;;
      esac
    done
    if [[ "$segment" == command\ * ]]; then                 # strip a leading `command ` word
      segment="${segment#command }"
      segment="${segment#"${segment%%[![:space:]]*}"}"
    fi
    # FIX C: allow git global options between `git` and the subcommand
    # (`git -c k=v commit`, `git -C /repo push`). $TRIGGER_RE's trailing boundary
    # keeps `git commitgraph` / `git config …` from matching.
    if [ -n "$segment" ]; then printf '%s\n' "$segment"; fi
  done <<< "$input" | grep -cE -- "$TRIGGER_RE") || true
  case "$navori_trigger_hits" in '' | *[!0-9]*) navori_trigger_hits=0 ;; esac
  return 0
}

is_scan_trigger() {
  # ─── Fast path (spec 0016 T3.2, second pass): the segment loop pays one
  # `grep -qE` FORK per segment — and a heredoc body or a 40-step compound
  # is 40 segments, so the field cost scaled with command length (measured:
  # 2.8 ms trivial, 14.8 ms for a 199-char heredoc, 95.8 ms for 40 segments;
  # p50 across one real session's commands was 40 ms per hook, not the
  # trivial floor). No $TRIGGER_RE can match without one of the caller's
  # literal TOKENS appearing in the segment it matches — and every segment is
  # a substring of the input, transformed only by insertions (`\<NL>` → space,
  # separators → newline) and prefix-peeling, none of which can CREATE a
  # token. So a single in-process substring scan of the raw input is a strict
  # superset of the segment matches: if no token is present, no segment can
  # match, and the gate answers "not for me" without a single fork. Same
  # argument, same safe direction, as the guard's own fast path.
  #
  # $TRIGGER_TOKENS is set by the including hook NEXT TO its $TRIGGER_RE, so
  # the pair travels together; when unset the fast path disarms and the loop
  # runs exactly as before (fail-open to the SLOW path, never to a skip).
  has_trigger_token "$1" || return 1
  navori_count_triggers "$1"
  [ "$navori_trigger_hits" -gt 0 ]
}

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
# Draft reader shared by every hook that shows the user WHAT is about to be published
# (`comment-draft-confirm`, and the Pi copy of `pr-publisher-confirm`, spec 0048 D5/R5).
# Inlined at render time (see lib/render/hook-includes.ts). Pure reading: it decides which
# file or inline text carries the body and renders a bounded preview; the JSON that speaks to
# the host stays in each script (partials never carry host output vocabulary).
#
# Needs, from the caller: `cmd`, `nv_kind` (gh-comment, gh-review, gh-issue-create, gh-pr-open,
# gh-api-graphql, gh-api-rest, acli-create, acli-update), `nv_label`, `NV_FALLBACK_REASON`, and
# `nv_have_jq` / `nv_have_node` (0 or 1). Defines only functions; nothing runs until
# `navori_draft_body` is called.
#
# `navori_draft_body` sets, as globals (the callers read them after the call):
#   nv_body_source  none | inline | gql-text | file
#   nv_reason       the text the user reads before confirming
#   nv_body_path    the body file named by the command, when there is one
#   nv_bound_file   every file the preview was read from, so a caller can bind the approval to
#                   its content (empty when the preview came from the command itself)

# --- Locate the flag value for a small set of alternatives (`-F|--body-file`,
# `--body-adf`, `--input`, …). Reads the WHOLE $cmd, so it only ever targets a
# flag whose VALUE is a file path — never a body carried inline in the command,
# which the codebase's own compound-command splitters (`gate-trigger.sh`) do
# not respect quoting for either; a file path does not contain `;`/`|`/`&&` in
# practice, so this stays safe where the inline case (never read this way)
# would not be.
nv_flag_value() {
  local text="$1" flags="$2" raw
  raw=$(printf '%s' "$text" | grep -oE "(^|[[:space:]])(${flags})(=|[[:space:]]+)('[^']*'|\"[^\"]*\"|[^[:space:]]+)" | head -1) || true
  [ -n "$raw" ] || return 0
  printf '%s' "$raw" | sed -E "s/^[[:space:]]*(${flags})(=|[[:space:]]+)//; s/^['\"]//; s/['\"]\$//"
}

nv_looks_like_json() {
  local t="${1#"${1%%[![:space:]]*}"}"
  case "$t" in
    "{"*) return 0 ;;
    *) return 1 ;;
  esac
}

# Reads a bounded prefix of $1 into $nv_body_content. Returns 1 (never aborts
# under `set -e` — always called from an `if`/`||`) when the path is not a
# readable regular file, which is what R12 means by "cannot read the body".
nv_read_body() {
  # NOT named `path`: that identifier is zsh's special array aliased to
  # `$PATH` (`man zshparam`), so a plain `local path=…` silently collapses the
  # function's own command lookup to whatever was assigned — every builtin
  # call after it (here, `head`) then fails with "command not found". Caught
  # by the bash×zsh differential suite (#391), same class as the `$'\n'` and
  # unquoted-`for` pitfalls the shared partials already document.
  local nv_target="$1"
  [ -n "$nv_target" ] && [ "$nv_target" != "-" ] && [ -f "$nv_target" ] && [ -r "$nv_target" ] || return 1
  nv_body_content=$(head -c 200000 -- "$nv_target" 2>/dev/null) || return 1
  return 0
}

# ADF (Atlassian Document Format) is a JSON tree; only its `text` leaves are
# shown, and `query` (GraphQL's OWN document) is never treated as one — R11.
nv_adf_text_from_file() {
  if [ "$nv_have_jq" = 1 ]; then
    jq -r '[.. | .text? // empty] | join(" ")' "$1" 2>/dev/null
    return 0
  fi
  node -e '
const fs = require("fs");
try {
  const data = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
  const out = [];
  const walk = (n) => {
    if (n && typeof n === "object") {
      if (typeof n.text === "string") out.push(n.text);
      for (const k in n) walk(n[k]);
    }
  };
  walk(data);
  process.stdout.write(out.join(" "));
} catch (e) {
  /* leave stdout empty; the caller falls back to the raw file content */
}
' "$1" 2>/dev/null
  return 0
}

nv_gql_body_from_input() {
  if [ "$nv_have_jq" = 1 ]; then
    jq -r '(.variables.body // .body // empty)' "$1" 2>/dev/null
    return 0
  fi
  node -e '
const fs = require("fs");
try {
  const d = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
  const b = (d.variables && d.variables.body) || d.body || "";
  process.stdout.write(String(b));
} catch (e) {}
' "$1" 2>/dev/null
  return 0
}

# Caps a preview at 1,500 characters, with the count of what was cut — R11.
nv_truncate() {
  local text="$1" max=1500 len=${#1}
  if [ "$len" -gt "$max" ]; then
    # `$max`, NOT the bare name: zsh's `${text:0:max}` reads `max` as the
    # START of a history-modifier list (`:m…`) instead of a length variable —
    # `unrecognized modifier 'm'` — where bash resolves it as arithmetic. The
    # `$`-prefixed form is unambiguous, and identical, in both shells.
    printf '%s\n[+%d caracteres omitidos]' "${text:0:$max}" "$((len - max))"
  else
    printf '%s' "$text"
  fi
}

navori_draft_body() {
  nv_body_source="none"
  nv_body_path=""
  nv_bound_file=""
  nv_sniff_adf=0
  nv_force_adf=0

  case "$nv_kind" in
    gh-comment | gh-review | gh-issue-create | gh-pr-open)
      nv_body_path=$(nv_flag_value "$cmd" '-F|--body-file')
      if [ -n "$nv_body_path" ] && [ "$nv_body_path" != "-" ]; then
        nv_body_source="file"
      elif printf '%s' "$cmd" | grep -qE '(^|[[:space:]])(-b|--body)([[:space:]=]|$)'; then
        nv_body_source="inline"
      fi
      ;;
    gh-api-graphql)
      nv_body_path=$(printf '%s' "$cmd" | grep -oE -- '-F[[:space:]]+body=@[^[:space:]]+' | head -1 | sed -E 's/^-F[[:space:]]+body=@//') || true
      if [ -n "$nv_body_path" ]; then
        nv_body_source="file"
      elif printf '%s' "$cmd" | grep -qE -- '-f[[:space:]]+body=[^[:space:]]+'; then
        nv_body_source="inline"
      else
        nv_input=$(nv_flag_value "$cmd" '--input')
        if [ -n "$nv_input" ] && [ "$nv_input" != "-" ] && nv_read_body "$nv_input"; then
          nv_gql_text=$(nv_gql_body_from_input "$nv_input")
          if [ -n "$nv_gql_text" ]; then
            nv_body_source="gql-text"
            nv_bound_file="$nv_input"
          fi
        fi
      fi
      ;;
    gh-api-rest)
      nv_body_path=$(nv_flag_value "$cmd" '--input')
      if [ -z "$nv_body_path" ]; then
        nv_body_path=$(printf '%s' "$cmd" | grep -oE -- '-F[[:space:]]+[A-Za-z0-9_]+=@[^[:space:]]+' | head -1 | sed -E 's/^-F[[:space:]]+[A-Za-z0-9_]+=@//') || true
      fi
      if [ -n "$nv_body_path" ] && [ "$nv_body_path" != "-" ]; then
        nv_body_source="file"
      fi
      ;;
    acli-create)
      nv_body_path=$(nv_flag_value "$cmd" '-F|--body-file')
      if [ -n "$nv_body_path" ]; then
        nv_body_source="file"
        nv_sniff_adf=1
      elif printf '%s' "$cmd" | grep -qE '(^|[[:space:]])(-b|--body)([[:space:]=]|$)'; then
        nv_body_source="inline"
      fi
      ;;
    acli-update)
      nv_body_path=$(nv_flag_value "$cmd" '--body-adf')
      if [ -n "$nv_body_path" ]; then
        nv_body_source="file"
        nv_force_adf=1
      else
        nv_body_path=$(nv_flag_value "$cmd" '-F|--body-file')
        if [ -n "$nv_body_path" ]; then
          nv_body_source="file"
          nv_sniff_adf=1
        elif printf '%s' "$cmd" | grep -qE '(^|[[:space:]])(-b|--body)([[:space:]=]|$)'; then
          nv_body_source="inline"
        fi
      fi
      ;;
  esac

  nv_reason=""
  case "$nv_body_source" in
    inline)
      # R11: never re-derive the value (it might carry `;`/`|`/newlines the
      # compound-command scan above does not respect quoting for); the reason
      # just points back at the command the host already shows the user.
      nv_reason="[navori] this call publishes $nv_label. Its body is inline in the command above — review it there before confirming."
      ;;
    gql-text)
      nv_preview=$(nv_truncate "$nv_gql_text")
      nv_reason="[navori] this call publishes $nv_label. \`body\` variable:

$nv_preview"
      ;;
    file)
      nv_bound_file="$nv_body_path"
      if nv_read_body "$nv_body_path"; then
        nv_text="$nv_body_content"
        if [ "$nv_force_adf" = 1 ] || { [ "$nv_sniff_adf" = 1 ] && nv_looks_like_json "$nv_body_content"; }; then
          nv_adf_text=$(nv_adf_text_from_file "$nv_body_path")
          [ -n "$nv_adf_text" ] && nv_text="$nv_adf_text"
        fi
        nv_preview=$(nv_truncate "$nv_text")
        nv_reason="[navori] this call publishes $nv_label from file '$nv_body_path':

$nv_preview"
      else
        nv_reason="$NV_FALLBACK_REASON"
      fi
      ;;
    *)
      nv_reason="$NV_FALLBACK_REASON"
      ;;
  esac
}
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
navori_pr_delivery='merge'
navori_pr_target='dev'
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
# navori:managed end id="pr-publisher-confirm-base"
