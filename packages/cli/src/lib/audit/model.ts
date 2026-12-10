import type { PiExtensionControl } from "../../engines/pi/denials.ts";

/**
 * Domain model for `navori audit`.
 *
 * Two sources feed it, and neither can replace the other:
 *  - the session's append-only event log (what the harness did), and
 *  - Claude Code's transcript JSONL (the ONLY place token usage exists —
 *    no hook payload carries tokens or cost).
 */

/** The four usage counters plus thinking, as reported per assistant message. */
export const AUDIT_READ_LIMITS = Object.freeze({
  maxLineBytes: 1_048_576,
  eventsPerSession: 100_000,
  sessionsPerReport: 10_000,
  pathsPerReport: 100_000,
  factsPerReport: 100_000,
  technicalBytes: 256,
  timestampBytes: 64,
  pathBytes: 4096,
  normalizedFactBytes: 2048,
});

/** Numeric read ceilings allow smaller synthetic budgets while retaining every limit key. */
export type AuditReadLimits = { [Key in keyof typeof AUDIT_READ_LIMITS]: number };

/** Loss counts are exact only after a continued scan; early stop has unknown remainder. */
export interface AuditReadDiagnostics {
  sourceStatus: "observed" | "unavailable" | "invalid";
  reason: "missing" | "unreadable" | "unsafe" | "changed" | null;
  bytesRead: number;
  lines: number;
  completeLines: number;
  malformedJson: number;
  invalidUtf8: number;
  oversizedLines: number;
  incompleteTail: boolean;
  stoppedEarly: boolean;
  omitted: number | null;
  omittedLowerBound: number;
}

/** Content-free report-wide resource accounting, shared by discovery and parser. */
export interface AuditBudgetDiagnostics {
  limits: AuditReadLimits;
  retainedFacts: number;
  retainedPaths: number;
  retainedSessions: number;
  omittedFacts: number | null;
  omittedLowerBound: number;
  truncated: boolean;
}
export interface AuditReadBudget {
  diagnostics: AuditBudgetDiagnostics;
  sessionEntries: Map<string, number>;
  retainedObjects: WeakSet<object>;
  objectOwners: WeakMap<object, string | null>;
  dictionaryEntries: WeakMap<object, number>;
  retainedPaths: Map<string, string>;
}
/** One bounded root event view is shared by discovery, parser and sibling units. */
export interface AuditLogView {
  records: Record<string, unknown>[];
  reading?: AuditReadDiagnostics;
  normalizationLoss?: number;
  budget: AuditReadBudget;
}

/** Lower ceilings are injectable for synthetic probes only, never a runtime config knob. */
export function createAuditReadBudget(limits: Partial<AuditReadLimits> = {}): AuditReadBudget {
  const selected = { ...AUDIT_READ_LIMITS, ...limits };
  for (const key of Object.keys(selected) as Array<keyof typeof selected>)
    if (
      !Number.isSafeInteger(selected[key]) ||
      selected[key] < 1 ||
      selected[key] > AUDIT_READ_LIMITS[key]
    )
      throw new RangeError("invalid-audit-budget");
  return {
    diagnostics: {
      limits: selected,
      retainedFacts: 0,
      retainedPaths: 0,
      retainedSessions: 0,
      omittedFacts: 0,
      omittedLowerBound: 0,
      truncated: false,
    },
    sessionEntries: new Map(),
    retainedObjects: new WeakSet(),
    objectOwners: new WeakMap(),
    dictionaryEntries: new WeakMap(),
    retainedPaths: new Map(),
  };
}

/** Record known omissions; unknown remainder is never serialized as a measured zero. */
export function omitAuditFacts(budget: AuditReadBudget, count = 1, unknownRemainder = false): void {
  const diagnostics = budget.diagnostics;
  diagnostics.truncated = true;
  diagnostics.omittedLowerBound += count;
  diagnostics.omittedFacts =
    unknownRemainder || diagnostics.omittedFacts === null ? null : diagnostics.omittedFacts + count;
}

/** Reserve each retained structured object once, including nested control entries. */
export function retainAuditFact(
  budget: AuditReadBudget,
  sessionKey: string | null,
  value: object,
): boolean {
  if (budget.retainedObjects.has(value)) return true;
  const session = sessionKey === null ? undefined : budget.sessionEntries.get(sessionKey);
  const objects: object[] = [];
  const visited = new WeakSet<object>();
  const limits = budget.diagnostics.limits;
  const available = Math.min(
    limits.factsPerReport - budget.diagnostics.retainedFacts,
    sessionKey === null ? limits.factsPerReport : limits.eventsPerSession - (session ?? 0),
  );
  const collect = (item: unknown): void => {
    if (
      typeof item !== "object" ||
      item === null ||
      budget.retainedObjects.has(item) ||
      visited.has(item) ||
      objects.length > available
    )
      return;
    objects.push(item);
    visited.add(item);
    for (const child of Object.values(item)) {
      collect(child);
      if (objects.length > available) break;
    }
  };
  collect(value);
  if (
    (sessionKey !== null &&
      session === undefined &&
      budget.sessionEntries.size >= limits.sessionsPerReport) ||
    (sessionKey !== null && (session ?? 0) + objects.length > limits.eventsPerSession) ||
    budget.diagnostics.retainedFacts + objects.length > limits.factsPerReport
  ) {
    omitAuditFacts(budget, objects.length, objects.length > available);
    return false;
  }
  for (const object of objects) {
    budget.retainedObjects.add(object);
    budget.objectOwners.set(object, sessionKey);
  }
  if (sessionKey !== null) budget.sessionEntries.set(sessionKey, (session ?? 0) + objects.length);
  budget.diagnostics.retainedFacts += objects.length;
  budget.diagnostics.retainedSessions = budget.sessionEntries.size;
  return true;
}

/** Dynamic dictionary entries are retained facts too, not free scalar properties. */
export function retainAuditDictionary(
  budget: AuditReadBudget,
  sessionKey: string | null,
  dictionary: Record<string, unknown>,
): boolean {
  if (budget.dictionaryEntries.has(dictionary)) return true;
  const keys = Object.keys(dictionary);
  const limits = budget.diagnostics.limits;
  const existing = budget.retainedObjects.has(dictionary) ? 0 : 1;
  const session = sessionKey === null ? 0 : (budget.sessionEntries.get(sessionKey) ?? 0);
  if (
    keys.some((key) => Buffer.byteLength(key) > limits.technicalBytes) ||
    budget.diagnostics.retainedFacts + existing + keys.length > limits.factsPerReport ||
    (sessionKey !== null && session + existing + keys.length > limits.eventsPerSession)
  ) {
    omitAuditFacts(budget, keys.length || 1);
    return false;
  }
  if (!retainAuditFact(budget, sessionKey, dictionary)) return false;
  budget.dictionaryEntries.set(dictionary, keys.length);
  budget.diagnostics.retainedFacts += keys.length;
  if (sessionKey !== null)
    budget.sessionEntries.set(
      sessionKey,
      (budget.sessionEntries.get(sessionKey) ?? 0) + keys.length,
    );
  return true;
}

/** Release folded transient records; derived facts must reserve their own retained objects first. */
export function releaseAuditFact(budget: AuditReadBudget, value: object, descendants = true): void {
  const owner = budget.objectOwners.get(value);
  if (owner === undefined) return;
  budget.objectOwners.delete(value);
  budget.retainedObjects.delete(value);
  const entries = budget.dictionaryEntries.get(value) ?? 0;
  budget.dictionaryEntries.delete(value);
  budget.diagnostics.retainedFacts -= 1 + entries;
  if (owner !== null)
    budget.sessionEntries.set(
      owner,
      Math.max(0, (budget.sessionEntries.get(owner) ?? 1) - 1 - entries),
    );
  if (!descendants) return;
  for (const child of Object.values(value))
    if (typeof child === "object" && child !== null) releaseAuditFact(budget, child);
}

/** Intern private paths once in the capped report context; no path reaches diagnostics. */
export function retainAuditPath(budget: AuditReadBudget, path: string): string | null {
  const known = budget.retainedPaths.get(path);
  if (known) return known;
  const limits = budget.diagnostics.limits;
  if (
    Buffer.byteLength(path) > limits.pathBytes ||
    budget.retainedPaths.size >= limits.pathsPerReport ||
    budget.diagnostics.retainedFacts >= limits.factsPerReport
  ) {
    omitAuditFacts(budget);
    return null;
  }
  budget.retainedPaths.set(path, path);
  budget.diagnostics.retainedFacts++;
  budget.diagnostics.retainedPaths = budget.retainedPaths.size;
  return path;
}

/** Canonical closed metadata payload equality is independent of JSON key insertion order. */
export function canonicalAuditMetadata(record: Record<string, unknown>): string | null {
  const common = ["wireVersion", "eventId", "host", "rootSessionId", "event", "tsMs", "agentId"];
  const fields =
    record.event === "hook"
      ? [
          ...common,
          "name",
          "phase",
          "verdict",
          "source",
          "ms",
          "toolUseId",
          "kind",
          "tool",
          "reason",
        ]
      : record.event === "prompt"
        ? [...common, "kind", "length"]
        : record.event === "session-end"
          ? [...common, "reason"]
          : [];
  if (
    !fields.length ||
    record.wireVersion !== 1 ||
    (!["claude", "codex"].includes(String(record.host)) &&
      !(
        record.host === "pi" &&
        (record.event === "session-end" ||
          (record.event === "hook" && record.phase !== "SessionStart"))
      )) ||
    typeof record.eventId !== "string" ||
    !record.eventId ||
    typeof record.rootSessionId !== "string" ||
    !record.rootSessionId ||
    typeof record.tsMs !== "number" ||
    !Number.isSafeInteger(record.tsMs) ||
    record.tsMs < 0
  )
    return null;
  const out: Record<string, string | number> = {};
  for (const key of Object.keys(record).sort()) {
    const value = record[key];
    if (
      !fields.includes(key) ||
      (typeof value !== "string" && typeof value !== "number") ||
      (typeof value === "string" && Buffer.byteLength(value) > AUDIT_READ_LIMITS.technicalBytes) ||
      (typeof value === "number" && (!Number.isSafeInteger(value) || value < 0))
    )
      return null;
    out[key] = value;
  }
  if (record.event === "prompt" && (record.kind !== "user" || typeof record.length !== "number"))
    return null;
  if (
    record.event === "session-end" &&
    !["clear", "logout", "prompt_input_exit", "bypass_permissions_disabled", "other"].includes(
      String(record.reason),
    )
  )
    return null;
  if (
    record.event === "hook" &&
    (typeof record.name !== "string" ||
      typeof record.source !== "string" ||
      typeof record.ms !== "number" ||
      ![
        "PreToolUse",
        "PostToolUse",
        "SessionStart",
        "SessionEnd",
        "Stop",
        "SubagentStart",
        "SubagentStop",
        "UserPromptSubmit",
        "PreCompact",
        "unknown",
      ].includes(String(record.phase)) ||
      ![
        "allow",
        "ask",
        "block",
        "deny",
        "skip",
        "noop",
        "clean",
        "dirty",
        "inject",
        "repeat",
        "partial",
        "compact-advice",
        "gate-started",
        "gate-killed",
        "fail-open",
        "unknown",
      ].includes(String(record.verdict)) ||
      (record.kind !== undefined && !["hard", "ask", "advisory"].includes(String(record.kind))) ||
      (record.tool !== undefined &&
        !["Bash", "Edit", "Read", "Write", "Agent", "Task", "NotebookEdit"].includes(
          String(record.tool),
        )) ||
      ![
        "core",
        "plugin:semgrep",
        "plugin:jscpd",
        "plugin:engram",
        "plugin:codegraph",
        "plugin:tgrep",
        "unknown",
      ].includes(String(record.source)) ||
      (record.reason !== undefined && !isHookReason(record.reason)))
  )
    return null;
  const canonical = JSON.stringify(out);
  return Buffer.byteLength(canonical) <= AUDIT_READ_LIMITS.normalizedFactBytes ? canonical : null;
}

