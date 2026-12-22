//! `navori codex trust` with temp `CODEX_HOME`, `HOME` and backup root, and a fake `codex` on an
//! injected `PATH`: nothing here reads or writes the machine's real `~/.codex`, and no test
//! mutates the process environment.
#![cfg_attr(
    not(unix),
    allow(
        unused_imports,
        dead_code,
        reason = "Unix-only tests are gated, so their helpers are unused on Windows"
    )
)]
#![allow(clippy::expect_used, reason = "test assertions")]

#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::time::Instant;

use navori_core::render::codex_hooks::codex_hook_command;
use navori_core::render::context::Lang;

use super::*;
use crate::prompt::Scripted;

const CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["codex"],"language":"en"}"#;
const MONOREPO: &str = r#"{"name":"demo","preset":"custom","engines":["codex"],"language":"en","monorepo":{"enabled":true,"tool":"npm","workspaces":[{"name":"api","path":"apps/api"},{"name":"web","path":"apps/web"}],"workspaceHarness":"full"}}"#;

struct World {
    base: PathBuf,
    repo: PathBuf,
    codex_home: PathBuf,
    backups: PathBuf,
    bin: PathBuf,
}

#[cfg(unix)]
/// `body` at `path` as an executable that this process never held open for writing: parallel
/// tests fork, and a write descriptor open at that moment would make the exec fail with ETXTBSY.
fn install_executable(path: &Path, body: &str) {
    let staged = path.with_extension("staged");
    fs::write(&staged, body).expect("stage");
    let status = Command::new("/bin/cp")
        .arg(&staged)
        .arg(path)
        .status()
        .expect("cp");
    assert!(status.success());
    fs::remove_file(&staged).expect("unstage");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
}

