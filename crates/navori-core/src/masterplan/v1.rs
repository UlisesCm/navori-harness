//! The v1 master plan, read only to migrate it (spec 0063): the `_master/index.json` registry of
//! stages and the `parts.json` / `state.json` of one stage, and the `PLAN.md` they turn into.
//!
//! This is a tolerant reader (D4), not the pin's zod schemas: it checks only what the migration
//! uses, so a document the pin accepts gives the same output and one it rejects over a field the
//! migration never reads can still be rescued. Its disk invariants (a folder with no entry, an
//! entry with no folder) are warnings, not errors: the point of `migrate` is to get out of a
//! half-broken v1. Anything that makes the choice of stage ambiguous (unknown version, two
//! active stages) still fails.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::git::{self, LOCAL};
use super::plan::{canonical_slice_id, is_sha};
use super::state::marks_of;
use super::{PlanStateError, Result, err};
use crate::posix;

/// One entry of `_master/index.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    /// Stage number.
    pub number: u64,
    /// Kebab-case slug.
    pub slug: String,
    /// `NN-slug`.
    pub dir: String,
    /// `activa`, `cerrada`, `convertida` or `abandonada`.
    pub state: String,
    /// `workflow: "deliveries"`.
    pub deliveries: bool,
}

/// The registry, with what the disk says about it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Index {
    /// Stages in registration order.
    pub stages: Vec<Stage>,
    /// Disk invariants that do not hold (D4): reported, not fatal.
    pub warnings: Vec<String>,
}

impl Index {
    /// `activeStage(index)`.
    #[must_use]
    pub fn active(&self) -> Option<&Stage> {
        self.stages.iter().find(|s| s.state == "activa")
    }
}

/// `<specsDir>/_master`, absolute.
#[must_use]
pub fn master_dir(cwd: &Path, specs_dir: &str) -> PathBuf {
    PathBuf::from(posix::resolve(&cwd.to_string_lossy(), specs_dir)).join("_master")
}

fn index_error(path: &Path, message: &str) -> PlanStateError {
    PlanStateError(format!("{}: {message}", path.display()))
}

fn is_kebab(slug: &str) -> bool {
    !slug.is_empty()
        && slug.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn positive_int(value: &Value) -> Option<u64> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && (1.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as u64)
}

fn parse_stage(path: &Path, at: usize, raw: &Value) -> Result<Stage> {
    let here = |field: &str, why: &str| index_error(path, &format!("stages[{at}].{field}: {why}"));
    let Value::Object(entry) = raw else {
        return Err(index_error(path, &format!("stages[{at}] no es un objeto")));
    };
    let number = entry
        .get("number")
        .and_then(positive_int)
        .ok_or_else(|| here("number", "debe ser un entero positivo"))?;
    let slug = entry
        .get("slug")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 40 && is_kebab(s))
        .ok_or_else(|| here("slug", "debe ser kebab-case de hasta 40 caracteres"))?
        .to_owned();
    let dir = entry
        .get("dir")
        .and_then(Value::as_str)
        .ok_or_else(|| here("dir", "debe ser texto"))?
        .to_owned();
    let expected = format!("{number:02}-{slug}");
    if dir != expected {
        return Err(here(
            "dir",
            &format!("debe ser \"{expected}\" (es \"{dir}\")"),
        ));
    }
    let state = entry
        .get("state")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "activa" | "cerrada" | "convertida" | "abandonada"))
        .ok_or_else(|| here("state", "debe ser activa, cerrada, convertida o abandonada"))?
        .to_owned();
    let deliveries = match entry.get("workflow") {
        None | Some(Value::Null) => false,
        Some(Value::String(w)) if w == "deliveries" => true,
        Some(_) => return Err(here("workflow", "solo se admite \"deliveries\"")),
    };
    Ok(Stage {
        number,
        slug,
        dir,
        state,
        deliveries,
    })
}

