import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { renderWithRust } from "../../../__tests__/helpers/frozen-cli.ts";
import {
  minimalConfig,
  renderFresh,
  renderHarness,
  renderInto,
  type RenderedHarness,
} from "../../../__tests__/helpers/rust-render.ts";
import { ownsPiManifest, serializePiAgent, serializePiManifest } from "./helpers/pi-owned.ts";
import { piSkipped, piWritten } from "./helpers/pi-run.ts";

const dirs: string[] = [];
function freshDir(): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "navori-pi-render-")));
  dirs.push(dir);
  return dir;
}
const config = minimalConfig({
  name: "pi-test",
  engines: ["pi"],
  qualityGate: { fast: "bun test", full: "bun test" },
});

afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("Pi render base", () => {
  it.each([undefined, "dev"])(
    "renders the PR target independently from the main fork point: %s",
    (prTarget: string | undefined): void => {
      const rendered = renderHarness({ ...config, prTarget });
      const target = prTarget ?? "main";
      const reviewer = rendered.read(".pi/agents/reviewer.md");
      const implementer = rendered.read(".pi/agents/implementer.md");
      expect(reviewer).toContain(`git fetch origin ${target} --quiet`);
      expect(reviewer).toContain(`HEAD..origin/${target}`);
      expect(reviewer).toContain(`git diff "origin/${target}"`);
      expect(
        reviewer.split(`navori receipt sign --feature <feature> --target ${target} `),
      ).toHaveLength(3);
      expect(reviewer).toContain(`--target ${target} --dir .navori/state/handoffs --json`);
      expect(implementer).toContain(`git diff --stat origin/${target}...HEAD`);
      // Spec 0075 R9: publishing is the publish skill, not a Pi role.
      expect(existsSync(rendered.path(".pi/agents/publisher.md"))).toBe(false);
    },
  );

  // Spec 0075 R9: the retired publisher role file follows the authorship test on render.
  it.each([true, false])(
    "render removes a generated publisher.md left by an older render, keeps a user one: generated=%s",
    (generated: boolean): void => {
      const cwd = renderFresh(config).cwd;
      dirs.push(cwd);
      const path = join(cwd, ".pi/agents/publisher.md");
      mkdirSync(join(cwd, ".pi/agents"), { recursive: true });
      writeFileSync(
        path,
        generated
          ? serializePiAgent({
              name: "publisher",
              description: "Drafts commits.",
              tools: [],
              instructions: "# Publisher Agent",
            })
          : "# my own publisher\n",
      );
      const result = renderWithRust(cwd);
      expect(result.json.ok).toBe(true);
      expect(existsSync(path)).toBe(!generated);
      if (!generated) expect(readFileSync(path, "utf-8")).toBe("# my own publisher\n");
    },
  );

  // Covers: R6
  it("pins Pi roles from models.piMap verbatim and ignores codexMap", () => {
    const withMaps = (models: object): RenderedHarness =>
      renderFresh({ ...config, models: { implementer: "sonnet", scout: "haiku", ...models } });
    const pinned = withMaps({
      codexMap: { sonnet: "gpt-6.1-sol", haiku: "luna" },
      piMap: { sonnet: "anthropic/claude-sonnet-5-5:thinking", haiku: "openrouter/a/b" },
    });
    dirs.push(pinned.cwd);
    expect(pinned.read(".pi/agents/implementer.md")).toContain(
      'model: "anthropic/claude-sonnet-5-5:thinking"',
    );
    expect(pinned.read(".pi/agents/scout.md")).toContain('model: "openrouter/a/b"');
    // No piMap entry: no model line (inherit the parent), whatever codexMap says.
    const inherit = withMaps({ codexMap: { sonnet: "gpt-6.1-sol" } });
    dirs.push(inherit.cwd);
    expect(inherit.read(".pi/agents/implementer.md")).not.toContain("model:");
  });

  it("warns to set piMap when codexMap has tiers and piMap is undefined", () => {
    const migrate = (models: object): string[] => {
      const rendered = renderFresh({ ...config, models });
      dirs.push(rendered.cwd);
      return rendered.warnings.filter((w) => w.includes("models.piMap"));
    };
    expect(migrate({ codexMap: { sonnet: "gpt-6.1-sol" } })).toHaveLength(1);
    expect(migrate({ codexMap: { sonnet: "gpt-6.1-sol" }, piMap: {} })).toEqual([]);
    expect(migrate({ piMap: { sonnet: "anthropic/claude-sonnet-5-5" } })).toEqual([]);
    expect(migrate({})).toEqual([]);
  });

  it("rejects a provider-less Pi pin and accepts provider/id shapes", () => {
    const ok = (piMap: object): boolean => {
      const cwd = freshDir();
      writeFileSync(
        join(cwd, "navori.config.json"),
        JSON.stringify({ ...config, models: { piMap } }, null, 2),
      );
      return renderWithRust(cwd, []).json.ok;
    };
    expect(ok({ sonnet: "gpt-6.1-sol" })).toBe(false);
    expect(ok({ sonnet: "anthropic/" })).toBe(false);
    expect(ok({ sonnet: "/x" })).toBe(false);
    expect(ok({ sonnet: "openai-codex/gpt-x", haiku: "ollama/llama3" })).toBe(true);
    expect(ok({ opus: "anthropic/claude-sonnet-5-5:thinking" })).toBe(true);
  });

  it("preserves dangling symlinks at the Pi root and managed destinations", () => {
    const root = freshDir();
    writeFileSync(join(root, "navori.config.json"), JSON.stringify(config, null, 2));
    symlinkSync(join(root, "missing-pi"), join(root, ".pi"));
    const refused = renderWithRust(root);
    expect(refused.status).not.toBe(0);
    expect(refused.stderr).toMatch(/parent is a symlink/);
    expect(lstatSync(join(root, ".pi")).isSymbolicLink()).toBe(true);
    expect(existsSync(join(root, "missing-pi"))).toBe(false);

    const second = freshDir();
    mkdirSync(join(second, ".pi"));
    symlinkSync(join(second, "outside.json"), join(second, ".pi/navori.json"));
    const result = renderInto(second, config).run;
    expect(piSkipped(result).some((entry) => entry.path === ".pi/navori.json")).toBe(true);
    expect(lstatSync(join(second, ".pi/navori.json")).isSymbolicLink()).toBe(true);
    expect(existsSync(join(second, "outside.json"))).toBe(false);
  });

  // Covers: R1, R3
  it("leaves the shared skill root to Codex when both engines are configured", () => {
    const dir = freshDir();
    writeFileSync(
      join(dir, "navori.config.json"),
      JSON.stringify({ ...config, engines: ["codex", "pi"] }, null, 2),
    );
    expect(
      piWritten(renderWithRust(dir, [])).some((entry) => entry.path.startsWith(".agents/skills/")),
    ).toBe(false);
  });

  // Covers: R1, R6
  it("registers Pi as opt-in and dry-runs the same destination without mutation", () => {
    const dir = freshDir();
    writeFileSync(join(dir, "navori.config.json"), JSON.stringify(config, null, 2));
    const preview = piWritten(renderWithRust(dir, []));
    expect(preview).toEqual(
      expect.arrayContaining([
        { path: ".pi/navori.json", status: "created" },
        { path: ".pi/extensions/navori.ts", status: "created" },
        { path: ".pi/agents/implementer.md", status: "created" },
        { path: ".pi/agents/reviewer.md", status: "created" },
        { path: ".pi/agents/scout.md", status: "created" },
      ]),
    );
    expect(
      preview.some((entry) => entry.path === ".agents/skills/verify-before-done/SKILL.md"),
    ).toBe(true);
    expect(existsSync(join(dir, ".pi/navori.json"))).toBe(false);
    const applied = renderInto(dir, config);
    expect(piWritten(applied.run)).toEqual(preview);
    expect(ownsPiManifest(applied.read(".pi/navori.json"))).toBe(true);
    expect(piWritten(renderWithRust(dir))).toEqual([]);
  });

  // Covers: R6
  it("preserves a colliding or edited manifest and never emits invalid JSON comments", () => {
    const dir = freshDir();
    const path = join(dir, ".pi/navori.json");
    renderInto(dir, config);
    const original = readFileSync(path, "utf-8");
    expect(JSON.parse(original)).toHaveProperty("_navori.hash");
    expect(original).not.toContain("<!--");
    expect(original).not.toContain("// navori:");
    const edited = original.replace('"agents": [', '"agents": ["user", ');
    writeFileSync(path, edited);
    const result = renderWithRust(dir);
    expect(piWritten(result)).toEqual([]);
    expect(piSkipped(result)[0]?.reason).toBe(
      "Pi resource ownership mismatch; preserved user file.",
    );
    expect(readFileSync(path, "utf-8")).toBe(edited);
    expect(ownsPiManifest(original.replace('  "_navori"', '    "_navori"'))).toBe(false);
  });

  // Covers: R6
  it("backs up a valid previous manifest before replacing it", () => {
    const dir = freshDir();
    renderInto(dir, config);
    const path = join(dir, ".pi/navori.json");
    const previous = serializePiManifest({ schemaVersion: 1, agents: ["scout"] });
    writeFileSync(path, previous);
    const second = renderInto(dir, config);
    expect(piWritten(second.run)).toEqual([{ path: ".pi/navori.json", status: "updated" }]);
    expect(second.backupPaths).toHaveLength(1);
    expect(readFileSync(join(second.backupPaths[0]!, ".pi/navori.json"), "utf-8")).toBe(previous);
  });

  // Covers: R6
  it("serializes deterministically and rejects tampered ownership", () => {
    // The Rust writer sorts the agent list before it hashes, so only the sorted spelling is its
    // own: the other order is foreign and a render preserves it. A tampered owner id is foreign too.
    const owned = (manifest: string): "updated" | "preserved" => {
      const dir = freshDir();
      mkdirSync(join(dir, ".pi"));
      writeFileSync(join(dir, ".pi/navori.json"), manifest);
      const result = renderInto(dir, config).run;
      return piWritten(result).some((entry) => entry.path === ".pi/navori.json")
        ? "updated"
        : "preserved";
    };
    const sorted = serializePiManifest({ schemaVersion: 1, agents: ["reviewer", "scout"] });
    expect(owned(sorted)).toBe("updated");
    expect(owned(sorted.replace('"id": "pi-runtime"', '"id": "someone-else"'))).toBe("preserved");
    expect(owned(serializePiManifest({ schemaVersion: 1, agents: ["scout", "reviewer"] }))).toBe(
      "preserved",
    );
  });

  // Covers: R18
  it("resolves navori:if markers in every rendered Pi agent", () => {
    // `scribeOwnsMarkdown` on, so the agents carry the conditional spans that used to stay raw.
    const rendered = renderHarness({ ...config, harness: { scribeOwnsMarkdown: true } });
    const names = readdirSync(rendered.path(".pi/agents")).filter((f) => f.endsWith(".md"));
    expect(names.length).toBeGreaterThan(2);
    for (const name of names) {
      const body = rendered.read(`.pi/agents/${name}`);
      expect({ file: `.pi/agents/${name}`, raw: body.includes("navori:if") }).toEqual({
        file: `.pi/agents/${name}`,
        raw: false,
      });
    }
  });
});