impl World {
    fn new(name: &str, config: &str) -> Self {
        let base = fs::canonicalize(std::env::temp_dir())
            .expect("temp")
            .join(format!("navori-codex-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let bin = base.join("bin");
        fs::create_dir_all(&repo).expect("repo");
        fs::create_dir_all(&bin).expect("bin");
        let init = Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .expect("git init");
        assert!(init.success());
        fs::write(repo.join("navori.config.json"), config).expect("config");
        let world = Self {
            codex_home: base.join("codex-home"),
            backups: base.join("backups"),
            base,
            repo,
            bin,
        };
        world.render();
        world
    }

    fn env(&self) -> Env {
        Env {
            codex_home: Some(self.codex_home.clone().into_os_string()),
            home: Some(self.base.join("home")),
            backup_root: Ok(self.backups.clone()),
            path_var: Some(self.bin.clone().into_os_string()),
            stdin_tty: true,
            stdout_tty: true,
            colors: false,
            columns: 100,
            probe_timeout: Duration::from_secs(2),
            live: false,
            before_rename: Box::new(|| {}),
        }
    }

    fn global(&self) -> PathBuf {
        self.codex_home.join("config.toml")
    }

    fn targets(&self) -> Vec<Target> {
        let bytes = fs::read(self.repo.join("navori.config.json")).expect("read");
        let config = config::read(&bytes).expect("config");
        collect_targets(&self.repo, &config.data)
    }

    /// What `navori render` would write into every target's `.codex/config.toml`.
    fn render(&self) {
        for target in self.targets() {
            let hooks = hooks_for(&target).expect("hooks");
            let mut events: Vec<&str> = Vec::new();
            for hook in &hooks {
                if !events.contains(&hook.event.as_str()) {
                    events.push(&hook.event);
                }
            }
            let mut text = String::new();
            for event in events {
                for hook in hooks.iter().filter(|h| h.event == event) {
                    text.push_str(&format!("[[hooks.{event}]]\n"));
                    if let Some(matcher) = &hook.matcher {
                        text.push_str(&format!("matcher = {}\n", json(matcher)));
                    }
                    text.push_str(&format!("[[hooks.{event}.hooks]]\ntype = \"command\"\n"));
                    let command = codex_hook_command(hook, &target.ws_subpath);
                    text.push_str(&format!("command = {}\n", json(&command)));
                    text.push_str(&format!("timeout = {}\n", hook.timeout));
                    if let Some(message) = &hook.status_message {
                        text.push_str(&format!("statusMessage = {}\n", json(message)));
                    }
                }
            }
            let path = target.config_toml();
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(path, text).expect("write project toml");
        }
    }

    /// The trust state of every target against the global file, as the command reads it.
    fn states(&self) -> Vec<CodexTrustState> {
        let root = git_root(&self.repo).to_string_lossy().into_owned();
        self.targets()
            .iter()
            .map(|t| {
                read_codex_trust_state(
                    &root,
                    &t.config_toml().to_string_lossy(),
                    &hooks_for(t).expect("hooks"),
                    &self.global(),
                    &t.ws_subpath,
                )
                .expect("state")
            })
            .collect()
    }

    fn all_trusted(&self) -> bool {
        self.states()
            .iter()
            .all(|s| s.project_trusted && s.hooks.iter().all(|h| h.status == TrustStatus::Trusted))
    }

    fn run(&self, yes: bool, ask: &mut dyn Ask) -> Output {
        execute(yes, &self.repo, &self.env(), ask)
    }

    fn backups(&self) -> Vec<PathBuf> {
        match fs::read_dir(&self.backups) {
            Ok(entries) => entries.map(|e| e.expect("entry").path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn global_text(&self, text: &str) {
        fs::create_dir_all(&self.codex_home).expect("mkdir");
        fs::write(self.global(), text).expect("write global");
    }

    fn keys(&self) -> Vec<String> {
        self.states()
            .iter()
            .flat_map(|s| s.hooks.iter().map(|h| h.key.clone()))
            .collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn json(text: &str) -> String {
    serde_json::to_string(text).expect("json")
}

fn yes() -> Scripted {
    Scripted::new(vec![Ok(Answer::Picked(true))])
}

fn no_prompt() -> Scripted {
    Scripted::new(vec![])
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("meta").permissions().mode() & 0o777
}

/// An `Ask` that does something while the question is open, then answers yes.
struct Meanwhile(Box<dyn FnMut()>);

impl Ask for Meanwhile {
    fn confirm(&mut self, _: &str, _: bool) -> Result<Answer<bool>, PromptError> {
        (self.0)();
        Ok(Answer::Picked(true))
    }

    fn select(&mut self, _: &str, _: &[&str], _: usize) -> Result<Answer<usize>, PromptError> {
        Err(PromptError::NotInteractive)
    }
}

// --- approval --------------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn codex_trust_yes_flag_approves_backs_up_nothing_new_and_creates_0600() {
    let world = World::new("yesflag", CONFIG);
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert!(world.all_trusted());
    assert_eq!(mode(&world.global()), 0o600);
    assert!(world.backups().is_empty(), "no file existed, so no copy");
    assert!(out.stdout.contains("Written. Previous backup: "));
    assert!(out.stdout.contains("codex-config-"));
    assert!(out.stdout.contains("navori codex trust \u{2014} done"));
}

#[test]
fn codex_trust_answers_yes_after_the_question_with_default_no() {
    let world = World::new("yes", CONFIG);
    let mut ask = yes();
    let out = world.run(false, &mut ask);
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert_eq!(ask.confirm_defaults, [false], "Enter means no");
    assert_eq!(ask.asked, ["Approve these hooks in ~/.codex/config.toml?"]);
    assert!(world.all_trusted());
}

// Divergence: codex-trust-enter-is-no
#[test]
fn codex_trust_no_enter_and_ctrl_c_abort_with_exit_1_and_write_nothing() {
    for answer in [Answer::Picked(false), Answer::Cancelled] {
        let world = World::new("noanswer", CONFIG);
        let out = world.run(false, &mut Scripted::new(vec![Ok(answer)]));
        assert_eq!(out.code, 1);
        assert!(out.stdout.contains("Aborted \u{2014} nothing was written."));
        assert!(!world.global().exists());
        assert!(world.backups().is_empty());
    }
}

// Divergence: codex-trust-aborts-instead-of-guessing
#[test]
fn codex_trust_without_a_terminal_and_without_yes_aborts_before_asking() {
    for (stdin_tty, stdout_tty) in [(false, true), (true, false), (false, false)] {
        let world = World::new("notty", CONFIG);
        let mut env = world.env();
        env.stdin_tty = stdin_tty;
        env.stdout_tty = stdout_tty;
        let mut ask = no_prompt();
        let out = execute(false, &world.repo, &env, &mut ask);
        assert_eq!(out.code, 1);
        assert!(out.stdout.contains("No TTY and no --yes"));
        assert!(ask.asked.is_empty());
        assert!(!world.global().exists());
    }
    // `--yes` needs no terminal.
    let world = World::new("notty-yes", CONFIG);
    let mut env = world.env();
    env.stdin_tty = false;
    env.stdout_tty = false;
    assert_eq!(execute(true, &world.repo, &env, &mut no_prompt()).code, 0);
}

#[test]
fn codex_trust_a_prompt_that_cannot_ask_aborts_without_writing() {
    let world = World::new("cannotask", CONFIG);
    let out = world.run(false, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("No TTY and no --yes"));
    assert!(!world.global().exists());
}

#[test]
fn codex_trust_second_run_is_nothing_to_do_without_backup() {
    let world = World::new("idem", CONFIG);
    world.global_text("# mine\n");
    assert_eq!(world.run(true, &mut no_prompt()).code, 0);
    let after_first = fs::read(world.global()).expect("read");
    let backups = world.backups().len();
    assert_eq!(backups, 1);
    let out = world.run(false, &mut no_prompt());
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .contains("Everything is already approved \u{2014} nothing to write.")
    );
    assert_eq!(fs::read(world.global()).expect("read"), after_first);
    assert_eq!(world.backups().len(), backups);
}

#[cfg(unix)]
#[test]
fn codex_trust_keeps_foreign_bytes_comments_crlf_and_the_mode() {
    let world = World::new("foreign", CONFIG);
    let original = "# my comment\r\nmodel = \"gpt\"\r\n\r\n[other]\r\nk = 1 # trailing\r\n";
    world.global_text(original);
    fs::set_permissions(world.global(), fs::Permissions::from_mode(0o640)).expect("chmod");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0, "{}", out.stdout);
    let after = fs::read_to_string(world.global()).expect("read");
    assert!(after.starts_with(original), "foreign bytes moved:\n{after}");
    assert!(world.all_trusted());
    assert_eq!(mode(&world.global()), 0o640);
    let backups = world.backups();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(&backups[0]).expect("backup"), original);
    let name = backups[0].file_name().expect("name").to_string_lossy();
    assert!(name.starts_with("codex-config-") && name.ends_with(".toml"));
    assert!(!name.contains("-p"), "no pid suffix: {name}");
}

#[test]
fn codex_trust_edits_the_lines_of_a_table_the_user_already_had() {
    let world = World::new("existing", CONFIG);
    let keys = world.keys();
    world.global_text(&format!(
        "# keep\n[hooks.state.{}]\ntrusted_hash = \"old\"\nenabled = true\n",
        json(&keys[0])
    ));
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0, "{}", out.stdout);
    let after = fs::read_to_string(world.global()).expect("read");
    assert!(after.starts_with("# keep\n"));
    assert!(after.contains("enabled = true"));
    assert!(!after.contains("\"old\""));
    assert!(world.all_trusted());
}

// --- aborts ----------------------------------------------------------------------------------

#[test]
fn codex_trust_global_changed_during_the_question_aborts() {
    let world = World::new("race", CONFIG);
    world.global_text("a = 1\n");
    let path = world.global();
    let mut ask = Meanwhile(Box::new(move || {
        fs::write(&path, "a = 2\n").expect("concurrent write");
    }));
    let out = world.run(false, &mut ask);
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("changed since the confirmation"));
    assert_eq!(fs::read_to_string(world.global()).expect("read"), "a = 2\n");
    assert!(world.backups().is_empty());
}

#[test]
fn codex_trust_global_created_during_the_question_aborts() {
    let world = World::new("race-new", CONFIG);
    let (dir, path) = (world.codex_home.clone(), world.global());
    let mut ask = Meanwhile(Box::new(move || {
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(&path, "x = 1\n").expect("concurrent write");
    }));
    let out = world.run(false, &mut ask);
    assert_eq!(out.code, 1);
    assert_eq!(fs::read_to_string(world.global()).expect("read"), "x = 1\n");
    assert!(world.backups().is_empty());
}

#[test]
fn codex_trust_global_changed_after_the_temp_file_is_written_aborts_and_cleans_up() {
    let world = World::new("race-late", CONFIG);
    world.global_text("a = 1\n");
    let path = world.global();
    let mut env = world.env();
    env.before_rename = Box::new(move || {
        fs::write(&path, "a = 3\n").expect("concurrent write");
    });
    let out = execute(true, &world.repo, &env, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("changed since the confirmation"));
    assert_eq!(fs::read_to_string(world.global()).expect("read"), "a = 3\n");
    let leftovers: Vec<_> = fs::read_dir(&world.codex_home)
        .expect("dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(leftovers.len(), 1, "temp file left behind: {leftovers:?}");
}

#[test]
fn codex_trust_project_hooks_changed_during_the_question_abort() {
    let world = World::new("hooks-race", CONFIG);
    let project = world.repo.join(".codex").join("config.toml");
    let mut ask = Meanwhile(Box::new(move || {
        fs::write(&project, "# edited\n").expect("edit project");
    }));
    let out = world.run(false, &mut ask);
    assert_eq!(out.code, 1);
    assert!(
        out.stdout
            .contains("cambiaron durante la confirmaci\u{f3}n")
    );
    assert!(!world.global().exists());
    assert!(world.backups().is_empty());
}

#[test]
fn codex_trust_project_hooks_that_differ_from_the_render_abort_before_the_table() {
    let world = World::new("hooks-differ", CONFIG);
    fs::write(world.repo.join(".codex").join("config.toml"), "").expect("blank");
    let mut ask = no_prompt();
    let out = world.run(true, &mut ask);
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("difieren del render propuesto"));
    assert!(!out.stdout.contains("Codex hooks"), "nothing shown before");
    assert!(!world.global().exists());

    fs::remove_file(world.repo.join(".codex").join("config.toml")).expect("rm");
    let out = world.run(true, &mut ask);
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("difieren del render propuesto"));
}

