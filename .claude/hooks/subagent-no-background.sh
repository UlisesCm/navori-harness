# navori:native-hook v=1 file=sha256:76aad401eeabb6ee3e1487c308b3dff9847ab2a3af8b946a627934a467151bd5 impl=sha256:fcc5e500158e8a6c1a19ea1367718995859b29a8eba2ba6fa5a74a89d6c22c23
# navori:managed start id="subagent-no-background-base" hash="73b8d1fd" version="0.13.2" source="@navori/core"
#!/usr/bin/env bash
# navori:native-runtime start
if [ "${NAVORI_HOOK_IMPL:-}" != shell ]; then
  if nv_native=$(command -v navori-rust 2>/dev/null); then
    nv_out=$(if "$nv_native" hook --via-script "$0" "$@"; then nv_status=0; else nv_status=$?; fi; printf '.%s' "$nv_status")
    nv_rc=${nv_out##*.}; nv_out=${nv_out%.*}
    case "$nv_rc" in
      0|1|2) printf '%s' "$nv_out" >&1 || exit 2; exit "$nv_rc" ;;
      3|126|127) if [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: subagent-no-background native runtime unavailable or deferred' >&2; exit 1; fi ;;
      *) printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"navori: subagent-no-background could not evaluate this call (native runtime failed); confirm it manually"}}' >&1 || exit 2; exit 0 ;;
    esac
  elif [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: subagent-no-background native runtime unavailable or deferred' >&2; exit 1; fi
fi
# navori:native-runtime end
#
# PreToolUse(Bash|Monitor) guard — the mechanical half of the "no backgrounding
# inside a subagent" rule (`implementer.md:43`, `reviewer.md:79`,
# `verify-before-done.md`'s subagent row): a subagent must run its chained
# steps one by one in the foreground, or report `Status: BLOCKED` — never
# background a gate it will not be re-woken to read. Blocks with `exit 2`, the
# same channel `guard-destructive`/`implementer-no-markdown` use, evaluated
# BEFORE permission rules.
#
# WHY A HOOK AND NOT JUST THE CONTRACT. The prose already states the rule in
# three places and it is not holding — a subagent has been observed stopping
# "with background work of its own still running", the exact failure the rule
# exists to prevent (#1003). This is the mechanical backstop.
#
# WHO IT APPLIES TO. `agent_id` — read straight from the payload, present only
# when the hook fires inside a subagent call
# (https://code.claude.com/docs/en/hooks) — gates this, NOT `agent_type`: the
# rule is role-agnostic (implementer, reviewer, auditor, scribe, scout...),
# unlike `implementer-no-markdown.sh` which is scoped to one role. Absent →
# the main thread, never blocked: backgrounding there IS the documented,
# legitimate path for a gate that outlives the Bash timeout
# (`verify-before-done.md`'s main-session row) — a hook that blocked it too
# would contradict the very rule it enforces.
#
# `Monitor` — blocked UNCONDITIONALLY inside a subagent, no field to inspect:
# the call itself is the violation. Its hookability as a `PreToolUse` tool
# name is NOT confirmed by the official hooks doc (no fixed tool list is
# published there); this branch is defense in depth, inert rather than wrong
# if the tool name never reaches a hook in practice.
#
# SHELL LANE (spec 0048 R8, D-U2). A Bash `command` is also blocked when it
# backgrounds work through the shell: a lone `&` operator (`cmd &`, `cmd & next`),
# or `nohup`, `setsid` or `disown` as the command of a segment. It applies to
# every engine that registers this script (Claude today; Pi through its bridge,
# no engine-specific arm). It reads the same INERT-CONTENT view
# `guard-destructive.sh` does (`_partials/inert-skeleton.sh`), so a heredoc body
# or a `-m`/`--body` value that merely QUOTES the operator is data, not a call.
# False positives avoided on purpose: `&&`, `||`, `|&`, `>&`, `<&`, `&>`,
# `2>&1`, `\&`, and a `&` inside a quoted string. Still a seatbelt, not a
# sandbox: `sh -c 'x &'`, `eval`, and obfuscation are out of reach, exactly as
# in `guard-destructive.sh`. Oversize input is blocked, never waved through.
#
# THE BOOLEAN WITHOUT jq OR node (#1918). `payload_field`'s sed fallback
# (`_partials/extract-cmd.sh`) only matches a QUOTED JSON STRING value, and
# `tool_input.run_in_background` is a JSON BOOLEAN (unquoted `true`), so there
# the extracted value is empty. When it is empty this hook reads the raw
# payload for `"run_in_background"` `:` `true` (optional spaces, `true` ending
# at a non-identifier byte or the line end) and blocks. Inside a JSON string
# the quote before the key is `\"`, so a command that merely QUOTES the key
# never matches; a crafted duplicate or nested key errs toward block. `false`,
# `null`, absent and the string "true" are unchanged.
#
# CODEX. The script still renders to `.codex/hooks/` (generic asset copy,
# `placeHook`), but it is NOT wired into Codex's `config.toml`
# `[[hooks.PreToolUse]]`, same as `implementer-no-markdown.sh`
# (`specs/0030-scribe-owns-markdown/design.md`): Codex's hook payload has no
# confirmed `agent_id`/`agent_type` equivalent to gate on, so wiring it there
# would either fire for every agent including the main thread, or never
# resolve who is calling. The rule reaches Codex as prose only.
#
# The managed block below is regenerated by `navori render` and must NOT be
# edited by hand.
# Blocking classification (#1117):
#   - background work from a subagent (run_in_background, Monitor, shell `&`/nohup/setsid/disown):
#     hard — role containment; the message names the route.
#   - a command too large to inspect: hard — fail closed, nothing in it was evaluated.
set -euo pipefail

# Command/field extraction (payload → $cmd, $payload). Shared body, single
# source of truth.
nv_payload_fields="permission_mode tool_input.command tool_input.run_in_background tool_name"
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
# Shared inert-content skeleton and command segmentation — inlined into
# `guard-destructive` and `subagent-no-background` at render time (see the
# include directive in the source scripts + lib/render/hook-includes.ts). DO NOT
# copy this body back into a hook by hand: it is ~300 lines of security-sensitive
# text handling, and two hand-synced copies are how scanners drift (#225/#261).
#
# Extracted verbatim from `guard-destructive.sh` (spec 0048 T12/D12) with no
# change of behavior; the comments below keep the reasoning that came with it.
#
# Requires, from the caller: `$cmd` (the command text) and a
# `block <message> [reason] [route]` function that exits. Call order:
#   navori_inert_skeleton   → sets `$skeleton` (heredoc bodies elided)
#   navori_inert_live       → sets `$live` (what the shell will interpret)
#   navori_inert_segments   → sets `$scan` and `$segments` (one segment per line)
# The caller may run its own work between the calls (guard-destructive's fast
# path sits between the first and the second, on purpose).
#
# BOUNDED WORK (#511) ceilings — shared so every user fails closed identically.
# The measurements and rationale live in `guard-destructive.sh`'s header block.
CMD_MAX=131072
LINE_MAX=4096
HEREDOC_PROBE_MAX=64


# Pre-expanded newline, shared by the inert-content pass and the segment split.
# It stays a variable for the reason it became one in #391: an inline $'\n' is
# NOT expanded by zsh in every position bash expands it, and a divergence here
# leaves compound commands unsplit — the rules then fail open. A plain variable
# expands identically in both, in a string concatenation and inside the `sed`
# replacement the split below builds.
_nl=$'\n'

navori_inert_skeleton() {

# INERT CONTENT (#462) — what the shell EXECUTES vs what it merely WRITES.
#
# Every rule below reads the command as TEXT, so a PR body or a commit message
# that QUOTES a destructive command was blocked even though nothing ran. That
# fires on every security change, because documenting a fix means quoting the
# attack it defends against: #403 could not write its own PR body, and a commit
# message naming a recursive delete of HOME needed the `git commit -F <file>`
# detour.
#
# `live` is `$cmd` minus its INERT spans — the text the shell hands to a program
# as DATA and never interprets as a command. `$cmd` stays intact for the
# messages; the rules read `live` (directly, or through `scan`).
#
# INERT (dropped before matching):
#   · a heredoc BODY — `cat > body.md <<'EOF' … EOF` is file content.
#   · the quoted VALUE of a message/body flag (`-m`, `--body`, …) — it lands in
#     a commit object or in a PR, the shell never runs it.
#
# NOT inert. This is the line the decision draws — stated as the FRONTIER it
# actually is, denylist included, because an unstated denylist reads as coverage:
#   · a heredoc whose opener names a SCRIPT path (`cat > run.sh <<'EOF'`) — that
#     is step 1 of write-then-execute, not documentation. The extension list is
#     matched case-INSENSITIVELY; an unlisted or absent extension (`Makefile`,
#     `.mk`, `.lua`, `.awk`, `cat > /tmp/payload`) reads as documentation, and
#     only the execution tell below can still catch it.
#   · ANY command that also EXECUTES something. Precisely: a KNOWN interpreter
#     (`_hd_run`) in COMMAND POSITION — optionally behind `VAR=v` and the simple
#     prefixes of `_hd_pre` WITH their arguments (`sudo -u me`, `env FOO=1`,
#     `timeout 5`), and behind the wrappers the tell normalizes away (`(…)`,
#     `{ …; }`, `\bash`, `"bash"`, `command bash`) —, or a path in command
#     position (`./x`, `/x`, `~/x`), or a `$(…)`/backtick substitution the shell
#     would expand (`git commit -m "$(rm -rf ~)"` really does run it). Such a
#     command is scanned WHOLE, exactly as before #462.
#     ANY OTHER RUNNER ESCAPES, and that is the accepted trade, not an oversight:
#     `npx tsx f`, `lua f`, `make -f f`, `find … -exec bash {} \;`, a runner
#     reached through a shell function or an alias (a variable or a substitution
#     in command position, braced or not, IS caught). A word
#     split by escapes (`b\ash f`) escapes too, as it already does the rules in
#     the pre-#462 guard. A denylist is never complete;
#     widening it is cheap per entry, but each entry ALSO drags a legitimate
#     `… && make build` sitting next to a prose heredoc back into a full scan —
#     back into the exact false positive #462 exists to kill. Same class as the
#     `sh -c` / `eval` limitation the header states: a seatbelt, not a sandbox.
#     ACCEPTED FRONTIER of the body-free retry (`_hd_body_free`, 0081): an interpreter
#     (`perl`, `python`, `node`…) that spawns a shell through an OBFUSCATED name
#     (`chr(115)+chr(104)`; a plain `system`, `popen`, `Popen`, `spawn*`, `exec*Sync`,
#     `child_process` or `subprocess` anywhere in the command also keeps the body visible)
#     on a file an inert body wrote, and backtick obfuscation
#     inside such a file. A plain `sh`, `bash`, `eval`… anywhere in the command
#     (quotes and backslashes dropped) keeps the body visible.
#   · a `<<` that merely sits inside a string (`echo "a << b"`) — it opens no
#     heredoc, so it can never be used to swallow the next real command. A line
#     whose quotes do not pair up (`echo "a \" << EOF"`) counts as a NON-opener
#     for the same reason: inventing a heredoc there would elide the real
#     commands that follow, the one way this pass could scan LESS than before.
# Unchanged scope: a deliberate adversary (`sh -c`, `eval`, base64) already had
# simpler doors and is still out of reach. This is a seatbelt, not a sandbox.
#
# COST (#511, second pass). This is the ONE per-line loop in the file, so it is
# the one place where the number of lines — not the number of bytes — prices the
# guard. Two things keep it bounded:
#   · it runs only when the command contains `<<`. There is nothing to elide
#     without a heredoc, so every other command takes the `*)` arm and the
#     skeleton IS the command, at zero per-line cost.
#   · the kept lines land in an ARRAY, joined once at the end. The
#     `skeleton="${skeleton}${_line}${_nl}"` this replaces was quadratic (bash
#     copies the whole accumulator on every iteration), and it was 96-99% of the
#     guard's runtime: 3.5s at 16k lines, 13.2s at 32k, 53.2s at 64k — killed by
#     the timeout, which reads exactly like an approval. Same inputs through the
#     array: 445ms, 833ms, 1.6s. Linear, and 32x cheaper at the top end.
#     Inside LINE_MAX the gap is 3.5s vs 300ms, so the ceiling alone would not
#     have been enough on a slower box; the two halves are not redundant.
_hd_q='@navoriQ@'   # marks a QUOTED heredoc delimiter (`<<'EOF'`: no expansion)
skeleton=""
_sk=()
_hd_delim=""
_hd_inert=0
_hd_expand=0
_hd_probes=0
_hd_lines=0
case "$cmd" in
  *'<<'*) _hd_scan=1 ;;
  *) _hd_scan=0 ;;
