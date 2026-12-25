//! What `navori merge` and `doctor` read from and ask of GitHub, through `gh`.
//!
//! Every call goes through a [`ProcessRunner`], so a test answers it with a recorded `gh`. A `gh`
//! that cannot run, times out or exits non-zero is [`GhError`]: the caller refuses with "Sin
//! conexion" and never merges on a guess.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::MergeMethod;
use crate::process::{Env, ProcessRunner, Request};

const TIMEOUT: Duration = Duration::from_secs(60);

/// A `gh` call that did not give an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhError {
    /// `gh` is missing, timed out or exited non-zero.
    Failed,
    /// `gh` answered something that is not the expected JSON.
    Malformed(String),
}

impl fmt::Display for GhError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed => write!(f, "gh did not answer"),
            Self::Malformed(what) => write!(f, "gh answered something unexpected ({what})"),
        }
    }
}

impl std::error::Error for GhError {}

/// How one check of the rollup stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    /// Finished green (or neutral, or skipped).
    Passed,
    /// Not finished.
    Pending,
    /// Finished red.
    Failed,
}

/// One entry of `statusCheckRollup`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Workflow name; empty for a commit status.
    pub workflow: String,
    /// Job (check run name, or commit status context).
    pub job: String,
    /// Where it stands.
    pub state: CheckState,
    /// Concluded `SUCCESS`; false for a neutral or skipped check, which also counts as passed.
    pub succeeded: bool,
    /// The Actions run it belongs to; `None` for a commit status or a GitHub-app check.
    pub run: Option<u64>,
}

/// An Actions workflow run, as `gh api .../actions/runs/<id>` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    /// Id of the workflow file it runs; two workflows may share a name.
    pub workflow_id: u64,
    /// The commit it ran on.
    pub head_sha: String,
    /// The event that started it.
    pub event: String,
    /// The conclusion; `None` until it completes.
    pub conclusion: Option<String>,
}

/// The facts of a PR `navori merge` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pr {
    /// PR number.
    pub number: u64,
    /// `state == OPEN`.
    pub open: bool,
    /// Draft PR.
    pub draft: bool,
    /// Head lives in another repo.
    pub cross_repository: bool,
    /// Base branch.
    pub base: String,
    /// Head branch.
    pub head_ref: String,
    /// Head commit.
    pub head_oid: String,
    /// Paths the PR touches.
    pub files: Vec<String>,
    /// The check rollup.
    pub checks: Vec<Check>,
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The run id in the `detailsUrl` of an Actions job (`.../actions/runs/<id>/job/<id>`).
fn run_of(url: &str) -> Option<u64> {
    let (_, rest) = url.split_once("/actions/runs/")?;
    rest.split('/').next()?.parse().ok()
}

fn check_of(entry: &Value) -> Check {
    let kind = text(entry, "__typename");
    if kind == "StatusContext" {
        let state = match text(entry, "state").as_str() {
            "SUCCESS" => CheckState::Passed,
            "FAILURE" | "ERROR" => CheckState::Failed,
            _ => CheckState::Pending,
        };
        return Check {
            workflow: String::new(),
            job: text(entry, "context"),
            state,
            succeeded: state == CheckState::Passed,
            run: None,
        };
    }
    let state = if text(entry, "status") == "COMPLETED" {
        match text(entry, "conclusion").as_str() {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => CheckState::Passed,
            _ => CheckState::Failed,
        }
    } else {
        CheckState::Pending
    };
    let workflow = text(entry, "workflowName");
    // An app chooses its own `detailsUrl`: only a check with a workflow belongs to a run.
    let run = (!workflow.is_empty())
        .then(|| run_of(&text(entry, "detailsUrl")))
        .flatten();
    Check {
        workflow,
        job: text(entry, "name"),
        state,
        succeeded: state == CheckState::Passed && text(entry, "conclusion") == "SUCCESS",
        run,
    }
}

