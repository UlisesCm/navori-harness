//! A10: the copy-destination guard decides the same for every spelling of the project path.
//! The Unix `/proj` row is the reference; each Windows form (`C:\proj`, `C:/proj`, `/c/proj` on a
//! Windows host, `\\?\C:\proj`) must match it, in the Rust twin and in the real shell partial.

use navori_hooks::hooks::guard_destructive::copy_dest::{CopyDest, Inputs, verdict};

const OWNED: &str = ".claude/hooks/guard.sh\n.claude/settings.json";

/// The Rust verdict of `live` when the project is `root` (also the payload cwd and `PWD`).
fn decide(root: &str, live: &str, windows_host: bool) -> CopyDest {
    verdict(
        live,
        &Inputs {
            root,
            cwd: root,
            pwd: root,
            owned: OWNED,
            windows_host,
        },
    )
}

/// One project spelling, whether it is an MSYS root on a Windows host, and how a path below it reads.
struct Form {
    root: &'static str,
    windows_host: bool,
    target: &'static str,
}

const FORMS: [Form; 5] = [
    Form {
        root: "/proj",
        windows_host: false,
        target: "/proj/.claude/hooks/guard.sh",
    },
    Form {
        root: r"C:\proj",
        windows_host: false,
        target: r"C:\proj\.claude\hooks\guard.sh",
    },
    Form {
        root: "C:/proj",
        windows_host: false,
        target: "C:/proj/.claude/hooks/guard.sh",
    },
    Form {
        root: "/c/proj",
        windows_host: true,
        target: "/c/proj/.claude/hooks/guard.sh",
    },
    Form {
        root: r"\\?\C:\proj",
        windows_host: false,
        target: r"\\?\C:\proj\.claude\hooks\guard.sh",
    },
];

/// Every (root, windows host, command) the parity checks run, shell and Rust alike.
#[cfg(unix)]
fn cases() -> Vec<(String, bool, String)> {
    let mut out = Vec::new();
    for form in &FORMS {
        // Each root also runs on a Windows host (a fake `uname` printing MINGW64 on the shell's PATH).
        for host in [form.windows_host, true] {
            // Quoted: an unquoted backslash is bash's own escape, never a path separator.
            for live in [
                format!("cp /tmp/x '{}'", form.target),
                "cp /tmp/x .claude/hooks/guard.sh".to_owned(),
                "cp /tmp/x notes.txt".to_owned(),
            ] {
                let row = (form.root.to_owned(), host, live);
                if !out.contains(&row) {
                    out.push(row);
                }
            }
        }
    }
    // A destination spelled differently from the root.
    for (root, host, target) in [
        ("C:/proj", false, "/c/proj/.claude/hooks/guard.sh"),
        ("/c/proj", true, "C:/proj/.claude/hooks/guard.sh"),
        (r"C:\proj", false, "C:/proj/.claude/hooks/guard.sh"),
        (r"C:\proj", false, r"\\?\C:\proj\.claude\hooks\guard.sh"),
        ("C:/proj", false, "c:/PROJ/.claude/hooks/guard.sh"),
        // A Unix `/c/proj` is an ordinary directory: `C:/proj` is another path.
        ("/c/proj", false, "C:/proj/.claude/hooks/guard.sh"),
    ] {
        out.push((root.to_owned(), host, format!("cp /tmp/x '{target}'")));
    }
    out
}