esac
while [ "$_hd_scan" = 1 ] && LC_ALL=C IFS= read -r _line; do
  # BOUNDED WORK (#511): the ceiling is checked HERE, per line, instead of by
  # counting first — the loop is the only thing the count would protect, so
  # stopping inside it costs at most LINE_MAX cheap iterations and saves a
  # whole extra pass over the command on the way in.
  _hd_lines=$((_hd_lines + 1))
  if [ "$_hd_lines" -gt "$LINE_MAX" ]; then
    block "too many lines to inspect (> ${LINE_MAX}) — nothing in it was evaluated" oversize "split it into smaller commands the guard can inspect."
  fi
  if [ -n "$_hd_delim" ]; then
    # Inside a heredoc body. The terminator is compared whitespace-trimmed (a
    # `<<-` terminator may be indented); trimming can only end the body EARLIER
    # than the shell would, i.e. scan more, never less.
    _t="${_line#"${_line%%[![:space:]]*}"}"
    _t="${_t%"${_t##*[![:space:]]}"}"
    if [ "$_t" = "$_hd_delim" ]; then
      _hd_delim=""
      continue
    fi
    if [ "$_hd_inert" = 0 ]; then
      _sk+=("$_line")
      continue
    fi
    # An UNQUOTED delimiter (`<<EOF`) still runs `$(…)`/backticks inside the
    # body — plain prose there is inert, a substitution is a real invocation.
    # Keeping exactly those lines feeds the whole-command fallback below.
    if [ "$_hd_expand" = 1 ]; then
      case "$_line" in
        *'$('* | *'`'*) _sk+=("$_line") ;;
      esac
    fi
    continue
  fi
  _sk+=("$_line")
  # Fast path: no `<<`, no heredoc — a PreToolUse hook runs on EVERY Bash call,
  # so the sed probes below are worth paying only on the lines that can open one.
  case "$_line" in
    *'<<'*) ;;
    *) continue ;;
  esac
  # BOUNDED WORK (#511): every candidate line below pays two `sed` processes and
  # a `grep`, so a command made of thousands of `<<`-bearing lines is a way to
  # run the guard out of its timeout — the one failure mode that reads as
  # approval. A real command opens one to three heredocs; past the ceiling the
  # verdict is `block`, not silence.
  _hd_probes=$((_hd_probes + 1))
  if [ "$_hd_probes" -gt "$HEREDOC_PROBE_MAX" ]; then
    block "too many heredoc openers to inspect (> ${HEREDOC_PROBE_MAX}) — nothing in it was evaluated" oversize "split it into smaller commands the guard can inspect."
  fi
  # Heredoc opener? The probe marks the DELIMITER's own quotes first, then drops
  # every other quoted span, so `cat <<'EOF'` is told apart from a `<<` inside a
  # string; `<<<` (here-string) is neutralized so it can't pose as `<<`.
  _probe=$(printf '%s' "$_line" | sed -E \
    -e "s/<<(-?)[[:space:]]*'([A-Za-z_][A-Za-z0-9_]*)'/<<\1${_hd_q}\2/g" \
    -e "s/<<(-?)[[:space:]]*\"([A-Za-z_][A-Za-z0-9_]*)\"/<<\1${_hd_q}\2/g" \
    -e "s/<<(-?)[[:space:]]*\\\\([A-Za-z_][A-Za-z0-9_]*)/<<\1${_hd_q}\2/g" \
    -e "s/'[^']*'//g" -e "s/\"[^\"]*\"//g" -e "s/<<</ /g")
  # A quote left over in the probe means those two `sed` passes paired the quotes
  # somewhere the shell would not (an escaped `\"`, an odd count): the `<<` may
  # well sit inside a string, and INVENTING a heredoc here is the one failure
  # mode of this whole pass that scans LESS — it would elide every following line,
  # real commands included (`echo "a \" << EOF"` + a real `rm -rf ~/`). Treat the
  # line as a NON-opener; worst case the body is scanned, which is what the guard
  # did before #462.
  case "$_probe" in
    *'"'* | *"'"*) continue ;;
  esac
  # `^[^<]*` anchors on the FIRST `<` of the line: no match (a `<` redirect
  # before the heredoc) simply leaves the body under the rules.
  _open=$(printf '%s' "$_probe" \
    | sed -nE "s/^[^<]*(<<-?[[:space:]]*(${_hd_q})?[A-Za-z_][A-Za-z0-9_]*).*/\1/p")
  if [ -z "$_open" ]; then continue; fi
  _hd_delim=$(printf '%s' "$_open" | sed -E "s/^<<-?[[:space:]]*(${_hd_q})?//")
  _hd_inert=1
  _hd_expand=0
  case "$_open" in
    *"${_hd_q}"*) ;;
    *) _hd_expand=1 ;;
  esac
  # Writing a SCRIPT is not documenting: keep `cat > run.sh <<'EOF'` visible.
  # Case-INSENSITIVE (`-i`): macOS ships a case-insensitive filesystem, so
  # `cat > /tmp/p.SH` writes and runs the same file as `p.sh`.
  if grep -qiE "\.(sh|bash|zsh|ksh|fish|py|rb|pl|js|jsx|mjs|cjs|ts|tsx|command|bat|ps1|scpt)([[:space:]]|[\"'\`]|\$)" <<<"$(printf '%s' "$_line")"; then
    _hd_inert=0
  fi
