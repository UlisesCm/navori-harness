import * as fs from "node:fs";
import {
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderWithRust } from "../../../__tests__/helpers/frozen-cli.ts";
import { minimalConfig, renderInto } from "../../../__tests__/helpers/rust-render.ts";

const dirs: string[] = [];
const config = minimalConfig({
  name: "pi-native-resources-test",
  engines: ["pi"],
  branchBase: "main",
  qualityGate: { fast: "bun test", full: "bun test" },
});

function freshDir(): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-native-")));
  dirs.push(dir);
  return dir;
}

afterEach(() => {
  vi.unstubAllEnvs();
  for (const dir of dirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

describe("Pi-owned MCP and authentication resources", () => {
  // Covers: R4, R5
  it("preserves project and user MCP, settings, and credential fixtures byte-for-byte", () => {
    const project = freshDir();
    const agentDir = join(freshDir(), "agent");
    mkdirSync(join(project, ".pi"));
    mkdirSync(agentDir);
    const fixtures = new Map<string, string>([
      [
        join(project, ".pi/mcp.json"),
        '{"mcpServers":{"project":{"command":"fixture","env":{"TOKEN":"${MCP_TOKEN}"}}}}\n',
      ],
      [join(project, ".pi/settings.json"), '{"extensions":["builtin:mcp"],"userSetting":true}\n'],
      [join(project, ".pi/auth.json"), '{"fake":"project-auth-sentinel"}\n'],
      [
        join(agentDir, "mcp.json"),
        '{"mcpServers":{"global":{"url":"https://invalid.example.test/mcp"}}}\n',
      ],
      [join(agentDir, "auth.json"), '{"openai-codex":{"access":"global-auth-sentinel"}}\n'],
    ]);
    for (const [path, content] of fixtures) writeFileSync(path, content);

    vi.stubEnv("PI_CODING_AGENT_DIR", agentDir);
    {
      // The render is a separate process: the old assertion that the renderer never reads the
      // fixtures through an `fs` spy has no equivalent here. Byte-for-byte preservation and the
      // absence of any fixture content in the report and the rendered manifest below carry it.
      writeFileSync(join(project, "navori.config.json"), JSON.stringify(config, null, 2));
      const preview = renderWithRust(project, []);
      const previewWritten = preview.json.extraEngines?.[0]?.written;
      expect(previewWritten).toContainEqual({ path: ".pi/navori.json", status: "created" });
      for (const path of fixtures.keys()) expect(existsSync(path)).toBe(true);

      const applied = renderInto(project, config).run;
      expect(applied.json.extraEngines?.[0]?.written).toEqual(previewWritten);
      expect(JSON.stringify([preview.json, applied.json])).not.toMatch(/auth-sentinel|MCP_TOKEN/);
      for (const [path, content] of fixtures) expect(readFileSync(path, "utf-8")).toBe(content);
      expect(readdirSync(join(project, ".pi"))).toContain("navori.json");
      expect(readdirSync(agentDir).sort()).toEqual(["auth.json", "mcp.json"]);

      const rendered = readFileSync(join(project, ".pi/navori.json"), "utf-8");
      expect(rendered).not.toContain("global-auth-sentinel");
      expect(rendered).not.toContain("project-auth-sentinel");
      expect(rendered).not.toContain("MCP_TOKEN");
    }
  });

  // Covers: R4, R5
  it("does not create MCP, settings, or auth files when they are absent", () => {
    const project = freshDir();
    const agentDir = join(freshDir(), "agent");
    mkdirSync(agentDir);
    vi.stubEnv("PI_CODING_AGENT_DIR", agentDir);
    renderInto(project, config);
    for (const name of ["mcp.json", "settings.json", "auth.json"]) {
      expect(existsSync(join(project, ".pi", name))).toBe(false);
    }
    expect(readdirSync(agentDir)).toEqual([]);
  });
});
