//! `navori receipt batch <feature> --member <slug>=<branch>...`, native only (issue #2132):
//! prints the paths of a `batch/<area>` branch that no member branch's sealed review covers.
//! Read-only: it writes no state and `receipt sign` / `navori merge` never read it. The decision
//! lives in [`navori_core::diagnose::receipt_batch`]; this file is argv, the member lookup and
//! the merge-grade evidence read ([`Live`], the reader `navori merge` uses).
//!
//! The command has no counterpart in the frozen TS, so nothing here delegates.

use std::ffi::OsString;
use std::path::PathBuf;

use navori_core::autonomy::github::Gh;
use navori_core::autonomy::live::Live;
use navori_core::autonomy::merge::{Facts as _, Worktree};
use navori_core::diagnose::receipt_batch::{
    BatchOptions, MemberInput, batch_delta, critical_entries_at, member_evidence,
};
use navori_core::diagnose::receipt_sign::read_facts;
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;
use navori_core::state_files::is_feature_slug;

use crate::native_io::Output;
use crate::receipt_usage::{BATCH, RECEIPT_PARENT};
use crate::{NativeCall, Outcome};

/// `receipt batch`.
#[must_use]
pub fn run_batch(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(batch(call.args).emit())
}

/// The arguments after `receipt batch`.
#[derive(Default)]
struct Parsed {
    feature: Option<String>,
    members: Vec<String>,
    target: Option<String>,
    cwd: Option<String>,
    json: bool,
}

/// `None` for anything that is not a known flag (a repeated single, a flag without a value, a
/// second positional).
fn parse(tokens: &[&str]) -> Option<Parsed> {
    let mut out = Parsed::default();
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        index += 1;
        let Some(body) = token.strip_prefix("--") else {
            if token.starts_with('-') || out.feature.is_some() {
                return None;
            }
            out.feature = Some(token.to_owned());
            continue;
        };
        if body == "json" {
            out.json = true;
            continue;
        }
        let (name, inline) = body
            .split_once('=')
            .map_or((body, None), |(n, v)| (n, Some(v)));
        let value = match inline {
            Some(value) => value,
            None => {
                let next = *tokens.get(index)?;
                index += 1;
                if next.starts_with("--") {
                    return None;
                }
                next
            }
        };
        if value.is_empty() {
            return None;
        }
        match name {
            "member" => out.members.push(value.to_owned()),
            "target" if out.target.is_none() => out.target = Some(value.to_owned()),
            "cwd" if out.cwd.is_none() => out.cwd = Some(value.to_owned()),
            _ => return None,
        }
    }
    Some(out)
}

fn fail(why: &str) -> Output {
    Output {
        stderr: format!("ERROR: {why}\n"),
        code: 1,
        ..Output::default()
    }
}

fn usage(message: &str) -> Output {
    Output::usage(&BATCH, RECEIPT_PARENT, Some(message.to_owned()))
}

/// `<slug>=<branch>`.
fn split_member(spec: &str) -> Result<(&str, &str), Output> {
    match spec.split_once('=') {
        Some((slug, branch)) if is_feature_slug(slug) && !branch.is_empty() => Ok((slug, branch)),
        _ => Err(usage(&format!(
            "--member must be <slug>=<branch> with a valid feature slug, got \"{spec}\""
        ))),
    }
}

