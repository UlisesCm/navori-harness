import {
  existsSync,
  opendirSync,
  lstatSync,
  constants,
  openSync,
  fstatSync,
  readSync,
  closeSync,
} from "node:fs";
import { basename, isAbsolute, join, relative, resolve } from "node:path";
import {
  type AgentRun,
  type CodexRolloutFacts,
  type CliEvent,
  type HookEvent,
  type InjectedContext,
  type PermissionDecisions,
  type ObservedArtifactWrite,
  type SessionAudit,
  type SkillSource,
  type SkillUse,
  type TokenTotals,
  type ToolErrors,
  type MetricEvidence,
  type SourceHealth,
  type CodexResponseFact,
  type CodexActivityFact,
  type CodexUsageComponent,
  type CodexRunFacts,
  type AuditReadBudget,
  type AuditReadDiagnostics,
  type AuditLogView,
  AUDIT_READ_LIMITS,
  AUDIT_ID_PATTERN,
  createAuditReadBudget,
  normalizeAuditRecord,
  retainAuditFact,
  omitAuditFacts,
  retainAuditPath,
  releaseAuditFact,
  qualifyAuditMetadataRecords,
  normalizeCodexIdentity,
  AUTOMATIC_PERMISSION_SOURCES,
  HUMAN_PERMISSION_SOURCES,
  addTokens,
  emptyOrchestrator,
  emptyPermissionDecisions,
  emptyTokens,
  emptyToolErrors,
  isoSeconds,
  normalizeOutcome,
} from "./model.ts";
import { codexIdentityFingerprint, type RegisteredCodexChild } from "./discovery.ts";
import { projectRootFromCwd, readAuditJsonl } from "./paths.ts";
import { subtractIntervals } from "./task-metrics.ts";
import {
  closedAgentResult,
  hasContextText,
  observeCompaction,
  type CompactionRecovery,
} from "./engine-observations.ts";

/**
 * Transcript JSONL → domain model.
 *
 * The format is INTERNAL to Claude Code and documented as unstable ("scripts
 * that parse these files directly can break on any release"), so every access
 * here is defensive: unknown record types are skipped and counted, never
 * thrown. A malformed transcript must degrade the report, not kill the command.
 */

/** Narrowing helpers — the parser never trusts a field's shape. */
type Rec = Record<string, unknown>;