done <<< "$cmd"
# Join ONCE. `$(…)` strips trailing newlines, so the terminator is re-added: a
# trailing EMPTY line is the only thing that can be lost, and an empty line
# carries no command. The `${#_sk[@]}` guard is not cosmetic — under `set -u`,
# bash 3.2 treats `"${_sk[@]}"` on an EMPTY array as an unbound variable and
# aborts the guard, which the caller cannot tell apart from an approval.
if [ "$_hd_scan" = 1 ]; then
  if [ "${#_sk[@]}" -gt 0 ]; then
    skeleton=$(printf '%s\n' "${_sk[@]}")
    skeleton="${skeleton}${_nl}"
  fi
else
  skeleton="${cmd}${_nl}"
fi
}

# The normalized copy the tell reads (see the comment above its use in `navori_inert_live`).
_hd_tell_text() {
  printf '%s' "$1" | sed -E \
    -e 's/\$\(|\$\{|`/__navori_subst__ /g' \
    -e "s/(^|[;&|]|[[:space:]])command[[:space:]]+/\1/g" \
    -e "s/\\\\([A-Za-z])/ \1/g" \
    -e "s/[(){}]/ /g" \
    -e "s/'([^']*)'/\1/g" \
    -e 's/"([^"]*)"/\1/g'
}

