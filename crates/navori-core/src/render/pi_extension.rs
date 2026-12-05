//! `.pi/extensions/navori.ts` from the derived asset (spec 0059 D29, T20): the template that
//! `scripts/js/gen-pi-extension-asset.mjs` takes from the built TS CLI, with the MCP plugin ids
//! and each role's tools filled in, then the `serializePiSource` header.

use crate::js_json::JsValue;
use crate::render::pi_owned::serialize_pi_source;
use crate::render::pi_roles::{PI_ROLE_NAMES, PiKnowledgeGrants, pi_role_tools};

/// `crates/navori-core/assets/pi/extension.ts.in`, kept fresh by the `oracle` job.
const EXTENSION_TEMPLATE: &str = include_str!("../../assets/pi/extension.ts.in");

fn json_strings(items: &[String]) -> String {
    JsValue::Array(items.iter().map(|s| JsValue::string(s)).collect())
        .stringify(None)
        .unwrap_or_else(|| "[]".to_owned())
}

/// `serializePiSource(renderPiExtensionSource(mcpPluginIds, knowledgeGrants))`.
#[must_use]
pub fn render_pi_extension(mcp_plugin_ids: &[String], grants: &PiKnowledgeGrants) -> String {
    let mut source =
        EXTENSION_TEMPLATE.replacen("{{json:mcpPluginIds}}", &json_strings(mcp_plugin_ids), 1);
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
    use super::render_pi_extension;

    // Divergence: pi-dispatch-outside-worktree
    #[test]
    fn feature_checkout_refuses_state_in_a_worktree_outside_claude_worktrees() -> Result<(), String>
    {
        let source = render_pi_extension(&[], &Vec::new());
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
