# navori:native-hook v=1 file=sha256:b7921b65a6c702f27255a8101370169f5168dfcc86f706a5d3125fe78341ddd1 impl=sha256:03852e624217773afde6ad9772ada7d9ef6be30fd7741d8d29c91e107fbb807c
# navori:managed start id="implementer-no-markdown-base" hash="293daab2" version="0.13.3" source="@navori/core"
#!/usr/bin/env bash
# navori:native-runtime start
if [ "${NAVORI_HOOK_IMPL:-}" != shell ]; then
  if nv_native=$(command -v navori-rust 2>/dev/null); then
    nv_out=$(if "$nv_native" hook --via-script "$0" "$@"; then nv_status=0; else nv_status=$?; fi; printf '.%s' "$nv_status")
    nv_rc=${nv_out##*.}; nv_out=${nv_out%.*}
    case "$nv_rc" in
      0|1|2) printf '%s' "$nv_out" >&1 || exit 2; exit "$nv_rc" ;;
      3|126|127) if [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: implementer-no-markdown native runtime unavailable or deferred' >&2; exit 1; fi ;;
      *) printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"navori: implementer-no-markdown could not evaluate this call (native runtime failed); confirm it manually"}}' >&1 || exit 2; exit 0 ;;
    esac
  elif [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: implementer-no-markdown native runtime unavailable or deferred' >&2; exit 1; fi
fi
# navori:native-runtime end
#
# PreToolUse(Bash|Edit|Write|NotebookEdit) guard — the mechanical half of R1
# (spec 0030, #985): the `implementer` does not write Markdown. Blocks a
# `Write`/`Edit`/`NotebookEdit` whose target ends in `.md`/`.mdx`, and the Bash
# write-verb forms of R4 (redirection, `tee`, `sed -i`/`perl -i`, `cp`/`mv` onto
# a `.md`/`.mdx` path) — all with `exit 2`, the same channel `guard-destructive`
# uses, evaluated BEFORE permission rules.
#
# WHY A HOOK AND NOT JUST THE CONTRACT (design.md): `implementer.md`'s own
# prose already says not to touch `.md` (R1). #985's own failure mode is a
# contract the agent follows by inertia — 520 `.md` writes since 2026-09-01,
# with the prohibition already implied by the agent's job. Prose alone did not
# hold; this is the mechanical backstop.
#
# WHO IT APPLIES TO. `agent_type` — read straight from the payload, not
# `tool_input` — is the field Claude Code adds "present only when the hook
# fires inside a subagent call" (https://code.claude.com/docs/en/hooks.md,
# confirmed against this repo's own `model-advisor.sh`, which reads the same
# field the same way). Absent → the main thread, never blocked. Any value other
# than `implementer` (`scribe`, `reviewer`, `auditor`, `scout`, `publisher`) →
# never blocked either: this rule is scoped to the one role R1 names.
#
# KNOWN, ACCEPTED LIMITATION — best-effort against inertia, NOT a sandbox
# against a deliberate adversary (same posture as `guard-destructive.sh`'s own
# header). The Bash write-verb rules (redirect, tee, sed -i, cp/mv) read the
# command as TEXT, per inert segment (#2087): heredoc bodies and `-m`/`--body`
# values are data, but a command that also runs an interpreter is read whole.
# A target in balanced quotes (`> 'a.md'`) counts as the path. The payload of `sh -c`,
# `eval`, `$(...)` or backticks is opaque text: one that holds a write verb onto a Markdown
# path blocks (#2100), a read of it does not. A Python `os.system`/`os.popen` beside a
# Markdown literal is a write API for the interpreter rule, so it blocks even when it only
# reads. Still best-effort: a path built at runtime (`> "$f"`) and a script file stay out.
# Interpreter checks require a Markdown literal and a recognizable write API;
# unrelated reads/writes in the same command can still false-positive. Dynamic
# paths, external scripts, and unenumerated runners (`dd`, `rsync`, `git apply`)
# remain outside this text-based guard (R4: "not a sandbox against evasion").
# A closed Node/JSON exception below classifies submitted source text only: it
# assumes a trusted Node runtime and filesystem. A .json symlink/hardlink is
# not proof of the physical target. Unsupported syntax retains the old block.
# The closed Python Path exception likewise parses data, never runs submitted
# code, and is not a general sandbox or a symlink/physical-target guarantee.
# The contract in `implementer.md` is the rule; this catches the slip, not the
# workaround.
#
# AI-DOCTRINE EXCEPTION (spec 0052, R49; decision by Ulises, 2026-10-14). The
# doctrine of the harness (agents, skills, managed context, hooks) is part of the
# code the implementer changes: routing it through the scribe cost an
# implementer -> scribe -> implementer round per doctrine milestone for no gain.
# So the EDIT TOOLS (Write/Edit/NotebookEdit/every apply_patch path) pass on a
# `.md`/`.mdx` under the closed prefix list `navori_doctrine_prefixes` below,
# relative to the repo root. This partly reverts 0030's "no .md at all"; the
# scribe still owns status Markdown and human-facing deliverables. The Bash forms
# are NOT relaxed: command text gives no trustworthy path. Absolute paths are
# trimmed against the repo root, or against another REGISTERED worktree of the
# same repo (#1330: no `..`, no symlink component, listed in `git worktree list`,
# same --git-common-dir; any git doubt blocks). A `..` segment or any other path
# blocks. Residual: every registered worktree of the repo is trusted.
# Symlinks: same accepted limitation as above. Editing a generated mirror
# (`.claude/agents/...`) is overwritten by the next render; the contract tells the
# implementer to edit the source and run `navori render --apply` (contract, not
# barrier). Pi runs this same hook through its tool-call bridge.
#
# The managed block below is regenerated by `navori render` and must NOT be
# edited by hand.
# Blocking classification (#1117):
#   - implementer writing a Markdown file outside the AI-doctrine prefixes: hard — Markdown ownership; the message names the allowed prefixes and the route (markdownRequests).
set -euo pipefail

# Command/field extraction (payload → $cmd, $payload). Shared body, single
# source of truth.
nv_payload_fields="agent_type cwd hook_event_name permission_mode tool_input.agent_type tool_input.command tool_input.file_path tool_input.notebook_path tool_input.subagent_type tool_name"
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
payload_load
# Spec 0035 D2: nv_tool()/nv_edited_paths() normalize Codex's `apply_patch`
# (one call can touch several files at once, unlike Claude's single-path
# Write/Edit) to the same shape this script already handles.
# Spec 0035 D2 — the single payload adapter shared by every hook that needs an
# engine-specific value. Inlined into each hook at render time (see the
# include directive in the source scripts + lib/render/hook-includes.ts).
# Single source of truth for the Claude/Codex normalization; DO NOT copy this
# body back into a hook by hand or branch on the engine inside a hook — D2
# rejected per-script `if codex …` branches (12 copies of the same logic,
# each one a place to drift).
#
# `nv_engine` is decided by WHERE THE HOOK SCRIPT LIVES ON DISK, not by the
# payload's shape (a `turn_id`/`apply_patch` sniff breaks the day Claude ships
# a field with the same name — see design.md's "Descartado") and not by an
# env var prefix on the registered command (that would change the `command`
# string Codex hashes for `trusted_hash`, un-approving every hook a repo
# already trusted — see hook-registrations.ts's module doc). The registered
# command is always `bash ".../.codex/hooks/<script>.sh"` or
# `bash "$CLAUDE_PROJECT_DIR/.claude/hooks/<script>.sh"`. `$0` — not
# `BASH_SOURCE`, which zsh (#391: hooks run under bash AND zsh) leaves unset
# under `set -u` — is the path the invoking shell was given, and
# `comment-draft-confirm.sh` already established this exact pattern.
#
# Depends on `payload`/`payload_field` (the `extract-cmd` partial): include
# `extract-cmd` in the same script whenever this partial's helpers are used —
# Load in the parent before the Codex/Pi include-time cwd read. The hook declares
# nv_payload_fields before its includes; repeated loads of identical input are free.
payload_load
case "$0" in
  *".codex/hooks/"*) nv_engine=codex ;;
  # Spec 0048 D2: Pi runs a COPY of each shared script from `.pi/navori/hooks/`
  # through its extension bridge, which sends a Claude-shaped payload (tool names
  # `Bash`/`Edit`/`Write`, `tool_input`, `cwd`). Every existing `= codex` branch
  # keeps the Claude semantics for `pi`; behavior that exists only on Pi goes in
  # an explicit `[ "$nv_engine" = pi ]` branch, never in a shared one.
  *"/.pi/navori/"*) nv_engine=pi ;;
  *) nv_engine=claude ;;
