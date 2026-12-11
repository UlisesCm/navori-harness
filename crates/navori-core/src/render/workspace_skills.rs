//! Which skills each monorepo workspace writes (spec 0043), the pure decision of
//! `engines/shared/workspace-skills.ts` (`decideWorkspaceSkills`, `workspaceSlugs`,
//! `planOmittedSkillRemoval`), the disk probes of `workspace-engine-decision.ts` and the
//! per-engine mode of `claude/` and `codex/workspace-decision.ts`.
//!
//! Pure on purpose: the plans, the rendered bytes and the root's state come in as values or
//! closures, so the same decision serves `render`, `sync` and `doctor`. Disk reads go through
//! [`RepoView`] (`lstat`, never following links); a removal is only *planned* here as a
//! [`PendingRemoval`] — the one deleter stays [`crate::commit`], and the authorship rules are those
//! of [`crate::render::removable`].

use std::cell::Cell;
use std::collections::BTreeSet;

use crate::js_json::JsValue;
use crate::render::collect::RepoView;
use crate::render::frontmatter::{
    format_frontmatter_field, get_frontmatter_field, parse_frontmatter_fields, split_frontmatter,
};
use crate::render::harness_plan::PlannedUnit;
use crate::render::interpolate::sanitize_project_value;
use crate::render::removable::{
    Authorship, KeepReason, Pristine, navori_authorship, navori_authorship_pristine,
};
use crate::render::retirements::PendingRemoval;

/// `WorkspaceHarness`: `monorepo.workspaceHarness` as the engines see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceHarness {
    /// Omit what the root already writes with the same bytes.
    Minimal,
    /// Every workspace writes everything.
    Full,
    /// The root also writes, on the workspaces' behalf, what they share.
    Root,
}

impl WorkspaceHarness {
    /// Parses the config string; anything unknown is `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "minimal" => Some(Self::Minimal),
            "full" => Some(Self::Full),
            "root" => Some(Self::Root),
            _ => None,
        }
    }

    /// `isTrimmedHarness`: `minimal` and `root` trim the workspace; only `full` writes it whole.
    #[must_use]
    pub const fn is_trimmed(self) -> bool {
        !matches!(self, Self::Full)
    }
}

/// `options.workspaceSkills` of the engines: what a workspace render leaves to the root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceSkillsOption {
    /// Ids of planned skills this workspace does not write.
    pub omitted: BTreeSet<String>,
    /// `render` (never `sync`) also removes the pristine copies of those skills.
    pub prune: bool,
}

/// An engine of the workspace-skill decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillEngine {
    /// `claude/workspace-decision.ts`: acts on the mode as is.
    Claude,
    /// `codex/workspace-decision.ts`: `minimal` behaves like `full`; only `root` trims it.
    Codex,
}

impl SkillEngine {
    /// `EngineSkillStrategy.effectiveMode`.
    #[must_use]
    pub const fn effective_mode(self, mode: WorkspaceHarness) -> WorkspaceHarness {
        match (self, mode) {
            (Self::Codex, WorkspaceHarness::Root) => WorkspaceHarness::Root,
            (Self::Codex, _) => WorkspaceHarness::Full,
            (Self::Claude, mode) => mode,
        }
    }

    /// `destOf`: repo-relative `SKILL.md` of a skill dir name under this engine.
    #[must_use]
    pub fn dest_of(self, name: &str) -> String {
        match self {
            Self::Claude => crate::render::harness_files::claude_skill_dest(name),
            Self::Codex => format!(".agents/skills/{name}/SKILL.md"),
        }
    }
}

/// `SkillKind`: where a planned skill comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillKind {
    /// The core roster.
    Core,
    /// The workflow set.
    Workflow,
    /// A preset's own skill.
    Preset,
    /// A library skill.
    Library,
}

/// `PlannedSkill`: a skill an engine plans for one repo, identified by `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedSkill {
    /// Directory name.
    pub id: String,
    /// Source asset path.
    pub asset_path: String,
    /// Managed-block id.
    pub managed_id: String,
}

/// `MonorepoWorkspace`, reduced to what slugs and the report need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsRef {
    /// `name`.
    pub name: String,
    /// `path`.
    pub path: String,
}