#[test]
fn deny_parity_a_copy_onto_an_owned_path_is_denied_in_every_path_form() {
    let failures: Vec<&str> = FORMS
        .iter()
        .filter(|form| {
            let live = format!("cp /tmp/x '{}'", form.target);
            decide(form.root, &live, form.windows_host) != CopyDest::ManagedRewrite
        })
        .map(|form| form.root)
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn deny_parity_a_relative_destination_is_denied_in_every_path_form() {
    for form in &FORMS {
        assert_eq!(
            decide(
                form.root,
                "cp /tmp/x .claude/hooks/guard.sh",
                form.windows_host
            ),
            CopyDest::ManagedRewrite,
            "{}",
            form.root
        );
    }
}

#[test]
fn deny_parity_a_copy_elsewhere_stays_safe_in_every_path_form() {
    for form in &FORMS {
        assert_eq!(
            decide(form.root, "cp /tmp/x notes.txt", form.windows_host),
            CopyDest::Safe,
            "{}",
            form.root
        );
    }
}

#[test]
fn deny_parity_a_destination_spelled_differently_from_the_root_is_denied() {
    let mixed = [
        ("C:/proj", false, "/c/proj/.claude/hooks/guard.sh"),
        ("/c/proj", true, "C:/proj/.claude/hooks/guard.sh"),
        (r"C:\proj", false, "C:/proj/.claude/hooks/guard.sh"),
        (r"C:\proj", false, r"\\?\C:\proj\.claude\hooks\guard.sh"),
        ("C:/proj", false, "c:/PROJ/.claude/hooks/guard.sh"),
    ];
    let failures: Vec<(&str, &str)> = mixed
        .into_iter()
        .filter(|(root, host, target)| {
            decide(root, &format!("cp /tmp/x '{target}'"), *host) != CopyDest::ManagedRewrite
        })
        .map(|(root, _, target)| (root, target))
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn deny_parity_a_unix_msys_looking_root_is_not_a_drive_on_a_unix_host() {
    // `/c/proj` is a plain directory on Unix: a copy onto `C:/proj/..` writes somewhere else.
    assert_eq!(
        decide(
            "/c/proj",
            "cp /tmp/x 'C:/proj/.claude/hooks/guard.sh'",
            false
        ),
        CopyDest::Safe
    );
    // Its own files are still guarded.
    assert_eq!(
        decide(
            "/c/proj",
            "cp /tmp/x '/c/proj/.claude/hooks/guard.sh'",
            false
        ),
        CopyDest::ManagedRewrite
    );
}

/// The shell partial itself, run by bash for each case: a fake `uname` on PATH stands in for a
/// Windows host, as `NV_COPY_WINHOST` is computed from it.
#[cfg(unix)]
mod shell {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::{CopyDest, OWNED, cases, decide};

    fn shell_verdict(root: &str, windows_host: bool, live: &str) -> Result<CopyDest, String> {
        let partial = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/core-assets/hooks/_partials/copy-dest.sh");
        let shim_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "deny-parity-uname-{}-{}",
            std::process::id(),
            u8::from(windows_host)
        ));
        std::fs::create_dir_all(&shim_dir).map_err(|e| e.to_string())?;
        let shim = shim_dir.join("uname");
        let kernel = if windows_host {
            "MINGW64_NT-10.0"
        } else {
            "Linux"
        };
        std::fs::write(&shim, format!("#!/bin/sh\necho {kernel}\n")).map_err(|e| e.to_string())?;
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        let path = format!(
            "{}:{}",
            shim_dir.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let script = r#"
payload_field() { printf '%s' "$NV_TEST_CWD"; }
source "$1"
nv_project_dir=$2
nv_owned_paths=$3
IFS= read -r -d '' live
navori_copy_dest_safe; echo $?
"#;
        let mut child = Command::new("bash")
            .args(["-c", script, "copy-dest"])
            .arg(&partial)
            .args([root, OWNED])
            .env("NV_TEST_CWD", root)
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut input = live.as_bytes().to_vec();
        input.push(0);
        child
            .stdin
            .take()
            .ok_or("stdin")?
            .write_all(&input)
            .map_err(|e| e.to_string())?;
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        match String::from_utf8_lossy(&out.stdout).trim() {
            "0" => Ok(CopyDest::Safe),
            "2" => Ok(CopyDest::ManagedRewrite),
            "3" => Ok(CopyDest::Unparsed),
            other => Err(format!("unexpected shell status {other:?}")),
        }
    }

    #[test]
    fn deny_parity_the_real_shell_partial_agrees_with_the_rust_twin_on_every_case() {
        let mut mismatches = Vec::new();
        for (root, windows_host, live) in cases() {
            let shell = shell_verdict(&root, windows_host, &live);
            let rust = decide(&root, &live, windows_host);
            if shell != Ok(rust) {
                mismatches.push(format!(
                    "{root} host={windows_host} {live}: shell {shell:?} rust {rust:?}"
                ));
            }
        }
        assert!(mismatches.is_empty(), "{mismatches:#?}");
    }

    #[test]
    fn deny_parity_the_shell_denies_the_three_review_cases() {
        for (root, windows_host, live) in [
            (
                "C:/proj",
                false,
                "cp /tmp/x '/c/proj/.claude/hooks/guard.sh'",
            ),
            (
                r"C:\proj",
                false,
                r"cp /tmp/x '\\?\C:\proj\.claude\hooks\guard.sh'",
            ),
            (
                "/c/proj",
                true,
                "cp /tmp/x 'C:/proj/.claude/hooks/guard.sh'",
            ),
        ] {
            assert_eq!(
                shell_verdict(root, windows_host, live),
                Ok(CopyDest::ManagedRewrite),
                "{root}: {live}"
            );
        }
    }
}

/// Rule 6b of the real hook, run by bash: every spelling of a managed file under a Windows project
/// is blocked (exit 2), and a path outside it is not.
#[cfg(unix)]
mod hook {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    fn exit_code(project: &str, command: &str) -> Option<i32> {
        let hook =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.claude/hooks/guard-destructive.sh");
        // Whether jq exists is the host's business: without it the hook cannot read a payload.
        let jq = Command::new("jq").arg("--version").output().ok()?;
        if !jq.status.success() {
            return None;
        }
        let payload = serde_json::json!({
            "tool_name": "Bash",
            "cwd": "/tmp",
            "hook_event_name": "PreToolUse",
            "tool_input": { "command": command },
        });
        let mut child = Command::new("bash")
            .arg(&hook)
            .env("CLAUDE_PROJECT_DIR", project)
            .env("NAVORI_HOOK_IMPL", "shell")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        child
            .stdin
            .take()?
            .write_all(payload.to_string().as_bytes())
            .ok()?;
        child.wait().ok()?.code()
    }

    #[test]
    fn deny_parity_6b_blocks_every_spelling_of_a_managed_file_under_a_windows_project() {
        for command in [
            r"echo x > C:\\proj\\CLAUDE.md",
            r"echo x > 'C:\proj\CLAUDE.md'",
            r#"echo x > "C:\proj\CLAUDE.md""#,
            r"echo x | tee 'C:\proj\CLAUDE.md'",
            "echo x > //?/C:/proj/CLAUDE.md",
            "echo x > /c/proj//CLAUDE.md",
            "echo x > /c/proj/./CLAUDE.md",
            "echo x > C:/proj/CLAUDE.md",
            r"tee C:\\proj\\CLAUDE.md",
            "echo x | tee /c/proj//CLAUDE.md",
        ] {
            let Some(code) = exit_code("C:/proj", command) else {
                return;
            };
            assert_eq!(code, 2, "{command}");
        }
        let Some(code) = exit_code("C:/proj", "echo x > /c/other/CLAUDE.md") else {
            return;
        };
        assert_eq!(code, 0, "a path outside the project is allowed");
    }
}