/** Exclude every contradictory ID before projection; legacy history remains readable. */
export function qualifyAuditMetadataRecords(
  records: readonly Record<string, unknown>[],
  budget: AuditReadBudget,
  sessionKey: string,
): { records: Record<string, unknown>[]; conflicts: number; unsupported: number } {
  const identities = new Map<
    string,
    { canonical: string; record: Record<string, unknown>; conflict: boolean }
  >();
  let unsupported = 0;
  for (const record of records) {
    if (record.wireVersion === undefined) continue;
    const canonical = canonicalAuditMetadata(record);
    if (!canonical || record.rootSessionId !== sessionKey) {
      unsupported++;
      continue;
    }
    const id = String(record.eventId);
    const prior = identities.get(id);
    if (prior) {
      if (prior.canonical !== canonical) prior.conflict = true;
      continue;
    }
    const entry = { canonical, record, conflict: false };
    if (retainAuditFact(budget, sessionKey, entry)) identities.set(id, entry);
    else unsupported++;
  }
  const qualified = records.filter((record) => {
    if (record.wireVersion === undefined) return true;
    const entry = identities.get(String(record.eventId));
    return entry?.record === record && !entry.conflict;
  });
  const conflicts = [...identities.values()].filter((entry) => entry.conflict).length;
  for (const entry of identities.values()) releaseAuditFact(budget, entry, false);
  return { records: qualified, conflicts, unsupported };
}

/** Scalar-ish keys a transcript record needs to stay measurable once it exceeds the fact cap. */
const SKELETON_TOP = [
  "type",
  "subtype",
  "timestamp",
  "sessionId",
  "cwd",
  "agentId",
  "isSidechain",
  "isCompactSummary",
  "gitBranch",
  "version",
  "permissionMode",
  "mode",
  "operation",
  "prNumber",
  "hookEvent",
];
const SKELETON_BLOCK = ["type", "id", "name", "tool_use_id", "is_error", "_auditClaude"];
const SKELETON_INPUT = ["command", "subagent_type", "skill", "file_path", "notebook_path"];

