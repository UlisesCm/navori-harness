# Shared Bash-outcome helpers (spec 0039 R6/R7, carry-over 0038 D1) — inlined at
# render time. Defines functions only: nothing runs on include, so a hook that
# carries this partial pays parse time and no process.
#
# Depends on `payload`/`payload_field` (`extract-cmd`) and `nv_project_dir` /
# `nv_progress_dir` (`hook-input`); include both in the same script.
#
# THE EVIDENCE LANE. The host runs a criterion's `command` in its own Bash tool;
# `PostToolUse` fires only on success, so this lane's very firing is the success
# signal. It appends ONE line per matching criterion (pending or cumplido) to
# `<state dir>/workplan_<feature>.evidence.jsonl`, which `plan update` compares
# against the criterion and the current tree (`lib/plan/evidence.ts`). It never
# runs the criterion's command and never writes anything but that line.
# Claude failure events use the same writer only with a recognized structured
# comparison; they never enter the legacy success path.
#
# FAIL-OPEN, NO PARTIAL LINE. Every path returns 0. The line is built entirely in
# memory and written by a single `printf >>` as the LAST step, so a kill at any
# earlier point (the tree fingerprint is the slow part) leaves no line at all and
# `plan update` rejects with "no run recorded".
#
# FAST PATH, BUILTINS ONLY. `acceptance-index` (rewritten by the CLI) holds
# `<command JSON-escaped>\t<feature>\t<A<n>>\t<state dir>` per
# criterion. The command is matched as the EXACT JSON string value of
# `"command"` in the raw payload — no decoding, no normalization, no process.
# A `tool_response` cannot forge a match: inside it every quote is `\"`.

# Git with the repo-controlled code paths neutralized (invariant 9): fsmonitor is
# a command git runs on index refresh, hooksPath redirects hooks. Same flags as
# `GIT_HARDENING` in `lib/plan/evidence.ts`.
navori_git() {
  git -c core.fsmonitor=false -c core.hooksPath=/dev/null "$@"
}

