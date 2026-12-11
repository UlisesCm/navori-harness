//! `navori-cli`'s `citty_args` against the real citty 0.2.2: the leaf parser (`parseArgs`), the
//! whole `runMain` routing (help flags, unknown and missing subcommands, value flags before the
//! subcommand) and `renderUsage`, over argv matrices that include value tokens starting with `-`,
//! `--x=false`, `--no-x`, `--`, `-h` anywhere, unknown, repeated and camelCase/kebab flags.
//!
//! The module under test depends on `std` only, so it is compiled here with `#[path]` instead of
//! adding `navori-cli` as a dependency of this crate.
#![allow(clippy::expect_used, reason = "test assertions")]

#[allow(dead_code, reason = "shared module: this binary uses only the bridge")]
mod support;

#[path = "../../navori-cli/src/citty_args.rs"]
#[allow(
    dead_code,
    reason = "the parity test exercises the public surface the commands will use, not every helper"
)]
mod citty_args;

use std::path::PathBuf;

use citty_args::{
    Arg, Command, Kind, Parsed, Resolved, Target, Value, parse_args, render_usage, run_main,
};
use serde_json::{Value as Json, json};
use support::Shared;

#[allow(
    clippy::expect_used,
    reason = "test support: a missing citty is a setup error"
)]
fn prelude() -> String {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let found = [
        "node_modules/.bun/citty@0.2.2/node_modules/citty",
        "node_modules/citty",
        "packages/cli/node_modules/citty",
    ]
    .iter()
    .map(|rel| repo.join(rel))
    .find(|dir| {
        std::fs::read_to_string(dir.join("package.json"))
            .is_ok_and(|text| text.contains("\"version\": \"0.2.2\""))
    })
    .expect("citty 0.2.2 not found under node_modules: run `bun install`");
    let module = found
        .join("dist/index.mjs")
        .canonicalize()
        .expect("citty dist");
    // Before the import: citty reads `NO_COLOR` once at load, and the usage text is compared bare.
    format!(
        "process.env.NO_COLOR = '1'; const citty = await import({:?});",
        format!("file://{}", module.display())
    )
}

