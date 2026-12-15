//! Strict validation of `.pi/navori.json`: what makes a manifest Navori's own (owner id, exact
//! schema, hook shape, the digest and the exact serialization), the v1 upgrade path and the
//! newer-schema refusal. Public API only; these are the cases the TS suite
//! `hook-placement.test.ts` ("manifest v2 validates strictly, upgrades v1 ...") used to assert
//! through the retired `owned-file.ts`.

use navori_core::render::pi_owned::{
    PiManifest, PiManifestHook, owns_pi_manifest, pi_manifest_schema_version, serialize_pi_manifest,
};

const HOOK_PATH: &str = ".pi/navori/hooks/guard-destructive.sh";

fn v2(hooks: Vec<PiManifestHook>) -> PiManifest {
    PiManifest {
        schema_version: 2,
        agents: vec!["scout".to_owned()],
        controls: None,
        hooks,
        owned_paths: vec![".pi/navori.json".to_owned()],
        ask: Vec::new(),
        deny: Vec::new(),
    }
}

fn hook() -> PiManifestHook {
    PiManifestHook {
        script: "guard-destructive".to_owned(),
        path: HOOK_PATH.to_owned(),
        on: "tool_call".to_owned(),
        tools: None,
        scope: "all".to_owned(),
        class: "enforced".to_owned(),
        interactive: false,
        timeout_ms: 1000.0,
        skip_on_error: false,
    }
}

// Covers: R15
#[test]
fn a_v2_manifest_is_owned_and_any_tampering_makes_it_foreign() {
    let text = serialize_pi_manifest(&v2(Vec::new()));
    assert!(owns_pi_manifest(&text));
    assert_eq!(pi_manifest_schema_version(&text), Some(2.0));
    assert!(!owns_pi_manifest(
        &text.replace("\".pi/navori.json\"", "\".pi/other.json\"")
    ));
    assert!(!owns_pi_manifest(
        &text.replace("\"pi-runtime\"", "\"someone-else\"")
    ));
    assert!(!owns_pi_manifest("{}"));
}

// Covers: R15
#[test]
fn a_well_formed_hook_entry_is_owned() {
    assert!(owns_pi_manifest(&serialize_pi_manifest(&v2(vec![hook()]))));
}

// Covers: R15
#[test]
fn a_malformed_hook_entry_makes_the_manifest_foreign() {
    let bad: Vec<(&str, PiManifestHook)> = vec![
        (
            "path of another script",
            PiManifestHook {
                path: ".pi/navori/hooks/other.sh".to_owned(),
                ..hook()
            },
        ),
        (
            "path traversal",
            PiManifestHook {
                script: "../x".to_owned(),
                path: ".pi/navori/hooks/../x.sh".to_owned(),
                ..hook()
            },
        ),
        (
            "unknown class",
            PiManifestHook {
                class: "blocking".to_owned(),
                ..hook()
            },
        ),
        (
            "zero timeout",
            PiManifestHook {
                timeout_ms: 0.0,
                ..hook()
            },
        ),
    ];
    for (why, entry) in bad {
        assert!(
            !owns_pi_manifest(&serialize_pi_manifest(&v2(vec![entry]))),
            "{why}"
        );
    }
}

// Covers: R15
#[test]
fn a_v1_manifest_is_still_owned_so_a_render_can_upgrade_it() {
    let v1 = PiManifest {
        schema_version: 1,
        agents: vec!["scout".to_owned()],
        controls: None,
        hooks: Vec::new(),
        owned_paths: Vec::new(),
        ask: Vec::new(),
        deny: Vec::new(),
    };
    let text = serialize_pi_manifest(&v1);
    assert!(owns_pi_manifest(&text));
    assert_eq!(pi_manifest_schema_version(&text), Some(1.0));
}

// Covers: R15
#[test]
fn a_schema_newer_than_this_cli_is_not_owned_but_its_version_is_readable() {
    let future = serialize_pi_manifest(&v2(Vec::new()))
        .replace("\"schemaVersion\": 2", "\"schemaVersion\": 3");
    assert!(!owns_pi_manifest(&future));
    assert_eq!(pi_manifest_schema_version(&future), Some(3.0));
}

// Covers: R6
#[test]
fn serialization_sorts_the_agents_so_it_is_deterministic() {
    let manifest = |agents: &[&str]| PiManifest {
        agents: agents.iter().map(|a| (*a).to_owned()).collect(),
        ..v2(Vec::new())
    };
    assert_eq!(
        serialize_pi_manifest(&manifest(&["reviewer", "scout"])),
        serialize_pi_manifest(&manifest(&["scout", "reviewer"])),
    );
}
