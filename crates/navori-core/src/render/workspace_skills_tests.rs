#![allow(clippy::expect_used, reason = "test assertions")]

use super::*;
use crate::render::collect::DiskView;

// Ported from `engines/shared/__tests__/workspace-skills.test.ts`. Bytes are faked from the id
// and the config (a plain string: the gate, or the project name), so each case isolates one
// rule of the decision.

fn skill(id: &str) -> PlannedSkill {
    PlannedSkill {
        id: id.to_owned(),
        asset_path: format!("/assets/{id}.md"),
        managed_id: id.to_owned(),
    }
}

fn ws(path: &str) -> WsRef {
    WsRef {
        name: path.to_owned(),
        path: path.to_owned(),
    }
}

fn kind(skill: &PlannedSkill) -> SkillKind {
    match skill.id.as_str() {
        "locate-code" | "review-diff" => SkillKind::Core,
        "resolve-ticket" => SkillKind::Workflow,
        "nextjs-app-router" => SkillKind::Preset,
        _ => SkillKind::Library,
    }
}

fn render_gate(s: &PlannedSkill, cfg: &String) -> String {
    if s.id == "vitest" {
        format!("{}:{cfg}", s.id)
    } else {
        s.id.clone()
    }
}

fn render_name(s: &PlannedSkill, cfg: &String) -> String {
    if matches!(
        s.id.as_str(),
        "vitest" | "nextjs-app-router" | "review-diff"
    ) {
        format!("{}:{cfg}", s.id)
    } else {
        s.id.clone()
    }
}

struct Case {
    mode: WorkspaceHarness,
    root: DecisionRoot<String>,
    workspaces: Vec<DecisionWorkspace<String>>,
    root_rendered: bool,
    has: fn(&str) -> bool,
    authorship: fn(&str) -> RootAuthorship,
    render: fn(&PlannedSkill, &String) -> String,
}

impl Case {
    fn decide(&self) -> WorkspaceSkillDecision<String> {
        let all: Vec<WsRef> = self.workspaces.iter().map(|w| w.ws.clone()).collect();
        decide_workspace_skills(&DecideInput {
            mode: self.mode,
            root: &self.root,
            workspaces: &self.workspaces,
            all_workspaces: &all,
            root_rendered: self.root_rendered,
            kind_of: &kind,
            render: &self.render,
            root_has: &self.has,
            root_authorship: &self.authorship,
        })
    }

    fn omitted(&self, path: &str) -> Vec<String> {
        self.decide()
            .omitted_of(path)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }
}

fn minimal() -> Case {
    Case {
        mode: WorkspaceHarness::Minimal,
        root: DecisionRoot {
            config: "root-gate".into(),
            skills: vec![skill("locate-code"), skill("vitest")],
            preset_loaded: true,
        },
        workspaces: vec![DecisionWorkspace {
            ws: ws("apps/api"),
            config: "root-gate".into(),
            skills: vec![skill("locate-code"), skill("vitest")],
            preset_loaded: true,
        }],
        root_rendered: false,
        has: |_| true,
        authorship: |_| RootAuthorship::Absent,
        render: render_gate,
    }
}

fn root_case(names: &[(&str, &str)]) -> Case {
    Case {
        mode: WorkspaceHarness::Root,
        root: DecisionRoot {
            config: "root".into(),
            skills: vec![skill("review-diff")],
            preset_loaded: true,
        },
        workspaces: names
            .iter()
            .map(|(path, name)| DecisionWorkspace {
                ws: WsRef {
                    name: path.rsplit('/').next().expect("last").to_owned(),
                    path: (*path).to_owned(),
                },
                config: (*name).to_owned(),
                skills: vec![
                    skill("review-diff"),
                    skill("vitest"),
                    skill("nextjs-app-router"),
                ],
                preset_loaded: true,
            })
            .collect(),
        root_rendered: false,
        has: |_| true,
        authorship: |_| RootAuthorship::Absent,
        render: render_name,
    }
}

fn hoisted_ids(case: &Case) -> Vec<String> {
    let mut ids: Vec<String> = case.decide().hoisted.into_iter().map(|h| h.id).collect();
    ids.sort();
    ids
}

fn omitted_vec(decision: &WorkspaceSkillDecision<String>, path: &str) -> Vec<String> {
    decision
        .omitted_of(path)
        .expect("workspace")
        .iter()
        .cloned()
        .collect()
}

#[test]
fn omits_the_one_with_the_roots_bytes() {
    assert_eq!(minimal().omitted("apps/api"), ["locate-code", "vitest"]);
}