function isRec(v: unknown): v is Rec {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function str(v: unknown): string | null {
  return typeof v === "string" ? v : null;
}

function num(v: unknown): number {
  return typeof v === "number" && Number.isFinite(v) ? v : 0;
}

function arr(v: unknown): unknown[] {
  return Array.isArray(v) ? v : [];
}

function path(rec: Rec, ...keys: string[]): unknown {
  let cur: unknown = rec;
  for (const k of keys) {
    if (!isRec(cur)) return undefined;
    cur = cur[k];
  }
  return cur;
}

/**
 * Canonical strings that mark a tool result the harness blocked or the user
 * refused. Successful manual approvals are NOT detectable HERE — in the
 * transcript a granted prompt is indistinguishable from a pre-approved tool.
 *
 * That is a limit of this source, not of the report: since #0021 the session
 * log can carry the host's own `tool_decision` events, whose `source` says
 * which one it was, and `permissionsBlock` in `report.ts` counts them when the
 * `otel-start` mark is there. When it is not, the sentence above still holds
 * in full and the report says so rather than implying coverage it lacks.
 *
 * `<tool_use_error>Blocked:` is here because it was MISSING: the guard emits
 * that spelling and the list only knew `BLOCKED by guard`, so two real blocks
 * in this repo's transcripts went uncounted. A false negative in a list whose
 * output is a single integer is invisible by construction (#686).
 */
const HARNESS_BLOCK_PATTERNS = ["BLOCKED by guard", "<tool_use_error>Blocked:", "hook error"];

const PERMISSION_DENIED_PATTERNS = [
  "Permission for this action was denied",
  "The user doesn't want to proceed",
];

/**
 * Openings that mark a queued message as the HOST's, not the human's.
 *
 * The queue carries both through the identical record
 * (`queue-operation` / `enqueue`), so counting them all as "what the human
 * said" is what `prompts.queued` did: of 551 enqueues across this project's
 * transcripts, 415 opened with `<task-notification>` and 9 with
 * `<cross-session-message`, against roughly 127 real messages. The counter was
 * not skewed — it was mostly machine traffic.
 *
 * An explicit list, deliberately, and NOT "starts with `<`": that heuristic
 * would delete a human asking about `<div>`. The trade is stated on purpose —
 * a prefix the host adds later is over-counted as human until it is added
 * here, which errs toward crediting the human, never toward erasing them.
 *
 * `<cross-session-message` has no closing bracket because the real tag carries
 * attributes (`from="uds:/tmp/cc-socks/54464.sock" …`).
 */
const HOST_ENQUEUE_PREFIXES = ["<task-notification>", "<cross-session-message"];

/** Whether a queued message was written by the host rather than by the human. */
function isHostEnqueue(content: string | null): boolean {
  if (content === null) return false;
  const head = content.trimStart();
  return HOST_ENQUEUE_PREFIXES.some((prefix) => head.startsWith(prefix));
}

/**
 * Matches a skill file however it was opened: tool `Skill`, `cat`, `Read`.
 *
 * Captures only the directory segment immediately before `SKILL.md` — that is
 * the skill's slug. A greedy path prefix here would swallow the segment and
 * leave a single character behind.
 */
const SKILL_PATH_RE = /([\w-]+)\/SKILL\.md/g;

interface ParsedLines {
  lines: Rec[];
  parseErrors: number;
  linesRead: number;
  health: SourceHealth;
}

/** Normalize trusted timestamps before chronological comparisons. */
function utc(value: unknown): string | null {
  const ms = typeof value === "string" ? Date.parse(value) : NaN;
  return Number.isFinite(ms) ? new Date(ms).toISOString() : null;
}

/** A timestamp must fit the Date range; finite milliseconds alone are not valid. */
function recordTime(rec: Rec): string | null {
  if (rec.timestamp !== undefined || rec.ts !== undefined) return utc(rec.timestamp ?? rec.ts);
  if (typeof rec.tsMs !== "number" || !Number.isFinite(rec.tsMs)) return null;
  const date = new Date(rec.tsMs);
  return Number.isFinite(date.getTime()) ? date.toISOString() : null;
}

/** Recognize supported block shapes without retaining or interpreting their content. */
function validTranscriptBlock(block: unknown): boolean {
  if (!isRec(block)) return false;
  switch (block.type) {
    case "text":
      return typeof block.text === "string";
    case "thinking":
      return typeof block.thinking === "string";
    case "redacted_thinking":
      return typeof block.data === "string";
    case "tool_reference":
      return typeof block.tool_name === "string";
    case "tool_use":
      return (
        typeof block.name === "string" &&
        block.name.trim().length > 0 &&
        (block.id === undefined || typeof block.id === "string") &&
        (block.input === undefined || isRec(block.input))
      );
    case "tool_result":
      return (
        (block.tool_use_id === undefined || typeof block.tool_use_id === "string") &&
        (block.is_error === undefined || typeof block.is_error === "boolean") &&
        (block.content === undefined || validTranscriptContent(block.content))
      );
    case "image": {
      const source = block.source;
      return (
        isRec(source) &&
        ((source.type === "base64" &&
          typeof source.media_type === "string" &&
          typeof source.data === "string") ||
          (source.type === "url" && typeof source.url === "string"))
      );
    }
    default:
      return false;
  }
}

/** An array container is not evidence unless every measurement-bearing block is recognized. */
function validTranscriptContent(content: unknown): boolean {
  return (
    typeof content === "string" || (Array.isArray(content) && content.every(validTranscriptBlock))
  );
}

/** Validate adapter record and supported block semantics without retaining content. */
function validSourceRecord(rec: Rec, source: SourceHealth["source"]): boolean {
  // Timestamp validity qualifies source health, not retention of hook facts.
  if (source === "transcript") {
    // 2.1.310 `api-request-blob.message` is the raw API request body, not a transcript turn: it
    // may carry block types the transcript allowlist does not know, and every reader filters by
    // `type`, so it contributes no measurement. Only its shape is required; content is not judged.
    if (rec.type === "api-request-blob") return isRec(rec.message);
    return (
      typeof rec.type === "string" &&
      [
        "user",
        "assistant",
        "system",
        "summary",
        "attachment",
        "permission-mode",
        "pr-link",
        "queue-operation",
        "file-history-snapshot",
        "progress",
        "last-prompt",
        // Claude Code 2.1.29x service records: no measurement-bearing blocks.
        "mode",
        "atis-latch",
        "ai-title",
        "file-history-delta",
        "cost-state",
        "continued-in",
        "agent-name",
        // Claude Code 2.1.310 request records: metadata only (blob handled above).
        "api-request",
        "api-request-shape",
      ].includes(rec.type) &&
      (rec.message === undefined ||
        (isRec(rec.message) &&
          (rec.message.content === undefined || validTranscriptContent(rec.message.content))))
    );
  }
  if (source === "rollout")
    return (
      ["session_meta", "event_msg", "response_item", "turn_context", "token_usage_record"].includes(
        String(rec.type),
      ) && isRec(rec.payload)
    );
  if (source === "host-metadata" && rec.event === "child-source-refused")
    return (
      rec.schemaVersion === 1 &&
      rec.host === "codex" &&
      (rec.reason === "binding-unverified" || rec.reason === "binding-conflict") &&
      [rec.threadId, rec.rootSessionId].every(
        (id) => typeof id === "string" && AUDIT_ID_PATTERN.test(id),
      ) &&
      utc(rec.observedAt) !== null
    );
  if (source === "host-metadata")
    return (
      rec.event === "child-source" &&
      rec.schemaVersion === 1 &&
      rec.host === "codex" &&
      rec.sourceVersion === "0.160.0" &&
      [rec.threadId, rec.rootSessionId, rec.parentThreadId].every(
        (id) => typeof id === "string" && /^[A-Za-z0-9_-]{1,256}$/.test(id),
      ) &&
      typeof rec.sourcePath === "string" &&
      typeof rec.sourceHeaderFingerprint === "string" &&
      /^[a-f0-9]{64}$/.test(rec.sourceHeaderFingerprint) &&
      utc(rec.observedAt) !== null
    );
  if (rec.event === "hook")
    return (
      typeof rec.name === "string" &&
      typeof rec.phase === "string" &&
      typeof rec.verdict === "string" &&
      typeof rec.ms === "number" &&
      Number.isFinite(rec.ms) &&
      rec.ms >= 0
    );
  if (rec.event === "tool_decision") return typeof rec.source === "string";
  if (rec.event === "tool_result")
    return typeof rec.tool === "string" || typeof rec.errorType === "string";
  if (rec.event === "api_request")
    return typeof rec.model === "string" || typeof rec.skill === "string";
  if (rec.event === "cli")
    return (
      typeof rec.name === "string" &&
      typeof rec.verdict === "string" &&
      typeof rec.tsMs === "number"
    );
  return ["start", "stop", "session-end", "prompt", "otel-start"].includes(String(rec.event));
}

/** Reads source health without leaking malformed records or exception text. */
function sourceHealth(
  rows: readonly Rec[],
  source: SourceHealth["source"],
  adapter: SourceHealth["adapter"],
  reading?: AuditReadDiagnostics,
  normalizationLoss = 0,
  budget?: AuditReadBudget,
): SourceHealth {
  const records = reading?.lines ?? rows.length;
  let validRecords = 0;
  let parseErrors = (reading?.malformedJson ?? 0) + (reading?.invalidUtf8 ?? 0);
  const incompleteTail = reading?.incompleteTail ?? false;
  let unrecognizedRecords = 0;
  let from: string | null = null;
  let to: string | null = null;
  for (const rec of rows) {
    if (
      !isRec(rec) ||
      (source !== "transcript" && !validSourceRecord(rec, source)) ||
      ((rec.timestamp ?? rec.ts) !== undefined && utc(rec.timestamp ?? rec.ts) === null) ||
      (rec.tsMs !== undefined &&
        (typeof rec.tsMs !== "number" || !Number.isFinite(new Date(rec.tsMs).getTime()))) ||
      ((source === "audit-log" || source === "otlp") && recordTime(rec) === null)
    ) {
      parseErrors++;
      continue;
    }
    // Retain forward-compatible history, but it cannot certify measurement completeness.
    if (source === "transcript" && !validSourceRecord(rec, source)) {
      unrecognizedRecords++;
      continue;
    }
    validRecords++;
    const ts = source === "host-metadata" ? utc(rec.observedAt) : recordTime(rec);
    if (ts && (from === null || ts < from)) from = ts;
    if (ts && (to === null || ts > to)) to = ts;
  }
  const loss = normalizationLoss > 0 || !!reading?.oversizedLines || !!reading?.stoppedEarly;
  return {
    source,
    adapter,
    sourceVersion: null,
    normalizedOmissions: normalizationLoss,
    records,
    validRecords,
    parseErrors,
    incompleteTail,
    from,
    to,
    ...(reading ? { reading } : {}),
    ...(budget ? { budget: { ...budget.diagnostics } } : {}),
    state:
      reading?.sourceStatus !== undefined && reading.sourceStatus !== "observed"
        ? reading.sourceStatus
        : validRecords === 0
          ? loss
            ? "unavailable"
            : records === 0 || (unrecognizedRecords > 0 && !parseErrors && !incompleteTail)
              ? "unavailable"
              : "invalid"
          : parseErrors || incompleteTail || unrecognizedRecords || loss
            ? "partial"
            : "observed",
    reason: reading?.reason
      ? reading.reason === "missing"
        ? "missing"
        : "unreadable"
      : loss
        ? "incomplete-enumeration"
        : validRecords === 0
          ? unrecognizedRecords > 0 && !parseErrors && !incompleteTail
            ? "incomplete-enumeration"
            : records === 0
              ? "not-observed"
              : "malformed"
          : incompleteTail
            ? "live-tail"
            : parseErrors
              ? "malformed"
              : unrecognizedRecords
                ? "incomplete-enumeration"
                : null,
  };
}

/** Retain only bounded normalized facts from the shared incremental reader. */
function readParsedSource(
  file: string,
  source: SourceHealth["source"],
  adapter: SourceHealth["adapter"],
  budget: AuditReadBudget,
  sessionKey: string,
): ParsedLines {
  const lines: Rec[] = [];
  let normalizedLoss = 0;
  let invalidObjects = 0;
  if (!retainAuditPath(budget, file)) {
    return {
      lines,
      parseErrors: 0,
      linesRead: 0,
      health: {
        ...sourceHealth([], source, adapter),
        state: "unavailable",
        reason: "incomplete-enumeration",
        normalizedOmissions: 1,
        budget: { ...budget.diagnostics },
      },
    };
  }
  const reading = readAuditJsonl(file, (raw) => {
    const normalized = normalizeAuditRecord(
      adapter === "claude-transcript" ? deriveClaudeFacts(raw) : raw,
      source,
    );
    normalizedLoss += normalized.omitted;
    if (normalized.omitted) omitAuditFacts(budget, normalized.omitted);
    if (!normalized.value) {
      if (!normalized.omitted) invalidObjects++;
      return;
    }
    if (!retainAuditFact(budget, sessionKey, normalized.value)) {
      normalizedLoss++;
      return false;
    }
    lines.push(normalized.value);
  });
  if (reading.stoppedEarly) omitAuditFacts(budget, 0, true);
  const health = sourceHealth(lines, source, adapter, reading, normalizedLoss, budget);
  health.parseErrors += invalidObjects;
  if (invalidObjects) {
    health.state = health.validRecords ? "partial" : "invalid";
    health.reason = "malformed";
  }
  return { lines, parseErrors: health.parseErrors, linesRead: reading.lines, health };
}

/** Absence is diagnostic, not a parse error or a measured zero. */
function absentSource(
  source: SourceHealth["source"],
  adapter: SourceHealth["adapter"],
  reason: "missing" | "unreadable",
): SourceHealth {
  return {
    state: "unavailable",
    reason,
    source,
    adapter,
    sourceVersion: null,
    records: 0,
    validRecords: 0,
    parseErrors: 0,
    incompleteTail: false,
    from: null,
    to: null,
  };
}

/** Per-component usage evidence; absent and invalid fields cannot become zero. */
function usageEvidence(lines: Rec[], health: SourceHealth): Record<string, MetricEvidence> {
  const keys = {
    input: "input_tokens",
    output: "output_tokens",
    cacheRead: "cache_read_input_tokens",
    cacheCreation: "cache_creation_input_tokens",
    thinking: "thinking_tokens",
  };
  const rows = lines.filter((l) => str(l.type) === "assistant");
  const out: Record<string, MetricEvidence> = {};
  for (const [key, field] of Object.entries(keys)) {
    const values = rows.map((l) =>
      key === "thinking"
        ? path(l, "message", "usage", "output_tokens_details", field)
        : path(l, "message", "usage", field),
    );
    const invalid = values.some(
      (v) => v !== undefined && (typeof v !== "number" || !Number.isFinite(v) || v < 0),
    );
    const observed = values.filter(
      (v) => typeof v === "number" && Number.isFinite(v) && v >= 0,
    ).length;
    out[`tokens.${key}`] = {
      ...health,
      state: invalid
        ? "invalid"
        : observed === 0
          ? "unavailable"
          : observed < rows.length || health.state !== "observed"
            ? "partial"
            : "observed",
      reason: invalid
        ? "malformed"
        : observed === 0
          ? "not-observed"
          : observed < rows.length
            ? "not-observed"
            : health.reason,
    };
  }
  const startup = path(rows[0] ?? {}, "message", "usage", "cache_creation_input_tokens");
  out.startupTokens = {
    ...health,
    state:
      startup === undefined
        ? "unavailable"
        : typeof startup !== "number" || !Number.isFinite(startup) || startup < 0
          ? "invalid"
          : health.state,
    reason:
      startup === undefined
        ? "not-observed"
        : typeof startup !== "number" || !Number.isFinite(startup) || startup < 0
          ? "malformed"
          : health.reason,
  };
  return out;
}

/** Reads a JSONL file, counting rather than throwing on malformed lines. */
export function readJsonl(
  file: string,
  budget = createAuditReadBudget(),
  sessionKey = basename(file),
): ParsedLines {
  return readParsedSource(file, "transcript", "claude-transcript", budget, sessionKey);
}

/**
 * Sums usage across assistant messages, de-duplicating by `message.id`.
 *
 * Streaming re-emits one line per content block with an IDENTICAL usage
 * payload (894 lines → 461 unique ids in the reference session). Summing
 * without grouping inflates every token figure roughly 2x, so this keeps the
 * LAST line of each id group — the one carrying the final counters.
 */
export function sumTokens(lines: Rec[]): TokenTotals {
  const byId = new Map<string, Rec>();
  let anonymous = emptyTokens();
  for (const l of lines) {
    if (str(l.type) !== "assistant") continue;
    const id = str(path(l, "message", "id"));
    if (id) byId.set(id, l);
    else anonymous = addTokens(anonymous, usageOf(l));
  }
  let total = anonymous;
  for (const l of byId.values()) total = addTokens(total, usageOf(l));
  return total;
}

function usageOf(line: Rec): TokenTotals {
  const u = path(line, "message", "usage");
  if (!isRec(u)) return emptyTokens();
  return {
    input: num(u.input_tokens),
    output: num(u.output_tokens),
    cacheRead: num(u.cache_read_input_tokens),
    cacheCreation: num(u.cache_creation_input_tokens),
    thinking: num(path(u, "output_tokens_details", "thinking_tokens")),
  };
}

/**
 * The price of the agent merely existing: `cache_creation` of its first
 * assistant message, which covers system prompt + CLAUDE.md hierarchy +
 * agent definition + git status.
 */
function startupTokensOf(lines: Rec[]): number {
  for (const l of lines) {
    if (str(l.type) !== "assistant") continue;
    return num(path(l, "message", "usage", "cache_creation_input_tokens"));
  }
  return 0;
}

/** Every `tool_use` block across the assistant messages of one transcript. */
function toolUses(lines: Rec[]): Rec[] {
  const out: Rec[] = [];
  for (const l of lines) {
    if (str(l.type) !== "assistant") continue;
    for (const block of arr(path(l, "message", "content"))) {
      if (isRec(block) && str(block.type) === "tool_use") out.push(block);
    }
  }
  return out;
}

/** Longest blocked-command example kept (R66): enough to recognise the rule's
 *  false positive, short enough that a pasted payload cannot ride along. */
const EXAMPLE_MAX_CHARS = 160;

/**
 * Replace the shapes of secrets a shell command (or a provider error) can carry.
 * Applied BEFORE truncation, so a secret cut in half by a limit cannot survive as
 * a recognisable prefix. Self-contained on purpose (table inside the body): the
 * Pi extension embeds it via `serializeAnonymousFunction`, so it must not
 * reference anything outside its own scope.
 */
export function redactSecrets(text: string): string {
  const redactions: Array<[RegExp, string]> = [
    [/\b(?:gh[opsu]|github_pat)_[A-Za-z0-9_]{8,}/g, "[redacted]"],
    [/\bsk-[A-Za-z0-9_-]{8,}/g, "[redacted]"],
    [/\bAKIA[0-9A-Z]{12,}/g, "[redacted]"],
    [/\bxox[abposr]-[A-Za-z0-9-]{8,}/g, "[redacted]"],
    [/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{8,}/gi, "$1 [redacted]"],
    [/:\/\/[^\s/:@]+:[^\s/@]+@/g, "://[redacted]@"],
    [
      /((?:api[_-]?key|token|passw(?:or)?d|secret|authorization)["']?\s*[:=]\s*)("[^"]*"|'[^']*'|\S+)/gi,
      "$1[redacted]",
    ],
    [/(--(?:api[_-]?key|token|passw(?:or)?d|secret)[= ])\S+/gi, "$1[redacted]"],
    [/\b(?=[A-Za-z_-]*\d)[A-Za-z0-9_-]{40,}\b/g, "[redacted]"],
  ];
  let out = text;
  for (const [re, to] of redactions) out = out.replace(re, to);
  return out;
}

/**
 * A transcript command made safe to print as an example (R66): secrets and
 * tokens replaced, whitespace collapsed, cut to 160 characters.
 *
 * It removes what it recognises and nothing more — it is a floor, not a
 * guarantee — which is why the result only ever reaches the rendered range
 * section and never `rangeMetrics` or a snapshot.
 */
export function redactExample(command: string): string {
  const out = redactSecrets(command.replace(/\s+/g, " ").trim());
  return out.length > EXAMPLE_MAX_CHARS ? `${out.slice(0, EXAMPLE_MAX_CHARS - 1)}…` : out;
}

/** Derive bounded Claude facts locally; supplied internal fields are never trusted. */
function deriveClaudeFacts(raw: unknown): unknown {
  // The SessionStart stdout is far over the string cap: measure it here, from the raw record,
  // and store only the derived size (supplied internal fields are dropped).
  if (isRec(raw) && raw.type === "attachment" && isRec(raw.attachment)) {
    const { _auditClaude: _ignored, ...attachment } = raw.attachment;
    const payload = str(attachment.stdout);
    const at = payload === null ? -1 : payload.indexOf(ENGRAM_CONTEXT_MARKER);
    return {
      ...raw,
      attachment:
        at < 0 || payload === null
          ? attachment
          : { ...attachment, _auditClaude: { injectedChars: payload.length - at } },
    };
  }
  if (!isRec(raw) || !isRec(raw.message) || !Array.isArray(raw.message.content)) return raw;
  const content = raw.message.content.map((block: unknown): unknown => {
    if (!isRec(block)) return block;
    const clean = { ...block };
    delete clean._auditClaude;
    if (raw.type === "user" && block.type === "tool_result") {
      const text =
        typeof block.content === "string"
          ? block.content
          : arr(block.content)
              .slice(0, 128)
              .filter((part): part is Rec => isRec(part) && part.type === "text")
              .map((part) => str(part.text) ?? "")
              .join("\n");
      clean._auditClaude = {
        bytes: resultBytes(block.content),
        cap: /\bstopped at its [1-9]\d*-turn limit\b/.test(text),
        error: classifyToolError(
          typeof block.content === "string" ? block.content : (JSON.stringify(block.content) ?? ""),
        ),
      };
    } else if (raw.type === "assistant" && block.type === "tool_use" && block.name === "Bash") {
      const command = str(path(block, "input", "command"));
      if (command !== null) {
        let example = redactExample(command);
        // Technical strings retain their existing byte ceiling, including multibyte examples.
        while (Buffer.byteLength(example) > AUDIT_READ_LIMITS.technicalBytes)
          example = Array.from(example).slice(0, -2).join("") + "…";
        clean._auditClaude = { example };
      }
    }
    return clean;
  });
  return { ...raw, message: { ...raw.message, content } };
}

/** Assistant messages deduplicated by `message.id` (last line wins, as in
 *  `sumTokens`); a line with no id counts as its own message. */
function uniqueAssistantMessages(lines: Rec[]): Rec[] {
  const byId = new Map<string, Rec>();
  const anonymous: Rec[] = [];
  for (const l of lines) {
    if (str(l.type) !== "assistant") continue;
    const id = str(path(l, "message", "id"));
    if (id) byId.set(id, l);
    else anonymous.push(l);
  }
  return [...anonymous, ...byId.values()];
}

/** Largest single-message context in one transcript (R65). */
function contextPeakOf(lines: Rec[]): number {
  let peak = 0;
  for (const l of uniqueAssistantMessages(lines)) {
    const u = usageOf(l);
    peak = Math.max(peak, u.input + u.cacheRead + u.cacheCreation);
  }
  return peak;
}

/**
 * Compactions in a main-thread transcript (R65). UNVERIFIED shape (F0a probe
 * pending): the host's `compact_boundary` system record is preferred, and the
 * `isCompactSummary` user line is the fallback so one of them being absent does
 * not read as "never compacted". Both present counts the boundaries only.
 */
function countCompactions(lines: Rec[]): number {
  const boundaries = lines.filter((l) => str(l.subtype) === "compact_boundary").length;
  if (boundaries > 0) return boundaries;
  return lines.filter((l) => l.isCompactSummary === true).length;
}

/** Foreground Agent caps are reported in the parent's matching tool result (R41, R42). */
function cappedAgentIds(lines: Rec[], uses: Rec[]): Set<string> {
  const agentUses = new Set(
    uses
      .filter((use) => str(use.name) === "Agent")
      .map((use) => str(use.id))
      .filter((id): id is string => id !== null),
  );
  const capped = new Set<string>();
  for (const line of lines) {
    if (str(line.type) !== "user") continue;
    const agentId = str(path(line, "toolUseResult", "agentId"));
    if (!agentId) continue;
    for (const block of arr(path(line, "message", "content"))) {
      if (
        !isRec(block) ||
        str(block.type) !== "tool_result" ||
        !agentUses.has(str(block.tool_use_id) ?? "")
      )
        continue;
      if (path(block, "_auditClaude", "cap") === true) capped.add(agentId);
    }
  }
  return capped;
}

/**
 * Parent `Agent` call id → the run it created (spec 0042 T10a), read from the
 * same `tool_result.tool_use_id ↔ toolUseResult.agentId` pair as caps. Covers
 * background spawns (`async_launched` carries an `agentId` too). A call a hook
 * denied never spawned: its `toolUseResult` is a string, so it links nothing.
 */
function spawnLinks(lines: Rec[], uses: Rec[]): Map<string, string> {
  const agentUses = new Set(
    uses
      .filter((use) => str(use.name) === "Agent")
      .map((use) => str(use.id))
      .filter((id): id is string => id !== null),
  );
  const links = new Map<string, string>();
  for (const line of lines) {
    if (str(line.type) !== "user") continue;
    const agentId = str(path(line, "toolUseResult", "agentId"));
    if (!agentId) continue;
    for (const block of arr(path(line, "message", "content"))) {
      const id = isRec(block) && str(block.type) === "tool_result" ? str(block.tool_use_id) : null;
      if (id && agentUses.has(id) && !links.has(agentId)) links.set(agentId, id);
    }
  }
  return links;
}

/** Size in bytes of one `tool_result` payload. */
function resultBytes(content: unknown): number {
  if (typeof content === "string") return Buffer.byteLength(content);
  const parts = arr(content);
  if (parts.length > 0 && parts.every((b) => isRec(b) && typeof b.text === "string")) {
    return parts.reduce<number>((n, b) => n + Buffer.byteLength(str((b as Rec).text) ?? ""), 0);
  }
  return Buffer.byteLength(JSON.stringify(content ?? ""));
}

/**
 * What each tool call RETURNED, in one pass over the results: the size per tool
 * (R64, the figure R33 needs for `codegraph_explore`) and, for Bash calls a hook
 * blocked, the redacted command (R66).
 */
function toolResultFacts(
  lines: Rec[],
  uses: Rec[],
): { toolResultBytes: Record<string, number[]>; blockedCommands: Record<string, string> } {
  const byId = new Map<string, Rec>();
  for (const u of uses) {
    const id = str(u.id);
    if (id) byId.set(id, u);
  }
  const toolResultBytes: Record<string, number[]> = {};
  const blockedCommands: Record<string, string> = {};
  for (const l of lines) {
    if (str(l.type) !== "user") continue;
    for (const block of arr(path(l, "message", "content"))) {
      if (!isRec(block) || str(block.type) !== "tool_result") continue;
      const id = str(block.tool_use_id);
      const use = id ? byId.get(id) : undefined;
      const name = (use ? str(use.name) : null) ?? "(unknown)";
      (toolResultBytes[name] ??= []).push(num(path(block, "_auditClaude", "bytes")));
      if (block.is_error !== true || !id || name !== "Bash") continue;
      const example = use ? str(path(use, "_auditClaude", "example")) : null;
      if (example && path(block, "_auditClaude", "error") === "harnessBlock") {
        blockedCommands[id] = example;
      }
    }
  }
  return { toolResultBytes, blockedCommands };
}

const SECRET_PATH_PATTERN =
  /(?:gh[opsu]_[A-Za-z0-9_-]{8,}|sk-[A-Za-z0-9_-]{8,}|(?:api[_-]?key|token|password|secret)\s*[:=])/i;

/** Projects a requested native path into a report-safe workspace location. */
function hasControlCharacter(value: string): boolean {
  return [...value].some((character) => {
    const code = character.charCodeAt(0);
    return code <= 0x1f || code === 0x7f;
  });
}

function safeArtifactLocation(
  rawPath: unknown,
  cwd: string | null,
): ObservedArtifactWrite["location"] {
  if (typeof rawPath !== "string" || rawPath.length === 0 || rawPath.length > 1024) {
    return { state: "redacted" };
  }
  if (hasControlCharacter(rawPath) || SECRET_PATH_PATTERN.test(rawPath) || !cwd) {
    return { state: "redacted" };
  }
  const normalizedPath = rawPath.replaceAll("\\", "/");
  const absolute = resolve(cwd, normalizedPath);
  const relativePath = relative(cwd, absolute);
  if (
    relativePath === "" ||
    relativePath === ".." ||
    relativePath.startsWith(`..${"/"}`) ||
    isAbsolute(relativePath)
  ) {
    return { state: "outside-workspace" };
  }
  return { state: "repo-relative", path: relativePath.replaceAll("\\", "/") };
}

/** Collect native write requests and correlate each only with its matching result. */
function observedArtifactWrites(
  lines: Rec[],
  cwd: string | null,
  actor: ObservedArtifactWrite["actor"],
): ObservedArtifactWrite[] {
  const results = new Map<string, "success" | "failed">();
  for (const line of lines) {
    if (str(line.type) !== "user") continue;
    for (const block of arr(path(line, "message", "content"))) {
      if (!isRec(block) || str(block.type) !== "tool_result") continue;
      const id = str(block.tool_use_id) ?? str(block.toolUseId);
      if (id) results.set(id, block.is_error === true ? "failed" : "success");
    }
  }

  const writes: ObservedArtifactWrite[] = [];
  for (const line of lines) {
    if (str(line.type) !== "assistant") continue;
    for (const block of arr(path(line, "message", "content"))) {
      if (!isRec(block) || str(block.type) !== "tool_use") continue;
      const name = str(block.name);
      const source =
        name === "Write"
          ? "native-write"
          : name === "Edit"
            ? "native-edit"
            : name === "NotebookEdit"
              ? "native-notebook-edit"
              : null;
      if (!source) continue;
      const toolId = str(block.id);
      writes.push({
        actor,
        at: str(line.timestamp),
        source,
        outcome: toolId ? (results.get(toolId) ?? "unknown") : "unknown",
        location: safeArtifactLocation(
          name === "NotebookEdit"
            ? path(block, "input", "notebook_path")
            : path(block, "input", "file_path"),
          cwd,
        ),
      });
    }
  }
  return writes;
}

/**
 * The bucket a call lands in when it happened before the transcript declared any
 * mode. Named rather than folded into a real mode: attributing those calls to
 * whichever mode came later would be inventing data, and they are usually the
 * session's first few.
 */
export const MODE_UNDECLARED = "(undeclared)";

/**
 * Tool calls split by the permission mode in force when each ran (#584).
 *
 * BY POSITION, not by time, and that is forced: a `permission-mode` line of the
 * transcript carries only `{type, sessionId, permissionMode}` — no timestamp to
 * join on. What it does have is its place in an append-only file, interleaved
 * with the messages, so the mode governing a call is the last such line before
 * it. The transitions are the check that this lands right: `EnterPlanMode`
 * shows up under the mode you left, `ExitPlanMode` under `plan`.
 *
 * Why it matters: the report used to publish ONE histogram plus the dominant
 * mode, and a session that switches modes — four of them in the one that
 * motivated this — collapsed into a single pile. Every claim about how the
 * harness behaves outside `auto` was unfalsifiable from the report.
 *
 * Main thread only. A subagent's transcript carries no `permission-mode` line,
 * and inferring its mode from the parent's position at spawn time would be a
 * guess dressed as a measurement.
 *
 * It also counts, per segment, the Bash calls the host's built-in read-only set
 * resolved without the classifier (#730): same walk, same attribution, so the
 * discount can never land on a mode the call did not run under.
 */
function countByMode(lines: Rec[]): {
  toolCountsByMode: Record<string, Record<string, number>>;
  classifierExemptBashByMode: Record<string, number>;
} {
  const byMode: Record<string, Record<string, number>> = {};
  /** The exempt Bash calls (#730), attributed to the same segment as the call
   *  itself — one walk, because a second one would be the same walk with a
   *  chance to disagree about which mode a line fell under. */
  const exemptByMode: Record<string, number> = {};
  let mode = MODE_UNDECLARED;
  for (const l of lines) {
    const type = str(l.type);
    if (type === "permission-mode") {
      mode = str(l.mode) ?? str(l.permissionMode) ?? mode;
      continue;
    }
    if (type !== "assistant") continue;
    for (const block of arr(path(l, "message", "content"))) {
      if (!isRec(block) || str(block.type) !== "tool_use") continue;
      const name = str(block.name);
      if (!name) continue;
      const bucket = (byMode[mode] ??= {});
      bucket[name] = (bucket[name] ?? 0) + 1;
      if (name !== "Bash") continue;
      const cmd = str(path(block, "input", "command"));
      if (cmd && isClassifierExemptCommand(cmd)) {
        exemptByMode[mode] = (exemptByMode[mode] ?? 0) + 1;
      }
    }
  }
  return { toolCountsByMode: byMode, classifierExemptBashByMode: exemptByMode };
}

/**
 * Shell binaries whose job is to read or search files — the ones with a native
 * equivalent (`Read`, `Grep`, `Glob`) that costs no classifier round-trip and
 * no permission prompt.
 *
 * Deliberately excludes everything else a session runs through the shell —
 * `git`, `gh`, package managers, `docker` — because those have no native lane
 * to switch to, and counting them would measure how much shell work the task
 * needed rather than which lane the reader chose.
 *
 * `git grep` is the exception, and the rationale above is exactly why (#720):
 * its native lane IS `Grep`. Excluding it with the rest of `git` left the one
 * shell search that no layer could see — the guard anchored four verbs, the
 * miner scored the same four, and this set excluded the whole binary — so after
 * the guard shipped it was the minimum-friction way to keep the habit and drop
 * out of every measurement at once. The rest of `git` stays out.
 */
const READ_LANE_BINARIES = new Set([
  "cat",
  "head",
  "tail",
  "nl",
  "less",
  "more",
  "grep",
  "egrep",
  "fgrep",
  "rg",
  "ag",
  "ack",
  "find",
  "ls",
  "tree",
  "wc",
  "awk",
  "cut",
]);

/**
 * The executable ONE segment of a command runs, or `""` when it names none.
 *
 * Extracted from `leadingBinary` rather than duplicated: that one names a whole
 * command by its first segment, while `isClassifierExemptCommand` has to clear
 * EVERY segment, and two spellings of "which binary is this" would drift.
 */
function segmentBinary(segment: string): string {
  for (const token of segment.trim().split(/\s+/)) {
    if (!token) continue;
    // `FOO=bar cmd` — the assignments prefix the real command, so skip them
    // WITHIN the segment. Skipping to the next segment instead read
    // `LC_ALL=C grep foo` as having no command at all.
    if (token.includes("=") && !token.startsWith("/")) continue;
    return token.split("/").pop() ?? "";
  }
  return "";
}

/**
 * Where one command ends and the next begins: `&&`, `||`, `;`, `|`, and a
 * NEWLINE.
 *
 * The `||` alternative precedes `|` on purpose — reversed, every `||` would
 * split into two empty segments.
 *
 * `\r?\n` is a separator like any other and leaving it out was a real hole:
 * `isClassifierExemptCommand` saw `"cat package.json\npnpm build"` as ONE
 * segment and judged the whole call by its first line, so a `pnpm build` — a
 * command auto mode charges for with certainty, since it suspends exactly those
 * package-manager `allow` rules — was discounted. `leadingBinary` is unmoved by
 * this: it already tokenized on `/\s+/`, which crosses the newline, so
 * `"ls\nrm"` named `ls` before and names `ls` now.
 */
const SEGMENT_SEPARATORS = /&&|\|\||;|\||\r?\n/;

/**
 * The leading executable of a command: the one that decides what it IS.
 *
 * Skips a leading `cd <dir> &&` (a prefix, not the work) and env assignments.
 * Only the FIRST segment is read: `grep foo | head` is a search, `git log |
 * grep x` is not — the pipeline is named by what produces the data.
 */
function leadingBinary(command: string): string {
  const withoutCd = command.trim().replace(/^cd\s+(?:"[^"]*"|'[^']*'|\S+)\s*&&\s*/, "");
  for (const part of withoutCd.split(SEGMENT_SEPARATORS)) {
    const bin = segmentBinary(part);
    if (bin) return bin;
  }
  return "";
}

/**
 * Is this Bash call doing a file read or search?
 *
 * `sed` only counts with `-n`, which is the print-a-span form. Plain `sed` is
 * a stream editor — `sed -i` writes — and calling that a read would credit the
 * lane for an edit.
 */
export function isReadLaneCommand(command: string): boolean {
  const bin = leadingBinary(command);
  if (bin === "sed") return /\bsed\s+-n\b/.test(command);
  if (bin === "git") return isReadOnlyGitCommand(command);
  return READ_LANE_BINARIES.has(bin);
}

/**
 * The one `git` form this module recognizes as a pure read: `git grep`.
 *
 * Deliberately not a list of every read-only verb. The host documents its
 * built-in set as including "read-only forms of `git`" without saying WHICH, so
 * anything beyond what the repo already distinguishes would be a guess — and a
 * guess here inflates the discount and breaks the ceiling (see
 * `isClassifierExemptCommand`). `git status` and friends keep paying.
 *
 * The `git(… -opt …)*` middle is the shape the guards use for `git -C … commit`:
 * a global option may carry its value glued with `=` or as the next token.
 */
function isReadOnlyGitCommand(segment: string): boolean {
  return /^\s*git(\s+-[a-zA-Z-]+(=\S+)?(\s+[^-]\S*)?)*\s+grep(\s|$)/.test(segment);
}

/**
 * The host's OWN built-in read-only shell set, as its permissions doc
 * enumerates it — the commands Claude Code "runs without a permission prompt in
 * every mode", which is what puts them ahead of auto mode's classifier.
 *
 * NOT the same list as `READ_LANE_BINARIES`, and merging the two would corrupt
 * both numbers. That set answers "did this command do work a native `Read`/
 * `Grep` would have done", so it includes tools the host never pre-approved —
 * `rg`, `awk`, `cut`, `nl`, `tree`, `less`, `ag`, `ack` — and those DO pay a
 * classifier round-trip. This set answers a different question: "can we prove
 * the host resolved this before the classifier saw it". The overlap is a
 * coincidence of subject matter, not a shared definition.
 *
 * The doc's verb is "includes", not "consists of", so the real set is at least
 * this large. Being short here only under-counts the discount, which keeps the
 * published figure a valid ceiling; being long would break it.
 *
 * `find` IS in the host's list and is deliberately left out of this one. The
 * decision here is made by the binary that leads a segment, and `find` changes
 * nature with its flags: `-exec`/`-execdir`/`-ok`/`-okdir` run an arbitrary
 * command, `-delete`/`-fprint`/`-fls` write. `find . -name '*.ts' -exec npx
 * prettier --write {} +` is not a read by any reading, and a set keyed on the
 * binary cannot say so without a flag parser somebody has to keep exhaustive
 * forever — one missed predicate and the ceiling is broken again. Omitting it
 * costs a slightly looser ceiling, which is the safe direction of the error.
 *
 * The same question was put to the thirteen that remain and none has that
 * shape: none of them gains an "execute this" or "write that" flag, and the
 * only way they touch a file is a redirect, which the predicate already
 * rejects. The searcher that DOES take one — `rg --pre <cmd>`, a command per
 * file — is the very reason `rg` was never pre-approved, and it is not here.
 */
const HOST_READ_ONLY_BINARIES = new Set([
  "ls",
  "cat",
  "echo",
  "pwd",
  "head",
  "tail",
  "grep",
  "wc",
  "which",
  "diff",
  "stat",
  "du",
  "cd",
]);

/** Past this length the host states it stops parsing and prompts instead, so
 *  nothing about such a command can be proven exempt. */
const HOST_PARSE_LIMIT = 10_000;

/**
 * Can we PROVE this Bash call skipped auto mode's classifier? (#730)
 *
 * The host resolves its built-in read-only set with no prompt in every mode,
 * and its decision order puts that step before the classifier — so a command
 * made only of those binaries demonstrably cost no round-trip. Everything else
 * is charged, including commands that probably were free: this returns the
 * subset we can defend, which is what keeps the signal's figure a ceiling.
 *
 * Conservative at every fork, because a false positive here silently deletes a
 * real cost from the report:
 *  - EVERY segment must lead with a set binary — separated by `&&`, `||`, `;`,
 *    `|` or a NEWLINE — so one `pnpm build` anywhere in the call disqualifies
 *    it, which is what the host does too;
 *  - a redirect, a heredoc, a command substitution or a bare `&` means the text
 *    no longer describes what will run;
 *  - `cd` + `git` is excluded by name — the doc lists that exact pairing as
 *    prompting even though each half is read-only on its own;
 *  - past `HOST_PARSE_LIMIT` characters the host does not parse at all.
 */
export function isClassifierExemptCommand(command: string): boolean {
  if (command.length > HOST_PARSE_LIMIT) return false;
  // Redirects and heredocs add a check on the target; `$(…)`/backticks hide a
  // second command entirely. Either way the leading binaries stop being
  // evidence of what the call does.
  if (/[<>]/.test(command)) return false;
  if (/\$\(|`/.test(command)) return false;
  // A lone `&` backgrounds the left side and runs the right one — a separator
  // this parser does not split on, so `ls & rm -rf /` would read as an `ls`.
  if (/(^|[^&])&($|[^&])/.test(command)) return false;

  let sawCd = false;
  let sawGit = false;
  let commands = 0;
  for (const segment of command.split(SEGMENT_SEPARATORS)) {
    // A blank segment is punctuation, not a command: `ls;` and a trailing
    // newline both leave one behind, and charging for it would be charging for
    // whitespace. A segment that HAS text but names no binary (`FOO=bar` on its
    // own) is a different thing and still disqualifies.
    if (segment.trim() === "") continue;
    const bin = segmentBinary(segment);
    if (!bin) return false;
    commands++;
    if (bin === "git") {
      if (!isReadOnlyGitCommand(segment)) return false;
      sawGit = true;
      continue;
    }
    if (!HOST_READ_ONLY_BINARIES.has(bin)) return false;
    if (bin === "cd") sawCd = true;
  }
  // Nothing but whitespace and separators proves nothing — an empty command
  // must not come out exempt by vacuity.
  if (commands === 0) return false;
  return !(sawCd && sawGit);
}

/**
 * Is this Bash call WRITING a file? (#722)
 *
 * The three forms are not invented here: they are the ones `guard-destructive`
 * rule 6 already recognizes, and its table states each exclusion as
 * load-bearing — `>>` appends after the blocks and invalidates no hash, `tee -a`
 * is an append too. Mirroring that list instead of writing a fourth definition
 * is the same choice #699 made for "source file": one definition, several
 * consumers, or they drift and the gap is exactly what nobody measures.
 *
 * What this is FOR is the half nobody could size. Rule 6 only blocks writes to
 * MANAGED targets, and `signals.ts` keeps writes out of the read-lane ratio on
 * purpose, so a `sed -i` over `src/foo.ts` touched no layer and entered no
 * number. The lane where 80.4% of the calls live had no instrument at all.
 *
 * Approximate by construction, and in the safe direction: it reads the command
 * text, so a write hidden behind `sh -c` or a variable does not count. An
 * undercount of a habit is a floor; inventing writes would be worse.
 */
export function isWriteLaneCommand(command: string): boolean {
  // `>>` and `>|` differ by one character and mean opposite things, so the
  // redirect test runs on the raw text rather than through the binary.
  if (/(^|[^>\d])>(?![>])\|?\s*[^\s|&;]/.test(command)) return true;
  if (/\bsed\s+(-[A-Za-z]*\s+)*-[A-Za-z]*i\b/.test(command)) return true;
  // `tee -a` appends; bare `tee` overwrites.
  if (/\btee\b(?![^|&;]*\s-a\b)/.test(command)) return true;
  return false;
}

/** How many of these Bash calls wrote a file (#722). */
function countShellWrites(uses: Rec[]): number {
  let n = 0;
  for (const u of uses) {
    if (str(u.name) !== "Bash") continue;
    const cmd = str(path(u, "input", "command"));
    if (cmd && isWriteLaneCommand(cmd)) n++;
  }
  return n;
}

/** How many of these Bash calls the host's read-only set resolved before the
 *  classifier could see them (#730). Flat, for a subagent whose transcript
 *  declares no permission mode. */
function countClassifierExemptBash(uses: Rec[]): number {
  let n = 0;
  for (const u of uses) {
    if (str(u.name) !== "Bash") continue;
    const cmd = str(path(u, "input", "command"));
    if (cmd && isClassifierExemptCommand(cmd)) n++;
  }
  return n;
}

/** How many of these Bash calls read or searched files. */
function countShellReads(uses: Rec[]): number {
  let n = 0;
  for (const u of uses) {
    if (str(u.name) !== "Bash") continue;
    const cmd = str(path(u, "input", "command"));
    if (cmd && isReadLaneCommand(cmd)) n++;
  }
  return n;
}

/**
 * model id → assistant messages it served, for the main thread.
 *
 * Counted rather than picked: `agentRun` takes the FIRST model it sees because
 * a subagent runs on one, but the orchestrator can switch with `/model` and a
 * single winner would describe neither half of such a session.
 */
function countModels(lines: Rec[]): Record<string, number> {
  const models: Record<string, number> = {};
  for (const l of lines) {
    if (str(l.type) !== "assistant") continue;
    const model = str(path(l, "message", "model"));
    if (model) models[model] = (models[model] ?? 0) + 1;
  }
  return models;
}

function countTools(uses: Rec[]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const u of uses) {
    const name = str(u.name);
    if (name) counts[name] = (counts[name] ?? 0) + 1;
  }
  return counts;
}

/**
 * Skills TOUCHED, with how we learned about each.
 *
 * "Touched", not "used", and the distinction is not pedantry: an `auditor` in
 * the reference session opened eleven `SKILL.md` files one by one because it was
 * AUDITING them. Reading a skill to apply it and reading it to review it are the
 * same event in the transcript, so no criterion over content can separate them.
 * The provenance label is what keeps the report honest about that: it reports
 * how the skill was detected and lets the reader judge, instead of asserting a
 * use it cannot observe.
 *
 * The explicit `Skill` tool is the documented path but in practice barely used:
 * the reference session shows 0 `Skill` calls and 34 `SKILL.md` files opened
 * through Read/Bash. Counting only the tool would report "no skills" — false.
 */
function collectSkills(
  uses: Rec[],
  lines: Rec[] = [],
): {
  skills: SkillUse[];
  discarded: number;
  attributionRecords: number;
} {
  /** slug → how we learned about it. Stronger sources overwrite weaker ones,
   *  in the order `SkillSource` documents. */
  const found = new Map<string, SkillSource>();
  let discarded = 0;

  /**
   * The span the host attributed to a skill (#725).
   *
   * Read from the RECORDS, not the tool uses: `attributionSkill` is a top-level
   * field of each `assistant` record while a skill is active, so it is the only
   * source that survives a subagent — which inherits the attribution without
   * ever calling the `Skill` tool itself.
   *
   * Defensive on every access, like the rest of this parser: the field is
   * undocumented and the host's docs say the format changes between versions.
   * `attributionRecords` comes back so the caller can tell "the host marked
   * nothing" apart from "no skill was worked under".
   */
  const attributed = new Map<string, { records: number; outputTokens: number }>();
  for (const line of lines) {
    if (str(line.type) !== "assistant") continue;
    const slug = str(line.attributionSkill);
    if (slug === null || slug === "") continue;
    const entry = attributed.get(slug) ?? { records: 0, outputTokens: 0 };
    entry.records += 1;
    entry.outputTokens += num(path(line, "message", "usage", "output_tokens"));
    attributed.set(slug, entry);
  }

  for (const u of uses) {
    const name = str(u.name);
    if (name === "Skill") {
      const s = str(path(u, "input", "skill"));
      if (s) found.set(s, "skill-tool");
      continue;
    }
    const haystack = str(path(u, "input", "command")) ?? str(path(u, "input", "file_path")) ?? "";

    // A command that ENUMERATES the skills directory is not using any skill —
    // it is looking at the shelf. The old criterion counted every slug such a
    // command printed, which is how one auditor was credited with eleven skills
    // for a single `ls`. Every match in this command is discarded, not just the
    // ambiguous ones: the distinguishing fact is the SHAPE OF THE COMMAND, not
    // the shape of each path it happens to contain.
    if (isDirectoryListing(haystack)) {
      for (const m of haystack.matchAll(SKILL_PATH_RE)) if ((m[1]?.length ?? 0) > 2) discarded++;
      continue;
    }

    for (const m of haystack.matchAll(SKILL_PATH_RE)) {
      const slug = m[1];
      // Skip 1-2 char segments: those are placeholders from documentation and
      // globs (`<id>/SKILL.md`, `*/SKILL.md`), never real skill slugs.
      // Skip 1-2 char segments AND the literal glob: `*/SKILL.md` does not
      // match `[\w-]+` anyway, which is why a `for f in .claude/skills/*/SKILL.md`
      // never inflated the count in the first place — verified against the
      // reference session before trusting it.
      if (!slug || slug.length <= 2) continue;
      if (!found.has(slug)) found.set(slug, "skill-md");
    }
  }

  // Attribution outranks a file having been opened, and is outranked by an
  // explicit invocation in THIS transcript — see `SkillSource`.
  for (const slug of attributed.keys()) {
    if (found.get(slug) !== "skill-tool") found.set(slug, "attribution");
  }

  const skills = [...found.entries()]
    .map(([slug, source]) => {
      const span = attributed.get(slug);
      return span
        ? {
            slug,
            source,
            attributedRecords: span.records,
            attributedOutputTokens: span.outputTokens,
          }
        : { slug, source };
    })
    .sort((a, b) => a.slug.localeCompare(b.slug));
  const attributionRecords = [...attributed.values()].reduce((sum, e) => sum + e.records, 0);
  return { skills, discarded, attributionRecords };
}

/** Commands that ENUMERATE rather than read: `ls`, `find`, `tree`, `glob`. The
 *  test is on the leading verb, so `cat .claude/skills/x/SKILL.md` is untouched
 *  no matter what its path looks like. */
function isDirectoryListing(command: string): boolean {
  return /(^|[;&|]\s*)(ls|find|tree|du|stat)\s/.test(command);
}

/**
 * MCP calls grouped by server: `mcp__engram__mem_save` becomes
 * `{ engram: { mem_save: 1 } }`.
 *
 * The transcript records MCP tools as ordinary flat tool names, so the data was
 * always there — nothing grouped it, and "did this agent reach engram at all?"
 * had no answer short of eyeballing `toolCounts`.
 */
function collectMcpCalls(uses: Rec[]): Record<string, Record<string, number>> {
  const servers: Record<string, Record<string, number>> = {};
  for (const u of uses) {
    const name = str(u.name);
    const m = name?.match(/^mcp__([^_]+(?:_[^_]+)*?)__(.+)$/);
    if (!m) continue;
    const [, server, op] = m;
    if (!server || !op) continue;
    servers[server] ??= {};
    servers[server][op] = (servers[server][op] ?? 0) + 1;
  }
  return servers;
}

/**
 * The heading engram's `/context` endpoint puts at the top of what it returns.
 *
 * Detection hangs on this literal, so it is worth saying what it is: the string
 * comes from the engram binary rendering the project's memory, and the plugin's
 * `session-start.sh` prints that body verbatim to stdout, where the host reads
 * it as `additionalContext`. It is NOT prose from the plugin's own protocol
 * block — that block is printed above it and is doctrine, not a read.
 */
const ENGRAM_CONTEXT_MARKER = "## Memory from Previous Sessions";

/**
 * Memory a `SessionStart` hook injected into this session without a tool call.
 *
 * The read this finds is the one the whole issue is about (#728): the plugin's
 * hook fetches the project's memory at startup and the host splices it into the
 * context, so the largest engram read of the session is invisible to every
 * count of `mem_search`. Measured over the 196 transcripts on the machine this
 * was written from: 195 carry it, 207 injections in all (a session can get a
 * second one from `SessionStart:compact`), median 7.8k characters against a max
 * of 11k.
 *
 * Two conditions, and both are load-bearing:
 *  - `hookEvent === "SessionStart"`, which is what separates the injection from
 *    an explicit `mem_context` call. That call's `tool_result` carries the same
 *    marker, and counting it here would double it against `mcpCalls`: 13 such
 *    lines across those same transcripts.
 *  - the marker inside the hook's own `stdout`. `attachment.content` is where
 *    the host puts a `<persisted-output>` placeholder when the payload is
 *    large, and the marker sits ~7k characters in — past the 2KB preview — so
 *    `content` is the field that can silently under-report. `stdout` carried
 *    the full payload in 207 of 207 occurrences.
 *
 * The size is measured FROM the marker: everything above it is the plugin's
 * protocol text, which is instruction rather than memory. Folding it in would
 * inflate every read by the doctrine that ships with it — measured at 1,974
 * characters in 195 of those 207 injections, and 2,114-2,136 in the other 12.
 */
function collectInjectedContext(lines: Rec[]): Record<string, InjectedContext> {
  const injected: Record<string, InjectedContext> = {};
  for (const l of lines) {
    if (str(l.type) !== "attachment") continue;
    const a = l.attachment;
    if (!isRec(a) || str(a.hookEvent) !== "SessionStart") continue;
    const chars = path(a, "_auditClaude", "injectedChars");
    if (typeof chars !== "number") continue;
    const entry = (injected.engram ??= { count: 0, chars: 0 });
    entry.count++;
    entry.chars += chars;
  }
  return injected;
}

function compactionRecovery(lines: Rec[]): CompactionRecovery {
  const summary: CompactionRecovery = { total: 0, contextRestored: 0, pending: 0 };
  let pending = false;
  const boundaries = lines.some((line: Rec): boolean => str(line.subtype) === "compact_boundary");
  for (const line of lines) {
    if (str(line.subtype) === "compact_boundary" || (!boundaries && line.isCompactSummary === true))
      pending = observeCompaction(summary, "boundary", pending);
    const attachment = line.attachment;
    if (
      str(line.type) === "attachment" &&
      isRec(attachment) &&
      str(attachment.hookEvent) === "SessionStart" &&
      str(attachment.type) === "hook_success" &&
      typeof attachment.stdout === "string" &&
      hasContextText(attachment.stdout) &&
      (attachment.source === "compact" || attachment.hookName === "SessionStart:compact")
    )
      pending = observeCompaction(summary, "context", pending);
  }
  return summary;
}

/**
 * What caused ONE error result, by the only part of it that is stable.
 *
 * Order matters where a message could satisfy two rules: a guard block is
 * reported as a block, not as the `<tool_use_error>` it happens to arrive in.
 */
function classifyToolError(text: string): keyof ToolErrors {
  if (HARNESS_BLOCK_PATTERNS.some((p) => text.includes(p))) return "harnessBlock";
  if (PERMISSION_DENIED_PATTERNS.some((p) => text.includes(p))) return "permissionDenied";
  if (text.includes("No such tool available")) return "toolUnavailable";
  if (text.includes("String to replace not found")) return "editMiss";
  // The shell's own failures arrive as the tool result's first line, so the
  // prefix is the test — `includes` would also match a command that merely
  // PRINTED the words while succeeding at something else.
  if (text.trimStart().startsWith("Exit code ")) return "shellFailure";
  return "other";
}

/**
 * Every error result that reached the model's context (and so cost tokens),
 * grouped by cause.
 *
 * This loop already visited each of these blocks; until #686 it returned a
 * single integer and dropped 70% of what it had read.
 */
function countToolErrors(lines: Rec[]): ToolErrors {
  const errors = emptyToolErrors();
  for (const l of lines) {
    if (str(l.type) !== "user") continue;
    for (const block of arr(path(l, "message", "content"))) {
      if (!isRec(block) || block.is_error !== true) continue;
      const error = str(path(block, "_auditClaude", "error"));
      const text =
        typeof block.content === "string" ? block.content : (JSON.stringify(block.content) ?? "");
      const cause =
        error && Object.hasOwn(errors, error)
          ? (error as keyof ToolErrors)
          : classifyToolError(text);
      errors[cause]++;
    }
  }
  return errors;
}

/**
 * Blocks and denials, which is what `frictionEvents` has always meant.
 *
 * Deriving it keeps the existing signal and the published JSON on the same axis
 * they were on — the breakdown widens what is RECORDED, not what this number
 * counts. It does move by the two blocks the pattern list used to miss, and
 * that difference is the bug being fixed.
 */
function frictionOf(errors: ToolErrors): number {
  return errors.harnessBlock + errors.permissionDenied;
}

/** Both error fields of a card, from a single pass over the transcript. */
function errorFields(lines: Rec[]): { frictionEvents: number; toolErrors: ToolErrors } {
  const toolErrors = countToolErrors(lines);
  return { frictionEvents: frictionOf(toolErrors), toolErrors };
}

/**
 * Bash commands issued 3+ times in one run.
 *
 * Repetition is the cheapest rework signal there is: the same quality gate run
 * five times, or a command retried after a block, costs full tokens each time
 * because every result re-enters the context.
 */
function repeatedCommands(uses: Rec[]): Record<string, number> {
  const counts = new Map<string, number>();
  for (const u of uses) {
    if (str(u.name) !== "Bash") continue;
    const cmd = str(path(u, "input", "command"));
    if (!cmd) continue;
    const key = cmd.replace(/\s+/g, " ").trim();
    if (key) counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  const out: Record<string, number> = {};
  for (const [cmd, n] of counts) {
    if (n >= 3) out[cmd.length > 120 ? cmd.slice(0, 120) + "…" : cmd] = n;
  }
  return out;
}

/** The harness's own review verdict, when the agent emitted one. */
function findVerdict(lines: Rec[]): "APPROVED" | "CHANGES_REQUESTED" | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (!l || str(l.type) !== "assistant") continue;
    for (const block of arr(path(l, "message", "content"))) {
      const text = isRec(block) ? (str(block.text) ?? "") : "";
      if (text.includes("CHANGES_REQUESTED")) return "CHANGES_REQUESTED";
      if (text.includes("APPROVED")) return "APPROVED";
    }
  }
  return null;
}

function lastAssistantContent(lines: Rec[]): unknown {
  for (let i = lines.length - 1; i >= 0; i--)
    if (str(lines[i]?.type) === "assistant") return path(lines[i]!, "message", "content");
  return undefined;
}

function timestamps(lines: Rec[]): { first: string; last: string } {
  let first = "";
  let last = "";
  for (const l of lines) {
    const t = utc(l.timestamp);
    if (!t) continue;
    if (!first || t < first) first = t;
    if (!last || t > last) last = t;
  }
  return { first, last };
}

function durationMs(first: string, last: string): number {
  const a = Date.parse(first);
  const b = Date.parse(last);
  return Number.isFinite(a) && Number.isFinite(b) && b >= a ? b - a : 0;
}

/** Parses one subagent transcript plus its sidecar meta.json. */
export function parseAgentRun(
  jsonlFile: string,
  budget = createAuditReadBudget(),
): AgentRun | null {
  const { lines, health } = readJsonl(jsonlFile, budget);
  if (lines.length === 0) return null;

  const agentId =
    str(lines.find((l) => str(l.agentId))?.agentId) ??
    basename(jsonlFile)
      .replace(/^agent-/, "")
      .replace(/\.jsonl$/, "");

  // The sidecar is the authoritative source of agentType (77/77 present in the
  // reference session); absent, the caller supplies the parent's subagent_type.
  let agentType = "unknown";
  let description = "";
  let spawnDepth = 1;
  const metaFile = jsonlFile.replace(/\.jsonl$/, ".meta.json");
  if (existsSync(metaFile)) {
    try {
      const metadataStat = lstatSync(metaFile);
      if (
        !metadataStat.isFile() ||
        metadataStat.size > budget.diagnostics.limits.normalizedFactBytes ||
        metadataStat.uid !== process.getuid?.() ||
        !retainAuditPath(budget, metaFile)
      ) {
        omitAuditFacts(budget);
        throw new Error("unqualified-agent-metadata");
      }
      const fd = openSync(metaFile, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
      let raw: Buffer;
      try {
        const opened = fstatSync(fd);
        const buffer = Buffer.alloc(budget.diagnostics.limits.normalizedFactBytes + 1);
        const bytes = readSync(fd, buffer, 0, buffer.length, 0);
        const current = lstatSync(metaFile);
        if (
          !opened.isFile() ||
          opened.uid !== process.getuid?.() ||
          bytes >= buffer.length ||
          opened.dev !== current.dev ||
          opened.ino !== current.ino ||
          opened.dev !== metadataStat.dev ||
          opened.ino !== metadataStat.ino
        ) {
          omitAuditFacts(budget);
          throw new Error("changed-agent-metadata");
        }
        raw = buffer.subarray(0, bytes);
      } finally {
        closeSync(fd);
      }
      const decoded: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw));
      const normalized = normalizeAuditRecord(decoded, "metadata");
      if (normalized.omitted) omitAuditFacts(budget, normalized.omitted);
      const meta = normalized.value;
      if (isRec(meta)) {
        agentType = str(meta.agentType) ?? agentType;
        description = str(meta.description) ?? "";
        spawnDepth = num(meta.spawnDepth) || 1;
      }
    } catch {
      // A corrupt sidecar must not lose the agent: keep the transcript data.
    }
  }

  const { first, last } = timestamps(lines);
  const uses = toolUses(lines);
  const model = lines
    .map((l) => (str(l.type) === "assistant" ? str(path(l, "message", "model")) : null))
    .find((m): m is string => m !== null);

  const skills = collectSkills(uses, lines);
  const cwd = str(lines.find((l) => str(l.cwd))?.cwd);
  const facts = toolResultFacts(lines, uses);
  return {
    agentId,
    availability: {
      ...usageEvidence(lines, health),
      tools: health,
      durationMs: {
        ...health,
        state: first && last && first !== last ? "partial" : "unavailable",
        reason: first && last && first !== last ? "ownership-unknown" : "not-observed",
      },
    },
    agentType,
    model: model ?? null,
    description,
    startedAt: first,
    endedAt: last,
    durationMs: durationMs(first, last),
    spawnDepth,
    tokens: sumTokens(lines),
    startupTokens: startupTokensOf(lines),
    overlapsWith: [],
    toolCounts: countTools(uses),
    skillsRead: skills.skills.map((sk) => sk.slug),
    skills: skills.skills,
    skillsDiscarded: skills.discarded,
    skillAttributionRecords: skills.attributionRecords,
    mcpCalls: collectMcpCalls(uses),
    // Filled by `buildReport`, which is where the harness catalog lives.
    mcpReach: {},
    mcpBarredTokens: {},
    // Filled by `attachHookEvents` once the session log has been read: the
    // events live in the harness's own log, not in the transcript.
    hookEvents: [],
    ...errorFields(lines),
    repeatedCommands: repeatedCommands(uses),
    classifierExemptBash: countClassifierExemptBash(uses),
    verdict: findVerdict(lines),
    handoffBlocked: closedAgentResult(lastAssistantContent(lines)).handoffBlocked,
    observedArtifactWrites: observedArtifactWrites(lines, cwd, agentId),
    turns: uniqueAssistantMessages(lines).length,
    // The marker lives in the parent's Agent tool_result, not this transcript.
    turnLimitHit: false,
    toolResultBytes: facts.toolResultBytes,
    contextPeak: contextPeakOf(lines),
    blockedCommands: facts.blockedCommands,
  };
}

/**
 * Isolated adapter for a Codex rollout (`rollout-*-<id>.jsonl`, spec 0041 R24).
 *
 * The rollout format is not a documented interface (design F13), and its lines
 * hold the user's prompts, code and tool output — so this is the ONLY code that
 * reads one, and it reads by key: record `type`, `payload.type`, tool `name`,
 * timestamps and the model/version identifiers. No text field (message
 * `content`, tool `input`/`arguments`/`output`, reasoning) is ever read, copied
 * or returned. Returns `unavailable` — never throws — when the file is absent or
 * unreadable.
 */
/** Pinned provider fields keep defaults unknown and derived subsets explicit. */
function codexResponseFact(
  payload: Rec,
  at: string | null,
  model: string | null,
): CodexResponseFact {
  const names: Record<CodexUsageComponent, string> = {
    inputTotal: "input_tokens",
    ordinaryInput: "",
    cacheRead: "cached_input_tokens",
    cacheWrite: "cache_write_input_tokens",
    output: "output_tokens",
    reasoning: "reasoning_output_tokens",
    totalTokens: "total_tokens",
  };
  const usage = isRec(payload.usage) ? payload.usage : {};
  const values = {} as Record<CodexUsageComponent, number | null>;
  const evidence = {} as Record<CodexUsageComponent, MetricEvidence>;
  for (const component of Object.keys(names) as CodexUsageComponent[]) {
    const raw = usage[names[component]];
    const valid = typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0;
    const defaultCapable = ["cacheRead", "cacheWrite", "reasoning"].includes(component);
    values[component] = valid && (!defaultCapable || raw > 0) ? raw : null;
    evidence[component] = {
      state:
        values[component] !== null
          ? "observed"
          : raw !== undefined && !valid
            ? "invalid"
            : "unavailable",
      reason:
        values[component] !== null
          ? null
          : raw !== undefined && !valid
            ? "malformed"
            : "not-observed",
      source: "rollout",
      adapter: "codex-rollout",
      sourceVersion: "0.160.0",
    };
  }
  const invalidate = (component: CodexUsageComponent): void => {
    values[component] = null;
    evidence[component] = { ...evidence[component], state: "invalid", reason: "malformed" };
  };
  for (const component of ["cacheRead", "cacheWrite"] as const) {
    const raw = usage[names[component]];
    if (values.inputTotal === 0 && (raw === undefined || raw === 0)) {
      values[component] = 0;
      evidence[component] = { ...evidence.inputTotal };
    } else if (values.inputTotal !== null && typeof raw === "number" && raw > values.inputTotal)
      invalidate(component);
  }
  if (
    values.output === 0 &&
    (usage.reasoning_output_tokens === undefined || usage.reasoning_output_tokens === 0)
  ) {
    values.reasoning = 0;
    evidence.reasoning = { ...evidence.output };
  } else if (
    values.output !== null &&
    typeof usage.reasoning_output_tokens === "number" &&
    usage.reasoning_output_tokens > values.output
  )
    invalidate("reasoning");
  if (values.inputTotal !== null && values.cacheRead !== null && values.cacheWrite !== null) {
    if (values.cacheRead + values.cacheWrite > values.inputTotal) {
      invalidate("cacheRead");
      invalidate("cacheWrite");
    } else {
      values.ordinaryInput = values.inputTotal - values.cacheRead - values.cacheWrite;
      evidence.ordinaryInput = { ...evidence.inputTotal };
    }
  }
  if (values.inputTotal !== null && values.output !== null) {
    const total = values.inputTotal + values.output;
    if (
      !Number.isSafeInteger(total) ||
      (usage.total_tokens !== undefined && usage.total_tokens !== total)
    )
      invalidate("totalTokens");
    else {
      values.totalTokens = total;
      evidence.totalTokens = { ...evidence.inputTotal };
    }
  }
  return {
    threadId: str(payload.thread_id)!,
    rootSessionId: str(payload.session_id)!,
    turnId: str(payload.turn_id)!,
    responseId: str(payload.response_id)!,
    at,
    model,
    values,
    evidence,
  };
}

/** Sanitized response and activity facts require explicit pinned owner IDs, never file order. */
function readCodexRollout(
  rolloutFile: string | null | undefined,
  sessionId: string,
  selected?: RegisteredCodexChild["binding"],
  budget = createAuditReadBudget(),
): NonNullable<SessionAudit["rollout"]> {
  if (!rolloutFile) return { status: "unavailable", reason: "missing" };
  const parsed = readParsedSource(rolloutFile, "rollout", "codex-rollout", budget, sessionId);
  if (parsed.health.state === "unavailable" && parsed.health.reading?.sourceStatus !== "observed")
    return {
      status: "unavailable",
      reason: existsSync(rolloutFile) ? "unreadable" : "missing",
      health: parsed.health,
    };
  const facts: CodexRolloutFacts = {
    status: "parsed",
    cliVersion: null,
    turns: 0,
    toolCalls: {},
    models: {},
    firstTs: null,
    lastTs: null,
    parseErrors: 0,
    health: parsed.health,
  };
  let ownFrom: string | null = null;
  let ownTo: string | null = null;
  if (facts.health?.state === "invalid")
    return { status: "unavailable", reason: "unreadable", health: facts.health };
  const rows = parsed.lines.filter((row) => isRec(row.payload));
  const headers = rows.filter((row) => row.type === "session_meta");
  const metadata = headers[0]?.payload;
  const decoded = isRec(metadata)
    ? normalizeCodexIdentity(
        metadata,
        typeof metadata.cwd === "string" ? resolve(projectRootFromCwd(metadata.cwd)) : "",
      )
    : null;
  const owner =
    decoded?.status === "verified" &&
    (decoded.identity.threadId === sessionId ||
      (!selected &&
        decoded.identity.rootSessionId === sessionId &&
        decoded.identity.relation === "root")) &&
    (!selected || selected.sourceHeaderFingerprint === codexIdentityFingerprint(decoded.identity))
      ? decoded.identity
      : null;
  const consistent =
    owner &&
    headers.every((row) => {
      const payload = row.payload as Rec;
      const normalized = normalizeCodexIdentity(
        payload,
        typeof payload.cwd === "string" ? resolve(projectRootFromCwd(payload.cwd)) : "",
      );
      return (
        normalized.status === "verified" &&
        codexIdentityFingerprint(normalized.identity) === codexIdentityFingerprint(owner)
      );
    });
  if (!consistent) {
    facts.health = {
      ...facts.health!,
      state: "unavailable",
      reason: decoded?.status === "unsupported" ? "unsupported-component" : "identity-conflict",
    };
    return facts;
  }
  const { checkout: _checkout, ...identity } = owner;
  facts.identity = identity;
  facts.cliVersion = owner.sourceVersion;
  const turnOwners = new Map<string, Set<string>>();
  const callOwners = new Map<string, Set<string>>();
  const addOwner = (
    map: Map<string, Set<string>>,
    id: string | null,
    thread: string | null,
  ): void => {
    if (!id || !thread) return;
    const owners = map.get(id) ?? new Set<string>();
    if (!owners.has(thread) && !retainAuditFact(budget, sessionId, { id, thread })) {
      facts.health = { ...facts.health!, state: "partial", reason: "incomplete-enumeration" };
      return;
    }
    owners.add(thread);
    map.set(id, owners);
  };
  for (const row of rows) {
    const payload = row.payload as Rec;
    if (
      row.type === "token_usage_record" &&
      payload.session_id === owner.rootSessionId &&
      str(payload.response_id) &&
      str(payload.thread_id)
    )
      addOwner(turnOwners, str(payload.turn_id), str(payload.thread_id));
    if (
      row.type === "event_msg" &&
      ["item_started", "item_completed"].includes(String(payload.type)) &&
      str(payload.thread_id) &&
      str(payload.turn_id) &&
      isRec(payload.item)
    ) {
      addOwner(turnOwners, str(payload.turn_id), str(payload.thread_id));
      if (
        ["CommandExecution", "DynamicToolCall", "CollabAgentToolCall", "McpToolCall"].includes(
          String(payload.item.type),
        )
      )
        addOwner(callOwners, str(payload.item.id), str(payload.thread_id));
    }
    if (
      row.type === "event_msg" &&
      [
        "collab_agent_spawn_begin",
        "collab_agent_interaction_begin",
        "collab_waiting_begin",
        "collab_close_begin",
        "collab_resume_begin",
      ].includes(String(payload.type))
    )
      addOwner(callOwners, str(payload.call_id), str(payload.sender_thread_id));
  }
  const matches = (map: Map<string, Set<string>>, id: string | null): boolean => {
    const owners = id ? map.get(id) : undefined;
    return owners?.size === 1 && owners.has(owner.threadId);
  };
  const inherited = (map: Map<string, Set<string>>, id: string | null): boolean => {
    const owners = id ? map.get(id) : undefined;
    return owners?.size === 1 && !owners.has(owner.threadId);
  };
  const activity: CodexActivityFact[] = [];
  const activityNames = new Set<string>();
  const addActivity = (fact: CodexActivityFact): void => {
    const key = fact.name ? `${fact.kind}:${fact.name}` : null;
    if (key && !activityNames.has(key)) {
      if (!retainAuditFact(budget, sessionId, { key })) {
        facts.health = { ...facts.health!, state: "partial", reason: "incomplete-enumeration" };
        return;
      }
      activityNames.add(key);
    }
    if (retainAuditFact(budget, sessionId, fact)) activity.push(fact);
    else facts.health = { ...facts.health!, state: "partial", reason: "incomplete-enumeration" };
  };
  const unknown = { tools: false, turns: false, models: false };
  const modelByTurn = new Map<string, Set<string>>();
  for (const row of rows)
    if (row.type === "turn_context") {
      const payload = row.payload as Rec;
      if (matches(turnOwners, str(payload.turn_id)) && str(payload.model)) {
        const models = modelByTurn.get(str(payload.turn_id)!) ?? new Set<string>();
        if (
          !models.has(str(payload.model)!) &&
          !retainAuditFact(budget, sessionId, {
            turn: str(payload.turn_id),
            model: str(payload.model),
          })
        ) {
          facts.health = { ...facts.health!, state: "partial", reason: "incomplete-enumeration" };
          continue;
        }
        models.add(str(payload.model)!);
        modelByTurn.set(str(payload.turn_id)!, models);
      }
    }
  facts.responses = [];
  for (const rec of rows) {
    const ts = utc(rec.timestamp);
    if (ts) {
      if (facts.firstTs === null || ts < facts.firstTs) facts.firstTs = ts;
      if (facts.lastTs === null || ts > facts.lastTs) facts.lastTs = ts;
    }
    const payload = isRec(rec.payload) ? rec.payload : null;
    if (!payload) continue;
    const type = str(rec.type);
    const inner = str(payload.type);
    let owned = false;
    if (
      type === "token_usage_record" &&
      payload.thread_id === owner.threadId &&
      payload.session_id !== owner.rootSessionId
    ) {
      facts.health = { ...facts.health!, state: "invalid", reason: "identity-conflict" };
      continue;
    }
    if (type === "session_meta") {
      facts.cliVersion ??= str(payload.cli_version);
      owned = payload.id === owner.threadId;
    } else if (type === "turn_context") {
      const model = str(payload.model);
      owned = matches(turnOwners, str(payload.turn_id));
      if (owned && model)
        addActivity({ kind: "model", id: str(payload.turn_id)!, name: model, at: ts });
      else if (!inherited(turnOwners, str(payload.turn_id))) unknown.models = true;
    } else if (type === "event_msg" && inner === "task_started") {
      owned = matches(turnOwners, str(payload.turn_id));
      if (owned) addActivity({ kind: "turn", id: str(payload.turn_id)!, name: null, at: ts });
      else if (!inherited(turnOwners, str(payload.turn_id))) unknown.turns = true;
    } else if (
      type === "response_item" &&
      (inner === "function_call" || inner === "custom_tool_call")
    ) {
      const name = str(payload.name);
      owned = matches(callOwners, str(payload.call_id));
      if (owned && name) addActivity({ kind: "tool", id: str(payload.call_id)!, name, at: ts });
      else if (!inherited(callOwners, str(payload.call_id))) unknown.tools = true;
    } else if (
      type === "token_usage_record" &&
      payload.thread_id === owner.threadId &&
      payload.session_id === owner.rootSessionId &&
      str(payload.response_id) &&
      str(payload.turn_id)
    ) {
      owned = true;
      const models = modelByTurn.get(str(payload.turn_id)!);
      const response = codexResponseFact(payload, ts, models?.size === 1 ? [...models][0]! : null);
      if (retainAuditFact(budget, sessionId, response)) facts.responses.push(response);
      else facts.health = { ...facts.health!, state: "partial", reason: "incomplete-enumeration" };
    } else if (type === "event_msg") {
      owned =
        ((inner === "item_started" || inner === "item_completed") &&
          payload.thread_id === owner.threadId) ||
        matches(turnOwners, str(payload.turn_id));
    }
    if (ts && owned) {
      if (ownFrom === null || ts < ownFrom) ownFrom = ts;
      if (ownTo === null || ts > ownTo) ownTo = ts;
    }
  }
  facts.activity = activity;
  if (Object.values(unknown).some(Boolean) && facts.health?.state === "observed")
    facts.health = { ...facts.health, state: "partial", reason: "ownership-unknown" };
  for (const fact of activity) {
    if (fact.kind === "turn") facts.turns++;
    if (fact.kind === "model" && fact.name)
      facts.models[fact.name] = (facts.models[fact.name] ?? 0) + 1;
    if (fact.kind === "tool" && fact.name)
      facts.toolCalls[fact.name] = (facts.toolCalls[fact.name] ?? 0) + 1;
  }
  const activityEvidence = (family: "tools" | "turns" | "models"): MetricEvidence => {
    const kind = family === "tools" ? "tool" : family === "turns" ? "turn" : "model";
    const measured = activity.some((fact) => fact.kind === kind);
    return {
      ...facts.health!,
      sourceVersion: owner.sourceVersion,
      state: measured
        ? unknown[family] || facts.health!.state !== "observed"
          ? "partial"
          : "observed"
        : "unavailable",
      reason: measured
        ? unknown[family]
          ? "ownership-unknown"
          : facts.health!.reason
        : "ownership-unknown",
    };
  };
  facts.activityAvailability = {
    tools: activityEvidence("tools"),
    turns: activityEvidence("turns"),
    models: activityEvidence("models"),
  };
  // A file with lines but nothing parseable is not a rollout we can speak for.
  facts.parseErrors = facts.health?.parseErrors ?? facts.parseErrors;
  if (facts.health?.state === "invalid")
    return { status: "unavailable", reason: "unreadable", health: facts.health };
  if (ownFrom && ownTo) facts.ownWindow = { from: ownFrom, to: ownTo };
  for (const row of parsed.lines) releaseAuditFact(budget, row);
  facts.health!.budget = { ...budget.diagnostics };
  if (facts.health) facts.health.sourceVersion = facts.cliVersion;
  return facts;
}

/**
 * A session known only from its audit log: no transcript resolves for it, and
 * its `start` record says it ran under Codex (R71).
 *
 * Hooks and verdicts are real — `attachHookEvents` fills them — and every
 * figure the transcript would have supplied is `null`, with
 * `unavailable: "transcript"`: the session is reported, never omitted and never
 * counted as zero. Returns null when the log does not declare `host: "codex"`,
 * so a Claude session whose transcript was pruned stays an orphan.
 */
export function parseCodexSession(
  sessionId: string,
  logFile: string,
  rolloutFile?: string | null,
  recoveredHost?: "recovered:rollout",
  projection?: AuditLogView & { children: RegisteredCodexChild[] },
): SessionAudit | null {
  const budget = projection?.budget ?? createAuditReadBudget();
  const log = projection
    ? projection
    : (() => {
        const parsed = readParsedSource(logFile, "audit-log", "audit-log", budget, sessionId);
        return {
          records: parsed.lines,
          reading: parsed.health.reading,
          normalizationLoss: parsed.health.normalizedOmissions,
          budget,
        };
      })();
  const start = log.records.find((record) => record.event === "start") ?? null;
  if (
    !start ||
    (str(start.host) !== "codex" &&
      !(start.host === undefined && recoveredHost === "recovered:rollout"))
  )
    return null;
  if (start.sessionId !== undefined && start.sessionId !== sessionId) return null;

  const startedAt = str(start.ts) ?? "";
  const session: SessionAudit = {
    sessionId,
    startedAt,
    endedAt: startedAt,
    wallClockMs: 0,
    initialPrompt: "",
    prompts: { typed: 0, queued: 0, queuedSystem: 0 },
    gitBranch: null,
    cwd: str(start.cwd),
    ccVersions: [],
    navori: { rendered: null, cli: null },
    navoriAtStop: null,
    sealed: false,
    endReason: null,
    permissionModes: {},
    prs: [],
    orchestrator: {
      ...emptyOrchestrator(),
      // No transcript: unavailable, which is not zero (R71).
      turns: null,
      contextPeak: null,
      compactions: null,
      toolResultBytes: null,
    },
    agents: [],
    signals: [],
    hookLogFrom: null,
    otelFrom: null,
    permissions: emptyPermissionDecisions(),
    toolErrorTypes: {},
    hostSkills: [],
    host: "codex",
    unavailable: "transcript",
    rollout: readCodexRollout(rolloutFile, sessionId, undefined, budget),
    parseErrors: 0,
    linesRead: 0,
  };
  for (const child of projection?.children ?? []) {
    const rollout =
      child.sourceStatus === "verified" && child.binding
        ? readCodexRollout(child.binding.sourcePath, child.threadId, child.binding, budget)
        : {
            status: "unavailable" as const,
            reason: "missing" as const,
            health: {
              ...absentSource("rollout", "codex-rollout", "missing"),
              reason:
                child.sourceStatus === "identity-conflict"
                  ? ("identity-conflict" as const)
                  : child.sourceStatus === "unsupported"
                    ? ("unsupported-component" as const)
                    : child.sourceStatus === "wrong-format"
                      ? ("malformed" as const)
                      : ("missing" as const),
            },
          };
    const measured = codexRunFacts(
      child.threadId,
      sessionId,
      child.parentThreadId,
      child.capturedAt,
      rollout,
    );
    session.agents.push({
      agentId: child.threadId,
      agentType: "codex-child",
      model: null,
      description: "",
      startedAt: rollout.status === "parsed" ? (rollout.ownWindow?.from ?? "") : "",
      endedAt: rollout.status === "parsed" ? (rollout.ownWindow?.to ?? "") : "",
      durationMs: 0,
      spawnDepth: child.depth ?? 0,
      tokens: emptyTokens(),
      startupTokens: 0,
      overlapsWith: [],
      toolCounts: rollout.status === "parsed" ? { ...rollout.toolCalls } : {},
      skillsRead: [],
      skills: [],
      skillsDiscarded: 0,
      skillAttributionRecords: 0,
      mcpCalls: {},
      mcpReach: {},
      mcpBarredTokens: {},
      hookEvents: [],
      frictionEvents: 0,
      toolErrors: emptyToolErrors(),
      repeatedCommands: {},
      classifierExemptBash: 0,
      verdict: null,
      turns: rollout.status === "parsed" ? rollout.turns : undefined,
      codex: measured,
      availability: codexRunAvailability(measured, rollout),
    });
  }
  attachHookEvents(session, logFile, log);
  // Codex payloads carry no agent id on tool phases, so every event landed on the
  // orchestrator; the window is the log's own first and last instant.
  if (session.rollout?.status === "parsed") {
    if (
      session.rollout.ownWindow &&
      session.rollout.ownWindow.from !== session.rollout.ownWindow.to
    ) {
      const bounds = [
        session.startedAt,
        session.endedAt,
        session.rollout.ownWindow.from,
        session.rollout.ownWindow.to,
      ]
        .filter((ts) => utc(ts) !== null)
        .map((ts) => utc(ts)!)
        .sort();
      session.startedAt = bounds[0]!;
      session.endedAt = bounds.at(-1)!;
      session.wallClockMs = durationMs(session.startedAt, session.endedAt);
      session.availability = {
        ...session.availability,
        wallClockMs: {
          state: "partial",
          reason: "unsealed",
          source: "rollout",
          adapter: "codex-rollout",
          sourceVersion: session.rollout.cliVersion,
        },
      };
    }
    // Only counts the rollout states outright; tokens and context stay
    // unavailable (the rollout's usage records are not mapped onto the model).
    session.orchestrator.turns = session.rollout.turns;
    session.orchestrator.toolCounts = { ...session.rollout.toolCalls };
    session.orchestrator.models = { ...session.rollout.models };
  }
  const rolloutHealth =
    session.rollout?.health ??
    absentSource(
      "rollout",
      "codex-rollout",
      session.rollout?.status === "unavailable" ? session.rollout.reason : "missing",
    );
  session.sources = { ...session.sources, rollout: rolloutHealth };
  session.parseErrors += rolloutHealth?.parseErrors ?? 0;
  session.linesRead += rolloutHealth?.records ?? 0;
  session.availability ??= {};
  session.orchestrator.codex = codexRunFacts(
    session.rollout?.status === "parsed"
      ? (session.rollout.identity?.threadId ?? sessionId)
      : sessionId,
    session.rollout?.status === "parsed"
      ? (session.rollout.identity?.rootSessionId ?? sessionId)
      : sessionId,
    session.rollout?.status === "parsed"
      ? (session.rollout.identity?.parentThreadId ?? null)
      : null,
    null,
    session.rollout!,
  );
  session.availability = {
    ...session.availability,
    ...codexRunAvailability(session.orchestrator.codex, session.rollout!),
  };
  session.availability.startupTokens = { ...session.availability["tokens.cacheCreation"]! };
  return session;
}

/** Private provider facts remain unaggregated until report-wide deduplication. */
function codexRunFacts(
  threadId: string,
  rootSessionId: string,
  parentThreadId: string | null,
  capturedAt: string | null,
  rollout: SessionAudit["rollout"],
): CodexRunFacts {
  const source = rollout?.health ?? absentSource("rollout", "codex-rollout", "missing");
  const components: CodexUsageComponent[] = [
    "inputTotal",
    "ordinaryInput",
    "cacheRead",
    "cacheWrite",
    "output",
    "reasoning",
    "totalTokens",
  ];
  return {
    threadId,
    rootSessionId,
    parentThreadId,
    capturedAt,
    sourceVersion: rollout?.status === "parsed" ? rollout.cliVersion : null,
    source,
    responses: rollout?.status === "parsed" ? (rollout.responses ?? []) : [],
    activity: rollout?.status === "parsed" ? (rollout.activity ?? []) : [],
    usage: Object.fromEntries(components.map((key) => [key, null])) as CodexRunFacts["usage"],
    usageAvailability: Object.fromEntries(
      components.map((key): [CodexUsageComponent, MetricEvidence] => [
        key,
        { ...source, state: "unavailable", reason: "not-observed" },
      ]),
    ) as CodexRunFacts["usageAvailability"],
  };
}

/** Missing ownership is never converted to an observed zero. */
function codexRunAvailability(
  facts: CodexRunFacts,
  rollout: SessionAudit["rollout"],
): Record<string, MetricEvidence> {
  const unknown: MetricEvidence = {
    ...facts.source,
    state: "unavailable",
    reason:
      facts.source.state === "observed" || facts.source.state === "partial"
        ? "ownership-unknown"
        : facts.source.reason,
  };
  return {
    tools:
      rollout?.status === "parsed" ? (rollout.activityAvailability?.tools ?? unknown) : unknown,
    turns:
      rollout?.status === "parsed" ? (rollout.activityAvailability?.turns ?? unknown) : unknown,
    models:
      rollout?.status === "parsed" ? (rollout.activityAvailability?.models ?? unknown) : unknown,
    ...Object.fromEntries(Object.keys(emptyTokens()).map((key) => [`tokens.${key}`, unknown])),
    startupTokens: unknown,
    durationMs: unknown,
  };
}

/**
 * Idle between turns (spec 0042 T10b, M4): from the last main-thread record
 * before a typed prompt to that prompt, minus every subagent window (a
 * background agent was working, nobody was idle). Reads only record types and
 * timestamps, never content; a typed prompt directly after another has no gap.
 * Claude transcripts only: Codex has no such source and stays absent.
 */
export function idleBetweenTurns(
  lines: Rec[],
  agents: readonly AgentRun[],
): Array<[number, number]> {
  const records = lines
    .filter((l) => l.isSidechain !== true)
    .flatMap((l) => {
      const at = Date.parse(str(l.timestamp) ?? "");
      return Number.isFinite(at)
        ? [{ at, type: str(l.type), typed: str(l.promptSource) === "typed" }]
        : [];
    })
    .sort((a, b) => a.at - b.at);
  const gaps: Array<[number, number]> = [];
  let previous: number | null = null;
  for (const record of records) {
    if (record.type === "user" && record.typed) {
      if (previous !== null && record.at > previous) gaps.push([previous, record.at]);
      previous = null;
    } else if (["assistant", "user", "system"].includes(record.type ?? "")) previous = record.at;
  }
  const windows = agents.flatMap((a) => {
    const from = Date.parse(a.startedAt);
    const to = Date.parse(a.endedAt);
    return Number.isFinite(from) && Number.isFinite(to) ? [[from, to] as const] : [];
  });
  return subtractIntervals(gaps, windows).map(([from, to]) => [from, to]);
}

/** Fills `overlapsWith` by comparing agent windows pairwise. */
export function markOverlaps(agents: AgentRun[]): void {
  for (const a of agents) {
    a.overlapsWith = agents
      .filter(
        (b) => b.agentId !== a.agentId && b.startedAt <= a.endedAt && a.startedAt <= b.endedAt,
      )
      .map((b) => b.agentId);
  }
}

/** Parses a full session: the orchestrator transcript plus every subagent. */
export function parseSession(mainJsonl: string, budget = createAuditReadBudget()): SessionAudit {
  const { lines, parseErrors, linesRead, health } = readJsonl(mainJsonl, budget);
  const sessionId =
    str(lines.find((l) => str(l.sessionId))?.sessionId) ??
    basename(mainJsonl).replace(/\.jsonl$/, "");

  const { first, last } = timestamps(
    lines.filter(
      (line) =>
        line.sessionId === sessionId &&
        line.isSidechain !== true &&
        validSourceRecord(line, "transcript"),
    ),
  );
  const uses = toolUses(lines);

  const ccVersions = [...new Set(lines.map((l) => str(l.version)).filter((v): v is string => !!v))];
  health.sourceVersion = ccVersions[0] ?? null;

  const permissionModes: Record<string, number> = {};
  for (const l of lines) {
    if (str(l.type) !== "permission-mode") continue;
    const mode = str(l.mode) ?? str(l.permissionMode);
    if (mode) permissionModes[mode] = (permissionModes[mode] ?? 0) + 1;
  }

  const prs = [
    ...new Set(
      lines
        .filter((l) => str(l.type) === "pr-link")
        .map((l) => num(l.prNumber))
        .filter((n) => n > 0),
    ),
  ];

  /**
   * How many human messages this session actually carried (#489).
   *
   * The session log only ever sees the first kind. A message typed WHILE the
   * agent is working is not a prompt to Claude Code: it is queued
   * (`type: "queue-operation"`, `operation: "enqueue"`) and delivered inside
   * the running turn as an attachment, so it never fires `UserPromptSubmit`
   * and the hook cannot record it. Measured on a real session: 11 typed vs 7
   * queued — the hook was missing well over a third of what the human said,
   * with nothing in the report hinting at the gap.
   *
   * The transcript has both, so the count is recovered here rather than
   * chased in the hook, which structurally cannot see them.
   *
   * `enqueue` only: a queued message leaves a SECOND record when the turn is
   * done with it — `dequeue` where it was consumed, `remove` where it was
   * dropped (551 / 331 / 219 across this project's transcripts) — so counting
   * anything but the enqueue would inflate every figure.
   */
  const typedPrompts = lines.filter(
    (l) => str(l.type) === "user" && str(l.promptSource) === "typed",
  ).length;
  const enqueued = lines.filter(
    (l) => str(l.type) === "queue-operation" && str(l.operation) === "enqueue",
  );
  const queuedPrompts = enqueued.filter((l) => !isHostEnqueue(str(l.content))).length;
  const queuedSystemPrompts = enqueued.length - queuedPrompts;

  // The human's own words: `promptSource: "typed"` separates them from
  // hook injections and task notifications (`system`, `isMeta`).
  const typed = lines.find((l) => str(l.type) === "user" && str(l.promptSource) === "typed");
  const rawPrompt = typed ? path(typed, "message", "content") : null;
  const initialPrompt =
    typeof rawPrompt === "string"
      ? rawPrompt
      : Array.isArray(rawPrompt)
        ? arr(rawPrompt)
            .map((b) => (isRec(b) ? (str(b.text) ?? "") : ""))
            .join(" ")
            .trim()
        : "";

  const agents: AgentRun[] = [];
  const subagentsDir = mainJsonl.replace(/\.jsonl$/, "") + "/subagents";
  if (existsSync(subagentsDir)) {
    const directory = opendirSync(subagentsDir);
    try {
      for (let entry = directory.readSync(); entry; entry = directory.readSync()) {
        const f = entry.name;
        if (!retainAuditPath(budget, join(subagentsDir, f))) {
          omitAuditFacts(budget, 1, true);
          break;
        }
        if (!f.startsWith("agent-") || !f.endsWith(".jsonl")) continue;
        const run = parseAgentRun(join(subagentsDir, f), budget);
        if (run) agents.push(run);
      }
    } finally {
      directory.closeSync();
    }
  }
  agents.sort((a, b) => a.startedAt.localeCompare(b.startedAt));
  markOverlaps(agents);

  // Fallback for agents whose sidecar is missing: recover the type from the
  // parent's Agent tool_use input.
  const spawnTypes = uses
    .filter((u) => str(u.name) === "Agent")
    .map((u) => str(path(u, "input", "subagent_type")))
    .filter((t): t is string => t !== null);
  for (const a of agents) {
    if (a.agentType === "unknown" && spawnTypes.length > 0) {
      a.agentType = spawnTypes.shift() ?? "unknown";
    }
  }

  const capped = cappedAgentIds(lines, uses);
  for (const a of agents) a.turnLimitHit = capped.has(a.agentId);
  const spawned = spawnLinks(lines, uses);
  const backgroundSpawns = new Set(
    uses
      .filter((use: Rec): boolean => path(use, "input", "run_in_background") === true)
      .map((use: Rec): string | null => str(use.id)),
  );
  const nativeResults = new Map<string, "completed" | "failed" | null>();
  for (const line of lines)
    for (const block of str(line.type) === "user" ? arr(path(line, "message", "content")) : []) {
      if (!isRec(block) || block.type !== "tool_result" || typeof block.tool_use_id !== "string")
        continue;
      const id = block.tool_use_id;
      nativeResults.set(
        id,
        nativeResults.has(id) ||
          (block.is_error !== undefined && typeof block.is_error !== "boolean")
          ? null
          : block.is_error === true
            ? "failed"
            : "completed",
      );
    }
  for (const a of agents) {
    const spawn = spawned.get(a.agentId);
    if (spawn && a.spawnDepth <= 1) {
      a.spawnToolUseId = spawn;
      const outcome = nativeResults.get(spawn);
      if (outcome && !backgroundSpawns.has(spawn)) a.nativeOutcome = outcome;
    }
  }

  const skills = collectSkills(uses, lines);
  const byMode = countByMode(lines);
  const cwd = str(lines.find((l) => str(l.cwd))?.cwd);
  const facts = toolResultFacts(lines, uses);
  return {
    sessionId,
    startedAt: first,
    endedAt: last,
    wallClockMs: durationMs(first, last),
    initialPrompt,
    compactionRecovery: compactionRecovery(
      lines.filter(
        (line: Rec): boolean =>
          line.isSidechain !== true &&
          (line.sessionId === undefined || line.sessionId === sessionId),
      ),
    ),
    prompts: {
      typed: typedPrompts,
      queued: queuedPrompts,
      queuedSystem: queuedSystemPrompts,
    },
    gitBranch: str(lines.find((l) => str(l.gitBranch))?.gitBranch),
    cwd,
    ccVersions,
    // Filled by `attachHookEvents` from the log's `start` record: the transcript
    // never names navori, only the host.
    navori: { rendered: null, cli: null },
    navoriAtStop: null,
    sealed: false,
    endReason: null,
    permissionModes,
    prs,
    orchestrator: {
      tokens: sumTokens(lines),
      startupTokens: startupTokensOf(lines),
      models: countModels(lines),
      shellReads: countShellReads(uses),
      shellWrites: countShellWrites(uses),
      toolCounts: countTools(uses),
      toolCountsByMode: byMode.toolCountsByMode,
      classifierExemptBashByMode: byMode.classifierExemptBashByMode,
      skillsRead: skills.skills.map((sk) => sk.slug),
      skills: skills.skills,
      skillsDiscarded: skills.discarded,
      skillAttributionRecords: skills.attributionRecords,
      mcpCalls: collectMcpCalls(uses),
      mcpInjectedContext: collectInjectedContext(lines),
      hookEvents: [],
      ...errorFields(lines),
      repeatedCommands: repeatedCommands(uses),
      turns: uniqueAssistantMessages(lines).length,
      contextPeak: contextPeakOf(lines),
      compactions: countCompactions(lines),
      toolResultBytes: facts.toolResultBytes,
      blockedCommands: facts.blockedCommands,
    },
    agents,
    signals: [],
    // Filled by `attachHookEvents`: they live in the session log, not here.
    hookLogFrom: null,
    otelFrom: null,
    permissions: emptyPermissionDecisions(),
    toolErrorTypes: {},
    hostSkills: [],
    observedArtifactWrites: [
      ...observedArtifactWrites(lines, cwd, "orchestrator"),
      ...agents.flatMap((agent) => agent.observedArtifactWrites ?? []),
    ],
    parseErrors,
    linesRead,
    sources: { transcript: health },
    availability: {
      ...usageEvidence(lines, health),
      tools: health,
      wallClockMs: {
        ...health,
        state: first && last && first !== last ? "partial" : "unavailable",
        reason: first && last && first !== last ? "unsealed" : "not-observed",
      },
      activeMs: { ...health, state: "unavailable", reason: "not-observed" },
    },
    activeMs: null,
    idleBetweenTurns: idleBetweenTurns(lines, agents),
  };
}

/**
 * Attach the hook executions the harness recorded to the runs they belong to.
 *
 * The transcript cannot answer this: a hook is only visible there when it BLOCKS
 * or INJECTS, so every hook that ran and let the action through left no trace.
 * The events come from the session's own append-only log instead (see the
 * `audit-log` partial).
 *
 * Attribution is by `agentId` when the payload carried one — exact, and the
 * whole reason the field exists. Only when it is absent does this fall back to
 * the time window, which with agents running in parallel is a guess: overlapping
 * windows make more than one run a candidate, and the event goes to the
 * orchestrator rather than to an arbitrary winner.
 */
function pairedActiveIntervals(
  records: readonly Rec[],
  session: SessionAudit,
  health: SourceHealth,
): {
  value: number | null;
  evidence: MetricEvidence;
  /** Each owner's own tool-pair intervals (`root` for the main thread). */
  byOwner: Map<string, Array<[number, number]>>;
} {
  const header = records.find((rec) => rec.event === "start");
  const scoped = header?.sessionId === session.sessionId;
  const groups = new Map<string, { starts: number[]; ends: number[]; owner: string }>();
  let excluded = false;
  for (const rec of records) {
    if (
      rec.event !== "hook" ||
      !["PreToolUse", "PostToolUse", "PostToolUseFailure"].includes(String(rec.phase))
    )
      continue;
    const stamp = recordTime(rec);
    const at = stamp === null ? NaN : Date.parse(stamp);
    const own = rec.sessionId === session.sessionId || (scoped && rec.sessionId === undefined);
    const owner =
      rec.agentId === ORCHESTRATOR_OWNER || rec.agentId === undefined
        ? "root"
        : String(rec.agentId);
    if (
      !own ||
      (owner !== "root" && !session.agents.some((a) => a.agentId === owner)) ||
      typeof rec.toolUseId !== "string" ||
      !Number.isFinite(at)
    ) {
      excluded = true;
      continue;
    }
    const key = `${owner}:${rec.toolUseId}`;
    const group = groups.get(key) ?? { starts: [], ends: [], owner };
    (rec.phase === "PreToolUse" ? group.starts : group.ends).push(at);
    groups.set(key, group);
  }
  const intervals: Array<[number, number]> = [];
  const byOwner = new Map<string, Array<[number, number]>>();
  for (const group of groups.values()) {
    const start = Math.max(...group.starts);
    const end = Math.min(...group.ends);
    if (!group.starts.length || !group.ends.length || end < start) {
      excluded = true;
      continue;
    }
    intervals.push([start, end]);
    byOwner.set(group.owner, [...(byOwner.get(group.owner) ?? []), [start, end]]);
  }
  intervals.sort(([a], [b]) => a - b);
  let sum = 0;
  let from: number | null = null;
  let to = 0;
  for (const [start, end] of intervals) {
    if (from === null) {
      from = start;
      to = end;
    } else if (start <= to) to = Math.max(to, end);
    else {
      sum += to - from;
      from = start;
      to = end;
    }
  }
  if (from !== null) sum += to - from;
  return {
    byOwner,
    value: intervals.length ? sum : null,
    evidence: {
      ...health,
      state: intervals.length
        ? excluded || health.state !== "observed"
          ? "partial"
          : "observed"
        : "unavailable",
      reason: intervals.length ? (excluded ? "not-observed" : health.reason) : "not-observed",
    },
  };
}

/** Attach source-qualified hooks without inventing missing execution intervals. */
export function attachHookEvents(
  session: SessionAudit,
  logFile: string,
  supplied?: AuditLogView,
): void {
  const events: HookEvent[] = [];
  /** `api_request` skills, held until the loop ends: attribution needs the cards. */
  const hostSkills: Array<{ skill: string; agent: string | null }> = [];
  const budget = supplied?.budget ?? createAuditReadBudget();
  const parsed = supplied
    ? null
    : readParsedSource(logFile, "audit-log", "audit-log", budget, session.sessionId);
  const rows = supplied?.records ?? parsed!.lines;
  const reading = supplied?.reading ?? parsed?.health.reading;
  if (reading?.sourceStatus !== "observed") {
    const missing = absentSource(
      "audit-log",
      "audit-log",
      existsSync(logFile) ? "unreadable" : "missing",
    );
    session.sources = {
      ...session.sources,
      "audit-log": missing,
      otlp: absentSource("otlp", "otlp", "missing"),
    };
    session.availability = {
      ...session.availability,
      hooks: missing,
      permissions: absentSource("otlp", "otlp", "missing"),
      activeMs: missing,
    };
    session.activeMs = null;
    return;
  }

  const qualifiedMetadata = qualifyAuditMetadataRecords(rows, budget, session.sessionId);
  // Pi wire identities contain the exact invocation. Keep public cards ordinal-based;
  // only a unique, transcript-confirmed invocation can alias an observational owner.
  const piOwners = new Map<string, string | null>();
  if (session.host === "pi") {
    for (const agent of session.agents) {
      if (!agent.spawnToolUseId) continue;
      const wireId = `pi-${agent.agentType}-${agent.spawnToolUseId}`;
      piOwners.set(wireId, piOwners.has(wireId) ? null : agent.agentId);
    }
  }
  const otlpLines: Rec[] = [];
  const hookLines: Rec[] = [];
  const metadataLines: Rec[] = [];
  for (const raw of qualifiedMetadata.records) {
    const owner = typeof raw.agentId === "string" ? piOwners.get(raw.agentId) : undefined;
    const rec =
      session.host === "pi" && typeof raw.agentId === "string" && raw.agentId !== ORCHESTRATOR_OWNER
        ? { ...raw, agentId: owner ?? "unattributed-pi" }
        : raw;
    if (rec.event === "child-source" || rec.event === "child-source-refused") {
      metadataLines.push(rec);
      continue;
    }
    (["otel-start", "tool_decision", "tool_result", "api_request"].includes(String(rec.event))
      ? otlpLines
      : hookLines
    ).push(rec);
  }
  const health = sourceHealth(
    hookLines,
    "audit-log",
    "audit-log",
    reading
      ? {
          ...reading,
          lines:
            hookLines.length +
            reading.malformedJson +
            reading.invalidUtf8 +
            reading.oversizedLines +
            Number(reading.incompleteTail),
        }
      : undefined,
    supplied?.normalizationLoss ?? parsed?.health.normalizedOmissions ?? 0,
    budget,
  );
  session.sources = { ...session.sources, "audit-log": health };
  if (metadataLines.length) {
    const metadataHealth = sourceHealth(
      metadataLines,
      "host-metadata",
      null,
      reading
        ? { ...reading, lines: metadataLines.length, malformedJson: 0, invalidUtf8: 0 }
        : undefined,
      supplied?.normalizationLoss ?? parsed?.health.normalizedOmissions ?? 0,
      budget,
    );
    // A refusal stands until a later registration for the same thread (log order).
    const refused = new Set<string>();
    for (const rec of metadataLines) {
      if (!validSourceRecord(rec, "host-metadata")) continue;
      if (rec.event === "child-source-refused") refused.add(String(rec.threadId));
      else refused.delete(String(rec.threadId));
    }
    if (refused.size) {
      metadataHealth.childCaptureRefused = refused.size;
      if (metadataHealth.state === "observed") metadataHealth.state = "partial";
      if (metadataHealth.reason === null) metadataHealth.reason = "child-capture-refused";
    }
    session.sources["host-metadata"] = metadataHealth;
  }
  session.availability = { ...session.availability, hooks: health };
  health.metadataConflicts = qualifiedMetadata.conflicts;
  health.unsupportedWire = qualifiedMetadata.unsupported;
  if (qualifiedMetadata.conflicts || qualifiedMetadata.unsupported) {
    health.state = hookLines.some((record) => record.event === "hook") ? "partial" : "unavailable";
    health.reason = qualifiedMetadata.conflicts ? "identity-conflict" : "unsupported-component";
  }
  const records = hookLines.filter((rec) => validSourceRecord(rec, "audit-log"));
  // Historical records without IDs inherit this session's scoped log, never an explicit child.
  const isRootRecord = (rec: Rec): boolean =>
    (rec.rootSessionId === undefined || rec.rootSessionId === session.sessionId) &&
    (rec.sessionId === undefined || rec.sessionId === session.sessionId) &&
    (rec.agentId === undefined || rec.agentId === ORCHESTRATOR_OWNER);
  const otlp = otlpLines.length
    ? sourceHealth(
        otlpLines,
        "otlp",
        "otlp",
        reading
          ? { ...reading, lines: otlpLines.length, malformedJson: 0, invalidUtf8: 0 }
          : undefined,
        supplied?.normalizationLoss ?? parsed?.health.normalizedOmissions ?? 0,
        budget,
      )
    : absentSource("otlp", "otlp", "missing");
  session.parseErrors += health.parseErrors + otlp.parseErrors;
  session.linesRead += health.records + otlp.records;
  session.sources.otlp = otlp;
  session.availability.permissions = otlp;
  const ownStamps = records.flatMap((rec): string[] => {
    if (!isRootRecord(rec)) return [];
    if (!["start", "stop", "session-end", "prompt", "hook"].includes(String(rec.event))) return [];
    const ts = recordTime(rec);
    return ts ? [ts] : [];
  });
  const trustedPrior = ["observed", "partial"].includes(
    session.availability.wallClockMs?.state ?? "",
  )
    ? [utc(session.startedAt), utc(session.endedAt)]
    : [];
  const bounds = [...trustedPrior, ...ownStamps].filter((v): v is string => v !== null).sort();
  if (bounds.length) {
    session.startedAt = bounds[0]!;
    session.endedAt = bounds.at(-1)!;
    session.wallClockMs = durationMs(session.startedAt, session.endedAt);
  }
  const active = pairedActiveIntervals(records, session, health);
  session.activeMs = active.value;
  for (const agent of session.agents)
    agent.activeIntervals = active.byOwner.get(agent.agentId) ?? [];
  session.availability.wallClockMs = {
    ...health,
    state: bounds.length > 1 && session.startedAt !== session.endedAt ? "partial" : "unavailable",
    reason:
      bounds.length > 1 && session.startedAt !== session.endedAt ? "unsealed" : "not-observed",
  };
  session.availability.activeMs = active.evidence;

  for (const rec of [...records, ...otlpLines]) {
    // The `start` record is written once, by `audit --start`, before any hook
    // has run. It carries the only statement of which navori marked and shaped
    // this session; a log from before the field existed simply leaves it null.
    if (str(rec.event) === "start") {
      if (!isRootRecord(rec)) continue;
      session.navori = {
        rendered: str(rec.navoriRendered),
        cli: str(rec.navoriCli),
      };
      continue;
    }
    // `stop` — written by an explicit `audit --stop` — seals the log. It also
    // carries a SECOND reading of the versions, kept only when one moved: a
    // harness updated mid-session is a fact about the run, and the `start`
    // stamp alone cannot express it. Older logs wrote the record without the
    // fields, which reads as "nothing moved" — the same conclusion the reader
    // would draw from their absence.
    if (str(rec.event) === "stop") {
      if (!isRootRecord(rec)) continue;
      session.sealed = true;
      const rendered = str(rec.navoriRendered);
      const cli = str(rec.navoriCli);
      if (rendered !== session.navori.rendered || cli !== session.navori.cli) {
        if (rendered !== null || cli !== null) session.navoriAtStop = { rendered, cli };
      }
      continue;
    }
    // `session-end` seals it too, and is how sessions normally finish: the
    // `SessionEnd` hook appends it when the run ends on its own, without anyone
    // typing `audit --stop`. Reading only `stop` is why `sealed` was false on
    // sessions that were plainly over — 4 of 25 logs here were marked sealed —
    // and a report that calls a finished run a snapshot mistrusts its own
    // figures.
    //
    // It leaves `navoriAtStop` alone: that field is a SECOND READING of the
    // versions, and this record carries none. Null there keeps meaning "nothing
    // moved, or nobody looked again", never "the versions were blanked".
    // Both records can land in one log, in either order; the seal is a latch,
    // so taking both is idempotent.
    if (str(rec.event) === "session-end") {
      if (!isRootRecord(rec)) continue;
      session.sealed = true;
      session.endReason = str(rec.reason);
      continue;
    }
    // The third source (#0021). These three records are written by the OTel
    // receiver into this same log, which is why no ingestion module exists:
    // they arrive with everything else, already flat, already carrying `tsMs`.
    //
    // `otel-start` is its horizon, and the reason it is a RECORD and not a
    // boolean computed at report time: the answer to "was anybody listening"
    // has to survive the run that asked.
    if (str(rec.event) === "otel-start") {
      session.otelFrom = str(rec.ts);
      continue;
    }
    // The permission blind spot, closed: the transcript can see a refusal but
    // never a grant, because a granted prompt and a pre-approved tool leave
    // the identical result. `source` is the host saying which one it was.
    if (str(rec.event) === "tool_decision") {
      countPermissionDecision(session.permissions, str(rec.source));
      continue;
    }
    // The third blind spot (#698): the host's own error category. #686 reads
    // the first line of a free-text result, which is what it could do; this is
    // what the host says the failure WAS. Counted under its own key, never
    // folded into `toolErrors` — see the model's note on why.
    if (str(rec.event) === "tool_result") {
      const errorType = str(rec.errorType);
      if (errorType) {
        session.toolErrorTypes[errorType] = (session.toolErrorTypes[errorType] ?? 0) + 1;
      }
      continue;
    }
    // The skills blind spot: `skill` here is DECLARED, not inferred from
    // whoever opened a `SKILL.md`. Attribution happens after the loop, once
    // every card is known.
    if (str(rec.event) === "api_request") {
      const skill = str(rec.skill);
      if (skill) hostSkills.push({ skill, agent: str(rec.agent) });
      continue;
    }
    // A verdict a navori CLI command recorded (R70 frame). Only READ here: the
    // writer is a later task, so a log without any simply yields no rows.
    if (str(rec.event) === "cli") {
      const cliName = str(rec.name);
      const cliVerdict = str(rec.verdict);
      if (!cliName || !cliVerdict || typeof rec.tsMs !== "number") {
        session.parseErrors++;
        continue;
      }
      const cli: CliEvent = { tsMs: rec.tsMs, event: "cli", name: cliName, verdict: cliVerdict };
      const cliReason = str(rec.reason);
      if (cliReason) cli.reason = cliReason;
      if (rec.agentId !== undefined) {
        const agentId = str(rec.agentId);
        if (agentId && /^[A-Za-z0-9_-]{1,256}$/.test(agentId)) cli.agentId = agentId;
        else session.parseErrors++;
      }
      // An outcome event carries a closed payload. The cli event is kept either
      // way; an invalid payload is counted and dropped, never half-read.
      if (
        cliName === "review-outcome" ||
        cliName === "receipt-outcome" ||
        cliName === "dispatch-outcome"
      ) {
        const payload: Record<string, unknown> = { ...rec };
        for (const key of ["tsMs", "event", "reason", "agentId"]) delete payload[key];
        const outcome = normalizeOutcome(payload);
        if (outcome && outcome.name === cliName) cli.outcomePayload = outcome;
        else session.parseErrors++;
      }
      (session.cliEvents ??= []).push(cli);
      continue;
    }
    if (str(rec.event) !== "hook") continue;

    const name = str(rec.name);
    const phase = str(rec.phase);
    const verdict = str(rec.verdict);
    // The four mandatory fields of the contract. An event missing one comes from
    // a newer (or broken) writer, so it is counted rather than half-read —
    // half-reading it would put a nameless hook in somebody's card.
    if (!name || !phase || !verdict || typeof rec.ms !== "number") {
      session.parseErrors++;
      continue;
    }

    const tsMs =
      typeof rec.tsMs === "number" && Number.isFinite(new Date(rec.tsMs).getTime())
        ? rec.tsMs
        : null;
    const event: HookEvent = {
      // Derived when the writer sent none (#696): the hook stopped forking
      // `date` for a string `tsMs` already contains. Records written before
      // that still carry their own `ts`, and it wins — reading an old log must
      // not depend on this.
      ts: str(rec.ts) ?? (tsMs === null ? "" : isoSeconds(tsMs)),
      name,
      phase,
      verdict,
      ms: rec.ms,
      source: str(rec.source) ?? "core",
    };
    const tool = str(rec.tool);
    if (tool) event.tool = tool;
    const reason = str(rec.reason);
    if (reason) event.reason = reason;
    const agentId = str(rec.agentId);
    if (agentId) event.agentId = agentId;
    const toolUseId = str(rec.toolUseId);
    if (toolUseId) event.toolUseId = toolUseId;
    // Optional and additive: an unknown value is dropped, never a parse error.
    const kind = str(rec.kind);
    if (kind === "hard" || kind === "ask" || kind === "advisory") event.kind = kind;
    if (tsMs !== null) event.tsMs = tsMs;
    events.push(event);
  }

  for (const event of chronological(events)) {
    const owner = ownerOf(event, session);
    owner.push(event);
  }
  for (const agent of session.agents)
    agent.availability = {
      ...agent.availability,
      hooks:
        session.host === "codex"
          ? {
              ...health,
              state: agent.hookEvents.length ? "partial" : "unavailable",
              reason: agent.hookEvents.length ? "ownership-unknown" : "not-observed",
            }
          : health,
    };
  if (
    session.sealed &&
    session.availability?.wallClockMs?.state === "partial" &&
    health.state === "observed" &&
    records.some(
      (rec) =>
        rec.event === "start" &&
        isRootRecord(rec) &&
        rec.sessionId === session.sessionId &&
        recordTime(rec) === session.startedAt,
    ) &&
    records.some(
      (rec) =>
        ["stop", "session-end"].includes(String(rec.event)) &&
        isRootRecord(rec) &&
        (rec.sessionId === session.sessionId ||
          (rec.sessionId === undefined &&
            records.some(
              (r) => r.event === "start" && isRootRecord(r) && r.sessionId === session.sessionId,
            ))) &&
        recordTime(rec) === session.endedAt,
    )
  )
    session.availability.wallClockMs = { ...health, state: "observed", reason: null };

  // The recorder's horizon. Taken as a MINIMUM rather than the first line
  // because the log is appended to by hooks of parallel agents, and two writes
  // racing on the same append leave the file ordered by arrival, not by `ts`.
  // Still a minimum over the UNSORTED events, not `chronological(events)[0]`:
  // a log written before `tsMs` existed can only be ordered as well as its
  // second-resolution `ts` allows, and the minimum does not depend on that.
  let earliest = Number.POSITIVE_INFINITY;
  for (const event of events) {
    const at = eventAt(event);
    if (!Number.isFinite(at) || at >= earliest) continue;
    earliest = at;
    session.hookLogFrom = event.ts;
  }

  applyHostSkills(session, hostSkills);
}

/** Counts one `tool_decision` into the session's tally (#0021, R12). */
function countPermissionDecision(into: PermissionDecisions, source: string | null): void {
  // A decision whose source the host did not send still happened: it is
  // counted under its own key rather than dropped, so `total` never disagrees
  // with the sum of `bySource`.
  const key = source ?? UNKNOWN_PERMISSION_SOURCE;
  into.bySource[key] = (into.bySource[key] ?? 0) + 1;
  into.total++;
  if (HUMAN_PERMISSION_SOURCES.includes(key)) into.human++;
  else if (AUTOMATIC_PERMISSION_SOURCES.includes(key)) into.automatic++;
}

/** What a `tool_decision` with no `source` is filed under. */
const UNKNOWN_PERMISSION_SOURCE = "(unknown)";

/**
 * Places the host-declared skills on the cards, and on the session (#0021, R13).
 *
 * `host` OVERWRITES whatever the transcript heuristics concluded for the same
 * slug: it is the only one of the three that is a statement rather than an
 * inference.
 *
 * Attribution is by `agent.name`, and only when that name resolves to ONE run.
 * Two `researcher`s in a session are the same name on the event, and putting
 * the skill on either card would be a claim the data does not support — so it
 * stays at session level, where `hostSkills` reports it without inventing an
 * owner. A run-less event (no `agent`) belongs to the orchestrator, which is
 * the one card that is always exactly one.
 */
function applyHostSkills(
  session: SessionAudit,
  declared: Array<{ skill: string; agent: string | null }>,
): void {
  if (declared.length === 0) return;

  const bySlug = new Map<string, SkillUse>();
  for (const { skill, agent } of declared) {
    bySlug.set(skill, { slug: skill, source: "host" });

    const target = agent === null ? session.orchestrator : onlyRunOfType(session.agents, agent);
    if (!target) continue;
    const existing = target.skills.findIndex((s) => s.slug === skill);
    if (existing >= 0) target.skills[existing] = { slug: skill, source: "host" };
    else target.skills.push({ slug: skill, source: "host" });
    if (!target.skillsRead.includes(skill)) target.skillsRead.push(skill);
    target.skills.sort((a, b) => a.slug.localeCompare(b.slug));
  }

  session.hostSkills = [...bySlug.values()].sort((a, b) => a.slug.localeCompare(b.slug));
}

/** The single run of `agentType`, or null when zero or several match. */
function onlyRunOfType(agents: AgentRun[], agentType: string): AgentRun | null {
  const matches = agents.filter((a) => a.agentType === agentType);
  return matches.length === 1 ? (matches[0] ?? null) : null;
}

/**
 * When an event happened, in epoch milliseconds.
 *
 * `tsMs` wins whenever the writer recorded it (#685). `ts` is stamped by `date`
 * at second resolution and TRUNCATES, so it reads up to 999 ms early — always
 * in the same direction, which is what makes it unsafe at a window boundary.
 * The `ts` fallback is what keeps logs written before the field parseable.
 */
function eventAt(event: HookEvent): number {
  if (event.tsMs !== undefined) return event.tsMs;
  return Date.parse(event.ts);
}

/**
 * The events in the order they actually happened.
 *
 * File order is ARRIVAL order — parallel agents append to one log — so it was
 * never the chronology, and `ts` alone could not repair it: 84% of a measured
 * session's events share their second with another. `tsMs` can, so a card now
 * lists its hooks in the order they ran.
 *
 * An event whose time cannot be read inherits the last known one instead of
 * becoming `NaN`. That keeps the comparator total (a `NaN` makes `sort`
 * order-dependent and its result meaningless) and leaves such events exactly
 * where the file put them, which is the only information left about them.
 */
function chronological(events: HookEvent[]): HookEvent[] {
  let last = 0;
  return events
    .map((event, index) => {
      const at = eventAt(event);
      if (Number.isFinite(at)) last = at;
      return { event, index, at: last };
    })
    .sort((a, b) => a.at - b.at || a.index - b.index)
    .map((keyed) => keyed.event);
}

/** Which run's card an event belongs on. */
/**
 * Hook phases that only ever fire in the process owning the session.
 *
 * A subagent cannot produce one: `SubagentStop` runs in the PARENT once a child
 * has already died, and the session-level phases bracket the whole run. Listing
 * them is what stops the time-window fallback below from placing an event
 * inside a card where it is structurally impossible — in the reference session
 * that mistake put `subagent-stop-handoff 21x` on a reviewer that never spawned
 * anything (every agent there had `spawnDepth: 1` and zero `Agent` calls).
 *
 * The payload's own `agent_id` does not rescue this, and #560 measured why: on
 * `SubagentStop` that field is a per-FIRING identifier, not an agent's. The same
 * session sent 112 distinct ids across 117 firings, 102 of which appear nowhere
 * under `~/.claude` — not as a transcript, not as a filename, not inside one —
 * while the identical payload field on the Bash-phase hooks of that same session
 * yielded 11 stable ids across 485 events. Only each agent's terminal firing
 * carried an id that resolves. The parent is the honest owner either way — it is
 * the process that ran the hook and paid its milliseconds — and the event keeps
 * its `agentId`, so nothing is lost by not guessing.
 *
 * `SubagentStop` stays on this list although navori's own handoff hook left that
 * phase in #774: the list describes the HOST's phases, not navori's
 * registrations. Logs already on disk carry those events, and the engram plugin
 * still registers there. The handoff hook now records `PostToolUse`, which is
 * NOT parent-only — it lands on the orchestrator through the `ORCHESTRATOR_OWNER`
 * branch of `ownerOf` instead, which is the same answer by a different route.
 */
const PARENT_ONLY_PHASES = new Set([
  "SessionStart",
  "SessionEnd",
  "UserPromptSubmit",
  "PreCompact",
  "Stop",
  "SubagentStop",
  "Notification",
]);

/**
 * What the `audit-log` partial writes as the owner when the hook fired on the
 * main thread rather than inside a subagent (#709).
 *
 * It is a literal shared with a shell script that cannot import it, so
 * `audit-log-owner.test.ts` pins the pairing — the same drift a generated
 * partial closes elsewhere, guarded here by a test because it is one word.
 */
export const ORCHESTRATOR_OWNER = "orchestrator";

function ownerOf(event: HookEvent, session: SessionAudit): HookEvent[] {
  if (PARENT_ONLY_PHASES.has(event.phase)) return session.orchestrator.hookEvents;

  if (event.agentId) {
    // The main thread says so outright. Before #709 the recorder emitted the
    // repo's `cwd` here — not because the host sends it (it sends nothing at
    // all off a subagent) but because of a shell bug in the `audit-log`
    // partial, which is why 79% of the park's recorded owners are a path. Both
    // spellings resolve the same way below; this branch only makes the intent
    // legible instead of leaving it to the "names nobody" fallback.
    if (event.agentId === ORCHESTRATOR_OWNER) return session.orchestrator.hookEvents;

    const byId = session.agents.find((a) => a.agentId === event.agentId);
    // An id naming nobody is INVALID data, not missing data, and the difference
    // decides the owner. Falling through to the window re-attributed those to
    // whichever agent happened to be alive — ~294 of the reference session's
    // events, on top of the 99 stray `SubagentStop`s. When the payload names
    // someone we cannot find, the one thing we know is that the window's answer
    // would be a different someone. This is also what keeps logs written BEFORE
    // #709 reading correctly: a `cwd` matches no agent, so it lands here.
    return byId ? byId.hookEvents : session.orchestrator.hookEvents;
  }

  if (event.tsMs !== undefined || event.ts) {
    // `eventAt` prefers `tsMs`, and the window is exactly where that matters:
    // the transcript states an agent's bounds in milliseconds, so a `ts`
    // truncated to the second can fall short of a start it actually followed.
    const at = eventAt(event);
    if (Number.isFinite(at)) {
      const inWindow = session.agents.filter((a) => {
        const from = Date.parse(a.startedAt);
        const to = Date.parse(a.endedAt);
        return Number.isFinite(from) && Number.isFinite(to) && at >= from && at <= to;
      });
      // EXACTLY one candidate, or none: with two overlapping agents the window
      // cannot decide, and inventing an owner is worse than saying "the
      // session". The orchestrator is the honest home for an unattributable
      // event, since it is the run that spans all of them.
      if (inWindow.length === 1 && inWindow[0]) return inWindow[0].hookEvents;
    }
  }
  return session.orchestrator.hookEvents;
}
