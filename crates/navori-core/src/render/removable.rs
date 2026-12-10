//! The authorship test every delete path shares: `navoriAuthorship` and `isRemovableNavoriFile`
//! of `lib/render/removable.ts` (spec 0058 T14), with `requirePristine` for the Codex orphan
//! scans that judge a file against its fresh render (spec 0059 T19).

use crate::STAMP_VERSION;
use crate::integrity::js_trim_end;
use crate::js_json::{self, JsValue};
use crate::markers::{
    CommentStyle, compute_managed_hash, extract_managed_content, locate_managed_blocks,
    read_marker_attrs,
};
use crate::posix::js_trim;
use crate::render::collect::RepoView;
use crate::render::frontmatter::{parse_frontmatter_fields, split_frontmatter};
use crate::render::scaffold::{has_user_text_outside, scaffold_kind_of};
use crate::semver::is_downgrade;

/// `NavoriAuthorship`: only `Ours` may be deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authorship {
    /// Navori wrote it, at this CLI's version or older.
    Ours,
    /// A newer navori wrote it.
    Newer,
    /// Nothing in it says navori wrote it (or it is not a regular file).
    Foreign,
    /// Its block hash no longer matches its body.
    Modified,
}

impl Authorship {
    /// The TS string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ours => "ours",
            Self::Newer => "newer",
            Self::Foreign => "foreign",
            Self::Modified => "modified",
        }
    }
}

/// `KeepReason`: why a path survived a prune. Each answers a different question for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    /// Nothing says navori wrote it.
    Foreign,
    /// A newer navori wrote it.
    Newer,
    /// Navori's file, edited by the user.
    Modified,
    /// Machine-local state navori never versions.
    Ephemeral,
    /// A symlink: not followed, not unlinked.
    Symlink,
    /// A hook source still calls a retired script.
    HookReferenced,
    /// A hook config this render left alone still registers it.
    SettingsReferenced,
    /// `plugins.<id>.nativeHook` is declared.
    NativeHookDeclared,
}

impl KeepReason {
    /// The TS string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Foreign => "foreign",
            Self::Newer => "newer",
            Self::Modified => "modified",
            Self::Ephemeral => "ephemeral",
            Self::Symlink => "symlink",
            Self::HookReferenced => "hook-referenced",
            Self::SettingsReferenced => "settings-referenced",
            Self::NativeHookDeclared => "native-hook-declared",
        }
    }

    /// The non-`ours` authorship verdicts are keep reasons; `Ours` is none.
    #[must_use]
    pub const fn of_authorship(authorship: Authorship) -> Option<Self> {
        match authorship {
            Authorship::Ours => None,
            Authorship::Newer => Some(Self::Newer),
            Authorship::Foreign => Some(Self::Foreign),
            Authorship::Modified => Some(Self::Modified),
        }
    }
}

/// `openingTagFor`: the opening marker line of `id`, html or shell.
fn opening_tag_for<'a>(content: &'a str, id: &str) -> Option<&'a str> {
    [
        format!("navori:managed id=\"{id}\""),
        format!("navori:managed start id=\"{id}\""),
    ]
    .iter()
    .find_map(|opener| {
        let start = content.find(opener.as_str())?;
        let end = content[start..]
            .find('\n')
            .map_or(content.len(), |n| start + n);
        Some(&content[start..end])
    })
}

/// `/version="([^"]+)"/`, first match.
fn marked_version(scope: &str) -> Option<&str> {
    let mut rest = scope;
    while let Some(at) = rest.find("version=\"") {
        let value = &rest[at + 9..];
        if let Some(end) = value.find('"')
            && end > 0
        {
            return Some(&value[..end]);
        }
        rest = &rest[at + 1..];
    }
    None
}

/// `readNavoriOwnership` narrowed to a generated file: `$navori.managed === true`, and its
/// non-empty `version`.
fn generated_json_version(content: &str) -> Option<Option<String>> {
    let JsValue::Object(object) = js_json::parse(content)? else {
        return None;
    };
    let JsValue::Object(navori) = object.get("$navori")? else {
        return None;
    };
    if navori.get("managed") != Some(&JsValue::Bool(true)) {
        return None;
    }
    Some(match navori.get("version") {
        Some(JsValue::String(version)) => version.to_rust().filter(|v| !v.is_empty()),
        _ => None,
    })
}

/// `writerVersion`: the release that wrote `content`, or `None` when nothing claims navori did.
fn writer_version(content: &str, marker_id: Option<&str>) -> Option<String> {
    let scope = match marker_id {
        None => Some(content),
        Some(id) => opening_tag_for(content, id),
    };
    if let Some(scope) = scope
        && scope.contains("navori:managed")
        && let Some(version) = marked_version(scope)
    {
        return Some(version.to_owned());
    }
    if marker_id.is_some() {
        return None;
    }
    generated_json_version(content).flatten()
}