# Content hash of the whole working tree — the SAME procedure as
# `fingerprintTree` in `lib/plan/evidence.ts`, which `plan update` re-runs to
# compare (change one, change both): no `git add` (filters/fsmonitor), blobs by
# `hash-object --no-filters`, a per-call scratch index (deleted on exit), `write-tree`. Prints the tree hash
# or returns 1. Exec bit is `[ -x ]` where the TypeScript side tests
# `mode & 0o111`; they differ only for a file executable by group/other but not
# by its owner, which then fails safe (plan update asks for a rerun).
navori_tree_fingerprint() {
  (
    cd "$1" 2>/dev/null || exit 1
    local stage=${2:-}
    if [ -n "$stage" ]; then
      case "$stage" in /* | *[[:cntrl:]]* | *\\* | */../* | ../* | */.. | */./* | ./*) exit 1 ;; esac
      local physical
      physical=$(cd "$stage" 2>/dev/null && pwd -P) || exit 1
      [ "$physical" = "$(pwd -P)/$stage" ] || exit 1
      [ -f "$stage/state.json" ] && [ ! -L "$stage/state.json" ] || exit 1
      [ ! -L "$stage/STATUS.md" ] || exit 1
    fi
    work=$(mktemp -d "${TMPDIR:-/tmp}/navori-fp.XXXXXX" 2>/dev/null) || exit 1
    scratch=
    trap 'rm -f "$work"/list "$work"/files "$work"/links "$work"/paths "$work"/shas; rmdir "$work" 2>/dev/null; [ -z "$scratch" ] || rm -f "$scratch"' EXIT
    # One scratch index per call, named after the work dir's unique mktemp suffix
    # and removed by the trap (never `<scratch>.lock`, which is git's own).
    scratch=$(navori_git rev-parse --path-format=absolute --git-path "navori-fp-index-${work##*.}" 2>/dev/null) || exit 1
    [ -n "$scratch" ] || exit 1
    local exclusions=()
    [ -z "$stage" ] || exclusions=(":(exclude,literal)$stage/state.json" ":(exclude,literal)$stage/STATUS.md")
    # Same set as `IDENTITY_EXCLUDES` (`PROGRESS_DIRS` + `.claude/worktrees`) in
    # `lib/primitives/content-identity.ts`; the line is stamped `"fp":2` (R20).
    navori_git ls-files -z --cached --others --exclude-standard --deduplicate -- . \
      ':(exclude).claude/progress' ':(exclude).codex/progress' ':(exclude).navori/state' \
      ':(exclude)progress' ':(exclude).claude/worktrees' ${exclusions[@]+"${exclusions[@]}"} > "$work/list" 2>/dev/null || exit 1
    : > "$work/links"
    while IFS= read -r -d '' p; do
      case "$p" in *$'\n'*) exit 1 ;; esac
      if [ -L "$p" ]; then
        target=$(readlink "./$p") || exit 1
        sha=$(printf '%s' "$target" | navori_git hash-object -w --no-filters --stdin 2>/dev/null) || exit 1
        [ -n "$sha" ] || exit 1
        printf '120000 %s\t%s\n' "$sha" "$p" >&3
      elif [ -f "$p" ]; then
        if [ -x "$p" ]; then mode=100755; else mode=100644; fi
        printf '%s\t%s\n' "$mode" "$p"
      fi
    done < "$work/list" > "$work/files" 3>> "$work/links"
    if [ -s "$work/files" ]; then
      cut -f2- "$work/files" > "$work/paths"
      navori_git hash-object -w --no-filters --stdin-paths < "$work/paths" > "$work/shas" 2>/dev/null || exit 1
      [ "$(wc -l < "$work/paths" | tr -d ' ')" = "$(wc -l < "$work/shas" | tr -d ' ')" ] || exit 1
      awk -F'\t' 'NR==FNR { m[FNR]=$1; p[FNR]=substr($0, index($0, "\t")+1); next } { printf "%s %s\t%s\n", m[FNR], $0, p[FNR] }' \
        "$work/files" "$work/shas" >> "$work/links" || exit 1
    fi
    export GIT_INDEX_FILE=$scratch
    navori_git read-tree --empty >/dev/null 2>&1 || exit 1
    if [ -s "$work/links" ]; then
      tr '\n' '\0' < "$work/links" | navori_git update-index --add -z --index-info >/dev/null 2>&1 || exit 1
    fi
    navori_git write-tree 2>/dev/null
  )
}

# Escapes backslash and double quote for a JSON string value; prints it.
navori_json_str() {
  local s=$1
  s=${s//\\/\\\\}
  s=${s//\"/\\\"}
  printf '%s' "$s"
}

# Repeat-failure state is shared by the PostToolUseFailure watcher and the
# existing success lane. A successful Bash call only pays for Node when its
# session already has a failure-state file; ordinary calls use builtins only.
#
# `action` is `reset`/`failure` (Claude: the event says which) or `codex`
# (spec 0041 T12: Codex fires PostToolUse on failure too, so the OUTCOME is read
# from the rollout, `$2` = its path, `$3` = the call's `tool_use_id`).
navori_bash_failure_state() {
  local action=$1 sid=${CLAUDE_CODE_SESSION_ID:-} dir file
  if [ "$action" = codex ]; then
    navori_plain_field session_id
    sid=$navori_field
  fi
  case "$sid" in "" | *[!A-Za-z0-9._-]*) return 0 ;; esac
  [ -n "${nv_project_dir:-}" ] || return 0
  dir=$nv_project_dir/.navori/state/hooks/bash-outcome-watch
  file=$dir/$sid
  if [ "$action" = reset ]; then
    [ -f "$file" ] && [ ! -L "$file" ] || return 0
  fi
  command -v node >/dev/null 2>&1 || return 0
  NV_BASH_OUTCOME_ACTION=$action NV_BASH_OUTCOME_DIR=$dir NV_BASH_OUTCOME_FILE=$file \
    NV_BASH_OUTCOME_SID=$sid NV_BASH_OUTCOME_TRANSCRIPT=${2:-} NV_BASH_OUTCOME_TOOL_USE=${3:-} \
    NV_BASH_OUTCOME_ROOT=$nv_project_dir node -e '
const fs = require("node:fs");
const path = require("node:path");
const crypto = require("node:crypto");
const digest = (value) => crypto.createHash("sha256").update(value).digest("hex");
const env = process.env;
// Codex outcome (spec 0041 T12): the exit code of THIS call lives in the rollout
// record `event_msg`/`item_completed` whose `item.id` is the `tool_use_id` of the call
// (probe V4). Bounded to the tail of the file; only `exit_code` is read, never
// the output fields. Anything missing or unreadable -> null -> silence.
const codexExit = () => {
  const max = 1048576;
  const fd = fs.openSync(env.NV_BASH_OUTCOME_TRANSCRIPT, "r");
  try {
    const size = fs.fstatSync(fd).size;
    const len = Math.min(size, max);
    const buf = Buffer.alloc(len);
    fs.readSync(fd, buf, 0, len, size - len);
    const lines = buf.toString("utf8").split("\n");
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = lines[i];
      if (!line.includes(env.NV_BASH_OUTCOME_TOOL_USE) || !line.includes("item_completed")) continue;
      let record;
      try { record = JSON.parse(line); } catch { continue; }
      const item = record?.payload?.item;
      if (record?.type !== "event_msg" || record?.payload?.type !== "item_completed") continue;
      if (item?.type !== "CommandExecution" || item?.id !== env.NV_BASH_OUTCOME_TOOL_USE) continue;
      return Number.isInteger(item.exit_code) ? item.exit_code : null;
    }
    return null;
  } finally { fs.closeSync(fd); }
};
let input = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => { input += chunk; });
process.stdin.on("end", () => {
  try {
    const payload = JSON.parse(input);
    if (payload.tool_name !== "Bash" || payload.session_id !== env.NV_BASH_OUTCOME_SID) return;
    if (payload.is_interrupt === true || payload.tool_response?.is_interrupt === true) return;
    const command = payload.tool_input?.command;
    const cwd = payload.cwd;
    if (typeof command !== "string" || !command.trim() || typeof cwd !== "string" || !cwd) return;
    const agent = typeof payload.agent_id === "string" ? payload.agent_id : "";
    let action = env.NV_BASH_OUTCOME_ACTION;
    let exitCode = null;
    if (action === "codex") {
      exitCode = codexExit();
      if (exitCode === null) return;
      action = exitCode === 0 ? "reset" : "failure";
    }
    const key = digest(JSON.stringify([command.trim().replace(/\s+/g, " "), cwd, agent]));
    const root = path.resolve(env.NV_BASH_OUTCOME_ROOT);
    const dir = env.NV_BASH_OUTCOME_DIR;
    const file = env.NV_BASH_OUTCOME_FILE;
    if (dir !== path.join(root, ".navori/state/hooks/bash-outcome-watch")) return;
    for (const component of [root, path.join(root, ".navori"), path.join(root, ".navori/state"), path.join(root, ".navori/state/hooks"), dir]) {
      if (fs.existsSync(component)) {
        if (!fs.lstatSync(component).isDirectory() || fs.lstatSync(component).isSymbolicLink()) return;
      } else if (action === "failure") {
        fs.mkdirSync(component);
      } else return;
    }
    if (fs.existsSync(file) && (!fs.lstatSync(file).isFile() || fs.lstatSync(file).isSymbolicLink())) return;
    let rows = fs.existsSync(file) ? fs.readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)) : [];
    if (!Array.isArray(rows) || rows.some((row) => typeof row.key !== "string" || typeof row.sig !== "string" || typeof row.count !== "number" || typeof row.epoch !== "number")) return;
    if (action === "reset") {
      const next = rows.filter((row) => row.key !== key);
      if (next.length === rows.length) return;
      rows = next;
    } else {
      const error = exitCode === null ? payload.error : "";
      if (typeof error !== "string") return;
      const match = exitCode === null ? /exit code\s+(\d+)/i.exec(error) : [null, String(exitCode)];
      if (!match) return;
      const code = match[1];
      const escapedRoot = root.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      const home = env.HOME ? env.HOME.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") : null;
      const body = error.replace(/^.*exit code\s+\d+.*\r?\n?/im, "")
        .replace(/\x1b\[[0-9;]*m/g, "")
        .replace(new RegExp(escapedRoot, "g"), "<root>")
        .replace(home ? new RegExp(home, "g") : /\b(?!x)x\b/g, "~")
        .replace(/(?:\/tmp|\/private\/tmp|\/var\/folders)\/[^\s:]+/g, "<tmp>")
        .replace(/\b\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:\.\d+)?Z?\b/g, "<t>")
        .replace(/\b\d\d:\d\d:\d\d(?:\.\d+)?\b/g, "<t>")
        .replace(/\b\d+(?:\.\d+)?\s?(?:ms|s|m|seconds?|minutes?)\b/gi, "<d>")
        .replace(/\b(?:duration_ms|duration|time|elapsed)\b[:=\s]+\d+(?:\.\d+)?/gi, "<d>")
        .replace(/\b[0-9a-f]{8,}\b/gi, "<h>")
        .split("\n").map((line) => line.trim()).filter(Boolean).slice(0, 20).join("\n");
      if (!body && exitCode === null) return;
      const sig = digest(code + "\n" + body);
      const previous = rows.find((row) => row.key === key);
      const count = previous?.sig === sig ? Math.min(previous.count + 1, 3) : 1;
      const notified = previous?.sig === sig && previous.notified === true;
      rows = rows.filter((row) => row.key !== key);
      rows.push({ key, sig, count, notified: notified || count === 3, epoch: Date.now() });
      if (count === 3 && !notified) {
        const first = body.split("\n")[0].slice(0, 100);
        const note = `navori: el comando ${command.trim().slice(0, 100)} falló 3 veces con la misma firma (exit ${code}${first ? ": " + first : ""}). Cambia de enfoque con debug-failure o escala al usuario. Si el rojo es intencional, ignora esta nota.`;
        var output = note.slice(0, 400);
      }
    }
    rows.sort((a, b) => b.epoch - a.epoch);
    rows = rows.slice(0, 50);
    const temp = file + "." + process.pid + ".tmp";
    fs.writeFileSync(temp, rows.map((row) => JSON.stringify(row)).join("\n") + (rows.length ? "\n" : ""), { flag: "wx", mode: 0o600 });
    fs.renameSync(temp, file);
    if (output) process.stdout.write(output + "\n");
  } catch { /* advisory: never change the tool result */ }
});
' <<< "$payload" 2>/dev/null || true
  return 0
}