esac

if [ "$nv_engine" = codex ] || [ "$nv_engine" = pi ]; then
  nv_cwd=$(payload_field cwd)
  # `cwd` is the session's working dir, which may be a workspace subdir in a
  # monorepo; the project root is always the git toplevel from there. Falls
  # back to the raw cwd outside a git work tree rather than failing closed.
  nv_project_dir=$(git -C "${nv_cwd:-.}" rev-parse --show-toplevel 2>/dev/null) || nv_project_dir=${nv_cwd:-.}
else
  nv_project_dir=${CLAUDE_PROJECT_DIR:-}
fi

# Runtime handoffs have one engine-neutral home. The caller composes this
# relative path with its checkout root; legacy roots remain readable only.
nv_progress_dir=".navori/state/handoffs"

# The Claude-equivalent tool name for the CURRENT PreToolUse/PostToolUse
# payload (D2: apply_patch -> Edit, spawn_agent -> Agent, everything else
# unchanged — `mcp__…` names and `Bash` already match on both engines).
nv_tool() {
  local raw
  raw=$(payload_field tool_name)
  if [ "$nv_engine" = codex ]; then
    case "$raw" in
      apply_patch) printf 'Edit' ;;
      spawn_agent) printf 'Agent' ;;
      *) printf '%s' "$raw" ;;
    esac
  else
    printf '%s' "$raw"
  fi
}

# Paths the current tool call touches, one per line (possibly none). Claude
# carries them as `tool_input.file_path` / `tool_input.notebook_path`; Codex's
# `apply_patch` has no such field — the whole patch is `tool_input.command`,
# and the paths live in its `*** Add File:` / `*** Update File:` /
# `*** Delete File:` / `*** Move to:` headers (codex-rs's apply_patch parser).
# The header `sed` runs under LC_ALL=C (#1895): BSD sed in a UTF-8 locale prints nothing at all once a
# line holds an invalid byte, which would read as "no paths touched"; C reads every byte.
nv_edited_paths() {
  if [ "$nv_engine" = codex ]; then
    payload_field tool_input.command | LC_ALL=C sed -nE \
      's/^\*\*\* (Add File|Update File|Delete File|Move to): (.*)$/\2/p'
  else
    local fp nb
    fp=$(payload_field tool_input.file_path)
    nb=$(payload_field tool_input.notebook_path)
    [ -n "$fp" ] && printf '%s\n' "$fp"
    [ -n "$nb" ] && printf '%s\n' "$nb"
  fi
}

# The subagent type of the current call. Claude: `tool_input.subagent_type`
# (PreToolUse Agent/Task). Codex: `tool_input.agent_type` in PreToolUse
# (spawn_agent), or the top-level `agent_type` Codex adds to SubagentStop.
nv_subagent_type() {
  if [ "$nv_engine" = codex ]; then
    local t
    t=$(payload_field tool_input.agent_type)
    [ -n "$t" ] || t=$(payload_field agent_type)
    printf '%s' "$t"
  else
    payload_field tool_input.subagent_type
  fi
}

# The agent a spawn call TARGETS, never the one that makes the call (spec 0041
# H16). Claude: `tool_input.subagent_type`. Codex PreToolUse/PostToolUse of a
# spawn: `tool_input.agent_type` only — the top-level `agent_type` there is the
# CALLER's. On `SubagentStop` the top-level `agent_type` IS the finishing
# subagent, so that event reads it instead.
nv_spawn_target_type() {
  if [ "$nv_engine" = codex ]; then
    case "$(payload_field hook_event_name)" in
      SubagentStop) payload_field agent_type ;;
      *) payload_field tool_input.agent_type ;;
    esac
  else
    payload_field tool_input.subagent_type
  fi
}

# The agent RUNNING the current event: the top-level `agent_type`, which the
# host adds only inside a subagent (empty on the main thread). Never confuse it
# with `nv_spawn_target_type` (H16). `nv_subagent_type` above keeps its legacy
# mixed behaviour for existing hooks; new code uses these two helpers.
nv_event_agent_type() {
  payload_field agent_type
}

# True for the spawn tool: Codex V1 `spawn_agent`, or any V2 name that ends in
# `spawn_agent` (V2 flattens the namespace into the tool name).
nv_is_spawn_tool() {
  case "$(payload_field tool_name)" in
    *spawn_agent) return 0 ;;
    *) return 1 ;;
  esac
}

# Deliberately NO `nv_emit_context` helper here. `hook-output-contract.test.ts`
# ("los partials no hablan con el host, solo escriben al log") holds every
# `_partials/*.sh` file to zero host-output vocabulary — a partial is inlined
# BEFORE the per-script, per-event output contract is known, so it must never
# construct `hookSpecificOutput`/`systemMessage` itself. Every hook this spec
# touches already builds its own JSON at its own call site (unchanged by D2);
# a script whose Claude/Codex registrations differ in event name (D1: e.g.
# `subagent-stop-handoff` is PostToolUse under Claude, SubagentStop under
# Codex) is unaffected in practice — Codex does not honor `additionalContext`
# on `SubagentStop` at all (codex-research.md), so `systemMessage` is what a
# human sees there regardless of which literal `hookEventName` the JSON claims.



# THE CHEAP GATE. This fires on EVERY Bash/Edit/Write/NotebookEdit call from
# EVERY agent (and the main thread); only the implementer is ever in scope.
# Fork-free PRESENCE test before anything that spawns a process — same trade
# `model-advisor.sh` makes for the identical field: the main thread carries no
# `agent_type` key at all, so a plain substring test already proves absence
# without a fork. A VALUE read (below) still follows for the subagent case,
# because presence alone only proves "some subagent", not which one.
case "$payload" in
  *'"agent_type"'*) ;;
  *)
    exit 0
    ;;
