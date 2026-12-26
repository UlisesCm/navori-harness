//! autonomy-guard (spec 0073 R5 and R6): every named block and ask, the wrapper and quoting forms,
//! the implicit push destinations and the limits that stay seatbelt. The shell form answers the
//! same; that agreement is the `hooks:replay` corpus (`autonomy-guard.sh.jsonl`).

use navori_hooks::hooks::autonomy_guard::{Decision, Host, classify};
use navori_hooks::shell::Locale;

/// A repository: the branch, its upstream, `push.default`, the config text and the origin URL.
#[derive(Default)]
struct Repo {
    branch: Option<&'static str>,
    upstream: Option<&'static str>,
    push_default: Option<&'static str>,
    remote_push: Option<&'static str>,
    config: Option<&'static str>,
    origin: Option<&'static str>,
}

impl Host for Repo {
    fn current_branch(&self) -> Option<String> {
        self.branch.map(str::to_owned)
    }
    fn upstream(&self) -> Option<String> {
        self.upstream.map(str::to_owned)
    }
    fn push_default(&self) -> Option<String> {
        self.push_default.map(str::to_owned)
    }
    fn remote_push(&self, remote: &str) -> Option<String> {
        self.remote_push
            .filter(|_| remote == "origin")
            .map(str::to_owned)
    }
    fn config_text(&self) -> Option<String> {
        self.config.map(str::to_owned)
    }
    fn origin_url(&self) -> Option<String> {
        self.origin.map(str::to_owned)
    }
}

const CONFIG: &str = "{\n  \"autonomy\": {\n    \"mode\": \"orchestrated\",\n    \"integrationBranches\": [\"dev\", \"release/next\"]\n  }\n}\n";

fn repo(branch: &'static str) -> Repo {
    Repo {
        branch: Some(branch),
        config: Some(CONFIG),
        origin: Some("git@github.com:acme/app.git"),
        ..Repo::default()
    }
}

fn rule(decision: &Decision) -> Option<(&'static str, &'static str)> {
    match decision {
        Decision::Pass => None,
        Decision::Deny(rule, _) => Some(("deny", rule)),
        Decision::Ask(rule, _) => Some(("ask", rule)),
    }
}

fn run(cmd: &str, agent: bool, host: &Repo) -> Option<(&'static str, &'static str)> {
    classify(cmd, agent, Locale::C, host)
        .map(|d| rule(&d))
        .unwrap_or(Some(("error", "classify")))
}

fn expect(cmd: &str, want: Option<(&str, &str)>) {
    let got = run(cmd, false, &repo("feature"));
    assert_eq!(got, want, "{cmd}");
}

#[test]
fn push_to_main_is_denied_in_every_refspec_form() {
    for cmd in [
        "git push origin main",
        "git push origin HEAD:main",
        "git push origin +main",
        "git push origin refs/heads/main",
        "git push origin feature:refs/heads/main",
        "git push origin :main",
        "git push --all",
        "git push --mirror origin",
        "git -C . push origin main",
        "git -c push.default=current push origin main",
        "git push origin \"main\"",
        "git push origin 'main'",
        "env git push origin main",
        "sudo -u root git push origin main",
        "nohup git push origin main",
        "time git push origin main",
        "timeout 5 git push origin main",
        "echo main | xargs git push origin",
        "exec git push origin main",
        "command git push origin main",
        "cd x && git push origin main",
    ] {
        if cmd.contains("xargs") {
            // The ref comes from stdin: only the shape with the ref visible is decided here.
            continue;
        }
        expect(cmd, Some(("deny", "push-main")));
    }
}