/// `HoistedSkill`: a skill the root writes on behalf of a workspace (spec 0043 R5).
#[derive(Debug, Clone, PartialEq)]
pub struct HoistedSkill<C> {
    /// Final directory name and marker id at the root: the original id or `slug-id`.
    pub id: String,
    /// The skill as the source workspace plans it.
    pub source: PlannedSkill,
    /// Effective config of the source workspace.
    pub config: C,
    /// Set only for `slug-id`: the workspace name, for the description prefix.
    pub workspace_name: Option<String>,
}

/// `SKILL_LISTING_CHAR_CAP` (`lib/assets/skill-meta.ts:145`): what Claude Code's skill listing
/// keeps of `description` plus `when_to_use`.
pub const SKILL_LISTING_CHAR_CAP: usize = 1536;

/// `hoistedPlannedSkill` plus what the root needs to render it: the skill as the root writes it
/// (`id` is both its directory and its managed id) and the config of the workspace it comes from.
#[derive(Debug, Clone)]
pub struct HoistUnit {
    /// Final directory name and marker id at the root.
    pub id: String,
    /// The source skill with `id` and `managed_id` set to [`HoistUnit::id`].
    pub unit: PlannedUnit,
    /// Effective config of the source workspace, which the bytes render under.
    pub config: JsValue,
    /// Set only for `slug-id`: the workspace name, for the description prefix.
    pub workspace_name: Option<String>,
}

/// `options.rootHoist` of the engines of the root target.
#[derive(Debug, Clone, Default)]
pub struct RootHoist {
    /// What the root writes on behalf of the workspaces.
    pub skills: Vec<HoistUnit>,
    /// Root dirs a previous hoist may have left, which the root prunes when pristine.
    pub prune_candidates: Vec<HoistUnit>,
}

/// `hoistTransform` (`workspace-skills.ts:326-349`): the asset-text rewrite that turns a
/// workspace's skill into the root's `slug-id` variant. `name` becomes the final name and
/// `description` gains the workspace as a prefix, trimmed so it stays inside the listing cap.
///
/// Lengths and cuts count UTF-16 units, like JS. A cut that would split a surrogate pair leaves a
/// lone surrogate in JS, which Node writes as U+FFFD: the port does not model it, so
/// [`HoistTransform::delegated`] turns true and the caller delegates before any write.
#[derive(Debug)]
pub struct HoistTransform {
    id: String,
    prefix: String,
    cut_pair: Cell<bool>,
}

impl HoistTransform {
    /// `hoistTransform(h)`; `None` for a skill hoisted under its original id, which needs no
    /// rewrite.
    #[must_use]
    pub fn new(id: &str, workspace_name: Option<&str>) -> Option<Self> {
        let name = workspace_name?;
        Some(Self {
            id: id.to_owned(),
            prefix: format!("[{}] ", sanitize_project_value(name)),
            cut_pair: Cell::new(false),
        })
    }

    /// Rewrites `text`; a text without frontmatter comes back as it is.
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        let split = split_frontmatter(text);
        if split.frontmatter.is_empty() {
            return text.to_owned();
        }
        let original = get_frontmatter_field(split.frontmatter, "description").unwrap_or_default();
        let when_to_use =
            get_frontmatter_field(split.frontmatter, "when_to_use").unwrap_or_default();
        let units = |s: &str| s.encode_utf16().count();
        let room = SKILL_LISTING_CHAR_CAP
            .saturating_sub(units(&when_to_use))
            .saturating_sub(units(&self.prefix));
        let description = if units(&original) > room {
            let kept: Vec<u16> = original
                .encode_utf16()
                .take(room.saturating_sub(1))
                .collect();
            if kept.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
                self.cut_pair.set(true);
            }
            format!("{}\u{2026}", String::from_utf16_lossy(&kept))
        } else {
            original
        };
        // `{ ...fields, name, description }`: own keys keep their place, new ones go last.
        let mut next: Vec<(String, String)> = parse_frontmatter_fields(split.frontmatter)
            .entries()
            .to_vec();
        for (key, value) in [
            ("name", self.id.clone()),
            ("description", format!("{}{description}", self.prefix)),
        ] {
            match next.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = value,
                None => next.push((key.to_owned(), value)),
            }
        }
        let rebuilt = next
            .iter()
            .map(|(key, value)| format_frontmatter_field(key, value))
            .collect::<Vec<_>>()
            .join("\n");
        format!("---\n{rebuilt}\n---\n{}", split.body)
    }

    /// True once an [`HoistTransform::apply`] cut a surrogate pair in two.
    #[must_use]
    pub fn delegated(&self) -> bool {
        self.cut_pair.get()
    }

    /// Runs `run` with the asset rewrite of the skill hoisted as `id` (`None` for one hoisted
    /// under its original id). `None` when the rewrite cut a surrogate pair, which the caller
    /// delegates.
    pub fn scoped<T>(
        id: &str,
        workspace_name: Option<&str>,
        run: impl FnOnce(Option<&dyn Fn(&str) -> String>) -> T,
    ) -> Option<T> {
        let transform = Self::new(id, workspace_name);
        let rewrite = |text: &str| {
            transform
                .as_ref()
                .map_or_else(|| text.to_owned(), |t| t.apply(text))
        };
        let out = run(transform
            .as_ref()
            .map(|_| &rewrite as &dyn Fn(&str) -> String));
        (!transform.as_ref().is_some_and(Self::delegated)).then_some(out)
    }
}

