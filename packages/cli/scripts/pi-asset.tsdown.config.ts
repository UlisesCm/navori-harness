import { defineConfig } from "tsdown";
import base from "../tsdown.config.ts";

// The Pi extension asset (`scripts/js/gen-pi-extension-asset.mjs`) is derived from a Pi render
// bundled exactly like the package (`serializeAnonymousFunction` output depends on the bundler and
// its options), now that `dist/` has no `render`: same options, its own entry and output dir.
export default defineConfig({
  ...base,
  entry: ["pi-asset-entry.ts"],
  outDir: "../.pi-asset-build",
  banner: undefined,
  outputOptions: { ...base.outputOptions, entryFileNames: "pi-asset-entry.mjs" },
});
