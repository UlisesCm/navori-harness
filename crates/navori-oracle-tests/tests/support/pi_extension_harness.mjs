// Loads a rendered Pi extension (argv[2]) with Pi stubbed, calls its first `tool_call` handler with the
// JSON on stdin `{ "event": {...}, "ctx": { "cwd", "hasUI", "phrase" } }` and prints `{ "result", "asked" }`.
// `phrase` is what the scripted operator types into the confirmation dialog (absent: Escape).
// Same technique as packages/cli/src/engines/pi/__tests__/fixtures/load-extension.ts (strip types + vm).
// A child session is NAVORI_PI_CHILD_DEPTH in the environment, as for the real extension.
import { createRequire, stripTypeScriptTypes } from "node:module";
import { readFileSync } from "node:fs";
import { constants, runInNewContext } from "node:vm";

const require = createRequire(import.meta.url);
const pinned = JSON.parse(
  readFileSync(new URL("../../../../packages/cli/package.json", import.meta.url), "utf8"),
).devDependencies["@earendil-works/pi-coding-agent"];
const version = String(pinned).replace(/^[^0-9]*/, "");

const modules = {
  "@earendil-works/pi-ai": { Type: new Proxy({}, { get: () => () => ({}) }) },
  "@earendil-works/pi-coding-agent": {
    VERSION: version,
    defineTool: (value) => value,
    getShellConfig: () => ({ shell: "/bin/bash", args: ["-c"] }),
  },
};
const exports = {};
const source = stripTypeScriptTypes(readFileSync(process.argv[2], "utf8"))
  .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
  .replace("export default function", "exports.default = function");
runInNewContext(source, {
  exports,
  require: (id) => modules[id] ?? require(id),
  process: {
    env: process.env,
    platform: process.platform,
    versions: { node: "22.19.0" },
    stderr: { write: () => true },
    kill: process.kill.bind(process),
    getBuiltinModule: process.getBuiltinModule.bind(process),
  },
  Buffer,
  AbortController,
  setTimeout,
  clearTimeout,
}, {
  // The lane's `await import("node:url")` needs a dynamic import callback inside the vm context.
  importModuleDynamically: constants.USE_MAIN_CONTEXT_DEFAULT_LOADER,
});

const handlers = new Map();
exports.default({
  exec: async () => ({ code: 0, stdout: "", stderr: "" }),
  on: (name, handler) => {
    if (!handlers.has(name)) handlers.set(name, handler);
  },
  registerTool: () => {},
});

let text = "";
for await (const chunk of process.stdin) text += chunk;
const request = JSON.parse(text);
let asked = false;
const ctx = {
  cwd: request.ctx.cwd,
  hasUI: request.ctx.hasUI === true,
  signal: new AbortController().signal,
  ui: {
    input: async () => {
      asked = true;
      return request.ctx.phrase;
    },
  },
};
const handler = handlers.get("tool_call");
if (!handler) throw new Error("the extension registered no tool_call handler");
const result = await handler(request.event, ctx);
process.stdout.write(JSON.stringify({ result: result ?? null, asked }) + "\n");