/// `readMasterIndex(cwd, specsDir)`: `None` when `index.json` does not exist.
///
/// # Errors
/// [`PlanStateError`] when the file cannot be read, is not JSON, has an unknown `version`, an
/// entry the migration cannot use, or more than one `activa` stage.
pub fn read_index(cwd: &Path, specs_dir: &str) -> Result<Option<Index>> {
    let dir = master_dir(cwd, specs_dir);
    let path = dir.join("index.json");
    if !path.exists() {
        return Ok(None);
    }
    let text =
        std::fs::read(&path).map_err(|e| index_error(&path, &format!("no se puede leer: {e}")))?;
    let raw: Value = serde_json::from_slice(&text)
        .map_err(|e| index_error(&path, &format!("JSON inválido: {e}")))?;
    let Value::Object(root) = &raw else {
        return Err(index_error(&path, "no es un objeto"));
    };
    match root.get("version").and_then(Value::as_f64) {
        Some(v) if v == 1.0 || v == 2.0 => {}
        _ => {
            return Err(index_error(
                &path,
                "versión no soportada: esta navori lee la 1 o la 2",
            ));
        }
    }
    let mut stages = Vec::new();
    match root.get("stages") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for (at, item) in items.iter().enumerate() {
                stages.push(parse_stage(&path, at, item)?);
            }
        }
        Some(_) => return Err(index_error(&path, "stages debe ser una lista")),
    }
    let active: Vec<&str> = stages
        .iter()
        .filter(|s| s.state == "activa")
        .map(|s| s.dir.as_str())
        .collect();
    if active.len() > 1 {
        return Err(index_error(
            &path,
            &format!(
                "solo una etapa puede estar activa; hay {}: {}",
                active.len(),
                active.join(", ")
            ),
        ));
    }
    let mut warnings = Vec::new();
    let on_disk: Vec<String> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(std::result::Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| {
                    let b = n.as_bytes();
                    b.len() >= 3 && b[0].is_ascii_digit() && b[1].is_ascii_digit() && b[2] == b'-'
                })
                .collect()
        })
        .unwrap_or_default();
    let mut orphans: Vec<&String> = on_disk
        .iter()
        .filter(|n| !stages.iter().any(|s| &s.dir == *n))
        .collect();
    orphans.sort();
    for name in orphans {
        warnings.push(format!("{name}/ no tiene entrada en index.json"));
    }
    for stage in &stages {
        if stage.state != "activa" && !dir.join(&stage.dir).exists() {
            warnings.push(format!(
                "la entrada {} de index.json no tiene carpeta en disco",
                stage.dir
            ));
        }
    }
    Ok(Some(Index { stages, warnings }))
}

/// Whether the repo has an active v1 stage: `init` refuses to resume it and the commands without
/// a `PLAN.md` point to `migrate`. A missing registry is no stage.
///
/// # Errors
/// As [`read_index`]: an unreadable registry is not "no stage" (D5).
pub fn has_active_stage(cwd: &Path, specs_dir: &str) -> Result<bool> {
    Ok(read_index(cwd, specs_dir)?.is_some_and(|index| index.active().is_some()))
}

/// A delivery of a `deliveries` stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// `E<n>`.
    pub id: String,
    /// What the user can do when it lands.
    pub outcome: String,
    /// `git.branch`.
    pub branch: String,
    /// `git.integrationTarget`.
    pub target: String,
    /// The spec of its first part that names one, and how many did.
    pub specs: Vec<String>,
}

/// A part of a legacy stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// `P<n>`.
    pub id: String,
    /// `objective`.
    pub objective: String,
    /// `spec`, `""` when none.
    pub spec: String,
    /// `pendiente` when absent.
    pub state: String,
    /// `commit` of the first `run` evidence, `""` when none.
    pub commit: String,
}

/// What a stage holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// `workflow: "deliveries"`: deliveries and the ones the user accepted.
    Deliveries {
        /// In `parts.json` order.
        deliveries: Vec<Delivery>,
        /// `deliveryId` of each `accepted` decision, in `state.json` order.
        accepted: Vec<String>,
    },
    /// The legacy flow.
    Legacy {
        /// In `parts.json` order.
        parts: Vec<Part>,
    },
}

