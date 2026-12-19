//! The commands of the TS CLI that Rust implements with a manifest-bound argv, as citty declared
//! them (`meta` and `args`; generated from the pinned TS). When the manifest does not select an
//! argv ([`crate::dispatch`]), [`crate::citty_args`] answers it as citty does: `--help`, a missing
//! argument, flags written in another form, unknown flags ignored. What it resolves is handed back
//! to the native command as a normalized argv.

use crate::citty_args::{Arg, Command};

const INIT: Command = Command {
    name: "init",
    description: "Adopt navori in the current repo (auto-detects stack, presets, quality gate)",
    version: None,
    args: &[
        Arg::boolean(
            "yes",
            "Accept all detected values + render automatically without prompting",
        ),
        Arg::string(
            "cwd",
            "Directory to initialize (default: current working directory)",
        ),
        Arg::boolean(
            "render",
            "Render CLAUDE.md after writing config. Disable with --no-render.",
        )
        .default_bool(true),
        Arg::string(
            "workspace",
            "Workspace to inherit defaults from (must exist via 'workspace init')",
        ),
        Arg::boolean(
            "recommended",
            "Opinionated mode: --yes + full harness without installing external software (+gh if GitHub repo; engram already ships always-on)",
        ),
        Arg::boolean(
            "full",
            "--recommended + default external providers (tgrep, acli; codegraph opt-in) + pre-commit hook + monorepo scan + strict project block",
        ),
        Arg::string(
            "lang",
            "Wizard language (es|en). Default: es. Skipped in --yes/--recommended.",
        ),
        Arg::boolean(
            "scan-monorepo",
            "When a monorepo is detected, scan pnpm-workspace.yaml / package.json#workspaces and populate monorepo.workspaces[] with a preset per app",
        ),
        Arg::boolean(
            "pre-commit-hook",
            "Scaffold a local pre-commit hook that runs 'navori doctor --strict'. Opt-in; in interactive mode you're asked instead.",
        ),
    ],
    subs: &[],
};

const REFRESH: Command = Command {
    name: "refresh",
    description: "Re-detect the repo, refresh config and run sync (one shot 'bring me up to date')",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::boolean("yes", "Apply detected diffs and sync without prompting"),
        Arg::boolean("dry-run", "Show what would change, do not write"),
        Arg::boolean("config-only", "Update config but skip the sync step"),
    ],
    subs: &[],
};

const STATUS: Command = Command {
    name: "status",
    description: "Quick snapshot: config, plugins, drift, and suggested next steps",
    version: None,
    args: &[
        Arg::string("cwd", "Directory to inspect (default: cwd)"),
        Arg::boolean("json", "Output as JSON (pipeable)"),
    ],
    subs: &[],
};

const DOCTOR: Command = Command {
    name: "doctor",
    description: "Inspect navori.config.json and report resolved state + managed blocks",
    version: None,
    args: &[
        Arg::string("cwd", "Directory to inspect (default: cwd)"),
        Arg::boolean("json", "Output as JSON (pipeable)"),
        Arg::boolean(
            "strict",
            "Exit 1 when drift or an incoherent .mcp.json is detected (intended for CI gates)",
        ),
        Arg::boolean(
            "fix",
            "Offer to rewrite an own git hook that repeats the quality gate (terminal only, asks per hook)",
        ),
    ],
    subs: &[],
};

const ADOPT: Command = Command {
    name: "adopt",
    description: "Take a hand-made .claude/ file under navori's management (preview by default)",
    version: None,
    args: &[
        Arg::positional(
            "path",
            "File to adopt, relative to the repo (e.g. .claude/agents/mia.md)",
        ),
        Arg::boolean("apply", "Write to disk. Without it, adopt only previews."),
        Arg::string("cwd", "Directory (default: cwd)"),
    ],
    subs: &[],
};

const SCAN: Command = Command {
    name: "scan",
    description: "Re-detect workspaces in a monorepo and add new ones to navori.config.json",
    version: None,
    args: &[
        Arg::string(
            "cwd",
            "Directory to scan (default: current working directory)",
        ),
        Arg::boolean(
            "yes",
            "Accept suggested presets for every new workspace without prompting",
        ),
    ],
    subs: &[],
};