static NODE: Shared = Shared::new(
    prelude,
    r"
const strip = (s) => (typeof s === 'string' ? s.replace(/\u001b\[[0-9;]*m/g, '') : s);
const argsObj = (list) => {
  const out = {};
  for (const a of list) {
    const def = { type: a.type };
    if (a.description) def.description = a.description;
    if (a.alias.length) def.alias = [...a.alias];
    if (a.default !== null && a.default !== undefined) def.default = a.default;
    if (a.type === 'positional') { if (!a.required) def.required = false; }
    else if (a.required) def.required = true;
    out[a.name] = def;
  }
  return out;
};
const probe = (args, probes) =>
  probes.map((k) => (k === '_' ? [...args._] : args[k] === undefined ? null : args[k]));
const build = (node, rec, probes) => {
  const cmd = { meta: { name: node.name, description: node.description } };
  if (node.version) cmd.meta.version = node.version;
  if (node.args.length) cmd.args = argsObj(node.args);
  if (node.subs.length) {
    cmd.subCommands = {};
    for (const sub of node.subs) cmd.subCommands[sub.name] = build(sub, rec, probes);
  } else {
    cmd.run = (ctx) => { rec.ran = { cmd: node.name, values: probe(ctx.args, probes) }; };
  }
  return cmd;
};
if (request.kind === 'parse') {
  const defs = argsObj(request.args);
  return request.argvs.map((argv) => {
    try { return { values: probe(citty.parseArgs(argv, defs), request.probes) }; }
    catch (error) { return { error: strip(error.message) }; }
  });
}
if (request.kind === 'usage') {
  const root = build(request.tree, {}, []);
  const path = request.path;
  let cmd = root; let parent;
  for (const name of path) { parent = cmd; cmd = cmd.subCommands[name]; }
  return strip(await citty.renderUsage(cmd, parent));
}
// kind === 'main': the real runMain, with exit and output captured.
const results = [];
const realExit = process.exit; const realError = console.error;
for (const argv of request.argvs) {
  const rec = { ran: null };
  let shown = null; let exit = null; let message = null;
  process.exit = (code) => { if (exit === null) exit = code; throw new Error('exit'); };
  console.error = (m) => { if (message === null) message = strip(m); };
  const root = build(request.tree, rec, request.probes);
  try {
    await citty.runMain(root, {
      rawArgs: argv,
      showUsage: async (cmd, parent) => { shown = { cmd: cmd.meta.name, parent: parent ? parent.meta.name : null }; },
    });
  } catch (error) { /* the patched exit */ }
  process.exit = realExit; console.error = realError;
  results.push({ kind: exit === 0 ? 'help' : exit === 1 ? 'fail' : 'run', shown, message: exit === 1 ? message : null, ran: exit === null ? rec.ran : null });
}
return results;
",
);

const PROBES: [&str; 18] = [
    "_",
    "fetch",
    "notes",
    "approved-by",
    "approvedBy",
    "ids",
    "name",
    "cwd",
    "yes",
    "path",
    "workspace",
    "description",
    "stack",
    "dryRun",
    "dry-run",
    "outDir",
    "x",
    "help",
];

const INIT: &[Arg] = &[
    Arg::positional("name", "Workspace name"),
    Arg::string("description", "Workspace description"),
    Arg::boolean("yes", "Accept defaults"),
];
const ADD_REPO: &[Arg] = &[
    Arg::positional("workspace", "Workspace name"),
    Arg::string("name", "Repo name").required(),
    Arg::string("path", "Repo path").required(),
    Arg::string("stack", "Stack"),
    Arg::string("description", "Description"),
];
const LINK: &[Arg] = &[
    Arg::positional("name", "Workspace name").optional(),
    Arg::string("cwd", "Directory"),
];
const ALIASED: &[Arg] = &[
    Arg::positional("first", "First").optional(),
    Arg::boolean("yes", "Yes").aliases(&["y"]),
    Arg::boolean("verbose", "Verbose").aliases(&["v"]),
    Arg::string("dry-run", "Dry run"),
    Arg::string("outDir", "Out dir").aliases(&["o", "out"]),
    Arg::string("cwd", "Cwd"),
];

fn arg_json(arg: &Arg) -> Json {
    json!({
        "name": arg.name,
        "type": match arg.kind {
            Kind::Positional => "positional",
            Kind::String => "string",
            Kind::Boolean => "boolean",
        },
        "required": arg.required,
        "alias": arg.aliases,
        "description": arg.description,
        "default": arg.default,
    })
}

fn tree_json(cmd: &Command) -> Json {
    json!({
        "name": cmd.name,
        "description": cmd.description,
        "version": cmd.version,
        "args": cmd.args.iter().map(arg_json).collect::<Vec<_>>(),
        "subs": cmd.subs.iter().map(tree_json).collect::<Vec<_>>(),
    })
}

fn value_json(value: Option<&Value>) -> Json {
    match value {
        None => Json::Null,
        Some(Value::Str(text)) => json!(text),
        Some(Value::Bool(b)) => json!(b),
    }
}

fn probes_json(parsed: &Parsed) -> Json {
    Json::Array(
        PROBES
            .iter()
            .map(|k| match *k {
                "_" => json!(parsed.positionals()),
                _ => value_json(parsed.get(k)),
            })
            .collect(),
    )
}

/// Every sequence of up to `depth` tokens of `vocabulary`, then `random` longer ones from a fixed
/// generator, so a failure reproduces.
fn matrix(vocabulary: &[&str], depth: usize, random: usize) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = vec![Vec::new()];
    let mut frontier: Vec<Vec<String>> = vec![Vec::new()];
    for _ in 0..depth {
        let mut next = Vec::new();
        for prefix in &frontier {
            for token in vocabulary {
                let mut item = prefix.clone();
                item.push((*token).to_owned());
                next.push(item);
            }
        }
        out.extend(next.iter().cloned());
        frontier = next;
    }
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    for _ in 0..random {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let len = 4 + usize::try_from((state >> 33) % 4).unwrap_or(0);
        let mut item = Vec::new();
        for _ in 0..len {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let pick = usize::try_from((state >> 33) % vocabulary.len() as u64).unwrap_or(0);
            item.push(vocabulary[pick].to_owned());
        }
        out.push(item);
    }
    out
}