/// One hoist skipped because the root path belongs to someone else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    /// The workspace's name.
    pub workspace: String,
    /// The final name that was refused.
    pub id: String,
    /// `foreign`, `modified` or `newer`.
    pub reason: KeepReason,
}

/// `WorkspaceSkillDecision`.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceSkillDecision<C> {
    /// Workspace path → ids of planned skills that workspace does not write, in config order.
    pub omitted: Vec<(String, BTreeSet<String>)>,
    /// Skills the root adds. Only workspaces under `root` contribute.
    pub hoisted: Vec<HoistedSkill<C>>,
    /// Root dirs a previous hoist may have left; empty whenever a preset did not load.
    pub root_prune_candidates: Vec<HoistedSkill<C>>,
    /// Hoists skipped because the root path belongs to someone else.
    pub blocked: Vec<Blocked>,
}

impl<C> WorkspaceSkillDecision<C> {
    /// The omitted ids of a workspace path.
    #[must_use]
    pub fn omitted_of(&self, path: &str) -> Option<&BTreeSet<String>> {
        self.omitted.iter().find(|(p, _)| p == path).map(|(_, s)| s)
    }

    fn nothing() -> Self {
        Self {
            omitted: Vec::new(),
            hoisted: Vec::new(),
            root_prune_candidates: Vec::new(),
            blocked: Vec::new(),
        }
    }
}

/// `DecisionWorkspace`: one workspace as the decision sees it.
#[derive(Debug, Clone)]
pub struct DecisionWorkspace<C> {
    /// The workspace.
    pub ws: WsRef,
    /// Its effective config.
    pub config: C,
    /// Its planned skills.
    pub skills: Vec<PlannedSkill>,
    /// False when the declared preset failed to load.
    pub preset_loaded: bool,
}

/// The root's side of the decision.
#[derive(Debug, Clone)]
pub struct DecisionRoot<C> {
    /// The root's config.
    pub config: C,
    /// The root's planned skills.
    pub skills: Vec<PlannedSkill>,
    /// False when the root's preset failed to load.
    pub preset_loaded: bool,
}

/// What exists at a root skill path that is not in the root plan (`rootAuthorship`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootAuthorship {
    /// Nothing there (not even a dangling link).
    Absent,
    /// There, with this verdict.
    Present(Authorship),
}

/// `DecideWorkspaceSkillsInput`.
pub struct DecideInput<'a, C> {
    /// The mode the engine acts on.
    pub mode: WorkspaceHarness,
    /// The root.
    pub root: &'a DecisionRoot<C>,
    /// The enabled workspaces that exist on disk.
    pub workspaces: &'a [DecisionWorkspace<C>],
    /// Every workspace declared in `monorepo.workspaces[]`, in config order.
    pub all_workspaces: &'a [WsRef],
    /// True when this run writes the root first (`rootRendered === true`).
    pub root_rendered: bool,
    /// Kind of a planned skill.
    pub kind_of: &'a dyn Fn(&PlannedSkill) -> SkillKind,
    /// Fresh bytes of one skill under one config, for one engine.
    pub render: &'a dyn Fn(&PlannedSkill, &C) -> String,
    /// The root will hold a navori-owned skill dir with this final name.
    pub root_has: &'a dyn Fn(&str) -> bool,
    /// Authorship of an existing root skill dir not in the root plan.
    pub root_authorship: &'a dyn Fn(&str) -> RootAuthorship,
}

struct Contribution<'a, C> {
    w: &'a DecisionWorkspace<C>,
    skill: &'a PlannedSkill,
    bytes: String,
}

