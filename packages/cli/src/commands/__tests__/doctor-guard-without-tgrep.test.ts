import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runRender } from "../render.ts";
import { doctorCommand } from "../doctor.ts";

// Fake home: no test here may read or write the real `~`.
const fakeHome = vi.hoisted(() => ({ dir: "" }));
vi.mock("../../lib/primitives/home.ts", () => ({ safeHomedir: () => fakeHome.dir }));
beforeEach(() => {
  vi.stubEnv("CLAUDE_CONFIG_DIR", "");
  fakeHome.dir = mkdtempSync(join(tmpdir(), "navori-fake-home-"));
});
afterEach(() => vi.unstubAllEnvs());

const config = (tgrep: boolean): string =>
  JSON.stringify({
    name: "demo",
    preset: "custom",
    engines: ["claude"],
    branchBase: "main",
    qualityGate: { fast: "true", full: "true" },
    ...(tgrep ? { plugins: { tgrep: { enabled: true } } } : {}),
  });

describe("guard without the tgrep plugin (#1880)", () => {
  // Covers: #1880 (review). Rust twin: render_claude `hashless_lane_with_tgrep_removed_stays_on_the_shell`.
  it("a lane without its hash attribute is not provably pristine: it stays, the guard stays on the shell", () => {
    const cwd = mkdtempSync(join(tmpdir(), "navori-guard-no-tgrep-hashless-"));
    mkdirSync(join(cwd, ".git"));
    const guard = join(cwd, ".claude/hooks/guard-destructive.sh");
    try {
      writeFileSync(join(cwd, "navori.config.json"), config(true));
      expect(runRender(cwd, { dryRun: false }).ok).toBe(true);
      const rendered = readFileSync(guard, "utf8");
      const hashless = rendered.replace(/(id="tgrep-search-lane") hash="[a-f0-9]+"/, "$1");
      expect(hashless).not.toBe(rendered);
      writeFileSync(guard, hashless);

      writeFileSync(join(cwd, "navori.config.json"), config(false));
      expect(runRender(cwd, { dryRun: false }).ok).toBe(true);
      const after = readFileSync(guard, "utf8");
      expect(after).toContain('id="tgrep-search-lane"');
      expect(after).not.toContain("# navori:native-hook ");
      expect(after).not.toContain("# navori:native-runtime start");
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
  });

  // Covers: #1880. Rust twin: render_claude `hand_edited_lane_with_tgrep_removed_stays_on_the_shell`.
  it("a hand-edited lane stays, the guard stays on the shell, and doctor reports the drift", async () => {
    const cwd = mkdtempSync(join(tmpdir(), "navori-guard-no-tgrep-"));
    mkdirSync(join(cwd, ".git"));
    const guard = join(cwd, ".claude/hooks/guard-destructive.sh");
    try {
      writeFileSync(join(cwd, "navori.config.json"), config(true));
      expect(runRender(cwd, { dryRun: false }).ok).toBe(true);
      const edited = readFileSync(guard, "utf8").replace(
        "# tgrep search lane (spec 0039 D6)",
        "# HAND EDIT tgrep search lane (spec 0039 D6)",
      );
      expect(edited).toContain("# HAND EDIT");
      writeFileSync(guard, edited);

      // tgrep removed from config (not disabled): the edited lane is not navori's to strip.
      writeFileSync(join(cwd, "navori.config.json"), config(false));
      expect(runRender(cwd, { dryRun: false }).ok).toBe(true);
      const after = readFileSync(guard, "utf8");
      expect(after).toContain('id="tgrep-search-lane"');
      expect(after).toContain("# HAND EDIT");
      // Unsigned and unwrapped: the shell decides, fail closed.
      expect(after).not.toContain("# navori:native-hook ");
      expect(after).not.toContain("# navori:native-runtime start");

      const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
      const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
      const before = process.exitCode;
      process.exitCode = undefined;
      try {
        await doctorCommand.run?.({
          args: { _: [], cwd, json: false, strict: false },
          rawArgs: [],
          cmd: doctorCommand,
        });
        const text = [...log.mock.calls, ...stdout.mock.calls].flat().join("\n");
        expect(text).toContain(".claude/hooks/guard-destructive.sh:tgrep-search-lane");
        expect(text).toContain("content edited");
      } finally {
        process.exitCode = before;
        log.mockRestore();
        stdout.mockRestore();
      }
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
  });
});