/** Pick the listed keys of an object, if any. */
function pick(source: unknown, keys: readonly string[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (typeof source !== "object" || source === null) return out;
  for (const key of keys) if (key in source) out[key] = (source as Record<string, unknown>)[key];
  return out;
}

/** Measurement skeleton of an over-cap transcript record: usage and tool_use name/id survive. */
function transcriptSkeleton(record: Record<string, unknown>): Record<string, unknown> {
  const out = pick(record, SKELETON_TOP);
  const result = pick(record.toolUseResult, ["agentId"]);
  if (Object.keys(result).length) out.toolUseResult = result;
  const message = record.message;
  if (typeof message === "object" && message !== null) {
    const m = message as Record<string, unknown>;
    const kept = pick(m, ["id", "model", "role", "usage"]);
    if (Array.isArray(m.content))
      kept.content = m.content.map((block) => {
        const b = pick(block, SKELETON_BLOCK);
        // Content is dropped, the key stays so the block still validates as its type.
        const stub = { text: "text", thinking: "thinking", redacted_thinking: "data" }[
          String(b.type)
        ];
        if (stub) b[stub] = "";
        if (b.type === "image") b.source = { type: "url", url: "" };
        const input = pick((block as Record<string, unknown> | null)?.input, SKELETON_INPUT);
        if (Object.keys(input).length) b.input = input;
        return b;
      });
    out.message = kept;
  }
  return out;
}

/**
 * Normalize transient JSON before retention. Clipping free text (long strings, arrays or
 * depth under non-technical keys) is display projection, not loss; clipped strings stay as
 * `""` so shape validators still see the key. Technical keys, field names and key counts
 * still count as loss, and an over-cap transcript record projects to a measurement skeleton.
 */
export function normalizeAuditRecord(
  value: unknown,
  source: string,
): { value: Record<string, unknown> | null; omitted: number } {
  let omitted = 0;
  const technical = new Set([
    "type",
    "timestamp",
    "id",
    "session_id",
    "thread_id",
    "parent_thread_id",
    "forked_from_id",
    "cwd",
    "cli_version",
    "source",
    "turn_id",
    "root_turn_id",
    "response_id",
    "model",
    "usage",
    "call_id",
    "name",
    "item",
    "started_at_ms",
    "sender_thread_id",
    "subagent",
    "thread_spawn",
    "input_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
    "total_tokens",
  ]);
  const projected = (key: string): boolean =>
    !technical.has(key) && !/^(timestamp|ts|observedAt|cwd|transcript|sourcePath|path)$/.test(key);
  // `free`: some ancestor is display content, so a subtree past the depth cap (a tool schema)
  // is projection too; a technical key names measurement-bearing data and still counts.
  const normalize = (item: unknown, key: string, depth: number, free = false): unknown => {
    free ||= depth > 0 && projected(key);
    if (depth > 12) {
      if (!free) omitted++;
      return undefined;
    }
    if (typeof item === "string") {
      const limit = /^(timestamp|ts|observedAt)$/.test(key)
        ? AUDIT_READ_LIMITS.timestampBytes
        : /^(cwd|transcript|sourcePath|path)$/.test(key)
          ? AUDIT_READ_LIMITS.pathBytes
          : AUDIT_READ_LIMITS.technicalBytes;
      if (Buffer.byteLength(item) <= limit) return item;
      if (projected(key)) return "";
      omitted++;
      return undefined;
    }
    if (Array.isArray(item)) {
      // Every array the miners read is a `content` block list (message.content / tool_result.content);
      // other long arrays (file lines, tool schemas) are display content.
      if (item.length > 128 && (!projected(key) || key === "content")) omitted += item.length - 128;
      return item.slice(0, 128).map((child) => normalize(child, key, depth + 1, free));
    }
    if (typeof item !== "object" || item === null) return item;
    const out: Record<string, unknown> = {};
    for (const [field, child] of Object.entries(item)) {
      if (source === "rollout" && !technical.has(field) && field !== "payload") continue;
      if (
        Buffer.byteLength(field) > AUDIT_READ_LIMITS.technicalBytes ||
        Object.keys(out).length >= 128
      ) {
        omitted++;
        continue;
      }
      const normalized = normalize(child, field, depth + 1, free);
      if (normalized !== undefined) out[field] = normalized;
    }
    return out;
  };
  const normalized = normalize(value, "", 0);
  if (typeof normalized !== "object" || normalized === null || Array.isArray(normalized))
    return { value: null, omitted };
  const cap = AUDIT_READ_LIMITS.normalizedFactBytes;
  if (Buffer.byteLength(JSON.stringify(normalized)) <= cap)
    return { value: normalized as Record<string, unknown>, omitted };
  // A Claude identity head (no Codex `payload`) projects like a transcript record.
  if (source === "transcript" || (source === "metadata" && !("payload" in normalized))) {
    const skeleton = transcriptSkeleton(normalized as Record<string, unknown>);
    if (Buffer.byteLength(JSON.stringify(skeleton)) <= cap) return { value: skeleton, omitted };
  }
  // A Codex head carries tool schemas: keep only its technical fields, as a rollout read does.
  if (source === "metadata" && "payload" in (normalized as object)) {
    const technicalOnly = normalizeAuditRecord(value, "rollout");
    if (technicalOnly.value) return technicalOnly;
  }
  return { value: null, omitted: omitted + 1 };
}

export interface TokenTotals {
  input: number;
  output: number;
  cacheRead: number;
  cacheCreation: number;
  thinking: number;
}

/** Versioned, content-free ownership facts; physical rollout names are not identities. */
export interface CodexIdentity {
  threadId: string;
  rootSessionId: string;
  parentThreadId: string | null;
  relation: "root" | "child" | "unknown";
  sourceVersion: "0.160.0";
  checkout: string;
}

/** Registration is an observation, never a lifecycle or tool event. Paths stay private. */
export interface ChildSourceRegistration {
  schemaVersion: 1;
  event: "child-source";
  host: "codex";
  rootSessionId: string;
  threadId: string;
  parentThreadId: string;
  sourceVersion: "0.160.0";
  sourcePath: string;
  observedAt: string;
  sourceHeaderFingerprint: string;
}

/** Identity charset shared with the hook and the parser (`[A-Za-z0-9_-]`, 1..256). */
export const AUDIT_ID_PATTERN = /^[A-Za-z0-9_-]{1,256}$/;

/** Closed set of refusal reasons a root log may carry; never free text. */
export type ChildSourceRefusalReason = "binding-unverified" | "binding-conflict";

/**
 * A refused `--capture-child`, so a silent hook failure stays visible in the report.
 * Carries ids, a closed reason and a timestamp only: no path, no rollout content.
 */
export interface ChildSourceRefusal {
  schemaVersion: 1;
  event: "child-source-refused";
  host: "codex";
  rootSessionId: string;
  threadId: string;
  reason: ChildSourceRefusalReason;
  observedAt: string;
}

/** Provider amounts are inclusive/subset facts, never Claude pricing estimates. */
export type CodexUsageComponent =
  | "inputTotal"
  | "ordinaryInput"
  | "cacheRead"
  | "cacheWrite"
  | "output"
  | "reasoning"
  | "totalTokens";
export interface CodexResponseFact {
  threadId: string;
  rootSessionId: string;
  turnId: string;
  responseId: string;
  at: string | null;
  model: string | null;
  values: Record<CodexUsageComponent, number | null>;
  evidence: Record<CodexUsageComponent, MetricEvidence>;
}
/** Stable owned activity IDs support report-local dedup without retaining human payloads. */
export interface CodexActivityFact {
  kind: "turn" | "model" | "tool";
  id: string;
  name: string | null;
  at: string | null;
}
/** Sanitized run provenance; private physical binding paths/fingerprints never enter reports. */
export interface CodexRunFacts {
  threadId: string;
  rootSessionId: string;
  parentThreadId: string | null;
  sourceVersion: string | null;
  capturedAt: string | null;
  source: MetricEvidence;
  responses: CodexResponseFact[];
  activity: CodexActivityFact[];
  usage: Record<CodexUsageComponent, number | null>;
  usageAvailability: Record<CodexUsageComponent, MetricEvidence>;
}

/** Decode only the pinned ownership contract; unknown versions never borrow its semantics. */
export function normalizeCodexIdentity(
  fields: Record<string, unknown>,
  checkout: string,
):
  | { status: "verified"; identity: CodexIdentity }
  | {
      status: "unsupported" | "identity-conflict" | "wrong-format";
    } {
  if (fields.cli_version !== "0.160.0") return { status: "unsupported" };
  const id = (value: unknown): value is string =>
    typeof value === "string" && /^[A-Za-z0-9_-]{1,256}$/.test(value);
  const root = fields.session_id ?? fields.id;
  if (!id(fields.id) || !id(root) || typeof fields.cwd !== "string")
    return { status: "wrong-format" };
  const object = (value: unknown): Record<string, unknown> | null =>
    typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : null;
  const source = object(fields.source);
  const subagent = object(source?.subagent);
  const spawn = object(subagent?.thread_spawn);
  const top = fields.parent_thread_id;
  const nested = spawn?.parent_thread_id;
  if ((top !== undefined && top !== null && !id(top)) || (spawn && !id(nested)))
    return { status: "wrong-format" };
  if (id(top) && id(nested) && top !== nested) return { status: "identity-conflict" };
  const parent = id(top) ? top : id(nested) ? nested : null;
  if (
    parent === fields.id ||
    (fields.id === root && (parent !== null || source?.subagent !== undefined))
  )
    return { status: "identity-conflict" };
  return {
    status: "verified",
    identity: {
      threadId: fields.id,
      rootSessionId: root,
      parentThreadId: parent,
      relation: fields.id === root ? "root" : parent ? "child" : "unknown",
      sourceVersion: "0.160.0",
      checkout,
    },
  };
}

/** Public evidence states; initialization counters are never evidence. */
export type AvailabilityState = "observed" | "partial" | "unavailable" | "unsupported" | "invalid";
export type EvidenceReason =
  | "missing"
  | "unreadable"
  | "not-observed"
  | "malformed"
  | "live-tail"
  | "ownership-unknown"
  | "unsealed"
  | "unsupported-component"
  | "empty-population"
  | "incomplete-enumeration"
  | "identity-conflict"
  | "child-capture-refused";
export interface MetricEvidence {
  state: AvailabilityState;
  reason: EvidenceReason | null;
  source: "transcript" | "rollout" | "audit-log" | "otlp" | "host-metadata" | "aggregate";
  adapter: "claude-transcript" | "codex-rollout" | "pi-session" | "audit-log" | "otlp" | null;
  sourceVersion: string | null;
}
/** Content-free source diagnostics, independent of metric completeness. */
export interface SourceHealth extends MetricEvidence {
  normalizedOmissions?: number;
  metadataConflicts?: number;
  /** Codex children whose capture was refused and never registered afterwards. */
  childCaptureRefused?: number;
  unsupportedWire?: number;
  budget?: AuditBudgetDiagnostics;
  reading?: AuditReadDiagnostics;
  records: number;
  validRecords: number;
  parseErrors: number;
  incompleteTail: boolean;
  from: string | null;
  to: string | null;
}
/** Contributor counts distinguish a measured zero from an empty reduction. */
export interface MetricPopulation extends MetricEvidence {
  eligible: number | null;
  observed: number;
  partial: number;
  unavailable: number;
  unsupported: number;
  invalid: number;
  contributors?: number;
  policy?: "measured" | "observed-only";
}

/** Output measurements may be unknown even when parser identities are numbers. */
export type NullableMeasurements<T> = T extends number
  ? number | null
  : T extends readonly (infer U)[]
    ? NullableMeasurements<U>[]
    : T extends object
      ? {
          [K in keyof T]: K extends
            | "toolCounts"
            | "toolCountsByMode"
            | "models"
            | "mcpCalls"
            | "repeatedCommands"
            | "toolErrorTypes"
            | "permissionModes"
            | "byModel"
            ? NullableMeasurements<T[K]> | null
            : NullableMeasurements<T[K]>;
        }
      : T;
export type PublishedAuditReport = Omit<
  NullableMeasurements<AuditReport>,
  "schemaVersion" | "availability" | "outcomes" | "comparison" | "recommendations"
> & {
  schemaVersion: 11;
  availability: Record<string, MetricPopulation>;
  outcomes?: AuditOutcomes;
  comparison?: SnapshotComparison;
  recommendations?: Recommendation[];
};

export function emptyTokens(): TokenTotals {
  return { input: 0, output: 0, cacheRead: 0, cacheCreation: 0, thinking: 0 };
}

export function addTokens(a: TokenTotals, b: TokenTotals): TokenTotals {
  return {
    input: a.input + b.input,
    output: a.output + b.output,
    cacheRead: a.cacheRead + b.cacheRead,
    cacheCreation: a.cacheCreation + b.cacheCreation,
    thinking: a.thinking + b.thinking,
  };
}

/** Every token that entered or left the model, for one subagent run. */
export interface AgentRun {
  /** Native parent tool result, never inferred from command failures inside a child. */
  nativeOutcome?: "completed" | "failed";
  /** Closed final handoff observation; absent on historical parsed sessions. */
  handoffBlocked?: boolean;
  codex?: CodexRunFacts;
  /** Pi transcript observation, never actor authority; absent without a confirmed invocation. */
  piOutcome?: "completed" | "failed";
  availability?: Record<string, MetricEvidence>;
  agentId: string;
  /** From `agent-<id>.meta.json`; falls back to the parent's `subagent_type`. */
  agentType: string;
  model: string | null;
  description: string;
  startedAt: string;
  endedAt: string;
  durationMs: number;
  spawnDepth: number;
  /**
   * `tool_use_id` of the parent's Claude `Agent` call, or `toolCallId` of its Pi
   * `navori_subagent` call (spec 0042 T10a / spec 0053 R3). Private join key,
   * absent for Codex, nested runs and unlinked runs;
   * never allowlisted, so it is not published.
   */
  spawnToolUseId?: string;
  /**
   * Union-ready `[startMs, endMs]` of this run's own Pre/PostToolUse pairs, the
   * same basis as the session's `activeMs` (spec 0042 T10b, M1). Private; it
   * excludes the idle gap of a resumed agent, which lies outside any pair, and
   * cannot separate a permission wait inside a pair. Absent without an audit log.
   */
  activeIntervals?: Array<[number, number]>;
  tokens: TokenTotals;
  /**
   * `cache_creation_input_tokens` of the agent's FIRST assistant message: the
   * price of merely existing (system prompt + CLAUDE.md hierarchy + agent
   * definition + git status), before any work happens. Measured 22-28k here.
   *
   * The transcript records its SIZE but not its CONTENT — the initial context
   * is never persisted. Attributing it to specific CLAUDE.md sections requires
   * reading the repo's own harness, which is what `harness.ts` does.
   */
  startupTokens: number;
  /** Agent ids whose [startedAt, endedAt] window overlaps this one. */
  overlapsWith: string[];
  /** tool name → call count. */
  toolCounts: Record<string, number>;
  /** Skill paths read, however they were read (tool `Skill` or `cat` via Bash).
   *  Kept as the flat list the older report shape consumed; `skills` below is
   *  the one that says HOW each was detected. */
  skillsRead: string[];
  /** Skills with their provenance, so a report can stop conflating "invoked"
   *  with "walked past" (#538-era `skillsRead` listed eleven skills for an agent
   *  that had merely listed the index directory). */
  skills: SkillUse[];
  /** Skill files seen through a directory listing or a glob, and therefore NOT
   *  counted as used. Reported so the discard is visible instead of silent. */
  skillsDiscarded: number;
  /**
   * `assistant` records that carried an `attributionSkill` at all.
   *
   * Recorded because ZERO of them and "no skill was used" are different facts
   * and would otherwise print the same. The field is undocumented, and the
   * host's own docs say the transcript format "is internal to Claude Code and
   * changes between versions", so a release that renames or drops it would
   * silently turn every session into "skills unused" — the exact shape of
   * misreading #673 and #674 already cost. A reader that sees 0 here knows the
   * instrument was blind, not that the harness was idle.
   */
  skillAttributionRecords: number;
  /** MCP server → the operations called on it, with counts. The transcript
   *  records these as flat `mcp__<server>__<op>` tool names; grouping is what
   *  turns them into "did this agent reach engram at all?". */
  mcpCalls: Record<string, Record<string, number>>;
  /** MCP server → whether this agent's declared `tools:` let it reach the
   *  server at all. Resolved when the report is built (that is where the
   *  harness catalog lives) and PERSISTED, so the JSON answers "was it barred
   *  or merely unused?" without re-reading the agent definitions. */
  mcpReach: Record<string, boolean>;
  /** MCP server → tokens of `CLAUDE.md` sections requiring it that this agent
   *  paid for in its startup WITHOUT being able to reach it (R20). A label says
   *  the reach is barred; this says what the bar costs. */
  mcpBarredTokens: Record<string, number>;
  /** Hook executions recorded by the harness itself, in order. The transcript
   *  only ever sees a hook that blocked or injected, so this is the sole
   *  evidence that a hook ran and let the action through. */
  hookEvents: HookEvent[];
  /** Hook blocks and permission denials that reached this agent's context.
   *  DERIVED from `toolErrors` (`harnessBlock + permissionDenied`) so the number
   *  keeps the meaning it has always had while the breakdown carries the rest. */
  frictionEvents: number;
  /** The same errors in full, by cause — including the classes the old count
   *  visited and threw away (#686). */
  toolErrors: ToolErrors;
  /** Normalized Bash commands run 3+ times, and how often. Repetition = rework. */
  repeatedCommands: Record<string, number>;
  /**
   * Bash calls the host's built-in read-only set resolves WITHOUT the
   * classifier, so the round-trip count can stop charging for them (#730).
   *
   * A flat number, unlike the orchestrator's per-mode map, because a subagent
   * transcript declares no permission mode: the signal only subtracts these
   * when the whole session stayed in `auto`, which is the same condition under
   * which it adds the subagent's Bash calls in the first place.
   */
  classifierExemptBash: number;
  /** Verdict string found in the run's output, when the agent emits one. */
  verdict: "APPROVED" | "CHANGES_REQUESTED" | null;
  /** Native file writes observed in this run's Claude transcript. */
  observedArtifactWrites?: ObservedArtifactWrite[];
  /**
   * Assistant turns: UNIQUE `message.id`s, never transcript lines (streaming
   * re-emits one line per content block, so lines over-count roughly 2x).
   * Optional on this and the next four fields because v9 reports and logs
   * written before spec 0039 do not carry them; readers treat absence as "not
   * measured", never as zero.
   */
  turns?: number;
  /** The transcript carries the host's turn-limit stop (`maxTurns`). UNVERIFIED
   *  record shape until the F0a probe (R41); false when no such record exists. */
  turnLimitHit?: boolean;
  /** tool name → result size in bytes, one entry per call (R64). */
  toolResultBytes?: Record<string, number[]>;
  /** Largest context any one message sent: input + cache read + cache creation. */
  contextPeak?: number;
  /** `tool_use_id` → the Bash command whose call a hook BLOCKED, already
   *  redacted and cut to 160 chars (R66). Never holds any other command. */
  blockedCommands?: Record<string, string>;
}

/** A safe projection of a native Claude file-write request.
 *
 * This is deliberately not a handoff declaration: transcripts do not state a
 * feature, consumer, or review status. Paths are retained only after resolving
 * them beneath the transcript's cwd; command text and tool arguments never
 * enter the audit model.
 */
export interface ObservedArtifactWrite {
  actor: "orchestrator" | string;
  at: string | null;
  source: "native-write" | "native-edit" | "native-notebook-edit";
  outcome: "success" | "failed" | "unknown";
  location: { state: "repo-relative"; path: string } | { state: "outside-workspace" | "redacted" };
}

/**
 * Every `is_error` tool result that reached the model's context, by cause.
 *
 * The parser already had to visit each of these to find the four literals it
 * kept, so the classification costs nothing new — and what it used to discard
 * was most of the file: 117 of 168 error blocks across this repo's transcripts
 * (70%), of which 89 were shell commands that failed (#686).
 *
 * Classified by PREFIX, never by parsing a tool's free-form message: `Exit
 * code`, `<tool_use_error>` and the guard's own literal are stable, and a
 * heuristic over arbitrary tool prose ages badly.
 */
export interface ToolErrors {
  /** A navori hook refused the action (the guard's block, or a hook error). */
  harnessBlock: number;
  /** The permission layer or the user refused it. */
  permissionDenied: number;
  /** A shell command came back non-zero. The largest class, and the one that
   *  used to be worth nothing: an agent failing commands is doing rework. */
  shellFailure: number;
  /** The agent called a tool its own `tools:` does not grant. */
  toolUnavailable: number;
  /** An `Edit` whose target string was not in the file. */
  editMiss: number;
  /** Everything else that came back `is_error`. */
  other: number;
}

export function emptyToolErrors(): ToolErrors {
  return {
    harnessBlock: 0,
    permissionDenied: 0,
    shellFailure: 0,
    toolUnavailable: 0,
    editMiss: 0,
    other: 0,
  };
}

/** How a skill was detected, which is not the same as how much it is worth.
 *  `skill-tool` is an explicit invocation; `skill-md` is the file being opened,
 *  which is how skills are used in practice but also how a stray `cat` looks.
 *
 *  `host` is not an inference: Claude Code states it on the `api_request` event
 *  (`skill.name`), so it wins over the rest (#0021, R13).
 *
 *  `attribution` is not an inference either, and it answers a question no other
 *  source can (#725). While a skill is active the host stamps
 *  `attributionSkill` on each `assistant` record, so it marks the SPAN the
 *  skill was worked under rather than the moment it was invoked — and it is
 *  INHERITED BY SUBAGENTS, which is where the other sources go blind: measured
 *  on this repo, 249 subagent records worked under `solution-design` with only
 *  two `Skill` tool calls to show for it. Each attributed record carries its own
 *  `message.usage`, so it is also the only source that can price a skill.
 *
 *  It ranks BELOW `skill-tool` on purpose: an invocation in this transcript is
 *  direct evidence that this run reached for the skill, while an inherited span
 *  says the parent did. Both are stronger than a file having been opened. A
 *  session with no attributed record is read exactly as it always was. */
export type SkillSource = "host" | "skill-tool" | "attribution" | "skill-md";

export interface SkillUse {
  slug: string;
  source: SkillSource;
  /** `assistant` records the host stamped with this skill. Absent when the
   *  skill was not detected through attribution. */
  attributedRecords?: number;
  /** Output tokens produced while those records were attributed to this skill —
   *  what working under it actually cost. Same absence rule. */
  attributedOutputTokens?: number;
}

/**
 * Permission decisions the HOST resolved, grouped by who resolved them.
 *
 * This is the blind spot the third source exists for. `parse.ts` states it in
 * its own comment: a granted prompt is indistinguishable from a pre-approved
 * tool in the transcript, so the report could count REFUSALS
 * (`ToolErrors.permissionDenied`) and nothing about the grants. The host's
 * `tool_decision` event carries `source`, which says exactly that.
 *
 * `human` vs `automatic` is the split that answers the question the harness is
 * tuned against: how often the configuration got out of the operator's way,
 * versus how often it stopped to ask. `bySource` keeps the raw grouping —
 * including any value this version does not classify — because a total that
 * silently drops an unknown source is one nobody can audit.
 */
export interface PermissionDecisions {
  /** Every `source` seen → how many decisions it resolved. */
  bySource: Record<string, number>;
  /** `user_permanent`, `user_temporary`, `user_reject`, `user_abort`. */
  human: number;
  /** `config`, `hook`. */
  automatic: number;
  /** Every decision counted, classified or not. */
  total: number;
}

/** The `source` values a person produced by answering a prompt. */
export const HUMAN_PERMISSION_SOURCES = [
  "user_permanent",
  "user_temporary",
  "user_reject",
  "user_abort",
];

/** The `source` values resolved with nobody watching. */
export const AUTOMATIC_PERMISSION_SOURCES = ["config", "hook"];

/**
 * Epoch milliseconds → the second-resolution ISO the audit log speaks.
 *
 * ONE definition, because three writers reach for it: the OTel receiver stamps
 * it, the reader derives it for hook records that no longer carry one (#696),
 * and anything that formats an instant for this store has to agree with the
 * `date -u +%Y-%m-%dT%H:%M:%SZ` that shell hooks stamped for years — otherwise
 * two records of the same session sort by a string that means two things.
 */
export function isoSeconds(ms: number): string {
  return `${new Date(ms).toISOString().slice(0, 19)}Z`;
}

export function emptyPermissionDecisions(): PermissionDecisions {
  return { bySource: {}, human: 0, automatic: 0, total: 0 };
}

/** One hook execution, as the hook itself recorded it (see the `audit-log`
 *  partial). `ms` is measured inside the hook, never derived from the gap
 *  between consecutive events — those can belong to different hooks. */
export interface HookEvent {
  ts: string;
  /**
   * The same instant as `ts`, in epoch milliseconds — the one that can order
   * events (#685).
   *
   * `ts` is stamped by `date` at second resolution, and 9,085 of the 10,769
   * events measured in this repo's own store (84%) share their second with at
   * least one other, up to 11 in a single second. File order does not rescue
   * that either: parallel agents append to one file, so it is arrival order,
   * not chronological.
   *
   * Optional because logs written before the field existed only carry `ts`, and
   * those stay readable — `eventAt()` in `parse.ts` owns the fallback.
   */
  tsMs?: number;
  name: string;
  phase: string;
  verdict: string;
  ms: number;
  /** `core` or `plugin:<id>`: disabling a plugin changes which hooks run. */
  source: string;
  tool?: string;
  reason?: string;
  /** Present when the payload stated one; the reason attribution does not have
   *  to fall back to overlapping time windows. */
  agentId?: string;
  /** Correlates records produced by hooks for the same host tool invocation. */
  toolUseId?: string;
  /** How binding the outcome was; absent on records from older writers. */
  kind?: HookKind;
}

/** `hard` = a verdict/guard blocked; `ask` = the user was asked; `advisory` =
 *  proceeded with a warning. */
export type HookKind = "hard" | "ask" | "advisory";

/**
 * Closed set of block reasons a hook may record (#1117). Mirrored by the jq
 * allowlist in `_partials/audit-log.sh`; `hook-audit-instrumentation.test.ts`
 * fails when the two drift. Anything else is stored as `"unspecified"` — never
 * free text.
 */
export const HOOK_REASON_CODES = [
  "oversize",
  "no-verify",
  "push-base",
  "force-push-base",
  "rm-root",
  "rm-var",
  "no-preserve-root",
  "fork-bomb",
  "block-device",
  "managed-rewrite",
  "binary-missing",
  "plan-denied",
  "subcommand-unavailable",
  "native-hook",
  "foreign-repo",
  "foreign-gate",
  "pii-egress",
  "search-index-unavailable",
] as const;

/** Value of a hook record's `reason` on the wire: a code or `"unspecified"`. */
export function isHookReason(value: unknown): value is string {
  return (
    value === "unspecified" ||
    (typeof value === "string" && (HOOK_REASON_CODES as readonly string[]).includes(value))
  );
}

/**
 * Context an MCP server's `SessionStart` hook pushed into the session, unasked.
 *
 * Two numbers rather than one because they answer different questions: a
 * session can be handed memory twice (startup plus a post-compaction recovery)
 * and the volume is what makes the read matter — ~7.8k characters is the
 * median across this machine's transcripts, an order of magnitude more text
 * than the `mem_search` calls that were being counted instead.
 */
export interface InjectedContext {
  /** Injections detected in the transcript. */
  count: number;
  /** Characters of injected context, summed over those injections. */
  chars: number;
}

/** An orchestrator block with nothing observed: the base a session built from
 *  something other than a transcript starts from. */
export function emptyOrchestrator(): SessionAudit["orchestrator"] {
  return {
    tokens: emptyTokens(),
    startupTokens: 0,
    models: {},
    shellReads: 0,
    shellWrites: 0,
    toolCounts: {},
    toolCountsByMode: {},
    classifierExemptBashByMode: {},
    skillsRead: [],
    skills: [],
    skillsDiscarded: 0,
    skillAttributionRecords: 0,
    mcpCalls: {},
    mcpInjectedContext: {},
    hookEvents: [],
    frictionEvents: 0,
    toolErrors: emptyToolErrors(),
    repeatedCommands: {},
  };
}

/** One audited session: the orchestrator plus every subagent it spawned. */
export interface SessionAudit {
  /** Native boundary/restore ordering, not a claim about context quality. */
  compactionRecovery?: import("./engine-observations.ts").CompactionRecovery;
  /** Optional only for legacy in-memory inputs; absent evidence is unknown. */
  availability?: Record<string, MetricEvidence>;
  sources?: Partial<
    Record<"transcript" | "rollout" | "audit-log" | "otlp" | "host-metadata", SourceHealth>
  >;
  activeMs?: number | null;
  /**
   * Gaps between the last main-thread record and the next typed prompt, in
   * epoch ms, minus subagent windows (spec 0042 T10b, M4). Claude only and
   * private: timestamps of records, never content. Absent = no source.
   */
  idleBetweenTurns?: Array<[number, number]>;
  sessionId: string;
  startedAt: string;
  endedAt: string;
  wallClockMs: number;
  /** First human-typed prompt (`promptSource: "typed"`), not an injected one. */
  initialPrompt: string;
  /**
   * Human messages by delivery path (#489). `typed` starts a turn and fires
   * `UserPromptSubmit`, so the session log sees it; `queued` is written while
   * the agent works, is delivered inside the running turn, and fires nothing
   * — invisible to the hook, recovered here from the transcript. Reported so
   * the log's coverage is stated instead of assumed to be total.
   *
   * `queuedSystem` is the rest of that same queue: the host enqueues its own
   * notifications through the identical record, so counting every `enqueue` as
   * a human message put 424 machine messages against ~127 real ones in this
   * project's transcripts. Counted rather than dropped, like `skillsDiscarded`
   * — a filter that shrinks a number silently is one nobody can audit.
   */
  prompts: { typed: number; queued: number; queuedSystem: number };
  gitBranch: string | null;
  cwd: string | null;
  /** Claude Code versions seen; the basis of the format-drift warning. */
  ccVersions: string[];
  /**
   * The navori versions in play WHEN THE SESSION RAN, stamped by `--start` and
   * read back from the session log — never re-derived at report time.
   *
   * The report's own header states the version that GENERATED it, which is a
   * different number and was for a while the only one recorded: a report built
   * today over a session from three releases ago stamped today's version on it,
   * so a reader comparing sessions across an upgrade — the exact question the
   * audit exists to answer — was reading the wrong axis.
   *
   * `rendered` is the harness that shaped the session (the recorder's own marker,
   * see `renderedHarnessVersion`); `cli` is the binary that marked it. The two
   * diverge whenever the CLI was updated without a `render` — itself a finding.
   * Both are null for sessions marked before this field existed.
   */
  navori: { rendered: string | null; cli: string | null };
  /**
   * The same two versions re-read when the session was SEALED, and only when
   * one of them moved.
   *
   * `start` stamps once, which describes a session whose harness held still. A
   * rollout merged mid-session breaks that: `3f9cf38a` began under rendered
   * `0.7.0`, the rollout PR landed 26 minutes later, and the rest of the run
   * worked under `0.7.5` while the report credited the whole thing to `0.7.0`.
   * Null when nothing moved — or when there was no second reading to take at
   * all: a session that was never sealed, and equally one sealed by the
   * `SessionEnd` hook, whose `session-end` record carries no versions. So a
   * sealed session with null here is the normal case, not a contradiction.
   */
  navoriAtStop: { rendered: string | null; cli: string | null } | null;
  /**
   * Whether this session's log was sealed — by `audit --stop` or by the
   * session ending on its own.
   *
   * An unsealed session is still being written to, so every figure in its
   * report is a snapshot rather than a total: the same session audited three
   * hours apart reported 154 vs 184 Bash calls, 1h13m vs 1h24m, 2 vs 4 PRs —
   * both times presented as final. The `stop` record has been written since
   * audit-mode shipped; nothing read it.
   *
   * TWO records seal, and reading only the first was itself the bug: an
   * explicit `audit --stop` writes `stop`, while a session that just ends gets
   * `session-end` from the `SessionEnd` hook, which is how sessions normally
   * finish. Both can land in one log, and both set this to true.
   */
  sealed: boolean;
  /**
   * Why the session ended, as the `SessionEnd` payload stated it: `clear`,
   * `logout`, `other`, or the matcher that fired. Null when the log carries no
   * `session-end` — an explicit `--stop`, or a run that never closed.
   *
   * Recorded because `sealed` alone cannot tell a clean exit from a crash, and
   * the two mean opposite things about the figures above: a sealed-on-`logout`
   * session is complete, while a session with no seal at all may simply have
   * died with its log mid-write. The hook has always written this reason; it
   * was parsed and thrown away.
   */
  endReason: string | null;
  /**
   * permission-mode → occurrences. Load-bearing, not decorative: `auto` steers
   * the model toward Bash over Read/Grep, so without this the tool histogram
   * reads as a harness defect when it is just the permission mode.
   */
  permissionModes: Record<string, number>;
  prs: number[];
  orchestrator: {
    codex?: CodexRunFacts;
    tokens: TokenTotals;
    startupTokens: number;
    /**
     * model id → assistant messages served by it.
     *
     * Load-bearing for the token totals, not decorative: the orchestrator is
     * where most of a session's spend happens — `bd0e5268` billed 433k tokens
     * with zero subagents — and the same count means a different bill on Opus
     * than on Sonnet. A subagent's card has named its model since day one; the
     * thread that dominates the total did not.
     *
     * A map rather than one id because `/model` mid-session is legal: a single
     * winner would describe neither half. Empty for a transcript whose lines
     * declare no model.
     */
    models: Record<string, number>;
    /**
     * Bash calls whose leading binary reads or searches files — the work a
     * native `Read`/`Grep`/`Glob` would have done.
     *
     * Split out because the plain share of Bash cannot answer the question
     * `tool-mix` asks. `Edit`/`Write` count as native tools but are WRITES, the
     * ground the host concedes in auto mode; leaving them in the denominator
     * let a session with 175 shell reads and zero native reads sit at 83% Bash,
     * under the threshold. Approximate by construction — the leading binary,
     * not a parse of the command — and the report says so.
     */
    shellReads: number;
    /**
     * Bash calls that WROTE a file (#722): `> path`, `sed -i`, `tee`.
     *
     * The counterpart of `shellReads` for the lane that had no instrument.
     * `guard-destructive` rule 6 only blocks writes to MANAGED targets and the
     * read-lane ratio excludes writes on purpose, so a `sed -i` over ordinary
     * source touched no layer and entered no number — the risk could not even
     * be sized. Measuring comes before deciding a layer.
     */
    shellWrites: number;
    toolCounts: Record<string, number>;
    /**
     * The same calls, split by the permission mode in force when each ran
     * (#584). Main thread only: a subagent's transcript declares no mode.
     *
     * Load-bearing because the modes are not interchangeable — `auto` tells the
     * model to work through the shell, `plan` forbids writing — so one merged
     * histogram over a session that switched modes describes no moment of it.
     */
    toolCountsByMode: Record<string, Record<string, number>>;
    /**
     * permission mode → Bash calls the host's built-in read-only set resolved
     * without ever reaching the classifier (#730).
     *
     * Exists so the round-trip count can stop charging for commands that
     * demonstrably cost nothing: the host documents that set as running with no
     * prompt in every mode, which puts it ahead of the classifier by
     * construction, and nothing else in the report could tell those calls apart
     * from the ones that do pay.
     *
     * Split BY MODE for the same reason `toolCountsByMode` is (spec 0016 T4.1):
     * the discount has to come off the auto stretch it belongs to. Subtracting
     * exempt calls made under `plan` from the auto segment would be the same
     * misattribution #723 corrected.
     */
    classifierExemptBashByMode: Record<string, number>;
    skillsRead: string[];
    skills: SkillUse[];
    skillsDiscarded: number;
    /**
     * `assistant` records that carried an `attributionSkill` at all.
     *
     * Recorded because ZERO of them and "no skill was used" are different facts
     * and would otherwise print the same. The field is undocumented, and the
     * host's own docs say the transcript format "is internal to Claude Code and
     * changes between versions", so a release that renames or drops it would
     * silently turn every session into "skills unused" — the exact shape of
     * misreading #673 and #674 already cost. A reader that sees 0 here knows the
     * instrument was blind, not that the harness was idle.
     */
    skillAttributionRecords: number;
    mcpCalls: Record<string, Record<string, number>>;
    /**
     * MCP server → context a `SessionStart` hook injected on its behalf (#728).
     *
     * The main thread's largest READ from an MCP server is not a tool call and
     * therefore appears in no call count: the engram plugin's `SessionStart`
     * hook fetches the project's memory and prints it, which the host takes as
     * `additionalContext`. Comparing raw `mem_save` against raw `mem_search`
     * without it produced the reading this field exists to stop — "engram
     * writes four times more than it reads" — while the heaviest read of the
     * session sat outside both numbers.
     *
     * Orchestrator-only by construction: `SessionStart` does not fire for a
     * subagent, so `AgentRun` has no counterpart and an agent card that printed
     * one would be inventing it.
     *
     * A server absent from this map had no injection detected IN THE
     * TRANSCRIPT, which is the only claim the parser can make — see
     * `collectInjectedContext` for what detection rests on.
     */
    mcpInjectedContext: Record<string, InjectedContext>;
    hookEvents: HookEvent[];
    frictionEvents: number;
    toolErrors: ToolErrors;
    repeatedCommands: Record<string, number>;
    /**
     * Transcript-only measures (spec 0039 R64, R65, R71). `undefined` = the
     * report predates them; `null` = the session has no transcript (Codex), so
     * the value is UNAVAILABLE and must never be read as zero.
     */
    turns?: number | null;
    contextPeak?: number | null;
    /** `compact_boundary` records (falling back to `isCompactSummary`). */
    compactions?: number | null;
    toolResultBytes?: Record<string, number[]> | null;
    blockedCommands?: Record<string, string>;
  };
  agents: AgentRun[];
  /** Closed native Pi control IDs only; raw tool text is never retained. */
  piExtensionDenials?: Partial<Record<PiExtensionControl, number>>;
  signals: Signal[];
  /**
   * First hook execution the session log recorded, or `null` when it recorded
   * none. It is the recorder's horizon, not the session's: a harness rendered
   * or updated MID-SESSION starts recording an hour into the run, and every
   * agent that finished before this instant has hooks that ran and left no
   * trace. Without it "no hooks" and "no record" render identically, and the
   * report claims something it cannot know.
   */
  hookLogFrom: string | null;
  /**
   * When the OTel receiver started writing into THIS session's log, from the
   * `otel-start` record it appends on its first write (#0021, R4).
   *
   * Null means the third source was not there — which is not the same
   * statement as "no manual approvals happened", and the report must not
   * render them alike. Same reason `hookLogFrom` exists one line up.
   */
  otelFrom: string | null;
  /**
   * Permission decisions read from this session's `tool_decision` events.
   * All zeros when `otelFrom` is null: nobody was listening, so nothing was
   * counted — read it together with that field, never on its own.
   */
  permissions: PermissionDecisions;
  /**
   * Error categories the HOST declared, by its own `error_type` string (#698).
   *
   * NOT a replacement for `toolErrors` and deliberately not mapped onto it.
   * #686 classifies from the first line of a free-text result — real, measured,
   * and ageing every time a tool rewrites its message. This is the host's own
   * category for the same failure. Forcing one onto the other would invent the
   * equivalence that the whole point was to stop inventing, so both are
   * reported and the reader compares them.
   *
   * Empty when the session carried no third source, where `toolErrors` is still
   * the only answer there is (the R14 pattern of spec 0021).
   */
  toolErrorTypes: Record<string, number>;
  /**
   * Skills the HOST declared for this session, over all of its agents.
   *
   * Kept at session level as well as on the cards because attribution can be
   * ambiguous — two runs of the same `agentType` are one name on the event —
   * and a skill that cannot be placed on a card must still be reported. The
   * alternative is a filter that shrinks the list in silence.
   */
  hostSkills: SkillUse[];
  /**
   * Native Write/Edit requests Claude's transcript could correlate to a tool
   * result. Undefined means this source was unavailable (for example a legacy
   * serialized session); an empty array means Claude was parsed and observed
   * no native artifact writes.
   */
  observedArtifactWrites?: ObservedArtifactWrite[];
  /**
   * Which host produced the session. Absent = Claude (every log before 0039).
   * A Codex session comes from its audit log alone: hooks and verdicts are
   * real, everything the transcript would add is `null` (R71).
   */
  host?: "claude" | "codex" | "pi";
  /** Set when a whole source is missing: `"transcript"` for a Codex session. */
  unavailable?: "transcript";
  /**
   * Metadata read from a Codex rollout (spec 0041 R24), Codex sessions only.
   * Carries ids, timestamps, tool names and counts — never message text,
   * prompts, tool arguments or outputs. `unavailable` = the rollout could not
   * be found or read; the session is still reported from its audit log.
   */
  rollout?:
    | CodexRolloutFacts
    | { status: "unavailable"; reason: "missing" | "unreadable"; health?: SourceHealth };
  /** CLI mechanism verdicts recorded in the session log (R70 frame). */
  cliEvents?: CliEvent[];
  /** Unparseable or unknown lines, counted instead of thrown. */
  parseErrors: number;
  /** Total lines seen, so `parseErrors` can be read as a ratio. */
  linesRead: number;
}

/** Content-free facts extracted from a Codex rollout by the isolated adapter. */
export interface CodexRolloutFacts {
  status: "parsed";
  /** Codex CLI version recorded in the rollout's `session_meta`. */
  cliVersion: string | null;
  /** `task_started` events: one per Codex turn. */
  turns: number;
  /** Tool name → call count (`function_call` and `custom_tool_call`). */
  toolCalls: Record<string, number>;
  /** Model name → turns that ran under it (`turn_context`). */
  models: Record<string, number>;
  firstTs: string | null;
  lastTs: string | null;
  /** Lines that were not valid JSON, counted instead of thrown. */
  parseErrors: number;
  health?: SourceHealth;
  ownWindow?: { from: string; to: string };
  identity?: Omit<CodexIdentity, "checkout">;
  activityAvailability?: Record<"tools" | "turns" | "models", MetricEvidence>;
  responses?: CodexResponseFact[];
  activity?: CodexActivityFact[];
}

/** A verdict a navori CLI command recorded in the session log (R70). */
export interface CliEvent {
  tsMs: number;
  event: "cli";
  name: string;
  verdict: string;
  reason?: string;
  /** Private correlation metadata only; never authorizes a producer or reviewer. */
  agentId?: string;
  /**
   * The validated closed payload of a `review-outcome` / `receipt-outcome`
   * event (spec 0042 D5). Named apart from `outcome`, which the public
   * projection allowlists: this one is raw material for the join and is never
   * published as is.
   */
  outcomePayload?: Outcome;
}

/** How a review's evidence related to the content when `log-review` observed it. */
export type ReviewCorrelation =
  | "correlated"
  | "changed-after-review"
  | "changed-during-review"
  | "missing"
  | "invalid"
  | "unknown-algorithm"
  | "unavailable";
export type ReviewOutcomeVerdict = "approved" | "changes-requested" | "unknown";

/**
 * The closed metadata-only payload of a `review-outcome` cli event (spec 0042
 * D5, `schemaVersion` 1). `featureKey` is `sha256(repo + "\0" + feature)`: the
 * raw slug is never logged. `fp`/`alg`/`base`/`head`/`gate`/`inputs` appear only
 * when `correlation` is `correlated`; `gate` is absent when no gate is
 * configured (an unconfigured gate is not a pass). `nonce` identifies the round.
 */
export interface ReviewOutcome {
  name: "review-outcome";
  verdict: ReviewOutcomeVerdict;
  schemaVersion: 1;
  featureKey: string;
  sidecar: string;
  critical: number;
  high: number;
  medium: number;
  low: number;
  correlation: ReviewCorrelation;
  nonce?: string;
  alg?: string;
  fp?: string;
  base?: string;
  head?: string;
  gate?: string;
  inputs?: string;
  startedAtMs?: number;
  sealedAtMs?: number;
}

const OUTCOME_VERDICTS: readonly string[] = ["approved", "changes-requested", "unknown"];
const OUTCOME_CORRELATIONS: readonly string[] = [
  "correlated",
  "changed-after-review",
  "changed-during-review",
  "missing",
  "invalid",
  "unknown-algorithm",
  "unavailable",
];
const OUTCOME_HEX: Record<string, RegExp> = {
  featureKey: /^[a-f0-9]{64}$/,
  sidecar: /^[a-f0-9]{64}$/,
  fp: /^[a-f0-9]{64}$/,
  gate: /^[a-f0-9]{64}$/,
  inputs: /^[a-f0-9]{64}$/,
  base: /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/,
  head: /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/,
  nonce: /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/,
  alg: /^navori-content\/v1$/,
};
const OUTCOME_COUNTS = ["critical", "high", "medium", "low"] as const;
const OUTCOME_TIMES = ["startedAtMs", "sealedAtMs"] as const;
const OUTCOME_MAX_BYTES = 1024;

export type ReceiptOutcomeVerdict = "ok" | "findings" | "error";
export type ReceiptAction = "sign" | "check";
/** Whether the identity sandwich around a receipt command saw the same content on both sides. */
export type ReceiptIdentityState = "stable" | "unstable" | "unavailable";
export type ReceiptStaleReason = "format" | "gate" | "inputs" | "gate,inputs";

/**
 * The closed metadata-only projection of what `receipt sign|check` already
 * computed (spec 0042 D5/T9b, `schemaVersion` 1). On `error` only `action` and
 * `featureKey` survive (never the message). `alg`/`fp` appear only when
 * `identity` is `stable`; `gate` is absent when no gate is configured.
 */
export interface ReceiptOutcome {
  name: "receipt-outcome";
  verdict: ReceiptOutcomeVerdict;
  schemaVersion: 1;
  featureKey: string;
  action: ReceiptAction;
  freshness?: "fresh" | "stale";
  stale?: ReceiptStaleReason;
  consumed?: 0 | 1;
  uncovered?: number;
  drift?: number;
  base?: string;
  head?: string;
  gate?: string;
  inputs?: string;
  receipt?: string;
  identity?: ReceiptIdentityState;
  alg?: string;
  fp?: string;
}

/**
 * The closed metadata-only payload `navori plan gate` logs on an allowed
 * implementer spawn (spec 0042 D5/T10a, `schemaVersion` 1). It is a claim that
 * the gate let a dispatch through, never proof that the spawn happened: a
 * dispatch only counts once a run links to `spawn`. `spawn` is the host's
 * `tool_use_id` of the `Agent` call; no free text ever appears.
 */
export interface DispatchOutcome {
  name: "dispatch-outcome";
  verdict: "allow";
  schemaVersion: 1;
  featureKey: string;
  stage: "implement";
  spawn?: string;
}

/** Any closed outcome payload carried by a `cli` event. */
export type Outcome = ReviewOutcome | ReceiptOutcome | DispatchOutcome;
/** What a writer supplies: the event itself supplies `name` and `verdict`. */
export type OutcomePayload =
  | Omit<ReviewOutcome, "name" | "verdict">
  | Omit<ReceiptOutcome, "name" | "verdict">
  | Omit<DispatchOutcome, "name" | "verdict">;

const DISPATCH_SPAWN = /^[A-Za-z0-9_:-]{1,256}$/;

function normalizeDispatchOutcome(record: Record<string, unknown>): DispatchOutcome | null {
  const allowed = new Set(["name", "verdict", "schemaVersion", "featureKey", "stage", "spawn"]);
  if (Object.keys(record).some((key) => !allowed.has(key))) return null;
  if (record.schemaVersion !== 1 || record.verdict !== "allow" || record.stage !== "implement")
    return null;
  if (typeof record.featureKey !== "string" || !/^[a-f0-9]{64}$/.test(record.featureKey))
    return null;
  if (
    record.spawn !== undefined &&
    (typeof record.spawn !== "string" || !DISPATCH_SPAWN.test(record.spawn))
  )
    return null;
  // any justified: `record` is validated key by key above (allowed keys, schemaVersion, verdict, field types);
  // TS cannot narrow a Record<string, unknown> to DispatchOutcome.
  return Buffer.byteLength(JSON.stringify(record)) <= OUTCOME_MAX_BYTES
    ? (record as unknown as DispatchOutcome)
    : null;
}

const RECEIPT_VERDICTS: readonly string[] = ["ok", "findings", "error"];
const RECEIPT_STALE: readonly string[] = ["format", "gate", "inputs", "gate,inputs"];
const RECEIPT_IDENTITY: readonly string[] = ["stable", "unstable", "unavailable"];
const RECEIPT_HEX: Record<string, RegExp> = {
  featureKey: /^[a-f0-9]{64}$/,
  fp: /^[a-f0-9]{64}$/,
  gate: /^[a-f0-9]{64}$/,
  inputs: /^[a-f0-9]{64}$/,
  receipt: /^[a-f0-9]{64}$/,
  base: /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/,
  head: /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/,
  alg: /^navori-content\/v1$/,
};
const RECEIPT_COUNTS = ["uncovered", "drift"] as const;

function normalizeReceiptOutcome(record: Record<string, unknown>): ReceiptOutcome | null {
  const allowed = new Set<string>([
    "name",
    "verdict",
    "schemaVersion",
    "action",
    "freshness",
    "stale",
    "consumed",
    "identity",
    ...Object.keys(RECEIPT_HEX),
    ...RECEIPT_COUNTS,
  ]);
  if (Object.keys(record).some((key) => !allowed.has(key))) return null;
  if (record.schemaVersion !== 1) return null;
  if (typeof record.verdict !== "string" || !RECEIPT_VERDICTS.includes(record.verdict)) return null;
  if (record.action !== "sign" && record.action !== "check") return null;
  if (
    record.freshness !== undefined &&
    record.freshness !== "fresh" &&
    record.freshness !== "stale"
  )
    return null;
  if (
    record.stale !== undefined &&
    (typeof record.stale !== "string" || !RECEIPT_STALE.includes(record.stale))
  )
    return null;
  if (record.consumed !== undefined && record.consumed !== 0 && record.consumed !== 1) return null;
  if (
    record.identity !== undefined &&
    (typeof record.identity !== "string" || !RECEIPT_IDENTITY.includes(record.identity))
  )
    return null;
  for (const [key, pattern] of Object.entries(RECEIPT_HEX)) {
    const field = record[key];
    if (field === undefined) {
      if (key === "featureKey") return null;
      continue;
    }
    if (typeof field !== "string" || !pattern.test(field)) return null;
  }
  for (const key of RECEIPT_COUNTS) {
    const field = record[key];
    if (field === undefined) continue;
    if (typeof field !== "number" || !Number.isSafeInteger(field) || field < 0 || field > 100_000)
      return null;
  }
  // `fp`/`alg` are only meaningful (and only emitted) for a stable identity.
  if ((record.fp !== undefined || record.alg !== undefined) && record.identity !== "stable")
    return null;
  // any justified: `record` is validated key by key above (allowed keys, schemaVersion, verdict, field types);
  // TS cannot narrow a Record<string, unknown> to ReceiptOutcome.
  return Buffer.byteLength(JSON.stringify(record)) <= OUTCOME_MAX_BYTES
    ? (record as unknown as ReceiptOutcome)
    : null;
}

/**
 * The single closed normalizer of an outcome payload (`review-outcome`,
 * `receipt-outcome` or `dispatch-outcome`): unknown keys, bad hex, an unknown enum, a non-integer
 * count or a record over 1,024 B yield `null`. Shared by every writer and by
 * the reader so the contract cannot drift.
 */
export function normalizeOutcome(value: unknown): Outcome | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value as Record<string, unknown>;
  if (record.name === "receipt-outcome") return normalizeReceiptOutcome(record);
  if (record.name === "dispatch-outcome") return normalizeDispatchOutcome(record);
  return normalizeReviewOutcome(record);
}