# BODY-FREE (0081). A narrower retry than the tell: `python3 - <<'EOF'` runs its body as PYTHON,
# not shell, so an apostrophe in it must not make the whole command unreadable. Sets `_hd_bf` to
# the elided skeleton and returns 0 only when ALL hold, else returns 1 and callers read `live`:
#   1. the SHELL-only tell is false (`_hd_exec_shell`: shells, `source|eval|exec|xargs`, a
#      substitution, a path or a variable in command position; no other interpreter);
#   2. an independent left-to-right read of the raw command (`_hd_bf_scan`) finds every heredoc
#      opener at top level with a QUOTED delimiter and agrees with the skeleton on what is kept;
#   3. no token of the whole command (quotes and backslashes dropped) is a shell or loader, so
#      `perl -e "system(qq(sh f))"` and `os.system("sh f")` keep their body visible;
#   4. with `$1` = guard: the bodies hold no copy verb (or `git`) and no `$` indirection; a pure
#      wrapper (`env`, `sudo`, `time`...) copies nothing without a verb or a `$`.
# The scanner is a char loop, so it runs only on the retry paths that ask for it.
_hd_body_free() {
  _hd_bf=""
  case "$cmd" in
    *'<<'*) ;;
    *) return 1 ;;
  esac
  _hd_bf_raw=""
  _bf_out=$(LC_ALL=C; _hd_bf_scan "${1:-}")
  if [ "${_bf_out%%"$_nl"*}" != 1 ]; then
    return 1
  fi
  _bf_all="${_bf_out#*"$_nl"}${_nl}"
  _bf_el=$(printf '%s' "$_bf_all" | sed -E \
    -e "s/(^|[[:space:]])(${_hd_flags})([[:space:]]+|=)'[^']*'/\1\2 ''/g" \
    -e "s/(^|[[:space:]])(${_hd_flags})([[:space:]]+|=)\"[^\"]*\"/\1\2 \"\"/g")
  if grep -qE "$_hd_exec_shell" <<<"$(_hd_tell_text "$_bf_el")"; then
    return 1
  fi
  _hd_bf="$_bf_el"
  _hd_bf_raw="$_bf_all"
  return 0
}