// Divergence: codex-trust-aborts-instead-of-guessing
#[test]
fn codex_trust_unparseable_and_non_utf8_globals_are_invalid_results_and_stay_put() {
    for (name, bytes) in [
        ("garbage", b"this is = = not toml\n".to_vec()),
        ("latin1", b"# caf\xe9\n".to_vec()),
    ] {
        let world = World::new(&format!("invalid-{name}"), CONFIG);
        fs::create_dir_all(&world.codex_home).expect("mkdir");
        fs::write(world.global(), &bytes).expect("write");
        let out = world.run(true, &mut no_prompt());
        assert_eq!(out.code, 1, "{name}");
        assert!(out.stdout.contains("doesn't validate as TOML"), "{name}");
        assert_eq!(fs::read(world.global()).expect("read"), bytes);
        assert!(world.backups().is_empty());
    }
}

#[test]
fn codex_trust_a_table_the_edit_cannot_reach_is_an_invalid_result() {
    // The header-looking line sits inside a multiline string: the line edit would change the
    // user's string, the semantic check refuses it.
    let world = World::new("multiline", CONFIG);
    let keys = world.keys();
    let original = format!("note = \"\"\"\n[hooks.state.{}]\n\"\"\"\n", json(&keys[0]));
    world.global_text(&original);
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(out.stdout.contains("doesn't validate as TOML"));
    assert_eq!(fs::read_to_string(world.global()).expect("read"), original);
    assert!(world.backups().is_empty());
}