function normalizeReviewOutcome(record: Record<string, unknown>): ReviewOutcome | null {
  const allowed = new Set<string>([
    "name",
    "verdict",
    "schemaVersion",
    "correlation",
    ...Object.keys(OUTCOME_HEX),
    ...OUTCOME_COUNTS,
    ...OUTCOME_TIMES,
  ]);
  if (Object.keys(record).some((key) => !allowed.has(key))) return null;
  if (record.name !== "review-outcome" || record.schemaVersion !== 1) return null;
  if (typeof record.verdict !== "string" || !OUTCOME_VERDICTS.includes(record.verdict)) return null;
  if (typeof record.correlation !== "string" || !OUTCOME_CORRELATIONS.includes(record.correlation))
    return null;
  for (const [key, pattern] of Object.entries(OUTCOME_HEX)) {
    const field = record[key];
    if (field === undefined) {
      if (key === "featureKey" || key === "sidecar") return null;
      continue;
    }
    if (typeof field !== "string" || !pattern.test(field)) return null;
  }
  for (const key of [...OUTCOME_COUNTS, ...OUTCOME_TIMES]) {
    const field = record[key];
    if (field === undefined) {
      if ((OUTCOME_COUNTS as readonly string[]).includes(key)) return null;
      continue;
    }
    if (typeof field !== "number" || !Number.isSafeInteger(field) || field < 0) return null;
    if ((OUTCOME_COUNTS as readonly string[]).includes(key) && field > 10_000) return null;
  }
  // any justified: `record` is validated key by key above (allowed keys, schemaVersion, verdict, field types);
  // TS cannot narrow a Record<string, unknown> to ReviewOutcome.
  return Buffer.byteLength(JSON.stringify(record)) <= OUTCOME_MAX_BYTES
    ? (record as unknown as ReviewOutcome)
    : null;
}