const LEAF_TOKENS: &[&str] = &[
    "a",
    "b",
    "-x",
    "--",
    "--cwd",
    "--name",
    "--path",
    "--yes",
    "--yes=false",
    "--yes=true",
    "--no-yes",
    "--no-cwd",
    "--cwd=",
    "--name=X",
    "--path=-p",
    "-h",
    "-y",
    "-yv",
    "-oX",
    "-o",
    "-vo",
    "--dry-run",
    "--dryRun",
    "--dry-run=1",
    "--out-dir",
    "--outDir",
    "--out",
    "-",
    "",
    "--no-",
    "--no-name",
    "false",
    "--stack",
    "--description=x y",
    "--unknown",
    "--unknown=1",
    "--no-unknown",
    "--no-dry-run",
    "--no-out",
    "--no-o",
    "--no-y",
    "--=x",
    "---",
];

/// The shape of `master accept`: an optional positional, a repeated string flag, a hyphenated
/// one with a camelCase twin, and a boolean that is on by default.
const DEFAULTED: &[Arg] = &[
    Arg::positional("ids", "Ids").optional(),
    Arg::string("notes", "Notes"),
    Arg::string("approved-by", "Who"),
    Arg::boolean("fetch", "Fetch first").default_bool(true),
    Arg::boolean("json", "Json"),
    Arg::string("cwd", "Cwd"),
];

const DEFAULT_TOKENS: &[&str] = &[
    "S1",
    "S2",
    "--fetch",
    "--no-fetch",
    "--fetch=false",
    "--fetch=true",
    "--notes",
    "--notes=x",
    "--approved-by",
    "--approvedBy=user",
    "user",
    "--cwd",
    "--",
    "-x",
    "--json",
    "--no-json",
    "--no-approved-by",
    "--no-notes",
    "false",
];

#[test]
fn leaf_with_a_boolean_default_agrees_with_citty() {
    compare_parse_with(DEFAULTED, DEFAULT_TOKENS, "defaulted");
}

fn compare_parse(defs: &'static [Arg], label: &str) {
    compare_parse_with(defs, LEAF_TOKENS, label);
}