esac

navori_agent_type=$(payload_field agent_type)
if [ "$navori_agent_type" != "implementer" ]; then
  exit 0
fi

# SAFE FAILURE (#1895). Speaks at THIS call site (a partial never carries host output; the decision
# comes from `nv_safe_failure_plan`). `$1` cause, `$2` 1 when `permission_mode` decides (an unreadable
# field), 0 when any mode on the Claude copy asks (the invalid-UTF-8 boundary). Claude: `ask` on
# stdout, exit 0; everything else: the reason on stderr, exit 2 — byte for byte like the native
# `payload::unreadable_evaluation` / `runner::safe_failure`.
nv_fail_safe() {
  nv_safe_failure_plan implementer-no-markdown "$1" "$2"
  if [ "$nv_sf_ask" = 1 ]; then
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"%s"}}\n' "$nv_sf_reason"
    exit 0
  fi
  echo "$nv_sf_reason" >&2
  exit 2
}
# A field this lane extracted as an empty value but that the payload carries as a non-empty string.
nv_unreadable_field() {
  [ -z "$(payload_field "$1")" ] && payload_unreadable "$1"
}

# UTF-8 BOUNDARY (#1895): the sed fallback now reads invalid bytes (LC_ALL=C) instead of emptying the
# field, and the byte-sensitive tools below misbehave on them (BSD grep returns 1 on an invalid line,
# so no rule would match). Refuse them, as the native hook does.
if ! nv_payload_utf8; then
  nv_fail_safe "a payload field is not valid UTF-8" 0
fi

navori_tool=$(nv_tool)

# Closed list of AI-doctrine prefixes (R49), relative to the repo root.
navori_doctrine_prefixes=(
  packages/core/core-assets/agents/
  packages/core/core-assets/skills/
  packages/core/core-assets/managed/
  packages/core/core-assets/hooks/
  .claude/agents/
  .claude/skills/
  .claude/context/
  .claude/hooks/
  .codex/agents/
  .codex/hooks/
  .codex/orchestrator.md
  .agents/skills/
  .pi/navori/
)

block() {
  echo "[navori] BLOCKED by implementer-no-markdown: $1" >&2
  # `placeHook` ships this byte-identical to Claude and Codex (#389), so the
  # message names the engine-neutral handoff home, never one engine's folder.
  echo "[navori] the implementer writes Markdown only for AI doctrine (spec 0052, R49), with the edit tools, under: ${navori_doctrine_prefixes[*]}. Absolute paths are accepted inside registered worktrees of this repo. Anything else (progress/, specs/, docs/, README, handoffs, paths with '..', other repos, symlinks) goes in \"markdownRequests\", inside .navori/state/handoffs/impl_<feature>.json — the scribe applies it in this worktree. Bash never writes Markdown." >&2
  exit 2
}

# Case-insensitive `.md`/`.mdx`: macOS ships a case-insensitive filesystem, so
# `NOTES.MD` writes the same file `notes.md` does.
is_md_path() {
  case "$1" in
    *.[mM][dD] | *.[mM][dD][xX]) return 0 ;;
    *) return 1 ;;
  esac
}

# True when $1 is relative to a doctrine prefix (closed list, exact match or a
# non-empty remainder under a directory prefix).
nv_rel_is_doctrine() {
  local rel=$1 prefix
  for prefix in "${navori_doctrine_prefixes[@]}"; do
    case "$prefix" in
      */) case "$rel" in "$prefix"?*) return 0 ;; esac ;;
      *) [ "$rel" = "$prefix" ] && return 0 ;;
    esac
  done
  return 1
}

