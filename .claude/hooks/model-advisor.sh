# navori:native-hook v=1 file=sha256:6f0b8407d710ee5ad4694239e0221f86da92d531b9b479589b38f4ff19910c4c impl=sha256:836b04fb9873ec5b7476a885bfaaae35368e51a2c86bb1f4a07e01de4c565d8e
# navori:managed start id="model-advisor-base" hash="479c5301" version="0.13.4" source="@navori/core"
#!/usr/bin/env bash
# navori:native-runtime start
if [ "${NAVORI_HOOK_IMPL:-}" != shell ]; then
  if nv_native=$(command -v navori-rust 2>/dev/null); then
    nv_out=$(if "$nv_native" hook --via-script "$0" "$@"; then nv_status=0; else nv_status=$?; fi; printf '.%s' "$nv_status")
    nv_rc=${nv_out##*.}; nv_out=${nv_out%.*}
    case "$nv_rc" in
      0|1|2) printf '%s' "$nv_out" >&1 || exit 1; exit "$nv_rc" ;;
      3|126|127) if [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: model-advisor native runtime unavailable or deferred' >&2; exit 1; fi ;;
      *) printf '%s\n' 'navori: model-advisor could not evaluate this call (native runtime failed); confirm it manually' >&2 || :; exit 1 ;;
    esac
  elif [ "${NAVORI_HOOK_IMPL:-}" = rust ]; then printf '%s\n' 'navori: model-advisor native runtime unavailable or deferred' >&2; exit 1; fi
fi
# navori:native-runtime end
#
# Startup/lifecycle modes advise the main session; `/model` remains the user's
# explicit switch path. No mode writes project config or profiles.
set -euo pipefail

payload=$(cat 2>/dev/null) || payload=""
mode=${1:-}

nv_payload_fields=""

# `Stop` fires for the main agent, but a session started with `--agent` carries
# `agent_type`, and any payload with `agent_id` belongs to a subagent: neither
# can advise, so their `node` spawn is pure waste. Discard it here with a
# fork-free substring test.
case "$payload" in *'"agent_id"'* | *'"agent_type"'*) exit 0 ;; esac

# Second layer of the same guard, for the main-thread `Stop` event (spec 0039
# R27: it used to ride `PreToolUse(.*)`, a spawn per tool call; now it runs once
# per finished turn). The only decision input that can change mid-session is the
# effort, and Claude hands it to the shell for free in `$CLAUDE_EFFORT`; there
# is no `$CLAUDE_MODEL`, so the model keeps coming from the session state that
# `node` writes once per lifecycle event. That asymmetry is what lets the shell
# answer alone: the same `node` run leaves a sentinel naming what is already
# settled, and a non-candidate tuple stops paying a spawn per turn while
# `medium` -> `high` stays detectable.
# See `claude-effort-env` and `claude-no-model-env` in host-contracts.ts.
if [ "$mode" = "claude-stop" ]; then
  # Parameter expansion only: no fork, and no dependency on optional `jq`.
  # A payload without the key leaves the path empty and falls through to `node`.
  navori_scratchpad=""
  case "$payload" in
    *'"scratchpad_dir":"'*)
      navori_scratchpad=${payload#*'"scratchpad_dir":"'}
      navori_scratchpad=${navori_scratchpad%%'"'*}
      ;;
  esac
  if [ -n "$navori_scratchpad" ]; then
    # Settled for the rest of the session: already advised, or a model that no
    # effort can turn into a candidate.
    if [ -f "$navori_scratchpad/navori-model-advisor.skip" ]; then
      exit 0
    fi
    # Opus: only a high tier qualifies. An UNDEFINED `$CLAUDE_EFFORT` — the host
    # omits it when the model has no effort parameter — must fall through to
    # `node`, never exit, so the guard stays fail-open.
    if [ -f "$navori_scratchpad/navori-model-advisor.effort-gated" ]; then
      case "${CLAUDE_EFFORT:-}" in
        "" | high | xhigh | max) ;;
        *) exit 0 ;;
      esac
    fi
  fi
fi

# Node is already required by Claude Code and by the generated TypeScript CLI.
# Keep all untrusted payload parsing here rather than interpolating JSON into shell.
PAYLOAD="$payload" MODE="$mode" node <<'NODE'
const fs = require("node:fs");
const path = require("node:path");

let payload;
try {
  payload = JSON.parse(process.env.PAYLOAD || "{}");
} catch {
  process.exit(0);
}

if (payload.agent_id || payload.agent_type) process.exit(0);