/// Parses the output of `gh api repos/{owner}/{repo}/actions/runs/<id>`.
///
/// # Errors
/// [`GhError::Malformed`] when it is not JSON or lacks a field the merge compares.
pub fn parse_workflow_run(bytes: &[u8]) -> Result<WorkflowRun, GhError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| GhError::Malformed(format!("workflow run: {error}")))?;
    let required = |key: &str| {
        let found = text(&value, key);
        if found.is_empty() {
            return Err(GhError::Malformed(format!("workflow run: no {key}")));
        }
        Ok(found)
    };
    let completed = required("status")? == "completed";
    Ok(WorkflowRun {
        workflow_id: value
            .get("workflow_id")
            .and_then(Value::as_u64)
            .ok_or_else(|| GhError::Malformed("workflow run: no workflow_id".to_owned()))?,
        head_sha: required("head_sha")?,
        event: required("event")?,
        conclusion: completed.then(|| required("conclusion")).transpose()?,
    })
}

/// Parses the output of `gh pr view --json ...`.
///
/// # Errors
/// [`GhError::Malformed`] when it is not JSON or lacks the head commit.
pub fn parse_pr(bytes: &[u8]) -> Result<Pr, GhError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| GhError::Malformed(format!("pr view: {error}")))?;
    let number = value
        .get("number")
        .and_then(Value::as_u64)
        .ok_or_else(|| GhError::Malformed("pr view: no number".to_owned()))?;
    let head_oid = text(&value, "headRefOid");
    if head_oid.is_empty() {
        return Err(GhError::Malformed("pr view: no headRefOid".to_owned()));
    }
    let files = value
        .get("files")
        .and_then(Value::as_array)
        .map(|files| {
            files
                .iter()
                .map(|file| text(file, "path"))
                .filter(|path| !path.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let checks = value
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .map(|rollup| rollup.iter().map(check_of).collect())
        .unwrap_or_default();
    Ok(Pr {
        number,
        open: text(&value, "state") == "OPEN",
        draft: value
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        cross_repository: value
            .get("isCrossRepository")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        base: text(&value, "baseRefName"),
        head_ref: text(&value, "headRefName"),
        head_oid,
        files,
        checks,
    })
}

/// One open PR as `director status` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrSummary {
    /// PR number.
    pub number: u64,
    /// Title.
    pub title: String,
    /// Draft PR.
    pub draft: bool,
    /// Base branch.
    pub base: String,
    /// Head branch.
    pub head_ref: String,
    /// Head commit.
    pub head_oid: String,
    /// The check rollup.
    pub checks: Vec<Check>,
}

/// What `director verify` reads of one PR, in any state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrState {
    /// PR number.
    pub number: u64,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    /// Draft PR.
    pub draft: bool,
    /// Base branch.
    pub base: String,
    /// Head commit.
    pub head_oid: String,
    /// When GitHub merged it.
    pub merged_at: Option<String>,
    /// The merge commit.
    pub merge_commit: Option<String>,
    /// The PR body (a closing keyword in it is read by [`closing_issues`]).
    pub body: String,
}

/// The issues a PR body closes: `Closes|Fixes|Resolves #N` (and their other tenses, any case, an
/// optional colon). GitHub links nothing on a PR into a non-default base (`dev`), so the body is
/// the only record of what the PR claims to close. Same-repo `#N` only, in order, once each.
#[must_use]
pub fn closing_issues(body: &str) -> Vec<u64> {
    const KEYWORDS: [&str; 9] = [
        "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
    ];
    let mut found: Vec<u64> = Vec::new();
    // Per line: a keyword and its `#N` on different lines are not a closing reference.
    for line in body.lines() {
        let mut words = line
            .split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
            .filter(|word| !word.is_empty())
            .peekable();
        while let Some(word) = words.next() {
            let keyword = word.trim_end_matches(':').to_ascii_lowercase();
            if !KEYWORDS.contains(&keyword.as_str()) {
                continue;
            }
            let Some(next) = words.peek() else { break };
            let digits = next
                .strip_prefix('#')
                .map(|rest| rest.trim_end_matches(['.', ';']));
            if let Some(number) = digits.and_then(|d| d.parse::<u64>().ok())
                && !found.contains(&number)
            {
                found.push(number);
            }
        }
    }
    found
}