#[test]
fn codex_trust_a_backup_that_fails_writes_nothing() {
    let world = World::new("backup-fails", CONFIG);
    world.global_text("keep = true\n");
    // The backup root sits under a regular file.
    fs::write(world.base.join("blocker"), "").expect("blocker");
    let mut env = world.env();
    env.backup_root = Ok(world.base.join("blocker").join("backups"));
    let out = execute(true, &world.repo, &env, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("backup could not be made"));
    assert_eq!(
        fs::read_to_string(world.global()).expect("read"),
        "keep = true\n"
    );

    let mut env = world.env();
    env.backup_root = Err("no home".to_owned());
    let out = execute(true, &world.repo, &env, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert_eq!(
        fs::read_to_string(world.global()).expect("read"),
        "keep = true\n"
    );
}

#[test]
fn codex_trust_a_backup_never_overwrites_an_existing_file() {
    let world = World::new("backup-exists", CONFIG);
    world.global_text("keep = true\n");
    let root = world.backups.clone();
    let shown = read_snapshot(&world.global()).expect("snapshot");
    let target = root.join("taken.toml");
    fs::create_dir_all(&root).expect("mkdir");
    fs::write(&target, "mine").expect("write");
    assert!(back_up(&root, &target, &shown).is_err());
    assert_eq!(fs::read_to_string(&target).expect("read"), "mine");
}

#[test]
fn codex_trust_a_relative_codex_home_is_an_error_and_an_empty_one_is_unset() {
    let world = World::new("relative", CONFIG);
    let mut env = world.env();
    env.codex_home = Some("rel/dir".into());
    let out = execute(true, &world.repo, &env, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(
        out.stdout
            .contains("CODEX_HOME must be an absolute path (got 'rel/dir').")
    );
    assert!(!world.repo.join("rel").exists());

    let mut env = world.env();
    env.codex_home = Some(OsString::new());
    let home = world.base.join("home");
    assert_eq!(env.codex_home_dir(), Ok(home.join(".codex")));
    env.home = None;
    assert!(env.codex_home_dir().is_err());
}

// Divergence: codex-trust-invalid-config-notice
#[test]
fn codex_trust_config_and_engine_errors_abort_with_exit_1() {
    let world = World::new("noconfig", CONFIG);
    fs::remove_file(world.repo.join("navori.config.json")).expect("rm");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("No navori.config.json at "));

    fs::write(world.repo.join("navori.config.json"), "{ not json").expect("write");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(
        out.stdout
            .contains("navori.config.json no es una configuraci\u{f3}n v\u{e1}lida de navori.")
    );

    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#,
    )
    .expect("write");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(
        out.stdout
            .contains("No 'codex' engine configured at the root or in any workspace.")
    );
    assert!(!world.global().exists());
}

