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
        "gh issue comment 1 --repo other/repo --body x",
        "gh issue close 1 --repo=other/repo",
        "gh pr checkout 1 -R other/repo",
        "gh repo delete -R other/repo",
        "gh release view v1 -R other/repo $(gh issue create -R other/repo)",
        "gh pr view -R other/repo `gh issue delete 1 -R other/repo`",
        "gh pr $VERB -R other/repo",
        "gh ext list -R other/repo",
        "gh --weird x pr view -R other/repo",
        "gh api repos/other/repo/issues -f title=x",
        "gh api repos/other/repo/issues -fbody=x",
        "gh api repos/other/repo/issues -iXPOST",
        "gh api -X DELETE repos/other/repo/issues/1",
        "gh api repos/other/repo/issues $FLAGS",
        "gh api repos/other/repo/issues \"-fbody=a b\"",
    ] {
        expect(cmd, Some(("ask", "other-repo")));
    }
    for cmd in [
        "gh issue create -R acme/app --title t",
        "gh api repos/acme/app/issues",
        "gh issue list --repo other/repo",
        "gh issue list --repo=other/repo",
        "gh -R other/repo pr view 5",
        "gh pr diff 5 -R other/repo",
        "gh pr checks 5 -R other/repo",
        "gh run watch 9 -R other/repo",
        "gh run download 9 -R other/repo",
        "gh search prs --repo other/repo",
        "gh api repos/other/repo/issues",
        "gh api /repos/other/repo/issues --jq '.[] | .title'",
        "gh api -X GET repos/other/repo/issues -f state=open",
        "x=$(gh pr view 5 -R other/repo)",
    ] {
        expect(cmd, None);
    }
    let no_origin = Repo {
        origin: None,
        ..repo("feature")
    };
    assert_eq!(
        run("gh issue edit 1 -R acme/app", false, &no_origin),
        Some(("ask", "other-repo"))
    );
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

#[test]
fn text_no_shell_reads_is_not_opaque() {
    for cmd in [
        "python3 - <<'EOF'\nprint('navori.config', `x`)\nEOF",
        "python3 - <<'EOF'\nopen('navori.config.json').read()  # $(x)\nEOF",
        "cat > notes.txt <<'EOF'\nrun $(gh release list) before `npm ci`\nEOF",
        "X=$(git rev-parse HEAD); grep \"gh api\" f",
        "echo $(date); cat .claude/hooks/x 2>/dev/null",
        "echo $(date); grep 'git push origin main' notes",
        "x=$(gh api repos/acme/app/pulls)",
        "x=`gh api repos/acme/app/pulls`",
        "bash -c 'cat navori.config.json'",
        "sh -c 'gh api repos/acme/app/issues'",
        "sh -c 'git tag -l; gh release view v1'",
        "echo $(date) && echo navori.config.json",
    ] {
        expect(cmd, None);
    }
}

fn expect_all(want: (&str, &str), commands: &[&str]) {
    for cmd in commands {
        expect(cmd, Some(want));
    }
}

/// Each command asks, under whichever rule reads it first.
fn expect_asks(commands: &[&str]) {
    for cmd in commands {
        let got = run(cmd, false, &repo("feature"));
        assert!(matches!(got, Some(("ask", _))), "{cmd:?}: {got:?}");
    }
}