fn batch(args: &[OsString]) -> Output {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let rest: Vec<&str> = argv.iter().skip(2).map(String::as_str).collect();
    if rest.iter().any(|a| *a == "--help" || *a == "-h") {
        return Output::usage(&BATCH, RECEIPT_PARENT, None);
    }
    let Some(parsed) = parse(&rest) else {
        return usage("Invalid arguments.");
    };
    let Some(feature) = parsed.feature.as_deref() else {
        return usage("Missing required positional argument: FEATURE");
    };
    if !is_feature_slug(feature) {
        return usage("FEATURE is not a valid feature slug");
    }
    let mut specs = Vec::new();
    for spec in &parsed.members {
        match split_member(spec) {
            Ok(member) => specs.push(member),
            Err(output) => return output,
        }
    }
    if specs.is_empty() {
        return usage("Missing required argument: --member");
    }
    let cwd = match &parsed.cwd {
        Some(dir) => PathBuf::from(dir),
        None => match std::env::current_dir() {
            Ok(dir) => dir,
            Err(_) => return fail("cannot read the current directory"),
        },
    };
    let cwd_text = cwd.to_string_lossy().into_owned();
    let target = match &parsed.target {
        Some(target) => target.clone(),
        None => match read_facts(&cwd_text, None) {
            Some(facts) => facts.target,
            None => {
                return fail(
                    "cannot read the target from navori.config.json (prTarget or branchBase): pass --target <branch>",
                );
            }
        },
    };
    let Some(criticals) = critical_entries_at(&cwd_text) else {
        return fail("cannot read navori.config.json: the critical areas decide what is delta");
    };
    let env = process_env();
    let live = Live {
        checkout: &cwd,
        home: None,
        exe: None,
        env: &env,
        runner: &RealRunner,
        session: None,
    };
    let worktrees = match live.worktrees() {
        Ok(list) => list,
        Err(refusal) => return fail(&format!("the worktrees cannot be listed ({refusal})")),
    };
    let mut members = Vec::new();
    for (slug, branch) in specs {
        let mut on_branch = worktrees
            .iter()
            .filter(|w| w.linked && w.branch.as_deref() == Some(branch));
        let (Some(worktree), None) = (on_branch.next(), on_branch.next()) else {
            return fail(&format!(
                "member {slug}: there is no single linked worktree on {branch}: run this before removing the member worktree"
            ));
        };
        if !worktree.clean {
            return fail(&format!(
                "member {slug}: the worktree {} has uncommitted changes",
                worktree.path.display()
            ));
        }
        members.push(MemberInput {
            feature: slug.to_owned(),
            branch: branch.to_owned(),
            worktree: worktree.path.clone(),
            head: worktree.head.clone(),
        });
    }
    // A ci receipt is read against its PR's CI run, as `navori merge` does (#2168): the open PR
    // whose head is the member's. Without `gh`, or without such a PR, a ci receipt vouches for
    // nothing.
    let open_prs = Gh {
        runner: &RealRunner,
        env: &env,
        cwd: &cwd,
    }
    .pr_list_open()
    .unwrap_or_default();
    // What `navori merge` reads of one PR worktree, read for each member: an APPROVED sealed
    // review (`Live::review`, not the optional one `check_receipt` tolerates) and a receipt.
    let validate = |member: &MemberInput| -> Result<String, String> {
        let worktree: &Worktree = worktrees
            .iter()
            .find(|w| w.path == member.worktree)
            .ok_or_else(|| "its worktree is gone".to_owned())?;
        let review = live
            .review(worktree, &member.feature, &target)
            .map_err(|r| format!("the review cannot be read ({r})"))?;
        let pr = open_prs
            .iter()
            .find(|pr| pr.head_ref == member.branch && pr.head_oid == member.head)
            .map(|pr| pr.number);
        let receipt = match pr {
            Some(pr) => live.receipt_for_pr(worktree, &member.feature, &target, pr),
            None => live.receipt(worktree, &member.feature, &target),
        }
        .map_err(|r| format!("the receipt cannot be read ({r})"))?;
        member_evidence(&review, &receipt)
    };
    let report = batch_delta(
        &BatchOptions {
            feature,
            cwd: &cwd_text,
            target: &target,
            criticals: &criticals,
            runner: &RealRunner,
            env: &env,
        },
        &members,
        &validate,
    );
    match report {
        Ok(report) if parsed.json => Output {
            stdout: format!(
                "{}\n",
                serde_json::to_string_pretty(&report.to_json()).unwrap_or_default()
            ),
            ..Output::default()
        },
        Ok(report) => Output {
            stdout: report.to_text(),
            ..Output::default()
        },
        Err(why) => fail(&why),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    #[test]
    fn members_repeat_and_everything_else_is_single() {
        let parsed = parse(&[
            "batch-x",
            "--member",
            "a=feat-a",
            "--member=b=feat-b",
            "--target",
            "dev",
            "--json",
        ])
        .expect("parses");
        assert_eq!(parsed.feature.as_deref(), Some("batch-x"));
        assert_eq!(parsed.members, ["a=feat-a", "b=feat-b"]);
        assert_eq!(parsed.target.as_deref(), Some("dev"));
        assert!(parsed.json);
        for bad in [
            &["x", "y"][..],
            &["x", "--target", "a", "--target=b"],
            &["x", "--member"],
            &["x", "--nope", "1"],
            &["x", "--target", "--json"],
        ] {
            assert!(parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_member_is_slug_equals_branch() {
        assert_eq!(split_member("a=feat/a").ok(), Some(("a", "feat/a")));
        for bad in ["a", "=b", "a=", "A B=x"] {
            let out = split_member(bad).expect_err(bad);
            assert_eq!(out.code, 1, "{bad}");
        }
    }
}