#[test]
fn keeps_the_one_that_interpolates_an_overridden_gate() {
    let mut case = minimal();
    case.workspaces[0].config = "own-gate".into();
    assert_eq!(case.omitted("apps/api"), ["locate-code"]);
}

#[test]
fn keeps_the_one_the_root_does_not_plan() {
    let mut case = minimal();
    case.root.skills = vec![skill("locate-code")];
    assert_eq!(case.omitted("apps/api"), ["locate-code"]);
}

#[test]
fn does_not_omit_when_the_root_does_not_hold_it() {
    let mut case = minimal();
    case.has = |_| false;
    assert!(case.omitted("apps/api").is_empty());
    case.has = |name| name == "locate-code";
    assert_eq!(case.omitted("apps/api"), ["locate-code"]);
}

#[test]
fn an_unloaded_preset_takes_no_part() {
    let mut case = minimal();
    case.workspaces[0].preset_loaded = false;
    assert!(case.omitted("apps/api").is_empty());
    let mut case = minimal();
    case.root.preset_loaded = false;
    assert!(case.omitted("apps/api").is_empty());
}

#[test]
fn full_omits_nothing() {
    let mut case = minimal();
    case.mode = WorkspaceHarness::Full;
    let decision = case.decide();
    assert!(decision.omitted.iter().all(|(_, ids)| ids.is_empty()));
    assert!(decision.hoisted.is_empty());
}

#[test]
fn decides_each_workspace_on_its_own() {
    let mut case = minimal();
    case.workspaces.push(DecisionWorkspace {
        ws: ws("apps/web"),
        config: "web-gate".into(),
        skills: vec![skill("locate-code"), skill("vitest")],
        preset_loaded: true,
    });
    assert_eq!(case.omitted("apps/api"), ["locate-code", "vitest"]);
    assert_eq!(case.omitted("apps/web"), ["locate-code"]);
}

#[test]
fn minimal_and_root_trim_full_does_not() {
    assert!(WorkspaceHarness::Minimal.is_trimmed());
    assert!(WorkspaceHarness::Root.is_trimmed());
    assert!(!WorkspaceHarness::Full.is_trimmed());
    assert_eq!(
        WorkspaceHarness::parse("root"),
        Some(WorkspaceHarness::Root)
    );
    assert_eq!(WorkspaceHarness::parse("nope"), None);
}

#[test]
fn codex_minimal_behaves_like_full() {
    let codex = SkillEngine::Codex;
    assert_eq!(
        codex.effective_mode(WorkspaceHarness::Minimal),
        WorkspaceHarness::Full
    );
    assert_eq!(
        codex.effective_mode(WorkspaceHarness::Root),
        WorkspaceHarness::Root
    );
    assert_eq!(
        codex.effective_mode(WorkspaceHarness::Full),
        WorkspaceHarness::Full
    );
    assert_eq!(
        SkillEngine::Claude.effective_mode(WorkspaceHarness::Minimal),
        WorkspaceHarness::Minimal
    );
    assert_eq!(codex.dest_of("x"), ".agents/skills/x/SKILL.md");
    assert_eq!(
        SkillEngine::Claude.dest_of("x"),
        ".claude/skills/x/SKILL.md"
    );
}

#[test]
fn root_never_hoists_a_core_skill_even_if_it_differs() {
    let decision = root_case(&[("apps/api", "api"), ("apps/web", "web")]).decide();
    assert!(decision.hoisted.iter().all(|h| h.id != "review-diff"));
    for path in ["apps/api", "apps/web"] {
        assert!(omitted_vec(&decision, path).contains(&"review-diff".to_owned()));
    }
}

#[test]
fn equal_bytes_hoist_one_skill_with_the_original_id() {
    let case = root_case(&[("apps/api", "same"), ("apps/web", "same")]);
    assert_eq!(hoisted_ids(&case), ["nextjs-app-router", "vitest"]);
    let decision = case.decide();
    for path in ["apps/api", "apps/web"] {
        assert!(omitted_vec(&decision, path).contains(&"vitest".to_owned()));
    }
    assert!(decision.hoisted.iter().all(|h| h.workspace_name.is_none()));
}

#[test]
fn different_bytes_hoist_each_as_slug_id() {
    let case = root_case(&[("apps/api", "api"), ("apps/web", "web")]);
    assert_eq!(
        hoisted_ids(&case),
        [
            "api-nextjs-app-router",
            "api-vitest",
            "web-nextjs-app-router",
            "web-vitest"
        ]
    );
    let decision = case.decide();
    let api_vitest = decision
        .hoisted
        .iter()
        .find(|h| h.id == "api-vitest")
        .expect("hoisted");
    assert_eq!(api_vitest.workspace_name.as_deref(), Some("api"));
    assert_eq!(
        omitted_vec(&decision, "apps/api"),
        ["nextjs-app-router", "review-diff", "vitest"]
    );
}

