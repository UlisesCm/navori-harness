import { describe, it, expect } from "vitest";
import type { NavoriConfig } from "../../config/config.ts";
import { retireDecision } from "../removable.ts";
import { injectManagedSection } from "../marker.ts";

/**
 * `retireDecision` (#1610) is the one criterion every retire path shares for a file navori
 * wrote: delete it when nothing but navori's scaffold is left, cut the blocks and keep the
 * rest when the user wrote text outside them, keep it whole when the blocks do not pair.
 */

const config = {} as NavoriConfig;
const block = (id: string, style: "shell" | "html"): string =>
  injectManagedSection("", id, "echo body", { source: "@navori/core", version: "0.13.0" }, style)
    .output;

describe("retireDecision", () => {
  it("removes a hook that holds only its block and shebang", () => {
    const content = `#!/usr/bin/env bash\n${block("h", "shell")}`;
    expect(retireDecision(".pi/navori/hooks/h.sh", content, config)).toEqual({ kind: "remove" });
  });

  it("strips a hook with a user line outside the block", () => {
    const content = `#!/usr/bin/env bash\n${block("h", "shell")}# my own line\n`;
    const decision = retireDecision(".pi/navori/hooks/h.sh", content, config);
    expect(decision.kind).toBe("strip");
    expect(decision.kind === "strip" ? decision.content : "").toContain("# my own line");
    expect(decision.kind === "strip" ? decision.content : "").not.toContain("navori:managed");
  });

  it("strips an agent .toml and an openai.yaml with a user line, removes them pristine", () => {
    for (const rel of [".codex/agents/a.toml", ".agents/skills/s/agents/openai.yaml"]) {
      expect(retireDecision(rel, block("x", "shell"), config)).toEqual({ kind: "remove" });
      expect(retireDecision(rel, `${block("x", "shell")}mine = 1\n`, config).kind).toBe("strip");
    }
  });

  it("strips a context .md with a user line, removes it pristine", () => {
    const rel = ".claude/context/c.md";
    expect(retireDecision(rel, block("c", "html"), config)).toEqual({ kind: "remove" });
    expect(retireDecision(rel, `${block("c", "html")}\nmy notes\n`, config).kind).toBe("strip");
  });

  it("keeps a file whose block is orphaned, and an extension no engine marks", () => {
    const open = block("h", "shell").split("\n").slice(0, 2).join("\n");
    expect(retireDecision(".claude/hooks/h.sh", open, config)).toEqual({ kind: "keep" });
    expect(retireDecision(".claude/hooks/h.txt", block("h", "shell"), config)).toEqual({
      kind: "keep",
    });
  });
});