fn style_of(content: &str) -> CommentStyle {
    if content.contains("# navori:managed start") {
        CommentStyle::Shell
    } else {
        CommentStyle::Html
    }
}

/// `requirePristine`: the unit as navori renders it fresh, and the rewrite applied to the copy
/// on disk before comparing.
pub struct Pristine<'a> {
    /// `expected`.
    pub expected: &'a str,
    /// `normalize`.
    pub normalize: Option<&'a dyn Fn(&str) -> String>,
}

const BLOCK_TOKEN: &str = "@@navori-block@@";

static BLOCK_RUNS: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(&format!("(\\n*{BLOCK_TOKEN}\\n*)+")).ok());

/// `outsideTheBlocks`: frontmatter fields (sorted, `mcp__*` tools dropped) and the text around
/// the managed blocks, normalized. Keys sort by UTF-16 units where the TS uses `localeCompare`:
/// they differ only for distinct keys `localeCompare` ranks equal, which frontmatter keys are not.
fn outside_the_blocks(content: &str) -> Option<(Vec<(String, String)>, String)> {
    let style = style_of(content);
    let split = split_frontmatter(content);
    let mut text = split.body.to_owned();
    let mut blocks = locate_managed_blocks(split.body, style);
    blocks.sort_by_key(|block| std::cmp::Reverse(block.open_start));
    for block in blocks {
        text = format!(
            "{}\n{BLOCK_TOKEN}\n{}",
            &text[..block.open_start],
            &text[block.close_end..]
        );
    }
    let mut fields: Vec<(String, String)> = parse_frontmatter_fields(split.frontmatter)
        .entries()
        .iter()
        .map(|(key, value)| {
            if key == "tools" {
                let kept: Vec<&str> = value
                    .split(',')
                    .map(js_trim)
                    .filter(|tool| !tool.starts_with("mcp__"))
                    .collect();
                (key.clone(), kept.join(", "))
            } else {
                (key.clone(), value.clone())
            }
        })
        .collect();
    fields.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let lines: Vec<&str> = text.split('\n').map(js_trim_end).collect();
    let kept: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(i, line)| !line.is_empty() || (*i > 0 && !lines[i - 1].is_empty()))
        .map(|(_, line)| *line)
        .collect();
    let joined = kept.join("\n");
    let collapsed = BLOCK_RUNS
        .as_ref()?
        .replace_all(&joined, format!("\n{BLOCK_TOKEN}\n").as_str());
    Some((fields, js_trim(&collapsed).to_owned()))
}

/// `hasUserWrittenText`: `content` differs from `expected` outside its managed blocks.
fn has_user_written_text(content: &str, expected: &str) -> bool {
    let actual = outside_the_blocks(crate::render::native_hooks::strip_signature(content));
    let wanted = outside_the_blocks(expected);
    actual.is_none() || actual != wanted
}

/// `navoriAuthorship(path, markerId, { verifyHash })`.
#[must_use]
pub fn navori_authorship(
    view: &dyn RepoView,
    rel: &str,
    marker_id: Option<&str>,
    verify_hash: bool,
) -> Authorship {
    navori_authorship_pristine(view, rel, marker_id, verify_hash, None)
}

/// `navoriAuthorship(path, markerId, { verifyHash, requirePristine })`.
#[must_use]
pub fn navori_authorship_pristine(
    view: &dyn RepoView,
    rel: &str,
    marker_id: Option<&str>,
    verify_hash: bool,
    pristine: Option<&Pristine<'_>>,
) -> Authorship {
    // `lstat().isFile()` and a readable UTF-8 body, or it is not ours.
    let Some(content) = view.read_regular(rel) else {
        return Authorship::Foreign;
    };
    let Some(writer) = writer_version(&content, marker_id) else {
        return Authorship::Foreign;
    };
    if is_downgrade(Some(&writer), Some(STAMP_VERSION)) {
        return Authorship::Newer;
    }
    if verify_hash && content.contains("navori:managed") {
        let style = style_of(&content);
        for block in locate_managed_blocks(&content, style) {
            if marker_id.is_some_and(|id| block.id != id) {
                continue;
            }
            let stored =
                read_marker_attrs(&content, &block.id, style).and_then(|attrs| attrs.existing_hash);
            let body = extract_managed_content(&content, &block.id, style);
            if let (Some(stored), Some(body)) = (stored, body)
                && compute_managed_hash(&body) != stored
            {
                return Authorship::Modified;
            }
        }
    }
    if let Some(pristine) = pristine {
        let compared = pristine
            .normalize
            .map_or_else(|| content.clone(), |normalize| normalize(&content));
        if has_user_written_text(&compared, pristine.expected) {
            return Authorship::Modified;
        }
    }
    Authorship::Ours
}