/**
 * What the hook recorder observed, when it did not observe the whole session.
 *
 * The recorder is inlined into the managed hooks, so it exists only from the
 * moment the harness carrying it is on disk: render or update the harness
 * mid-run and every hook that fired earlier is missing, not zero. That makes
 * every count drawn from the log a PARTIAL count, and a partial count printed
 * without saying so reads as a total (#559).
 *
 * Null when there is nothing to declare: no recorded hook at all, unusable
 * timestamps, or a recorder that was already running when the session started.
 */
export interface RecorderWindow {
  /** ISO instant of the first recorded hook — the recorder's horizon. */
  from: string;
  /** Minutes of the session that ran before it. */
  blindMinutes: number;
  /** Share of the session's wall clock the recorder did observe, 0-100. */
  coveredPercent: number;
}

export function recorderWindow(session: SessionAudit): RecorderWindow | null {
  if (!session.hookLogFrom) return null;
  const from = Date.parse(session.hookLogFrom);
  const started = Date.parse(session.startedAt);
  if (!Number.isFinite(from) || !Number.isFinite(started) || from <= started) return null;

  const blindMs = from - started;
  const total = session.wallClockMs;
  // A blind stretch longer than the session itself is broken input, never
  // negative coverage: clamp instead of printing a number that cannot be true.
  const covered = total > 0 ? Math.round(((total - blindMs) / total) * 100) : 0;
  return {
    from: session.hookLogFrom,
    blindMinutes: Math.round(blindMs / 60000),
    coveredPercent: Math.max(0, Math.min(100, covered)),
  };
}

