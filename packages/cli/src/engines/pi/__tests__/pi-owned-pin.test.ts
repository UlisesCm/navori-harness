import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import { minimalConfig, renderHarness } from "../../../__tests__/helpers/rust-render.ts";
import {
  ownsPiManifest,
  serializePiAgent,
  serializePiManifest,
  serializePiOrchestrator,
  serializePiSource,
} from "./helpers/pi-owned.ts";

// `helpers/pi-owned.ts` re-implements the ownership serializers so suites can craft synthetic
// Pi files. This pin renders a real tree with navori-rust and requires the helper to reproduce
// its bytes, so a format change in the Rust writer fails here instead of silently drifting.

const rendered = renderHarness(
  minimalConfig({
    engines: ["pi"],
    harness: { planTiers: true, masterPlan: true, scribeOwnsMarkdown: true, sessionState: false },
  }),
);

const sha256 = (text: string): string => createHash("sha256").update(text).digest("hex");

describe("helpers/pi-owned.ts follows what navori-rust renders", () => {
  it("re-serializes the rendered manifest byte for byte and recognizes it", () => {
    const text = rendered.read(".pi/navori.json");
    const { _navori, ...payload } = JSON.parse(text) as Record<string, unknown>;
    expect(_navori).toMatchObject({ id: "pi-runtime" });
    expect(serializePiManifest(payload)).toBe(text);
    expect(ownsPiManifest(text)).toBe(true);
    expect(ownsPiManifest(text.replace('"timeoutMs": ', '"timeoutMs": 1'))).toBe(false);
    expect(ownsPiManifest(text.replace('"planTiers": true', '"planTiers": false'))).toBe(false);
    expect(ownsPiManifest("{}")).toBe(false);
  });

  it("re-serializes a rendered agent byte for byte", () => {
    const text = rendered.read(".pi/agents/implementer.md");
    const lines = text.split("\n");
    expect(lines[0]).toBe("---");
    const separator = text.indexOf("\n---\n", 4);
    const fields = new Map(
      text
        .slice(text.indexOf("\nname:") + 1, separator)
        .split("\n")
        .map((line) => [line.slice(0, line.indexOf(":")), line.slice(line.indexOf(":") + 2)]),
    );
    const model = fields.get("model");
    const agent = serializePiAgent({
      name: JSON.parse(fields.get("name") ?? "null") as string,
      description: JSON.parse(fields.get("description") ?? "null") as string,
      ...(model === undefined ? {} : { model: JSON.parse(model) as string }),
      tools: JSON.parse(fields.get("tools") ?? "null") as string[],
      instructions: text.slice(separator + "\n---\n".length),
    });
    expect(agent).toBe(text);
  });

  it("re-serializes the rendered orchestrator doctrine and extension headers", () => {
    const orchestrator = rendered.read(".pi/navori/orchestrator.md");
    const header =
      /^(<!-- navori:managed-file id="pi-orchestrator" hash="[a-f0-9]{64}" -->\n)/.exec(
        orchestrator,
      );
    expect(header).not.toBeNull();
    expect(serializePiOrchestrator(orchestrator.slice(header?.[1]?.length ?? 0))).toBe(
      orchestrator,
    );

    const extension = rendered.read(".pi/extensions/navori.ts");
    const marker = /^\/\/ navori:managed-file id="pi-extension" hash="([a-f0-9]{64})"\n/.exec(
      extension,
    );
    expect(marker?.[1]).toBe(sha256(extension.slice(marker?.[0].length ?? 0)));
    expect(serializePiSource(extension.slice(marker?.[0].length ?? 0))).toBe(extension);
  });
});