fn read_json(stage_path: &Path, file: &str) -> Result<Value> {
    let path = stage_path.join(file);
    let bytes =
        std::fs::read(&path).map_err(|e| PlanStateError(format!("{}: {e}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| PlanStateError(format!("{}: JSON inválido: {e}", path.display())))
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn list<'a>(value: &'a Value, key: &str, file: &str) -> Result<&'a Vec<Value>> {
    match value.get(key) {
        Some(Value::Array(items)) => Ok(items),
        _ => err(format!("{file}: {key} debe ser una lista")),
    }
}

/// `parts.json` (and, for deliveries, `state.json`) of the stage at `stage_path`.
///
/// # Errors
/// [`PlanStateError`] naming the file when it is missing, is not JSON or lacks a field the
/// migration uses.
pub fn read_content(stage_path: &Path, deliveries: bool) -> Result<Content> {
    let doc = read_json(stage_path, "parts.json")?;
    if !deliveries {
        let mut parts = Vec::new();
        for (at, p) in list(&doc, "parts", "parts.json")?.iter().enumerate() {
            let field = |name: &str| format!("parts.json: parts[{at}].{name} debe ser texto");
            let id = text(p.get("id")).ok_or_else(|| PlanStateError(field("id")))?;
            let objective =
                text(p.get("objective")).ok_or_else(|| PlanStateError(field("objective")))?;
            let evidence_commit = p
                .get("acceptance")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|a| a.get("evidence"))
                .find(|e| e.get("kind").and_then(Value::as_str) == Some("run"))
                .map(|e| {
                    e.get("commit")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned()
                });
            parts.push(Part {
                id: id.to_owned(),
                objective: objective.to_owned(),
                spec: p
                    .get("spec")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                state: p
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("pendiente")
                    .to_owned(),
                commit: evidence_commit.unwrap_or_default(),
            });
        }
        return Ok(Content::Legacy { parts });
    }
    let parts: Vec<(String, Option<String>)> = list(&doc, "parts", "parts.json")?
        .iter()
        .map(|p| {
            (
                text(p.get("deliveryId")).unwrap_or("").to_owned(),
                text(p.get("spec")).map(str::to_owned),
            )
        })
        .collect();
    let mut found = Vec::new();
    for (at, d) in list(&doc, "deliveries", "parts.json")?.iter().enumerate() {
        let field = |name: &str| {
            PlanStateError(format!(
                "parts.json: deliveries[{at}].{name} debe ser texto"
            ))
        };
        let id = text(d.get("id")).ok_or_else(|| field("id"))?;
        let git = d.get("git");
        found.push(Delivery {
            id: id.to_owned(),
            outcome: text(d.get("outcome"))
                .ok_or_else(|| field("outcome"))?
                .to_owned(),
            branch: text(git.and_then(|g| g.get("branch")))
                .ok_or_else(|| field("git.branch"))?
                .to_owned(),
            target: text(git.and_then(|g| g.get("integrationTarget")))
                .ok_or_else(|| field("git.integrationTarget"))?
                .to_owned(),
            specs: parts
                .iter()
                .filter(|(delivery, _)| delivery == id)
                .filter_map(|(_, spec)| spec.clone())
                .collect(),
        });
    }
    if found.is_empty() {
        return err("parts.json: deliveries no puede estar vacío");
    }
    let mut accepted = Vec::new();
    if stage_path.join("state.json").exists() {
        let state = read_json(stage_path, "state.json")?;
        for d in state
            .get("decisions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if d.get("decision").and_then(Value::as_str) == Some("accepted")
                && let Some(id) = text(d.get("deliveryId"))
            {
                accepted.push(id.to_owned());
            }
        }
    }
    Ok(Content::Deliveries {
        deliveries: found,
        accepted,
    })
}

// ---------------------------------------------------------------------------------------------
// The migration itself.

/// One row of the future slice table.
#[derive(Debug, Clone)]
struct Row {
    /// `E<n>`, `P<n>` or the extra branch.
    source: String,
    outcome: String,
    spec: String,
    num: Option<u64>,
    /// Where `num` came from; empty when it is the next free number.
    origin: String,
    /// Branch that must be renamed to carry the new number.
    rename: Option<String>,
}

/// `/^slice\/s0*([1-9]\d*)-/i`: the number and the length of the matched prefix.
fn branch_num(name: &str) -> Option<(u64, usize)> {
    let bytes = name.as_bytes();
    if bytes.len() < 8 || !bytes[..7].eq_ignore_ascii_case(b"slice/s") {
        return None;
    }
    let mut at = 7;
    while bytes.get(at) == Some(&b'0') {
        at += 1;
    }
    let start = at;
    if !matches!(bytes.get(at), Some(b'1'..=b'9')) {
        return None;
    }
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    if bytes.get(at) != Some(&b'-') {
        return None;
    }
    name[start..at].parse().ok().map(|n| (n, at + 1))
}

/// `/^slice\/s0+-/i`.
fn is_branch_zero(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 8 && bytes[..7].eq_ignore_ascii_case(b"slice/s") && {
        let zeros = bytes[7..].iter().take_while(|b| **b == b'0').count();
        zeros > 0 && bytes.get(7 + zeros) == Some(&b'-')
    }
}

/// `text.replace(/\s*\n\s*/g, " ").replaceAll("|", "/")`.
fn cell(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in text.chars() {
        if crate::integrity::is_js_whitespace(c) {
            run.push(c);
            continue;
        }
        out.push_str(&flush(&mut run));
        out.push(c);
    }
    out.push_str(&flush(&mut run));
    out.replace('|', "/")
}

fn flush(run: &mut String) -> String {
    let taken = std::mem::take(run);
    if taken.contains('\n') {
        " ".to_owned()
    } else {
        taken
    }
}

/// Unmerged remote `slice/sNN-` branches that no delivery owns: other deliveries (B3).
fn extra_branches(
    cwd: &Path,
    target: &str,
    owned: &[&str],
    warnings: &mut Vec<String>,
) -> Result<Vec<Row>> {
    let Some(list) = git::git(
        cwd,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/remotes/origin/slice",
        ],
    ) else {
        return Ok(Vec::new());
    };
    let base = format!("refs/remotes/origin/{target}");
    let has_target = git::valid_branch_name(cwd, target)
        && git::git(
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{base}^{{commit}}"),
            ],
        )
        .is_some();
    if !has_target {
        warnings.push(format!(
            "sin origin/{target}: no busco ramas slice/ sin integrar"
        ));
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    for line in list.split('\n') {
        let name = line.strip_prefix("origin/").unwrap_or(line);
        let Some((n, _)) = branch_num(name) else {
            continue;
        };
        if owned.contains(&name) {
            continue;
        }
        let tip = format!("refs/remotes/origin/{name}");
        let ancestor = git::run(
            cwd,
            &["merge-base", "--is-ancestor", &tip, &base],
            LOCAL,
            None,
        );
        if ancestor.timed_out {
            return err(format!(
                "git tardó demasiado al comparar {name} con {target}"
            ));
        }
        if ancestor.ok {
            continue;
        }
        // Work already marked with its own number is that slice in progress, not another delivery.
        let own = canonical_slice_id(&format!("S{n}"));
        let log = git::git(
            cwd,
            &[
                "log",
                "--format=%B%x1e",
                "--end-of-options",
                &format!("{base}..{tip}"),
            ],
        )
        .unwrap_or_default();
        if log
            .split('\u{1e}')
            .any(|message| marks_of(message.trim_start()).contains(&own))
        {
            continue;
        }
        rows.push(Row {
            source: name.to_owned(),
            outcome: format!("Actor → resultado de {name}"),
            spec: String::new(),
            num: None,
            origin: String::new(),
            rename: Some(name.to_owned()),
        });
    }
    Ok(rows)
}