/**
 * The three PreToolUse(Bash) hooks that comprise "the gate" for lifecycle
 * correlation (R53, R54 of spec 0026) — the ones that do multi-second work
 * and are therefore the ones a host timeout can reach. Shared with
 * `signals.ts`'s `abandonedQualityGates` (#776, #797), which already treats
 * them as one unit; kept here so both detectors read the same definition.
 */
export const GATE_HOOK_NAMES = new Set(["quality-gate-pre-commit", "check-jscpd", "check-semgrep"]);

/**
 * `name`+`toolUseId`: the three gates fire on the SAME Bash call and share its
 * `tool_use_id`, so keying on the id alone would let one gate's `allow` cover
 * for another gate that never finished (#797's `gateKey`).
 *
 * Empty suffix when the event predates `tool_use_id` (#776) or the hook never
 * propagated it — every such event of one hook name collides into the SAME
 * key on purpose, so a caller can tell "no id was ever recorded here" from "these
 * two really share one", by checking `toolUseId` on the source events rather
 * than trusting the string alone.
 */
export function gateHandle(event: Pick<HookEvent, "name" | "toolUseId">): string {
  // `\u0000` as the escape, never a raw NUL: the repo keeps its sources
  // grep-able and diff-able (`no-nul-bytes.test.ts`).
  return `${event.name}\u0000${event.toolUseId ?? ""}`;
}