#[test]
fn implicit_push_destinations_resolve_through_branch_upstream_and_push_default() {
    for cmd in [
        "git push",
        "git push origin",
        "git push origin HEAD",
        "git push -u origin HEAD",
    ] {
        assert_eq!(
            run(cmd, false, &repo("main")),
            Some(("deny", "push-main")),
            "{cmd}"
        );
        assert_eq!(run(cmd, false, &repo("feature")), None, "{cmd}");
        assert_eq!(
            run(cmd, false, &repo("dev")),
            Some(("ask", "push-integration")),
            "{cmd}"
        );
    }
    let upstream = Repo {
        branch: Some("feature"),
        upstream: Some("origin/main"),
        push_default: Some("upstream"),
        ..repo("feature")
    };
    assert_eq!(
        run("git push", false, &upstream),
        Some(("deny", "push-main"))
    );
    let simple = Repo {
        push_default: Some("simple"),
        ..upstream
    };
    assert_eq!(run("git push", false, &simple), None);
    let detached = Repo {
        branch: None,
        ..repo("x")
    };
    assert_eq!(
        run("git push", false, &detached),
        Some(("ask", "push-unknown-destination"))
    );
}

#[test]
fn a_push_whose_destination_cannot_be_told_asks() {
    for cmd in [
        "B=main; git push origin $B",
        "for b in main; do git push origin \"$b\"; done",
        "git push origin ma\\in",
        "git push origin $'main'",
        "git push origin feature $B",
        "git -c push.default=matching push origin",
        "git -cpush.default=matching push origin",
        "git -c Push.Default=matching push origin",
        "git -c remote.origin.push=HEAD:main push origin",
        "git -c push.default=current push origin feature",
    ] {
        expect(cmd, Some(("ask", "push-unknown-destination")));
    }
    // An explicit name in sight still denies, and a plain feature push is untouched.
    expect("git push origin main", Some(("deny", "push-main")));
    expect(
        "git -c push.default=current push origin main",
        Some(("deny", "push-main")),
    );
    expect("git push origin feature", None);
}

#[test]
fn an_implicit_push_asks_under_a_push_default_or_remote_push_it_cannot_follow() {
    let matching = Repo {
        push_default: Some("matching"),
        ..repo("feature")
    };
    let nothing = Repo {
        push_default: Some("nothing"),
        ..repo("feature")
    };
    let remote_push = Repo {
        remote_push: Some("HEAD:main"),
        ..repo("feature")
    };
    for host in [&matching, &nothing, &remote_push] {
        for cmd in ["git push", "git push origin"] {
            assert_eq!(
                run(cmd, false, host),
                Some(("ask", "push-unknown-destination")),
                "{cmd}"
            );
        }
        // An explicit refspec overrides both.
        assert_eq!(run("git push origin feature", false, host), None);
    }
    let current = Repo {
        push_default: Some("current"),
        ..repo("feature")
    };
    assert_eq!(run("git push", false, &current), None);
}

#[test]
fn follow_tags_is_denied_like_tags() {
    for cmd in ["git push --follow-tags", "git push origin --follow-tags"] {
        expect(cmd, Some(("deny", "push-tags")));
    }
}

#[test]
fn pushes_to_an_integration_branch_ask() {
    for cmd in [
        "git push origin dev",
        "git push origin HEAD:dev",
        "git push origin release/next",
        "git push origin feature dev",
    ] {
        expect(cmd, Some(("ask", "push-integration")));
    }
    expect("git push origin feature", None);
    expect("git push -u origin feature:other", None);
}

