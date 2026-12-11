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