fn compare_parse_with(defs: &'static [Arg], tokens: &[&str], label: &str) {
    let argvs = matrix(tokens, 3, 6000);
    let mut mismatches = Vec::new();
    for chunk in argvs.chunks(4000) {
        let reply = NODE
            .ask(&json!({
                "kind": "parse",
                "args": defs.iter().map(arg_json).collect::<Vec<_>>(),
                "argvs": chunk,
                "probes": PROBES,
            }))
            .expect("node answers");
        let replies = reply.as_array().expect("an array of replies");
        assert_eq!(replies.len(), chunk.len());
        for (argv, expected) in chunk.iter().zip(replies) {
            let ours = match parse_args(argv, defs) {
                Ok(parsed) => json!({ "values": probes_json(&parsed) }),
                Err(error) => json!({ "error": error.0 }),
            };
            if &ours != expected && mismatches.len() < 8 {
                mismatches.push(format!("{argv:?}\n  citty {expected}\n  rust  {ours}"));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{label}: argv that differ from citty:\n{}",
        mismatches.join("\n")
    );
}

#[test]
fn init_like_leaf_agrees_with_citty() {
    compare_parse(INIT, "init");
}

#[test]
fn add_repo_like_leaf_agrees_with_citty() {
    compare_parse(ADD_REPO, "add-repo");
}

#[test]
fn link_like_leaf_agrees_with_citty() {
    compare_parse(LINK, "link");
}

#[test]
fn aliased_camel_and_kebab_leaf_agrees_with_citty() {
    compare_parse(ALIASED, "aliased");
}

/// The groups: one without args (the real `workspace`) and one with a string flag, so the value of
/// a flag before the subcommand is skipped.
const PLAIN_GROUP: Command = Command {
    name: "workspace",
    description: "Manage workspaces",
    version: None,
    args: &[],
    subs: &[
        Command {
            name: "init",
            description: "Create a workspace",
            version: None,
            args: INIT,
            subs: &[],
        },
        Command {
            name: "add-repo",
            description: "Register a repo",
            version: None,
            args: ADD_REPO,
            subs: &[],
        },
        Command {
            name: "link",
            description: "Link the repo",
            version: None,
            args: LINK,
            subs: &[],
        },
    ],
};
const FLAG_GROUP: Command = Command {
    name: "workspace",
    description: "Manage workspaces",
    version: None,
    args: &[
        Arg::string("cwd", "Directory"),
        Arg::boolean("yes", "Yes").aliases(&["y"]),
    ],
    subs: PLAIN_GROUP.subs,
};
const PLAIN_ROOT: Command = Command {
    name: "navori",
    description: "Multi-agent harness + SDD scaffolder",
    version: Some("9.9.9"),
    args: &[],
    subs: &[PLAIN_GROUP],
};
const FLAG_ROOT: Command = Command {
    name: "navori",
    description: "Multi-agent harness + SDD scaffolder",
    version: Some("9.9.9"),
    args: &[],
    subs: &[FLAG_GROUP],
};

const MAIN_TOKENS: &[&str] = &[
    "workspace",
    "link",
    "init",
    "add-repo",
    "nope",
    "",
    "--cwd",
    "--cwd=x",
    "-h",
    "--help",
    "--",
    "a",
    "--yes",
    "-y",
    "-x",
    "--no-cwd",
    "--name",
    "--path",
    "--name=X",
    "--no-yes",
];

fn compare_main(root: &'static Command, label: &str) {
    let argvs = matrix(MAIN_TOKENS, 3, 4000);
    let mut mismatches = Vec::new();
    for chunk in argvs.chunks(2000) {
        let reply = NODE
            .ask(&json!({
                "kind": "main",
                "tree": tree_json(root),
                "argvs": chunk,
                "probes": PROBES,
            }))
            .expect("node answers");
        let replies = reply.as_array().expect("an array of replies");
        assert_eq!(replies.len(), chunk.len());
        for (argv, expected) in chunk.iter().zip(replies) {
            let shown =
                |t: &Target<'_>| json!({ "cmd": t.cmd.name, "parent": t.parent.map(|p| p.name) });
            let ours = match run_main(root, argv, false) {
                Resolved::Help(target) => json!({
                    "kind": "help", "shown": shown(&target), "message": null, "ran": null,
                }),
                Resolved::Fail { target, message } => json!({
                    "kind": "fail", "shown": shown(&target), "message": message, "ran": null,
                }),
                Resolved::Run { cmd, args, .. } => json!({
                    "kind": "run", "shown": null, "message": null,
                    "ran": { "cmd": cmd.name, "values": probes_json(&args) },
                }),
            };
            if &ours != expected && mismatches.len() < 8 {
                mismatches.push(format!("{argv:?}\n  citty {expected}\n  rust  {ours}"));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{label}: argv that differ from runMain:\n{}",
        mismatches.join("\n")
    );
}

#[test]
fn run_main_agrees_with_citty_for_a_group_without_flags() {
    compare_main(&PLAIN_ROOT, "plain group");
}

#[test]
fn run_main_agrees_with_citty_for_a_group_with_value_flags() {
    compare_main(&FLAG_ROOT, "flag group");
}

const DEFAULT_ROOT: Command = Command {
    name: "navori",
    description: "Multi-agent harness + SDD scaffolder",
    version: Some("9.9.9"),
    args: &[],
    subs: &[Command {
        name: "master",
        description: "Master plan",
        version: None,
        args: &[],
        subs: &[Command {
            name: "accept",
            description: "Record a verdict",
            version: None,
            args: DEFAULTED,
            subs: &[],
        }],
    }],
};

#[test]
fn usage_agrees_with_citty() {
    for root in [&PLAIN_ROOT, &FLAG_ROOT, &DEFAULT_ROOT] {
        let mut stack: Vec<(Vec<&str>, &Command, Option<&Command>)> =
            vec![(Vec::new(), root, None)];
        while let Some((path, cmd, parent)) = stack.pop() {
            let reply = NODE
                .ask(&json!({ "kind": "usage", "tree": tree_json(root), "path": path }))
                .expect("node answers");
            let ours = render_usage(Target { cmd, parent }, false);
            assert_eq!(reply.as_str(), Some(ours.as_str()), "usage of {path:?}");
            for sub in cmd.subs {
                let mut next = path.clone();
                next.push(sub.name);
                stack.push((next, sub, Some(cmd)));
            }
        }
    }
}