describe("Pi sync resolution", () => {
  // Covers: sync-file-resolve (#1240) - Pi never exposes a resolution: its
  // ownership/symlink checks only run inside its own apply.
  it("strips the resolution from a user-modified skill skip", () => {
    const rendered = renderFresh(config);
    const cwd = rendered.cwd;
    dirs.push(cwd);
    const skillsDir = join(cwd, ".agents/skills");
    const skill = readdirSync(skillsDir).find((id) => existsSync(join(skillsDir, id, "SKILL.md")));
    expect(skill).toBeDefined();
    const path = join(skillsDir, skill ?? "", "SKILL.md");
    const lines = readFileSync(path, "utf-8").split("\n");
    const open = lines.findIndex((l) => l.startsWith("<!-- navori:managed"));
    lines.splice(open + 1, 0, "EDITED BY HAND");
    writeFileSync(path, lines.join("\n"));

    const second = renderWithRust(cwd);
    const skip = piSkipped(second).find((sk) => sk.path.endsWith("SKILL.md"));
    expect(skip?.reason).toBe(
      "bloque managed editado por el usuario; resuélvelo con 'navori sync --interactive' (o 'navori sync --accept-new-files --apply' para aceptar la versión renderizada)",
    );
    expect(skip).not.toHaveProperty("resolution");
  });
});
