#!/usr/bin/env bash
#
# PreToolUse(Edit|Write|NotebookEdit) guard, CLAUDE CODE ONLY (spec 0076 R7). The main session
# may not edit a file under `project.criticalPaths`: that work goes through the `implementer`
# with a workplan, and the `reviewer` signs a receipt. Blocks with `exit 2` + stderr, the channel
# `guard-destructive` uses, evaluated BEFORE permission rules.
#
# WHO IT APPLIES TO. `agent_id` — a top-level payload field Claude Code adds only when the hook
# fires inside a subagent. Present and non-empty -> a subagent, never blocked (its own gates
# apply). Absent -> the main session.
#
# WHAT IT CHECKS. The target (`tool_input.file_path`, or `notebook_path`) is made repo-relative
# (an absolute path outside the repo passes) and matched against the globs of
# `project.criticalPaths` in `<repo>/navori.config.json` with the SAME semantics as
# `matchesCriticalPaths`: `/`-separated segments, `*` inside a segment, a `**` segment spans zero
# or more segments. Registered only when `project.criticalPaths` is non-empty.
#
# FAIL-OPEN. No config, an empty or unreadable `criticalPaths`, no resolvable path or repo, a
# path outside the repo: exit 0 with the reason in the audit log. Best-effort against inertia,
# not a sandbox: it reads the config with `sed` (a glob that contains `]` or `"` is not seen).
# Bash writes to a critical path are out of reach (no path in a command text is trustworthy).
# Blocking classification (#1117): an edit of a critical path by the main session is hard (the
# route is named in the message: the implementer with a workplan); every other outcome allows.
set -euo pipefail

nv_payload_fields="agent_id cwd permission_mode tool_input.command tool_input.file_path tool_input.notebook_path tool_name"
# navori:include extract-cmd

navori_audit_name="critical-paths-guard"
navori_audit_phase="PreToolUse"
# Fallback no-ops, overwritten by the real definitions the includes bring in.
# FAIL-OPEN: an undefined function under `set -e` would be exit 127.
navori_audit_begin() { :; }
navori_audit_log() { :; }
# navori:include audit-repo
# navori:include audit-log
navori_audit_begin

navori_audit_verdict="allow"
navori_audit_reason=""
navori_audit_on_exit() {
  navori_audit_log "$navori_audit_verdict" "$navori_audit_reason" || true
  return 0
}
trap navori_audit_on_exit EXIT

# THE CHEAP GATE: a payload with neither a file nor a notebook path has nothing to check.
case "$payload" in
  *'"file_path"'* | *'"notebook_path"'*) ;;
  *)
    navori_audit_verdict="skip"
    navori_audit_reason="sin ruta de archivo"
    exit 0
    ;;
esac

# Column 0 on purpose: hook-matcher-wiring reads this line to derive the tools this hook accepts.
payload_fields cpg_agent=agent_id cpg_cwd=cwd cpg_file=tool_input.file_path cpg_notebook=tool_input.notebook_path

if [ -n "$cpg_agent" ]; then
  navori_audit_verdict="skip"
  navori_audit_reason="subagente (agent_id)"
  exit 0
fi

cpg_target=${cpg_file:-$cpg_notebook}
if [ -z "$cpg_target" ]; then
  navori_audit_verdict="skip"
  navori_audit_reason="ruta ilegible"
  exit 0
fi

# Repo root of the session: the git toplevel of the payload cwd, else the project dir.
cpg_cwd=${cpg_cwd:-${CLAUDE_PROJECT_DIR:-$PWD}}
cpg_root=$(git -C "$cpg_cwd" rev-parse --show-toplevel 2>/dev/null) || cpg_root=${CLAUDE_PROJECT_DIR:-$cpg_cwd}

# cpg_segments <path> — lexically normalized, `/`-separated segments into `cpg_out`.
cpg_segments() {
  local part
  local -a raw=()
  cpg_out=()
  IFS=/ read -r -a raw <<<"$1"
  for part in ${raw[@]+"${raw[@]}"}; do
    case "$part" in
      "" | .) ;;
      ..) [ "${#cpg_out[@]}" -eq 0 ] || unset 'cpg_out[${#cpg_out[@]}-1]' ;;
      *) cpg_out+=("$part") ;;
    esac
  done
}