#[test]
fn a_root_version_that_differs_sends_the_contribution_as_slug_id() {
    let mut case = root_case(&[("apps/api", "api")]);
    case.root.skills = vec![skill("review-diff"), skill("vitest")];
    assert_eq!(hoisted_ids(&case), ["api-vitest", "nextjs-app-router"]);
}

#[test]
fn a_foreign_root_destination_is_blocked_and_not_omitted() {
    let mut case = root_case(&[("apps/api", "api")]);
    case.authorship = |name| {
        if name == "vitest" {
            RootAuthorship::Present(Authorship::Foreign)
        } else {
            RootAuthorship::Absent
        }
    };
    let decision = case.decide();
    assert_eq!(
        decision.blocked,
        [Blocked {
            workspace: "api".into(),
            id: "vitest".into(),
            reason: KeepReason::Foreign
        }]
    );
    let ids: Vec<&str> = decision.hoisted.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["nextjs-app-router"]);
    let omitted = omitted_vec(&decision, "apps/api");
    assert!(!omitted.contains(&"vitest".to_owned()));
    assert!(omitted.contains(&"nextjs-app-router".to_owned()));
}

#[test]
fn modified_and_newer_root_destinations_are_blocked_with_their_reason() {
    let mut case = root_case(&[("apps/api", "api")]);
    case.authorship = |name| match name {
        "vitest" => RootAuthorship::Present(Authorship::Modified),
        "nextjs-app-router" => RootAuthorship::Present(Authorship::Newer),
        _ => RootAuthorship::Absent,
    };
    let reasons: Vec<KeepReason> = case.decide().blocked.iter().map(|b| b.reason).collect();
    assert_eq!(reasons, [KeepReason::Modified, KeepReason::Newer]);
}

#[test]
fn a_hoisted_skill_is_omitted_only_when_the_root_will_hold_it() {
    let mut case = root_case(&[("apps/api", "api")]);
    case.has = |name| name == "review-diff";
    let decision = case.decide();
    let mut ids: Vec<&str> = decision.hoisted.iter().map(|h| h.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["nextjs-app-router", "vitest"]);
    assert_eq!(omitted_vec(&decision, "apps/api"), ["review-diff"]);
    case.root_rendered = true;
    let with_root = case.decide();
    assert!(omitted_vec(&with_root, "apps/api").contains(&"vitest".to_owned()));
}

#[test]
fn reordering_workspaces_renames_nothing() {
    let a = root_case(&[("apps/api", "api"), ("apps/web", "web")]);
    let b = root_case(&[("apps/web", "web"), ("apps/api", "api")]);
    assert_eq!(hoisted_ids(&a), hoisted_ids(&b));
}

fn named(name: &str, path: &str) -> WsRef {
    WsRef {
        name: name.to_owned(),
        path: path.to_owned(),
    }
}

#[test]
fn slugs_scope_collide_and_suffix() {
    let scoped = named("@moonar/backend", "apps/backend");
    assert_eq!(
        workspace_slug(&scoped, std::slice::from_ref(&scoped)),
        "moonar-backend"
    );
    let slugs = workspace_slugs(&[named("web", "apps/web"), named("Web", "services/web-api")]);
    assert_eq!(slugs[0].1, "apps-web");
    assert_eq!(slugs[1].1, "services-web-api");
    // Even the path slugs collide: a numeric suffix, in `workspaces[]` order.
    let values: Vec<String> =
        workspace_slugs(&[named("web", "apps/web"), named("web", "apps_web")])
            .into_iter()
            .map(|(_, s)| s)
            .collect();
    assert_eq!(values, ["apps-web-1", "apps-web-2"]);
    let empty = named("@@", "");
    assert_eq!(
        workspace_slug(&empty, std::slice::from_ref(&empty)),
        "workspace"
    );
}

#[test]
fn prune_candidates_are_empty_when_a_preset_did_not_load() {
    assert!(
        !root_case(&[("apps/api", "api")])
            .decide()
            .root_prune_candidates
            .is_empty()
    );
    let mut broken = root_case(&[("apps/api", "api")]);
    broken.workspaces[0].preset_loaded = false;
    assert!(broken.decide().root_prune_candidates.is_empty());
    let mut broken = root_case(&[("apps/api", "api")]);
    broken.root.preset_loaded = false;
    assert!(broken.decide().root_prune_candidates.is_empty());
}