# Prints 1 and then the kept-all text (every body elided) when conditions 2-4 of `_hd_body_free`
# hold, 0 otherwise. Run in a subshell, C locale. The agreement check compares the kept lines plus
# the bodies the skeleton keeps (an opener line naming a script file) with `_hd_raw`.
_hd_bf_scan() {
  _bf_tab=$'\t'
  _bf_mode=t
  _bf_inbody=0
  _bf_delim=""
  _bf_dash=0
  _bf_open=0
  _bf_total=0
  _bf_k=""
  _bf_ks=""
  _bf_keep=0
  _bf_bodies=""
  while IFS= read -r _l; do
    if [ "$_bf_inbody" = 1 ]; then
      _bf_t="$_l"
      if [ "$_bf_dash" = 1 ]; then
        _bf_t="${_l#"${_l%%[!"$_bf_tab"]*}"}"
      fi
      if [ "$_bf_t" = "$_bf_delim" ]; then
        _bf_inbody=0
      else
        _bf_bodies="${_bf_bodies}${_l}${_nl}"
        if [ "$_bf_keep" = 1 ]; then _bf_ks="${_bf_ks}${_l}${_nl}"; fi
      fi
      continue
    fi
    _bf_total=$((_bf_total + ${#_l} + 1))
    if [ "$_bf_total" -gt 8192 ]; then echo 0; return; fi
    case "$_l" in
      *'`'* | *'$('* | *'${'* | *'$['*) echo 0; return ;;
    esac
    _bf_k="${_bf_k}${_l}${_nl}"
    _bf_ks="${_bf_ks}${_l}${_nl}"
    _bf_pend=0
    _i=0
    _n=${#_l}
    while [ "$_i" -lt "$_n" ]; do
      _c="${_l:$_i:1}"
      _d="${_l:$((_i + 1)):1}"
      case "$_bf_mode" in
        s | d | a)
          if [ "$_c" = '<' ] && [ "$_d" = '<' ]; then echo 0; return; fi
          if [ "$_c" = '\' ] && [ "$_bf_mode" != s ]; then
            _i=$((_i + 2))
            continue
          fi
          if { [ "$_bf_mode" = d ] && [ "$_c" = '"' ]; } || { [ "$_bf_mode" != d ] && [ "$_c" = "'" ]; }; then
            _bf_mode=t
          fi
          ;;
        *)
          case "$_c" in
            '\')
              if [ $((_i + 1)) -ge "$_n" ] && [ "$_bf_pend" = 1 ]; then echo 0; return; fi
              _i=$((_i + 2))
              continue
              ;;
            "'") _bf_mode=s ;;
            '"') _bf_mode=d ;;
            '$')
              if [ "$_d" = "'" ]; then
                _bf_mode=a
                _i=$((_i + 1))
              fi
              ;;
            '#')
              _p=' '
              if [ "$_i" -gt 0 ]; then _p="${_l:$((_i - 1)):1}"; fi
              case "$_p" in
                ' ' | "$_bf_tab" | ';' | '&' | '|' | '(' | ')')
                  _i=$_n
                  continue
                  ;;
              esac
              ;;
            '<')
              if [ "$_d" = '<' ]; then
                if [ "$_bf_pend" = 1 ]; then echo 0; return; fi
                _j=$((_i + 2))
                if [ "${_l:$_j:1}" = '<' ]; then echo 0; return; fi
                _bf_dash=0
                if [ "${_l:$_j:1}" = '-' ]; then
                  _bf_dash=1
                  _j=$((_j + 1))
                fi
                while [ "${_l:$_j:1}" = ' ' ] || [ "${_l:$_j:1}" = "$_bf_tab" ]; do
                  _j=$((_j + 1))
                done
                _q="${_l:$_j:1}"
                case "$_q" in
                  "'" | '"' | '\') _j=$((_j + 1)) ;;
                  *) echo 0; return ;;
                esac
                case "${_l:$_j:1}" in
                  [A-Za-z_]) ;;
                  *) echo 0; return ;;
                esac
                _w=""
                while :; do
                  _ch="${_l:$_j:1}"
                  case "$_ch" in
                    [A-Za-z0-9_]) _w="${_w}${_ch}"; _j=$((_j + 1)) ;;
                    *) break ;;
                  esac
                done
                if [ "$_q" != '\' ]; then
                  if [ "${_l:$_j:1}" != "$_q" ]; then echo 0; return; fi
                  _j=$((_j + 1))
                fi
                case "${_l:$_j:1}" in
                  '' | ' ' | "$_bf_tab" | ';' | '&' | '|' | '(' | ')' | '<' | '>') ;;
                  *) echo 0; return ;;
                esac
                _bf_pend=1
                _bf_delim="$_w"
                _bf_open=$((_bf_open + 1))
                _i=$_j
                continue
              fi
              ;;
          esac
          ;;
      esac
      _i=$((_i + 1))
    done
    if [ "$_bf_pend" = 1 ]; then
      if [ "$_bf_mode" != t ]; then echo 0; return; fi
      _bf_inbody=1
      _bf_keep=0
      if grep -qiE "\.(sh|bash|zsh|ksh|fish|py|rb|pl|js|jsx|mjs|cjs|ts|tsx|command|bat|ps1|scpt)([[:space:]]|[\"'\`]|\$)" <<<"$(printf '%s' "$_l")"; then
        _bf_keep=1
      fi
    fi
  done <<< "$cmd"
  if [ "$_bf_mode" != t ] || [ "$_bf_open" = 0 ]; then echo 0; return; fi
  while [ "${_bf_k%"$_nl"}" != "$_bf_k" ]; do _bf_k="${_bf_k%"$_nl"}"; done
  _bf_k="${_bf_k}${_nl}"
  while [ "${_bf_ks%"$_nl"}" != "$_bf_ks" ]; do _bf_ks="${_bf_ks%"$_nl"}"; done
  _bf_ks="${_bf_ks}${_nl}"
  if [ "$_bf_ks" != "$_hd_raw" ]; then echo 0; return; fi
  if grep -qxE 'sh|bash|zsh|ksh|dash|ash|fish|csh|tcsh|eval|source|exec|xargs|system|popen|Popen|execSync|spawnSync|spawn|execFileSync|child_process|subprocess' <<<"$(printf '%s' "$cmd" | tr -d "'\"\\\\" | tr -c 'A-Za-z0-9_' '\n')"; then
    echo 0; return
  fi
  if [ "${1:-}" = guard ]; then
    _bf_j=$(printf '%s' "$_bf_bodies" | sed -e :a -e '/\\$/N' -e 's/\\\n//' -e ta)
    if grep -qE "\\\$[A-Za-z_{('\"]" <<<"$(printf '%s' "$_bf_j")"; then echo 0; return; fi
    if grep -qxE 'cp|mv|install|ln|rsync|dd|tee|git|sh|bash|zsh|ksh|dash|ash|fish|csh|tcsh|eval|source|exec|xargs' <<<"$(printf '%s' "$_bf_j" | tr -d "'\"\\\\" | tr -s '[:space:];&|()<>`=/' '\n')"; then
      echo 0; return
    fi
  fi
  printf '1\n%s' "$_bf_k"
}

navori_inert_live() {
# A `$(…)`/backtick substitution outside single quotes RUNS: `git commit -m
# "$(rm -rf ~)"` is an invocation wearing a message's clothes. This check must
# read the skeleton BEFORE the flag values are elided below — eliding first
# swallowed the `$(` and let exactly that command through.
#
# TWO probes, OR'd, because neither alone is enough:
#   · single-quoted spans dropped — catches a `$(` sitting outside every quote.
#   · the double-quoted spans ALONE — inside them an apostrophe is LITERAL, so
#     the first probe pairs `it's … it's` as if it were a quoted span and deletes
#     the `$(` between them. That is ordinary punctuation in the very messages
#     #462 exists to allow (`-m "it's fine $(rm -rf / ) it's"`), and it disarmed
#     the only check that catches an invocation disguised as a message.
# Over-reading here only falls back to scanning the whole command, i.e. to the
# pre-#462 behaviour: the safe side.
_hd_whole=0
if grep -qE '\$\(|`' <<<"$(printf '%s' "$skeleton" | sed -E "s/'[^']*'//g")"; then
  _hd_whole=1
