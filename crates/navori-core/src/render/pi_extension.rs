//! `.pi/extensions/navori.ts` from the derived asset (spec 0059 D29, T20): the template that
//! `scripts/js/gen-pi-extension-asset.mjs` takes from the built TS CLI, with the MCP plugin ids
//! and each role's tools filled in, then the `serializePiSource` header.

use crate::js_json::JsValue;
use crate::render::pi_owned::serialize_pi_source;
use crate::render::pi_roles::{PI_ROLE_NAMES, PiKnowledgeGrants, pi_role_tools};

/// `crates/navori-core/assets/pi/extension.ts.in`, kept fresh by the `oracle` job.
const EXTENSION_TEMPLATE: &str = include_str!("../../assets/pi/extension.ts.in");

/// The autonomy lane block (spec 0073), inserted at the marker only with the `autonomy` key.
const AUTONOMY_FILE_LANE: &str = include_str!("../../assets/pi/autonomy-file-lane.ts.in");

/// The insertion marker `gen-pi-extension-asset.mjs` leaves in the template.
const LANE_MARKER: &str = "{{lane:autonomyFiles}}";

/// The overlay's Edit/Write rules for Pi's file tools, as the rule strings of `overlay.rs`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PiFileRules {
    /// `deny` rules: the call is blocked.
    pub deny: Vec<String>,
    /// `ask` rules: the operator confirms.
    pub ask: Vec<String>,
}

impl PiFileRules {
    /// `{"deny":[...],"ask":[...]}`, the value injected at `{{json:autonomyFileRules}}`.
    #[must_use]
    pub fn to_json(&self) -> String {
        format!(
            "{{\"deny\":{},\"ask\":{}}}",
            json_strings(&self.deny),
            json_strings(&self.ask)
        )
    }
}

fn json_strings(items: &[String]) -> String {
    JsValue::Array(items.iter().map(|s| JsValue::string(s)).collect())
        .stringify(None)
        .unwrap_or_else(|| "[]".to_owned())
}

/// `serializePiSource(renderPiExtensionSource(mcpPluginIds, knowledgeGrants))`. `file_rules` is
/// `Some` only with the `autonomy` key; `None` leaves the template byte-identical to the TS output.
#[must_use]
pub fn render_pi_extension(
    mcp_plugin_ids: &[String],
    grants: &PiKnowledgeGrants,
    file_rules: Option<&PiFileRules>,
) -> String {
    let lane = file_rules.map_or_else(String::new, |rules| {
        format!(
            "{}\n      ",
            AUTONOMY_FILE_LANE.trim_end_matches('\n').replacen(
                "{{json:autonomyFileRules}}",
                &rules.to_json(),
                1
            )
        )
    });
    let mut source = EXTENSION_TEMPLATE.replacen(LANE_MARKER, &lane, 1).replacen(
        "{{json:mcpPluginIds}}",
        &json_strings(mcp_plugin_ids),
        1,
    );
    for role in PI_ROLE_NAMES {
        source = source.replacen(
            &format!("{{{{json:roleTools.{role}}}}}"),
            &json_strings(&pi_role_tools(role, grants)),
            1,
        );
    }
    serialize_pi_source(&source)
}

#[cfg(test)]
mod tests {
    use super::{EXTENSION_TEMPLATE, LANE_MARKER, PiFileRules, render_pi_extension};

    // Divergence: pi-version-floor
    #[test]
    fn the_embedded_runtime_check_pins_the_1_4_0_floor() {
        assert!(EXTENSION_TEMPLATE.contains("const PI_MIN_VERSION = \"1.4.0\";"));
        assert!(!EXTENSION_TEMPLATE.contains("const PI_MIN_VERSION = \"1.1.0\";"));
    }

    #[test]
    fn lane_marker_appears_once_and_none_removes_it() {
        assert_eq!(EXTENSION_TEMPLATE.matches(LANE_MARKER).count(), 1);
        let none = render_pi_extension(&[], &Vec::new(), None);
        assert!(!none.contains("{{"), "no placeholder is left with None");
        assert!(!none.contains("autonomyRules"));
        // Inline prefix: removing the marker changes nothing else in the template.
        let without = EXTENSION_TEMPLATE.replacen(LANE_MARKER, "", 1);
        assert!(without.contains("      bodyFiles = bridged.bodyFiles;"));
        assert!(none.contains("      bodyFiles = bridged.bodyFiles;"));
    }

    #[test]
    fn some_inserts_the_lane_once_with_the_rules() {
        let rules = PiFileRules {
            deny: vec!["Edit(~/.navori/autonomy/**)".to_owned()],
            ask: vec!["Write(/navori.config.json)".to_owned()],
        };
        let some = render_pi_extension(&[], &Vec::new(), Some(&rules));
        assert!(!some.contains("{{"), "no placeholder is left with Some");
        assert_eq!(
            some.matches("const autonomyRules: unknown = {\"deny\":")
                .count(),
            1
        );
        assert!(some.contains("\"ask\":[\"Write(/navori.config.json)\"]"));
        assert!(some.contains("\n      bodyFiles = bridged.bodyFiles;"));
    }

