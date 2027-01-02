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
        "gh api repos/other/repo/issues -f title=x",
        "gh api -X DELETE /repos/other/repo/issues/comments/1",
    ] {
        expect(cmd, Some(("ask", "other-repo")));
    }
    // A known read of another repo passes.
    for cmd in [
        "gh issue list --repo other/repo",
        "gh issue list --repo=other/repo",
        "gh pr view 1 -R other/repo",
        "gh api repos/other/repo/issues",
        "gh api /repos/other/repo/issues --jq '.[] | .id'",
        "gh api -X GET repos/other/repo/issues -f per_page=1",
    ] {
        expect(cmd, None);
    }
    expect("gh issue create -R acme/app --title t", None);
    expect("gh api repos/acme/app/issues", None);
    let no_origin = Repo {
        origin: None,
        ..repo("feature")
    };
    assert_eq!(
        run("gh issue close 1 -R acme/app", false, &no_origin),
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

/// A separator inside a quoted word cuts the segment: a `gh api` call that goes on after it
/// may write with what was cut off, so it is not a known read.
#[test]
fn a_gh_api_call_that_goes_on_after_a_cut_is_not_a_known_read() {
    for cmd in [
        "gh api \"repos/other/repo/x?a=1&b=2\" -fbody=1",
        "gh api 'repos/other/repo/x?a=1&b=2' -f body=1",
        "gh api repos/other/repo/x?a=1\\&b=2 -fbody=1",
        "gh api repos/other/repo/x --jq '.a|.b' -f body=1",
        "gh api \"repos/other/repo/x?a&b\" $FLAGS",
        "gh api \"repos/a/b?x&y\" -fbody=1",
        "bash -c 'gh api \"repos/a/b?x&y\" -fbody=1'",
    ] {
        let got = run(cmd, false, &repo("feature"));
        assert!(
            matches!(got, Some(("ask", "other-repo" | "opaque"))),
            "expected an ask for {cmd:?}, got {got:?}"
        );
    }
    for cmd in [
        "gh api repos/other/repo/pulls --jq '.[] | .title'",
        "gh api repos/other/repo/pulls --jq '.[]|.title'",
        "gh api \"repos/other/repo/pulls?state=open&per_page=5\"",
        "gh api \"repos/other/repo/pulls?state=open&per_page=5\" | head -n 1",
        "gh pr view 1 -R other/repo --jq '.a|.b' --json a",
        "gh pr view 1 -R other/repo && grep \"a|b\" notes",
        "echo \"a&b\"; gh issue list -R other/repo",
    ] {
        expect(cmd, None);
    }
}

#[test]
fn a_redirect_counts_only_when_it_targets_a_protected_path() {
    for cmd in [
        "cat .claude/hooks/x 2>/dev/null",
        "cat .claude/hooks/x > /tmp/copy",
        "grep autonomy navori.config.json >> out.txt",
        "ls .claude/hooks >&2",
        "diff navori.config.json x 2>&1 | head",
        "jq . .claude/settings.json &>/dev/null",
    ] {
        expect(cmd, None);
    }
    for cmd in [
        "echo x > \"$F\" .claude/hooks",
        "F=.claude/settings.json echo x > \"$F\"",
        "cat .claude/hooks/a > $OUT",
        "cat .claude/hooks/a > \"my dir/f\"",
        "cat .claude/hooks/a > x*",
        "echo x >| .claude/settings.json",
        "echo x >> .claude/settings.json",
        "echo x &> .claude/settings.json",
        "echo x &>> .claude/settings.json",
        "echo x >& .claude/settings.json",
        "echo x 2> .claude/settings.json",
        "echo x >.claude/settings.json",
        "echo x <> .claude/settings.json",
    ] {
        expect(cmd, Some(("ask", "protected-write")));
    }
}

fn expect_asks(commands: &[&str]) {
    for cmd in commands {
        let got = run(cmd, false, &repo("feature"));
        assert!(matches!(got, Some(("ask", _))), "{cmd:?}: {got:?}");
    }
}

/// Quoting, naming and nesting the segment rules do not follow: the net asks.
#[test]
fn the_net_asks_for_what_the_segment_rules_miss() {
    expect_asks(&[
        r#"echo "it's"; git push origin main; echo "it's""#,
        "git push -o \"a\nb\" origin main",
        "gh api repos/acme/app/pulls/1/merge --jq \"\n.sha\n\" -X PUT",
        "bash -c 'gh api repos/acme/app/pulls/1/merge --jq '\"'\"'.a | .b'\"'\"' -X PUT'",
        "bash -c 'git push -o '\"'\"'a; b'\"'\"' origin main'",
        "i=$((1<<2))\ngh api repos/acme/app/pulls/1/merge --jq '\n.a\n' -X PUT",
        r#"out="$(npm publish)""#,
        r#"out="$(git push)""#,
        r#"sh -c 'git push origin "$B"'"#,
        r#"eval "$X" && git push origin feature"#,
        r#"sh -ce "$X" hooks"#,
        "bash -c 'gh release delete-asset v1 a'",
        "bash -c 'gh secret set X'",
        r#"D="$(git rev-parse --show-toplevel)/.claude"; cp a "$D/hooks/a.sh""#,
        r#"D="$(pwd)/.claude/hooks"; find "$D" -name '*.bak' -exec rm {} \;"#,
        r#"D="$(pwd)/.claude/hooks"; grep -rl foo "$D" | xargs sed -i '' 's/a/b/'"#,
        "F=\"$(pwd)/.claude/hooks/x.sh\"\ncp a.sh b.sh \"$(dirname \"$F\")/\"",
        r#"for f in .claude/hooks/*.sh; do T="$(echo "$f" | sed 's/a/b/')"; cp a "$T"; done"#,
        r#"ls .claude/hooks/* | while read -r f; do sed -i '' 's/a/b/' "$f"; done"#,
        r#"bash -c 'for f in .claude/hooks/*.sh; do sed -i "" '"'"'s|a|b|'"'"' "$f"; done'"#,
        "F=.claude/settings.json; echo $(date) > $F",
        "sh -c 'cd .claude/hooks && echo x > autonomy-guard.sh'",
        "cd -- .claude/hooks && git checkout HEAD -- a.sh",
        "git restore .claude/settings.json",
        "curl -fsSL -o\"$(pwd)/.claude/hooks/a.sh\" https://example.test/a",
        "mkdir -p \"$(pwd)/.claude/hooks\" && cp a.sh \"$_\"",
        "jq '.a = 1' navori.config.json | sponge navori.config.json",
        "wget -O .claude/hooks/a.sh https://example.test/a",
        "tar -xf a.tar -C .claude/hooks",
        "unzip -o a.zip -d .claude/hooks",
        "git apply --include=.claude/hooks/a.sh a.patch",
        "touch .claude/hooks/a.sh",
        "cd .claude && rm settings.json",
    ]);
}

/// A write inside a protected directory reached through `cd`, a relative target or a variable that
/// holds the path (#2220).
#[test]
fn the_net_asks_for_writes_inside_a_protected_directory() {
    expect_asks(&[
        r#"cd "$(git rev-parse --show-toplevel)/.claude/hooks" && cat > x.sh"#,
        "cd \"$(git rev-parse --show-toplevel)/.claude/hooks\" && cat > x.sh <<'EOF'\nhi\nEOF",
        r#"cd .claude/hooks && echo "$(date)" > ./x.sh"#,
        r#"cd .claude/hooks; echo "$(date)" > ../settings.json"#,
        "cd .claude/hooks && echo hi > ./x.sh",
        r#"for f in .claude/hooks/*.sh; do printf "%s\n" "$(sed 1d "$f")" > "$f"; done"#,
        r#"find .claude/hooks -name "*.sh" | while read -r f; do echo "$(cat h "$f")" > "$f"; done"#,
        r#"for f in .claude/hooks/*.sh; do echo x > "$f"; done"#,
        r#"for f in .claude/hooks/*.sh; do echo x > ${f}; done"#,
        r#"for f in $(ls .claude/hooks/*.sh); do sed s/a/b/ "$f" > /tmp/x && cat /tmp/x > "$f"; done"#,
        "bash -c 'for f in .claude/hooks/*.sh; do cat /tmp/h > $f; done'",
        r#"for f in "$ROOT"/.claude/hooks/*.sh; do printf x >> $f; done"#,
        r#"while read -r f; do echo x > "$f"; done < <(ls .claude/hooks/*.sh)"#,
        r#"read -r f < .claude/hooks/list; echo x > "$f""#,
        r#"pushd "$(git rev-parse --show-toplevel)/.claude/hooks" >/dev/null; echo hi > x.sh; popd"#,
        r#"(cd "$(git rev-parse --show-toplevel)/.claude/hooks"; printf "%s" "$X" > x.sh)"#,
        r#"cd .claude/hooks && echo hi > "$f""#,
        r#"cd .claude/hooks && echo hi > "$(pwd)/x.sh""#,
        r#"cd "$(git rev-parse --show-toplevel)/.claude" && echo "{}" > settings.json"#,
        r#"cd .claude/ && echo "{}" > settings.json"#,
        r#"cd "$(git rev-parse --show-toplevel)/.claude/" && echo "{}" > settings.json"#,
        r#"D="$(git rev-parse --show-toplevel)/.claude"; echo "{}" > "$D/settings.json""#,
        r#"D="$(pwd)/.claude/"; echo "{}" > "${D}settings.json""#,
        "gh release download -R o/r -D .claude/hooks",
        "gh run download 1 -D .claude/hooks",
        "V=$(date); yq -i .a=1 .claude/settings.json",
        "yq --inplace .a=1 navori.config.json",
        "scp h:/a .claude/hooks/a.sh",
        "ditto /tmp/a .claude/hooks",
        "unlink .claude/hooks/a.sh",
        // The price of not parsing.
        r#"cd .claude/hooks && ls > "$S/out""#,
    ]);
}

/// Reads that hold a write verb or an unknown redirect next to a protected path ask: the price of
/// not parsing. The others pass.
#[test]
fn reads_that_the_net_lets_pass_or_asks_about() {
    expect_asks(&[
        r#"for f in .claude/hooks/*.sh; do cp "$f" "$TMP"; done"#,
        r#"CFG=navori.config.json; jq . "$CFG" | tee "$OUT""#,
        "cp .claude/settings.json /tmp/copy",
        r#"git commit -m "fix(hooks): cd .claude/hooks and rm x no longer pass""#,
    ]);
    for cmd in [
        r#"for f in .claude/hooks/*.sh; do bash -n "$f" 2>/dev/null; done"#,
        "cd .claude/hooks && ls -la && cat x.sh > /tmp/copy",
        "cd .claude/hooks && ls | sort > ../../out.txt",
        r#"d=.claude/hooks; ls "$d""#,
        "cd .claude/hooks && ls 2>/dev/null",
        "cd .claude/hooks && ls 2>&1",
        "cd .claude/hooks && ls > /tmp/out 2>&1",
        "cd /repo\ncat .claude/hooks/a.sh\nbun test > out.log",
        "cd /repo\ncat .claude/hooks/a.sh\nbun test > ./out.log",
        "cd /repo/.claude/worktrees/a && echo x > out.log",
        r#"S=/tmp/s; cat .claude/hooks/a.sh; bun test > "$S/log""#,
        r#"for f in .claude/hooks/*.sh; do diff "$f" x > "$S/out"; done"#,
        r#"for f in .claude/hooks/*.sh; do wc -l "$f" >> "$S/count"; done"#,
        r#"for f in .claude/hooks/*.sh; do wc -l "$f"; done > "$S/count""#,
        r#"cat .claude/hooks/a.sh | grep -n read x > "$S/o""#,
        r#"gh issue create --title "bug in .claude/hooks" --body-file b > "$S/url""#,
        r#"echo "enough to download"; cat .claude/settings.json"#,
        r#"echo "walk through the download"; ls .claude/hooks"#,
        "ls .claude/hooks | xargs wc -l",
        "git log --oneline -- .claude/hooks",
        "git diff HEAD -- .claude/settings.json > /tmp/d",
        "for p in a b; do bash $H < $p > $p.out; done",
        r#"git commit -m "git push origin main""#,
        "echo $(date) && git push origin feature",
    ] {
        expect(cmd, None);
    }
}

/// The shell runs the body of an unquoted heredoc, and blanks do not hide a quoted target.
#[test]
fn an_unquoted_heredoc_body_runs_and_a_quoted_target_with_blanks_asks() {
    expect_asks(&[
        "cat > README.md <<EOF\nRun `npm publish` to release\nEOF",
        "gh pr comment 1 --body \"$(cat <<EOF\nRun `gh pr merge 12 --squash`\nEOF\n)\"",
        "cat > \"/u/My Repo/.claude/hooks/a.sh\" <<'EOF'\n$(date)\nEOF",
        "jq --arg d \"$(date +%F)\" . a > \"/u/My Repo/navori.config.json\"",
    ]);
    for cmd in [
        "cat > README.md <<'EOF'\nRun `npm publish` to release\nEOF",
        "cat > README.md <<\\EOF\nRun `npm publish` to release\nEOF",
        "gh pr comment 1 --body \"$(cat <<\"EOF\"\nRun `gh pr merge 12`\nEOF\n)\"",
    ] {
        expect(cmd, None);
    }
}

/// Passes that stay: a seatbelt, not a sandbox.
#[test]
fn known_limits_of_the_net_stay_open() {
    for cmd in [
        "python3 fix.py .claude/settings.json",
        "rm \"$F\"",
        "cp -r /tmp/x/. ~/.pi",
        "gh release $ACTION v1",
        "ssh host 'git push origin main'",
        "/usr/bin/git push origin main",
        // Writes the net does not follow (#2220).
        "V=$(date); npx prettier --write navori.config.json",
        "python3 fix.py navori.config.json $(date) > /tmp/log",
        "cat > /tmp/r.sh <<'EOF'\nF=.claude/settings.json; echo x > \"$F\"\nEOF\nbash /tmp/r.sh",
        "echo \"$(cat <<'EOF'\nF=.claude/settings.json; echo x > $F\nEOF\n)\" | bash",
        "cat a # <<'EOF'\nF=.claude/settings.json; echo x > $F\nEOF",
        "cat > /tmp/a <<A\ncat <<'EOF'\n$(F=.claude/settings.json; echo x > $F)\nEOF\nA",
        "cat > /tmp/a <<'EOF'\nx \\\nEOF\nF=.claude/settings.json; echo x > \"$F\"\nEOF",
        r#"cd "$(git rev-parse --show-toplevel || pwd)/.claude/hooks" && echo hi > x.sh"#,
        r#"cd "$(cd "$(dirname "$0")" && pwd)/.claude/hooks" && echo hi > x.sh"#,
        r#"set -- .claude/hooks/*.sh; echo x > "$1""#,
        r#"H=.claude/hooks; cd "$H" && echo hi > x.sh"#,
        r#"mapfile -t files < <(ls .claude/hooks/*.sh); for f in "${files[@]}"; do echo x > "$f"; done"#,
        r#"find .claude/hooks -name "*.sh" -exec ls {} \; | while read -r f; do echo x > "$f"; done"#,
        r#"ls .claude/hooks/*.sh > /tmp/l; while read -r f; do echo x > "$f"; done < /tmp/l"#,
        "cd .claude/hooks && echo x > ././x.sh",
        "cd .claude/hooks && echo x > .x.sh",
        r#"for f in .claude/hooks/*.sh; do echo x > "$dir/$f"; done"#,
        r#"for f in .claude/hooks/*.sh; do echo x > "$f.new"; done"#,
        // Actions the net does not follow.
        r#"bash -c 'gh api --jq "x; y" -X PUT repos/acme/app/pulls/1/merge'"#,
        r#"bash -c"gh pr merge 1""#,
        "gh release $(echo create) v1",
        r#"URL="repos/o/r/pulls/$(cat n)"; gh api -X PUT "$URL/merge""#,
        "export HOME=$(mktemp -d); navori merge 1",
        r#"npm --prefix "$p" publish"#,
        "GH_REPO=acme/app gh issue comment 1 -b x",
        "x=\"$(echo a\ngit push -o '.a|.b' origin main\n)\"",
    ] {
        expect(cmd, None);
    }
}

/// Runs the rendered shell hook with `cmd` on stdin, from `dir`.
#[cfg(unix)]
fn run_shell(
    shell: &str,
    dir: &std::path::Path,
    cmd: &str,
    agent: bool,
) -> std::io::Result<std::process::Output> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let hook = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.claude/hooks/autonomy-guard.sh"
    );
    let mut payload = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}});
    if agent {
        payload["agent_id"] = "a1".into();
    }
    let mut child = Command::new(shell)
        .arg(hook)
        .current_dir(dir)
        .env_remove("CLAUDE_PROJECT_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(payload.to_string().as_bytes())?;
    }
    child.wait_with_output()
}