/**
 * How a correlated gate execution resolved (R54):
 *  - `completed`  — exactly one terminal (`allow`/`block`) event for its handle.
 *  - `timeout`    — a `gate-started`/`gate-killed` with no terminal event, in a
 *                   sealed session (an open gate mid-session is not yet a fact).
 *  - `duplicate`  — more than one terminal event shares a real handle.
 *  - `unknown`    — the event(s) carry no `toolUseId`, so no real handle exists
 *                   to correlate ownership or detect duplicates against.
 *  - `deferred`   — the handle's only events are `skip` with reason `native-hook`
 *                   (spec 0045 D5): the gate belongs to the native git hook, so
 *                   this commit says nothing about whether it passed.
 */
export type GateOutcome = "completed" | "timeout" | "duplicate" | "unknown" | "deferred";

/**
 * One correlated gate execution: a `GATE_HOOK_NAMES` invocation joined to the
 * run whose OWN `hookEvents` carried it — ownership the parser already
 * resolved (`ownerOf` in `parse.ts`) from the hook's stated `agentId`, never
 * re-derived here from a time-window guess (R53's "single owner, stable
 * handle" contract, read back after the fact).
 *
 * Built only from hook events and each run's identity: no command text, no
 * diff content, no PII.
 */
export interface GateExecution {
  handle: string;
  /** `AgentRun.agentId` of the run whose `hookEvents` carried this execution.
   *  Null for the orchestrator (which has no agentId), for a handle whose
   *  events span more than one owner (ambiguous — never guessed), and for
   *  `unknown` executions. */
  ownerAgentId: string | null;
  /** `"orchestrator"` or an `AgentRun.agentType`, mirroring `ownerAgentId`. */
  ownerAgentType: string | null;
  startedAt: string | null;
  endedAt: string | null;
  /** The terminal hook's own measured `ms` — never a `ts` subtraction, for the
   *  same reason `HookEvent.ms` documents. Null when there is no terminal
   *  event to read it from (`timeout`, `unknown`, or an ambiguous `duplicate`). */
  durationMs: number | null;
  outcome: GateOutcome;
  /** A `gate-started` event was seen: the gate really ran (spec 0042 T10b). */
  ran: boolean;
  /** The terminal verdict, when exactly one terminal event exists. */
  terminal?: "allow" | "block";
  /** Every event of the handle carried the owner's own `agentId` (no time-window guess). */
  ownerExact: boolean;
}

/**
 * Correlates one session's `GATE_HOOK_NAMES` events into per-invocation
 * executions (R54).
 *
 * Gated on `session.sealed`, like `abandonedQualityGates`: an open gate in a
 * still-running session is not yet a timeout, just unfinished.
 *
 * `unknown` executions are reported explicitly rather than silently skipped —
 * the gap `abandonedQualityGates` leaves on purpose, scoped to timeouts only
 * (its own test pins that a `toolUseId`-less event produces no finding there).
 * This function is the one place that keeps the count instead of losing it.
 */
export function correlateGateExecutions(
  session: Pick<SessionAudit, "sealed" | "orchestrator" | "agents">,
): GateExecution[] {
  if (!session.sealed) return [];

  const owners: Array<{ ownerKey: string; agentType: string; events: HookEvent[] }> = [
    {
      ownerKey: "orchestrator",
      agentType: "orchestrator",
      events: session.orchestrator.hookEvents,
    },
    ...session.agents.map((a) => ({
      ownerKey: a.agentId,
      agentType: a.agentType,
      events: a.hookEvents,
    })),
  ];

  const byHandle = new Map<string, { events: HookEvent[]; owners: Set<string> }>();
  for (const owner of owners) {
    for (const event of owner.events) {
      if (!GATE_HOOK_NAMES.has(event.name)) continue;
      const handle = gateHandle(event);
      const bucket = byHandle.get(handle) ?? { events: [], owners: new Set<string>() };
      bucket.events.push(event);
      bucket.owners.add(owner.ownerKey);
      byHandle.set(handle, bucket);
    }
  }

  const out: GateExecution[] = [];
  for (const [handle, bucket] of byHandle) {
    const hasRealId = bucket.events.some((e) => e.toolUseId !== undefined);

    const singleOwnerKey = bucket.owners.size === 1 ? [...bucket.owners][0]! : null;
    // Exact ownership: the payload itself named the owner on every event, so the
    // time-window fallback of `ownerOf` did not place any of them.
    const ownerExact =
      singleOwnerKey !== null && bucket.events.every((e) => e.agentId === singleOwnerKey);
    const ownerAgentId =
      singleOwnerKey === null || singleOwnerKey === "orchestrator" ? null : singleOwnerKey;
    const ownerAgentType =
      singleOwnerKey === null
        ? null
        : (owners.find((o) => o.ownerKey === singleOwnerKey)?.agentType ?? null);

    // Spec 0045 D5: a commit whose gate was left to the native hook is not an
    // unknown handle and not a run: it is deferred, owner kept when exact.
    if (bucket.events.every((e) => e.verdict === "skip" && e.reason === "native-hook")) {
      out.push({
        handle,
        ownerAgentId,
        ownerAgentType,
        startedAt: bucket.events[0]!.ts,
        endedAt: bucket.events[0]!.ts,
        durationMs: null,
        outcome: "deferred",
        ran: false,
        ownerExact,
      });
      continue;
    }

    if (!hasRealId) {
      out.push({
        handle,
        ownerAgentId: null,
        ownerAgentType: null,
        startedAt: null,
        endedAt: null,
        durationMs: null,
        outcome: "unknown",
        ran: false,
        ownerExact: false,
      });
      continue;
    }

    const started = bucket.events.find((e) => e.verdict === "gate-started");
    const terminal = bucket.events.filter((e) => e.verdict === "allow" || e.verdict === "block");
    const killed = bucket.events.some((e) => e.verdict === "gate-killed");

    if (terminal.length > 1) {
      out.push({
        handle,
        ownerAgentId,
        ownerAgentType,
        startedAt: started?.ts ?? null,
        endedAt: terminal[terminal.length - 1]!.ts,
        durationMs: null,
        outcome: "duplicate",
        ran: started !== undefined,
        ownerExact,
      });
      continue;
    }

    const one = terminal[0];
    if (one) {
      out.push({
        handle,
        ownerAgentId,
        ownerAgentType,
        startedAt: started?.ts ?? one.ts,
        endedAt: one.ts,
        durationMs: one.ms,
        outcome: "completed",
        ran: started !== undefined,
        terminal: one.verdict === "block" ? "block" : "allow",
        ownerExact,
      });
      continue;
    }

    if (started || killed) {
      out.push({
        handle,
        ownerAgentId,
        ownerAgentType,
        startedAt: started?.ts ?? null,
        endedAt: null,
        durationMs: null,
        outcome: "timeout",
        ran: started !== undefined,
        ownerExact,
      });
    }
  }
  return out;
}

export type Severity = "info" | "warn" | "high";

export interface Signal {
  kind: string;
  severity: Severity;
  /** One line, already in the report's language. */
  summary: string;
  /** Where it was observed — session, agent ids, timestamps, counts. */
  evidence: string;
  /** Tokens attributable to this finding, when it is quantifiable. */
  tokens?: number;
}

/** Aggregate across the audited range. */
/**
 * What one skill did across the audited range.
 *
 * The three counters answer three different questions and are deliberately not
 * added up:
 *   - `invoked`   — somebody asked for it (the `Skill` tool, or the host said so)
 *   - `inherited` — a subagent worked under it without asking (attributed span)
 *   - `browsed`   — its file was opened and nothing else. Not use; the shelf.
 *
 * A skill can land in more than one column across sessions, which is why they
 * are counts rather than a single classification.
 */
export interface SkillTally {
  slug: string;
  /** Sessions where it was invoked outright. */
  invoked: number;
  /** Sessions where a run worked under it through an attributed span. */
  inherited: number;
  /** Sessions where only its file was opened. */
  browsed: number;
  /** `assistant` records the host attributed to it, summed over the range. */
  records: number;
  /** Output tokens produced under it — what the skill actually cost. */
  outputTokens: number;
}

/** Review-round counts of one episode; non-correlated rounds are tallied by reason. */
export interface EpisodeReviews {
  rounds: number;
  approved: number;
  correlated: number;
  uncorrelatedByReason: Record<string, number>;
}
/** Receipt-observation counts of one episode. */
export interface EpisodeReceipts {
  observations: number;
  ok: number;
  fresh: number;
  stale: number;
  findings: number;
  error: number;
  unstable: number;
}
/** One attempt at a feature: opened by the first event, closed by local technical acceptance. */
export interface OutcomeEpisode {
  /** `ambiguous`: events without a diff identity arrived after acceptance. */
  boundary: "known" | "ambiguous";
  /** The first event is not provably the first review of the episode. */
  leftCensored: boolean;
  reviews: EpisodeReviews;
  receipts: EpisodeReceipts;
  accepted: boolean;
  acceptedAtMs?: number;
  provenance: { sessions: number; hosts: number; events: number; duplicates: number };
  /** Spec 0042 T10b: implementer-only consumption, rounds, first approval, gate attempts. */
  efficiency?: EpisodeEfficiency;
  /** Spec 0042 T10b: time to acceptance, active time, idle between turns, unclassified rest. */
  lifecycle?: EpisodeLifecycle;
}

/** State of a task metric; `null` values never mean zero. */
export type TaskMetricState = "observed" | "partial" | "unavailable";
/** Aggregate of one per-task figure: nearest-rank p50/p90 over `n` of `eligible` tasks. */
export interface TaskMetric {
  p50: number | null;
  p90: number | null;
  /** Tasks whose value entered p50/p90. */
  n: number;
  /** Tasks the metric applies to (accepted, or all for `tokensAllTasks`). */
  eligible: number;
  /** Open tasks left out of an accepted-only metric: censored, never fast. */
  censored: number;
  state: TaskMetricState;
  /** Most frequent exclusion reason when not fully observed. */
  reason: string | null;
}
/** One value with its own evidence; `value: null` is unknown, never zero. */
export interface TaskValue {
  value: number | null;
  state: TaskMetricState;
  reason: string | null;
}
/** Token components of attributed implementer runs; `null` = not measurable. */
export type TokenComponents = Record<keyof TokenTotals, number | null>;
/** Gate attempts of the attributed runs, from verifiable `gate-started` + terminal block only. */
export interface EpisodeGate {
  /** Executions that ran and ended with one terminal verdict, owner confirmed. */
  executions: number;
  failures: number;
  /** A `block` without `gate-started`: the gate could not run, not a failed gate. */
  notRun: number;
  /** Timeout, duplicate, unknown handle or an owner not named by the payload. */
  unverifiable: number;
  /** Commits whose gate was left to the native git hook (`skip` + `native-hook`): not observed. */
  deferred: number;
}
export interface EpisodeEfficiency {
  /** Tokens cover implementer dispatch runs only; reviewer and orchestrator are not attributed. */
  tokenScope: "implementer-dispatch";
  tokens: TokenComponents;
  tokensReason: string | null;
  attributedRuns: number;
  /** Review rounds up to acceptance (all rounds while open). */
  rounds: number;
  firstApproval: boolean | null;
  firstApprovalReason: string | null;
  gate: EpisodeGate | null;
  gateReason: string | null;
}
export interface EpisodeLifecycle {
  start: "dispatch" | "review-begin" | null;
  /** Open, left-censored or ambiguous: no elapsed time is claimed. */
  censored: boolean;
  /** From the first confirmed dispatch to acceptance. */
  elapsedMs: number | null;
  /** From the first review begin to acceptance. */
  reviewElapsedMs: number | null;
  active: TaskValue;
  /** Claude-only gap between a turn and the next typed prompt; not attributable in shared sessions. */
  idleBetweenTurns: TaskValue;
  idleHost: "claude" | "codex" | "mixed";
  unclassified: TaskValue;
  /** The unclassified rest still contains waits that no source identified. */
  includesUnidentifiedWaits: boolean;
}
/** Range summary of R17 (efficiency) and R18 (lifecycle). No composite score, no cross-range comparison. */
export interface OutcomeSummary {
  r17: {
    tokenScope: "implementer-dispatch";
    /** Episodes with a confirmed dispatch over all episodes; the rest is `no-dispatch-event`. */
    tokenCoverage: { episodes: number; withDispatch: number; withoutDispatch: number };
    tokensPerAcceptedTask: Record<keyof TokenTotals, TaskMetric>;
    tokensAllTasks: Record<keyof TokenTotals, TaskMetric>;
    reviewRoundsToAcceptance: TaskMetric;
    /** Lower bound, not a rate: `undetermined` episodes may hide either answer. */
    firstApproval: {
      yes: number;
      no: number;
      undetermined: number;
      eligible: number;
      state: TaskMetricState;
      reason: string | null;
    };
    /**
     * Failed attempts (a red-green loop counts each red), not failed tasks, over every
     * episode with a verifiable gate (open ones included); `eligible` is all episodes.
     */
    gate: EpisodeGate & {
      episodes: number;
      eligible: number;
      withoutGateExecution: number;
      /** The same figures restricted to accepted episodes. */
      acceptedOnly: { executions: number; failures: number; episodes: number; eligible: number };
      state: TaskMetricState;
      reason: string | null;
    };
  };
  r18: {
    timeToAcceptance: TaskMetric;
    reviewToAcceptance: TaskMetric;
    activeTime: TaskMetric;
    idleBetweenTurns: Record<"claude" | "codex" | "mixed", TaskMetric>;
    unclassified: TaskMetric;
    /** Longest review begin-to-seal span counted as active; longer is `partial`. */
    reviewSpanCapMs: number;
  };
  unattributed: {
    /** Per component, `attributed + tokens` is the measured total; unsummed episodes stay in `tokens`. */
    tokens: TokenComponents;
    /** Tokens of episodes whose sum is reported (every run observed), per component. */
    attributedTokens: TokenComponents;
    runs: { attributed: number; unattributed: number };
    ambiguousSpawns: number;
    gateExecutions: number;
  };
}
/**
 * How `dispatch-outcome` events relate to the runs and rounds seen (spec 0042
 * T10a). A dispatch is only `confirmed` when a Claude run links to its spawn;
 * `unconfirmed` ones (denied elsewhere, retried, no spawn id) and `unlinkable`
 * ones (a host with no spawn-to-run link) never start or bound anything.
 */