# A plain top-level string field of the raw payload, with builtins only (no
# fork), into `navori_field`. Matches `"key":"value"` with an unescaped quote
# before the colon, which a `tool_response` cannot forge (inside it every quote is
# `\"`). Empty when absent, spaced or escaped: the caller treats that as silence.
navori_plain_field() {
  local needle="\"$1\":\"" rest
  navori_field=
  case "$payload" in *"$needle"*) ;; *) return 0 ;; esac
  rest=${payload#*"$needle"}
  navori_field=${rest%%\"*}
  case "$navori_field" in *\\*) navori_field= ;; esac
  return 0
}

# Spec 0041 T12 (R11): the Codex Bash outcome lane, run by `routing-watch.sh`
# on `PostToolUse(Bash)` under Codex. Codex fires PostToolUse on failure too, so
# the exit code is read from the rollout (`transcript_path`): a fixed-string grep
# over the BOUNDED tail finds the `item_completed` record of this `tool_use_id`.
# A success with no failure state costs no Node; everything else (a failure, or a
# success that must reset a counter) goes through `navori_bash_failure_state`,
# which parses only `exit_code`. FAIL-OPEN and silent: no rollout, no matching
# record or an unreadable one means no advice. Prints the advice, if any.
navori_bash_codex_outcome() {
  local tid tp sid line
  navori_plain_field tool_use_id
  tid=$navori_field
  navori_plain_field transcript_path
  tp=$navori_field
  navori_plain_field session_id
  sid=$navori_field
  case "$tid" in "" | *[!A-Za-z0-9._:-]*) return 0 ;; esac
  case "$sid" in "" | *[!A-Za-z0-9._-]*) return 0 ;; esac
  case "$tp" in *.jsonl) ;; *) return 0 ;; esac
  [ -f "$tp" ] && [ -r "$tp" ] || return 0
  line=$(tail -c 1048576 "$tp" 2>/dev/null | grep -F -- "$tid" 2>/dev/null | grep -F '"item_completed"' 2>/dev/null | tail -n 1)
  [ -n "$line" ] || return 0
  case "$line" in
    *'"exit_code":0,'* | *'"exit_code":0}'*)
      [ -f "${nv_project_dir:-}/.navori/state/hooks/bash-outcome-watch/$sid" ] || return 0
      ;;
  esac
  navori_bash_failure_state codex "$tp" "$tid"
  return 0
}

 # Codex 0.162.1 observed CommandExecution: argv, file-URL cwd and completed exit.
 # Missing effective cwd/command or an uncorrelated item never produces evidence.
