//! `navori_core::render::workspace_skills::decide_workspace_skills` and `workspace_slugs` against
//! the real `decideWorkspaceSkills` / `workspaceSlugs` (spec 0078 P2a): random roots, workspaces,
//! modes, plans, rendered bytes, root holdings and root authorship, compared field by field.

mod support;

use std::collections::BTreeSet;

use navori_core::render::removable::Authorship;
use navori_core::render::workspace_skills::{
    DecideInput, DecisionRoot, DecisionWorkspace, PlannedSkill, RootAuthorship, SkillKind,
    WorkspaceHarness, WorkspaceSkillDecision, WsRef, decide_workspace_skills, workspace_slugs,
};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const x = await import({:?});",
        cli_module("engines/shared/workspace-skills.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "const sk = (id) => ({ id, assetPath: '/a/' + id + '.md', managedId: id });\n\
     const cfg = (name) => ({ name });\n\
     if (request.op === 'slugs') return [...x.workspaceSlugs(request.all)];\n\
     const r = request;\n\
     const input = {\n\
       mode: r.mode,\n\
       root: { config: cfg(r.root.config), skills: r.root.skills.map(sk), presetLoaded: r.root.presetLoaded },\n\
       workspaces: r.workspaces.map((w) => ({ ws: { name: w.name, path: w.path }, config: cfg(w.config), skills: w.skills.map(sk), presetLoaded: w.presetLoaded })),\n\
       allWorkspaces: r.all,\n\
       rootRendered: r.rootRendered,\n\
       kindOf: (s) => r.kinds[s.id],\n\
       render: (s, c) => (r.dependent.includes(s.id) ? s.id + ':' + c.name : s.id),\n\
       rootHas: (n) => r.has.includes(n),\n\
       rootAuthorship: (n) => r.auth[n] ?? 'absent',\n\
     };\n\
     const d = x.decideWorkspaceSkills(input);\n\
     const h = (s) => [s.id, s.source.id, s.config.name, s.workspaceName ?? null];\n\
     return { omitted: [...d.omitted].map(([k, v]) => [k, [...v].sort()]), hoisted: d.hoisted.map(h), prune: d.rootPruneCandidates.map(h), blocked: d.blocked.map((b) => [b.workspace, b.id, b.reason]) };",
);

const POOL: [&str; 6] = [
    "locate-code",
    "review-diff",
    "resolve-ticket",
    "vitest",
    "nextjs-app-router",
    "lib-a",
];
const NAMES: [&str; 12] = [
    "locate-code",
    "review-diff",
    "vitest",
    "nextjs-app-router",
    "lib-a",
    "web-vitest",
    "api-vitest",
    "apps-web-vitest",
    "apps-web-1-vitest",
    "web-lib-a",
    "api-nextjs-app-router",
    "svc-api-lib-a",
];
const PATHS: [&str; 3] = ["apps/web", "apps_web", "svc/api"];
const WS_NAMES: [&str; 4] = ["web", "Web", "api", "@s/api"];
const CONFIGS: [&str; 3] = ["a", "b", "root"];

fn kind_of(id: &str) -> (SkillKind, &'static str) {
    match id {
        "locate-code" | "review-diff" => (SkillKind::Core, "core"),
        "resolve-ticket" => (SkillKind::Workflow, "workflow"),
        "nextjs-app-router" => (SkillKind::Preset, "preset"),
        _ => (SkillKind::Library, "library"),
    }
}

fn skills() -> impl Strategy<Value = Vec<String>> {
    prop::sample::subsequence(POOL.to_vec(), 0..=POOL.len())
        .prop_map(|v| v.into_iter().map(str::to_owned).collect())
}

fn authorship(code: u8) -> Option<(&'static str, RootAuthorship)> {
    match code {
        0 => None,
        1 => Some(("ours", RootAuthorship::Present(Authorship::Ours))),
        2 => Some(("foreign", RootAuthorship::Present(Authorship::Foreign))),
        3 => Some(("modified", RootAuthorship::Present(Authorship::Modified))),
        _ => Some(("newer", RootAuthorship::Present(Authorship::Newer))),
    }
}

fn plan(ids: &[String]) -> Vec<PlannedSkill> {
    ids.iter()
        .map(|id| PlannedSkill {
            id: id.clone(),
            asset_path: format!("/a/{id}.md"),
            managed_id: id.clone(),
        })
        .collect()
}

