//! `navori self-link` on the native binary: it reports, writes nothing and never reaches the TS.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn self_link_rerun_reports_and_writes_nothing_and_never_delegates() -> TestResult {
    let dir = std::env::temp_dir().join(format!("navori-self-link-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    // A frozen TS that would leave a trace if the command were delegated to it.
    let ts = dir.join("ts.js");
    let trace = dir.join("delegated");
    fs::write(
        &ts,
        format!(
            "require('fs').writeFileSync({:?}, 'x');\n",
            trace.display().to_string()
        ),
    )?;
    let mut before: Vec<_> = fs::read_dir(&dir)?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<Result<_, _>>()?;
    before.sort();

    let output = Command::new(BIN)
        .arg("self-link")
        .current_dir(&dir)
        .env("NAVORI_TS_CLI", &ts)
        .output()?;

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("ya es el binario nativo"), "{stdout}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(!trace.exists(), "the command reached the TS");
    let mut after: Vec<_> = fs::read_dir(&dir)?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<Result<_, _>>()?;
    after.sort();
    assert_eq!(before, after, "the rerun wrote something");
    fs::remove_dir_all(&dir)?;
    Ok(())
}
