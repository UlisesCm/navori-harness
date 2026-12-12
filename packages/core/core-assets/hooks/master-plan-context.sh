#!/usr/bin/env bash
# SessionStart master-plan status. Advisory and fail-open: no startup failure
# may block the user's unrelated request. Render fills the specsDir placeholder.
set +e

payload=$(cat 2>/dev/null) || payload=""
nv_payload_fields=""

specs_dir={{shq:sdd.specsDir}}
NAVORI_MASTER_LINE_BUDGET=600
# Codex sets no CLAUDE_PROJECT_DIR: the root is the git toplevel of the hook's
# directory; `$0` tells the copies apart (spec 0041 R21, same pattern as
# `comment-draft-confirm.sh`).
case "$0" in
  *".codex/hooks/"*) project_dir=$(git rev-parse --show-toplevel 2>/dev/null) || project_dir=$PWD ;;
  *) project_dir=${CLAUDE_PROJECT_DIR:-$PWD} ;;
esac
index_path=$project_dir/$specs_dir/_master/index.json
migrate_offer='En tu primera respuesta de la sesión, menciónalo en una sola línea, sin interrumpir lo que el usuario pidió.'
offer='En tu primera respuesta de la sesión, ofrece continuar con el plan maestro en una sola línea, sin interrumpir lo que el usuario pidió.'

if command -v navori >/dev/null 2>&1; then
  line=$(cd "$project_dir" && navori master status --line 2>/dev/null)
  code=$?
  if [ "$code" -eq 0 ] && [ -n "$line" ] && [ "${#line}" -le "$NAVORI_MASTER_LINE_BUDGET" ]; then
    case "$line" in
      *$'\n'* | *$'\r'*) ;;
      *)
        printf '%s\n' "$line"
        exit 0
        ;;
    esac
  fi
fi

# A v2 plan beats the v1 index: point at PLAN.md when the status line is unavailable.
if [ -r "$project_dir/$specs_dir/_plan/PLAN.md" ]; then
  printf 'Plan maestro — consulta %s/_plan/PLAN.md. %s\n' "$specs_dir" "$offer"
  exit 0
fi

# No v2 plan: a v1 stage registry with an active stage is only read by `navori master migrate`.
# Nothing to say otherwise (a missing or closed registry stays silent).
if [ -r "$index_path" ] && grep -q '"activa"' "$index_path" 2>/dev/null; then
  printf 'Plan maestro — hay una etapa v1 abierta en %s/_master. Corre `navori master migrate` para ver cómo pasa al plan v2 (PLAN.md). %s\n' "$specs_dir" "$migrate_offer"
fi
exit 0