#[test]
fn prune_candidates_exclude_what_this_run_hoists() {
    let decision = root_case(&[("apps/api", "api")]).decide();
    let names: Vec<&str> = decision
        .root_prune_candidates
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    assert!(!names.contains(&"vitest"));
    assert!(names.contains(&"api-vitest"));
}

// `plan_omitted_skill_removal` and the disk probes over a real directory.

fn fixture(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("navori-wsskills-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write(dir: &std::path::Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, content).expect("write");
}

fn navori_file(id: &str, body: &str) -> String {
    let meta = crate::markers::MarkerMeta {
        version: Some(crate::STAMP_VERSION.to_owned()),
        ..Default::default()
    };
    crate::markers::inject_managed_section("", id, body, &meta, Default::default()).output
}

fn removal(path: &str, recursive: bool) -> PendingRemoval {
    PendingRemoval {
        rel_path: path.to_owned(),
        recursive,
    }
}

#[test]
fn removes_a_pristine_copy_with_its_directory() {
    let dir = fixture("pristine");
    let text = navori_file("vitest", "body\n");
    write(&dir, ".claude/skills/vitest/SKILL.md", &text);
    let plan = plan_omitted_skill_removal(
        &DiskView(&dir),
        ".claude/skills",
        &skill("vitest"),
        &text,
        None,
    );
    assert_eq!(plan.removals, [removal(".claude/skills/vitest", true)]);
    assert!(plan.kept.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removes_only_the_file_when_the_user_has_siblings() {
    let dir = fixture("siblings");
    let text = navori_file("vitest", "body\n");
    write(&dir, ".claude/skills/vitest/SKILL.md", &text);
    write(&dir, ".claude/skills/vitest/notes.txt", "mine");
    let plan = plan_omitted_skill_removal(
        &DiskView(&dir),
        ".claude/skills",
        &skill("vitest"),
        &text,
        None,
    );
    assert_eq!(
        plan.removals,
        [removal(".claude/skills/vitest/SKILL.md", false)]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keeps_a_foreign_a_hand_edited_and_a_user_extended_copy() {
    let dir = fixture("kept");
    write(&dir, ".claude/skills/foreign/SKILL.md", "# mine\n");
    let text = navori_file("edited", "body\n");
    write(
        &dir,
        ".claude/skills/edited/SKILL.md",
        &text.replace("body", "hacked"),
    );
    let pristine = navori_file("extended", "body\n");
    write(
        &dir,
        ".claude/skills/extended/SKILL.md",
        &format!("{pristine}\nmy own notes\n"),
    );
    let view = DiskView(&dir);
    let verdict = |id: &str, expected: &str| {
        plan_omitted_skill_removal(&view, ".claude/skills", &skill(id), expected, None)
    };
    assert_eq!(
        verdict("foreign", "x").kept,
        [(
            ".claude/skills/foreign/SKILL.md".to_owned(),
            KeepReason::Foreign
        )]
    );
    assert_eq!(
        verdict("edited", &text).kept,
        [(
            ".claude/skills/edited/SKILL.md".to_owned(),
            KeepReason::Modified
        )]
    );
    let extended = verdict("extended", &pristine);
    assert_eq!(
        extended.kept,
        [(
            ".claude/skills/extended/SKILL.md".to_owned(),
            KeepReason::Modified
        )]
    );
    assert!(extended.removals.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn plans_the_legacy_flat_copy_and_never_follows_a_link() {
    let dir = fixture("flat");
    let text = navori_file("vitest", "body\n");
    write(&dir, ".claude/skills/vitest.md", &text);
    std::os::unix::fs::symlink(
        dir.join(".claude/skills/vitest.md"),
        dir.join(".claude/skills/linked.md"),
    )
    .expect("symlink");
    let view = DiskView(&dir);
    let flat = plan_omitted_skill_removal(&view, ".claude/skills", &skill("vitest"), &text, None);
    assert_eq!(flat.removals, [removal(".claude/skills/vitest.md", false)]);
    let linked = plan_omitted_skill_removal(&view, ".claude/skills", &skill("linked"), &text, None);
    assert!(linked.removals.is_empty());
    assert_eq!(linked.kept.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn disk_probes_use_lstat_and_authorship() {
    let dir = fixture("probes");
    write(
        &dir,
        ".claude/skills/own/SKILL.md",
        &navori_file("own", "b\n"),
    );
    write(&dir, ".claude/skills/theirs/SKILL.md", "# mine\n");
    std::os::unix::fs::symlink(dir.join("nowhere"), dir.join(".claude/skills/dangling"))
        .expect("symlink");
    let view = DiskView(&dir);
    let c = SkillEngine::Claude;
    assert!(disk_root_has(&view, c, false, &[], "own"));
    assert!(!disk_root_has(&view, c, false, &[], "theirs"));
    assert!(disk_root_has(
        &view,
        c,
        true,
        &["planned".to_owned()],
        "planned"
    ));
    assert_eq!(
        disk_root_authorship(&view, c, "absent"),
        RootAuthorship::Absent
    );
    assert_eq!(
        disk_root_authorship(&view, c, "own"),
        RootAuthorship::Present(Authorship::Ours)
    );
    assert_eq!(
        disk_root_authorship(&view, c, "theirs"),
        RootAuthorship::Present(Authorship::Foreign)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// `hoistTransform`, against vectors the TS produced (`workspace-skills.ts:326-349`).

fn hoist(id: &str, workspace: &str) -> HoistTransform {
    HoistTransform::new(id, Some(workspace)).expect("a slug-id hoist")
}

#[test]
fn a_skill_hoisted_under_its_own_id_needs_no_rewrite() {
    assert!(HoistTransform::new("vitest", None).is_none());
}

#[test]
fn the_rewrite_keeps_the_place_of_name_and_description() {
    let t = hoist("api-vitest", "api");
    assert_eq!(
        t.apply("---\nname: vitest\ndescription: Use when testing\nmetadata:\n  type: reference\n---\n\nBody\n"),
        "---\nname: api-vitest\ndescription: [api] Use when testing\nmetadata:\n  type: reference\n---\n\nBody\n"
    );
    // `name` after `description`: both keep their own positions.
    assert_eq!(
        t.apply(
            "---\ndescription: Use when testing\nname: vitest\nwhen_to_use: always\n---\nBody\n"
        ),
        "---\ndescription: [api] Use when testing\nname: api-vitest\nwhen_to_use: always\n---\nBody\n"
    );
    // Missing keys are appended, `name` first.
    assert_eq!(
        t.apply("---\nmetadata:\n  type: reference\n---\nBody\n"),
        "---\nmetadata:\n  type: reference\nname: api-vitest\ndescription: [api] \n---\nBody\n"
    );
    assert_eq!(t.apply("no frontmatter\n"), "no frontmatter\n");
    // The workspace name is sanitized like a `project.*` value.
    assert_eq!(
        hoist("api-vitest", "a<!--b-->  c").apply("---\nname: vitest\ndescription: x: y\n---\nB\n"),
        "---\nname: api-vitest\ndescription: [ab c] x: y\n---\nB\n"
    );
}

#[test]
fn a_long_description_is_cut_in_utf16_units_inside_the_cap() {
    let units = |s: &str| s.encode_utf16().count();
    let value_of = |out: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix("description: "))
            .expect("description")
            .to_owned()
    };
    let t = hoist("api-vitest", "api");
    let out = t.apply(&format!(
        "---\nname: vitest\ndescription: {}\n---\nB\n",
        "x".repeat(1600)
    ));
    assert_eq!(units(&value_of(&out)), SKILL_LISTING_CHAR_CAP);
    assert!(value_of(&out).ends_with("x\u{2026}"));
    // `when_to_use` shares the cap: room = 1536 - 30 - 6, cut at 1499.
    let out = t.apply(&format!(
        "---\nname: vitest\ndescription: {}\nwhen_to_use: {}\n---\nB\n",
        "\u{e9}".repeat(1600),
        "w".repeat(30)
    ));
    assert_eq!(units(&value_of(&out)), 6 + 1499 + 1);
    // An emoji (two units) that ends exactly at the cut stays whole.
    let kept = hoist("api-vitest", "api");
    let out = kept.apply(&format!(
        "---\nname: vitest\ndescription: {}\u{1f600}{}\n---\nB\n",
        "x".repeat(1529),
        "y".repeat(10)
    ));
    assert_eq!(units(&value_of(&out)), SKILL_LISTING_CHAR_CAP);
    assert!(!kept.delegated());
}

#[test]
fn a_cut_that_splits_a_surrogate_pair_delegates() {
    let t = hoist("api-vitest", "api");
    let _ = t.apply(&format!(
        "---\nname: vitest\ndescription: {}\u{1f600}{}\n---\nB\n",
        "x".repeat(1528),
        "y".repeat(10)
    ));
    assert!(t.delegated());
}