#[test]
fn hidden_code_the_rules_would_stop_asks_opaque() {
    expect_all(
        ("ask", "opaque"),
        &[
            "sh -c 'gh pr merge 1'",
            "bash -c \"gh pr merge 1\"",
            "bash -o pipefail -c \"gh pr merge 1\"",
            "bash -o pipefail -c \"gh pr merge 1\"; echo $(date)",
            "eval 'gh pr merge 1'",
            "eval \"$X\"; cat navori.config.json",
            "sh -c \"$X\" # git push",
            "cat .claude/settings.json | sh -c \"$(cat f)\"",
            "echo \"`gh pr merge 1`\"",
            "echo 'run `gh pr merge 1`' $(date)",
            "cat <<EOF\n`gh pr merge 1`\nEOF",
            "x=`npm publish`",
            "echo \"$(echo 'gh pr merge 1')\"",
            "echo $(date); sh -c \"gh pr merge 1\"",
            "sh -c 'git -C /x push origin main'",
            "sh -c 'gh -R acme/app pr merge 1'",
            "bash -c 'echo x > .claude/settings.json'",
            "bash -c 'cp x .claude/hooks/y'",
            "echo $(date); perl -e '`gh pr merge 1`'",
            "gh release $(echo create) v1",
            "gh api -X PUT repos/acme/app/pulls/$(cat n)/$(cat f)",
            "gh api $(cat args)",
        ],
    );
}

/// A quoted `$(...)` with blanks must not hide the object of a visible action.
#[test]
fn a_substitution_inside_a_visible_action_still_asks() {
    for cmd in [
        "git push origin \"$(git branch --show-current)\"",
        "git push --force origin \"$(echo main)\"",
        "git push origin \"$(git branch --show-current):dev\"",
        "git push origin \"refs/tags/$(cat VERSION)\"",
        "echo x > \"$(git rev-parse --show-toplevel)/.claude/settings.json\"",
        "cp /tmp/x.sh \"$(git rev-parse --show-toplevel)/.claude/hooks/guard.sh\"",
        "rm -rf \"$(git rev-parse --show-toplevel)/.claude/hooks\"",
        "mv /tmp/new.json \"$(git rev-parse --show-toplevel)/.claude/settings.json\"",
        "jq . x | tee \"$(git rev-parse --show-toplevel)/.claude/settings.json\"",
        "gh api --method=PUT \"repos/{owner}/{repo}/pulls/$(gh pr view --json number -q .number)/merge\"",
        "gh api -XPUT \"repos/{owner}/{repo}/pulls/$(gh pr view --json number -q .number)/merge\"",
        "gh api -X PUT -H \"Accept: a b\" \"repos/{owner}/{repo}/pulls/$(cat n x)/merge\"",
        "git -C \"$(pwd)\" push origin dev",
        "git -C \"$(pwd)\" tag v1",
        "git -C \"$(pwd)\" push origin main",
        "out=\"$(git -C \"$W\" push origin main 2>&1)\"",
        "x=\"$(gh --repo acme/app pr merge 1)\"",
    ] {
        let got = run(cmd, false, &repo("feature"));
        assert!(
            matches!(got, Some(("ask", _))),
            "expected an ask for {cmd:?}, got {got:?}"
        );
    }
}

#[test]
fn a_quoted_substitution_with_parentheses_keeps_what_surrounds_it() {
    expect_asks(&[
        r#"git push origin "$(jq -r 'first(.[].branch)' x.json)""#,
        r#"git push origin "$(jq -r '.[] | select(.open) | .branch' x.json)""#,
        r#"git push origin "HEAD:$(jq -r 'first(.[].branch)' x.json)""#,
        r#"cp a "$(jq -r 'first(.[].dir)' x)/.claude/hooks/a.sh""#,
        r#"echo a > "$(jq -r 'first(.[].dir)' x)/.claude/settings.json""#,
    ]);
}

#[test]
fn a_substitution_that_names_a_protected_path_is_a_write_target() {
    expect_asks(&[
        r#"rm -f "$(ls .claude/hooks/x.bak)""#,
        r#"sed -i '' 's/a/b/' "$(git ls-files .claude/hooks)""#,
        r#"echo a > "$(realpath navori.config.json)""#,
        r#"echo a | tee "$(realpath navori.config.json)""#,
        r#"chmod +x "$(ls .claude/hooks/x.sh)""#,
        r#"rm "$(ls -t .claude/hooks/*.bak | head -1)""#,
        r#"mv "$(find .claude/hooks -name x.sh)" /tmp"#,
        "sed -i '' 's/a/b/' $(\n  git ls-files | grep .claude/hooks\n)",
        r#"bash -c 'rm "$(ls .claude/hooks/x.bak)"'"#,
        r#"echo x > "$(echo .claude/settings.json)""#,
        r#"out="$(sed -i '' 's/a/b/' $(git ls-files | grep .claude/hooks))""#,
    ]);
}

