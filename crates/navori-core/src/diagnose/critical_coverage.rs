//! Native-only (spec 0075 R13): how much of the repo `project.criticalPaths` and the path-like
//! entries of `project.criticalAreas` cover. Critical areas get extra review, so when they reach
//! most of the tree the extra review stops meaning anything. Read-only: it lists tracked files
//! through a [`ProcessRunner`] and never touches them.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use crate::config::Config;
use crate::diagnose::health::Unmodeled;
use crate::js_json::JsValue;
use crate::plan::classify::matches_critical_paths;
use crate::process::{Env, ProcessRunner, Request};

/// The share of tracked files above which the coverage is reported.
const THRESHOLD_PERCENT: usize = 25;

/// How many entries the finding names.
const TOP_ENTRIES: usize = 3;

/// Critical entries that cover more than [`THRESHOLD_PERCENT`] of the tracked files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CriticalCoverage {
    /// Percentage of tracked files covered, rounded down.
    pub percent: usize,
    /// The entries matching the most files, with that count, heaviest first.
    pub top: Vec<(String, usize)>,
}

/// Whether `file` is inside the critical `entry`: a glob match, or the file or directory itself.
pub(crate) fn entry_matches(entry: &str, file: &str) -> bool {
    if matches_critical_paths(&[file.to_owned()], &[entry.to_owned()]) {
        return true;
    }
    let plain = entry.trim_end_matches('/');
    !plain.contains('*')
        && !plain.is_empty()
        && (file == plain
            || file
                .strip_prefix(plain)
                .is_some_and(|rest| rest.starts_with('/')))
}

/// `project.<key>` as a string list; anything else reads as empty.
fn strings(config: &Config, key: &str) -> Vec<String> {
    let JsValue::Object(root) = &config.data else {
        return Vec::new();
    };
    let Some(JsValue::Object(project)) = root.get("project") else {
        return Vec::new();
    };
    let Some(JsValue::Array(items)) = project.get(key) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            JsValue::String(text) => text.to_rust(),
            _ => None,
        })
        .collect()
}

/// `project.criticalPaths` then `project.criticalAreas`, as the coverage scan reads them.
pub(crate) fn critical_entries(config: &Config) -> Vec<String> {
    let mut entries = strings(config, "criticalPaths");
    entries.extend(strings(config, "criticalAreas"));
    entries
}

/// The coverage of `entries` over `files`, when it is above the threshold. Prose entries (no
/// `/` or `*`, and not an existing tracked path or directory) and entries matching nothing are
/// ignored, so they cannot count.
#[must_use]
pub fn critical_coverage(files: &[String], entries: &[String]) -> Option<CriticalCoverage> {
    if files.is_empty() {
        return None;
    }
    let mut covered: BTreeSet<usize> = BTreeSet::new();
    let mut per_entry: Vec<(String, usize)> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for entry in entries {
        let entry = entry.trim();
        if entry.is_empty() || !seen.insert(entry) {
            continue;
        }
        let path_like = entry.contains('/') || entry.contains('*');
        let mut count = 0;
        for (index, file) in files.iter().enumerate() {
            let hit = if path_like {
                entry_matches(entry, file)
            } else {
                // A bare word counts only when it names a tracked path or directory.
                let plain = entry.trim_end_matches('/');
                file == plain
                    || file
                        .strip_prefix(plain)
                        .is_some_and(|rest| rest.starts_with('/'))
            };
            if hit {
                count += 1;
                covered.insert(index);
            }
        }
        if count > 0 {
            per_entry.push((entry.to_owned(), count));
        }
    }
    let percent = covered.len() * 100 / files.len();
    if covered.len() * 100 <= THRESHOLD_PERCENT * files.len() {
        return None;
    }
    // Stable: equal counts keep the config order.
    per_entry.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    per_entry.truncate(TOP_ENTRIES);
    Some(CriticalCoverage {
        percent,
        top: per_entry,
    })
}

/// The tracked files of the repo at `cwd` (`git ls-files -z`); empty outside git.
///
/// # Errors
/// A git answer that is not UTF-8.
fn tracked_files(
    cwd: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<Vec<String>, Unmodeled> {
    let request = Request {
        program: "git",
        args: &["ls-files", "-z"],
        cwd,
        env,
        input: None,
        timeout: Duration::from_secs(60),
    };
    let Ok(output) = runner.run(&request) else {
        return Ok(Vec::new());
    };
    if output.status.code() != Some(0) {
        return Ok(Vec::new());
    }
    let text = String::from_utf8(output.stdout).map_err(|_| Unmodeled)?;
    Ok(text
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Native-only (spec 0075 R13): the critical-path coverage of the repo at `cwd`, when it is
/// above 25% of the tracked files.
///
/// # Errors
/// A git answer that is not UTF-8.
pub fn scan_critical_coverage(
    cwd: &Path,
    config: &Config,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<Option<CriticalCoverage>, Unmodeled> {
    let entries = critical_entries(config);
    if entries.is_empty() {
        return Ok(None);
    }
    let files = tracked_files(cwd, runner, env)?;
    Ok(critical_coverage(&files, &entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(n_src: usize, n_other: usize) -> Vec<String> {
        (0..n_src)
            .map(|i| format!("src/auth/f{i}.ts"))
            .chain((0..n_other).map(|i| format!("docs/d{i}.txt")))
            .collect()
    }

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    // Covers: R13
    #[test]
    fn thirty_percent_coverage_warns_and_names_the_heaviest_entries() {
        let tree = files(3, 7);
        let got = critical_coverage(&tree, &list(&["src/auth/**", "src/auth", "docs/d1.txt"]));
        let got = got.unwrap_or(CriticalCoverage {
            percent: 0,
            top: Vec::new(),
        });
        // 3 files under src/auth plus docs/d1.txt, of 10.
        assert_eq!(got.percent, 40);
        assert_eq!(got.top.first().map(|(_, n)| *n), Some(3));
        assert!(got.top.len() <= TOP_ENTRIES);
    }

    // Covers: R13
    #[test]
    fn exactly_the_threshold_and_prose_only_areas_do_not_warn() {
        // 25% exactly is not "more than 25%".
        assert!(critical_coverage(&files(1, 3), &list(&["src/auth/**"])).is_none());
        // Prose entries and entries matching nothing are ignored.
        let prose = list(&[
            "money and credentials",
            "render/sync writes in the user's repo",
            "nothing/here/**",
        ]);
        assert!(critical_coverage(&files(9, 1), &prose).is_none());
    }

    // Covers: R13
    #[test]
    fn bare_words_count_only_as_existing_paths() {
        let tree = list(&["billing/a.ts", "billing/b.ts", "README.md", "x/y.ts"]);
        assert!(critical_coverage(&tree, &list(&["billing"])).is_some());
        assert!(critical_coverage(&tree, &list(&["payments"])).is_none());
    }
}
