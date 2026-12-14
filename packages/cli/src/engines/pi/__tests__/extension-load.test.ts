import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DefaultResourceLoader, type LoadExtensionsResult } from "@earendil-works/pi-coding-agent";
import { describe, expect, it } from "vitest";
import { minimalConfig, renderFresh } from "../../../__tests__/helpers/rust-render.ts";

// The Pi extension is a template (`crates/navori-core/assets/pi/extension.ts.in`) that Rust fills
// with `{{json:...}}` and `{{lane:...}}`. Once its TS generator is gone, nothing compares it with
// a source: this suite is its check. Every variant the placeholders can take must produce a file
// Pi's real loader accepts, with the same handlers and tools.

const EXTENSION = ".pi/extensions/navori.ts";

/** Configs that drive each placeholder: no MCP plugin, an MCP plugin, the autonomy file lane. */
const VARIANTS: Record<string, Record<string, unknown>> = {
  "no MCP plugin": {},
  "an MCP plugin": { plugins: { engram: { enabled: true } } },
  "the autonomy file lane": { autonomy: { mode: "orchestrated" } },
  "every placeholder at once": {
    plugins: { engram: { enabled: true } },
    autonomy: { mode: "orchestrated" },
    harness: { scribeOwnsMarkdown: true, planTiers: true },
  },
};

/** What Pi's real loader makes of the repo's project extensions. */
async function load(repo: string): Promise<LoadExtensionsResult> {
  const agentDir = join(repo, ".pi-agent-home");
  mkdirSync(agentDir, { recursive: true });
  const loader = new DefaultResourceLoader({ cwd: repo, agentDir });
  await loader.reload({ resolveProjectTrust: async () => true });
  return loader.getExtensions();
}

describe("the Pi extension navori-rust renders", () => {
  const registrations: Record<string, { handlers: string[]; tools: string[] }> = {};

  it.each(Object.keys(VARIANTS))("loads in Pi's real loader with %s", async (name) => {
    const rendered = renderFresh(minimalConfig({ engines: ["pi"], ...VARIANTS[name] }));
    const text = rendered.read(EXTENSION);
    expect(text).not.toMatch(/\{\{(json|lane):/);

    const loaded = await load(rendered.cwd);
    expect(loaded.errors).toEqual([]);
    const navori = loaded.extensions.find((e) => e.path.endsWith(EXTENSION));
    expect(navori, loaded.extensions.map((e) => e.path).join(", ")).toBeDefined();
    const handlers = [...(navori?.handlers.keys() ?? [])].sort();
    const tools = [...(navori?.tools.keys() ?? [])].sort();
    expect(handlers.length).toBeGreaterThan(0);
    expect(tools.length).toBeGreaterThan(0);
    registrations[name] = { handlers, tools };
  });

  it("registers the same handlers and tools in every variant", () => {
    const [first, ...rest] = Object.values(registrations);
    expect(Object.keys(registrations)).toHaveLength(Object.keys(VARIANTS).length);
    for (const other of rest) expect(other).toEqual(first);
  });
});