#[test]
fn codex_trust_the_texts_follow_the_config_language() {
    let world = World::new(
        "spanish",
        r#"{"name":"demo","preset":"custom","engines":["codex"],"language":"es"}"#,
    );
    let out = world.run(false, &mut Scripted::new(vec![Ok(Answer::Picked(false))]));
    assert_eq!(out.code, 1);
    assert!(
        out.stdout
            .contains("Abortado \u{2014} no se escribi\u{f3} nada.")
    );
    assert!(out.stdout.contains("0/"));
    assert!(out.stdout.contains("hook(s) ya aprobado(s)."));
}

// Divergence: codex-trust-aborts-instead-of-guessing
#[test]
fn codex_trust_plugin_hooks_that_cannot_be_planned_abort() {
    let manifest = r#"{"id":"hooked","name":"hooked","description":"d","version":"1.0.0","hooks":[{"event":"PreToolUse","command":"x.sh"}]}"#;
    let plugin = navori_core::render::plugins::plugin_from_manifest("hooked", manifest);
    let plugin = plugin.expect("a manifest with hooks loads");
    let bytes = CONFIG.as_bytes();
    let config = config::read(bytes).expect("config");
    assert!(matches!(
        hooks_from(&config.data, &[plugin]),
        Err(HooksError::PluginHooks)
    ));
}

// --- global file ------------------------------------------------------------------------------

