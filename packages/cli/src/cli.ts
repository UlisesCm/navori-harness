import { defineCommand } from "citty";
import { readCliVersion } from "./lib/render/bundled-assets.ts";

/**
 * Root command with lazy subcommands (spec 0055 R14, D8): each entry is an `import()` that
 * citty resolves only for the invoked subcommand, so the bundler emits one chunk per command
 * and a cold start loads just that command and its shared dependencies. Root `--help` resolves
 * every entry to list descriptions, so its output is unchanged.
 */
export const main = defineCommand({
  meta: {
    name: "navori",
    version: readCliVersion(),
    description: "Multi-agent harness + SDD scaffolder",
  },
  subCommands: {
    init: () => import("./commands/init.ts").then((m) => m.initCommand),
    remove: () => import("./commands/remove.ts").then((m) => m.removeCommand),
    adopt: () => import("./commands/adopt.ts").then((m) => m.adoptCommand),
    configure: () => import("./commands/configure.ts").then((m) => m.configureCommand),
    refresh: () => import("./commands/refresh.ts").then((m) => m.refreshCommand),
    render: () => import("./commands/render.ts").then((m) => m.renderCommand),
    sync: () => import("./commands/sync.ts").then((m) => m.syncCommand),
    doctor: () => import("./commands/doctor.ts").then((m) => m.doctorCommand),
    dominio: () => import("./commands/dominio.ts").then((m) => m.dominioCommand),
    audit: () => import("./commands/audit.ts").then((m) => m.auditCommand),
    tools: () => import("./commands/tools.ts").then((m) => m.toolsCommand),
    gate: () => import("./commands/gate.ts").then((m) => m.gateCommand),
  },
});