# Absolute $1 inside ANOTHER registered worktree of the session's repo (#1330).
# Same identity primitives as #1329's review-edit-binding (physical path with no
# symlink component, registered in `git worktree list`, same --git-common-dir),
# fail closed on any doubt. Prints the path relative to that worktree's toplevel.
# Residual ceiling (documented): every registered worktree of the repo is trusted
# for the doctrine prefixes; no per-delivery grant exists before review begins.
nv_sibling_rel() {
  local p=$1 cursor="" part dir top session common sessioncommon rest list
  case "$p" in /*) ;; *) return 1 ;; esac
  # No symlink in any existing component, leaf included.
  rest=${p#/}
  while [ -n "$rest" ]; do
    part=${rest%%/*}
    if [ "$part" = "$rest" ]; then rest=""; else rest=${rest#*/}; fi
    cursor="$cursor/$part"
    if [ -L "$cursor" ]; then return 1; fi
  done
  dir=${p%/*}
  while [ -n "$dir" ] && [ ! -d "$dir" ]; do dir=${dir%/*}; done
  [ -n "$dir" ] || return 1
  top=$(git -c core.fsmonitor=false -C "$dir" rev-parse --show-toplevel 2>/dev/null) || return 1
  [ -n "$top" ] || return 1
  case "$p" in "$top"/?*) ;; *) return 1 ;; esac
  common=$(git -c core.fsmonitor=false -C "$top" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || return 1
  [ -n "$common" ] || return 1
  for session in "${nv_project_dir:-}" "$(git -C "$(payload_field cwd)" rev-parse --show-toplevel 2>/dev/null || true)"; do
    [ -n "$session" ] || continue
    sessioncommon=$(git -c core.fsmonitor=false -C "$session" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || continue
    [ "$sessioncommon" = "$common" ] || continue
    list=$(git -c core.fsmonitor=false -C "$session" worktree list --porcelain 2>/dev/null) || continue
    if printf '%s\n' "$list" | grep -Fxq "worktree $top" &&
      printf '%s\n' "$list" | grep -Fxq "worktree ${session%/}"; then
      printf '%s' "${p#"$top"/}"
      return 0
    fi
  done
  return 1
}

# True when $1 (a `.md`/`.mdx` target of an EDIT tool) is AI doctrine: relative to
# the repo root, or absolute and inside it or inside another registered worktree
# of the same repo (#1330); never with a `..` segment. Cheap roots first.
is_doctrine_path() {
  local p=$1 rel root candidate
  case "$p" in
    .. | ../* | */.. | */../*) return 1 ;;
  esac
  case "$p" in
    /*)
      rel=""
      for candidate in "${nv_project_dir:-}" "$(git -C "$(payload_field cwd)" rev-parse --show-toplevel 2>/dev/null || true)"; do
        root=${candidate%/}
        [ -n "$root" ] || continue
        case "$p" in
          "$root"/*) rel=${p#"$root"/}; break ;;
        esac
      done
      if [ -n "$rel" ] && nv_rel_is_doctrine "$rel"; then return 0; fi
      rel=$(nv_sibling_rel "$p") || return 1
      [ -n "$rel" ] || return 1
      ;;
    *) rel=${p#./} ;;
  esac
  nv_rel_is_doctrine "$rel"
}

case "$navori_tool" in
  Write | Edit)
    # Codex's `apply_patch` can touch several files in ONE call (Add/Update/
    # Delete/Move headers in the same patch); `nv_edited_paths` yields one per
    # line, so every one of them is checked, not just the first.
    # An empty path is "not Markdown" only when the payload has none: a path the lane could not
    # read (`\uXXXX`) would otherwise be allowed unseen (#1895).
    if [ "$nv_engine" = codex ]; then
      if nv_unreadable_field tool_input.command; then
        nv_fail_safe "tool_input.command could not be read without jq or node" 1
      fi
    else
      if nv_unreadable_field tool_input.file_path; then
        nv_fail_safe "tool_input.file_path could not be read without jq or node" 1
      fi
      if nv_unreadable_field tool_input.notebook_path; then
        nv_fail_safe "tool_input.notebook_path could not be read without jq or node" 1
      fi
    fi
    while IFS= read -r navori_path; do
      [ -n "$navori_path" ] || continue
      if is_md_path "$navori_path" && ! is_doctrine_path "$navori_path"; then
        block "$navori_tool sobre '$navori_path'"
      fi
    done <<EOF
$(nv_edited_paths)
EOF
    exit 0
    ;;
  NotebookEdit)
    navori_path=$(payload_field tool_input.notebook_path)
    if [ -z "$navori_path" ] && payload_unreadable tool_input.notebook_path; then
      nv_fail_safe "tool_input.notebook_path could not be read without jq or node" 1
    fi
    if is_md_path "$navori_path" && ! is_doctrine_path "$navori_path"; then
      block "NotebookEdit sobre '$navori_path'"
    fi
    exit 0
    ;;
  Bash) ;;
  *)
    exit 0
    ;;
esac

cmd=$(extract_cmd)
if [ -z "$cmd" ] && payload_unreadable tool_input.command; then
  nv_fail_safe "tool_input.command could not be read without jq or node" 1
fi
if [ -z "$cmd" ]; then
  exit 0
fi

# R4's write-verb forms (rules 1-4), over the LIVE command: heredoc bodies and
# `-m`/`--body` values are data (never text the shell runs), and each
# `&&`/`;`/`|` segment is read alone. Same inert/segment partial as
# `guard-destructive` (#2087). A command that also runs an interpreter or a
# `$(...)` stays scanned whole there. Case-insensitive throughout, same
# reasoning as `is_md_path` above.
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
navori_inert_skeleton
navori_inert_live
navori_inert_segments
MD_EXT='\.(md|mdx)'
# The target of a write verb: a bare word, or one in BALANCED quotes (`> 'a.md'`, #2100). An
# unbalanced quote never matches, so `grep -n "> a.md" docs` and `echo '>a.md'` stay permitted.
MD_TARGET="([^[:space:];&|]*${MD_EXT}|\"[^\"[:space:];&|]*${MD_EXT}\"|'[^'[:space:];&|]*${MD_EXT}')"

# 1. Output redirection: `>`, `>>`, `>|` onto a `.md`/`.mdx` target. Reads `scan`,
# not `segments`: the split rewrites `|`, which `>|` needs.
if printf '%s' "$scan" | grep -qiE ">>?\\|?[[:space:]]*${MD_TARGET}([[:space:]]|;|&|\\||\$)"; then
  block "redirección hacia un archivo .md/.mdx"
fi

# 2. `tee` (append or overwrite) onto a `.md`/`.mdx` target.
if printf '%s' "$segments" | grep -qiE "(^|[;&|[:space:]])tee([[:space:]]+-[a-zA-Z]+)*[[:space:]]+${MD_TARGET}([[:space:]]|;|&|\\||\$)"; then
  block "'tee' hacia un archivo .md/.mdx"
fi

# 3. In-place rewrite: `sed -i`/`sed --in-place`, `perl -i`.
if printf '%s' "$segments" | grep -qiE "(^|[;&|[:space:]])sed[[:space:]]+(-[a-zA-Z]*i[a-zA-Z]*[^[:space:]]*|--in-place)([[:space:]]|=).*${MD_TARGET}([[:space:]]|;|&|\\||\$)"; then
  block "'sed -i' sobre un archivo .md/.mdx"
fi
if printf '%s' "$segments" | grep -qiE "(^|[;&|[:space:]])perl[[:space:]]+-[a-zA-Z]*i[a-zA-Z]*[^[:space:]]*([[:space:]]|=).*${MD_TARGET}([[:space:]]|;|&|\\||\$)"; then
  block "'perl -i' sobre un archivo .md/.mdx"
fi

# 4. `cp`/`mv` onto a `.md`/`.mdx` target — the atomic-write idiom (write a
# temp file, then move it onto the managed path). Anchored on the LAST operand
# of the invocation (greedy `.*` before the final `[[:space:]]`), since that is
# where `cp`/`mv` read their destination. Per segment, so it cannot reach across `&&`.
if printf '%s' "$segments" | grep -qiE "(^|[;&|[:space:]])(cp|mv)[[:space:]]+.*[[:space:]]${MD_TARGET}([[:space:]]|;|&|\\||\$)"; then
  block "'cp'/'mv' hacia un archivo .md/.mdx"
fi

# 4b. Indirect execution (#2100): the payload of `sh -c '…'`, `eval '…'`, `$(…)` or backticks is
# opaque text the rules above cannot split, so its Markdown target is followed by a quote, `)` or a
# backtick instead of a blank. When such a form is present, a write verb whose target is a Markdown
# path with ANY of those closers blocks — the rule errs toward blocking, as the interpreter rule
# does. Reads (`bash -c 'cat a.md'`, `$(cat a.md)`) carry no write verb and stay permitted. It
# reads `live`: `scan` turns `(` into a blank, which hides `$(`. A form inside single quotes
# (`grep '$(x > a.md)' f`) is over-read, the accepted side.
_q="'"
_dq='"'
_bt='`'
INDIRECT='(^|[;&|[:space:](])([^[:space:];&|]*/)?(bash|sh|zsh|dash|ksh|ash)[[:space:]]+(-[^[:space:]]+[[:space:]]+)*-[a-zA-Z]*c([[:space:]]|$)|(^|[;&|[:space:](])eval[[:space:]]|\$\(|`'
LOOSE_TARGET="[^[:space:];&|]*${MD_EXT}([[:space:];&|)${_q}${_dq}${_bt}]|\$)"
if printf '%s' "$live" | grep -qiE "$INDIRECT"; then
  if printf '%s' "$live" | grep -qiE ">>?\\|?[[:space:]]*${LOOSE_TARGET}" ||
    printf '%s' "$live" | grep -qiE "(^|[^[:alnum:]_])tee([[:space:]]+-[a-zA-Z]+)*[[:space:]]+${LOOSE_TARGET}" ||
    printf '%s' "$live" | grep -qiE "(^|[^[:alnum:]_])sed[[:space:]]+(-[a-zA-Z]*i[a-zA-Z]*[^[:space:]]*|--in-place)([[:space:]]|=).*${LOOSE_TARGET}" ||
    printf '%s' "$live" | grep -qiE "(^|[^[:alnum:]_])perl[[:space:]]+-[a-zA-Z]*i[a-zA-Z]*[^[:space:]]*([[:space:]]|=).*${LOOSE_TARGET}" ||
    printf '%s' "$live" | grep -qiE "(^|[^[:alnum:]_])(cp|mv)[[:space:]]+.*[[:space:]]${LOOSE_TARGET}"; then
    block "ejecución indirecta con escritura hacia un archivo .md/.mdx"
  fi
fi

# 5. Interpreter writes (#1129). Inspect text only: never execute supplied
# code. Flatten heredocs so an open() mode can appear on a separate line.
# Require all three clues: interpreter invocation, literal Markdown path, and
# write API/mode. Read APIs and stdout writes alone must not trigger this rule.
interpreter_cmd=$(printf '%s' "$cmd" | tr '\n' ' ')
INTERPRETER='(^|[;&|[:space:]])([^[:space:];&|]*/)?(python([0-9]+(\.[0-9]+)*)?|node|ruby|perl|deno|bun)([[:space:]]|$)'
MD_LITERAL="${MD_EXT}(['\"]|[[:space:]]|$)"
WRITE_API='(^|[^[:alnum:]_])(writeFile(Sync)?|appendFile(Sync)?|writeTextFile(Sync)?|write_text|write_bytes|copyFile(Sync)?|cpSync|renameSync)[[:space:]]*\(|shutil[[:space:]]*\.[[:space:]]*(copy|copy2|copyfile|copyfileobj|copytree|move)[[:space:]]*\(|os[[:space:]]*\.[[:space:]]*(rename|renames|replace|system|popen)[[:space:]]*\(|\.[[:space:]]*(rename|replace)[[:space:]]*\([^,()]*\)'
FILE_WRITE='(File|Bun)[[:space:]]*\.[[:space:]]*(write|binwrite)[[:space:]]*\('
OPEN_WRITE="(^|[^[:alnum:]_])open[[:space:]]*\\([^)]*,[[:space:]]*(mode[[:space:]]*=[[:space:]]*)?['\"]([wax][bt+]*|r[bt]*\\+|[+]?>>?)['\"]"
if printf '%s' "$interpreter_cmd" | grep -qE "$INTERPRETER" &&
  printf '%s' "$interpreter_cmd" | grep -qiE "$MD_LITERAL" &&
  printf '%s' "$interpreter_cmd" | grep -qE "${WRITE_API}|${FILE_WRITE}|${OPEN_WRITE}"; then
  # The program is fixed hook code. The submitted command enters only on
  # stdin as data; never eval it. A nonzero analyzer, missing node, empty or
  # malformed output all fall through to the existing exit-2 block.
  IFS= read -r -d '' navori_json_analyzer <<'NAVORI_JSON_ANALYZER' || :
const input = require("node:fs").readFileSync(0, "utf8");
const fail = () => { throw Error("unrecognized metadata program"); };
try {
  if (Buffer.byteLength(input) > 16384) fail();
  const shell = /^[ \t]*node[ \t]+-e[ \t]+\x27([^\x27]*)\x27[ \t]*$/s.exec(input);
  if (!shell) fail();
  const source = shell[1];
  const tokens = [];
  const forbidden = new Set(["__proto__", "prototype", "constructor", "toJSON"]);
  const reserved = new Set(["const", "for", "of", "if", "true", "false", "null", "return", "function", "class", "new", "this", "var", "let", "await", "async", "delete", "while", "do", "else", "try", "catch", "throw", "import", "export", "default", "in", "instanceof", "void", "typeof", "yield", "switch", "case", "break", "continue", "with", "super", "extends", "static", "get", "set"]);
  for (let at = 0; at < source.length;) {
    const rest = source.slice(at);
    const space = /^[\t\n\r ]+/.exec(rest);
    if (space) { at += space[0].length; continue; }
    const string = /^"(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"/.exec(rest);
    if (string) {
      tokens.push({ kind: "string", value: JSON.parse(string[0]) });
      at += string[0].length;
    } else {
      const id = /^[A-Za-z_$][A-Za-z0-9_$]*/.exec(rest);
      const number = /^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/.exec(rest);
      if (id) { tokens.push({ kind: "id", value: id[0] }); at += id[0].length; }
      else if (number) {
        if (!Number.isFinite(Number(number[0]))) fail();
        tokens.push({ kind: "number", value: number[0] }); at += number[0].length;
      } else if (rest.startsWith("=>")) { tokens.push({ kind: "punct", value: "=>" }); at += 2; }
      else if (".,;:=()[]{}!+".includes(rest[0])) { tokens.push({ kind: "punct", value: rest[0] }); at++; }
      else fail();
    }
    if (tokens.length > 4096) fail();
  }
  let pos = 0;
  const peek = (value) => tokens[pos]?.value === value;
  const take = (value) => {
    const token = tokens[pos++];
    const expectedKind = value === "2" ? "number" : ".,;:=()[]{}!+=>".includes(value) ? "punct" : "id";
    if (!token || token.value !== value || token.kind !== expectedKind) fail();
  };
  const kind = (wanted) => { const token = tokens[pos++]; if (!token || token.kind !== wanted) fail(); return token.value; };
  const name = () => { const value = kind("id"); if (reserved.has(value)) fail(); return value; };
  const binding = () => { const value = name(); if (forbidden.has(value) || ["JSON", "require"].includes(value)) fail(); return value; };
  const property = () => { const value = name(); if (forbidden.has(value)) fail(); return value; };
  const path = (root, stop) => {
    take(root);
    let count = 0;
    let result = "";
    while (peek(".") && tokens[pos + 1]?.value !== stop) {
      take("."); result += "." + property();
      if (++count > 8) fail();
    }
    if (!count) fail();
    return result;
  };
  const value = (depth = 0) => {
    if (depth > 16) fail();
    if (tokens[pos]?.kind === "string" || tokens[pos]?.kind === "number") { pos++; return; }
    if (peek("true") || peek("false") || peek("null")) { pos++; return; }
    if (peek("[")) {
      take("[");
      if (!peek("]")) { do { value(depth + 1); if (!peek(",")) break; take(","); if (peek("]")) fail(); } while (true); }
      take("]"); return;
    }
    if (peek("{")) {
      take("{"); const keys = new Set();
      if (!peek("}")) {
        do {
          const key = tokens[pos]?.kind === "string" ? kind("string") : property();
          if (forbidden.has(key) || keys.has(key)) fail();
          keys.add(key); take(":"); value(depth + 1);
          if (!peek(",")) break; take(","); if (peek("}")) fail();
        } while (true);
      }
      take("}"); return;
    }
    fail();
  };
  const string = (expected) => { const actual = kind("string"); if (actual !== expected) fail(); };
  take("const"); const fs = binding(); take("="); take("require"); take("("); string("node:fs"); take(")"); take(";");
  take("const"); const dest = binding(); if (dest === fs) fail(); take("=");
  const destination = kind("string");
  if (!destination || /[\x00-\x1f\x7f]/.test(destination) || !/\.json$/i.test(destination)) fail();
  take(";");
  take("const"); const doc = binding(); if (doc === fs || doc === dest) fail(); take("=");
  take("JSON"); take("."); take("parse"); take("(");
  take(fs); take("."); take("readFileSync"); take("("); take(dest); take(","); string("utf8"); take(")"); take(")"); take(";");
  let operations = 0;
  while (!(peek(fs) && tokens[pos + 1]?.value === "." && tokens[pos + 2]?.value === "writeFileSync")) {
    if (++operations > 4096) fail();
    if (peek("for")) {
      take("for"); take("("); take("const"); const item = binding();
      if ([fs, dest, doc].includes(item)) fail();
      take("of"); take("[");
      if (!peek("]")) { do { kind("string"); if (!peek(",")) break; take(","); if (peek("]")) fail(); } while (true); }
      take("]"); take(")"); take("if"); take("("); take("!");
      const checked = path(doc, "includes"); take("."); take("includes"); take("("); take(item); take(")"); take(")");
      const pushed = path(doc, "push"); if (checked !== pushed) fail();
      take("."); take("push"); take("("); take(item); take(")"); take(";");
    } else {
      const target = path(doc, "sort");
      if (peek(".") && tokens[pos + 1]?.value === "sort") {
        take("."); take("sort"); take("("); take(")"); take(";"); continue;
      }
      take("=");
      if (peek(doc)) {
        path(doc, "map"); take("."); take("map"); take("(");
        const item = binding(); if ([fs, dest, doc].includes(item)) fail();
        take("=>"); path(item); take(")");
      } else value();
      take(";");
    }
  }
  take(fs); take("."); take("writeFileSync"); take("("); take(dest); take(",");
  take("JSON"); take("."); take("stringify"); take("("); take(doc); take(","); take("null"); take(","); take("2"); take(")");
  take("+"); string("\n"); take(")"); take(";");
  if (pos !== tokens.length) fail();
  process.stdout.write("ALLOW");
} catch { process.exitCode = 1; }
NAVORI_JSON_ANALYZER
  # #1330: closed creation form `fs.writeFileSync("<x>.json", JSON.stringify(<literal>))`.
  # Same contract as above: fixed trusted program, submitted text is data only.
  IFS= read -r -d '' navori_node_write_analyzer <<'NAVORI_NODE_WRITE_ANALYZER' || :
const input = require("node:fs").readFileSync(0, "utf8");
const fail = () => { throw Error("unrecognized JSON writer"); };
try {
  if (Buffer.byteLength(input) > 16384) fail();
  const shell = /^[ \t]*node[ \t]+-e[ \t]+\x27([^\x27]*)\x27[ \t]*$/s.exec(input);
  if (!shell) fail();
  const source = shell[1];
  const tokens = [];
  const forbidden = new Set(["__proto__", "prototype", "constructor", "toJSON"]);
  const reserved = new Set(["const", "true", "false", "null", "require", "JSON", "new", "this", "function", "class", "var", "let", "return", "import", "export", "await", "async", "delete", "typeof", "void", "yield", "in", "of", "if", "for", "while", "do", "else", "try", "catch", "throw", "switch", "case", "default", "break", "continue", "with", "super", "extends", "static", "instanceof"]);
  for (let at = 0; at < source.length;) {
    const rest = source.slice(at);
    const space = /^[\t\n\r ]+/.exec(rest);
    if (space) { at += space[0].length; continue; }
    const string = /^"(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"/.exec(rest);
    if (string) { tokens.push({ kind: "string", value: JSON.parse(string[0]) }); at += string[0].length; }
    else {
      const id = /^[A-Za-z_$][A-Za-z0-9_$]*/.exec(rest);
      const number = /^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/.exec(rest);
      if (id) { tokens.push({ kind: "id", value: id[0] }); at += id[0].length; }
      else if (number) {
        if (!Number.isFinite(Number(number[0]))) fail();
        tokens.push({ kind: "number", value: number[0] }); at += number[0].length;
      } else if (".,;:=()[]{}+".includes(rest[0])) { tokens.push({ kind: "punct", value: rest[0] }); at++; }
      else fail();
    }
    if (tokens.length > 4096) fail();
  }
  let pos = 0;
  const peek = (value) => tokens[pos]?.value === value && tokens[pos].kind !== "string";
  const take = (value) => { const t = tokens[pos++]; if (!t || t.kind === "string" || t.value !== value) fail(); };
  const kind = (wanted) => { const t = tokens[pos++]; if (!t || t.kind !== wanted) fail(); return t.value; };
  const name = () => { const v = kind("id"); if (reserved.has(v) || forbidden.has(v)) fail(); return v; };
  const value = (depth = 0) => {
    if (depth > 16) fail();
    if (tokens[pos]?.kind === "string" || tokens[pos]?.kind === "number") { pos++; return; }
    if (peek("true") || peek("false") || peek("null")) { pos++; return; }
    if (peek("[")) {
      take("[");
      if (!peek("]")) { do { value(depth + 1); if (!peek(",")) break; take(","); if (peek("]")) fail(); } while (true); }
      take("]"); return;
    }
    if (peek("{")) {
      take("{"); const keys = new Set();
      if (!peek("}")) {
        do {
          const key = tokens[pos]?.kind === "string" ? kind("string") : kind("id");
          if (forbidden.has(key) || keys.has(key)) fail();
          keys.add(key); take(":"); value(depth + 1);
          if (!peek(",")) break; take(","); if (peek("}")) fail();
        } while (true);
      }
      take("}"); return;
    }
    fail();
  };
  const requireFs = () => { take("require"); take("("); const m = kind("string"); if (m !== "fs" && m !== "node:fs") fail(); take(")"); };
  const strings = new Map();
  const values = new Set();
  let fsName = null;
  while (peek("const")) {
    take("const"); const id = name();
    if (id === fsName || strings.has(id) || values.has(id)) fail();
    take("=");
    if (!fsName && peek("require")) { requireFs(); fsName = id; }
    else if (tokens[pos]?.kind === "string") { strings.set(id, kind("string")); }
    else { value(); values.add(id); }
    take(";");
  }
  if (fsName) { take(fsName); } else requireFs();
  take("."); take("writeFileSync"); take("(");
  let destination;
  if (tokens[pos]?.kind === "string") destination = kind("string");
  else {
    const id = kind("id");
    if (!strings.has(id)) fail();
    destination = strings.get(id);
  }
  if (!destination || /[\x00-\x1f\x7f]/.test(destination) || !/\.json$/i.test(destination)) fail();
  take(",");
  take("JSON"); take("."); take("stringify"); take("(");
  if (tokens[pos]?.kind === "id" && !peek("true") && !peek("false") && !peek("null")) { if (!values.has(kind("id"))) fail(); }
  else value();
  if (peek(",")) { take(","); take("null"); take(","); kind("number"); }
  take(")");
  if (peek("+")) { take("+"); if (kind("string") !== "\n") fail(); }
  take(")"); if (peek(";")) take(";");
  if (pos !== tokens.length) fail();
  process.stdout.write("ALLOW");
} catch { process.exitCode = 1; }
NAVORI_NODE_WRITE_ANALYZER
  if command -v node >/dev/null 2>&1; then
    if navori_json_result=$(printf '%s' "$cmd" | node -e "$navori_json_analyzer" 2>/dev/null) && [ "$navori_json_result" = "ALLOW" ]; then
      exit 0
    fi
    if navori_json_result=$(printf '%s' "$cmd" | node -e "$navori_node_write_analyzer" 2>/dev/null) && [ "$navori_json_result" = "ALLOW" ]; then
      exit 0
    fi
  fi
  # #1330: ONE generic Python destination analyzer (replaces the former rigid
  # templates). A Markdown literal that is only DATA (e.g. a filesTouched list in
  # a JSON handoff) is not a write destination. Fixed trusted program built on
  # `ast`; submitted code is parsed, never run. Allows only a closed vocabulary
  # (json/re/pathlib/subprocess-for-read-only-git imports, known builtins and
  # methods) where every write destination is a literal non-Markdown path. Any
  # unknown callable, dynamic destination, syntax error, byte/AST cap, missing
  # python3 or malformed output keeps the exit-2 block. Not a sandbox: it assumes
  # trusted Python, stdlib, Git and filesystem (symlinks are not resolved).
  IFS= read -r -d '' navori_python_dest_analyzer <<'NAVORI_PYTHON_DEST_ANALYZER' || :
import ast
import posixpath
import re
import sys

ALLOWED_MODULES = {"json", "re", "subprocess", "pathlib", "sys", "os"}
PATH_CLASSES = {"Path", "PurePath"}
BUILTIN_CALLS = {"open", "print", "str", "int", "float", "bool", "len", "sorted", "list", "dict", "set",
                 "tuple", "range", "enumerate", "zip", "min", "max", "sum", "any", "all", "repr",
                 "reversed"}
MODULE_CALLS = {
    "json": {"dump", "dumps", "load", "loads"},
    "re": {"sub", "subn", "match", "search", "findall", "fullmatch", "split", "escape"},
    "subprocess": {"check_output", "run"},
    "pathlib": PATH_CLASSES,
    "sys": {"exit"},
    "os": {"getcwd"},
}
# `os` is reachable ONLY as `os.path.<read-only call>(...)` or `os.getcwd()`: rename, replace, system,
# popen, remove and every other mutator are absent here, so they fail like any unknown callable.
OS_PATH_CALLS = {"join", "exists", "isfile", "isdir", "basename", "dirname", "splitext", "normpath", "abspath"}
EXCEPTIONS = {"Exception", "OSError", "ValueError", "KeyError", "IndexError", "FileNotFoundError",
              "AssertionError"}
METHODS = {"replace", "strip", "lstrip", "rstrip", "split", "rsplit", "join", "lower", "upper", "startswith",
           "endswith", "format", "encode", "decode", "splitlines", "removeprefix", "removesuffix", "count",
           "find", "title", "append", "extend", "sort", "get", "items", "keys", "values", "update", "pop",
           "setdefault", "insert", "index", "group", "groups", "span", "read_text", "read_bytes",
           "write_text", "write_bytes", "exists", "is_file", "is_dir", "mkdir", "touch", "open",
           "write", "writelines", "read", "readline", "readlines", "close", "flush"}
DENIED_NODES = (ast.AsyncFunctionDef, ast.ClassDef, ast.Lambda, ast.Global, ast.Nonlocal,
                ast.Await, ast.Yield, ast.YieldFrom, ast.NamedExpr, ast.Delete)
GUARDED_ATTRS = {"write_text", "write_bytes", "touch", "mkdir", "open", "replace"}
GIT_READ = {"rev-parse", "diff", "status", "log"}
GIT_UNSAFE = ("output", "exec", "ext-diff", "textconv")

def fail():
    raise ValueError("unrecognized write")

def read_source(command):
    heredoc = re.match(r"[ \t]*python3[ \t]+(?:-[ \t]+)?<<(['\"])([A-Za-z_][A-Za-z_0-9]*)\1[ \t]*\n", command)
    if heredoc:
        lines = command[heredoc.end():].split("\n")
        # The shell closes at the FIRST exact delimiter line; anything after it is shell, not data.
        close = lines.index(heredoc.group(2))
        if lines[close + 1:] not in ([], [""]):
            fail()
        return "\n".join(lines[:close])
    invocation = re.fullmatch(r"[ \t]*python3[ \t]+-c[ \t]+(?:'([^']*)'|\"([^\"\\$`]*)\")[ \t]*", command, re.S)
    if invocation is None:
        fail()
    return invocation.group(1) if invocation.group(1) is not None else invocation.group(2)