fn summary_of(value: &Value) -> Result<PrSummary, GhError> {
    let number = value
        .get("number")
        .and_then(Value::as_u64)
        .ok_or_else(|| GhError::Malformed("pr list: no number".to_owned()))?;
    Ok(PrSummary {
        number,
        title: text(value, "title"),
        draft: value
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        base: text(value, "baseRefName"),
        head_ref: text(value, "headRefName"),
        head_oid: text(value, "headRefOid"),
        checks: value
            .get("statusCheckRollup")
            .and_then(Value::as_array)
            .map(|rollup| rollup.iter().map(check_of).collect())
            .unwrap_or_default(),
    })
}

/// Parses the output of `gh pr list --json ...`.
///
/// # Errors
/// [`GhError::Malformed`] when it is not a JSON array of PRs.
pub fn parse_pr_list(bytes: &[u8]) -> Result<Vec<PrSummary>, GhError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| GhError::Malformed(format!("pr list: {error}")))?;
    value
        .as_array()
        .ok_or_else(|| GhError::Malformed("pr list: not an array".to_owned()))?
        .iter()
        .map(summary_of)
        .collect()
}

/// Parses the output of `gh pr view --json number,state,...,mergedAt,mergeCommit`.
///
/// # Errors
/// [`GhError::Malformed`] when it is not JSON or lacks the number or the state.
pub fn parse_pr_state(bytes: &[u8]) -> Result<PrState, GhError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| GhError::Malformed(format!("pr view: {error}")))?;
    let number = value
        .get("number")
        .and_then(Value::as_u64)
        .ok_or_else(|| GhError::Malformed("pr view: no number".to_owned()))?;
    let state = text(&value, "state");
    if state.is_empty() {
        return Err(GhError::Malformed("pr view: no state".to_owned()));
    }
    let some = |raw: String| (!raw.is_empty()).then_some(raw);
    Ok(PrState {
        number,
        state,
        draft: value
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        base: text(&value, "baseRefName"),
        head_oid: text(&value, "headRefOid"),
        merged_at: some(text(&value, "mergedAt")),
        merge_commit: value
            .get("mergeCommit")
            .map(|commit| text(commit, "oid"))
            .and_then(some),
        body: text(&value, "body"),
    })
}

/// A `gh` in a directory, with the environment it runs under.
#[derive(Clone, Copy)]
pub struct Gh<'a> {
    /// Runs the process.
    pub runner: &'a dyn ProcessRunner,
    /// The whole environment of the child.
    pub env: &'a Env,
    /// The repo the call is about.
    pub cwd: &'a Path,
}