navori_codex_acceptance_payload() {
  NV_CODEX_PAYLOAD="$payload" node -e '
const fs = require("node:fs");
const { fileURLToPath } = require("node:url");
try {
  const p = JSON.parse(process.env.NV_CODEX_PAYLOAD);
  if (!p.tool_use_id || !p.transcript_path || p.is_interrupt || p.tool_input?.run_in_background) process.exit(0);
  const fd = fs.openSync(p.transcript_path, "r");
  let lines;
  try {
    const size = fs.fstatSync(fd).size;
    const len = Math.min(size, 1048576);
    const b = Buffer.alloc(len);
    fs.readSync(fd, b, 0, len, size-len);
    lines = b.toString("utf8").split("\n");
  } finally { fs.closeSync(fd); }
  for (let i = lines.length-1; i >= 0; i--) {
    let r; try { r = JSON.parse(lines[i]); } catch { continue; }
    const item = r?.payload?.item;
    if (r?.type !== "event_msg" || r?.payload?.type !== "item_completed" || item?.type !== "CommandExecution" || item.id !== p.tool_use_id) continue;
    if (item.exit_code !== 0 || item.status !== "completed" || typeof item.cwd !== "string") break;
    if (!Array.isArray(item.command) || item.command.length !== 3 || !["-lc", "-c"].includes(item.command[1]) || item.command[2] !== p.tool_input?.command) break;
    const cwd = item.cwd.startsWith("file:") ? fileURLToPath(item.cwd) : item.cwd;
    if (!cwd.startsWith("/") || /[\r\n]/.test(cwd)) break;
    process.stdout.write(JSON.stringify({...p, cwd}));
    break;
  }
} catch {}'
}

