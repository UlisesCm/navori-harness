# Shared PII-egress core (#1445) — inlined into `guard-destructive` (its Bash lane) and
# `pii-egress-guard` (WebFetch/WebSearch) at render time (see the include directive in the
# source scripts + lib/render/hook-includes.ts). DO NOT copy this body back into a hook by
# hand: two hand-synced copies of a matcher are how scanners drift (#225/#261).
#
# The mechanical half of "never send the user's personal data to an external service". An
# agent once put the user's git email in the `User-Agent` of a `curl` to a third-party API,
# because the prose rule did not exist yet and a contact address "looked polite".
#
# IDENTIFIERS. `git config user.email` and the comma-separated env var `NAVORI_PERSONAL_IDS`
# (entries shorter than 4 characters are ignored; one longer than 1024 characters, after
# trimming, is "could not verify" so bash 3.2's cubic `${//}` stays bounded). No identifier resolvable → no verdict.
# Matching is a case-insensitive literal (`grep -iF`) of each identifier plus its URL-encoded
# forms (`@`→`%40`, `+`→`%2B`, space→`%20`/`+`).
#
# EXTERNAL = any host that is not `localhost`, `*.localhost`, `127/8`, `::1`, `0.0.0.0`,
# `10/8`, `172.16/12` or `192.168/16`. Mixed hosts → external. `169.254/16` is external.
#
# NEVER ECHOES. Neither stderr nor the audit log carries the identifier or the command: the
# message names the rule and the SOURCE (git user.email / NAVORI_PERSONAL_IDS) and the audit
# reason is the fixed code `pii-egress`. The caller's own `block()` is NOT used for this
# reason: `guard-destructive`'s prints the command.
#
# FAILURE CONTRACT (owned by the callers, executed through `navori_pii_finish`): the check
# runs in a subshell; before the caller's network gate matches, any error ALLOWS; after it
# matches, a status other than the explicit codes below DENIES ("could not verify").
#
# Requires, from the caller: the `navori_audit_verdict`/`navori_audit_reason` variables the
# audit trap reads. Blocking classification (#1117):
#   - an identifier in a request to an external host: hard — personal data leaving the machine
#     cannot be recalled; the message names the rule and the source, and the route is a generic identifier.
#   - a check that could not complete after the gate matched: hard — fail closed, nothing was verified.
_pii_nl=$'\n'
# `é` as two bytes: `${#_pii_mb}` is 1 in a multibyte locale and 2 in C.
_pii_mb=$'\303\251'
# Byte classes for `_pii_utf8` (bracket ranges are byte order under `LC_ALL=C`).
_pii_hi=$'[\x80-\xff]'
_pii_ascii=$'[!\x80-\xff]'
_pii_c=$'[\x80-\xbf]'

# 0 when line $1 is valid UTF-8 (what Rust's `str::from_utf8` accepts) and at most 4098 bytes
# (2 + 4 × 1024: no line longer holds fewer than the 1024-character cap, valid or not); 1
# otherwise. No fork, linear: a 4-byte window per sequence, never a suffix cut (those are
# quadratic in bash). A function, so `local LC_ALL=C` makes `${#}` and `${:}` count bytes.
_pii_utf8() {
  local LC_ALL=C
  local _s="$1" _n=${#1} _i=0 _w
  [ "$_n" -le 4098 ] || return 1
  case "$_s" in *$_pii_hi*) ;; *) return 0 ;; esac
  while [ "$_i" -lt "$_n" ]; do
    _w=${_s:_i:4}
    case "$_w" in
      $_pii_ascii*) _i=$((_i + 1)) ;;
      [$'\xc2'-$'\xdf']$_pii_c*) _i=$((_i + 2)) ;;
      $'\xe0'[$'\xa0'-$'\xbf']$_pii_c*) _i=$((_i + 3)) ;;
      [$'\xe1'-$'\xec'$'\xee'$'\xef']$_pii_c$_pii_c*) _i=$((_i + 3)) ;;
      $'\xed'[$'\x80'-$'\x9f']$_pii_c*) _i=$((_i + 3)) ;;
      $'\xf0'[$'\x90'-$'\xbf']$_pii_c$_pii_c*) _i=$((_i + 4)) ;;
      [$'\xf1'-$'\xf3']$_pii_c$_pii_c$_pii_c*) _i=$((_i + 4)) ;;
      $'\xf4'[$'\x80'-$'\x8f']$_pii_c$_pii_c*) _i=$((_i + 4)) ;;
      *) return 1 ;;
    esac
  done
}