const mode = process.env.MODE;
const notice = (message) => process.stdout.write(`${JSON.stringify({ systemMessage: message })}\n`);

const claudeMessage = (model) => `### Modelo recomendado disponible
Estás usando \`${model}\`. Para la mayoría de features, bugs y tickets, \`opus/medium\` es suficiente para desarrollar una solución sólida.

Navori no depende sólo del modelo principal: enruta el trabajo al agente adecuado, separa implementación y revisión, y valida la calidad antes de cerrar. Usar \`medium\` en el trabajo cotidiano mejora la eficiencia de tokens y reserva mayor effort para problemas excepcionalmente complejos o críticos.

Para cambiarlo, abre el selector nativo con \`/model\` y elige \`opus/medium\`. `;

if (mode === "codex-session-start") {
  if (payload.model !== "gpt-6-astra") process.exit(0);
  notice(`### Modelo recomendado disponible
Estás usando \`gpt-6-astra\`. Para la mayoría de features, bugs y tickets, \`gpt-5.6-sol/medium\` ofrece capacidad suficiente para una solución sólida.

Navori coordina agentes especializados, separa implementación y revisión, y valida la calidad antes de cerrar. Elegir \`medium\` para el trabajo cotidiano mejora la eficiencia de tokens y deja effort alto disponible para los problemas que realmente lo necesitan.

Para cambiarlo, abre el selector nativo con \`/model\` y elige \`gpt-5.6-sol/medium\`.`);
  process.exit(0);
}

const scratchpadDir = typeof payload.scratchpad_dir === "string" ? payload.scratchpad_dir : "";
if (!scratchpadDir) process.exit(0);
const statePath = path.join(scratchpadDir, "navori-model-advisor.json");
const readState = () => {
  try {
    const state = JSON.parse(fs.readFileSync(statePath, "utf8"));
    return typeof state.model === "string" && typeof state.notified === "boolean" ? state : null;
  } catch {
    return null;
  }
};
const writeState = (state) => {
  fs.mkdirSync(scratchpadDir, { recursive: true });
  fs.writeFileSync(statePath, JSON.stringify(state));
};

// Sentinels are the shell half of the guard above: empty marker files whose
// NAME carries the verdict, so `[ -f ]` answers without parsing anything.
const SKIP = "navori-model-advisor.skip";
const GATED = "navori-model-advisor.effort-gated";
/**
 * Leaves at most one sentinel, removing the other, so a `/model` switch cannot
 * leave the shell reading a verdict from the previous model. `null` clears both
 * (Fable, which qualifies at any effort and therefore has nothing to skip).
 */
const writeSentinel = (name) => {
  for (const other of [SKIP, GATED]) {
    if (other !== name) fs.rmSync(path.join(scratchpadDir, other), { force: true });
  }
  if (name) fs.writeFileSync(path.join(scratchpadDir, name), "");
};
/** Any Claude Fable version, which qualifies at any effort. */
const isFableModel = (model) => /fable/i.test(model);
/** The verdict the shell can apply on its own for this model. */
const sentinelFor = (model, notified) => {
  if (notified) return SKIP;
  if (isFableModel(model)) return null;
  return /opus/i.test(model) ? GATED : SKIP;
};

if (mode === "claude-session-start" || mode === "claude-post-model-switch") {
  const model = mode === "claude-session-start" ? payload.model : payload.to_model;
  if (typeof model !== "string" || !model) process.exit(0);
  const notified = mode === "claude-post-model-switch" ? readState()?.notified === true : false;
  writeState({ model, notified });
  writeSentinel(sentinelFor(model, notified));
  process.exit(0);
}

if (mode !== "claude-stop") process.exit(0);
const state = readState();
if (!state || state.notified) process.exit(0);
// `Stop` carries `effort.level` when the model has an effort parameter; the
// host exports the same level as `$CLAUDE_EFFORT`, which covers a payload
// without the field.
const envEffort = process.env.CLAUDE_EFFORT || null;
const effort =
  payload.effort && typeof payload.effort.level === "string" ? payload.effort.level : envEffort;
const isFable = isFableModel(state.model);
const isHighOpus = /opus/i.test(state.model) && ["high", "xhigh", "max"].includes(effort);
if (!isFable && !isHighOpus) process.exit(0);
writeState({ ...state, notified: true });
writeSentinel(SKIP);
notice(claudeMessage(isFable ? state.model : `${state.model}/${effort}`));
NODE
# navori:managed end id="model-advisor-base"