#[test]
fn a_quoted_separator_does_not_cut_hidden_code() {
    expect_all(
        ("ask", "opaque"),
        &[
            r#"SHA="$(gh api repos/acme/app/pulls/1/merge --jq '.sha | .x' -X PUT)""#,
            r#"out="$(gh api --jq '.sha | .x' -X PUT repos/acme/app/pulls/1/merge)""#,
            r#"bash -c "gh api repos/acme/app/pulls/1/merge --jq '.a | .b' -X PUT""#,
            r#"out="$(gh api --jq '.sha | .x' repos/acme/app/releases -f tag_name=v1)""#,
            r#"out="$(gh api repos/other/app/issues --jq '.[] | .id' -f title=x)""#,
            r#"bash -c 'git push -o "a; b" origin HEAD:dev'"#,
            r#"bash -c "sed -i '' 's|a|b|' navori.config.json""#,
            r#"bash -c 'cp "a; b" .claude/hooks/x.sh'"#,
        ],
    );
}

#[test]
fn a_separator_inside_a_quoted_word_is_data() {
    expect_all(
        ("ask", "protected-write"),
        &[
            "sed -i '' 's|a|b|' navori.config.json",
            r#"sed -i '' "s|__ROOT__|$(pwd)|g" .claude/hooks/x.sh"#,
            r#"sed -i "s|a|$(pwd)|" .claude/settings.json"#,
            r#"sed -i.bak "s/a;b/$(date)/" navori.config.json"#,
        ],
    );
}

#[test]
fn nesting_deeper_than_the_guard_reads_asks_next_to_an_action() {
    expect_asks(&[
        r#"x="$(gh pr merge 1 $(a $(b $(c $(d $(e))))))""#,
        r#"echo x > "$(a $(b $(c $(d .claude/hooks/x))))""#,
    ]);
    for cmd in [
        r#"x="$(echo git $(a $(b $(c $(d $(e))))))""#,
        r#"cat .claude/hooks/x.sh 2>/dev/null; x="$(a $(b $(c $(d $(e)))))""#,
        r#"git status "$(jq -r 'first(.[].b)' x.json)""#,
        r#"grep 'a | b' "$(ls)""#,
        r#"grep -E 'a|b' "$(git ls-files .claude/hooks)""#,
        r#"cat "$(ls .claude/hooks/x.sh)" > /tmp/copy"#,
        r#"git push origin feature -o "a|b""#,
        r#"out="$(gh api repos/acme/app/pulls --jq '.[] | .number')""#,
        r#"bash -c "cat .claude/hooks/x.sh; rm /tmp/y""#,
    ] {
        assert_eq!(run(cmd, false, &repo("feature")), None, "{cmd:?}");
    }
}

#[test]
fn a_quoted_argument_with_a_line_break_does_not_hide_what_follows() {
    expect_all(
        ("ask", "opaque"),
        &[
            "bash -c \"sed -i '' '\ns/a/b/\ns/c/d/\n' .claude/hooks/x.sh\"",
            "bash -lc 'cd \"$ROOT\" && perl -0pi -e \"\ns/a/b/;\ns/c/d/;\n\" navori.config.json'",
            "sha=\"$(gh api repos/acme/app/pulls/1/merge --jq '\n  .sha\n' -X PUT)\"",
            "id=\"$(gh api repos/other/app/issues --jq '\n  .number\n' -f title=x -f body=y)\"",
            "bash -c 'git push -o \"a\nb\" origin main'",
        ],
    );
}

