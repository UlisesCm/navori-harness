//! Repo tooling entry point for the hook assets (`scripts/js/corpus-asset.mjs` and
//! `scripts/js/rust-replay-assets.mjs`): the pieces of the render those scripts need and that
//! have no `navori` subcommand, served by the same Rust code the render runs. An example, not a
//! command: nothing here ships, adds to the CLI surface or needs a manifest row.
//!
//! ```text
//! cargo run -q -p navori-core --locked --example hook_assets -- role-policy
//! cargo run -q -p navori-core --locked --example hook_assets -- engram-policy
//! cargo run -q -p navori-core --locked --example hook_assets -- active-deps <ported.json> <hook-id> <script>
//! cargo run -q -p navori-core --locked --example hook_assets -- sign <impl> <script> [<dep>...]
//! ```
//!
//! `role-policy` and `engram-policy` print the `case` body `{{rolePolicy}}` / `{{engramPolicy}}`
//! carry for the default roster (an empty config). `active-deps` prints, one per line, the
//! manifest dependencies of `<hook-id>` that apply to the bytes of `<script>`. `sign` prints
//! `<script>` signed for `<impl>` over the bytes of every `<dep>` in the order given. Output goes
//! to stdout byte for byte; a failure prints one line on stderr and exits 1.

#![allow(
    clippy::disallowed_methods,
    reason = "a repo tooling example reads the files its arguments name"
)]

use std::error::Error;
use std::fs;
use std::io::Write as _;

use navori_core::js_json;
use navori_core::manifest::Manifest;
use navori_core::render::codex_policies::{build_engram_policy_shell, build_role_policy_shell};
use navori_core::render::native_hook::sign_native_script;

const USAGE: &str = "usage: hook_assets role-policy | engram-policy | active-deps <ported.json> <hook-id> <script> | sign <impl> <script> [<dep>...]";

/// What `args` (after the program name) ask for, as the bytes to print.
fn run(args: &[String]) -> Result<Vec<u8>, Box<dyn Error>> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["role-policy"] => {
            let empty =
                js_json::parse_checked("{}").map_err(|_| "the empty config did not parse")?;
            Ok(build_role_policy_shell(&empty).into_bytes())
        }
        ["engram-policy"] => build_engram_policy_shell()
            .map(String::into_bytes)
            .ok_or_else(|| "the bundled engram manifest could not be read".into()),
        ["active-deps", manifest, hook, script] => {
            let manifest = Manifest::parse(&fs::read_to_string(manifest)?)?;
            let hook_row = manifest
                .hooks
                .get(*hook)
                .ok_or_else(|| format!("{hook}: not in the manifest"))?;
            let names = hook_row.active_deps(&fs::read(script)?);
            Ok(names
                .iter()
                .map(|name| format!("{name}\n"))
                .collect::<String>()
                .into_bytes())
        }
        ["sign", implementation, script, deps @ ..] => {
            let script = fs::read_to_string(script)?;
            let bytes: Vec<Vec<u8>> = deps.iter().map(fs::read).collect::<Result<_, _>>()?;
            let refs: Vec<&[u8]> = bytes.iter().map(Vec::as_slice).collect();
            Ok(sign_native_script(&script, implementation, &refs).into_bytes())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(bytes) => {
            if std::io::stdout().lock().write_all(&bytes).is_err() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("hook_assets: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn text(words: &[&str]) -> Result<String, Box<dyn Error>> {
        Ok(String::from_utf8(run(&args(words))?)?)
    }

    #[test]
    fn the_role_policy_is_the_case_body_of_the_default_roster() -> Result<(), Box<dyn Error>> {
        let body = text(&["role-policy"])?;
        assert!(body.starts_with("  case \"$1\" in\n"), "{body}");
        assert!(body.ends_with("\n  esac"), "{body}");
        assert!(body.contains("    *) printf '%s\\n' "), "{body}");
        Ok(())
    }

    #[test]
    fn the_engram_policy_names_every_roster_role_and_the_fallback_arm() -> Result<(), Box<dyn Error>>
    {
        let body = text(&["engram-policy"])?;
        assert!(body.starts_with("  case \"$1\" in\n"), "{body}");
        assert!(
            body.contains("    publisher) : ;;"),
            "a retired role is denied: {body}"
        );
        assert!(body.contains("    *) "), "{body}");
        Ok(())
    }

    #[test]
    fn signing_matches_the_render_signature_and_covers_the_dependencies()
    -> Result<(), Box<dyn Error>> {
        let dir =
            std::env::temp_dir().join(format!("navori-hook-assets-sign-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let script = dir.join("hook.sh");
        let dep = dir.join("dep.sh");
        fs::write(&script, "echo hi\n")?;
        fs::write(&dep, "dep\n")?;
        let (s, d) = (script.to_string_lossy(), dep.to_string_lossy());
        let signed = text(&["sign", "rust", &s, &d])?;
        assert_eq!(signed, sign_native_script("echo hi\n", "rust", &[b"dep\n"]));
        let without = text(&["sign", "rust", &s])?;
        assert_ne!(
            signed, without,
            "the dependency bytes are part of the digest"
        );
        assert!(
            signed.ends_with("echo hi\n")
                && signed.starts_with("# navori:native-hook v=1 file=sha256:")
        );
        Ok(())
    }

    #[test]
    fn active_deps_follow_the_optional_block_markers_of_the_real_manifest()
    -> Result<(), Box<dyn Error>> {
        // `guard-destructive` sources the search-routing script only with its tgrep lane block.
        let dir =
            std::env::temp_dir().join(format!("navori-hook-assets-deps-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ported.json");
        let with_block = dir.join("with.sh");
        let without_block = dir.join("without.sh");
        fs::write(
            &with_block,
            "# navori:managed start id=\"tgrep-search-lane\" hash=\"x\"\nbody\n",
        )?;
        fs::write(&without_block, "body\n")?;
        let m = manifest.to_string_lossy();
        let with = text(&[
            "active-deps",
            &m,
            "guard-destructive",
            &with_block.to_string_lossy(),
        ])?;
        let without = text(&[
            "active-deps",
            &m,
            "guard-destructive",
            &without_block.to_string_lossy(),
        ])?;
        assert_eq!(with, "scripts/guard-search-routing.sh\n");
        assert_eq!(without, "");
        assert!(
            text(&[
                "active-deps",
                &m,
                "no-such-hook",
                &without_block.to_string_lossy()
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn an_unknown_request_prints_the_usage() {
        assert!(text(&["nope"]).is_err_and(|error| error.to_string().starts_with("usage:")));
        assert!(text(&["active-deps", "x"]).is_err());
    }
}
