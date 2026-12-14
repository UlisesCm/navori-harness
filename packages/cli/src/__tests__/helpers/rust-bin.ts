import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Absolute path of the Rust binary (`navori-rust`): `$NAVORI_RUST_BIN` (set by the CI runners) or
 * the debug build `cargo build -p navori-cli` leaves at the repo root. The suites that need a
 * real `navori` run this, never a built TypeScript CLI.
 */
export const RUST_BIN: string =
  process.env.NAVORI_RUST_BIN ??
  resolve(
    fileURLToPath(new URL(".", import.meta.url)),
    "..",
    "..",
    "..",
    "..",
    "..",
    "target",
    "debug",
    "navori-rust",
  );
