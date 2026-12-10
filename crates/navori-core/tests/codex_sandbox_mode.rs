//! `codex.sandboxMode` in `.codex/config.toml`: born after the pinned TS, so the behaviour is pinned
//! here instead of by the oracle (the parity tests never generate the key).

use std::error::Error;

use navori_core::js_json;
use navori_core::render::codex_config::{CodexConfigToml, build_codex_config_toml};

type Check = Result<(), Box<dyn Error>>;

fn build(config: &str) -> Result<CodexConfigToml, Box<dyn Error>> {
    let config = js_json::parse(config).ok_or("config")?;
    build_codex_config_toml(&config, &[], "", 0, None, None).ok_or_else(|| "delegated".into())
}

fn warns(built: &CodexConfigToml, needle: &str) -> bool {
    built.warnings.iter().any(|w| w.contains(needle))
}

#[test]
fn without_the_key_the_render_keeps_danger_full_access_and_its_warning() -> Check {
    for config in ["{}", r#"{"codex":{}}"#, r#"{"codex":{"sandboxMode":null}}"#] {
        let built = build(config)?;
        assert!(
            built
                .body
                .starts_with("sandbox_mode = \"danger-full-access\"\n"),
            "{config}"
        );
        assert!(
            !built.body.contains("[sandbox_workspace_write]"),
            "{config}"
        );
        assert!(warns(&built, "danger-full-access"), "{config}");
    }
    Ok(())
}

#[test]
fn workspace_write_writes_the_table_with_the_network_off_and_drops_the_full_access_warning() -> Check
{
    let built = build(r#"{"codex":{"sandboxMode":"workspace-write"}}"#)?;
    assert!(
        built
            .body
            .starts_with("sandbox_mode = \"workspace-write\"\n")
    );
    assert!(
        built
            .body
            .contains("\n[sandbox_workspace_write]\nnetwork_access = false\n")
    );
    assert!(!built.body.contains("danger-full-access"));
    assert!(!warns(&built, "danger-full-access"));
    // The path-permissions caveat does not depend on the sandbox.
    assert!(warns(&built, "únicamente Bash"));
    Ok(())
}

#[test]
fn read_only_writes_no_table_and_no_full_access_warning() -> Check {
    let built = build(r#"{"codex":{"sandboxMode":"read-only"}}"#)?;
    assert!(built.body.starts_with("sandbox_mode = \"read-only\"\n"));
    assert!(!built.body.contains("[sandbox_workspace_write]"));
    assert!(!warns(&built, "danger-full-access"));
    Ok(())
}

#[test]
fn an_invalid_mode_falls_back_to_read_only_and_says_so() -> Check {
    for value in ["\"workspace_write\"", "\"\"", "true", "1", "[]"] {
        let built = build(&format!(r#"{{"codex":{{"sandboxMode":{value}}}}}"#))?;
        assert!(
            built.body.starts_with("sandbox_mode = \"read-only\"\n"),
            "{value}"
        );
        assert!(!built.body.contains("[sandbox_workspace_write]"), "{value}");
        assert!(warns(&built, "codex.sandboxMode no es válido"), "{value}");
        assert!(!warns(&built, "danger-full-access por defecto"), "{value}");
    }
    Ok(())
}

#[test]
fn deny_secret_reads_warns_that_codex_has_no_path_read_permission() -> Check {
    assert!(!warns(&build("{}")?, "denySecretReads"));
    assert!(!warns(
        &build(r#"{"permissions":{"denySecretReads":false}}"#)?,
        "denySecretReads"
    ));
    assert!(warns(
        &build(r#"{"permissions":{"denySecretReads":true}}"#)?,
        "denySecretReads"
    ));
    Ok(())
}