/// `isRemovableNavoriFile(path, markerId)`.
#[must_use]
pub fn is_removable_navori_file(view: &dyn RepoView, rel: &str, marker_id: Option<&str>) -> bool {
    navori_authorship(view, rel, marker_id, false) == Authorship::Ours
}

/// What cutting a file's managed blocks yields (`StripResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StripResult {
    /// No navori marker at all: nothing to cut.
    None,
    /// A marker is present but the blocks cannot be paired cleanly: never cut.
    Malformed,
    /// The file with every block (and the newline after it) cut, the rest byte for byte.
    Ok(String),
}

/// `/navori:managed(?!-)/.test(text)`: the marker, but not `navori:managed-file`.
fn has_managed_marker(text: &str) -> bool {
    text.match_indices("navori:managed")
        .any(|(at, found)| !text[at + found.len()..].starts_with('-'))
}

/// `stripManagedBlocks`: `signed` of the file at `rel` with its managed blocks cut out.
#[must_use]
pub fn strip_managed_blocks(rel: &str, signed: &str) -> StripResult {
    // The native signature is navori's too, outside every block.
    let content = crate::render::native_hooks::strip_signature(signed);
    if !has_managed_marker(content) {
        return StripResult::None;
    }
    let Some(style) = scaffold_kind_of(rel).style else {
        return StripResult::Malformed;
    };
    let mut blocks = locate_managed_blocks(content, style);
    blocks.sort_by_key(|block| block.open_start);
    if blocks.is_empty() {
        return StripResult::Malformed;
    }
    if blocks
        .windows(2)
        .any(|pair| pair[1].open_start < pair[0].close_end)
    {
        return StripResult::Malformed;
    }
    let mut stripped = content.to_owned();
    for block in blocks.iter().rev() {
        let mut end = block.close_end;
        if content[end..].starts_with("\r\n") {
            end += 2;
        } else if content[end..].starts_with('\n') {
            end += 1;
        }
        stripped.replace_range(block.open_start..end, "");
    }
    if has_managed_marker(&stripped) {
        StripResult::Malformed
    } else {
        StripResult::Ok(stripped)
    }
}

/// What a retire path does with a file whose authorship is `Ours` (`retireDecision`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetireDecision {
    /// Nothing but navori's blocks and scaffold: delete it.
    Remove,
    /// The user wrote text outside the blocks: write this content, the blocks cut.
    Strip(String),
    /// The blocks cannot be paired safely: keep the file whole.
    Keep,
}

/// `retireDecision`: the one criterion every retire path shares for an `Ours` file (#1604, #1610).
#[must_use]
pub fn retire_decision(rel: &str, content: &str, config: &JsValue) -> RetireDecision {
    match strip_managed_blocks(rel, content) {
        StripResult::Malformed => RetireDecision::Keep,
        StripResult::Ok(stripped) if has_user_text_outside(rel, &stripped, config) => {
            RetireDecision::Strip(stripped)
        }
        StripResult::Ok(_) | StripResult::None => RetireDecision::Remove,
    }
}

/// `retireDecision` of the file on disk at `rel`; a file that cannot be read is `Remove` (its
/// authorship, judged before, already said it is navori's).
#[must_use]
pub fn retire_decision_of(view: &dyn RepoView, rel: &str, config: &JsValue) -> RetireDecision {
    view.read_regular(rel)
        .map_or(RetireDecision::Remove, |content| {
            retire_decision(rel, &content, config)
        })
}

/// The write a strip is: the file's new content, as an update of the existing path (the commit
/// backs the file up before it is rewritten).
#[must_use]
pub fn strip_write(rel: &str, content: String) -> crate::render::collect::PendingWrite {
    crate::render::collect::PendingWrite {
        rel_path: rel.to_owned(),
        content,
        status: crate::markers::InjectStatus::Updated,
        chmod_exec: false,
    }
}