else
  # Fast path, same idea as the `<<` one above: probe 2 costs two processes on
  # EVERY Bash call, and it can only ever fire when a substitution is present
  # somewhere in the first place.
  case "$skeleton" in
    *'$('* | *'`'*)
      if grep -qE '\$\(|`' <<<"$(printf '%s' "$skeleton" | grep -oE '"[^"]*"')"; then
        _hd_whole=1
      fi
      ;;
  esac
fi

# Message/body flag VALUES. The flag itself stays so rule 1 still sees the shape
# of the invocation (`git commit -m "" --no-verify` is still a skip-flag), and
# `--body-file` is untouched: `([[:space:]]+|=)` can't match its `-`.
_hd_flags='-m|--message|--body|--title|--description|--notes'
_hd_raw="$skeleton"
skeleton=$(printf '%s' "$skeleton" | sed -E \
  -e "s/(^|[[:space:]])(${_hd_flags})([[:space:]]+|=)'[^']*'/\1\2 ''/g" \
  -e "s/(^|[[:space:]])(${_hd_flags})([[:space:]]+|=)\"[^\"]*\"/\1\2 \"\"/g")

# The elision holds ONLY while nothing in the command can run what was written.
# A segment that STARTS with an interpreter or with a path is an execution, and
# reverts to the whole command — which is why `cat > x <<'EOF' … EOF; bash x` is
# still blocked. Anything else keeps only what the shell will interpret.
#
# `_hd_pre` — the runner may sit behind simple prefixes, WITH their own arguments:
# `sudo -u me bash x`, `env FOO=1 bash x`, `timeout 5 bash x`. Matching only a
# prefix glued to the interpreter turned every one of those into a free pass.
_hd_pre='(sudo|doas|env|command|nohup|timeout|time|nice|ionice|stdbuf|setsid)'
_hd_pre="${_hd_pre}([[:space:]]+(-[^[:space:]]+([[:space:]]+[^-[:space:]][^[:space:]]*)?"
_hd_pre="${_hd_pre}|[A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*|[0-9][^[:space:]]*))*[[:space:]]+"
_hd_run='bash|sh|zsh|ksh|dash|ash|fish|tcsh|csh|source|eval|exec|xargs'
# The runners that read TEXT as shell, for `_hd_body_free` (0081): no interpreter of another language.
_hd_run_shell="${_hd_run}|__navori_subst__"
_hd_run="${_hd_run}|python[0-9.]*|node|deno|bun|perl|ruby|osascript|__navori_subst__"
# Keywords that open a command position: `if bash x`, `! bash x`, `then bash x`, `do bash x`.
_hd_exec='(^|[;&|])[[:space:]]*((!|if|while|until|then|do|else|elif)[[:space:]]+)*'
_hd_exec="${_hd_exec}([A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*[[:space:]]+)*"
_hd_exec="${_hd_exec}(${_hd_pre})*"
# `\$[A-Za-z_]` covers a runner named by a plain VARIABLE (`$SHELL x`); the BRACED
# form (`${SH} x`) is caught by the substitution marker the tell prepends.
# Why catching the plain form is safe: a variable in command position is never a
# legitimate WRITER, so the false-positive cost is ~0 and the declared frontier
# stays complete — which is what the denylist trade-off rests on (#462).
_hd_exec_shell="${_hd_exec}((${_hd_run_shell})([[:space:]]|\$)|\.[[:space:]]|[.~]?/|\\\$[A-Za-z_])"
_hd_exec="${_hd_exec}((${_hd_run})([[:space:]]|\$)|\.[[:space:]]|[.~]?/|\\\$[A-Za-z_])"
# The tell reads a NORMALIZED copy, never the raw skeleton: `_hd_exec` anchors on
# `^`/`;&|`, so any wrapper between the boundary and the interpreter used to hide
# it. The transforms are FIX C's (below) plus quote REMOVAL, which is what puts
# `(bash x)`, `{ bash x; }`, `\bash x`, `"bash" x` and `command bash x` back in
# command position. Unquoting is safe HERE and not below: its only effect is
# deciding whether to fall back to the whole command, i.e. to the pre-#462
# behaviour — it never reaches the rules, so a quoted skip-flag is untouched.
# A substitution where the command goes runs whatever it prints (`$(echo bash) <<EOF`,
# `${SH} x`). `$(`, `${` and a backtick become a marker WORD plus a space, and the marker is an
# interpreter of `_hd_run`, so it gets the same prefix coverage as a literal `bash`. The space is
# load-bearing: glued to the next word the marker is one word and never matches. One in
# ARGUMENT position (`cat >> "$(pwd)/f"`) matches nothing, as `cat` is the command word. Known
# over-reads, which only fall back to the whole command: `echo "a; $(date)"` (unquoting exposes
# the `;`) and a leading `v=$(node -v)` (the inner `node` follows the `VAR=` prefix).
_hd_tell=0
if grep -qE "$_hd_exec" <<<"$(_hd_tell_text "$skeleton")"; then
  _hd_tell=1
fi
if [ "$_hd_whole" = 1 ] || [ "$_hd_tell" = 1 ]; then
  live="$cmd"
else
  live="$skeleton"
fi
# Rule 6d reads `live` exactly as before #2009. Only when its quoting walk cannot parse it (an
# apostrophe in an inert heredoc body that `live` holds because of a `$(`) AND nothing runs (the
# tell: no body is what an interpreter executes) does it retry once on the raw skeleton, bodies
# elided. `_hd_copy_retry` says whether that retry may happen at all.
live_copy="$_hd_raw"
_hd_copy_retry=$((1 - _hd_tell))
}