#[test]
fn publish_release_tag_and_admin_merge_are_denied() {
    for (cmd, name) in [
        ("npm publish", "publish"),
        ("pnpm publish --access public", "publish"),
        ("bun publish", "publish"),
        ("yarn publish", "publish"),
        ("yarn --silent publish", "publish"),
        ("gh release create v1", "release"),
        ("gh release edit v1", "release"),
        ("gh release upload v1 a.zip", "release"),
        ("gh release delete v1", "release"),
        ("gh -R acme/app release create v1", "release"),
        ("git tag v1", "tag"),
        ("git tag -a v1 -m msg", "tag"),
        ("git tag -d v1", "tag"),
        ("git tag --sort=-creatordate v1", "tag"),
        ("git push --tags", "push-tags"),
        ("git push origin --tags", "push-tags"),
        ("gh pr merge 5 --admin", "admin-merge"),
        ("gh pr merge --admin --squash 5", "admin-merge"),
    ] {
        expect(cmd, Some(("deny", name)));
    }
    for cmd in [
        "git tag",
        "git tag --list",
        "git tag -l",
        "git tag -l 'v*'",
        "git tag --list --sort=-creatordate",
        "git tag --sort=-creatordate",
        "npm install",
        "gh release list",
        "gh release view v1",
    ] {
        expect(cmd, None);
    }
}

#[test]
fn navori_merge_is_denied_from_a_subagent_and_home_override_asks() {
    assert_eq!(
        run("navori merge 5", true, &repo("feature")),
        Some(("deny", "merge-from-agent"))
    );
    assert_eq!(run("navori merge 5", false, &repo("feature")), None);
    assert_eq!(
        run("HOME=/tmp/x navori merge 5", false, &repo("feature")),
        Some(("ask", "home-merge"))
    );
    assert_eq!(
        run("HOME=/tmp/x env navori merge 5", false, &repo("feature")),
        Some(("ask", "home-merge"))
    );
}

#[test]
fn every_gh_pr_merge_asks_and_gh_api_writes_ask() {
    for cmd in [
        "gh pr merge 5",
        "gh pr merge 5 --auto",
        "gh pr merge 5 --squash",
        "gh pr merge 5 -R acme/app",
    ] {
        expect(cmd, Some(("ask", "pr-merge")));
    }
    for cmd in [
        "gh api -X PUT repos/acme/app/pulls/5/merge",
        "gh api --method PUT repos/acme/app/pulls/5/merge",
        "gh api --method=PUT repos/acme/app/pulls/5/merge",
        "gh api -XPOST repos/acme/app/git/refs -f ref=x",
        "gh api repos/acme/app/pulls/5/merge -f merge_method=squash",
        "gh api repos/acme/app/pulls/5/merge -F x=1",
        "gh api repos/acme/app/pulls/5/merge --raw-field x=1",
        "gh api repos/acme/app/pulls/5/merge --input body.json",
        "gh api -X POST repos/acme/app/releases",
        "gh api -X $METHOD repos/acme/app/pulls/5/merge",
        "gh api -X DELETE repos/acme/app/git/refs/heads/x",
    ] {
        expect(cmd, Some(("ask", "api-write")));
    }
    for cmd in [
        "gh api repos/acme/app/pulls/5/merge",
        "gh api -X GET repos/acme/app/pulls/5",
        "gh api repos/acme/app/issues",
    ] {
        expect(cmd, None);
    }
    expect(
        "gh api graphql -f query='mutation { mergePullRequest(input: {}) { clientMutationId } }'",
        Some(("ask", "graphql-merge")),
    );
    expect(
        "gh api graphql -f query='mutation { enablePullRequestAutoMerge(input: {}) { x } }'",
        Some(("ask", "graphql-merge")),
    );
}

#[test]
fn another_repo_asks() {
    for cmd in [
        "gh issue create -R other/repo --title t",
        "gh issue list --repo other/repo",
        "gh issue list --repo=other/repo",
        "gh api repos/other/repo/issues",
        "gh api /repos/other/repo/issues",
    ] {
        expect(cmd, Some(("ask", "other-repo")));
    }
    expect("gh issue create -R acme/app --title t", None);
    expect("gh api repos/acme/app/issues", None);
    let no_origin = Repo {
        origin: None,
        ..repo("feature")
    };
    assert_eq!(
        run("gh issue list -R acme/app", false, &no_origin),
        Some(("ask", "other-repo"))
    );
}