/// `decideWorkspaceSkills`: per workspace, which planned skills it must NOT write, and what the
/// root must write on its behalf. Rules and their order are the TS's (see its docblock):
/// `full` omits nothing; an unloaded preset (root or workspace) takes no part; `minimal` omits a
/// skill the root plans with the same id and identical fresh bytes that the root will hold;
/// `root` lets the root win core/workflow skills and hoists library/preset ones, as the original
/// id when every contribution agrees and the root does not plan it, else as `slug-id`.
#[must_use]
pub fn decide_workspace_skills<C: Clone>(input: &DecideInput<'_, C>) -> WorkspaceSkillDecision<C> {
    let mut decision = WorkspaceSkillDecision::nothing();
    if !input.root.preset_loaded {
        return decision;
    }
    let root_by_id = |id: &str| input.root.skills.iter().find(|s| s.id == id);
    let eligible: Vec<&DecisionWorkspace<C>> = input
        .workspaces
        .iter()
        .filter(|w| w.preset_loaded)
        .collect();
    let slugs = workspace_slugs(input.all_workspaces);
    let slug_of_path = |path: &str| {
        slugs
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    };

    // Library/preset skills to hoist, grouped by id, in first-seen order.
    let mut groups: Vec<(String, Vec<Contribution<'_, C>>)> = Vec::new();
    for w in &eligible {
        let mut ids = BTreeSet::new();
        for skill in &w.skills {
            let root_skill = root_by_id(&skill.id);
            let kind = (input.kind_of)(skill);
            match input.mode {
                WorkspaceHarness::Minimal => {
                    if let Some(root_skill) = root_skill
                        && (input.root_has)(&skill.id)
                        && (input.render)(skill, &w.config)
                            == (input.render)(root_skill, &input.root.config)
                    {
                        ids.insert(skill.id.clone());
                    }
                }
                WorkspaceHarness::Root => {
                    if matches!(kind, SkillKind::Core | SkillKind::Workflow) {
                        if (input.root_has)(&skill.id) {
                            ids.insert(skill.id.clone());
                        }
                        continue;
                    }
                    let bytes = (input.render)(skill, &w.config);
                    if let Some(root_skill) = root_skill
                        && bytes == (input.render)(root_skill, &input.root.config)
                    {
                        if (input.root_has)(&skill.id) {
                            ids.insert(skill.id.clone());
                        }
                        continue;
                    }
                    let contribution = Contribution { w, skill, bytes };
                    match groups.iter_mut().find(|(id, _)| *id == skill.id) {
                        Some((_, group)) => group.push(contribution),
                        None => groups.push((skill.id.clone(), vec![contribution])),
                    }
                }
                WorkspaceHarness::Full => {}
            }
        }
        decision.omitted.push((w.ws.path.clone(), ids));
    }

    let held = |name: &str| (input.root_has)(name) || input.root_rendered;
    let mut seen: Vec<String> = Vec::new();
    for (id, group) in &groups {
        let agree = group.iter().all(|c| c.bytes == group[0].bytes);
        let plain = agree && root_by_id(id).is_none();
        let final_name = |c: &Contribution<'_, C>| {
            if plain {
                id.clone()
            } else {
                format!("{}-{id}", slug_of_path(&c.w.ws.path))
            }
        };
        let contributors = if plain { &group[..1] } else { &group[..] };
        for c in contributors {
            let name = final_name(c);
            if let Some(reason) =
                root_name_verdict(&name, &input.root.skills, input.root_authorship)
            {
                decision.blocked.push(Blocked {
                    workspace: c.w.ws.name.clone(),
                    id: name,
                    reason,
                });
                continue;
            }
            if !seen.contains(&name) {
                seen.push(name.clone());
                decision.hoisted.push(hoisted_of(
                    name,
                    c.w,
                    c.skill,
                    (!plain).then(|| c.w.ws.name.clone()),
                ));
            }
        }
        // Every contributor omits its copy, but only once the root holds the name it was
        // hoisted under.
        for c in group {
            let name = final_name(c);
            if seen.contains(&name)
                && held(&name)
                && let Some((_, ids)) = decision.omitted.iter_mut().find(|(p, _)| *p == c.w.ws.path)
            {
                ids.insert(c.skill.id.clone());
            }
        }
    }

    decision.root_prune_candidates =
        prune_candidates(&eligible, input, &slug_of_path, &seen, &decision.blocked);
    decision
}