def main():
    raw = sys.stdin.buffer.read(16385)
    if len(raw) > 16384:
        fail()
    tree = ast.parse(read_source(raw.decode("utf-8", errors="strict")), mode="exec")
    nodes = list(ast.walk(tree))
    if len(nodes) > 4096:
        fail()
    parents = {}
    for node in nodes:
        for child in ast.iter_child_nodes(node):
            parents[child] = node

    def depth(node):
        below = max((depth(child) for child in ast.iter_child_nodes(node)), default=0)
        return below + (1 if isinstance(node, (ast.List, ast.Dict, ast.Tuple, ast.Set)) else 0)

    if depth(tree) > 16:
        fail()

    def is_func_of(node):
        owner = parents.get(node)
        return isinstance(owner, ast.Call) and owner.func is node

    path_names = set()
    modules = {}
    functions = set()
    params = set()
    for node in nodes:
        if isinstance(node, DENIED_NODES):
            fail()
        if isinstance(node, ast.FunctionDef):
            # Plain module-level `def f(a, b):` only: no decorators, defaults, annotations, *args or
            # **kwargs. A parameter is never a resolvable destination (see `resolve`).
            spec = node.args
            if (not isinstance(parents.get(node), ast.Module) or node.decorator_list or node.returns
                    or spec.posonlyargs or spec.vararg or spec.kwarg or spec.kwonlyargs or spec.defaults
                    or spec.kw_defaults or any(arg.annotation for arg in spec.args)):
                fail()
            if node.name in functions or node.name.startswith("__"):
                fail()
            functions.add(node.name)
            for arg in spec.args:
                if arg.arg in params or arg.arg in functions or arg.arg.startswith("__"):
                    fail()
                params.add(arg.arg)
        if isinstance(node, ast.ExceptHandler):
            if node.name is not None or not (node.type is None or (
                    isinstance(node.type, ast.Name) and node.type.id in EXCEPTIONS)):
                fail()
        if isinstance(node, ast.Import):
            for alias in node.names:
                if alias.name not in ALLOWED_MODULES or alias.asname:
                    fail()
                modules[alias.name] = alias.name
        elif isinstance(node, ast.ImportFrom):
            if node.module != "pathlib" or node.level != 0:
                fail()
            for alias in node.names:
                if alias.name not in PATH_CLASSES or alias.asname:
                    fail()
                path_names.add(alias.name)
    stored = {}
    values = {}
    for node in nodes:
        if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Store):
            stored[node.id] = stored.get(node.id, 0) + 1
            owner = parents.get(node)
            if (isinstance(owner, ast.Assign) and len(owner.targets) == 1 and owner.targets[0] is node
                    and isinstance(parents.get(owner), ast.Module)):
                values[node.id] = owner.value
    reserved = path_names | set(modules) | BUILTIN_CALLS | EXCEPTIONS
    # A parameter or function name that is also assigned, imported or builtin would let `resolve` read
    # the wrong binding; refuse the program instead of modelling scopes.
    if (functions & params or any(name in stored for name in reserved | functions | params)
            or (functions | params) & reserved):
        fail()
    for node in nodes:
        if isinstance(node, ast.Name):
            if node.id.startswith("__") and node.id.endswith("__"):
                fail()
            if isinstance(node.ctx, ast.Load):
                if node.id in path_names or node.id in BUILTIN_CALLS:
                    if not is_func_of(node) and not (isinstance(parents.get(node), ast.Attribute)
                                                     and node.id in path_names):
                        fail()
                elif node.id in modules:
                    owner = parents.get(node)
                    if node.id == "os" and isinstance(owner, ast.Attribute) and owner.attr == "path":
                        outer = parents.get(owner)
                        if not (isinstance(outer, ast.Attribute) and outer.value is owner and is_func_of(outer)):
                            fail()
                    elif not (isinstance(owner, ast.Attribute) and owner.value is node and is_func_of(owner)):
                        fail()
                elif node.id in functions:
                    if not is_func_of(node):
                        fail()
                elif node.id in EXCEPTIONS:
                    owner = parents.get(node)
                    if not (isinstance(owner, ast.ExceptHandler) and owner.type is node):
                        fail()
                elif node.id not in stored and node.id not in params:
                    fail()
        elif isinstance(node, ast.Attribute):
            if node.attr.startswith("__"):
                fail()
            if node.attr in GUARDED_ATTRS and not is_func_of(node):
                fail()
        elif isinstance(node, ast.Call):
            func = node.func
            if isinstance(func, ast.Name):
                if func.id not in BUILTIN_CALLS and func.id not in path_names and func.id not in functions:
                    fail()
            elif isinstance(func, ast.Attribute):
                base = func.value
                if isinstance(base, ast.Name) and base.id in modules:
                    if func.attr not in MODULE_CALLS[base.id]:
                        fail()
                elif (isinstance(base, ast.Attribute) and base.attr == "path" and isinstance(base.value, ast.Name)
                        and base.value.id == "os" and "os" in modules):
                    if func.attr not in OS_PATH_CALLS:
                        fail()
                elif isinstance(base, ast.Name) and base.id in path_names:
                    if func.attr not in ("cwd", "home") or node.args or node.keywords:
                        fail()
                elif func.attr not in METHODS:
                    fail()
                elif func.attr == "replace" and len(node.args) + len(node.keywords) != 2:
                    fail()
            else:
                fail()

    def is_ctor(func):
        if isinstance(func, ast.Name):
            return func.id in path_names
        return (isinstance(func, ast.Attribute) and isinstance(func.value, ast.Name)
                and func.value.id == "pathlib" and "pathlib" in modules and func.attr in PATH_CLASSES)

    def resolve(node, seen=()):
        """Return the literal path or string an expression denotes, or fail."""
        if len(seen) > 16:
            fail()
        if isinstance(node, ast.Constant) and type(node.value) is str:
            return node.value
        if isinstance(node, ast.Name):
            if node.id in seen or stored.get(node.id) != 1 or node.id not in values:
                fail()
            return resolve(values[node.id], seen + (node.id,))
        if isinstance(node, ast.Call):
            if is_ctor(node.func):
                if node.keywords:
                    fail()
                parts = [resolve(arg, seen) for arg in node.args]
                return posixpath.join(*parts) if parts else "."
            if (isinstance(node.func, ast.Attribute) and node.func.attr in ("cwd", "home")
                    and isinstance(node.func.value, ast.Name) and node.func.value.id in path_names and not node.args and not node.keywords):
                return "."
            fail()
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Div):
            return posixpath.join(resolve(node.left, seen), resolve(node.right, seen))
        fail()

    def check(destination):
        parts = destination.split("/")
        if not destination or ".." in parts or re.search(r"[\x00-\x1f\x7f]", destination):
            fail()
        parts = [part for part in parts if part not in ("", ".")]
        if not parts or parts[-1].lower().endswith((".md", ".mdx")):
            fail()

    def mode_writes(call, position):
        mode = call.args[position] if len(call.args) > position else next(
            (k.value for k in call.keywords if k.arg == "mode"), None)
        if mode is None:
            return False
        if not (isinstance(mode, ast.Constant) and type(mode.value) is str):
            fail()
        return any(char in mode.value for char in "wax+")

    def check_git(call):
        if len(call.args) != 1 or not isinstance(call.args[0], ast.List):
            fail()
        argv = call.args[0].elts
        if not all(isinstance(item, ast.Constant) and type(item.value) is str for item in argv):
            fail()
        items = [item.value for item in argv]
        if items == ["git", "branch", "--show-current"]:
            pass
        elif len(items) >= 2 and items[0] == "git" and items[1] in GIT_READ:
            for item in items[2:]:
                lowered = item.lower()
                if item == "-c" or item.startswith("-C") or any(word in lowered for word in GIT_UNSAFE):
                    fail()
        else:
            fail()
        for keyword in call.keywords:
            allowed_flag = (keyword.arg in ("text", "check", "capture_output")
                            and isinstance(keyword.value, ast.Constant) and type(keyword.value.value) is bool)
            allowed_encoding = (keyword.arg == "encoding" and isinstance(keyword.value, ast.Constant)
                                and keyword.value.value == "utf-8")
            if not (allowed_flag or allowed_encoding):
                fail()

    for node in nodes:
        if not isinstance(node, ast.Call):
            continue
        func = node.func
        if isinstance(func, ast.Name) and func.id == "open":
            if any(k.arg in ("opener", None) for k in node.keywords):
                fail()
            if mode_writes(node, 1):
                target = node.args[0] if node.args else next(
                    (k.value for k in node.keywords if k.arg == "file"), None)
                if target is None:
                    fail()
                check(resolve(target))
        elif isinstance(func, ast.Attribute):
            base = func.value
            if isinstance(base, ast.Name) and base.id == "subprocess":
                check_git(node)
            elif func.attr in ("write_text", "write_bytes", "touch", "mkdir"):
                check(resolve(base))
            elif func.attr == "open" and mode_writes(node, 0):
                check(resolve(base))
    sys.stdout.write("ALLOW")

try:
    main()
except Exception:
    sys.exit(1)
NAVORI_PYTHON_DEST_ANALYZER
  if command -v python3 >/dev/null 2>&1; then
    if navori_python_result=$(printf '%s' "$cmd" | python3 -I -S -c "$navori_python_dest_analyzer" 2>/dev/null) && [ "$navori_python_result" = "ALLOW" ]; then
      exit 0
    fi
  fi
  block "intérprete con operación de escritura y ruta .md/.mdx"
fi

exit 0
# navori:managed end id="implementer-no-markdown-base"