/// The warning every route reports a strip with (the same text in TS and Rust).
#[must_use]
pub fn stripped_warning(rel: &str) -> String {
    format!("stripped {rel} — navori blocks removed, text outside them kept")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::assets;
    use crate::render::managed_file::{RenderManagedFileInput, render_managed_file};

    const CONFIGS: [&str; 2] = [
        r#"{"project":{"name":"demo"}}"#,
        r#"{"project":{"name":"demo","criticalAreas":["billing"],"legacyPaths":["old/"]}}"#,
    ];

    fn config(text: &str) -> JsValue {
        js_json::parse(text).unwrap_or(JsValue::Null)
    }

    fn fresh(asset: &str, style: CommentStyle, config: &JsValue, pi: bool) -> Option<String> {
        let adapt = |text: &str| crate::render::pi_compat::adapt_harness_text_for_pi(text);
        let input = RenderManagedFileInput {
            asset,
            style,
            existing: None,
            managed_id: "fixture",
            source: "fixture",
            version: STAMP_VERSION,
            config,
            extra_vars: std::collections::BTreeMap::new(),
            transform: pi.then_some(&adapt as &dyn Fn(&str) -> String),
            engine: None,
            force_overwrite: false,
            ambient_floor: None,
        };
        render_managed_file(&input).ok().map(|r| r.content)
    }

    /// No false positive: everything navori renders fresh, from every real asset, is removable.
    #[test]
    fn removable_scaffold_of_every_real_asset_is_deleted() {
        let mut checked = 0usize;
        for text in CONFIGS {
            let config = config(text);
            for (path, bytes) in assets::under("packages/") {
                let asset = String::from_utf8_lossy(bytes);
                let (style, rels): (CommentStyle, Vec<&str>) = if path.ends_with(".sh") {
                    (
                        CommentStyle::Shell,
                        vec![".claude/hooks/x.sh", ".pi/navori/hooks/x.sh"],
                    )
                } else if path.ends_with(".md") && path.contains("core-assets/") {
                    (
                        CommentStyle::Html,
                        vec![
                            ".claude/skills/x.md",
                            ".claude/agents/x.md",
                            ".claude/context/x.md",
                            ".agents/skills/x/SKILL.md",
                        ],
                    )
                } else {
                    continue;
                };
                for pi in [false, true] {
                    let Some(content) = fresh(&asset, style, &config, pi) else {
                        continue;
                    };
                    if !has_managed_marker(&content) {
                        continue;
                    }
                    for rel in &rels {
                        assert_eq!(
                            retire_decision(rel, &content, &config),
                            RetireDecision::Remove,
                            "{path} as {rel} (pi={pi}) must be removable"
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert!(
            checked > 50,
            "the fixture checked too few assets: {checked}"
        );
    }

    // Divergence: retire-strip-user-text
    #[test]
    fn removable_user_line_strips_and_keeps_the_text() {
        let config = config(CONFIGS[0]);
        let content = "#!/usr/bin/env bash\n# navori:managed start id=\"h\" source=\"s\" version=\"0.1.0\" hash=\"x\"\necho hi\n# navori:managed end id=\"h\"\n# my own line\n";
        assert_eq!(
            retire_decision(".claude/hooks/h.sh", content, &config),
            RetireDecision::Strip("#!/usr/bin/env bash\n# my own line\n".to_owned())
        );
    }

    // Divergence: retire-strip-user-text
    #[test]
    fn removable_malformed_marker_keeps_the_file() {
        let config = config(CONFIGS[0]);
        let orphan =
            "# navori:managed start id=\"h\" source=\"s\" version=\"0.1.0\" hash=\"x\"\necho\n";
        assert_eq!(
            retire_decision(".claude/hooks/h.sh", orphan, &config),
            RetireDecision::Keep
        );
        assert_eq!(
            retire_decision(".claude/hooks/h.txt", orphan, &config),
            RetireDecision::Keep
        );
    }

    #[test]
    fn removable_no_marker_is_nothing_to_cut() {
        let config = config(CONFIGS[0]);
        assert_eq!(
            retire_decision(".claude/hooks/h.sh", "echo\n", &config),
            RetireDecision::Remove
        );
    }

    /// Prose outputs: only navori's own seed lines are removable; any other line is the user's.
    #[test]
    fn removable_prose_scaffold_goes_and_user_lines_stay() {
        let config = config(CONFIGS[0]);
        let block = "<!-- navori:managed id=\"x\" hash=\"h\" version=\"0.1.0\" -->\nbody\n<!-- /navori:managed id=\"x\" -->\n";
        let seeded = format!(
            "# AGENTS.md\n{block}\n<!-- navori:user-section -->\n<!-- user: additional rules for Codex -->\n"
        );
        assert_eq!(
            retire_decision("AGENTS.md", &seeded, &config),
            RetireDecision::Remove
        );
        let edited = format!("{seeded}my own rule\n");
        assert!(matches!(
            retire_decision("AGENTS.md", &edited, &config),
            RetireDecision::Strip(_)
        ));
        // A line equal to another kind's scaffold is still the user's here.
        assert!(matches!(
            retire_decision("CLAUDE.md", &seeded, &config),
            RetireDecision::Strip(_)
        ));
    }

    #[test]
    fn removable_managed_file_marker_is_not_a_block_marker() {
        assert!(!has_managed_marker("# navori:managed-file x"));
        assert!(has_managed_marker("navori:managed-file navori:managed"));
    }
}