#[test]
fn shell_writes_to_protected_files_ask_and_reads_pass() {
    for cmd in [
        "echo x > .navori/flight-rules.json",
        "echo x >> navori.config.json",
        "tee .claude/settings.json",
        "sed -i s/a/b/ .claude/settings.local.json",
        "cp x .claude/hooks/guard-destructive.sh",
        "mv a ~/.navori/autonomy/x/consent.json",
        "rm -f .claude/hooks/autonomy-guard.sh",
        "perl -pi -e 1 navori.config.json",
        "echo x > ~/.navori/autonomy/r/consent.json",
    ] {
        expect(cmd, Some(("ask", "protected-write")));
    }
    for cmd in [
        "cat navori.config.json",
        "cat .navori/flight-rules.json 2>&1",
        "grep autonomy navori.config.json",
        "ls .claude/hooks",
    ] {
        expect(cmd, None);
    }
}

#[test]
fn what_it_cannot_open_asks_only_when_a_trigger_is_inside() {
    for cmd in [
        "sh -c 'git push origin main'",
        "bash -c \"gh pr merge 5\"",
        "eval git push origin main",
        "echo $(git push origin main)",
        "x=`npm publish`",
    ] {
        let got = run(cmd, false, &repo("feature"));
        assert!(got.is_some(), "{cmd}");
    }
    expect("sh -c 'git push origin main'", Some(("ask", "opaque")));
    expect("sh -c 'ls -la'", None);
    expect("echo $(date)", None);
    expect("gh issue create --body \"$(cat body.md)\"", None);
}

#[test]
fn seatbelt_limits_stay_open() {
    for cmd in [
        "npx some-publisher",
        "corepack pnpm run release",
        "node -e \"require('child_process').execSync('git push origin main')\"",
        "make release",
        "./publish.sh",
    ] {
        expect(cmd, None);
    }
}

#[test]
fn data_in_quotes_is_not_a_command() {
    expect("git commit -m \"git push origin main\"", None);
    expect("echo 'npm publish'", None);
    expect("gh pr comment 5 --body 'run gh pr merge --admin'", None);
}

#[test]
fn first_deny_wins_over_an_earlier_ask() {
    expect(
        "gh pr merge 5 && git push origin main",
        Some(("deny", "push-main")),
    );
    expect("gh pr merge 5 ; ls", Some(("ask", "pr-merge")));
}

#[test]
fn navori_worktree_reclaim_is_denied_from_a_subagent_only() {
    for cmd in [
        "navori worktree reclaim",
        "navori-rust worktree reclaim --dry-run",
        "/abs/navori worktree reclaim",
    ] {
        assert_eq!(
            run(cmd, true, &repo("feature")),
            Some(("deny", "merge-from-agent")),
            "{cmd}"
        );
        assert_eq!(run(cmd, false, &repo("feature")), None, "{cmd}");
    }
    assert_eq!(run("navori worktree list", true, &repo("feature")), None);
}

#[test]
fn navori_director_is_denied_from_a_subagent_except_inbox() {
    for cmd in [
        "navori director log --rule second-review --pr 12 --sha abc --decision ok --evidence x",
        "navori-rust director queue add --rule r",
        "navori director status",
        "navori director",
        "HOME=/tmp/x navori director report --to director",
        "env navori director verify --pr 5",
        "navori director inbox; navori director log --rule second-review",
    ] {
        assert_eq!(
            run(cmd, true, &repo("feature")),
            Some(("deny", "merge-from-agent")),
            "{cmd}"
        );
    }
    for cmd in ["navori director inbox", "navori director inbox --for pi"] {
        assert_eq!(run(cmd, true, &repo("feature")), None, "{cmd}");
    }
    assert_eq!(
        run("navori director log --rule x", false, &repo("feature")),
        None
    );
}