// Divergence: codex-trust-symlinked-global-written-through
#[cfg(unix)]
#[test]
fn codex_trust_a_symlinked_global_is_written_through_and_stays_a_symlink() {
    let world = World::new("symlink", CONFIG);
    let dotfiles = world.base.join("dotfiles");
    fs::create_dir_all(&dotfiles).expect("mkdir");
    fs::create_dir_all(&world.codex_home).expect("mkdir");
    fs::write(dotfiles.join("codex.toml"), "# dotfiles\n").expect("write");
    fs::set_permissions(
        dotfiles.join("codex.toml"),
        fs::Permissions::from_mode(0o640),
    )
    .expect("chmod");
    symlink(dotfiles.join("codex.toml"), world.global()).expect("symlink");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert!(
        fs::symlink_metadata(world.global())
            .expect("meta")
            .file_type()
            .is_symlink()
    );
    let real = fs::read_to_string(dotfiles.join("codex.toml")).expect("read");
    assert!(real.starts_with("# dotfiles\n") && real.contains("trusted_hash"));
    assert_eq!(mode(&dotfiles.join("codex.toml")), 0o640);
    assert!(world.all_trusted());
    assert_eq!(world.backups().len(), 1);
}

#[cfg(unix)]
#[test]
fn codex_trust_dangling_directory_and_unreadable_globals_abort_before_the_prompt() {
    // Dangling symlink.
    let world = World::new("dangling", CONFIG);
    fs::create_dir_all(&world.codex_home).expect("mkdir");
    symlink(world.base.join("nowhere.toml"), world.global()).expect("symlink");
    let mut ask = no_prompt();
    let out = world.run(false, &mut ask);
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("Cannot read "));
    assert!(ask.asked.is_empty(), "aborts before the question");
    assert!(!world.base.join("nowhere.toml").exists());
    assert!(world.backups().is_empty());

    // A directory.
    let world = World::new("dir", CONFIG);
    fs::create_dir_all(world.global()).expect("mkdir");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("not a regular file"));
    assert!(world.global().is_dir());

    // No read permission (skipped where the tests run as a user that reads anyway).
    let world = World::new("eacces", CONFIG);
    world.global_text("secret = 1\n");
    fs::set_permissions(world.global(), fs::Permissions::from_mode(0o000)).expect("chmod");
    if fs::read(world.global()).is_err() {
        let out = world.run(true, &mut no_prompt());
        assert_eq!(out.code, 1);
        assert!(out.stdout.contains("Cannot read "));
        assert!(world.backups().is_empty());
    }
    fs::set_permissions(world.global(), fs::Permissions::from_mode(0o600)).expect("chmod");
}

#[test]
fn codex_trust_monorepo_approves_every_workspace_hook() {
    let world = World::new("monorepo", MONOREPO);
    let targets = world.targets();
    assert_eq!(
        targets.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(),
        [".", "apps/api", "apps/web"]
    );
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert!(world.all_trusted());
    let text = fs::read_to_string(world.global()).expect("read");
    for target in &targets {
        assert!(
            text.contains(&target.config_toml().to_string_lossy().into_owned()),
            "{} missing",
            target.label
        );
    }
    assert!(out.stdout.contains("apps/api") && out.stdout.contains("apps/web"));
    // A workspace's hooks changed on disk: nothing is approved at all.
    let world = World::new("monorepo-differs", MONOREPO);
    fs::write(world.repo.join("apps/web/.codex/config.toml"), "").expect("blank");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 1);
    assert!(!world.global().exists());
}

// --- probe ------------------------------------------------------------------------------------

#[cfg(unix)]
fn fake_codex(world: &World, body: &str) {
    install_executable(&world.bin.join("codex"), &format!("#!/bin/sh\n{body}\n"));
}

const WAIT_FOR_LIST: &str =
    "while IFS= read -r line; do case \"$line\" in *'\"id\":2'*) break;; esac; done";

#[test]
fn codex_trust_probe_missing_binary_is_skipped_and_exit_stays_0() {
    let world = World::new("probe-missing", CONFIG);
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .contains("Verification with 'codex app-server' skipped")
    );
}

