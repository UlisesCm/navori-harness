/**
 * Entry of the Pi render bundle that `scripts/js/gen-pi-extension-asset.mjs` builds with
 * `scripts/pi-asset.tsdown.config.ts`: renders the Pi engine of the repo at `argv[2]` (its
 * `navori.config.json`) through the same adapter the package bundles. `dist/` has no `render`
 * since the TS command was retired.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { NavoriConfigSchema } from "../src/lib/config/schema.ts";
import { renderPiEngine } from "../src/engines/pi/index.ts";

const repo = process.argv[2];
if (!repo) throw new Error("pi-asset-entry: missing repo path");
const raw: unknown = JSON.parse(readFileSync(join(repo, "navori.config.json"), "utf8"));
renderPiEngine(repo, NavoriConfigSchema.parse(raw));