fn hoisted_of<C: Clone>(
    id: String,
    w: &DecisionWorkspace<C>,
    skill: &PlannedSkill,
    workspace_name: Option<String>,
) -> HoistedSkill<C> {
    HoistedSkill {
        id,
        source: skill.clone(),
        config: w.config.clone(),
        workspace_name,
    }
}

/// `rootNameVerdict`: `None` when a root dir name can take a hoisted skill (absent or navori's
/// own); otherwise why it cannot.
fn root_name_verdict(
    final_name: &str,
    root_skills: &[PlannedSkill],
    root_authorship: &dyn Fn(&str) -> RootAuthorship,
) -> Option<KeepReason> {
    // A skill the root itself plans under that name is the root's, whatever its bytes.
    if root_skills.iter().any(|s| s.id == final_name) {
        return Some(KeepReason::Foreign);
    }
    match root_authorship(final_name) {
        RootAuthorship::Absent => None,
        RootAuthorship::Present(authorship) => KeepReason::of_authorship(authorship),
    }
}

/// `pruneCandidates`: every name a library/preset skill of an eligible workspace could be hoisted
/// under (its id and `slug-id`), minus what this run hoists, what the root plans and what is
/// blocked. Computed from the CURRENT config only.
fn prune_candidates<C: Clone>(
    eligible: &[&DecisionWorkspace<C>],
    input: &DecideInput<'_, C>,
    slug_of_path: &dyn Fn(&str) -> String,
    wanted: &[String],
    blocked: &[Blocked],
) -> Vec<HoistedSkill<C>> {
    let mut out: Vec<HoistedSkill<C>> = Vec::new();
    for w in eligible {
        for skill in &w.skills {
            if matches!(
                (input.kind_of)(skill),
                SkillKind::Core | SkillKind::Workflow
            ) {
                continue;
            }
            let names = [
                (skill.id.clone(), None),
                (
                    format!("{}-{}", slug_of_path(&w.ws.path), skill.id),
                    Some(w.ws.name.clone()),
                ),
            ];
            for (name, workspace_name) in names {
                if input.root.skills.iter().any(|s| s.id == name)
                    || wanted.contains(&name)
                    || blocked.iter().any(|b| b.id == name)
                {
                    continue;
                }
                if !out.iter().any(|h| h.id == name) {
                    out.push(hoisted_of(name, w, skill, workspace_name));
                }
            }
        }
    }
    out
}

/// `slugOf`: lowercase, every run outside `[a-z0-9]` becomes one `-`, trimmed of `-`.
fn slug_of(text: &str) -> String {
    let mut out = String::new();
    let mut pending = false;
    for ch in text.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if pending && !out.is_empty() {
                out.push('-');
            }
            pending = false;
            out.push(ch);
        } else {
            pending = true;
        }
    }
    out
}

/// `workspaceSlugs`: the slug each workspace is hoisted under, keyed by workspace path (in the
/// order of `all`). From the name; when two give the same slug both fall back to the slug of their
/// `path`; if even those collide, a numeric suffix in `workspaces[]` order.
#[must_use]
pub fn workspace_slugs(all: &[WsRef]) -> Vec<(String, String)> {
    let count = |slugs: &[String], slug: &str| slugs.iter().filter(|s| *s == slug).count();
    let by_name: Vec<String> = all
        .iter()
        .map(|w| {
            let name = slug_of(&w.name);
            if !name.is_empty() {
                return name;
            }
            let path = slug_of(&w.path);
            if path.is_empty() {
                "workspace".to_owned()
            } else {
                path
            }
        })
        .collect();
    let picked: Vec<String> = all
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if count(&by_name, &by_name[i]) > 1 {
                let path = slug_of(&w.path);
                if path.is_empty() {
                    by_name[i].clone()
                } else {
                    path
                }
            } else {
                by_name[i].clone()
            }
        })
        .collect();
    let mut used: Vec<(String, usize)> = Vec::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for (i, w) in all.iter().enumerate() {
        let slug = &picked[i];
        let slug = if count(&picked, slug) <= 1 {
            slug.clone()
        } else {
            let n = match used.iter_mut().find(|(s, _)| s == slug) {
                Some((_, n)) => {
                    *n += 1;
                    *n
                }
                None => {
                    used.push((slug.clone(), 1));
                    1
                }
            };
            format!("{slug}-{n}")
        };
        // A later workspace with the same path would overwrite in the TS Map.
        match out.iter_mut().find(|(p, _)| *p == w.path) {
            Some(entry) => entry.1 = slug,
            None => out.push((w.path.clone(), slug)),
        }
    }
    out
}

