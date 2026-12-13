//! Text keys are portable: no embedded-asset key and no manifest key holds a backslash (B1, B4),
//! and no embedded shell script holds a carriage return (it would break under Git Bash).

use navori_core::assets::ASSETS;
use navori_core::manifest::Manifest;

#[test]
fn keys_of_embedded_assets_have_no_backslash() {
    let offenders: Vec<&str> = ASSETS
        .iter()
        .map(|(key, _)| *key)
        .filter(|key| key.contains('\\'))
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");
    assert!(!ASSETS.is_empty(), "no embedded assets");
}

#[test]
fn keys_of_the_embedded_manifest_have_no_backslash() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = Manifest::embedded()?;
    let offenders: Vec<&str> = manifest
        .hooks
        .iter()
        .flat_map(|(id, hook)| {
            std::iter::once(id.as_str())
                .chain(hook.blocks.keys().map(String::as_str))
                .chain(hook.deps.keys().map(String::as_str))
        })
        .filter(|key| key.contains('\\'))
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");
    Ok(())
}

#[test]
fn keys_of_embedded_shell_scripts_hold_no_carriage_return() {
    let offenders: Vec<&str> = ASSETS
        .iter()
        .filter(|(key, bytes)| key.ends_with(".sh") && bytes.contains(&b'\r'))
        .map(|(key, _)| *key)
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");
}