/// Every call with a multi-line quoted argument, in every wrapper, stops in the native lane and,
/// for one shape in [`SHELL_STRIDE`], in the shell lane.
#[test]
fn every_wrapper_of_a_call_with_a_multi_line_argument_stops()
-> Result<(), Box<dyn std::error::Error>> {
    // `{}` is the argument; no call here holds a quote of its own.
    let calls = [
        "sed -i -e {} .claude/hooks/x.sh",
        "perl -0pi -e {} navori.config.json",
        "gh api repos/acme/app/pulls/1/merge --jq {} -X PUT",
        "gh api repos/other/app/issues --jq {} -f title=x",
        "git push -o {} origin HEAD:dev",
    ];
    let arguments = [
        "'\ns/a/b/\n'",
        "\"\ns/a/b/;\ns/c/d/;\n\"",
        "'\n  .sha | .x\n'",
    ];
    let mut commands = Vec::new();
    for call in calls {
        for argument in arguments {
            let body = call.replace("{}", argument);
            let double = body.replace('"', "\\\"");
            let single = body.replace('\'', "'\\''");
            commands.extend([
                format!("bash -c \"{double}\""),
                format!("bash -c '{single}'"),
                format!("eval \"{double}\""),
                format!("x=\"$({body})\""),
                format!("x=$({body})"),
                format!("x=`{body}`"),
            ]);
        }
    }
    let host = repo("feature");
    let passes: Vec<&String> = commands
        .iter()
        .filter(|cmd| run(cmd, false, &host).is_none())
        .collect();
    assert!(passes.is_empty(), "{} pass: {passes:#?}", passes.len());
    #[cfg(unix)]
    {
        let dir = fixture_repo()?;
        for (at, cmd) in commands.iter().step_by(SHELL_STRIDE).enumerate() {
            let out = run_shell(SHELLS[at % 2], &dir, cmd, false)?;
            assert!(asks_or_denies(&out), "{cmd:?}");
        }
    }
    Ok(())
}

#[test]
fn a_protected_path_reached_indirectly_is_a_write() {
    for cmd in [
        r#"for f in $(ls .claude/hooks/*.sh); do sed -i '' 's/a/b/' "$f"; done"#,
        r#"for f in $(ls .claude/hooks/*.sh); do rm "$f"; done"#,
        r#"for f in "$(pwd)"/.claude/hooks/*.sh; do sed -i '' "s|a|b|" "$f"; done"#,
        "for f in .claude/hooks/*.sh\ndo\n  chmod +x \"$f\"\ndone",
        r#"cd "$(git rev-parse --show-toplevel)/.claude/hooks" && cp /tmp/a x.sh"#,
        "cd .claude/hooks && rm $(ls)",
        r#"d="$(git rev-parse --show-toplevel)/.claude/hooks"; cp a "$d/a.sh""#,
        "F=.claude/settings.json; echo $(date) > $F",
        r#"F="$(ls .claude/hooks/x)"; rm "$F""#,
        r#"find .claude/hooks -name '*.sh' | xargs -I{} sh -c 'sed -i "" "s|a|b|" {}'"#,
        r#"ls "$(pwd)/.claude/hooks" | xargs rm"#,
        r#"bash -c 'for f in .claude/hooks/*; do rm "$f"; done'"#,
    ] {
        let got = run(cmd, false, &repo("feature"));
        assert!(matches!(got, Some(("ask", _))), "{cmd:?}: {got:?}");
    }
    for cmd in [
        r#"for f in $(ls .claude/hooks/*.sh); do grep -c x "$f"; done"#,
        r#"for f in .claude/hooks/*.sh; do bash -n "$f" 2>/dev/null; done"#,
        r#"for f in .claude/hooks/*.sh; do cp "$f" /tmp/copies/; done"#,
        "cd .claude/hooks && ls -la && cat x.sh > /tmp/copy",
        r#"d=.claude/hooks; ls "$d""#,
        "ls .claude/hooks | xargs wc -l",
    ] {
        assert_eq!(run(cmd, false, &repo("feature")), None, "{cmd:?}");
    }
}