/// `workspaceSlug`: the slug of one workspace among `all`.
#[must_use]
pub fn workspace_slug(ws: &WsRef, all: &[WsRef]) -> String {
    workspace_slugs(all)
        .into_iter()
        .find(|(p, _)| *p == ws.path)
        .map_or_else(|| slug_of(&ws.name), |(_, s)| s)
}

/// The disk half of `rootHas`: the root will hold `name` when this run writes the root and plans
/// it, or when a path of that name is on disk that is not someone else's (authorship without a
/// hash check is not `foreign`).
#[must_use]
pub fn disk_root_has(
    view: &dyn RepoView,
    engine: SkillEngine,
    root_rendered: bool,
    root_plan_ids: &[String],
    name: &str,
) -> bool {
    (root_rendered && root_plan_ids.iter().any(|id| id == name))
        || navori_authorship(view, &engine.dest_of(name), None, false) != Authorship::Foreign
}

/// `rootAuthorship` over the disk: `lstat` first (a dangling link is present), then the verdict
/// with the hash verified.
#[must_use]
pub fn disk_root_authorship(
    view: &dyn RepoView,
    engine: SkillEngine,
    name: &str,
) -> RootAuthorship {
    let rel = engine.dest_of(name);
    if !view.lexists(&rel) {
        return RootAuthorship::Absent;
    }
    RootAuthorship::Present(navori_authorship(view, &rel, None, true))
}

/// `OmittedSkillRemoval`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OmittedSkillRemoval {
    /// Copies to delete (`removed-trimmed`); the directory when `SKILL.md` is all it holds.
    pub removals: Vec<PendingRemoval>,
    /// Copies left in place, with the repo-relative path and the reason.
    pub kept: Vec<(String, KeepReason)>,
}

/// `planOmittedSkillRemoval`: the removal of a workspace's copy of a skill it no longer writes,
/// in both shapes (`<dir>/<id>.md` legacy flat, then `<dir>/<id>/SKILL.md`). One authorship
/// criterion for every engine: the copy goes only if navori wrote it, no newer navori did, no block
/// was edited by hand and nothing the user wrote sits outside the blocks, judged against
/// `expected` after `normalize`. Anything else is kept with its reason. When the skill dir holds
/// more than `SKILL.md`, only that file goes.
#[must_use]
pub fn plan_omitted_skill_removal(
    view: &dyn RepoView,
    skills_dir: &str,
    skill: &PlannedSkill,
    expected: &str,
    normalize: Option<&dyn Fn(&str) -> String>,
) -> OmittedSkillRemoval {
    let mut result = OmittedSkillRemoval::default();
    let dir = format!("{skills_dir}/{}", skill.id);
    let file = format!("{dir}/SKILL.md");
    for rel in [format!("{skills_dir}/{}.md", skill.id), file.clone()] {
        if !view.lexists(&rel) {
            continue;
        }
        let verdict = omitted_copy_verdict(view, &rel, &skill.managed_id, expected, normalize);
        if let Some(reason) = KeepReason::of_authorship(verdict) {
            result.kept.push((rel, reason));
        } else if rel == file && only_skill_file(view, &dir) {
            result.removals.push(PendingRemoval {
                rel_path: dir.clone(),
                recursive: true,
            });
        } else {
            result.removals.push(PendingRemoval {
                rel_path: rel,
                recursive: false,
            });
        }
    }
    result
}

fn omitted_copy_verdict(
    view: &dyn RepoView,
    rel: &str,
    managed_id: &str,
    expected: &str,
    normalize: Option<&dyn Fn(&str) -> String>,
) -> Authorship {
    let pristine = Pristine {
        expected,
        normalize,
    };
    let as_block = navori_authorship_pristine(view, rel, Some(managed_id), true, Some(&pristine));
    if as_block != Authorship::Ours {
        return as_block;
    }
    // The id-scoped read only hashes the skill's own block; a plugin sub-block edited by hand is
    // a user's change too, so every block must verify.
    navori_authorship(view, rel, None, true)
}

fn only_skill_file(view: &dyn RepoView, dir: &str) -> bool {
    if !view.exists(dir) {
        return false;
    }
    view.list_dir(dir)
        .is_some_and(|children| children == ["SKILL.md"])
}

#[cfg(test)]
#[path = "workspace_skills_tests.rs"]
mod tests;