navori_inert_segments() {
# Normalized copy used ONLY by the rules below. `$cmd` stays intact for the
# messages. The transforms only add boundaries / drop noise, so they always push
# toward MORE blocking:
#   FIX B — join `\<newline>` continuations into a space and flatten any other
#           newline to `;` (a boundary the rules already handle) so a multi-line
#           `git commit \<NL> --no-verify` is matched as one logical command.
#   FIX C — neutralize wrappers into boundaries: a leading `command ` word, a
#           leading backslash (`\git`), and `(` runs, so `command git …`,
#           `\git …` and `(git …)` read as a plain `git …`.
# `scan` keeps quoted spans intact, so a quoted skip-flag (`git commit
# "--no-verify"`) is still caught — stripping the quotes there was a real bypass.
#
# LINEAR ONLY (#511): what used to be three bash `${var//pat/repl}` passes is
# now `sed`. Those substitutions are quadratic in bash 3.2.57 and `&&` alone
# cost 83s on a 2000-segment command — past the hook's timeout, so the guard was
# killed before evaluating a single rule and the command went through unopposed.
# The newline→`;` pass is simply gone: the split below turns separators BACK
# into newlines, so a newline that stays a newline lands in the same place.
scan=$(printf '%s' "$live" | sed \
  -e :a -e '/\\$/N' -e 's/\\\n/ /' -e ta)   # FIX B: join line continuations
scan=$(printf '%s' "$scan" | sed -E \
  -e "s/(^|[;&|]|[[:space:]])command[[:space:]]+/\1/g" \
  -e "s/\\\\([A-Za-z])/ \1/g" \
  -e "s/\(/ /g")

# SEGMENTS — one segment per LINE, shared by rules 1, 2 and 3.
#
# This is the backbone of the whole file: `grep` and `sed` match LINE BY LINE, so
# once a compound command is split one-segment-per-line, every rule below is
# scoped to a single segment for free — a pattern can no longer pair a `git
# commit` in one segment with a flag in another, and `$` means "end of this
# segment", not "end of the whole command line".
# #307 first did this for the force-push rule with a private copy of the split;
# rules 1 (#A2) and 3 (#A1) had the cross-segment bug it cured, so the split now
# happens ONCE, here, and all three rules read `$segments`.
#
# Each segment is peeled so it STARTS with its command word: leading whitespace
# and `VAR=value` env prefixes go away (`FOO=1 git push …` → `git push …`); the
# `(`, `\` and `command ` wrappers were already neutralized by FIX C above.
#
# Both halves are one `sed` pass each, for the reason stated above the `scan`
# block: the four `${_split//…}` substitutions AND the per-segment string
# builder that replaced them were the guard's whole time budget (37s just
# appending 20k segments). `sed` is linear in both.
# The peel loop is the `:a … ta` branch: it strips ONE `VAR=value` prefix per
# turn, exactly like the `while` it replaces, and `([[:space:]]+|$)` reproduces
# its two endings — more words follow, or the segment was nothing but the
# assignment and collapses to empty.
_split=$(printf '%s' "$scan" | sed \
  -e "s/&&/\\$_nl/g" -e "s/||/\\$_nl/g" -e "s/;/\\$_nl/g" -e "s/|/\\$_nl/g")
segments=$(printf '%s' "$_split" | sed -E \
  -e 's/^[[:space:]]+//' \
  -e :a -e 's/^[A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*([[:space:]]+|$)//' -e ta)
}