# cpg_phys <abs-path> — the path with its deepest existing directory resolved physically
# (`cd -P`), so a symlinked project path compares against the physical repo root. The
# not-yet-existing tail stays as written. Unresolvable: unchanged. Not covered (fail-open):
# case-variant spellings, linked-worktree targets, configs other than $root/navori.config.json.
cpg_phys() {
  local p=$1 tail="" d
  while [ -n "$p" ] && [ ! -d "$p" ]; do
    tail="/${p##*/}$tail"
    p=${p%/*}
  done
  [ -n "$p" ] || p=/
  d=$(cd -P "$p" 2>/dev/null && pwd -P) || { printf '%s' "$1"; return 0; }
  printf '%s%s' "${d%/}" "$tail"
}

# A relative target is relative to the payload cwd.
case "$cpg_target" in
  /*) cpg_abs=$cpg_target ;;
  *) cpg_abs="$cpg_cwd/$cpg_target" ;;
esac
cpg_abs=$(cpg_phys "$cpg_abs")
cpg_root=$(cpg_phys "$cpg_root")
cpg_segments "$cpg_root"
cpg_root_n=(${cpg_out[@]+"${cpg_out[@]}"})
cpg_segments "$cpg_abs"
cpg_abs_n=(${cpg_out[@]+"${cpg_out[@]}"})

cpg_inside=1
cpg_i=0
while [ "$cpg_i" -lt "${#cpg_root_n[@]}" ]; do
  if [ "${cpg_abs_n[$cpg_i]-}" != "${cpg_root_n[$cpg_i]}" ]; then
    cpg_inside=0
    break
  fi
  cpg_i=$((cpg_i + 1))
done
if [ "$cpg_inside" -eq 0 ] || [ "${#cpg_abs_n[@]}" -le "${#cpg_root_n[@]}" ]; then
  navori_audit_verdict="skip"
  navori_audit_reason="ruta fuera del repo"
  exit 0
fi
cpg_path=("${cpg_abs_n[@]:${#cpg_root_n[@]}}")

# The globs of `project.criticalPaths`, one per line; empty on any doubt.
cpg_globs() {
  [ -r "$1" ] || return 0
  tr -d '\n\r' <"$1" \
    | sed -n 's/.*"criticalPaths"[[:space:]]*:[[:space:]]*\[\([^]]*\)\].*/\1/p' \
    | { grep -o '"[^"]*"' || true; } \
    | sed 's/^"//; s/"$//'
}
cpg_list=$(cpg_globs "$cpg_root/navori.config.json" || true)
if [ -z "$cpg_list" ]; then
  navori_audit_verdict="skip"
  navori_audit_reason="sin project.criticalPaths"
  exit 0
fi

# cpg_seg <segment> <pattern> — `*` is the only wildcard inside a segment.
cpg_seg() {
  local s=$1 p=$2
  case "$p" in
    *'*'*) ;;
    *)
      [ "$s" = "$p" ]
      return
      ;;
  esac
  p=${p//\\/\\\\}
  p=${p//\?/\\?}
  p=${p//\[/\\[}
  # shellcheck disable=SC2254
  case "$s" in $p) return 0 ;; *) return 1 ;; esac
}

# cpg_walk <path index> <pattern index> over `cpg_path` and `cpg_pat`.
cpg_walk() {
  local i=$1 j=$2 k
  if [ "$j" -ge "${#cpg_pat[@]}" ]; then
    [ "$i" -ge "${#cpg_path[@]}" ]
    return
  fi
  if [ "${cpg_pat[$j]}" = "**" ]; then
    k=$i
    while [ "$k" -le "${#cpg_path[@]}" ]; do
      if cpg_walk "$k" $((j + 1)); then return 0; fi
      k=$((k + 1))
    done
    return 1
  fi
  [ "$i" -lt "${#cpg_path[@]}" ] || return 1
  cpg_seg "${cpg_path[$i]}" "${cpg_pat[$j]}" || return 1
  cpg_walk $((i + 1)) $((j + 1))
}

while IFS= read -r cpg_glob; do
  [ -n "$cpg_glob" ] || continue
  IFS=/ read -r -a cpg_pat <<<"$cpg_glob"
  if cpg_walk 0 0; then
    navori_audit_verdict="block"
    navori_audit_reason="critical-area"
    printf '%s\n' "[navori] BLOCKED by critical-paths-guard: critical area ($cpg_glob): dispatch the implementer with a workplan; the reviewer signs a receipt" >&2
    exit 2
  fi
done <<<"$cpg_list"

navori_audit_verdict="skip"
navori_audit_reason="fuera de las rutas críticas"
exit 0