type WsSpec = (usize, String, bool, Vec<String>, bool);

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    // Covers: R67
    #[test]
    fn decision_matches_ts(
        mode in prop::sample::select(vec!["minimal", "full", "root"]),
        root_skills in skills(),
        root_config in prop::sample::select(CONFIGS.to_vec()),
        root_loaded in prop::bool::weighted(0.9),
        root_rendered in any::<bool>(),
        dependent in prop::sample::subsequence(POOL.to_vec(), 0..=POOL.len()),
        has in prop::sample::subsequence(NAMES.to_vec(), 0..=NAMES.len()),
        auth in prop::collection::vec(0u8..5, NAMES.len()),
        extra_disabled in 0usize..2,
        specs in prop::collection::vec(
            (0usize..WS_NAMES.len(), prop::sample::select(CONFIGS.to_vec()).prop_map(str::to_owned), prop::bool::weighted(0.9), skills(), any::<bool>()),
            1..=3,
        ),
    ) {
        // Declared workspaces (`all`): one per spec, plus up to one disabled/missing, never
        // duplicating a path.
        let specs: Vec<WsSpec> = specs;
        let mut all: Vec<WsRef> = Vec::new();
        for (i, (name, _, _, _, _)) in specs.iter().enumerate() {
            all.push(WsRef { name: WS_NAMES[*name].to_owned(), path: PATHS[i].to_owned() });
        }
        if extra_disabled == 1 && specs.len() < PATHS.len() {
            all.push(WsRef { name: "web".to_owned(), path: PATHS[specs.len()].to_owned() });
        }
        // The decision sees the workspaces that exist; a spec flagged `false` is one that does
        // not (declared, absent from disk).
        let present: Vec<usize> = (0..specs.len()).filter(|i| specs[*i].4 || *i == 0).collect();
        let root = DecisionRoot {
            config: root_config.to_owned(),
            skills: plan(&root_skills.iter().map(String::clone).collect::<Vec<_>>()),
            preset_loaded: root_loaded,
        };
        let workspaces: Vec<DecisionWorkspace<String>> = present
            .iter()
            .map(|&i| DecisionWorkspace {
                ws: all[i].clone(),
                config: specs[i].1.clone(),
                skills: plan(&specs[i].3),
                preset_loaded: specs[i].2,
            })
            .collect();
        let auth_map: Vec<(&str, u8)> = NAMES.iter().copied().zip(auth.iter().copied()).collect();
        let has_set: BTreeSet<&str> = has.iter().copied().collect();
        let dependent_set: BTreeSet<&str> = dependent.iter().copied().collect();
        let harness = WorkspaceHarness::parse(mode).ok_or_else(|| TestCaseError::fail("mode"))?;
        let render = |s: &PlannedSkill, c: &String| {
            if dependent_set.contains(s.id.as_str()) { format!("{}:{c}", s.id) } else { s.id.clone() }
        };
        let kind = |s: &PlannedSkill| kind_of(&s.id).0;
        let root_has = |n: &str| has_set.contains(n);
        let root_auth = |n: &str| {
            auth_map
                .iter()
                .find(|(name, _)| *name == n)
                .and_then(|(_, code)| authorship(*code))
                .map_or(RootAuthorship::Absent, |(_, a)| a)
        };
        let rust = decide_workspace_skills(&DecideInput {
            mode: harness,
            root: &root,
            workspaces: &workspaces,
            all_workspaces: &all,
            root_rendered,
            kind_of: &kind,
            render: &render,
            root_has: &root_has,
            root_authorship: &root_auth,
        });

        let kinds: serde_json::Map<String, Value> = POOL
            .iter()
            .map(|id| ((*id).to_owned(), json!(kind_of(id).1)))
            .collect();
        let auth_json: serde_json::Map<String, Value> = auth_map
            .iter()
            .filter_map(|(name, code)| authorship(*code).map(|(text, _)| ((*name).to_owned(), json!(text))))
            .collect();
        let request = json!({
            "mode": mode,
            "root": { "config": root_config, "skills": root_skills, "presetLoaded": root_loaded },
            "workspaces": workspaces.iter().map(|w| json!({
                "name": w.ws.name, "path": w.ws.path, "config": w.config,
                "skills": w.skills.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
                "presetLoaded": w.preset_loaded,
            })).collect::<Vec<_>>(),
            "all": all.iter().map(|w| json!({ "name": w.name, "path": w.path })).collect::<Vec<_>>(),
            "rootRendered": root_rendered,
            "kinds": kinds,
            "dependent": dependent,
            "has": has,
            "auth": auth_json,
        });
        let ts = NODE.ask(&request).map_err(TestCaseError::fail)?;
        prop_assert_eq!(&ts, &summary(&rust), "request: {}", request);

        let slugs = NODE
            .ask(&json!({ "op": "slugs", "all": request["all"] }))
            .map_err(TestCaseError::fail)?;
        let ours: Vec<Value> = workspace_slugs(&all).into_iter().map(|(p, s)| json!([p, s])).collect();
        prop_assert_eq!(slugs, Value::Array(ours));
    }
}

fn summary(d: &WorkspaceSkillDecision<String>) -> Value {
    let hoisted = |list: &[navori_core::render::workspace_skills::HoistedSkill<String>]| {
        list.iter()
            .map(|h| json!([h.id, h.source.id, h.config, h.workspace_name]))
            .collect::<Vec<_>>()
    };
    json!({
        "omitted": d.omitted.iter().map(|(p, ids)| json!([p, ids.iter().collect::<Vec<_>>()])).collect::<Vec<_>>(),
        "hoisted": hoisted(&d.hoisted),
        "prune": hoisted(&d.root_prune_candidates),
        "blocked": d.blocked.iter().map(|b| json!([b.workspace, b.id, b.reason.as_str()])).collect::<Vec<_>>(),
    })
}