#[cfg(unix)]
#[test]
fn codex_trust_probe_confirms_trusted_hooks() {
    let world = World::new("probe-ok", CONFIG);
    let keys = world.keys();
    let entries: Vec<String> = keys
        .iter()
        .map(|k| format!("{{\"key\":{},\"status\":\"Trusted\"}}", json(k)))
        .collect();
    fake_codex(
        &world,
        &format!(
            "{WAIT_FOR_LIST}\ncat <<'EOF'\n{{\"id\":2,\"result\":{{\"data\":[{{\"hooks\":[{}]}}]}}}}\nEOF",
            entries.join(",")
        ),
    );
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert!(
        out.stdout
            .contains("Codex confirms every navori hook is now approved.")
    );
}

#[cfg(unix)]
#[test]
fn codex_trust_probe_untrusted_hooks_warn_without_changing_the_exit_code() {
    let world = World::new("probe-untrusted", CONFIG);
    let keys = world.keys();
    let entries: Vec<String> = keys
        .iter()
        .map(|k| format!("{{\"key\":{},\"status\":\"Untrusted\"}}", json(k)))
        .collect();
    fake_codex(
        &world,
        &format!(
            "{WAIT_FOR_LIST}\ncat <<'EOF'\n{{\"id\":2,\"result\":[{}]}}\nEOF",
            entries.join(",")
        ),
    );
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0);
    assert!(out.stdout.contains(&format!(
        "Codex reports {} navori hook(s) still unapproved after the write.",
        keys.len()
    )));
}

#[cfg(unix)]
#[test]
fn codex_trust_probe_garbage_answers_are_skipped() {
    let world = World::new("probe-garbage", CONFIG);
    fake_codex(&world, "echo 'not json'; echo '{broken'; echo '{\"id\":7}'");
    let out = world.run(true, &mut no_prompt());
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .contains("Verification with 'codex app-server' skipped")
    );
}

#[cfg(unix)]
#[test]
fn codex_trust_probe_that_hangs_is_killed_at_the_deadline() {
    let world = World::new("probe-hung", CONFIG);
    let pidfile = world.base.join("probe.pid");
    fake_codex(
        &world,
        &format!("echo $$ > '{}'\nexec sleep 30", pidfile.display()),
    );
    let mut env = world.env();
    env.probe_timeout = Duration::from_millis(300);
    let started = Instant::now();
    let out = execute(true, &world.repo, &env, &mut no_prompt());
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .contains("Verification with 'codex app-server' skipped")
    );
    // Under load the deadline can fire before the fake codex writes its pid: then no child ran
    // long enough to outlive the run, and there is nothing left to check.
    let Ok(pid) = fs::read_to_string(&pidfile) else {
        return;
    };
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status()
        .expect("kill")
        .success();
    assert!(!alive, "the probe's child outlived the run");
}

#[test]
fn codex_trust_probe_reads_entries_at_any_depth_and_trusted_flag() {
    let value: serde_json::Value = serde_json::json!({
        "data": [{"hooks": [{"key": "a", "status": "Trusted"}, {"key": "b", "trusted": true}, {"key": "c"}]}],
        "other": {"key": 3}
    });
    let mut entries = Vec::new();
    extract_entries(&value, &mut entries);
    let flat: Vec<(&str, bool)> = entries
        .iter()
        .map(|e| (e.key.as_str(), e.trusted))
        .collect();
    assert_eq!(flat, [("a", true), ("b", true), ("c", false)]);
}

#[cfg(unix)]
#[test]
fn codex_trust_probe_ignores_a_directory_named_codex_and_non_executables() {
    let world = World::new("probe-notexec", CONFIG);
    fs::create_dir_all(world.bin.join("codex")).expect("dir");
    assert!(find_codex(Some(world.bin.as_os_str())).is_none());
    fs::remove_dir(world.bin.join("codex")).expect("rmdir");
    fs::write(world.bin.join("codex"), "#!/bin/sh\n").expect("write");
    fs::set_permissions(world.bin.join("codex"), fs::Permissions::from_mode(0o644)).expect("chmod");
    assert!(find_codex(Some(world.bin.as_os_str())).is_none());
    assert!(find_codex(None).is_none());
}

#[test]
fn codex_trust_texts_exist_in_both_languages() {
    for lang in [Lang::Es, Lang::En] {
        let tx = CodexTrust(lang);
        assert!(!tx.aborted().is_empty() && !tx.written("p").is_empty());
    }
}