# THE CHEAP GATE. This fires on EVERY Bash/Monitor call from EVERY agent (and
# the main thread); only a subagent is ever in scope. Fork-free PRESENCE test
# before anything that spawns a process — the main thread carries no
# `agent_id` key at all, so a plain substring test already proves absence
# without a fork.
case "$payload" in
  *'"agent_id"'*) ;;
  *)
    exit 0
    ;;
esac

payload_load
# One extraction for the three fields the shell lane reads (spec 0054 R22).
payload_fields navori_tool=tool_name navori_bg=tool_input.run_in_background cmd=tool_input.command

# SAFE FAILURE (#1895). Speaks at THIS call site (a partial never carries host output; the decision
# comes from `nv_safe_failure_plan`). `$1` cause, `$2` 1 when `permission_mode` decides (an unreadable
# field), 0 when any mode on the Claude copy asks (the invalid-UTF-8 boundary). Claude: `ask` on
# stdout, exit 0; everything else: the reason on stderr, exit 2 — byte for byte like the native
# `payload::unreadable_evaluation` / `runner::safe_failure`.
nv_fail_safe() {
  nv_safe_failure_plan subagent-no-background "$1" "$2"
  if [ "$nv_sf_ask" = 1 ]; then
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"%s"}}\n' "$nv_sf_reason"
    exit 0
  fi
  echo "$nv_sf_reason" >&2
  exit 2
}

# UTF-8 BOUNDARY (#1895): the sed fallback reads invalid bytes raw (LC_ALL=C), and `${#cmd}` plus every
# `grep`/`sed` below misbehave on them. Refuse them, as the native hook does.
if ! nv_payload_utf8; then
  nv_fail_safe "a payload field is not valid UTF-8" 0
fi

block() {
  echo "[navori] BLOCKED by subagent-no-background: $1" >&2
  echo "[navori] a subagent does not background its own work (verify-before-done: run chained steps one by one in the foreground, or report Status: BLOCKED)." >&2
  exit 2
}

case "$navori_tool" in
  Monitor)
    block "Monitor dentro de un subagente"
    ;;
  Bash) ;;
  *)
    exit 0
    ;;
esac

if [ "$navori_bg" = "true" ]; then
  block "Bash run_in_background dentro de un subagente"
fi
# The sed fallback cannot extract a JSON boolean (#1918), so `$navori_bg` is empty there: read the raw
# payload. Fork-free presence test first, then one grep (the quote before the key is `"` here, never
# the `\"` of a quoted mention inside a string; a crafted duplicate or nested key errs toward block).
if [ -z "$navori_bg" ]; then
  case "$payload" in
    *'"run_in_background"'*)
      if printf '%s' "$payload" | LC_ALL=C grep -qE '"run_in_background"[[:space:]]*:[[:space:]]*true([^[:alnum:]_]|$)'; then
        block "Bash run_in_background dentro de un subagente"
      fi
      ;;
  esac
fi

# SHELL LANE. `cmd` is read only here, past the cheap gates above: a payload with no command has
# nothing to inspect and falls through to allow. A command string the sed fallback could not read
# (`\uXXXX`, an invalid escape) is NOT "no command": it fails safe (#1895).
if [ -z "$cmd" ] && payload_unreadable tool_input.command; then
  nv_fail_safe "tool_input.command could not be read without jq or node" 1
fi
if [ -n "$cmd" ]; then
  if [ "${#cmd}" -gt "$CMD_MAX" ]; then
    block "comando demasiado grande para inspeccionarlo (${#cmd} > ${CMD_MAX})"
  fi
  navori_inert_skeleton
  navori_inert_live
  navori_inert_segments
  # `&` operator over the live text: newlines flattened and quoted spans dropped
  # (a quote may span lines), then a lone `&` — not adjacent to `&`, `>`, `<`,
  # `|` or an escaping backslash. `2>&1`, `&>`, `|&`, `&&` all have such a
  # neighbour; a trailing `&` and `a & b` do not.
  _flat=$(printf '%s' "$live" | tr '\n' ' ' | sed -E -e "s/'[^']*'//g" -e 's/"[^"]*"//g')
  # A body-free skeleton (0081: an interpreter heredoc no shell reads) replaces `live` for THIS rule
  # only; the nohup/setsid/disown rule below keeps reading the whole `live`/`segments`.
  if printf '%s' "$_flat" | grep -qE '(^|[^&>|<\\])&([^&>]|$)' && _hd_body_free; then
    _flat=$(printf '%s' "$_hd_bf" | tr '\n' ' ' | sed -E -e "s/'[^']*'//g" -e 's/"[^"]*"//g')
  fi
  if printf '%s' "$_flat" | grep -qE '(^|[^&>|<\\])&([^&>]|$)'; then
    block "operador de shell & (segundo plano) dentro de un subagente"
  fi
  # nohup / setsid / disown as the command of a segment, behind the simple
  # prefixes that keep it the command (`sudo`, `env`, `time`, `command`, `exec`).
  if printf '%s' "$segments" | grep -qE '^[[:space:]]*(((sudo|env|time|command|exec)[[:space:]]+)+)?(nohup|setsid|disown)([[:space:]]|$)'; then
    block "nohup/setsid/disown dentro de un subagente"
  fi
fi

exit 0
# navori:managed end id="subagent-no-background-base"
