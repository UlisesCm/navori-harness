//! Unit tests of the setters with scripted answers: the questions, their defaults, cancel, the
//! invalid value and the delegations. The bytes against the TS are the oracle's.
#![allow(clippy::expect_used, reason = "test assertions")]

use super::*;
use crate::prompt::Scripted;

const CONFIG: &str = r#"{
  "name": "x",
  "version": "1.0.0",
  "engines": ["claude"],
  "preset": "custom",
  "language": "LANG",
  "branchBase": "main"EXTRA
}
"#;

/// A repo with `CONFIG` in `lang`.
struct World {
    base: PathBuf,
    repo: PathBuf,
}

fn world(name: &str, lang: &str, extra: &str) -> World {
    let base = std::env::temp_dir().join(format!("navori-cfg-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).expect("mkdir repo");
    let text = CONFIG.replace("LANG", lang).replace("EXTRA", extra);
    std::fs::write(repo.join("navori.config.json"), text).expect("write config");
    World { base, repo }
}

impl World {
    fn config(&self) -> String {
        std::fs::read_to_string(self.repo.join("navori.config.json")).expect("config")
    }

    /// Runs `configure <args>` over the repo; `None` is a delegation.
    fn run(&self, args: &[&str], ask: &mut dyn Ask) -> Option<Output> {
        let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
        let mut argv: Vec<OsString> = ["configure"].into_iter().map(OsString::from).collect();
        argv.extend(args.iter().map(OsString::from));
        argv.push("--cwd".into());
        argv.push(self.repo.clone().into_os_string());
        // A flag the entry does not declare never reaches the command: the manifest delegates.
        let (_, entry) = crate::dispatch(&manifest, &crate::parser::parse(&argv))?;
        execute(&argv, entry, &self.base, false, ask).ok()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn typed(text: &str) -> Result<Answer<String>, ()> {
    Ok(Answer::Picked(text.to_owned()))
}

// Covers: R2
#[test]
fn quality_gate_flags_write_the_pair_and_ask_nothing() {
    let world = world("gate-flags", "en", "");
    let mut ask = Scripted::new(vec![]);
    let out = world
        .run(
            &["quality-gate", "--fast", "bun fast", "--full", "bun full"],
            &mut ask,
        )
        .expect("native");
    assert_eq!(out.code, 0);
    assert!(ask.asked.is_empty());
    let config = world.config();
    assert!(config.starts_with("{\n  \"$schema\": \""), "{config}");
    assert!(
        config.contains(
            "\"qualityGate\": {\n    \"fast\": \"bun fast\",\n    \"full\": \"bun full\"\n  }"
        ),
        "{config}"
    );
    assert!(out.stdout.contains("qualityGate updated"), "{}", out.stdout);
    assert!(out.stdout.contains("└  Done"), "{}", out.stdout);
}

// Covers: R2
#[test]
fn quality_gate_asks_both_questions_with_the_ts_defaults() {
    let world = world("gate-ask", "es", "");
    let mut ask = Scripted::new(vec![]).with_texts(vec![typed("  bun a  "), typed("")]);
    let out = world
        .run(&["quality-gate", "--fast", "ignored"], &mut ask)
        .expect("native");
    assert_eq!(out.code, 0);
    assert_eq!(
        ask.asked,
        [
            "Comando del gate rápido (corre en el hook Stop)",
            "Comando del gate completo (corre antes de cerrar la sesión)"
        ]
    );
    // No gate yet: the suggestion of `tscCommandFor(null)`, then the trimmed fast answer.
    assert_eq!(
        ask.text_specs[0],
        (
            "pnpm tsc --noEmit".to_owned(),
            "pnpm tsc --noEmit".to_owned()
        )
    );
    assert_eq!(ask.text_specs[1], ("bun a".to_owned(), "bun a".to_owned()));
    let config = world.config();
    assert!(config.contains("\"fast\": \"bun a\""), "{config}");
    assert!(config.contains("\"full\": \"bun a\""), "{config}");
}

// Covers: R2
#[test]
fn quality_gate_defaults_come_from_the_current_gate() {
    let extra = r#",
  "qualityGate": { "fast": "old fast", "full": "old full" }"#;
    let world = world("gate-current", "en", extra);
    let mut ask = Scripted::new(vec![]).with_texts(vec![typed(""), typed("")]);
    world.run(&["quality-gate"], &mut ask).expect("native");
    assert_eq!(ask.text_specs[0].1, "old fast");
    assert_eq!(ask.text_specs[1].1, "old full");
    assert!(world.config().contains("\"full\": \"old full\""));
}

// Covers: R2
#[test]
fn a_blank_gate_answer_is_both_gates_required() {
    let world = world("gate-blank", "en", "");
    let before = world.config();
    let mut ask = Scripted::new(vec![]).with_texts(vec![typed("   "), typed("x")]);
    let out = world.run(&["quality-gate"], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .contains("└  Both fast and full commands are required"),
        "{}",
        out.stdout
    );
    assert_eq!(world.config(), before);
}

// Covers: R3
#[test]
fn cancel_at_any_question_leaves_the_config_and_exits_zero() {
    for (args, texts) in [
        (&["quality-gate"][..], vec![Ok(Answer::Cancelled)]),
        (&["quality-gate"], vec![typed("a"), Ok(Answer::Cancelled)]),
        (&["branch-base"], vec![Ok(Answer::Cancelled)]),
        (&["pr-target"], vec![Ok(Answer::Cancelled)]),
    ] {
        let world = world("cancel", "es", "");
        let before = world.config();
        let mut ask = Scripted::new(vec![]).with_texts(texts);
        let out = world.run(args, &mut ask).expect("native");
        assert_eq!(out.code, 0, "{args:?}");
        assert!(
            out.stdout.contains("└  Cancelado"),
            "{args:?}: {}",
            out.stdout
        );
        assert_eq!(world.config(), before, "{args:?}");
    }
    let world = world("cancel-select", "en", "");
    let before = world.config();
    let mut ask = Scripted::new(vec![]).with_selects(vec![Ok(Answer::Cancelled)]);
    let out = world.run(&["language"], &mut ask).expect("native");
    assert_eq!((out.code, out.stdout.contains("└  Cancelled")), (0, true));
    assert_eq!(world.config(), before);
}

// Covers: R2
#[test]
fn language_positional_writes_and_speaks_the_previous_language() {
    let world = world("lang-pos", "es", "");
    let mut ask = Scripted::new(vec![]);
    let out = world.run(&["language", "en"], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert!(ask.asked.is_empty());
    assert!(world.config().contains("\"language\": \"en\""));
    assert!(out.stdout.contains("language → en"), "{}", out.stdout);
    assert!(
        out.stdout
            .contains("volver a renderizar los bloques managed"),
        "{}",
        out.stdout
    );
}

// Covers: R2
#[test]
fn language_select_starts_on_the_current_language() {
    let world = world("lang-ask", "en", "");
    let mut ask = Scripted::new(vec![]).with_selects(vec![Ok(Answer::Picked(0))]);
    let out = world.run(&["language"], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert_eq!(ask.select_defaults, [1]);
    assert_eq!(
        ask.offered[0],
        [
            "Spanish (default — full coverage)",
            "English (limited — falls back to Spanish)"
        ]
    );
    assert!(world.config().contains("\"language\": \"es\""));
}

// Covers: R2
#[test]
fn an_invalid_language_cancels_without_writing_and_exits_zero() {
    let world = world("lang-bad", "en", "");
    let before = world.config();
    let mut ask = Scripted::new(vec![]);
    let out = world.run(&["language", "fr"], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .contains("└  Invalid language 'fr'. Must be 'es' or 'en'."),
        "{}",
        out.stdout
    );
    assert_eq!(world.config(), before);
}

// Covers: R2
#[test]
fn branch_base_trims_the_positional_and_asks_when_blank() {
    let world = world("branch", "en", "");
    let mut ask = Scripted::new(vec![]);
    let out = world
        .run(&["branch-base", "  develop "], &mut ask)
        .expect("native");
    assert_eq!(out.code, 0);
    assert!(world.config().contains("\"branchBase\": \"develop\""));
    assert!(
        out.stdout.contains("branchBase → develop"),
        "{}",
        out.stdout
    );

    let mut ask = Scripted::new(vec![]).with_texts(vec![typed("")]);
    world.run(&["branch-base", "  "], &mut ask).expect("native");
    assert_eq!(
        ask.text_specs[0],
        ("develop".to_owned(), "develop".to_owned())
    );
    assert!(world.config().contains("\"branchBase\": \"develop\""));
}

// Covers: R2
#[test]
fn a_blank_branch_is_branch_required() {
    let world = world("branch-blank", "es", "");
    let before = world.config();
    let mut ask = Scripted::new(vec![]).with_texts(vec![typed("  ")]);
    let out = world.run(&["branch-base"], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .contains("└  El nombre de la rama no puede estar vacío"),
        "{}",
        out.stdout
    );
    assert_eq!(world.config(), before);
}

// Covers: R2
#[test]
fn pr_target_notes_when_it_equals_the_base() {
    let world = world("pr-same", "en", "");
    let mut ask = Scripted::new(vec![]);
    let out = world.run(&["pr-target", "main"], &mut ask).expect("native");
    assert!(out.stdout.contains("prTarget → main"), "{}", out.stdout);
    assert!(
        out.stdout
            .contains("Same as branchBase — PRs still target main."),
        "{}",
        out.stdout
    );
    let out = world.run(&["pr-target", "dev"], &mut ask).expect("native");
    assert!(!out.stdout.contains("Same as branchBase"), "{}", out.stdout);
    // The next question falls back to the current prTarget, then to the base.
    let mut ask = Scripted::new(vec![]).with_texts(vec![typed("")]);
    world.run(&["pr-target"], &mut ask).expect("native");
    assert_eq!(ask.text_specs[0].1, "dev");
}

// Covers: R2
#[test]
fn workspace_sets_removes_and_asks_with_default_no() {
    let world = world("ws", "en", "");
    let mut ask = Scripted::new(vec![]);
    let out = world
        .run(&["workspace", " acme "], &mut ask)
        .expect("native");
    assert_eq!(out.code, 0);
    assert!(world.config().contains("\"workspace\": \"acme\""));
    assert!(out.stdout.contains("workspace → acme"), "{}", out.stdout);

    // No: nothing changes.
    let before = world.config();
    let mut ask = Scripted::new(vec![Ok(Answer::Picked(false))]);
    let out = world.run(&["workspace"], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert_eq!(ask.confirm_defaults, [false]);
    assert!(ask.asked[0].starts_with("Remove workspace association 'acme'?"));
    assert!(out.stdout.contains("└  Aborted"), "{}", out.stdout);
    assert_eq!(world.config(), before);

    // Yes drops the key.
    let mut ask = Scripted::new(vec![Ok(Answer::Picked(true))]);
    let out = world.run(&["workspace"], &mut ask).expect("native");
    assert!(
        out.stdout.contains("Workspace association removed"),
        "{}",
        out.stdout
    );
    assert!(!world.config().contains("workspace"));

    // None left.
    let out = world
        .run(&["workspace"], &mut Scripted::new(vec![]))
        .expect("native");
    assert!(
        out.stdout
            .contains("└  No workspace associated. Nothing to remove."),
        "{}",
        out.stdout
    );
}

// Covers: R2
#[test]
fn workspace_yes_removes_without_asking() {
    let world = world("ws-yes", "es", ",\n  \"workspace\": \"acme\"");
    let mut ask = Scripted::new(vec![]);
    let out = world
        .run(&["workspace", "--yes"], &mut ask)
        .expect("native");
    assert_eq!(out.code, 0);
    assert!(ask.asked.is_empty());
    assert!(!world.config().contains("workspace"));
    assert!(
        out.stdout
            .contains("Listo. Los archivos renderizados no cambiaron."),
        "{}",
        out.stdout
    );
}

// Covers: R4
#[test]
fn without_a_terminal_every_question_exits_one_naming_its_answer() {
    for (args, names, extra) in [
        (&["quality-gate"][..], "--fast <cmd> --full <cmd>", ""),
        (&["language"], "<es|en>", ""),
        (&["branch-base"], "<branch>", ""),
        (&["pr-target"], "<branch>", ""),
        (&["workspace"], "--yes", ",\n  \"workspace\": \"acme\""),
    ] {
        let world = world("noterm", "en", extra);
        let before = world.config();
        let out = world
            .run(args, &mut Scripted::new(vec![Err(())]))
            .expect("native");
        assert_eq!(out.code, 1, "{args:?}");
        assert!(out.stdout.contains(names), "{args:?}: {}", out.stdout);
        assert_eq!(world.config(), before, "{args:?}");
    }
}

// Covers: R5
#[test]
fn a_missing_directory_or_config_is_the_tss_error_on_stderr() {
    let world = world("errors", "en", "");
    let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
    let missing = world.base.join("nope");
    let argv: Vec<OsString> = ["configure", "language", "en", "--cwd"]
        .iter()
        .map(OsString::from)
        .chain([missing.clone().into_os_string()])
        .collect();
    let (_, entry) = crate::dispatch(&manifest, &crate::parser::parse(&argv)).expect("entry");
    let out = execute(&argv, entry, &world.base, false, &mut Scripted::new(vec![])).expect("out");
    assert_eq!(out.code, 1);
    assert_eq!(
        out.stderr,
        format!("navori: Directory not found: {}\n", missing.display())
    );
    assert!(out.stdout.is_empty());

    std::fs::remove_file(world.repo.join("navori.config.json")).expect("rm");
    let out = world
        .run(&["language", "en"], &mut Scripted::new(vec![]))
        .expect("native");
    assert_eq!(out.code, 1);
    assert_eq!(
        out.stderr,
        format!(
            "navori: No navori.config.json at {}. Run 'navori init' first.\n",
            world.repo.join("navori.config.json").display()
        )
    );
}

// Covers: B1
#[test]
fn an_invalid_config_or_argv_is_delegated_before_any_question() {
    let world = world("delegate", "en", "");
    let mut ask = Scripted::new(vec![]);
    for args in [
        &["language", "en", "es"][..],
        &["quality-gate", "positional"],
        &["quality-gate", "--fast="],
        &["branch-base", "--yes"],
        &["workspace", "--yes=1"],
    ] {
        assert!(world.run(args, &mut ask).is_none(), "{args:?}");
    }
    std::fs::write(world.repo.join("navori.config.json"), r#"{"name":1}"#).expect("write");
    assert!(world.run(&["branch-base"], &mut ask).is_none());
    assert!(ask.asked.is_empty());
}

fn picked(values: &[&str]) -> Result<Answer<Vec<String>>, ()> {
    Ok(Answer::Picked(
        values.iter().map(|v| (*v).to_owned()).collect(),
    ))
}

const PLUGINS: &str = ",\n  \"plugins\": {\n    \"engram\": { \"enabled\": true },\n    \"gh\": { \"enabled\": true },\n    \"legacy\": { \"enabled\": false }\n  }";

// Covers: R3
#[test]
fn plugins_offers_the_bundled_ones_and_writes_enabled_flags() {
    let world = world("plugins", "en", PLUGINS);
    let mut ask = Scripted::new(vec![]).with_multis(vec![picked(&["engram", "tgrep"])]);
    let out = world.run(&["plugins"], &mut ask).expect("native");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(ask.asked, ["Plugins enabled in this repo"]);
    assert_eq!(
        ask.multi_specs,
        [(vec!["engram".into(), "gh".into()], false)]
    );
    assert!(ask.offered[0].contains(&"Engram persistent memory (engram)".to_owned()));
    assert!(ask.hints[0].iter().all(Option::is_some));
    let config = world.config();
    assert!(
        config.contains(
            "\"plugins\": {\n    \"engram\": {\n      \"enabled\": true\n    },\n    \"gh\": {\n      \"enabled\": false\n    },\n    \"legacy\": {\n      \"enabled\": false\n    },\n    \"tgrep\": {\n      \"enabled\": true\n    }\n  }"
        ),
        "{config}"
    );
    assert!(out.stdout.contains("◆  Enabled: tgrep"), "{}", out.stdout);
    assert!(out.stdout.contains("▲  Disabled: gh"), "{}", out.stdout);
    assert!(
        out.stdout
            .contains("└  Run 'navori render --apply' or 'navori sync' to apply."),
        "{}",
        out.stdout
    );
}

// Covers: R3
#[test]
fn plugins_keeps_engram_on_and_says_so() {
    let world = world("plugins-engram", "es", PLUGINS);
    let mut ask = Scripted::new(vec![]).with_multis(vec![picked(&["gh"])]);
    let out = world.run(&["plugins"], &mut ask).expect("native");
    assert!(
        out.stdout
            .contains("▲  engram siempre está activo con navori — se mantuvo habilitado."),
        "{}",
        out.stdout
    );
    assert!(
        world
            .config()
            .contains("\"engram\": {\n      \"enabled\": true\n    }")
    );
    assert!(!out.stdout.contains("Deshabilitados"), "{}", out.stdout);
}

// Covers: R3
#[test]
fn plugins_without_changes_is_an_info_and_still_writes() {
    let world = world("plugins-same", "en", PLUGINS);
    let mut ask = Scripted::new(vec![]).with_multis(vec![picked(&["engram", "gh"])]);
    let out = world.run(&["plugins"], &mut ask).expect("native");
    assert!(out.stdout.contains("●  No changes"), "{}", out.stdout);
    assert!(world.config().starts_with("{\n  \"$schema\""));
}

// Covers: R3
#[test]
fn engines_is_required_and_starts_on_the_current_engines() {
    let world = world("engines", "en", "");
    let mut ask = Scripted::new(vec![]).with_multis(vec![picked(&["codex", "claude"])]);
    let out = world.run(&["engines"], &mut ask).expect("native");
    assert_eq!(ask.multi_specs, [(vec!["claude".into()], true)]);
    assert_eq!(ask.asked, ["Target engines"]);
    assert_eq!(ask.offered[0][0], "Claude Code (.claude/)");
    assert!(
        world
            .config()
            .contains("\"engines\": [\n    \"codex\",\n    \"claude\"\n  ]"),
        "{}",
        world.config()
    );
    assert!(
        out.stdout.contains("◆  engines → codex, claude"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("└  Done"), "{}", out.stdout);
}

// Covers: R3
#[test]
fn blocks_preserves_unknown_ids_and_empty_deletes_the_key() {
    let world = world(
        "blocks",
        "en",
        ",\n  \"blocks\": { \"exclude\": [\"sdd\", \"future\", \"sdd\"] }",
    );
    let mut ask = Scripted::new(vec![]).with_multis(vec![picked(&["orquestacion"])]);
    let out = world.run(&["blocks"], &mut ask).expect("native");
    assert_eq!(ask.multi_specs, [(vec!["sdd".into()], false)]);
    assert_eq!(ask.offered[0], ["orquestacion", "sdd"]);
    assert!(
        world
            .config()
            .contains("\"blocks\": {\n    \"exclude\": [\n      \"orquestacion\",\n      \"future\"\n    ]\n  }"),
        "{}",
        world.config()
    );
    assert!(
        out.stdout
            .contains("◆  blocks.exclude → orquestacion, future"),
        "{}",
        out.stdout
    );
    // Nothing excluded and nothing unknown: the key goes.
    let world = world_with_blocks_only_known();
    let mut ask = Scripted::new(vec![]).with_multis(vec![picked(&[])]);
    let out = world.run(&["blocks"], &mut ask).expect("native");
    assert!(!world.config().contains("blocks"), "{}", world.config());
    assert!(
        out.stdout
            .contains("●  blocks.exclude cleared — all Core blocks render"),
        "{}",
        out.stdout
    );
}

fn world_with_blocks_only_known() -> World {
    world(
        "blocks-clear",
        "en",
        ",\n  \"blocks\": { \"exclude\": [\"sdd\"] }",
    )
}

// Covers: R3
#[test]
fn multiselect_cancel_leaves_the_config_and_exits_zero() {
    for sub in ["plugins", "engines", "blocks"] {
        let world = world("multi-cancel", "en", "");
        let before = world.config();
        let mut ask = Scripted::new(vec![]).with_multis(vec![Ok(Answer::Cancelled)]);
        let out = world.run(&[sub], &mut ask).expect("native");
        assert_eq!(out.code, 0, "{sub}");
        assert!(out.stdout.contains("└  Cancelled"), "{sub}: {}", out.stdout);
        assert_eq!(world.config(), before, "{sub}");
    }
}

// Covers: R4
#[test]
fn the_multiselects_without_a_terminal_say_the_subcommand_needs_one() {
    for sub in ["plugins", "engines", "blocks"] {
        let world = world("multi-noterm", "en", "");
        let before = world.config();
        let out = world
            .run(&[sub], &mut Scripted::new(vec![]))
            .expect("native");
        assert_eq!(out.code, 1, "{sub}");
        assert!(
            out.stdout
                .contains(&format!("'configure {sub}' needs a terminal")),
            "{sub}: {}",
            out.stdout
        );
        assert_eq!(world.config(), before, "{sub}");
    }
}

// Covers: R2
#[test]
fn the_intro_and_dim_messages_are_painted_on_a_colour_terminal() {
    assert_eq!(
        crate::clack::brand(true, "configure blocks"),
        "\x1b[1m\x1b[36mnavori\x1b[39m\x1b[22m \x1b[2mconfigure blocks\x1b[22m"
    );
    assert_eq!(
        crate::clack::brand(false, "configure blocks"),
        "navori configure blocks"
    );
    let world = world("paint", "en", "");
    let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
    let argv: Vec<OsString> = ["configure", "pr-target", "main", "--cwd"]
        .into_iter()
        .map(OsString::from)
        .chain([world.repo.clone().into_os_string()])
        .collect();
    let (_, entry) = crate::dispatch(&manifest, &crate::parser::parse(&argv)).expect("entry");
    let out = execute(&argv, entry, &world.base, true, &mut Scripted::new(vec![]))
        .unwrap_or_else(|_| panic!("native"));
    assert!(
        out.stdout.starts_with(
            "┌  \x1b[1m\x1b[36mnavori\x1b[39m\x1b[22m \x1b[2mconfigure pr-target\x1b[22m\n"
        ),
        "{:?}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("\x1b[2mSame as branchBase — PRs still target main.\x1b[22m"),
        "{:?}",
        out.stdout
    );
}

// --- migrate (spec 0079 M4): the questions, with scripted answers -------------------------------

const CLASH_MODELS: &str = r#"{"name":"g","preset":"custom","engines":["claude"],"language":"en","models":{"researcher":"opus","explorer":"haiku"},"harness":{"researcher":true,"explorer":false}}"#;

/// A repo with `config` and a backup root beside it.
struct Migrate {
    base: PathBuf,
    repo: PathBuf,
}

fn migrate_world(name: &str, config: &str) -> Migrate {
    let base = std::env::temp_dir().join(format!("navori-mig-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    std::fs::write(repo.join("navori.config.json"), config).expect("config");
    Migrate { base, repo }
}

impl Migrate {
    fn config(&self) -> String {
        std::fs::read_to_string(self.repo.join("navori.config.json")).expect("config")
    }

    fn backups(&self) -> usize {
        std::fs::read_dir(self.base.join("backups")).map_or(0, Iterator::count)
    }

    /// `configure migrate <args>`; `None` is a delegation.
    fn run(&self, args: &[&str], ask: &mut dyn Ask) -> Option<Output> {
        let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
        let mut argv: Vec<OsString> = ["configure", "migrate"]
            .into_iter()
            .map(OsString::from)
            .collect();
        argv.extend(args.iter().map(OsString::from));
        argv.push("--cwd".into());
        argv.push(self.repo.clone().into_os_string());
        let (_, entry) = crate::dispatch(&manifest, &crate::parser::parse(&argv))?;
        let host = migrate::Host {
            home: Some(self.base.join("home")),
            root: Ok(self.base.join("backups")),
        };
        migrate::execute(&argv, entry, &self.base, false, ask, &host).ok()
    }
}

impl Drop for Migrate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn pick(index: usize) -> Result<Answer<usize>, ()> {
    Ok(Answer::Picked(index))
}

// Covers: R5
#[test]
fn migrate_asks_each_decision_with_json_labels_and_keeps_the_json_type() {
    let world = migrate_world("ask", CLASH_MODELS);
    // Sections run harness, models, effort: pick the second candidate of each.
    let mut ask =
        Scripted::new(vec![Ok(Answer::Picked(true))]).with_selects(vec![pick(1), pick(1)]);
    let out = world.run(&[], &mut ask).expect("native");
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert_eq!(
        ask.asked,
        [
            "Two retired keys map to harness.scout. Which value wins?",
            "Two retired keys map to models.scout. Which value wins?",
            "Rewrite navori.config.json with 4 change(s)?",
        ]
    );
    assert_eq!(
        ask.offered,
        [
            vec!["true (harness.researcher)", "false (harness.explorer)"],
            vec![
                "\"opus\" (models.researcher)",
                "\"haiku\" (models.explorer)"
            ],
        ]
    );
    assert_eq!(ask.select_defaults, [0, 0]);
    assert_eq!(ask.confirm_defaults, [true]);
    let config = world.config();
    assert!(config.contains("\"scout\": \"haiku\""), "{config}");
    assert!(
        config.contains("\"scout\": false"),
        "a boolean stays a boolean: {config}"
    );
    assert_eq!(world.backups(), 1);
}

// Covers: R5
#[test]
fn migrate_cancel_exits_zero_and_writes_nothing() {
    let world = migrate_world("cancel", CLASH_MODELS);
    let mut ask = Scripted::new(vec![]).with_selects(vec![pick(0), Ok(Answer::Cancelled)]);
    let out = world.run(&[], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert!(out.stdout.ends_with("└  Cancelled\n\n"), "{:?}", out.stdout);
    assert_eq!(world.config(), CLASH_MODELS);
    assert_eq!(world.backups(), 0);
}

// Covers: R5
#[test]
fn migrate_declining_the_confirmation_aborts_without_a_backup() {
    let world = migrate_world(
        "decline",
        r#"{"name":"g","preset":"custom","engines":["claude"],"language":"en","models":{"leader":"opus"}}"#,
    );
    for answer in [Ok(Answer::Picked(false)), Ok(Answer::Cancelled)] {
        let mut ask = Scripted::new(vec![answer]);
        let out = world.run(&[], &mut ask).expect("native");
        assert_eq!(out.code, 0);
        assert!(out.stdout.contains("└  Aborted"), "{:?}", out.stdout);
    }
    assert!(world.config().contains("leader"));
    assert_eq!(world.backups(), 0);
}

// Covers: R5
#[test]
fn migrate_dry_run_still_asks_the_decisions_and_never_writes() {
    let world = migrate_world("dry", CLASH_MODELS);
    let mut ask = Scripted::new(vec![]).with_selects(vec![pick(0), pick(0)]);
    let out = world.run(&["--dry-run"], &mut ask).expect("native");
    assert_eq!(out.code, 0);
    assert_eq!(ask.asked.len(), 2, "no confirmation under --dry-run");
    assert!(
        out.stdout.contains("Dry-run: nothing was written."),
        "{}",
        out.stdout
    );
    assert_eq!(world.config(), CLASH_MODELS);
    assert_eq!(world.backups(), 0);
}

// Covers: R5
#[test]
fn migrate_yes_prints_the_plan_then_the_pending_decision_and_exits_one() {
    let world = migrate_world("yes", CLASH_MODELS);
    let mut ask = Scripted::new(vec![]);
    let out = world
        .run(&["--yes", "--dry-run"], &mut ask)
        .expect("native");
    assert_eq!(out.code, 1);
    assert!(ask.asked.is_empty());
    assert!(
        out.stdout
            .contains("Still undecided: harness.scout, models.scout."),
        "{}",
        out.stdout
    );
    assert_eq!(world.config(), CLASH_MODELS);
}

// Covers: R6
#[test]
fn migrate_a_decision_that_would_not_validate_is_the_tss_before_the_first_question() {
    // `models.explorer` is not a model: choosing it fails `writeConfig`, so the run never asks.
    let config = CLASH_MODELS.replace("\"haiku\"", "\"nope\"");
    let world = migrate_world("badcandidate", &config);
    let mut ask = Scripted::new(vec![]).with_selects(vec![pick(0), pick(0)]);
    assert!(world.run(&[], &mut ask).is_none());
    assert!(ask.asked.is_empty());
    assert_eq!(world.config(), config);
    assert_eq!(world.backups(), 0);
}

// Covers: R5
#[test]
fn migrate_a_changed_file_after_the_plan_is_an_error_and_nothing_is_written() {
    // The plan is computed once; a file that changes before the write is left alone.
    let world = migrate_world(
        "race",
        r#"{"name":"g","preset":"custom","engines":["claude"],"language":"en","models":{"leader":"opus"}}"#,
    );
    struct Race<'a>(&'a Migrate);
    impl Ask for Race<'_> {
        fn confirm(&mut self, _: &str, _: bool) -> Result<Answer<bool>, PromptError> {
            std::fs::write(self.0.repo.join("navori.config.json"), "changed").expect("write");
            Ok(Answer::Picked(true))
        }
        fn select(&mut self, _: &str, _: &[&str], _: usize) -> Result<Answer<usize>, PromptError> {
            Err(PromptError::NotInteractive)
        }
    }
    let out = world.run(&[], &mut Race(&world)).expect("native");
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("the file changed while migrating"),
        "{}",
        out.stderr
    );
    assert_eq!(world.config(), "changed");
}

// Covers: R5
#[test]
fn migrate_reads_a_top_level_non_object_as_a_clean_config_and_writes_nothing() {
    for text in ["[]\n", "\"x\"\n", "7\n", "true\n"] {
        let world = migrate_world("non-object", text);
        let out = world
            .run(&["--yes"], &mut Scripted::new(vec![]))
            .expect("native");
        assert_eq!(out.code, 0, "{text}: {}", out.stdout);
        assert_eq!(world.config(), text, "the config is untouched");
        assert_eq!(world.backups(), 0, "{text}");
    }
}