export interface DispatchSummary {
  events: number;
  confirmed: number;
  unconfirmed: number;
  unlinkable: number;
  /** Claude runs deeper than the main thread: their spawn call is not in the parent transcript. */
  nestedUnlinked: number;
  /** Features with a dispatch and no review or receipt event. */
  dispatchWithoutRounds: number;
  /** Features with review or receipt events and no dispatch. */
  roundsWithoutDispatch: number;
}
/** Join of review and receipt outcome events per feature (spec 0042 T9b). */
export interface AuditOutcomes {
  schemaVersion: 1;
  tasks: Array<{ feature: string; episodes: OutcomeEpisode[] }>;
  totals: { tasks: number; accepted: number; open: number; ambiguous: number };
  dispatch?: DispatchSummary;
  /** Spec 0042 T10b; absent when no episode exists. */
  summary?: OutcomeSummary;
}

/** One observed cause of friction, errors, repetition, review rework or hook toll (spec 0042 R20). */
export interface Recommendation {
  /** The denominator the cause is ranked against; causes only rank inside their own group. */
  group: "per-tool-call" | "per-bash-call" | "tokens" | "blocking-ms";
  cause: "tool-errors" | "friction" | "repeated-commands" | "review-cycles" | "hook-toll";
  /** `fact` = observed above the range-level floor; `lead` = unranked hint. Neither claims a cause. */
  status: "fact" | "lead";
  /** 1-based inside the group, facts only. */
  rank: number | null;
  impact: {
    unit: "ratio" | "tokens" | "ms";
    value: number | null;
    /** Denominator or sample behind the value. */
    n: number;
    state: "observed" | "partial" | "unavailable";
  };
  scope: { sessions: number; eligibleSessions: number };
  evidence: { metrics: string[]; signals: string[] };
  /** Unproven readings and the probe that would test each; never mixed into the facts. */
  hypotheses: Array<{ id: string; nextProbe: string | null }>;
}

/** Outcome of a per-metric snapshot comparison. None of them means "improved". */
export type ComparisonOutcome = "matched" | "descriptive" | "inconclusive" | "notControlled";
export type ComparisonDimension = "repo" | "scope" | "host" | "regime" | "model" | "work";
export type ComparisonReason =
  | "legacy-snapshot"
  | "diagnostic-metric"
  | "extensive-count"
  | "window-unknown"
  | "overlapping-window"
  | "confounded"
  | `${"cohort-unknown" | "cohort-mixed" | "cohort-mismatch"}:${ComparisonDimension}`
  | "side-unavailable"
  | "partial-coverage"
  | "below-floor"
  | "no-preregistered-floor"
  | "audit-mode-uncontrolled"
  | "miner-differs";
export interface ComparisonRow {
  key: string;
  base: number | null;
  current: number | null;
  /** Only for intensive statistics (p50/p90/pct/per-call); never for counts. */
  delta: number | null;
  relativeChange: number | null;
  outcome: ComparisonOutcome;
  reasons: ComparisonReason[];
  contrast: "regime" | "model" | null;
  n: { base: number | null; current: number | null };
  /** Present only for a pre-registered metric that cleared the preflight. */
  criterion?: {
    source: "spec-0039/R43";
    threshold: number;
    minN: number;
    observedChange: number | null;
    state: "threshold-met-unverified" | "threshold-not-met";
    noiseBand: "unmeasured";
    uncontrolled: string[];
  };
}
export interface ComparisonSide {
  format: 1 | 2;
  scope: "repo" | "all" | "unknown";
  range: { from: string; to: string };
  sessions: number | null;
}
/** Per-metric snapshot comparison (spec 0042 R19). Preflight, not causality. */
export interface SnapshotComparison {
  base: ComparisonSide;
  current: ComparisonSide;
  rows: ComparisonRow[];
  totals: Record<ComparisonOutcome, number>;
}

export interface AuditReport {
  /** Bumped to 2 by spec 0013: reports now carry per-agent cards (skills with
   *  provenance, MCP by server, recorded hook executions). Bumped to 3 when
   *  sessions gained `navori` — the versions in force WHEN THE SESSION RAN, as
   *  opposed to `generatedBy`, which describes this file. Bumped to 4 with
   *  `generatedAt`, the orchestrator's `models`, and each session's `sealed` /
   *  `navoriAtStop`. Bumped to 5 with each session's `endReason` and
   *  `prompts.queuedSystem` — the same family of field as the bump to 4, and
   *  published by `renderJson`, which serializes whole sessions.
   *  Bumped to 6 with `orphanSessions` (#675): logs that were marked and whose
   *  transcript no longer resolves. They were already printed to the human and
   *  invisible to `--json`, which is the half a CI or an agent reads.
   *  Bumped to 7 with `orchestrator.mcpInjectedContext` (#728): the context an
   *  MCP server's `SessionStart` hook pushed in without a tool call, which is
   *  a READ the call counts could never show.
   *  Bumped to 8 with `rangeSignals` (#778): findings about the RANGE rather
   *  than about one session. They are a separate field and not appended to
   *  `signals` because their scope is different — the first one qualifies every
   *  aggregate in the report, and a consumer has to be able to tell "this
   *  session did X" from "these totals mix harness versions".
   *  Bumped to 9 with `observedArtifactWrites`, a safe native Write/Edit
   *  observation that distinguishes an unavailable source from zero writes.
   *  Bumped to 10 with `rangeMetrics` (spec 0039 D10): every range aggregate
   *  published flat and computed once, plus `byAgentType[*].sessions` and the
   *  `main-thread` row. v9 reports keep parsing: nothing was removed. The same
   *  version also carries the optional `repos` rows of an `--all-repos` report
   *  (R61): absent from a single-repo report, so a reader needs no new version.
   *  A reader can tell the shapes apart by this number alone. */
  schemaVersion: 10 | 11;
  /** Schema 11 measurements are nullable at the JSON projection boundary. */
  availability?: Record<string, MetricPopulation>;
  availabilityByAgentType?: Record<string, Record<string, MetricPopulation>>;
  coverage?: import("./discovery.ts").RepoCoverage[];
  generatedBy: string;
  /**
   * When this report was built, ISO-8601.
   *
   * `generatedBy` said which navori wrote the file and never when. The gap
   * matters for an unsealed session: comparing this against its `endedAt` is
   * what separates "the run is still going, these figures will move" from "it
   * ended days ago and nobody sealed the log" — two states that render
   * identically without a clock.
   */
  generatedAt: string;
  repo: string;
  range: { from: string; to: string };
  ccVersions: string[];
  sessions: SessionAudit[];
  totals: {
    sessions: number;
    agents: number;
    tokens: TokenTotals;
    startupTokens: number;
    /** One row per agent type plus `main-thread`. `count` is launches; `sessions`
     *  is the distinct sessions that launched one (R48). */
    byAgentType: Record<
      string,
      { count: number; sessions: number; tokens: TokenTotals; webFetch: number; webSearch: number }
    >;
    byModel: Record<string, number>;
    /** Sum of every subagent's own duration. */
    agentDurationMs: number;
    /** Wall-clock the subagents actually occupied, merging overlapping windows:
     *  five agents of 20 minutes running in parallel cost 30 minutes of clock,
     *  not 100. Reporting only the sum reads as time nobody spent. */
    agentWallClockMs: number;
    /**
     * Skill use across EVERY session in the range, by slug (#725, A5).
     *
     * The question "are the skills being used" is asked of a park and the
     * pipeline only ever answered it per session — so it was answered by hand,
     * once, and the number that came out ("8 of 12 never invoked in 48h") set a
     * moratorium. This is that number, computed instead of assembled.
     *
     * Three counts, never summed into one: they are different evidence and a
     * total would hide which. See `SkillTally`.
     */
    skills: SkillTally[];
  };
  signals: Signal[];
  /**
   * Findings about the RANGE, not about any single session (#778).
   *
   * They are printed before every figure they qualify, which is the whole point:
   * "these sessions ran under a harness this repo no longer has" is not a note
   * on one session, it is a caveat on every total below it — and a report that
   * states it afterwards has already been read.
   */
  rangeSignals: Signal[];
  /**
   * Marked sessions whose transcript could not be located, by short id.
   *
   * Not an error and not empty-by-default noise: a log with no transcript is
   * either a typo'd `--start` (the defect in #675, where a one-letter id made a
   * repo count as audited on two lines of nothing) or a transcript that was
   * pruned. Either way it produces no report, so a reader counting audited
   * sessions has to be able to subtract them.
   */
  orphanSessions: string[];
  /**
   * Every range aggregate, flat and computed once in `buildReport` (spec 0039
   * D10): `hooks.perBashCall`, `agent.implementer.turns.p90`,
   * `tool.codegraph_explore.resultBytes.p50`. `null` means UNAVAILABLE (no
   * transcript contributed), never zero. Free text (blocked commands) never
   * lands here.
   */
  rangeMetrics: Record<string, number | null>;
  /**
   * Review/receipt outcome join (spec 0042 T9b). Additive and optional inside
   * schema 11; absent when no session logged an outcome event.
   */
  outcomes?: AuditOutcomes;
  /** Ranked observed causes (spec 0042 R20); `[]` = computed, nothing to rank. */
  recommendations?: Recommendation[];
  /** Attached by `--json --compare` only; never persisted in the range's files. */
  comparison?: SnapshotComparison;
  /**
   * One row per audited repo, present only in an `--all-repos` report (R61):
   * sessions with an audit log in the period against the host's sessions for
   * that project, worktrees included (R62). Repo names live HERE and never in
   * `rangeMetrics`, which is what a snapshot is made of.
   */
  repos?: RepoRow[];
}

/** A repo's row in an `--all-repos` report. */
export interface RepoRow {
  repo: string;
  /** Sessions with an audit log in the period. */
  audited: number | null;
  /** Host sessions in the period; null when no project root is known. */
  host: number | null;
}
