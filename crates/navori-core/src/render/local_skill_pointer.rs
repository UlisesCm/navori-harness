//! `engines/shared/local-skill-pointer.ts`: the generated `.agents/skills/<id>/SKILL.md` pointer
//! to a project-local skill, and its classification against a repo view (what an engine sees;
//! `doctor` classifies against the disk through the same loop).

use crate::diagnose::doctor_local::{LocalSkills, classify_local_skill_ids};
use crate::integrity::{is_js_whitespace, js_trim_end};
use crate::js_json::JsValue;
use crate::render::collect::RepoView;
use crate::render::frontmatter::{get_frontmatter_field, split_frontmatter};
use crate::render::interpolate::sanitize_project_value;
use crate::render::removable::{Authorship, navori_authorship};

/// `localSkillPointerMarkerId`.
#[must_use]
pub fn local_skill_pointer_marker_id(id: &str) -> String {
    format!("{id}-local-pointer")
}

/// `localSkillPointerDestRel`.
#[must_use]
pub fn local_skill_pointer_dest_rel(id: &str) -> String {
    format!(".agents/skills/{id}/SKILL.md")
}

/// `resolveLocalSkillPath(cwd, id)`: the source's repo-relative path when it exists (the
/// directory form only, flat slugs only).
#[must_use]
pub fn local_skill_source_rel(view: &dyn RepoView, id: &str) -> Option<String> {
    let trimmed = js_trim_end(id.trim_start_matches(is_js_whitespace));
    if id.is_empty() || trimmed != id || id.contains(['/', '\\']) || id.contains("..") {
        return None;
    }
    let rel = format!(".claude/skills/{id}/SKILL.md");
    view.exists(&rel).then_some(rel)
}

/// `classifyLocalSkills(cwd, ids, planSkillIds)` over a repo view.
#[must_use]
pub fn classify_local_skills_in_view(
    view: &dyn RepoView,
    ids: &[String],
    in_plan: impl Fn(&str) -> bool,
) -> LocalSkills {
    let classified: Result<LocalSkills, std::convert::Infallible> = classify_local_skill_ids(
        ids,
        in_plan,
        |id| local_skill_source_rel(view, id).is_some(),
        |id| {
            let dest = local_skill_pointer_dest_rel(id);
            Ok(view.exists(&dest)
                && navori_authorship(view, &dest, Some(&local_skill_pointer_marker_id(id)), true)
                    == Authorship::Foreign)
        },
    );
    classified.unwrap_or_default()
}

/// The `ids` of a config's `project.localSkills` (non-strings dropped).
#[must_use]
pub fn config_local_skill_ids(config: &JsValue) -> Vec<String> {
    let list = match config {
        JsValue::Object(object) => object.get("project").and_then(|p| match p {
            JsValue::Object(project) => project.get("localSkills"),
            _ => None,
        }),
        _ => None,
    };
    match list {
        Some(JsValue::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                JsValue::String(text) => text.to_rust(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A single layer of matching quotes, in UTF-16 units like the TS.
fn unquote(value: &str) -> &str {
    let quoted = value.encode_utf16().count() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')));
    if quoted {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

/// `buildLocalSkillPointerContent(sourceText, id)`.
#[must_use]
pub fn build_local_skill_pointer_content(source_text: &str, id: &str) -> String {
    let split = split_frontmatter(source_text);
    let raw_name = get_frontmatter_field(split.frontmatter, "name");
    let name = sanitize_project_value(unquote(raw_name.as_deref().unwrap_or(id)));
    let name = if name.is_empty() { id.to_owned() } else { name };
    let description = match get_frontmatter_field(split.frontmatter, "description")
        .filter(|raw| !raw.is_empty())
    {
        Some(raw) => sanitize_project_value(unquote(&raw)),
        None => format!("Project-local skill at .claude/skills/{id}/SKILL.md."),
    };
    let quoted = JsValue::string(&description)
        .stringify(None)
        .unwrap_or_default();
    let source_rel = format!(".claude/skills/{id}/SKILL.md");
    let body = format!(
        "Project-local skill, maintained in `{source_rel}` (relative to the directory that holds `.agents/`). Read that file before acting; its supporting files resolve relative to its directory. This entry only makes it discoverable here.\n"
    );
    format!("---\nname: {name}\ndescription: {quoted}\n---\n\n{body}")
}

#[cfg(test)]
mod tests {
    use super::build_local_skill_pointer_content;

    #[test]
    fn pointer_takes_name_and_description_from_the_source() {
        let text = build_local_skill_pointer_content(
            "---\nname: \"dom\"\ndescription: 'Use when <!-- x --> a \"q\"'\n---\nbody\n",
            "dominio",
        );
        assert!(
            text.starts_with("---\nname: dom\ndescription: \"Use when x a \\\"q\\\"\"\n---\n\n")
        );
    }

    #[test]
    fn pointer_falls_back_to_the_id() {
        let text = build_local_skill_pointer_content("no frontmatter", "dominio");
        assert!(text.contains("name: dominio\n"));
        assert!(text.contains("\"Project-local skill at .claude/skills/dominio/SKILL.md.\""));
    }
}