/// `render`, only for its `--help` (the rest of its argv is read by `render.rs`, not by citty).
pub(crate) const RENDER: Command = Command {
    name: "render",
    description: "Render every configured engine from navori.config.json",
    version: None,
    args: &[
        Arg::string("cwd", "Directory to render into (default: cwd)"),
        Arg::boolean(
            "apply",
            "Write changes to disk. Without it, render only previews (no files touched).",
        ),
        Arg::boolean(
            "dry-run",
            "Deprecated: preview is the default now. Kept as an explicit alias for --no-apply.",
        ),
        Arg::boolean(
            "force",
            "Regenerate settings.json even if corrupted or missing the $navori marker. The previous file is backed up.",
        ),
        Arg::string(
            "workspace",
            "Render only one workspace by name (skips root). Requires a monorepo config with declared workspaces.",
        ),
        Arg::boolean(
            "json",
            "Emit a machine-readable JSON result and suppress human output (for CI/automation).",
        ),
        Arg::boolean(
            "all",
            "Render EVERY repo in the global registry (~/.navori/registry.json), not just the current one. Use after a navori bump to roll changes into all your projects at once.",
        ),
        Arg::boolean(
            "prune",
            "With --all: drop registry entries whose repo no longer exists before rendering. In a single repo (with --apply): delete outputs left by engines no longer in config.engines (orphaned AGENTS.md/.codex/…), backing them up first.",
        ),
        Arg::boolean(
            "verbose",
            "With --all: list each changed managed block per repo, not just the counts.",
        ),
    ],
    subs: &[],
};

/// `sync`, only for its `--help`.
pub(crate) const SYNC: Command = Command {
    name: "sync",
    description: "Sync every configured engine from the bundle, prompting on conflicts",
    version: None,
    args: &[
        Arg::string("cwd", "Directory to sync (default: cwd)"),
        Arg::boolean("dry-run", "Show plan, do not write"),
        Arg::boolean("apply", "Apply changes (skip interactive prompt)"),
        Arg::boolean(
            "interactive",
            "Resolve each CLAUDE.md block conflict: see the diff and pick keep-mine or accept-new.",
        ),
        Arg::boolean(
            "yes",
            "Auto-confirm. Implies --apply. Fails with exit 1 if conflicts exist, unless --accept-new/--keep-mine already resolved them.",
        ),
        Arg::boolean(
            "accept-new",
            "Resolve EVERY CLAUDE.md block conflict by overwriting your edit with the rendered version, without prompting. Destructive: requires --apply (or --yes) to write, and backs up CLAUDE.md first. Your user zone is never touched.",
        ),
        Arg::boolean(
            "accept-new-files",
            "Resolve EVERY whole-file conflict (a managed file you edited that still carries its navori marker) by overwriting your edit with the rendered version, without prompting. Destructive: requires --apply (or --yes) to write, and backs up each file first. --accept-new alone never touches whole files.",
        ),
        Arg::boolean(
            "keep-mine",
            "Resolve EVERY CLAUDE.md block conflict by keeping your edit, applying every non-conflicting change, without prompting. Requires --apply (or --yes) to write.",
        ),
        Arg::string(
            "workspace",
            "Sync only one workspace by name (skips root). Requires a monorepo config with declared workspaces.",
        ),
        Arg::boolean(
            "json",
            "Emit a machine-readable JSON result and suppress human output (for CI/automation).",
        ),
    ],
    subs: &[],
};

const REMOVE: Command = Command {
    name: "remove",
    description: "Disable a plugin and clean up its managed blocks, sub-blocks and scripts",
    version: None,
    args: &[
        Arg::positional("plugin", "Plugin id to remove (e.g. tgrep)"),
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::boolean("yes", "Skip confirmation"),
    ],
    subs: &[],
};

const ADD: Command = Command {
    name: "add",
    description: "Register a plugin in navori.config.json and optionally install its external tool",
    version: None,
    args: &[
        Arg::positional(
            "plugin",
            "Plugin id to add (e.g. engram). Omit with --suggest.",
        )
        .optional(),
        Arg::boolean(
            "suggest",
            "Detect the stack and suggest a preset + plugins (does not install anything).",
        ),
        Arg::string(
            "cwd",
            "Directory containing navori.config.json (default: cwd)",
        ),
        Arg::boolean("yes", "Skip prompts, install external tool if needed"),
        Arg::boolean(
            "skip-install",
            "Do not install external tool (register plugin only)",
        ),
    ],
    subs: &[],
};