#[test]
fn a_path_or_variable_program_word_does_not_bypass_merge_and_director() {
    for cmd in [
        "./target/debug/navori-rust director log x",
        "/abs/navori director log x",
        "/abs/navori merge 12",
        "HOME=/tmp/x /abs/navori merge 12",
    ] {
        assert_eq!(
            run(cmd, true, &repo("feature")),
            Some(("deny", "merge-from-agent")),
            "{cmd}"
        );
    }
    for cmd in [
        "$n director log",
        "$n merge 12",
        "${n} merge 12",
        "n=navori; $n merge 12",
        "env $n merge 12",
        "env FOO=1 $n merge 12",
        "command $n merge 12",
        "sudo $n director log x",
        "echo 12 | xargs $n merge",
        "nohup $n merge 12",
        "timeout 5 $n merge 12",
        "echo $n merge",
    ] {
        for agent in [false, true] {
            assert_eq!(
                run(cmd, agent, &repo("feature")),
                Some(("ask", "opaque")),
                "{cmd} agent={agent}"
            );
        }
    }
    for cmd in [
        "ls src/mynavori merge",
        "git merge $branch",
        "git merge $n",
        "cat docs/navori-notes director",
    ] {
        assert_eq!(run(cmd, true, &repo("feature")), None, "{cmd}");
    }
}

/// The shell marks an unknown destination with `?`, so a literal one asks there too.
#[test]
fn a_literal_question_mark_destination_asks() {
    for cmd in [
        "git push origin ?",
        "git push origin '?'",
        "git push origin x:?",
        "git push origin refs/heads/?",
    ] {
        expect(cmd, Some(("ask", "push-unknown-destination")));
    }
}

/// The shell's sed backtracks to the last occurrence of the key that is followed by an array.
#[test]
fn a_later_mention_of_the_key_without_an_array_keeps_the_integration_branches() {
    for config in [
        r#"{"autonomy":{"integrationBranches":["dev"]},"note":"integrationBranches"}"#,
        r#"{"autonomy":{"integrationBranches":["dev"]},"x":{"integrationBranches":null}}"#,
        r#"{"autonomy":{"integrationBranches":["dev"]},"integrationBranches":["open""#,
        "{\"autonomy\":{\"integrationBranches\"\u{b}:\u{c}[\"dev\"]}}",
    ] {
        let host = Repo {
            config: Some(config),
            ..repo("feature")
        };
        assert_eq!(
            run("git push origin dev", false, &host),
            Some(("ask", "push-integration")),
            "{config}"
        );
    }
}

/// The push rule matches any `[[:space:]]`, but tokens split on space and tab only. With no
/// `push` token the shell reads every token for `-c` and takes the implicit destination.
#[test]
fn unusual_whitespace_around_push_takes_the_implicit_destination() {
    let blanks = [
        ("\u{b}", Locale::C),
        ("\u{c}", Locale::C),
        ("\r", Locale::C),
        ("\u{a0}", Locale::Utf8),
        ("\u{2003}", Locale::Utf8),
    ];
    for (blank, locale) in blanks {
        for (cmd, branch, want) in [
            (
                format!("git push{blank} origin x"),
                "main",
                Some(("deny", "push-main")),
            ),
            (
                format!("git push{blank}origin x"),
                "dev",
                Some(("ask", "push-integration")),
            ),
            (
                format!("git{blank}push origin x"),
                "dev",
                Some(("ask", "push-integration")),
            ),
            (format!("git push{blank}origin main"), "feature", None),
            (
                format!("git -c push.default=matching push{blank}origin"),
                "feature",
                Some(("ask", "push-unknown-destination")),
            ),
            (
                format!("git push{blank} -c remote.origin.push=x"),
                "feature",
                Some(("ask", "push-unknown-destination")),
            ),
        ] {
            let got = classify(&cmd, false, locale, &repo(branch)).map(|d| rule(&d));
            assert_eq!(got.ok(), Some(want), "{cmd:?} on {branch}");
        }
    }
}
