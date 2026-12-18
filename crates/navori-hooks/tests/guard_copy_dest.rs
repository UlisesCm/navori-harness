//! Spec 0057 T28 (R11): `copy_dest::verdict` against the real `navori_copy_dest_safe` awk program.

use std::error::Error;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use navori_hooks::hooks::guard_destructive::copy_dest::{CopyDest, Inputs, verdict};

type TestResult = Result<(), Box<dyn Error>>;

/// The bash the hooks run under: Git for Windows' on Windows (never the WSL launcher in System32 that
/// a bare `bash` can resolve to), plain `bash` elsewhere.
fn bash() -> std::path::PathBuf {
    let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    navori_core::platform::proc::git_bash(&env, &cwd).unwrap_or_else(|| "bash".into())
}

const OWNED: &str =
    ".claude/hooks/guard.sh\n.claude/settings.json\nAGENTS.md\n.agents/skills/x/SKILL.md";

/// One shell process: the real partial, one verdict line per NUL-terminated `live`.
fn shell_verdicts(
    root: &str,
    cwd: &str,
    pwd: &str,
    lives: &[String],
) -> Result<Vec<CopyDest>, Box<dyn Error>> {
    // The partial, the root and the owned paths travel in the environment, never in argv: a Windows
    // process would re-parse argv, and MSYS rewrites any argument that looks like a POSIX path.
    let partial = navori_core::platform::paths::to_key(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/core-assets/hooks/_partials/copy-dest.sh"),
    );
    let script = r#"
payload_field() { printf '%s' "$NV_TEST_CWD"; }
source "$NV_TEST_PARTIAL"
nv_project_dir=$NV_TEST_ROOT
nv_owned_paths=$NV_TEST_OWNED
while IFS= read -r -d '' live; do
  navori_copy_dest_safe; echo $?
done
"#;
    let mut child = Command::new(bash())
        .args(["-c", script])
        .env("NV_TEST_PARTIAL", partial)
        .env("NV_TEST_ROOT", root)
        .env("NV_TEST_OWNED", OWNED)
        .env("NV_TEST_CWD", cwd)
        .env("PWD", pwd)
        // bash resets an inherited PWD that does not name its working directory.
        .current_dir(pwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = Vec::new();
    for live in lives {
        input.extend_from_slice(live.as_bytes());
        input.push(0);
    }
    child.stdin.take().ok_or("stdin")?.write_all(&input)?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(format!(
            "shell failed (root {root:?}, cwd {cwd:?}, pwd {pwd:?}): {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    let text = String::from_utf8(output.stdout)?;
    text.lines()
        .map(|line| match line {
            "0" => Ok(CopyDest::Safe),
            "2" => Ok(CopyDest::ManagedRewrite),
            "3" => Ok(CopyDest::Unparsed),
            other => Err(format!("unexpected shell exit status {other:?}").into()),
        })
        .collect()
}

fn handwritten() -> Vec<String> {
    [
        "cp a.sh .claude/hooks/guard.sh",
        "cp a.sh .claude/hooks/other.sh",
        "cp a.sh .claude/hooks/",
        "cp guard.sh .claude/hooks",
        "cp -t .claude/hooks guard.sh",
        "cp --target-directory=.claude/hooks guard.sh",
        "cp -rt .claude src",
        "cp -r src .claude",
        "mv .claude/settings.json /tmp/x",
        "mv AGENTS.md agents.bak",
        "install -m 644 a AGENTS.md",
        "install -m644 a AGENTS.md",
        "ln -s ../x AGENTS.md",
        "ln -sf x ./AGENTS.md",
        "cp x ./AGENTS.MD",
        "cp x sub/../AGENTS.md",
        "cp x /tmp/proj/AGENTS.md",
        "cp x /private/tmp/proj/AGENTS.md",
        "cp x \"${CLAUDE_PROJECT_DIR}/AGENTS.md\"",
        "cp x $CLAUDE_PROJECT_DIR/AGENTS.md",
        "cp x \"$(git rev-parse --show-toplevel)/AGENTS.md\"",
        "git mv a AGENTS.md",
        "git -C /tmp/proj mv a AGENTS.md",
        "git -C/tmp mv a proj/AGENTS.md",
        "git -c core.x=1 mv a b",
        "git --no-pager mv a AGENTS.md",
        "git status && cp a AGENTS.md",
        "env FOO=1 cp a AGENTS.md",
        "env -u X cp a AGENTS.md",
        "env -S 'cp a AGENTS.md'",
        "sudo -u me cp a AGENTS.md",
        "command -v cp",
        "command -p cp a AGENTS.md",
        "nohup cp a AGENTS.md",
        "X=1 Y=2 cp a AGENTS.md",
        "cp a b > AGENTS.md",
        "cp a 2>/dev/null AGENTS.md",
        "cp 'a b' AGENTS.md",
        "cp a 'AGENTS.md",
        "cp a \"AGENTS\\.md\"",
        "cp a AGENTS\\.md",
        "# cp a AGENTS.md",
        "echo hi # cp a AGENTS.md",
        "cp --help AGENTS.md",
        "cp -Q a AGENTS.md",
        "cp --weird a AGENTS.md",
        "cp a b c .agents/skills",
        "cp -r .agents/skills/x /tmp/out",
        "mv .agents /tmp/out",
        "cp a .agents/skills/x/",
        "(cp a AGENTS.md)",
        "{ cp a AGENTS.md; }",
        "a | cp b AGENTS.md",
        "x y mv; git --foo",
        "cp a \\\nAGENTS.md",
        "cp a \"multi\nline\" AGENTS.md",
        "cp",
        "cp a",
        "",
        // "$(...)" substitutions (#1515): the commands inside are checked as segments of their own.
        "echo \"$(cp -Q a b)\"",
        "echo \"$(cp a AGENTS.md)\"",
        "git commit -m \"$(cp -Q x y; echo \"z\")\"",
        "echo \"$(cp -Q a b 2>/dev/null)\"",
        "git commit -m \"$(cat <<EOF\nmsg\nEOF\n)\"; cp -Q a b",
        "git commit -m \"$(cat <<EOF\nit's\nEOF\n)\"",
        "echo \"$(a \"$(cp x AGENTS.md)\")\"",
        "echo \"$(a \"$(cp -Q x y)\" ; cp -Q a b)\"",
        "echo \"$(cp a \"$(git rev-parse --show-toplevel)/AGENTS.md\")\"",
        "echo \"$(echo \"(\" ) $(cp -Q a b)\"",
        "cp a \"$(echo \\\")\" ; cp -Q a b",
        "echo \"$((1+2))\"",
        "echo \"$( ( cp a AGENTS.md ) )\"",
        "echo \"$(cat <<<x)\" ; cp -Q a b",
        // The substitution stack lives across lines.
        "echo \"$(cp -Q a b\n)\"",
        "echo \"$(cp a\nAGENTS.md)\"",
        "echo \"$(echo hi\n)\"\ncp a AGENTS.md",
        "echo \"$(echo hi\n",
        // Unreadable quoting: exit 3 unless a confirmed rewrite (exit 2) wins.
        "cp a \"unterminated",
        "echo \"$(cp a b",
        "cat x > \"unterminated",
        "cp -Q a b \"unterminated",
        "echo \"$(cp a AGENTS.md \"",
        // A dangling escape is dropped at the end of the record: exit 0.
        "cp a \\",
        // The literal of a shell's -c is re-read as if typed directly.
        "bash -c 'cp x .claude/hooks/guard.sh'",
        "sh -c \"cp x AGENTS.md\"",
        "env bash -c 'cp x AGENTS.md'",
        "bash -lc 'cp x AGENTS.md'",
        "bash -ec 'cp x AGENTS.md'",
        "bash -xec 'cp x AGENTS.md'",
        "bash -c -e 'cp x AGENTS.md'",
        "bash -o pipefail -c 'cp x AGENTS.md'",
        "bash -co pipefail 'cp x AGENTS.md'",
        "bash --norc -c 'cp x AGENTS.md'",
        "bash --rcfile f -c 'cp x AGENTS.md'",
        "bash -c -- 'cp x AGENTS.md'",
        "xargs sh -c 'cp \"$1\" AGENTS.md' _",
        "find . -exec sh -c 'cp \"$1\" AGENTS.md' _ {} \\;",
        "zsh -c 'mv AGENTS.md x'",
        "bash -c \"sh -c 'cp x AGENTS.md'\"",
        "bash -c \"bash -c \\\"sh -c 'cp x AGENTS.md'\\\"\"",
        "bash -c 'cp a b\ncp x AGENTS.md'",
        "bash -c 'cat AGENTS.md'",
        "bash script.sh -c 'cp x AGENTS.md'",
        "bash +c 'cp x AGENTS.md'",
        "bash -c",
        "bash -c ''",
        "echo \"bash -c\"",
        "echo bash -c",
        // Substitutions and variables that can expand to nothing (#2053).
        "cp x .claude/hooks/guard.sh $(date)",
        "install -m 644 x AGENTS.md $(true)",
        "cp x $(date) AGENTS.md",
        "cp x AGENTS.md `date`",
        "cp x AGENTS.md $HOME",
        "cp x AGENTS.md ${OUT:-}",
        "cp AGENTS.md $OUT",
        "cp x AGENTS.md $A $B",
        "cp x AGENTS.md \"`date`\"",
        "cp x AGENTS.md \"$(date)\"",
        "cp \"$(mktemp)\" /tmp/x",
        "cp x /tmp/$(date +%s)",
        "cp CLAUDE.md \"$(mktemp -d)\"",
        "cp x $(date)",
        "cp x $(cp y AGENTS.md)",
        "cp x `cp y AGENTS.md`",
        "cp $SRC /tmp/out",
        "cp AGENTS.md backup/",
        "cp x $CLAUDE_PROJECT_DIR/AGENTS.md",
        "cp $CLAUDE_PROJECT_DIR/AGENTS.md /tmp/x",
        "cat AGENTS.md $(date)",
        "echo $(date) `date` $X ${Y} $1 $$",
        "echo $(echo \"a)\")",
        "cp x \"$(echo `date`)\" AGENTS.md",
        "cp x $(date",
        "cp x $(date <<EOF",
        // Backticks are read like $( ) (#2053).
        "echo `cp x .claude/hooks/guard.sh`",
        "echo \"`date`\"",
        "echo `date",
        "bash -c 'echo `cp x AGENTS.md`'",
        // Unreadable quoting inside a literal: exit 3, unless a confirmed rewrite wins.
        "bash -c \"echo 'x\"",
        "bash -c 'cp a \"x'",
        "bash -c 'cp x AGENTS.md; echo \"x'",
        "bash -c 'echo \"$(cp a b'",
        // The dangling escape of a literal is dropped, as for a direct record.
        "bash -c 'cp a \\'",
        // No token of an earlier text stays readable (tok[] is reset per re-read).
        "bash -c 'x cp AGENTS.md y' ; sh -c 'sudo'",
        "bash -c 'x cp AGENTS.md y' ; sh -c 'env'",
        "bash -c 'a b cp' -c 'sudo'; sh -c 'git'",
        "bash -c 'echo \"$(echo cp a AGENTS.md)\"' ; sh -c 'env -u'",
        // A text left open does not leak its state into the next re-read.
        "bash -c 'echo \"$(echo' ; sh -c 'cp x AGENTS.md'",
        "bash -c \"echo 'x\" ; sh -c 'cat a'",
        // The 64-text cap: 64 fit, a 65th is exit 3.
        &"bash -c ':'; ".repeat(64),
        &format!("{}bash -c ':'", "bash -c ':'; ".repeat(64)),
        &format!("{}bash -c 'cp x AGENTS.md'", "bash -c ':'; ".repeat(64)),
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// Deterministic token soup: wrappers, verbs, flags, owned and foreign paths, separators.
fn generated(count: usize) -> Vec<String> {
    const VOCAB: &[&str] = &[
        "cp",
        "mv",
        "install",
        "ln",
        "git",
        "mv",
        "env",
        "sudo",
        "command",
        "nohup",
        "-r",
        "-t",
        "-f",
        "-s",
        "--",
        "-m",
        "644",
        "--target-directory=.claude",
        "AGENTS.md",
        "./AGENTS.md",
        ".claude/hooks",
        ".claude/hooks/guard.sh",
        ".claude",
        "src",
        "a",
        "b/",
        "/tmp/proj",
        "/tmp/proj/AGENTS.md",
        "../proj/AGENTS.md",
        "-C",
        "/tmp",
        ";",
        "&&",
        "|",
        ">",
        "2>",
        "'a b'",
        "\"$CLAUDE_PROJECT_DIR\"/AGENTS.md",
        "X=1",
        "#",
        "-u",
        "root",
        ".agents/skills",
        "\"$(",
        ")\"",
        ")",
        "(",
        "<<",
        "\"",
        "2>/dev/null",
        "-c",
        "bash",
        "sh",
        "-lc",
    ];
    let mut seed: u64 = 0x5eed_0057;
    let mut next = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize
    };
    (0..count)
        .map(|_| {
            let len = 1 + next() % 7;
            (0..len)
                .map(|_| VOCAB[next() % VOCAB.len()])
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

// Covers: R11
#[test]
fn copy_dest_matches_the_shell_partial_for_handwritten_and_generated_commands() -> TestResult {
    let mut lives = handwritten();
    lives.extend(generated(500));
    // An empty root falls back to PWD: run that shell in a real directory, named the way bash
    // names it (its physical path, which on macOS sits under /private/var).
    let scratch = std::env::temp_dir().join(format!("navori-copy-dest-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    let scratch = std::fs::canonicalize(&scratch)?;
    let scratch = scratch.to_str().ok_or("utf-8 scratch")?.to_owned();
    let here = std::env::current_dir()?;
    let here = here.to_str().ok_or("utf-8 cwd")?.to_owned();
    let configurations = [
        ("/tmp/proj", "/tmp/proj", here.as_str()),
        ("/private/tmp/proj", "/tmp/proj/sub", here.as_str()),
        ("", "", scratch.as_str()),
    ];
    for (root, cwd, pwd) in configurations {
        let expected = shell_verdicts(root, cwd, pwd, &lives)?;
        assert_eq!(expected.len(), lives.len(), "one shell verdict per case");
        let inputs = Inputs {
            root,
            cwd,
            pwd,
            owned: OWNED,
            windows_host: false,
        };
        let mismatches: Vec<String> = lives
            .iter()
            .zip(&expected)
            .filter(|(live, shell)| verdict(live, &inputs) != **shell)
            .map(|(live, shell)| {
                format!(
                    "{root}|{cwd}: shell {shell:?} rust {:?}: {live:?}",
                    verdict(live, &inputs)
                )
            })
            .collect();
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
        for each in [CopyDest::Safe, CopyDest::ManagedRewrite, CopyDest::Unparsed] {
            assert!(
                expected.contains(&each),
                "the battery must exercise {each:?}"
            );
        }
    }
    std::fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// Parking tokens at every `"$(` must not copy their bytes: 2000 words, then 2000 substitutions.
/// The bound is ~50x the measured cost, so a loaded machine does not flake while a per-token byte
/// clone (quadratic allocation) would still trip it.
#[test]
fn many_substitutions_after_many_words_stay_fast() {
    let words = "w ".repeat(2000);
    let subs = "\"$(x)\" ".repeat(2000);
    let live = format!("echo {words}{subs}");
    let inputs = Inputs {
        root: "/tmp/proj",
        cwd: "/tmp/proj",
        pwd: "/tmp",
        owned: OWNED,
        windows_host: false,
    };
    let started = std::time::Instant::now();
    assert_eq!(verdict(&live, &inputs), CopyDest::Safe);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "took {:?}",
        started.elapsed()
    );
}

/// The re-read byte budget (131072, the guard's `CMD_MAX`) is the same in the shell partial and
/// in Rust: a literal of exactly that size reads, one byte more is exit 3.
// Covers: R11
#[test]
fn the_reread_byte_budget_matches_the_shell_partial() -> TestResult {
    let lives: Vec<String> = [131_072, 131_073]
        .iter()
        .map(|n| format!("bash -c '{}'", ":".repeat(*n)))
        .collect();
    let here = std::env::current_dir()?;
    let here = here.to_str().ok_or("utf-8 cwd")?;
    let expected = shell_verdicts("/tmp/proj", "/tmp/proj", here, &lives)?;
    assert_eq!(expected, [CopyDest::Safe, CopyDest::Unparsed]);
    let inputs = Inputs {
        root: "/tmp/proj",
        cwd: "/tmp/proj",
        pwd: here,
        owned: OWNED,
        windows_host: false,
    };
    for (live, shell) in lives.iter().zip(&expected) {
        assert_eq!(verdict(live, &inputs), *shell);
    }
    Ok(())
}

/// A 100 KB `bash -c` script is read twice (main pass, then the re-read). The bound is far above the
/// expected cost (a linear pass), so a loaded machine does not flake while a quadratic re-read would
/// still trip it.
#[test]
fn a_large_shell_literal_stays_fast() {
    let script = "echo hello world foo bar baz; ".repeat(3400);
    let live = format!("bash -c '{script}'");
    let inputs = Inputs {
        root: "/tmp/proj",
        cwd: "/tmp/proj",
        pwd: "/tmp",
        owned: OWNED,
        windows_host: false,
    };
    let started = std::time::Instant::now();
    assert_eq!(verdict(&live, &inputs), CopyDest::Safe);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "took {:?}",
        started.elapsed()
    );
}

/// The #2053 verdicts stated outright, so a drift of both implementations cannot hide.
#[test]
fn a_literal_that_a_vanishing_expansion_turns_into_the_destination_is_blocked() {
    let inputs = Inputs {
        root: "/tmp/proj",
        cwd: "/tmp/proj",
        pwd: "/tmp",
        owned: OWNED,
        windows_host: false,
    };
    for blocked in [
        "cp x .claude/hooks/guard.sh $(date)",
        "install -m 644 x AGENTS.md $(true)",
        "cp x $(date) AGENTS.md",
        "cp x AGENTS.md `date`",
        "cp x AGENTS.md $HOME",
        "cp x AGENTS.md ${OUT:-}",
        "cp AGENTS.md $OUT",
        "cp x $(cp y AGENTS.md)",
    ] {
        assert_eq!(
            verdict(blocked, &inputs),
            CopyDest::ManagedRewrite,
            "{blocked}"
        );
    }
    for permitted in [
        "cp \"$(mktemp)\" /tmp/x",
        "cp x /tmp/$(date +%s)",
        "cp CLAUDE.md \"$(mktemp -d)\"",
        "cp x $(date)",
        "cp $SRC /tmp/out",
        "cp AGENTS.md backup/",
        "cp x AGENTS.md \"$(date)\"",
        "cp $CLAUDE_PROJECT_DIR/AGENTS.md /tmp/x",
    ] {
        assert_eq!(verdict(permitted, &inputs), CopyDest::Safe, "{permitted}");
    }
}