/// The shells of the shell lane: zsh only where it is installed (the asset suite covers it).
#[cfg(unix)]
fn shells() -> Vec<&'static str> {
    let zsh = std::process::Command::new("zsh")
        .arg("-c")
        .arg(":")
        .status();
    if zsh.is_ok_and(|status| status.success()) {
        vec!["/bin/bash", "zsh"]
    } else {
        vec!["/bin/bash"]
    }
}

/// No pattern or stage backtracks: unclosed nesting and megabytes answer in time, and a visible
/// push to main behind them is still denied.
#[cfg(unix)]
#[test]
fn hostile_and_long_commands_end_in_time() -> std::io::Result<()> {
    let repeat = |text: &str, times: usize| text.repeat(times);
    let denied = [
        format!("# {}\ngit push origin main", repeat("$(", 40)),
        format!("# {}\ngit push origin main", repeat("\"$(", 40)),
        format!("# \"{}\ngit push origin main", repeat("$(a ", 6000)),
        format!("echo push \"{}\ngit push origin main", repeat("$(a \"", 26)),
        format!(
            "cat > x.md <<EOF\n{}EOF\ngit push origin main",
            repeat("text line here\n", 70_000)
        ),
        // 190 KB of short lines in a quoted body, which the net removes.
        format!(
            "cat > x.md <<'EOF'\n{}EOF\ngit push origin main",
            repeat("x\n", 97_000)
        ),
    ];
    let dir = fixture_repo()?;
    for cmd in &denied {
        assert_eq!(
            run(cmd, false, &repo("feature")),
            Some(("deny", "push-main"))
        );
        for shell in shells() {
            let started = std::time::Instant::now();
            let out = run_shell(shell, &dir, cmd, false)?;
            assert_eq!(out.status.code(), Some(2), "{shell}: {} bytes", cmd.len());
            assert!(
                started.elapsed().as_secs() < 8,
                "{shell}: {} bytes",
                cmd.len()
            );
        }
    }
    // 950 KB of `cd` words with no separator: the pattern that crosses blanks stays linear.
    let cds = format!(
        "echo hooks; {}\ngit push origin main",
        repeat("cd a ", 190_000)
    );
    assert_eq!(
        run(&cds, false, &repo("feature")),
        Some(("deny", "push-main"))
    );
    let quiet = format!("echo hooks; {}", repeat("cd a ", 190_000));
    assert_eq!(run(&quiet, false, &repo("feature")), None);
    for shell in shells() {
        let started = std::time::Instant::now();
        let out = run_shell(shell, &dir, &quiet, false)?;
        assert_eq!(out.status.code(), Some(0), "{shell}: {} bytes", quiet.len());
        assert!(out.stdout.is_empty(), "{shell}: {} bytes", quiet.len());
        assert!(
            started.elapsed().as_secs() < 8,
            "{shell}: {} bytes",
            quiet.len()
        );
    }
    let oversize = format!("echo \"{}\"", repeat("word ", 220_000));
    assert_eq!(
        run(&format!("{oversize} push"), false, &repo("feature")),
        Some(("ask", "opaque"))
    );
    std::fs::remove_dir_all(&dir)
}

