import { createHash } from "node:crypto";

// Test-side writers for the ownership headers navori-rust puts on Pi files. A suite uses them to
// craft a file the renderer must treat as its own. `pi-owned-pin.test.ts` pins them to a real
// Rust render, so a format change there fails the pin instead of drifting silently.

const sha256 = (text: string): string => createHash("sha256").update(text).digest("hex");

/** Body with the trailing newline the writer always ends a managed file with. */
const terminated = (text: string): string => `${text.trim()}\n`;

/**
 * An extension file: `// navori:managed-file` header over the digest of the body.
 *
 * @param source The TypeScript body.
 * @returns The file text.
 */
export function serializePiSource(source: string): string {
  const body = terminated(source);
  return `// navori:managed-file id="pi-extension" hash="${sha256(body)}"\n${body}`;
}

/**
 * The parent-only orchestrator doctrine file.
 *
 * @param doctrine The Markdown body.
 * @returns The file text.
 */
export function serializePiOrchestrator(doctrine: string): string {
  const body = terminated(doctrine);
  return `<!-- navori:managed-file id="pi-orchestrator" hash="${sha256(body)}" -->\n${body}`;
}

/** The fields of an agent file, in the order the writer emits them. */
export interface PiAgentFile {
  name: string;
  description: string;
  model?: string;
  tools: readonly string[];
  instructions: string;
}

/**
 * An agent file: JSON-quoted front matter fields, `---`, instructions, under a YAML-comment
 * ownership marker.
 *
 * @param agent The agent fields.
 * @returns The file text.
 */
export function serializePiAgent(agent: PiAgentFile): string {
  const front = Object.entries({ ...agent, instructions: undefined })
    .filter(([, value]) => value !== undefined && value !== "")
    .map(([key, value]) => `${key}: ${JSON.stringify(value)}`);
  const body = `${front.join("\n")}\n---\n${agent.instructions.trim()}\n`;
  return `---\n# navori:managed-file id="pi-agent-${agent.name}" hash="${sha256(body)}"\n${body}`;
}

/**
 * The Pi manifest: the payload (keys in the writer's canonical order, lists already sorted) under
 * an owner id and the digest of its compact JSON.
 *
 * @param payload The manifest fields without `_navori`.
 * @returns The `.pi/navori.json` text.
 */
export function serializePiManifest(payload: Record<string, unknown>): string {
  const meta = { id: "pi-runtime", hash: sha256(JSON.stringify(payload)) };
  return `${JSON.stringify({ _navori: meta, ...payload }, null, 2)}\n`;
}

/**
 * Whether `content` is a manifest the product would keep as its own: the Pi owner id, a digest
 * that matches the payload, and the exact bytes the writer would emit for it. Shape strictness is
 * the Rust reader's and is covered by its cargo tests.
 *
 * @param content The `.pi/navori.json` text.
 * @returns True when `content` round-trips through {@link serializePiManifest}.
 */
export function ownsPiManifest(content: string): boolean {
  try {
    const { _navori: meta, ...payload } = JSON.parse(content) as Record<string, unknown>;
    return (
      (meta as { id?: unknown } | null)?.id === "pi-runtime" &&
      serializePiManifest(payload) === content
    );
  } catch {
    return false;
  }
}