    fn rendered() -> String {
        render_pi_extension(&[], &Vec::new(), None)
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn lane_expand_resolves_file_urls_with_file_url_to_path() {
        let source = rendered();
        assert!(source.contains("import { fileURLToPath } from \"node:url\";"));
        assert!(source.contains("if (/^file:\\/\\//.test(text)) return fileURLToPath(text);"));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn bridge_reads_the_verdict_from_the_stdout_tail() {
        let source = rendered();
        assert!(source.contains("Whole output when it fits; otherwise only the tail is read, where a hook prints its decision."));
        assert!(source.contains("if (outTail.length > BRIDGE_STDOUT_HALF) outTail = outTail.subarray(outTail.length - BRIDGE_STDOUT_HALF);"));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn approval_claim_requires_the_navori_token() {
        assert!(rendered().contains(
            "const APPROVAL_CLAIM = /^(?=[\\s\\S]*\\bnavori\\b)[\\s\\S]*(?:^|[\\s='\"])--approved-by/;"
        ));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn approval_state_runs_git_with_hardening_flags() {
        let source = rendered();
        assert!(source.contains("const GIT_HARDENING = [\"-c\", \"core.fsmonitor=false\", \"-c\", \"core.hooksPath=/dev/null\"];"));
        assert!(source.contains(
            "await exec(\"git\", [...GIT_HARDENING, ...args], { cwd, timeout: 10_000 })"
        ));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn close_session_seals_the_audit_before_reclaiming() {
        assert!(
            rendered()
                .contains("for (const script of [\"audit-mode-close\", \"worktree-reclaim\"]) {")
        );
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn fingerprint_scratch_index_is_unique_per_call_and_removed() {
        let source = rendered();
        assert!(source.contains("\"--git-path\", scratchIndexName()]"));
        assert!(source.contains("load(\"node:crypto\") as { randomUUID?: () => string }"));
        assert!(!source.contains("fingerprintCounter"));
        assert!(source.contains("try { unlinkSync(scratch); } catch"));
        assert!(!source.contains("existsSync(scratch + \".lock\")"));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn tools_default_an_undefined_signal() {
        let source = rendered();
        assert!(source.contains("const signal = maybeSignal ?? new AbortController().signal;"));
        assert!(source.contains("signal ?? new AbortController().signal"));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn role_schema_is_a_flat_string_enum() {
        let source = rendered();
        assert!(source.contains("const ROLE_SCHEMA = Type.Unsafe<"));
        assert!(source.contains("{ type: \"string\", enum: [\"scout\", \"implementer\""));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn role_spec_normalizes_crlf() {
        assert!(rendered().contains("\"utf8\").replace(/\\r\\n?/g, \"\\n\");"));
    }

    // Divergence: pi-extension-hardening
    #[test]
    fn kept_notice_is_shown_then_emptied_without_following_symlinks() {
        let source = rendered();
        assert!(source.contains("const KEPT_NOTICE = \".claude/worktrees/.navori-kept-notice\";"));
        assert!(source.contains("function readKeptNotice(tree: string)"));
        assert!(source.contains("constants.O_RDWR | (constants.O_NOFOLLOW ?? 0)"));
        assert!(
            source.contains("if (notice && noticeShown) clearKeptNotice(noticePath, notice.body);")
        );
    }

    // Divergence: pi-dispatch-outside-worktree
    #[test]
    fn feature_checkout_refuses_state_in_a_worktree_outside_claude_worktrees() -> Result<(), String>
    {
        let source = render_pi_extension(&[], &Vec::new(), None);
        let start = source
            .find("function featureCheckout(cwd: string, feature: string): string {\n")
            .ok_or("featureCheckout is rendered")?;
        let body = &source[start..];
        let body = &body[..body.find("\n}\n").ok_or("featureCheckout ends")?];
        let refusal = body
            .find(concat!(
                "const outside = outsideWorktrees(cwd).filter((path) => holdsFeature(path, feature));\n",
                "  if (outside.length) {\n    throw new Error(",
            ))
            .ok_or("featureCheckout refuses a feature held outside .claude/worktrees")?;
        let first_resolution = body
            .find("linkedWorktrees(cwd)")
            .ok_or("linked worktrees resolve")?;
        assert!(
            refusal < first_resolution,
            "the refusal runs before any checkout is resolved"
        );
        assert!(body.contains("outside .claude/worktrees, which this session does not resolve"));
        assert!(source.contains("function outsideWorktrees(cwd: string): string[] {\n"));
        Ok(())
    }
}
