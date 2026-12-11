//! Monorepo facts a render needs (spec 0078): `packages/cli/src/lib/workspace/monorepo.ts`.
//!
//! `enabled_workspaces` is `enabledMonorepoWorkspaces`, [`effective_config_for_workspace`] is
//! `effectiveConfigForWorkspace` and [`build_monorepo_context`] is `buildMonorepoContext`. A
//! workspace has no `engines` or `enabled` of its own (`MonorepoWorkspaceSchema`): every
//! workspace renders the root's engines.

use crate::js_json::{JsObject, JsValue};

/// How a render treats the workspaces of an enabled monorepo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum WorkspaceMode {
    /// A monorepo with workspaces delegates to the TS (every caller but `render`).
    #[default]
    Refuse,
    /// Render the root and every declared workspace (`workspaceHarness: "full"` or `"minimal"`).
    Full,
    /// `render --workspace <name>`: only that workspace, no root (the name is validated by
    /// [`find_workspace`] before the render).
    Only(String),
}

/// Why `--workspace <name>` cannot render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterError {
    /// No enabled monorepo workspaces: `workspace-requires-monorepo`.
    RequiresMonorepo,
    /// No workspace by that name: `workspace-not-found`, with the declared names joined by `, `.
    NotFound {
        /// The declared names.
        known: String,
    },
}

impl FilterError {
    /// The stable `reasonCode` of the TS result.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::RequiresMonorepo => "workspace-requires-monorepo",
            Self::NotFound { .. } => "workspace-not-found",
        }
    }
}

/// The `--workspace` match of `runRenderCore`: the enabled workspace called `name`.
///
/// # Errors
/// [`FilterError`] when the config declares no enabled workspaces or none has that name.
pub fn find_workspace(config: &JsValue, name: &str) -> Result<Workspace, FilterError> {
    let declared = enabled_workspaces(config);
    if declared.is_empty() {
        return Err(FilterError::RequiresMonorepo);
    }
    let known = declared
        .iter()
        .map(|w| w.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    declared
        .into_iter()
        .find(|w| w.name == name)
        .ok_or(FilterError::NotFound { known })
}

/// One entry of `monorepo.workspaces[]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    /// `name`.
    pub name: String,
    /// `path`, relative to the root (POSIX).
    pub path: String,
    /// The parsed entry, for the overrides.
    pub value: JsObject,
}

/// A workspace's place in the tree (`MonorepoRenderContext`).
#[derive(Debug, Clone, PartialEq)]
pub struct MonorepoContext {
    /// `monorepo.tool`.
    pub tool: Option<String>,
    /// The workspace's name.
    pub current_name: String,
    /// The workspace's path.
    pub current_path: String,
    /// The other workspaces: `(name, path, preset)`.
    pub siblings: Vec<(String, String, Option<String>)>,
    /// The root's `qualityGate`.
    pub root_quality_gate: Option<JsValue>,
}

fn field<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

fn string_of(value: Option<&JsValue>) -> Option<String> {
    match value? {
        JsValue::String(text) => text.to_rust(),
        _ => None,
    }
}

/// `config.monorepo.workspaceHarness ?? "minimal"`.
#[must_use]
pub fn workspace_harness(config: &JsValue) -> String {
    string_of(field(config, "monorepo").and_then(|m| field(m, "workspaceHarness")))
        .unwrap_or_else(|| "minimal".to_owned())
}

/// `enabledMonorepoWorkspaces(config)`: empty unless `monorepo.enabled` is true.
#[must_use]
pub fn enabled_workspaces(config: &JsValue) -> Vec<Workspace> {
    let Some(monorepo) = field(config, "monorepo") else {
        return Vec::new();
    };
    if !matches!(field(monorepo, "enabled"), Some(JsValue::Bool(true))) {
        return Vec::new();
    }
    let Some(JsValue::Array(items)) = field(monorepo, "workspaces") else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let JsValue::Object(value) = item else {
                return None;
            };
            Some(Workspace {
                name: string_of(value.get("name"))?,
                path: string_of(value.get("path"))?,
                value: value.clone(),
            })
        })
        .collect()
}

/// `buildMonorepoContext(config, current)`.
#[must_use]
pub fn build_monorepo_context(config: &JsValue, current: &Workspace) -> MonorepoContext {
    MonorepoContext {
        tool: string_of(field(config, "monorepo").and_then(|m| field(m, "tool"))),
        current_name: current.name.clone(),
        current_path: current.path.clone(),
        siblings: enabled_workspaces(config)
            .into_iter()
            .filter(|w| w.path != current.path)
            .map(|w| {
                let preset = string_of(w.value.get("preset"));
                (w.name, w.path, preset)
            })
            .collect(),
        root_quality_gate: field(config, "qualityGate").cloned(),
    }
}

