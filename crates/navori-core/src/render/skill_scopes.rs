//! `engineSkillScopes(config, cwd)` (`commands/doctor.ts`): which skills each engine writes at the
//! root and at every workspace, once the workspaces' omissions and the root's hoists are decided.
//! Read-only: it reuses the decision `render` takes ([`decide_engine_skills`]) and writes nothing.

use std::path::Path;

use crate::config::Config;
use crate::js_json::JsValue;
use crate::render::collect::DiskView;
use crate::render::command::{
    EngineDecision, RenderError, decide_engine_skills, planned_skill_ids, workspace_target,
};
use crate::render::monorepo::{enabled_workspaces, workspace_harness};
use crate::render::trimmed::is_trimmed_harness;
use crate::render::workspace_skills::SkillEngine;

/// What one engine writes at one location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillScope {
    /// The skill ids: the planned ones minus what the root holds for a workspace, plus the
    /// skills the root hoists.
    pub ids: Vec<String>,
    /// The location is a workspace whose mode drops agents, hooks and plugin extensions (Claude:
    /// `minimal` and `root`; Codex: `root`).
    pub trimmed: bool,
}

/// The decisions of the engines a repo configures.
pub struct SkillScopes<'a> {
    config: &'a Config,
    repo_root: &'a Path,
    claude: Option<EngineDecision>,
    codex: Option<EngineDecision>,
}

impl<'a> SkillScopes<'a> {
    /// `engineSkillScopes(config, cwd)`: one decision per configured engine, with the root
    /// rendered.
    ///
    /// # Errors
    /// [`RenderError::Delegate`] where a plan or a skill's bytes cannot be produced.
    pub fn new(config: &'a Config, repo_root: &'a Path) -> Result<Self, RenderError> {
        let all = enabled_workspaces(&config.data);
        let existing: Vec<_> = all
            .iter()
            .filter(|ws| repo_root.join(&ws.path).exists())
            .cloned()
            .map(|ws| workspace_target(config, repo_root, ws))
            .collect();
        let has = |engine: &str| match &config.data {
            JsValue::Object(object) => matches!(object.get("engines"), Some(JsValue::Array(items))
                if items.iter().any(|e| matches!(e, JsValue::String(s) if s.to_rust().as_deref() == Some(engine)))),
            _ => false,
        };
        let decide = |engine: SkillEngine, name: &str| {
            if existing.is_empty() || !has(name) {
                return Ok(None);
            }
            decide_engine_skills(
                engine,
                &DiskView(repo_root),
                config,
                repo_root,
                &existing,
                &all,
                true,
            )
            .map(Some)
        };
        Ok(Self {
            config,
            repo_root,
            claude: decide(SkillEngine::Claude, "claude")?,
            codex: decide(SkillEngine::Codex, "codex")?,
        })
    }

    /// `skillScope(engine, loc)` for the location `loc_path` (`"."` for the root) whose effective
    /// config is `loc_config`.
    ///
    /// # Errors
    /// [`RenderError::Delegate`] where the location's skills cannot be planned.
    pub fn scope(
        &self,
        engine: SkillEngine,
        loc_path: &str,
        loc_config: &JsValue,
    ) -> Result<SkillScope, RenderError> {
        let decision = match engine {
            SkillEngine::Claude => self.claude.as_ref(),
            SkillEngine::Codex => self.codex.as_ref(),
        };
        let workspace = loc_path != ".";
        let trimmed = workspace
            && match engine {
                SkillEngine::Claude => is_trimmed_harness(&self.config.data),
                SkillEngine::Codex => workspace_harness(&self.config.data) == "root",
            };
        let omitted = match decision {
            Some(decision) if trimmed => decision.omitted_of(loc_path),
            _ => Default::default(),
        };
        let mut ids: Vec<String> = planned_skill_ids(engine, loc_config, self.repo_root)?
            .into_iter()
            .filter(|id| !omitted.contains(id))
            .collect();
        if let (false, Some(decision)) = (workspace, decision) {
            ids.extend(decision.root_hoist.skills.iter().map(|h| h.id.clone()));
        }
        Ok(SkillScope { ids, trimmed })
    }
}