/// What `migrate` proposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    /// The `PLAN.md` text.
    pub text: String,
    /// `<source> → S<n> (<origin>)`, one per row.
    pub mapping: Vec<String>,
    /// `Aceptaciones de la v1` block (with its leading newline), `""` when none.
    pub tail: String,
    /// Lines for stderr, without the `aviso: ` prefix.
    pub warnings: Vec<String>,
}

/// What [`migrate`] needs from the repo.
#[derive(Debug, Clone, Copy)]
pub struct MigrateInput<'a> {
    /// The repo root.
    pub cwd: &'a Path,
    /// `sdd.specsDir`.
    pub specs_dir: &'a str,
    /// `config.branchBase`.
    pub branch_base: &'a str,
    /// `--stage`.
    pub stage: Option<u64>,
    /// The language template of `PLAN.md`, with its `{{slug}}` and `{{target}}`.
    pub template: &'a str,
}

/// `runPlanMigrate` up to the preview: reads the stage and builds the plan.
///
/// # Errors
/// [`PlanStateError`] with the message the command reports as `[navori] …`.
pub fn migrate(input: &MigrateInput<'_>) -> Result<Migration> {
    let MigrateInput {
        cwd,
        specs_dir,
        branch_base,
        stage,
        template,
    } = *input;
    let mut warnings: Vec<String> = Vec::new();
    let mut target = branch_base.to_owned();
    let mut suggestions: Vec<String> = Vec::new();
    let mut rows: Vec<Row> = Vec::new();

    let index = read_index(cwd, specs_dir)
        .map_err(|e| PlanStateError(format!("no pude leer la etapa v1: {e}")))?;
    let stages = index.as_ref().map_or(&[][..], |i| i.stages.as_slice());
    let found = match stage {
        Some(n) => stages.iter().find(|s| s.number == n),
        None => stages.iter().find(|s| s.state == "activa"),
    };
    let Some(found) = found else {
        return err("no hay etapa v1 activa que migrar (usa --stage <n>)");
    };
    if found.state == "cerrada" {
        return err(format!("{} está cerrada: no se migra", found.dir));
    }
    warnings.extend(index.iter().flat_map(|i| i.warnings.clone()));
    let slug = found.slug.clone();
    let stage_path = master_dir(cwd, specs_dir).join(&found.dir);
    let content = read_content(&stage_path, found.deliveries)
        .map_err(|e| PlanStateError(format!("no pude leer la etapa v1: {e}")))?;
    match content {
        Content::Deliveries {
            deliveries,
            accepted,
        } => {
            if let Some(first) = deliveries.first() {
                target.clone_from(&first.target);
            }
            for d in &deliveries {
                if d.specs.len() > 1 {
                    warnings.push(format!("{}: {} specs; uso la primera", d.id, d.specs.len()));
                }
                let n = branch_num(&d.branch).map(|(n, _)| n);
                if is_branch_zero(&d.branch) {
                    warnings.push(format!(
                        "{}: {} sería S0, que no existe; toma el siguiente libre",
                        d.id, d.branch
                    ));
                }
                rows.push(Row {
                    source: d.id.clone(),
                    outcome: d.outcome.clone(),
                    spec: d.specs.first().cloned().unwrap_or_default(),
                    num: n,
                    origin: n.map_or_else(String::new, |_| format!("rama {}", d.branch)),
                    rename: None,
                });
            }
            let owned: Vec<&str> = deliveries.iter().map(|d| d.branch.as_str()).collect();
            rows.extend(extra_branches(cwd, &target, &owned, &mut warnings)?);
            for id in accepted {
                if let Some(row) = rows.iter().find(|r| r.source == id) {
                    suggestions.push(row.source.clone());
                }
            }
        }
        Content::Legacy { parts } => {
            for p in &parts {
                if p.state == "descartada" || p.state == "diferida" {
                    warnings.push(format!("{}: {}, no se migra", p.id, p.state));
                    continue;
                }
                let sha = p.commit.as_str();
                if !sha.is_empty() && !is_sha(sha) {
                    warnings.push(format!(
                        "{}: el commit \"{sha}\" no es un SHA; lo ignoro",
                        p.id
                    ));
                }
                let message = if is_sha(sha) {
                    git::git(cwd, &["log", "-1", "--format=%B", "--end-of-options", sha])
                } else {
                    None
                };
                let marks = marks_of(message.as_deref().unwrap_or(""));
                let short: String = sha.chars().take(7).collect();
                if marks.len() > 1 {
                    warnings.push(format!(
                        "{}: el commit {short} trae varias marcas ({}); uso {}",
                        p.id,
                        marks.join(", "),
                        marks[0]
                    ));
                }
                let n = marks
                    .first()
                    .and_then(|m| m[1..].parse::<u64>().ok())
                    .filter(|n| *n > 0);
                rows.push(Row {
                    source: p.id.clone(),
                    outcome: p.objective.clone(),
                    spec: p.spec.clone(),
                    num: n,
                    origin: n.map_or_else(String::new, |_| format!("marca del commit {short}")),
                    rename: None,
                });
            }
        }
    }
    if rows.is_empty() {
        return err("la etapa no tiene entregas ni partes que migrar");
    }

    let mut used: Vec<u64> = Vec::new();
    for (at, r) in rows.iter().enumerate() {
        let Some(n) = r.num else { continue };
        if used.contains(&n) {
            let twin = rows
                .iter()
                .enumerate()
                .find(|(i, o)| *i != at && o.num == Some(n))
                .map_or("", |(_, o)| o.source.as_str());
            return err(format!(
                "S{n} duplicado: {twin} y {} caen en el mismo ID; corrige la rama o la marca",
                r.source
            ));
        }
        used.push(n);
    }
    let mut next = used.iter().copied().max().unwrap_or(0);
    for r in &mut rows {
        if r.num.is_some() {
            continue;
        }
        next += 1;
        r.num = Some(next);
        if let Some(from) = &r.rename {
            let prefix = branch_num(from).map_or(0, |(_, len)| len);
            let to = format!("slice/s{next:02}-{}", &from[prefix..]);
            r.origin = format!("siguiente libre; la rama {from} se renombra a {to}");
            warnings.push(format!(
                "{from} es otra entrega sin integrar: ahora es S{next}; renombra la rama a {to} antes del PR (migrate no renombra ni empuja)"
            ));
        } else {
            r.origin = "siguiente libre".to_owned();
        }
    }
    let num = |r: &Row| r.num.unwrap_or(0);
    let no_actor: Vec<String> = rows
        .iter()
        .filter(|r| !r.outcome.contains('→'))
        .map(|r| format!("S{}", num(r)))
        .collect();
    if !no_actor.is_empty() {
        warnings.push(format!(
            "{}: sin \"actor → resultado\"; edítalo en PLAN.md",
            no_actor.join(", ")
        ));
    }
    warnings.push(
        "revisa Entorno y Rama de aceptación de PLAN.md (valores de la plantilla)".to_owned(),
    );

    let table: String = rows
        .iter()
        .map(|r| {
            format!(
                "| S{} | {} | {} | |\n",
                num(r),
                cell(&r.outcome),
                cell(&r.spec)
            )
        })
        .collect();
    let filled = template
        .replace("{{slug}}", &slug)
        .replace("{{target}}", &target);
    // D3: the table goes in literally; the pin's `$1${table}` would read `$&` and friends in it.
    let marker = "|---|---|---|---|\n";
    let text = match filled.find(marker) {
        Some(at) => {
            let end = at + marker.len();
            format!("{}{table}{}", &filled[..end], &filled[end..])
        }
        None => filled,
    };
    let mapping = rows
        .iter()
        .map(|r| format!("{} → S{} ({})", r.source, num(r), r.origin))
        .collect();
    let hints: Vec<String> = suggestions
        .iter()
        .map(|id| {
            let n = rows.iter().find(|r| &r.source == id).map_or(0, num);
            format!("navori master accept S{n} --approved-by user   # aceptada en la v1 ({id})")
        })
        .collect();
    let tail = if hints.is_empty() {
        String::new()
    } else {
        format!(
            "\nAceptaciones de la v1 (hazlas tú):\n{}\n",
            hints.join("\n")
        )
    };
    Ok(Migration {
        text,
        mapping,
        tail,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_numbers_follow_the_pin_regex() {
        assert_eq!(branch_num("slice/s03-login"), Some((3, 10)));
        assert_eq!(branch_num("SLICE/S0012-x"), Some((12, 12)));
        assert_eq!(branch_num("slice/s1-"), Some((1, 9)));
        for no in [
            "slice/s0-x",
            "slice/s-x",
            "slice/s1x",
            "slice/s1",
            "feat/s1-x",
            "slice/s00-",
        ] {
            assert_eq!(branch_num(no), None, "{no}");
        }
        assert!(is_branch_zero("slice/S00-x"));
        assert!(!is_branch_zero("slice/s01-x"));
        assert!(!is_branch_zero("slice/s-x"));
    }

    #[test]
    fn cells_lose_newlines_and_pipes() {
        assert_eq!(cell("a \n\t b|c"), "a b/c");
        assert_eq!(cell("a  b"), "a  b");
        assert_eq!(cell("x\n"), "x ");
    }

    #[test]
    fn slugs_are_kebab() {
        assert!(is_kebab("a-b2"));
        for no in ["", "-a", "a-", "a--b", "A", "a_b"] {
            assert!(!is_kebab(no), "{no}");
        }
    }
}