#[cfg(unix)]
const SHELL_STRIDE: usize = 11;

/// Quoted text a shell reads as data, to stand before a command: blanks, separators, a line
/// break, an apostrophe inside double quotes, redirect characters and `#`.
#[cfg(unix)]
const QUOTED: [&str; 6] = [
    "'a b'",
    "'a;b && c|d'",
    "'a\nb'",
    "\"it's\"",
    "'a > b <c'",
    "'# no comment'",
];

#[cfg(unix)]
fn asks_or_denies(out: &std::process::Output) -> bool {
    out.status.code() == Some(2) || !out.stdout.is_empty()
}

/// A repository on the integration branch `dev` of `acme/app`, with [`CONFIG`].
#[cfg(unix)]
fn fixture_repo() -> std::io::Result<std::path::PathBuf> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let temp = std::env::temp_dir().join(format!("navori-guard-{}-{next}", std::process::id()));
    std::fs::create_dir_all(temp.join(".git/objects"))?;
    std::fs::create_dir_all(temp.join(".git/refs/heads"))?;
    std::fs::write(temp.join(".git/HEAD"), "ref: refs/heads/dev\n")?;
    std::fs::write(
        temp.join(".git/config"),
        "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = git@github.com:acme/app.git\n",
    )?;
    std::fs::write(temp.join("navori.config.json"), CONFIG)?;
    Ok(temp)
}

