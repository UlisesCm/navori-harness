//! A8: the managed `.gitattributes` block exists only under `win32`, is removed with it, and
//! leaves the user's bytes (CRLF included) alone.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use navori_core::js_json::parse;
use navori_core::markers::InjectStatus;
use navori_core::render::collect::DiskView;
use navori_core::render::context::Lang;
use navori_core::render::ignore_files::plan_gitattributes;

type TestResult = Result<(), Box<dyn Error>>;

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("gitattributes-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

const WIN: &str = r#"{"project":{"platforms":["win32"]}}"#;
const NONE: &str = r#"{"name":"demo"}"#;

fn plan(
    dir: &Path,
    config: &str,
) -> Result<Option<navori_core::render::ignore_files::IgnoreFile>, Box<dyn Error>> {
    let config = parse(config).ok_or("config")?;
    Ok(
        plan_gitattributes(&DiskView(dir), &config, false, Lang::En, None)
            .map_err(|_| "delegate")?,
    )
}

#[test]
fn gitattributes_block_is_created_only_under_win32() -> TestResult {
    let dir = scratch("create")?;
    assert!(plan(&dir, NONE)?.is_none(), "no win32, no file");
    let file = plan(&dir, WIN)?.ok_or("a block")?;
    assert_eq!(file.status, InjectStatus::Created);
    assert!(file.content.contains("* text=auto eol=lf"));
    assert!(file.content.contains("*.sh text eol=lf"));
    Ok(())
}

#[test]
fn gitattributes_user_lines_survive_byte_for_byte_with_crlf() -> TestResult {
    let dir = scratch("crlf")?;
    let user = "*.png binary\r\n*.bat text eol=crlf\r\n";
    fs::write(dir.join(".gitattributes"), user)?;
    let file = plan(&dir, WIN)?.ok_or("a block")?;
    assert!(file.content.starts_with(user), "{:?}", file.content);
    fs::write(dir.join(".gitattributes"), &file.content)?;
    let again = plan(&dir, WIN)?.ok_or("a plan")?;
    assert_eq!(again.status, InjectStatus::Unchanged);
    assert_eq!(again.content, file.content);
    Ok(())
}

#[test]
fn gitattributes_block_is_removed_when_win32_leaves_and_user_bytes_stay() -> TestResult {
    let dir = scratch("remove")?;
    let user = "*.png binary\r\n";
    fs::write(dir.join(".gitattributes"), user)?;
    let with = plan(&dir, WIN)?.ok_or("a block")?;
    fs::write(dir.join(".gitattributes"), &with.content)?;
    let gone = plan(&dir, NONE)?.ok_or("a removal")?;
    assert_eq!(gone.status, InjectStatus::Updated);
    assert!(!gone.content.contains("text=auto"), "{:?}", gone.content);
    assert!(gone.content.starts_with(user), "{:?}", gone.content);
    // A file with no block is left alone.
    fs::write(dir.join(".gitattributes"), user)?;
    assert!(plan(&dir, NONE)?.is_none());
    Ok(())
}