const UPDATE: Command = Command {
    name: "update",
    description: "Update the navori CLI to the latest release, then run 'navori refresh'",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::boolean("yes", "Install and refresh without prompting"),
        Arg::boolean(
            "dry-run",
            "Forwarded to refresh: show changes, write nothing",
        ),
        Arg::boolean("config-only", "Forwarded to refresh: skip the sync step"),
        Arg::boolean("cli-only", "Only update the CLI; do not run refresh"),
    ],
    subs: &[],
};

const CONFIGURE_PLUGINS: Command = Command {
    name: "plugins",
    description: "Enable or disable plugins for this repo",
    version: None,
    args: &[Arg::string("cwd", "Directory (default: cwd)")],
    subs: &[],
};

const CONFIGURE_QUALITY_GATE: Command = Command {
    name: "quality-gate",
    description: "Set or update the quality gate commands (fast + full)",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::string("fast", "Non-interactive: fast gate command"),
        Arg::string("full", "Non-interactive: full gate command"),
    ],
    subs: &[],
};

const CONFIGURE_BRANCH_BASE: Command = Command {
    name: "branch-base",
    description: "Set the base branch gates diff against (e.g. main, develop)",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::positional("value", "Branch name (e.g. develop)").optional(),
    ],
    subs: &[],
};

const CONFIGURE_PR_TARGET: Command = Command {
    name: "pr-target",
    description: "Set the branch PRs target (gh pr create --base); defaults to branchBase",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::positional("value", "Branch name (e.g. develop)").optional(),
    ],
    subs: &[],
};

const CONFIGURE_LANGUAGE: Command = Command {
    name: "language",
    description: "Switch the language of managed Core assets (es / en)",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::positional("value", "es | en").optional(),
    ],
    subs: &[],
};

const CONFIGURE_MIGRATE: Command = Command {
    name: "migrate",
    description: "Rename retired harness/models/effort keys so the config loads again",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::boolean(
            "all",
            "Every repo in the global registry (preview by default)",
        ),
        Arg::boolean("apply", "With --all: write (default is preview)"),
        Arg::boolean("dry-run", "Show the plan without writing"),
        Arg::boolean("yes", "Skip the confirmation (non-interactive)"),
        Arg::string(
            "scout",
            "Value for models.scout when researcher/explorer clash",
        ),
        Arg::string("scout-effort", "Value for effort.scout in the same case"),
    ],
    subs: &[],
};

const CONFIGURE_ENGINES: Command = Command {
    name: "engines",
    description: "Add or remove target engines (claude / agents-md / cursor / copilot / codex)",
    version: None,
    args: &[Arg::string("cwd", "Directory (default: cwd)")],
    subs: &[],
};

const CONFIGURE_WORKSPACE: Command = Command {
    name: "workspace",
    description: "Associate this repo with a workspace (or remove the association)",
    version: None,
    args: &[
        Arg::string("cwd", "Directory (default: cwd)"),
        Arg::positional("value", "Workspace name (empty to remove)").optional(),
        Arg::boolean("yes", "Skip confirmation when removing"),
    ],
    subs: &[],
};

const CONFIGURE_BLOCKS: Command = Command {
    name: "blocks",
    description: "Opt out of core managed blocks (e.g. exclude orquestacion / sdd)",
    version: None,
    args: &[Arg::string("cwd", "Directory (default: cwd)")],
    subs: &[],
};

const CONFIGURE: Command = Command {
    name: "configure",
    description: "Modify navori.config.json sections after init",
    version: None,
    args: &[],
    subs: &[
        CONFIGURE_PLUGINS,
        CONFIGURE_QUALITY_GATE,
        CONFIGURE_BRANCH_BASE,
        CONFIGURE_PR_TARGET,
        CONFIGURE_LANGUAGE,
        CONFIGURE_MIGRATE,
        CONFIGURE_ENGINES,
        CONFIGURE_WORKSPACE,
        CONFIGURE_BLOCKS,
    ],
};

/// The root the commands hang from: it supplies `navori` and the version of their usage.
pub(crate) const ROOT: Command = Command {
    name: "navori",
    description: "Multi-agent harness + SDD scaffolder",
    version: Some(navori_core::VERSION),
    args: &[],
    subs: &[
        INIT, REFRESH, STATUS, DOCTOR, ADOPT, SCAN, REMOVE, ADD, UPDATE, CONFIGURE,
    ],
};