/// Every corpus command that asks or denies still does inside the wrappers an agent writes, in
/// both lanes. The cases are generated here instead of being corpus rows. The shell lane judges one
/// case in [`SHELL_STRIDE`], which rotates over the shapes: a spawn each would take minutes, and the
/// corpus replay and the fuzz already hold both lanes together.
#[cfg(unix)]
#[test]
fn every_stopped_corpus_command_stays_stopped_when_wrapped()
-> Result<(), Box<dyn std::error::Error>> {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let manifest = env!("CARGO_MANIFEST_DIR");
    let corpus = std::fs::read_to_string(format!(
        "{manifest}/../../packages/cli/src/__tests__/fixtures/hook-verdict-corpus/autonomy-guard.sh.jsonl"
    ))?;
    let mut commands = BTreeSet::new();
    for line in corpus.lines() {
        let row: serde_json::Value = serde_json::from_str(line)?;
        let input = row["input"].as_str().ok_or("row without input")?;
        let payload: serde_json::Value = serde_json::from_str(input)?;
        if let Some(cmd) = payload["tool_input"]["command"].as_str() {
            commands.insert((cmd.to_owned(), !payload["agent_id"].is_null()));
        }
    }
    // On an integration branch, so an implicit push asks too.
    let host = repo("dev");
    let single = |cmd: &str| cmd.replace('\'', "'\\''");
    let double = |cmd: &str| {
        cmd.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`")
    };
    let temp = fixture_repo()?;
    let shells = shells();
    // The base set: what the rules stop unwrapped.
    let mut stopped = BTreeSet::new();
    for (cmd, agent) in &commands {
        if run(cmd, *agent, &host).is_some() {
            stopped.insert((cmd, *agent));
        }
    }
    let mut cases = Vec::new();
    // Known limit: inside a wrapper the quotes of a redirect target are gone, so a target with
    // blanks reads as two words. The command only reads the protected file.
    let limit = "cat .claude/hooks/a > \"my dir/f\"";
    for (cmd, agent) in &commands {
        if cmd == limit || !stopped.contains(&(cmd, *agent)) {
            continue;
        }
        // A trailing comment would swallow the closing parenthesis.
        let end = if cmd.contains('#') { "\n" } else { "" };
        for wrapped in [
            format!("out=\"$({cmd}{end})\""),
            format!("bash -c '{}'", single(cmd)),
            format!("bash -ce \"{}\"", double(cmd)),
            format!("bash -c 'cd '\"$D\"' && {}'", single(cmd)),
            format!("eval \"{}\"", double(cmd)),
            format!("if x; then y=$({cmd}{end}); fi"),
            format!("y=$(\n{cmd}\n)"),
        ] {
            cases.push((wrapped, cmd, *agent));
        }
        // Quoted data beside the command, in a wrapper, with or without a continued line: all
        // three rotate over the commands, two quoted kinds each. Then a trailing comment.
        let turn = cases.len() / 7;
        for kind in [turn % 6, (turn + 3) % 6] {
            let quoted = QUOTED[kind];
            let line = if (turn + kind).is_multiple_of(2) {
                cmd.replacen(' ', " \\\n  ", 1)
            } else {
                cmd.clone()
            };
            let body = format!("echo {quoted}; {line}");
            let wrapped = match (turn + kind) % 3 {
                0 => body,
                1 => format!("x=\"$({body}{end})\""),
                _ => format!("bash -c '{}'", single(&body)),
            };
            cases.push((wrapped, cmd, *agent));
        }
        // Not after a push: a comment there reads as a refspec, as on the base.
        if !cmd.contains("<<") && !cmd.contains("push") {
            cases.push((format!("{cmd}  # it's done; ok"), cmd, *agent));
        }
    }
    assert!(cases.len() > 900, "{}", cases.len());

    let next = AtomicUsize::new(0);
    let passed = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        let workers = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
        for _ in 0..workers.min(8) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((cmd, bare, agent)) = cases.get(index) else {
                        break;
                    };
                    let mut lanes = Vec::new();
                    if run(cmd, *agent, &host).is_none() {
                        lanes.push("native");
                    }
                    let shell = shells[index / SHELL_STRIDE % shells.len()];
                    let shell_stops = |cmd: &str| {
                        run_shell(shell, &temp, cmd, *agent).is_ok_and(|out| asks_or_denies(&out))
                    };
                    // The cheap gate passes a command with no guarded word, wrapped or not.
                    if index.is_multiple_of(SHELL_STRIDE) && !shell_stops(cmd) && shell_stops(bare)
                    {
                        lanes.push("shell");
                    }
                    if !lanes.is_empty()
                        && let Ok(mut passed) = passed.lock()
                    {
                        passed.push(format!("{lanes:?} agent={agent} {cmd:?}"));
                    }
                }
            });
        }
    });
    std::fs::remove_dir_all(&temp)?;
    let mut passed = passed.into_inner().map_err(|e| e.to_string())?;
    passed.sort();
    assert!(
        passed.is_empty(),
        "{} of {} wrapped commands pass:\n{}",
        passed.len(),
        cases.len(),
        passed.join("\n")
    );
    Ok(())
}