# Compare only CLI-indexed predicates. Payload and output remain on stdin/in memory;
# stdout contains comparison scalars only. No command is executed or output persisted.
navori_bash_expected_fields() {
  [ -s "$1" ] && [ ! -L "$1" ] || return 0
  command -v node >/dev/null 2>&1 || return 0
  printf '%s' "$payload" | NV_EXPECTED_INDEX=$1 NV_EXPECTED_FEATURE=$f NV_EXPECTED_ID=$i \
    NV_EXPECTED_DIR=$d NV_EXPECTED_BINDING=$binding NV_EXPECTED_STAGE=$stage \
    NV_EXPECTED_COMMAND=$c NV_EXPECTED_MODE=${2:-} node -e '
const fs = require("node:fs");
const vm = require("node:vm");
const env = process.env;
let input = "", inputBytes = 0, oversized = false;
process.stdin.setEncoding("utf8");
process.stdin.on("data", chunk => {
  inputBytes += Buffer.byteLength(chunk);
  if (inputBytes > 32 * 1024 * 1024) oversized = true;
  if (!oversized) input += chunk;
});
process.stdin.on("end", () => {
  try {
    const fd = fs.openSync(env.NV_EXPECTED_INDEX, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
    let rows;
    try {
      if (!fs.fstatSync(fd).isFile() || fs.fstatSync(fd).size > 4 * 1024 * 1024) return;
      rows = fs.readFileSync(fd, "utf8").split("\n").filter(Boolean).map(line => JSON.parse(line));
    } finally { fs.closeSync(fd); }
    const matches = rows.filter(row => row.feature === env.NV_EXPECTED_FEATURE && row.id === env.NV_EXPECTED_ID &&
      row.dir === env.NV_EXPECTED_DIR && row.stage === env.NV_EXPECTED_STAGE &&
      JSON.stringify(row.binding) === (env.NV_EXPECTED_BINDING || "null") &&
      typeof row.command === "string" && JSON.stringify(row.command).slice(1,-1) === env.NV_EXPECTED_COMMAND);
    if (matches.length !== 1) return;
    const row = matches[0];
    if (typeof row.expected !== "string" || !row.spec || row.spec.kind === "free") return;
    const result = { expected: row.expected, outcome: "unevaluated" };
    const emit = () => process.stdout.write(JSON.stringify(result));
    if (oversized) { emit(); return; }
    const p = JSON.parse(input);
    if (p.tool_name !== "Bash" || p.tool_input?.command !== row.command || p.tool_input?.run_in_background) return;
    const spec = row.spec;
    if (env.NV_EXPECTED_MODE === "failure") {
      if (p.is_interrupt === true || typeof p.error !== "string" || /Command timed out/.test(p.error)) return;
      const code = /^Exit code ([1-9]\d{0,2})(?:\r?\n|$)/.exec(p.error);
      if (!code || Number(code[1]) > 255) return;
      result.exit = Number(code[1]);
    } else {
      if (p.is_interrupt === true || p.tool_response?.interrupted === true) { emit(); return; }
      result.exit = 0;
    }
    if (spec.kind === "exit" && Number.isInteger(spec.code) && spec.code >= 0 && spec.code <= 255) {
      result.outcome = result.exit === spec.code ? "pass" : "fail";
    } else if (["contains", "matches"].includes(spec.kind)) {
      if (result.exit !== 0) result.outcome = "fail";
      else {
        const response = p.tool_response;
        if (!response || typeof response.stdout !== "string" || typeof response.stderr !== "string" || response.isImage === true) { emit(); return; }
        const output = response.stdout + "\n" + response.stderr;
        if (Buffer.byteLength(output) > 4 * 1024 * 1024 || /\[\d+ characters truncated\]/.test(output)) { emit(); return; }
        if (spec.kind === "contains" && typeof spec.text === "string" && spec.text.length > 0)
          result.outcome = output.includes(spec.text) ? "pass" : "fail";
        else if (spec.kind === "matches" && typeof spec.source === "string" && typeof spec.flags === "string" && /^[imsu]*$/.test(spec.flags)) {
          // Fixed code, data-only context, bounded execution even for pathological regexes.
          try {
            result.outcome = new vm.Script("new RegExp(source, flags).test(output)").runInNewContext(
              { source: spec.source, flags: spec.flags, output }, { timeout: 100 }) ? "pass" : "fail";
          } catch { result.outcome = "unevaluated"; }
        }
      }
    }
    emit();
  } catch {}
});' 2>/dev/null
}

# Shared writer: Claude success/failure pass an explicit mode; Codex enters only
# after a correlated completed success and never evaluates output predicates.
navori_bash_success_lane() {
  # The index lives in the checkout that ran `plan update`: the git toplevel of
  # the payload `cwd` (a linked worktree has a `.git` FILE, main a directory),
  # found by a builtin-only parent walk (no process on the fast path). No `.git`
  # ancestor, or an odd `cwd`: the project dir, as before.
  local top=$nv_project_dir
  navori_plain_field cwd
  case "$navori_field" in
    /*)
      local w=$navori_field
      while :; do
        if [ -e "$w/.git" ]; then top=$w; break; fi
        [ -n "$w" ] || break
        w=${w%/*}
      done
      ;;
  esac
  local idx=$top/$nv_progress_dir/acceptance-index
  [ -s "$idx" ] || return 0
  # A backgrounded call "succeeds" when it LAUNCHES, not when it finishes; an
  # interrupted one did not complete.
  case "$payload" in *'"run_in_background":true'*) return 0 ;; esac
  local c f i d binding stage hits=
  while IFS=$'\t' read -r c f i d binding stage; do
    [ -n "$c" ] || continue
    case "$payload" in
      *'"command":"'"$c"'"'[,}]*) hits="$hits$c"$'\t'"$f"$'\t'"$i"$'\t'"$d"$'\t'"$binding"$'\t'"$stage"$'\n' ;;
    esac
  done < "$idx"
  [ -n "$hits" ] || return 0

  # Slow path: exactly one criterion command ran. Everything is computed first,
  # the write is last.
  local cwd tree head wt htree dirty sid agent ts root
  cwd=$(payload_field cwd)
  [ -n "$cwd" ] || return 0
  tree=$(navori_git -C "$cwd" rev-parse --show-toplevel 2>/dev/null) || return 0
  case "$cwd$tree" in *[[:cntrl:]]*) return 0 ;; esac
  head=$(navori_git -C "$tree" rev-parse HEAD 2>/dev/null) || head=
  htree=$(navori_git -C "$tree" rev-parse 'HEAD^{tree}' 2>/dev/null) || htree=
  sid=$(payload_field session_id | tr -cd 'A-Za-z0-9._-')
  agent=$(payload_field agent_id | tr -cd 'A-Za-z0-9._-')
  ts=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  root=$(pwd -P 2>/dev/null) || root=$nv_project_dir
  # A checkout other than the project's receives evidence only when it is a
  # worktree of the SAME repository (equal git common dir): never a foreign repo.
  if [ "$tree" != "$nv_project_dir" ] && [ "$tree" != "$root" ]; then
    local ctree cproj
    ctree=$(navori_git -C "$tree" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || return 0
    cproj=$(navori_git -C "$nv_project_dir" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || return 0
    [ -n "$ctree" ] && [ "$ctree" = "$cproj" ] || return 0
  fi

  local line extra file comparison
  while IFS=$'\t' read -r c f i d binding stage; do
    [ -n "$f" ] || continue
    # The index is CLI-written state, but the hook is the one that opens a path
    # taken from it: slug and id shapes, an absolute directory inside this
    # project, no symlinks.
    case "$f" in *[!a-z0-9._-]* | [!a-z0-9]*) continue ;; esac
    case "$i" in
      A[0-9]*) case "${i#A}" in *[!0-9]*) continue ;; esac ;;
      *) continue ;;
    esac
    case "$d" in "$root"/* | "$nv_project_dir"/* | "$tree"/*) ;; *) continue ;; esac
    case "$d" in *[[:cntrl:]]* | */../* | */..) continue ;; esac
    [ -d "$d" ] && [ ! -L "$d" ] || continue
    file=$d/workplan_$f.evidence.jsonl
    [ ! -L "$file" ] || continue
    if [ -n "$binding" ]; then
      [ -n "$stage" ] || continue
      case "$binding" in '{'*'}') ;; *) continue ;; esac
    elif [ -n "$stage" ]; then continue
    fi
    comparison=
    case "${1:-}" in
      claude | failure)
        if [ "${nv_engine:-}" = claude ]; then
          comparison=$(navori_bash_expected_fields "$top/$nv_progress_dir/acceptance-expected.jsonl" "${1:-}") || comparison=
        fi
        ;;
    esac
    # Failure events never imply success; old/free predicates retain their old lane.
    if [ "${1:-}" = failure ] && [ -z "$comparison" ]; then continue; fi
    case "$payload" in *'"interrupted":true'*) [ -n "$comparison" ] || continue ;; esac
    wt=$(navori_tree_fingerprint "$tree" "$stage") || continue
    [ -n "$wt" ] || continue
    dirty=true
    [ "$wt" = "$htree" ] && dirty=false
    # `$c` is already JSON-escaped: it is the index's own field.
    extra=
    [ -z "$sid" ] || extra=$extra',"sessionId":"'$sid'"'
    [ -z "$agent" ] || extra=$extra',"agentId":"'$agent'"'
    [ -z "$binding" ] || extra=$extra',"deliveryBinding":'$binding
    [ -z "$comparison" ] || extra=$extra','${comparison#\{}
    [ -z "$comparison" ] || extra=${extra%\}}
    line='{"ts":"'$ts'","feature":"'$f'","id":"'$i'","command":"'$c'","tree":"'$(navori_json_str "$tree")'","cwd":"'$(navori_json_str "$cwd")'","head":"'$head'","worktreeTree":"'$wt'","fp":2,"dirty":'$dirty$extra'}'
    printf '%s\n' "$line" >> "$file" 2>/dev/null || true
  done <<NAVORI_HITS
$hits
NAVORI_HITS
  return 0
}