#[test]
fn other_write_forms_over_a_protected_path_ask() {
    for cmd in [
        r#"find "$(pwd)/.claude/hooks" -name '*.bak' -delete"#,
        "find .claude/hooks -type f -delete",
        "find .claude/hooks -name '*.bak' -exec rm {} +",
        r#"git checkout "$(git merge-base a b)" -- .claude/hooks"#,
        "git restore --source=HEAD~1 -- navori.config.json",
        r#"rsync -a "$(pwd)/a/" .claude/hooks/"#,
        "rsync -a a/ .claude/hooks/ --delete",
        "jq . navori.config.json | sponge navori.config.json",
        "bash -c 'find .claude/hooks -type f -delete'",
        "out=$(git checkout HEAD -- .claude/settings.json)",
    ] {
        let got = run(cmd, false, &repo("feature"));
        assert!(matches!(got, Some(("ask", _))), "{cmd:?}: {got:?}");
    }
    for cmd in [
        "find .claude/hooks -name '*.sh'",
        "git checkout feature",
        "git diff -- .claude/hooks",
        "git log --oneline -- navori.config.json",
        "rsync -a .claude/hooks/ /tmp/copy/",
    ] {
        assert_eq!(run(cmd, false, &repo("feature")), None, "{cmd:?}");
    }
}

#[test]
fn deep_nesting_asks_next_to_every_action() {
    for action in [
        "gh api repos/acme/app/releases -f tag_name=v1",
        "gh api repos/acme/app/git/refs -f ref=x",
        "gh api repos/other/app/issues -f title=x",
        "gh issue create -R other/app -t x",
        "(rm .claude/hooks/x.sh)",
    ] {
        let cmd = format!("x=\"$({action} $(a $(b $(c $(d $(e))))))\"");
        let got = run(&cmd, false, &repo("feature"));
        assert!(matches!(got, Some(("ask", _))), "{cmd:?}: {got:?}");
    }
    expect(
        "out=\"$(gh api repos/acme/app/issues --jq '[.[] | select((.a | test(\"(x|y)\")) and .b)] | length' -f title=x -R other/app)\"",
        Some(("ask", "opaque")),
    );
    for cmd in [
        "out=\"$(gh api repos/acme/app/pulls --jq '\n  .[]\n  | .number\n')\"",
        "bash -c \"gh pr view 1 --jq '\n  .title\n'\"",
    ] {
        assert_eq!(run(cmd, false, &repo("feature")), None, "{cmd:?}");
    }
}

#[test]
fn a_visible_action_keeps_its_own_rule_next_to_an_unrelated_substitution() {
    expect_all(("ask", "pr-merge"), &["gh pr merge 1; echo $(date)"]);
    expect_all(
        ("ask", "push-integration"),
        &["git push origin dev; echo $(date)"],
    );
    expect_all(
        ("ask", "api-write"),
        &["gh api -X PUT repos/acme/app/pulls/5/merge -f sha=$(git rev-parse HEAD)"],
    );
    for cmd in [
        "git push origin feature; echo $(date)",
        "gh pr view 1; echo $(date)",
        "navori merge 1; echo $(date)",
        "gh api repos/acme/app/commits/$(git rev-parse HEAD)/check-runs",
        "gh api repos/acme/app/issues -f body=$(cat f)",
        "git -C \"$W\" merge x",
        "git -C \"$(pwd)\" merge x",
    ] {
        expect(cmd, None);
    }
}

