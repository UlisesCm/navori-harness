import { describe, it, expect } from "vitest";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const REPO_ROOT = resolve(import.meta.dirname, "../../../../..");
const read = (rel: string): string => readFileSync(resolve(REPO_ROOT, rel), "utf8");

describe("prTarget of this repo (spec 0044)", () => {
  // Covers: R20
  it("el reviewer apunta a dev en los motores que lo renderizan", () => {
    const config = JSON.parse(read("navori.config.json")) as {
      prTarget?: string;
      branchBase?: string;
    };
    expect(config.prTarget).toBe("dev");
    expect(config.branchBase).toBe("dev");

    // The publisher is no longer rendered in this repo (8ea37a6ae), so only the reviewer mirrors.
    const rendered = [".claude/agents/reviewer.md", ".pi/agents/reviewer.md"];
    for (const rel of rendered) {
      expect(existsSync(resolve(REPO_ROOT, rel)), rel).toBe(true);
      const text = read(rel);
      expect(text, rel).toContain("origin/dev");
      expect(text, rel).not.toContain("origin/main");
      expect(text, rel).not.toContain("--base main");
    }
  });
});