impl Gh<'_> {
    fn run(&self, args: &[&str]) -> Result<Vec<u8>, GhError> {
        let output = self
            .runner
            .run(&Request {
                program: "gh",
                args,
                cwd: self.cwd,
                env: self.env,
                input: None,
                timeout: TIMEOUT,
            })
            .map_err(|_| GhError::Failed)?;
        output
            .status
            .success()
            .then_some(output.stdout)
            .ok_or(GhError::Failed)
    }

    /// `gh pr view <n> --json ...`.
    ///
    /// # Errors
    /// [`GhError`].
    pub fn pr_view(&self, number: u64) -> Result<Pr, GhError> {
        let number = number.to_string();
        let bytes = self.run(&[
            "pr",
            "view",
            &number,
            "--json",
            "number,state,isDraft,isCrossRepository,baseRefName,headRefName,headRefOid,files,statusCheckRollup,mergeable",
        ])?;
        parse_pr(&bytes)
    }

    /// `gh pr list --state open --json ...`.
    ///
    /// # Errors
    /// [`GhError`].
    pub fn pr_list_open(&self) -> Result<Vec<PrSummary>, GhError> {
        let bytes = self.run(&[
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            "100",
            "--json",
            "number,title,isDraft,baseRefName,headRefName,headRefOid,statusCheckRollup",
        ])?;
        parse_pr_list(&bytes)
    }

    /// `gh pr view <n> --json ...` for any state, with the merge facts.
    ///
    /// # Errors
    /// [`GhError`].
    pub fn pr_state(&self, number: u64) -> Result<PrState, GhError> {
        let number = number.to_string();
        let bytes = self.run(&[
            "pr",
            "view",
            &number,
            "--json",
            "number,state,isDraft,baseRefName,headRefOid,mergedAt,mergeCommit,body",
        ])?;
        parse_pr_state(&bytes)
    }

    /// `gh api repos/{owner}/{repo}/actions/runs/<id>`.
    ///
    /// # Errors
    /// [`GhError`].
    pub fn workflow_run(&self, id: u64) -> Result<WorkflowRun, GhError> {
        let path = format!("repos/{{owner}}/{{repo}}/actions/runs/{id}");
        parse_workflow_run(&self.run(&["api", &path])?)
    }

    /// Whether issue `number` is open.
    ///
    /// # Errors
    /// [`GhError`].
    pub fn issue_is_open(&self, number: u64) -> Result<bool, GhError> {
        let number = number.to_string();
        let bytes = self.run(&["issue", "view", &number, "--json", "state"])?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| GhError::Malformed(format!("issue view: {error}")))?;
        Ok(value.get("state").and_then(Value::as_str) == Some("OPEN"))
    }

    /// `gh pr merge <n> --<method> --match-head-commit <sha>`: GitHub refuses when the head moved.
    ///
    /// # Errors
    /// [`GhError::Failed`] when the merge did not happen.
    pub fn pr_merge(&self, number: u64, method: MergeMethod, sha: &str) -> Result<(), GhError> {
        let number = number.to_string();
        let flag = format!("--{}", method.as_str());
        self.run(&["pr", "merge", &number, &flag, "--match-head-commit", sha])
            .map(|_| ())
    }

    /// The rule types GitHub applies to `branch` (`gh api repos/{owner}/{repo}/rules/branches/<b>`).
    ///
    /// # Errors
    /// [`GhError`].
    pub fn branch_rule_types(&self, branch: &str) -> Result<Vec<String>, GhError> {
        let path = format!("repos/{{owner}}/{{repo}}/rules/branches/{branch}");
        let bytes = self.run(&["api", &path])?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| GhError::Malformed(format!("rules: {error}")))?;
        let rules = value
            .as_array()
            .ok_or_else(|| GhError::Malformed("rules: not an array".to_owned()))?;
        Ok(rules.iter().map(|rule| text(rule, "type")).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autonomy_github_pr_view_maps_checks() {
        let json = r#"{"number":4,"state":"OPEN","isDraft":false,"isCrossRepository":false,
            "baseRefName":"dev","headRefName":"feat/x","headRefOid":"abc",
            "files":[{"path":"a.rs"},{"path":"b.rs"}],
            "statusCheckRollup":[
              {"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://github.com/o/r/actions/runs/77/job/5"},
              {"__typename":"CheckRun","name":"e2e","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE"},
              {"__typename":"CheckRun","name":"lint","workflowName":"CI","status":"IN_PROGRESS","conclusion":""},
              {"__typename":"StatusContext","context":"ci/x","state":"PENDING"}]}"#;
        let pr = parse_pr(json.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert!(pr.open && !pr.draft && !pr.cross_repository);
        assert_eq!(pr.files, ["a.rs", "b.rs"]);
        let states: Vec<CheckState> = pr.checks.iter().map(|c| c.state).collect();
        assert_eq!(
            states,
            [
                CheckState::Passed,
                CheckState::Failed,
                CheckState::Pending,
                CheckState::Pending
            ]
        );
        assert_eq!(pr.checks[1].workflow, "CI");
        assert_eq!(pr.checks[1].job, "e2e");
        assert!(pr.checks[0].succeeded && !pr.checks[1].succeeded);
        assert_eq!(pr.checks[0].run, Some(77));
        assert_eq!(pr.checks[1].run, None);
    }

    #[test]
    fn autonomy_github_check_run_needs_a_workflow_and_skipped_is_not_success() {
        let json = r#"{"number":4,"headRefOid":"abc","statusCheckRollup":[
              {"__typename":"CheckRun","name":"app","workflowName":"","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://github.com/o/r/actions/runs/77/job/5"},
              {"__typename":"CheckRun","name":"lint","workflowName":"CI","status":"COMPLETED","conclusion":"SKIPPED","detailsUrl":"https://github.com/o/r/actions/runs/78/job/6"}]}"#;
        let pr = parse_pr(json.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(pr.checks[0].run, None);
        assert_eq!(pr.checks[1].run, Some(78));
        assert_eq!(pr.checks[1].state, CheckState::Passed);
        assert!(!pr.checks[1].succeeded);
    }

    #[test]
    fn autonomy_github_workflow_run_has_no_conclusion_until_it_completes() {
        let run = |status: &str, conclusion: &str| {
            parse_workflow_run(
                format!(
                    r#"{{"workflow_id":5,"head_sha":"abc","event":"pull_request","status":"{status}","conclusion":{conclusion}}}"#
                )
                .as_bytes(),
            )
        };
        let done = run("completed", r#""cancelled""#).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(done.conclusion.as_deref(), Some("cancelled"));
        assert_eq!((done.workflow_id, done.event.as_str()), (5, "pull_request"));
        // A rerun keeps the run id and goes back to in progress.
        let rerun = run("in_progress", "null").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(rerun.conclusion, None);
        assert!(run("completed", "null").is_err());
        assert!(parse_workflow_run(b"{}").is_err());
    }

    #[test]
    fn autonomy_github_pr_list_and_state_parse_the_director_views() {
        let list = parse_pr_list(
            br#"[{"number":4,"title":"t","isDraft":false,"baseRefName":"dev","headRefName":"feat/x","headRefOid":"abc","statusCheckRollup":[]},{"number":5}]"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].head_ref, "feat/x");
        assert!(list[1].draft, "a missing flag is not eligible");
        assert!(parse_pr_list(b"{}").is_err());
        assert!(parse_pr_list(br#"[{"title":"no number"}]"#).is_err());
        let merged = parse_pr_state(
            br#"{"number":4,"state":"MERGED","isDraft":false,"baseRefName":"dev","headRefOid":"abc","mergedAt":"2026-12-05T10:00:00Z","mergeCommit":{"oid":"def"}}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(merged.merge_commit.as_deref(), Some("def"));
        assert_eq!(merged.merged_at.as_deref(), Some("2026-12-05T10:00:00Z"));
        let open =
            parse_pr_state(br#"{"number":4,"state":"OPEN","mergedAt":null,"mergeCommit":null}"#)
                .unwrap_or_else(|e| panic!("{e}"));
        assert!(open.merged_at.is_none() && open.merge_commit.is_none());
        assert!(parse_pr_state(br#"{"number":4}"#).is_err());
        assert!(parse_pr_state(b"nope").is_err());
    }

    #[test]
    fn director_verify_reads_the_closing_keywords_of_a_body() {
        let body = "Batch of the repo area.\n\nCloses #12\nfixes: #13, resolved #14.\nCLOSES #12 again\nSee #99 and closes the loop; Closes owner/repo#7; closing #5\n- Fixes\n#6";
        assert_eq!(closing_issues(body), [12, 13, 14]);
        assert!(closing_issues("no keyword, only #3").is_empty());
        // GitHub closes only the ref right after each keyword: "To link multiple issues, use the
        // full syntax for each issue" (docs, "Linking a pull request to an issue").
        assert_eq!(closing_issues("Closes #12 and #13"), [12]);
        assert_eq!(closing_issues("Fixes #12, #13"), [12]);
        assert_eq!(closing_issues("Closes #12, closes #13"), [12, 13]);
        assert!(closing_issues("").is_empty());
        let state = parse_pr_state(
            br#"{"number":4,"state":"OPEN","isDraft":false,"baseRefName":"dev","headRefOid":"abc","body":"Closes #8"}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(closing_issues(&state.body), [8]);
    }

    #[test]
    fn autonomy_github_missing_fields_are_not_eligible() {
        let pr = parse_pr(br#"{"number":1,"headRefOid":"abc"}"#).unwrap_or_else(|e| panic!("{e}"));
        assert!(!pr.open && pr.draft && pr.cross_repository && pr.checks.is_empty());
        assert!(parse_pr(b"not json").is_err());
        assert!(parse_pr(br#"{"number":1}"#).is_err());
    }
}
