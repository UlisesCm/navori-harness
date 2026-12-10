// Parses every file named in argv with Node's TypeScript stripping, the check `ownsPiSource` runs in
// the TS and the Rust binary no longer spawns (spec 0071 R6). Prints one `ok <file>` or
// `FAIL <file>: <message>` line per file and exits 1 when any failed. Nothing is executed.
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

let failed = false;
for (const file of process.argv.slice(2)) {
  try {
    stripTypeScriptTypes(readFileSync(file, "utf8"));
    process.stdout.write(`ok ${file}\n`);
  } catch (error) {
    failed = true;
    process.stdout.write(`FAIL ${file}: ${error instanceof Error ? error.message : String(error)}\n`);
  }
}
process.exit(failed ? 1 : 0);
