//! #1509 / #1596: `search::segments` against the real sed + awk pipeline of
//! `guard-search-routing.sh`, on hand-written and fixed-seed generated commands.

use std::error::Error;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use navori_hooks::hooks::guard_destructive::search::segments;

type TestResult = Result<(), Box<dyn Error>>;

/// The bash the hooks run under: Git for Windows' on Windows (never the WSL launcher in System32 that
/// a bare `bash` can resolve to), plain `bash` elsewhere.
fn bash() -> std::path::PathBuf {
    let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    navori_core::platform::proc::git_bash(&env, &cwd).unwrap_or_else(|| "bash".into())
}

/// The sed script of the hook, in the shell text that runs it (single quotes keep its backslashes).
const PIPELINE: &str = r#"sed -e :a -e '$!N' -e 's/\\\n/ /' -e ta -e P -e D | awk "$NV_AWK""#;

/// The awk program text between `| awk '` and the closing `')` of the real script.
fn awk_program() -> Result<String, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/plugins/tgrep/scripts/guard-search-routing.sh");
    let text = std::fs::read_to_string(path)?;
    let start = text.find("| awk '\n").ok_or("awk start")? + "| awk '\n".len();
    let end = start + text[start..].find("\n  ')").ok_or("awk end")?;
    Ok(text[start..end].to_owned())
}

/// `printf '%s' cmd | sed ... | awk prog`, run by bash as the hook runs it: the awk program and the
/// command travel in the environment and on stdin, never in argv, which a Windows C runtime would
/// re-parse and mangle.
fn shell_segments(program: &str, cmd: &str) -> Result<String, Box<dyn Error>> {
    // The pipeline is a script FILE (written once), so no Windows argv re-parsing can touch its
    // backslashes.
    static SCRIPT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let script = SCRIPT.get_or_init(|| {
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("segments-pipeline-{}.sh", std::process::id()));
        let _ = std::fs::write(&path, PIPELINE);
        path
    });
    let mut child = Command::new(bash())
        .arg(navori_core::platform::paths::to_key(script))
        .env("NV_AWK", program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut feed = child.stdin.take().ok_or("bash stdin")?;
    let bytes = cmd.as_bytes().to_vec();
    let writer = std::thread::spawn(move || feed.write_all(&bytes));
    let out = child.wait_with_output()?;
    writer.join().map_err(|_| "writer panicked")??;
    if !out.status.success() {
        return Err(format!(
            "shell pipeline failed for {cmd:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn assert_same(program: &str, cmd: &str) -> TestResult {
    let shell = shell_segments(program, cmd)?;
    // The caller trims the trailing newline of `$(...)`; the Rust side trims the same way.
    let want = shell.trim_end_matches('\n');
    let got = segments(cmd);
    assert_eq!(got, want, "segments differ for {cmd:?}");
    Ok(())
}

fn handwritten() -> Vec<&'static str> {
    vec![
        // #1509: a grep at the start of a new line is a command start.
        "echo x\ngrep -rn foo .",
        "echo x\n\ngrep -rn foo .\n",
        "grep -rn foo .\n",
        "grep -rn foo .\n\n",
        // A pipe, `&&`, `||` or `;` at the end of a line continues on the next.
        "echo x |\ngrep -rn foo .",
        "echo x &&\ngrep -rn foo .",
        "echo x ||\ngrep -rn foo .",
        "echo x ;\ngrep -rn foo .",
        "echo x |   \n   grep -rn foo .",
        "echo x |&\ngrep -rn foo .",
        "echo x |& grep foo",
        // Comments between lines.
        "echo x\n# note\ngrep -rn foo .",
        "echo x |\n# note\ngrep -rn foo .",
        "# first\ngrep -rn foo .",
        "  \t# first\ngrep -rn foo .",
        "echo x # trailing\ngrep -rn foo .",
        // Quotes crossing lines: the newline is data.
        "echo 'a\ngrep -rn foo .'\ngrep -rn bar .",
        "echo \"a\ngrep -rn foo .\"\ngrep -rn bar .",
        "echo 'a\n# not a comment\nb'",
        "echo \"a \\\" b\ngrep -rn x .\"\ngrep -rn y .",
        "echo \"a \\\\\" ; grep -rn x .",
        "echo 'a \\' ; grep -rn x .",
        // Continuations joined by sed.
        "echo x \\\ngrep -rn foo .",
        "echo x \\\n\ngrep -rn foo .",
        "echo x\\\n",
        "echo x\\\n\n",
        "echo x; grep -rn foo . | head\nrg foo\n",
        "",
        "\n",
        "\n\n",
        "#",
        "echo x\n#",
        "a;\n\n;b",
    ]
}

/// Xorshift with a fixed seed: the generated corpus is the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn generated(count: usize) -> Vec<String> {
    const TOKENS: [&str; 24] = [
        "grep -rn foo .",
        "echo",
        "x",
        " ",
        "  ",
        "\t",
        "\n",
        "\n",
        "\n",
        "|",
        "||",
        "&&",
        "&",
        ";",
        "|&",
        "'",
        "\"",
        "\\",
        "\\\n",
        "#",
        "# c",
        "rg y",
        "a b",
        "$",
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    (0..count)
        .map(|_| {
            let len = 1 + (rng.next() % 14) as usize;
            (0..len)
                .map(|_| TOKENS[(rng.next() % TOKENS.len() as u64) as usize])
                .collect::<String>()
        })
        .collect()
}

// Covers: #1509, #1596
#[test]
fn handwritten_cases_match_the_shell_pipeline() -> TestResult {
    let program = awk_program()?;
    for cmd in handwritten() {
        assert_same(&program, cmd)?;
    }
    Ok(())
}

#[test]
fn generated_cases_match_the_shell_pipeline() -> TestResult {
    let program = awk_program()?;
    for cmd in generated(1500) {
        assert_same(&program, &cmd)?;
    }
    Ok(())
}

#[test]
fn a_new_line_starts_a_command() {
    assert_eq!(
        segments("echo x\ngrep -rn foo ."),
        "echo x\n@C@grep -rn foo ."
    );
}