/// Forms that pass. The guard is a seatbelt: each is reachable by trivial rewording today.
#[test]
fn known_limits_of_the_opaque_rule_stay_open() {
    for cmd in [
        // Variables are not followed, with or without an unrelated substitution.
        "X='gh pr merge 1'; $X $(date)",
        // Shell function and variable wrappers around a push.
        "g(){ git \"$@\"; }; g push origin main",
        "G=git; $G push origin main",
        // Text piped or fed to a shell, `ssh`, `trap`: the script is not a `-c` or `eval` one.
        "echo 'gh pr merge 1' | sh; echo $(date)",
        "echo $(cat f) | bash",
        "bash <<< \"gh pr merge 1\"; echo $(date)",
        "echo $(date); trap 'gh pr merge 1' EXIT",
        "echo $(date); ssh h 'gh pr merge 1'",
        // A GraphQL query read from a file.
        "gh api graphql -f query=\"$(cat q.graphql)\"",
        // A quoted parenthesis closes the substitution early.
        "echo \"$(echo ')'; gh pr merge 5 )\"",
        // A path the text does not spell next to the write.
        "echo .claude/settings.json | xargs -I{} sh -c 'echo x > {}'",
        // Allowed (or unseen) when visible, so the same inside `sh -c`.
        "sh -c 'navori merge 1'",
        "sh -c 'git push origin feature'",
        "sh -c '/usr/bin/gh pr merge 1'",
        "bash -c 'gh api -X POST repos/acme/app/issues'",
        "bash -c 'gh release delete-asset v1 a'",
    ] {
        expect(cmd, None);
    }
}

/// Hidden code whose end is not certain is read to the end (PR #2214 reviews).
#[test]
fn hidden_code_is_read_to_where_it_may_end() {
    for cmd in [
        "out=\"$(gh pr merge 5 --squash --body \"line one\nline two\")\"",
        "out=\"$(gh pr merge 5 --body \"$(cat <<'EOF'\nbody\nEOF\n)\")\"",
        "x=$(\ngh pr merge 1\n)",
        "x=`\ngh pr merge 1\n`",
        "bash -ce 'gh pr merge 1'",
        "bash -xc 'gh pr merge 1'",
        "sh -ce 'git push origin main'",
        "sh -ce \"$X\" # git push",
        "bash -c 'cd '\"$DIR\"' & gh pr merge 1 --squash'",
        "bash -c 'cd '$DIR' & gh pr merge 1'",
        "bash -c \"cd \"$DIR\" & gh pr merge 1\"",
        "bash -c 'cd '\"$DIR\"' & git push origin HEAD:dev'",
        "eval 'cd '\"$DIR\"' & gh pr merge 1'",
        "bash -lc 'echo '\"'\"'x'\"'\"'; gh pr merge 1 --squash'",
        "bash -c '\necho a\ngh pr merge 1\n'",
        "sed -i '' 's/a/b/' $(git ls-files | grep .claude/hooks)",
    ] {
        let got = run(cmd, false, &repo("feature"));
        assert!(
            matches!(got, Some(("ask", _))),
            "expected an ask for {cmd:?}, got {got:?}"
        );
    }
}