# 1 when the text holds identifier $1, 0 otherwise; a grep error leaves the
# subshell (exit 1 → "could not verify").
_pii_has() {
  local _rc=0
  grep -qiF -e "$1" <<<"$2" >/dev/null 2>&1 || _rc=$?
  [ "$_rc" -le 1 ] || exit 1
  [ "$_rc" -eq 0 ]
}

# Does the text carry identifier $1 in any of its forms?
_pii_hits() {
  local _id="$1" _t="$2" _enc
  _pii_has "$_id" "$_t" && return 0
  _enc="${_id//@/%40}"
  _enc="${_enc//+/%2B}"
  _enc="${_enc// /%20}"
  _pii_has "$_enc" "$_t" && return 0
  _enc="${_id// /+}"
  _pii_has "$_enc" "$_t" && return 0
  return 1
}

# Is host[:port] $1 local? (0 = local)
_pii_local() {
  local _h="$1" _hn
  # Authority only: cut the path/query first, so an `@` in a query is not userinfo.
  _h="${_h%%/*}"
  _h="${_h%%\?*}"
  _h="${_h%%#*}"
  _h="${_h##*@}"
  case "$_h" in
    "" | '[::1]' | '[::1]':*) return 0 ;;
  esac
  _hn="${_h%%:*}"
  case "$_hn" in
    localhost | *.localhost | 0.0.0.0) return 0 ;;
    *[!0-9.]*) return 1 ;;
  esac
  case "$_hn" in
    127.* | 10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) return 0 ;;
  esac
  return 1
}

# Subshell body, last step: resolve the identifiers (at most one fork, only for an external
# request) and look for them in text $1. Exit 0 no hit · 41 hit on git user.email · 42 hit on
# NAVORI_PERSONAL_IDS.
navori_pii_verdict() {
  local _texts="$1" _ids="" _email _v _line _src _l=()
  _email=$(git config user.email 2>/dev/null || true)
  [ "${#_email}" -lt 4 ] || _l+=("g:${_email}")
  if [ -n "${NAVORI_PERSONAL_IDS:-}" ]; then
    # Byte-wise split (`LC_ALL=C` on `tr` and on `read`): BSD `tr` stops at an invalid byte in a
    # UTF-8 locale, and Bash 5.2's `read` swallows the newline after an incomplete sequence
    # (#1699). Lines go to an array, joined once: appending to a string is quadratic.
    while LC_ALL=C IFS= read -r _v; do
      _v="${_v#"${_v%%[![:space:]]*}"}"
      _v="${_v%"${_v##*[![:space:]]}"}"
      [ "${#_v}" -lt 4 ] || _l+=("e:${_v}")
    done <<<"$(printf '%s' "$NAVORI_PERSONAL_IDS" | LC_ALL=C tr ',' '\n')"
  fi
  [ "${#_l[@]}" -gt 0 ] || exit 0
  _ids=$(printf '%s\n' "${_l[@]}")
  # Multibyte locale: a line over the byte cap, or one that is not valid UTF-8, is "could not
  # verify" before anything is matched or cut (native: `pii_egress::verdict`, same order).
  if [ "${#_pii_mb}" -eq 1 ]; then
    while LC_ALL=C IFS= read -r _line; do
      _pii_utf8 "$_line" || exit 1
    done <<<"$_ids"
  fi
  while LC_ALL=C IFS= read -r _line; do
    [ -n "$_line" ] || continue
    _src="${_line%%:*}"
    _v="${_line#*:}"
    # Longer than the cap: could not verify (bash 3.2's `${//}` is cubic in the length).
    [ "${#_v}" -le 1024 ] || exit 1
    if _pii_hits "$_v" "$_texts"; then
      if [ "$_src" = g ]; then exit 41; fi
      exit 42
    fi
  done <<<"$_ids"
  exit 0
}

# Turn the subshell status $1 into the verdict: 0 returns (allow), anything else denies with
# `exit 2`. Only ASSIGNMENTS before the exit: the caller's trap records the verdict.
navori_pii_finish() {
  local _why
  case "$1" in
    0) return 0 ;;
    41) _why="a request to an external host carries a personal identifier (source: the configured user email)." ;;
    42) _why="a request to an external host carries a personal identifier (source: NAVORI_PERSONAL_IDS)." ;;
    *) _why="could not verify that this network request is free of personal identifiers; split it, or ask the user to run it." ;;
  esac
  echo "[navori] BLOCKED by pii-egress-guard: ${_why}" >&2
  echo "[navori] Rule: never send the user's personal data to external services. Use a generic identifier instead, e.g. \"User-Agent: navori-agent/1.0\" or example@example.com." >&2
  navori_audit_verdict="block"
  navori_audit_reason="pii-egress"
  exit 2
}
