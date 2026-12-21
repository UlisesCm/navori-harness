//! The two committed copies of the "non-trivial source file" rules that other runtimes read, the
//! hook's shell partial (`navori_is_source`) and the Python miner's JSON rules, classify every
//! path of the `plan_tables` corpus as `classify_path` does. Plus clause (c) of
//! `count_non_trivial`, pinned directly.
#![allow(clippy::expect_used, reason = "test assertions")]
#![allow(
    clippy::disallowed_methods,
    reason = "the test writes its corpus list to a temp file"
)]

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use navori_core::diagnose::source_classify::{
    PathKind, classify_path, count_non_trivial, to_repo_relative,
};
use regex::Regex;
use serde_json::Value;

fn repo_file(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

/// The `classifyPath` corpus of `fixtures/plan_tables.json`, plus the paths of the TS suite's
/// clause (a) table that the corpus does not already carry.
fn corpus() -> Vec<String> {
    let table: Value = serde_json::from_str(include_str!("fixtures/plan_tables.json"))
        .expect("plan_tables.json parses");
    let mut paths: Vec<String> = table["classifyPath"]
        .as_array()
        .expect("classifyPath table")
        .iter()
        .filter_map(|row| row["path"].as_str().map(str::to_owned))
        .collect();
    assert!(paths.len() > 40, "corpus too small: {}", paths.len());
    for extra in [
        "apps/backend/keystone.ts",
        "tests/helpers/db-availability.ts",
        "tests/__fixtures__/payload.json",
        "docs/research/activacion.md",
        "tests/unit/keystone/myReports.test.ts",
    ] {
        paths.push(extra.to_owned());
    }
    paths
}

/// The corpus as repo-relative paths, the only input the shell partial and the miner receive.
fn relative_corpus() -> Vec<String> {
    corpus()
        .iter()
        .filter_map(|p| to_repo_relative(p, ""))
        .collect()
}

fn is_source(rel: &str) -> bool {
    classify_path(rel, "", None) == Some(PathKind::Source)
}

#[test]
fn shell_partial_agrees_with_classify_path_on_every_corpus_path() {
    let paths = relative_corpus();
    let partial = repo_file("packages/core/core-assets/hooks/_partials/classify-source.sh");
    // The script goes through stdin, so no quote of it crosses the Windows command line, and the
    // partial is named with forward slashes, which Git bash reads as is.
    // The corpus goes through a NUL-separated file: Git bash's runtime re-splits Windows
    // command-line arguments, and one corpus path carries a newline.
    let list = std::env::temp_dir().join(format!("navori-corpus-{}.bin", std::process::id()));
    let mut bytes = Vec::new();
    for path in &paths {
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
    }
    std::fs::write(&list, bytes).expect("write the corpus list");
    let script = "source \"$1\"\nwhile IFS= read -r -d '' p; do if navori_is_source \"$p\"; then echo 1; else echo 0; fi; done < \"$2\"\n";
    // Git for Windows bash, never the WSL launcher a bare `bash` finds in System32.
    let env: Vec<_> = std::env::vars_os().collect();
    let bash = navori_core::platform::proc::git_bash(&env, &repo_file("")).expect("Git bash");
    let mut child = Command::new(bash)
        .args(["-s", "--"])
        .arg(navori_core::platform::paths::to_key(&partial))
        .arg(navori_core::platform::paths::to_key(&list))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run bash");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(script.as_bytes())
        .expect("write the script");
    let output = child.wait_with_output().expect("wait for bash");
    let _ = std::fs::remove_file(&list);
    assert!(
        output.status.success(),
        "bash {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let verdicts: Vec<bool> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| l == "1")
        .collect();
    assert_eq!(
        verdicts.len(),
        paths.len(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let mismatches: Vec<String> = paths
        .iter()
        .zip(&verdicts)
        .filter(|(p, shell)| is_source(p) != **shell)
        .map(|(p, shell)| format!("{p:?}: shell source={shell}, rust source={}", is_source(p)))
        .collect();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn python_rules_json_agrees_with_classify_path_on_every_corpus_path() {
    let spec: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_file("scripts/py/source-classify.rules.json"))
            .expect("read rules json"),
    )
    .expect("rules json parses");
    let compile = |v: &Value| Regex::new(v.as_str().expect("pattern")).expect("pattern compiles");
    let rules: Vec<(String, Regex)> = spec["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .map(|r| {
            (
                r["kind"].as_str().expect("kind").to_owned(),
                compile(&r["pattern"]),
            )
        })
        .collect();
    let source_ext = compile(&spec["sourceExt"]);
    let harness_prose = compile(&spec["harnessProse"]);
    // The miner's order: the first excluding rule wins, then harness prose or a source extension.
    let miner_kind = |rel: &str| -> String {
        if let Some((kind, _)) = rules.iter().find(|(_, re)| re.is_match(rel)) {
            return kind.clone();
        }
        if harness_prose.is_match(rel) || source_ext.is_match(rel) {
            "source".to_owned()
        } else {
            "docs".to_owned()
        }
    };
    let mismatches: Vec<String> = relative_corpus()
        .iter()
        .filter_map(|rel| {
            let rust = classify_path(rel, "", None)
                .expect("rules compile")
                .as_str();
            let miner = miner_kind(rel);
            (miner != rust).then(|| format!("{rel:?}: json {miner}, rust {rust}"))
        })
        .collect();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn a_test_riding_along_does_not_count_twice() {
    let count = |paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        count_non_trivial(&paths, "", None).expect("rules compile")
    };
    // Source + its test: one.
    let one = count(&["src/a.ts", "src/a.test.ts"]);
    assert_eq!((one.ceiling, one.counted), (1, vec!["src/a.ts".to_owned()]));
    // Two sources and their tests: two; the tests never move the count.
    assert_eq!(
        count(&["src/a.ts", "src/b.ts", "src/a.test.ts", "src/b.test.ts"]).ceiling,
        2
    );
    // A lone test is the change, and counts.
    let lone = count(&["src/a.test.ts"]);
    assert_eq!(
        (lone.ceiling, lone.counted),
        (1, vec!["src/a.test.ts".to_owned()])
    );
    // A pure rendered-mirror change counts zero.
    assert_eq!(count(&[".claude/agents/x.md", "CLAUDE.md"]).ceiling, 0);
}

#[test]
fn a_declared_local_skill_is_source_and_others_stay_generated() {
    let local: BTreeSet<String> = ["mine".to_owned()].into();
    let kind = |p: &str, ids: Option<&BTreeSet<String>>| classify_path(p, "", ids);
    assert_eq!(
        kind(".claude/skills/mine/SKILL.md", Some(&local)),
        Some(PathKind::Source)
    );
    assert_ne!(
        kind(".claude/skills/mine/SKILL.md", None),
        Some(PathKind::Source)
    );
    assert_ne!(
        kind(".claude/skills/other/SKILL.md", Some(&local)),
        Some(PathKind::Source)
    );
    assert_ne!(
        kind(".claude/agents/x.md", Some(&local)),
        Some(PathKind::Source)
    );
    // Outside the repo, and a sibling that only shares the prefix.
    assert_eq!(
        classify_path("/elsewhere/x.ts", "/repo", None),
        Some(PathKind::OutsideRepo)
    );
    assert_eq!(
        classify_path("/repo-other/x.ts", "/repo", None),
        Some(PathKind::OutsideRepo)
    );
    assert_eq!(
        classify_path("src/x.ts", "/repo", None),
        Some(PathKind::Source)
    );
}