/// `effectiveConfigForWorkspace(root, workspace)`: the root without `monorepo`, with the
/// workspace's `preset` and `qualityGate`, and `project.libraries`, `project.extraLibraries`
/// and `project.libraryMigrations` always the workspace's own (empty when absent).
#[must_use]
pub fn effective_config_for_workspace(root: &JsValue, workspace: &Workspace) -> JsValue {
    let JsValue::Object(source) = root else {
        return root.clone();
    };
    let mut merged = JsObject::new();
    for (key, value) in source.entries() {
        if !key.is("monorepo") {
            merged.insert(key.clone(), value.clone());
        }
    }
    for key in ["preset", "qualityGate"] {
        if let Some(value) = workspace.value.get(key)
            && !matches!(value, JsValue::Undefined)
        {
            merged.insert(key, value.clone());
        }
    }
    let mut project = match merged.get("project") {
        Some(JsValue::Object(project)) => project.clone(),
        _ => JsObject::new(),
    };
    for key in ["libraries", "extraLibraries", "libraryMigrations"] {
        let value = match workspace.value.get(key) {
            Some(value) if !matches!(value, JsValue::Undefined) => value.clone(),
            _ => JsValue::Array(Vec::new()),
        };
        project.insert(key, value);
    }
    merged.insert("project", JsValue::Object(project));
    JsValue::Object(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_json::parse;

    fn config(text: &str) -> JsValue {
        let Some(value) = parse(text) else {
            panic!("bad json")
        };
        value
    }

    const FULL: &str = r#"{"name":"m","preset":"custom","engines":["claude","codex"],
      "qualityGate":{"fast":"bun test"},"project":{"libraries":["zod"],"stack":["ts"]},
      "monorepo":{"enabled":true,"tool":"turbo","workspaceHarness":"full","workspaces":[
        {"name":"api","path":"apps/api","preset":"node","libraries":["hono"]},
        {"name":"web","path":"apps/web","qualityGate":{"fast":"vp test"}}]}}"#;

    fn json(value: &JsValue) -> String {
        let Some(text) = value.stringify(None) else {
            panic!("no json")
        };
        text
    }

    #[test]
    fn disabled_monorepo_has_no_workspaces() {
        let off =
            config(r#"{"monorepo":{"enabled":false,"workspaces":[{"name":"a","path":"a"}]}}"#);
        assert!(enabled_workspaces(&off).is_empty());
        assert!(enabled_workspaces(&config("{}")).is_empty());
    }

    #[test]
    fn the_workspace_filter_names_the_declared_workspaces_it_misses() {
        let root = config(FULL);
        assert_eq!(
            find_workspace(&root, "web").map(|w| w.path),
            Ok("apps/web".to_owned())
        );
        let missing = find_workspace(&root, "ghost").map(|w| w.path);
        assert_eq!(
            missing,
            Err(FilterError::NotFound {
                known: "api, web".to_owned()
            })
        );
        assert_eq!(
            missing.as_ref().err().map(FilterError::code),
            Some("workspace-not-found")
        );
        let off =
            config(r#"{"monorepo":{"enabled":false,"workspaces":[{"name":"a","path":"a"}]}}"#);
        let error = find_workspace(&off, "a").map(|w| w.path);
        assert_eq!(error, Err(FilterError::RequiresMonorepo));
        assert_eq!(
            error.as_ref().err().map(FilterError::code),
            Some("workspace-requires-monorepo")
        );
    }

    #[test]
    fn context_lists_the_siblings_with_their_preset() {
        let root = config(FULL);
        let workspaces = enabled_workspaces(&root);
        assert_eq!(workspaces.len(), 2);
        let context = build_monorepo_context(&root, &workspaces[1]);
        assert_eq!(context.tool.as_deref(), Some("turbo"));
        assert_eq!(context.current_path, "apps/web");
        assert_eq!(
            context.siblings,
            vec![(
                "api".to_owned(),
                "apps/api".to_owned(),
                Some("node".to_owned())
            )]
        );
        assert!(context.root_quality_gate.is_some());
        assert_eq!(workspace_harness(&root), "full");
        assert_eq!(workspace_harness(&config("{}")), "minimal");
    }

    #[test]
    fn effective_config_scopes_libraries_and_drops_monorepo() {
        let root = config(FULL);
        let workspaces = enabled_workspaces(&root);
        let api = effective_config_for_workspace(&root, &workspaces[0]);
        assert_eq!(
            json(&api),
            r#"{"name":"m","preset":"node","engines":["claude","codex"],"qualityGate":{"fast":"bun test"},"project":{"libraries":["hono"],"stack":["ts"],"extraLibraries":[],"libraryMigrations":[]}}"#
        );
        let web = effective_config_for_workspace(&root, &workspaces[1]);
        assert_eq!(
            json(&web),
            r#"{"name":"m","preset":"custom","engines":["claude","codex"],"qualityGate":{"fast":"vp test"},"project":{"libraries":[],"stack":["ts"],"extraLibraries":[],"libraryMigrations":[]}}"#
        );
    }
}
