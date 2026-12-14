import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { minimalConfig, renderFresh } from "../../../__tests__/helpers/rust-render.ts";
import { PI_EXTENSION_PATH } from "./helpers/pi-extension.ts";
import { load } from "./fixtures/load-extension.ts";

/** The control and reason prefix the rendered extension declares for a denial key. */
interface Denial {
  control: string;
  prefix: string;
}

/** The `PI_EXTENSION_DENIALS` table of the extension navori-rust renders, by key. */
function renderedDenials(source: string): Record<string, Denial> {
  const literal = /^const PI_EXTENSION_DENIALS = (\{.*\});$/m.exec(source)?.[1];
  if (literal === undefined) throw new Error("rendered extension has no PI_EXTENSION_DENIALS");
  return JSON.parse(literal) as Record<string, Denial>;
}

interface Block {
  block: boolean;
  reason: string;
}

describe("Pi native denial observations", () => {
  // Covers: R3 — render and classify the actual control output, not a duplicate reason table.
  it("shares the catalog with managed-lane, powershell and incompatible manifest decisions", async () => {
    const rendered = renderFresh(minimalConfig({ name: "denials", engines: ["pi"] }));
    const cwd = rendered.cwd;
    const source = rendered.read(PI_EXTENSION_PATH);
    const denials = renderedDenials(source);
    const handler = load({ source }).get("tool_call")!;
    const context = { cwd, sessionManager: { getSessionId: (): string => "denials" } };
    const managed = (await handler(
      { toolName: "write", input: { path: ".pi/navori.json", content: "secret" } },
      context,
    )) as Block;
    expect(managed.block).toBe(true);
    expect(denials.managedBlocked!.control).toBe("managed-lane");
    expect(managed.reason.startsWith(denials.managedBlocked!.prefix)).toBe(true);
    const powershell = (await handler({ toolName: "powershell", input: {} }, context)) as Block;
    expect(powershell.block).toBe(true);
    expect(denials.powershell!.control).toBe("powershell");
    expect(powershell.reason.startsWith(denials.powershell!.prefix)).toBe(true);
    writeFileSync(join(cwd, ".pi/navori.json"), "{}");
    for (const toolName of ["bash", "write", "edit"]) {
      const manifest = (await handler({ toolName, input: {} }, context)) as Block;
      expect(manifest.block).toBe(true);
      expect(denials.manifest!.control).toBe("manifest-skew");
      expect(manifest.reason.startsWith(denials.manifest!.prefix)).toBe(true);
    }
  });

  // Covers: R3 — the runtime block is observed without changing runtime admission.
  it("classifies the restricted runtime's actual output", async () => {
    const source = renderFresh(minimalConfig({ engines: ["pi"] })).read(PI_EXTENSION_PATH);
    const handler = load({ version: "0.0.0", source }).get("tool_call")!;
    const result = (await handler({ toolName: "write", input: {} }, {})) as Block;
    expect(result.block).toBe(true);
    const denial = renderedDenials(source).runtime!;
    expect(denial.control).toBe("runtime-restricted");
    expect(result.reason.startsWith(denial.prefix)).toBe(true);
  });
});