#[test]
fn a_gh_api_write_is_told_by_any_pull_id_and_attached_flags() {
    for cmd in [
        "PR=$(gh pr view --json number -q .number); gh api -X PUT repos/acme/app/pulls/$PR/merge",
        "gh api -X PUT repos/acme/app/pulls/$PR/merge",
        "gh api -X PUT repos/acme/app/pulls/${PR}/merge",
        "gh api -X PUT \"repos/acme/app/pulls/$PR/merge\" -f merge_method=squash",
        "for pr in $(gh pr list); do gh api --method PUT \"repos/{owner}/{repo}/pulls/$pr/merge\"; done",
        "gh api -X PUT repos/{owner}/{repo}/pulls/{number}/merge",
        "sh -c 'gh api -X PUT repos/acme/app/pulls/$1/merge' _ 12",
        "xargs -I{} sh -c 'gh api -X PUT repos/acme/app/pulls/{}/merge'",
        "gh api repos/acme/app/releases -fname=x",
        "gh api -iXPOST repos/acme/app/releases",
    ] {
        let got = run(cmd, false, &repo("feature"));
        assert!(
            matches!(got, Some(("ask", "api-write" | "opaque"))),
            "expected an ask for {cmd:?}, got {got:?}"
        );
    }
    for cmd in [
        "gh api repos/acme/app/pulls/$PR/merge",
        "echo $(gh api repos/acme/app/releases/latest)",
        "echo $(gh api repos/other/repo/releases/latest)",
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

/// The shell lane must answer before the host's 10 s timeout, which does not block.
#[cfg(unix)]
#[test]
fn long_commands_end_in_time_in_the_shell_lane() -> Result<(), Box<dyn std::error::Error>> {
    use std::time::{Duration, Instant};

    let lines: String = (0..300)
        .map(|i| format!("echo \"step $(date) {i}\" && ls dir{i}\n"))
        .collect();
    let prose = format!(
        "cat <<'EOF' > notes\n{}EOF\n",
        "Run `date` before the merge, then read \"the notes\" (all of them).\n".repeat(900)
    );
    let pushes: String = (0..600)
        .map(|i| format!("git push origin feature-{i}\n"))
        .collect();
    // The `>|` pass reads the segments again, so the ceiling holds there too.
    let forced = format!(
        "{}echo x >| out",
        (0..1000)
            .map(|i| format!("cat .claude/hooks/a{i}\n"))
            .collect::<String>()
    );
    // Thousands of quoted separators in hidden code, then an action.
    let separators = format!(
        "sh -c 'x=$(echo \"{}a\"); gh pr merge 1'",
        "a|".repeat(12000)
    );
    for (cmd, want) in [
        (lines, ""),
        (prose, ""),
        (pushes, "too long"),
        (forced, "too long"),
        (separators.clone(), "opaque"),
    ] {
        let started = Instant::now();
        let out = run_shell(
            "/bin/bash",
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
            &cmd,
            false,
        )?;
        let spent = started.elapsed();
        let answer = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{answer}");
        assert!(
            answer.contains(want) && answer.is_empty() == want.is_empty(),
            "{answer}"
        );
        assert!(spent < Duration::from_secs(10), "{spent:?}");
    }
    let started = Instant::now();
    expect(&separators, Some(("ask", "opaque")));
    let spent = started.elapsed();
    println!("native, 12000 separators: {spent:?}");
    assert!(spent < Duration::from_secs(10), "{spent:?}");
    Ok(())
}

#[test]
fn bypass_attempts_through_heredocs_and_quotes_still_stop() {
    for (cmd, want) in [
        (
            "bash <<'EOF'\ngit push origin main\nEOF",
            ("deny", "push-main"),
        ),
        ("bash <<'EOF'\ngh pr merge 1\nEOF", ("ask", "pr-merge")),
        ("cat <<'EOF' | sh\ngh pr merge 1\nEOF", ("ask", "pr-merge")),
        (
            "cat > run.sh <<'EOF'\ngh pr merge 1\nEOF\n./run.sh",
            ("ask", "pr-merge"),
        ),
        ("cat <<EOF\n$(gh pr merge 1)\nEOF", ("ask", "pr-merge")),
        (
            "python3 - <<'EOF'\nimport os\nos.system(\"$(gh pr merge 1)\")\nEOF",
            ("ask", "opaque"),
        ),
        ("eval 'gh pr merge 1'", ("ask", "opaque")),
        ("sh -c 'gh pr mer\"\"ge 1'; echo done", ("ask", "opaque")),
    ] {
        expect(cmd, Some(want));
    }
    // As before this change: an interpreter string with no expansion is not opaque.
    expect(
        "python3 - <<'EOF'\nimport os\nos.system(\"gh pr merge 1\")\nEOF",
        None,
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

#[cfg(unix)]
const SHELL_STRIDE: usize = 7;
#[cfg(unix)]
const SHELLS: [&str; 2] = ["/bin/bash", "zsh"];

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
    let temp = std::env::temp_dir().join(format!("navori-wrapped-{}", std::process::id()));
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
        if !cmd.contains("<<") {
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
                    let shell = SHELLS[index / SHELL_STRIDE % 2];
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
