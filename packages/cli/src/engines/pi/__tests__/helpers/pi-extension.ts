import { minimalConfig, renderHarness } from "../../../../__tests__/helpers/rust-render.ts";

/** Where the Rust render writes the Pi extension, relative to the repo root. */
export const PI_EXTENSION_PATH = ".pi/extensions/navori.ts";

/**
 * The Pi extension `navori-rust render` writes for `config` (a Pi-only default when omitted).
 * Renders are cached per input within a test file, so loading it in many cases spawns the binary
 * once. Suites read this instead of the retired TS extension generator.
 *
 * @param overrides Top-level `navori.config.json` fields on top of a Pi-only minimal config.
 * @returns The rendered extension text.
 */
export function renderedPiExtension(overrides: Record<string, unknown> = {}): string {
  return renderHarness(minimalConfig({ engines: ["pi"], ...overrides })).read(PI_EXTENSION_PATH);
}
