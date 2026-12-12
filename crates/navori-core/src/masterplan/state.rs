//! Slice state of the master plan v2 (spec 0063), port of `lib/masterplan/state.ts`: derived on
//! every read from git marks and the acceptance log. Read-only: nothing here writes.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config;
use crate::js_json::{JsObject, JsValue};
use crate::posix;
use crate::spec::text::{is_space, trim};

use super::git::{self, REMOTE};
use super::plan::{Plan, PlanAcceptance, canonical_slice_id, is_sha, parse_plan};
use super::{PlanStateError, Result, err};

/// `LOG_BRANCH`.
pub const LOG_BRANCH: &str = "navori/acceptance";
/// `LOG_FILE`.
pub const LOG_FILE: &str = "acceptance.jsonl";
/// The local ref of the log branch.
pub const LOCAL_REF: &str = "refs/heads/navori/acceptance";
/// The remote-tracking ref of the log branch.
pub const REMOTE_REF: &str = "refs/remotes/origin/navori/acceptance";

/// `MAX_DAYS`.
const MAX_DAYS: f64 = 3.0;

/// `SliceState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceState {
    /// `pendiente`.
    Pendiente,
    /// `en curso`.
    EnCurso,
    /// `integrado`.
    Integrado,
    /// `aceptado`.
    Aceptado,
}

impl SliceState {
    /// The text the pin prints and serializes.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pendiente => "pendiente",
            Self::EnCurso => "en curso",
            Self::Integrado => "integrado",
            Self::Aceptado => "aceptado",
        }
    }
}

/// `SliceStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceStatus {
    /// `S<n>`.
    pub id: String,
    /// `actor → outcome`.
    pub outcome: String,
    /// The slice's spec path.
    pub spec: String,
    /// Where the slice is.
    pub state: SliceState,
    /// Reached the target branch but not the acceptance branch.
    pub no_env: bool,
    /// Open tasks from rejections since the last acceptance.
    pub notes: Vec<String>,
    /// Evidence URL of the last verdict.
    pub evidence: Option<String>,
}

/// A decision of the plan with whether the user accepted it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionStatus {
    /// `D<n>`.
    pub id: String,
    /// The decision text.
    pub text: String,
    /// An `accepted` entry exists.
    pub approved: bool,
}

/// `PlanState`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanState {
    /// The plan's acceptance section.
    pub acceptance: PlanAcceptance,
    /// One entry per slice of the index.
    pub slices: Vec<SliceStatus>,
    /// Slices that count against the WIP limit.
    pub counted: Vec<String>,
    /// The plan's decisions.
    pub decisions: Vec<DecisionStatus>,
    /// Advice the commands print as `aviso: …`.
    pub warnings: Vec<String>,
}

fn text(value: &str) -> JsValue {
    JsValue::string(value)
}

fn strings(values: &[String]) -> JsValue {
    JsValue::Array(values.iter().map(|v| text(v)).collect())
}

fn object(entries: Vec<(&str, JsValue)>) -> JsValue {
    let mut out = JsObject::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    JsValue::Object(out)
}

impl PlanState {
    /// `JSON.stringify(state)` as a value, keys in the pin's order.
    #[must_use]
    pub fn to_js(&self) -> JsValue {
        let acceptance = &self.acceptance;
        object(vec![
            (
                "acceptance",
                object(vec![
                    ("env", text(&acceptance.env)),
                    ("url", text(&acceptance.url)),
                    ("branch", text(&acceptance.branch)),
                    ("target", text(&acceptance.target)),
                    ("wip", JsValue::Number(acceptance.wip)),
                ]),
            ),
            (
                "slices",
                JsValue::Array(
                    self.slices
                        .iter()
                        .map(|s| {
                            let mut entries = vec![
                                ("id", text(&s.id)),
                                ("outcome", text(&s.outcome)),
                                ("spec", text(&s.spec)),
                                ("state", text(s.state.as_str())),
                                ("noEnv", JsValue::Bool(s.no_env)),
                                ("notes", strings(&s.notes)),
                            ];
                            if let Some(evidence) = &s.evidence {
                                entries.push(("evidence", text(evidence)));
                            }
                            object(entries)
                        })
                        .collect(),
                ),
            ),
            ("counted", strings(&self.counted)),
            (
                "decisions",
                JsValue::Array(
                    self.decisions
                        .iter()
                        .map(|d| {
                            object(vec![
                                ("id", text(&d.id)),
                                ("text", text(&d.text)),
                                ("approved", JsValue::Bool(d.approved)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("warnings", strings(&self.warnings)),
        ])
    }
}

// ---------------------------------------------------------------------------------------------
// The acceptance log.

/// `LogEntry.verdict`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// `accepted`.
    Accepted,
    /// `rejected`.
    Rejected,
}

impl Verdict {
    /// The text of the log.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }
}

/// `LogEntry`: one line of `acceptance.jsonl`. `by` is always `"user"` (the schema's literal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// `S<n>` or `D<n>`, canonical.
    pub id: String,
    /// The verdict.
    pub verdict: Verdict,
    /// ISO time of the verdict.
    pub at: String,
    /// The acceptance environment.
    pub env: String,
    /// Commit of the acceptance branch the verdict is about.
    pub commit: String,
    /// External evidence URL (accept).
    pub evidence: Option<String>,
    /// Open tasks (reject).
    pub notes: Option<Vec<String>>,
}

impl LogEntry {
    /// The entry as `JSON.stringify` writes it: schema key order, absent options omitted.
    #[must_use]
    pub fn to_js(&self) -> JsValue {
        let mut entries = vec![
            ("id", text(&self.id)),
            ("verdict", text(self.verdict.as_str())),
            ("at", text(&self.at)),
            ("env", text(&self.env)),
            ("commit", text(&self.commit)),
            ("by", text("user")),
        ];
        if let Some(evidence) = &self.evidence {
            entries.push(("evidence", text(evidence)));
        }
        if let Some(notes) = &self.notes {
            entries.push(("notes", strings(notes)));
        }
        object(entries)
    }

    /// The line `acceptance.jsonl` holds for it.
    #[must_use]
    pub fn line(&self) -> String {
        self.to_js().stringify(None).unwrap_or_default()
    }
}

/// `/^[SD]\d+$/`.
fn is_log_id(id: &str) -> bool {
    id.strip_prefix(['S', 'D'])
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// `LogEntrySchema.parse(JSON.parse(line))`, or why it does not.
fn parse_entry(line: &str) -> std::result::Result<LogEntry, String> {
    let value: serde_json::Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let object = value.as_object().ok_or("no es un objeto")?;
    let string = |key: &str| -> std::result::Result<String, String> {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("falta `{key}` (texto)"))
    };
    let id = string("id")?;
    if !is_log_id(&id) {
        return Err(format!("`id` inválido: {id}"));
    }
    let verdict = match string("verdict")?.as_str() {
        "accepted" => Verdict::Accepted,
        "rejected" => Verdict::Rejected,
        other => return Err(format!("`verdict` inválido: {other}")),
    };
    let commit = string("commit")?;
    if !is_sha(&commit) {
        return Err(format!("`commit` inválido: {commit}"));
    }
    if object.get("by").and_then(serde_json::Value::as_str) != Some("user") {
        return Err("`by` debe ser \"user\"".to_owned());
    }
    let evidence = match object.get("evidence") {
        None => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(_) => return Err("`evidence` debe ser texto".to_owned()),
    };
    let notes = match object.get("notes") {
        None => None,
        Some(serde_json::Value::Array(items)) => Some(
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "`notes` debe ser una lista de textos".to_owned())
                })
                .collect::<std::result::Result<Vec<_>, _>>()?,
        ),
        Some(_) => return Err("`notes` debe ser una lista".to_owned()),
    };
    Ok(LogEntry {
        id: canonical_slice_id(&id),
        verdict,
        at: string("at")?,
        env: string("env")?,
        commit,
        evidence,
        notes,
    })
}

/// `parseLog(lines)`. A line the schema rejects is an error that names it (D1: the pin throws a
/// stack trace out of zod).
///
/// # Errors
/// [`PlanStateError`] naming `acceptance.jsonl` and the line.
pub fn parse_log(lines: &[&str]) -> Result<Vec<LogEntry>> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !trim(line).is_empty())
        .map(|(i, line)| {
            parse_entry(line).map_err(|why| {
                PlanStateError(format!("{LOG_FILE} ilegible (línea {}): {why}", i + 1))
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Where the plan is.

/// `config.sdd?.specsDir ?? "specs"` over a parsed config.
#[must_use]
pub fn specs_dir(data: &JsValue) -> String {
    let sdd = match data {
        JsValue::Object(o) => o.get("sdd"),
        _ => None,
    };
    match sdd {
        Some(JsValue::Object(o)) => match o.get("specsDir") {
            Some(JsValue::String(s)) => s.to_rust().unwrap_or_else(|| "specs".to_owned()),
            _ => "specs".to_owned(),
        },
        _ => "specs".to_owned(),
    }
}

/// `readConfig(<cwd>/navori.config.json)`; D1: unreadable is a line naming the file.
///
/// # Errors
/// [`PlanStateError`] when the file cannot be read or is not a config this port models.
pub fn read_config(cwd: &Path) -> Result<config::Config> {
    let file = cwd.join("navori.config.json");
    let bytes = std::fs::read(&file)
        .map_err(|e| PlanStateError(format!("no puedo leer {}: {e}", file.display())))?;
    config::read(&bytes).map_err(|_| {
        PlanStateError(format!(
            "no puedo leer {}: el JSON o su esquema no son válidos",
            file.display()
        ))
    })
}

/// `planFile(specsDir)`: `<specsDir>/_plan/PLAN.md`, normalized like `path.join`.
fn plan_file(specs_dir: &str) -> String {
    posix::join(&[specs_dir, "_plan", "PLAN.md"])
}

/// `planPath(cwd)`: the plan of a checkout, in the `specsDir` of its config.
///
/// # Errors
/// [`PlanStateError`] when the config exists and cannot be read.
pub fn plan_path(cwd: &Path) -> Result<PathBuf> {
    let dir = if cwd.join("navori.config.json").exists() {
        specs_dir(&read_config(cwd)?.data)
    } else {
        "specs".to_owned()
    };
    let base = cwd
        .to_str()
        .ok_or_else(|| PlanStateError("la ruta del repo no es UTF-8".to_owned()))?;
    Ok(PathBuf::from(posix::join(&[base, &plan_file(&dir)])))
}

/// `hasPlan(cwd)`.
///
/// # Errors
/// As [`plan_path`].
pub fn has_plan(cwd: &Path) -> Result<bool> {
    Ok(plan_path(cwd)?.exists())
}

/// `readPlan(cwd)`: `parsePlan` of the checkout's `PLAN.md`.
///
/// # Errors
/// [`PlanStateError`] when the file cannot be read.
pub fn read_plan(cwd: &Path) -> Result<Plan> {
    let path = plan_path(cwd)?;
    let bytes = std::fs::read(&path)
        .map_err(|e| PlanStateError(format!("no puedo leer {}: {e}", path.display())))?;
    Ok(parse_plan(&String::from_utf8_lossy(&bytes)))
}

// ---------------------------------------------------------------------------------------------
// git reads that tell "absent" from "failed" (C3).

/// A failed git call as the error the commands print.
fn failed(run: &git::GitRun, what: &str) -> PlanStateError {
    if run.timed_out {
        return PlanStateError(format!("git {what}: se agotó el plazo"));
    }
    let detail = trim(&run.stderr);
    PlanStateError(format!(
        "git {what} falló{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ))
}

/// The commit `rev` names: `Some(sha)`, `None` when it names nothing, an error when git failed.
///
/// # Errors
/// [`PlanStateError`] on a timeout or any failure other than "not found".
pub fn rev_commit(cwd: &Path, rev: &str) -> Result<Option<String>> {
    let spec = format!("{rev}^{{commit}}");
    let run = git::run(
        cwd,
        &["rev-parse", "--verify", "--quiet", &spec],
        git::LOCAL,
        None,
    );
    if run.ok {
        return Ok(Some(trim(&run.stdout).to_owned()));
    }
    if !run.timed_out && run.code == Some(1) && trim(&run.stdout).is_empty() {
        return Ok(None);
    }
    Err(failed(&run, &format!("rev-parse {rev}")))
}

/// `git show <rev>:<path>`: `None` when the path is not in that commit, an error when the commit
/// holds it and `show` still fails (a missing object, a timeout).
///
/// # Errors
/// [`PlanStateError`].
pub fn show_at(cwd: &Path, rev: &str, path: &str) -> Result<Option<String>> {
    let listed = git::run(
        cwd,
        &["ls-tree", "--name-only", "-z", rev, "--", path],
        git::LOCAL,
        None,
    );
    if !listed.ok {
        return Err(failed(&listed, &format!("ls-tree {rev}")));
    }
    if listed.stdout.is_empty() {
        return Ok(None);
    }
    let spec = format!("{rev}:{path}");
    let shown = git::run(cwd, &["show", &spec], git::LOCAL, None);
    if shown.ok {
        Ok(Some(shown.stdout))
    } else {
        Err(failed(&shown, &format!("show {spec}")))
    }
}

/// `merge-base --is-ancestor`: a failure other than "no" is `false` (an unknown commit is not an
/// ancestor), a timeout is an error (C8).
fn is_ancestor(cwd: &Path, sha: &str, rev: &str) -> Result<bool> {
    if !is_sha(sha) {
        return Ok(false);
    }
    let run = git::run(
        cwd,
        &["merge-base", "--is-ancestor", sha, rev],
        git::LOCAL,
        None,
    );
    if run.timed_out {
        return Err(failed(&run, "merge-base"));
    }
    Ok(run.ok)
}

/// `merge-base --is-ancestor` between two refs that exist: any failure is an error.
fn is_ancestor_strict(cwd: &Path, older: &str, newer: &str) -> Result<bool> {
    let run = git::run(
        cwd,
        &["merge-base", "--is-ancestor", older, newer],
        git::LOCAL,
        None,
    );
    match (run.ok, run.code) {
        (true, _) => Ok(true),
        (false, Some(1)) if !run.timed_out => Ok(false),
        _ => Err(failed(&run, "merge-base")),
    }
}

/// `readPlanAt(cwd, ref)`: `PLAN.md` as committed at `rev`, `None` when absent there. The path
/// comes from the `navori.config.json` at `rev` too.
///
/// # Errors
/// [`PlanStateError`] for a config that is not JSON or a git read that fails.
pub fn read_plan_at(cwd: &Path, rev: &str) -> Result<Option<Plan>> {
    let label = rev.strip_prefix("refs/remotes/").unwrap_or(rev);
    let mut dir = "specs".to_owned();
    if let Some(config) = show_at(cwd, rev, "navori.config.json")? {
        let parsed: serde_json::Value = serde_json::from_str(&config).map_err(|_| {
            PlanStateError(format!("navori.config.json de {label} no es JSON válido"))
        })?;
        if let Some(value) = parsed
            .get("sdd")
            .and_then(|sdd| sdd.get("specsDir"))
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
        {
            dir = value.to_owned();
        }
    }
    let file = plan_file(&dir).replace('\\', "/");
    Ok(show_at(cwd, rev, &file)?.map(|plan| parse_plan(&plan)))
}

// ---------------------------------------------------------------------------------------------
// Marks.

const fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Consumes `literal` (ASCII, any case) at `at`.
fn eat_ci(c: &[char], at: &mut usize, literal: &str) -> bool {
    let mut i = *at;
    for expected in literal.chars() {
        if c.get(i)
            .is_none_or(|got| !got.eq_ignore_ascii_case(&expected))
        {
            return false;
        }
        i += 1;
    }
    *at = i;
    true
}

/// `S\d+` (the `S` in any case) at `at`: the digits.
fn eat_slice_number(c: &[char], at: &mut usize) -> Option<String> {
    let mut i = *at;
    if !c.get(i).is_some_and(|ch| ch.eq_ignore_ascii_case(&'s')) {
        return None;
    }
    i += 1;
    let start = i;
    while c.get(i).is_some_and(char::is_ascii_digit) {
        i += 1;
    }
    if i == start {
        return None;
    }
    let digits: String = c[start..i].iter().collect();
    *at = i;
    Some(format!("S{digits}"))
}

fn skip_ws(c: &[char], mut at: usize) -> usize {
    while c.get(at).is_some_and(|ch| is_space(*ch)) {
        at += 1;
    }
    at
}

/// One try of `^\s*(?:[*-]\s*)?Slice:\s*(S\d+)\s*$` (flags `gim`) from a line start: the id and
/// where the match ends (`\s*$` takes the longest run that still ends before a line terminator or
/// the end of the text).
fn line_mark(c: &[char], start: usize) -> Option<(String, usize)> {
    let mut i = skip_ws(c, start);
    if matches!(c.get(i), Some('*' | '-')) {
        i = skip_ws(c, i + 1);
    }
    if !eat_ci(c, &mut i, "slice:") {
        return None;
    }
    i = skip_ws(c, i);
    let id = eat_slice_number(c, &mut i)?;
    let run_end = skip_ws(c, i);
    (i..=run_end)
        .rev()
        .find(|&e| e == c.len() || is_line_terminator(c[e]))
        .map(|end| (id, end))
}

/// Every `Slice:` line of `message`, as `matchAll` finds them.
fn slice_lines(message: &str) -> Vec<String> {
    let c: Vec<char> = message.chars().collect();
    let mut out = Vec::new();
    let mut from = 0;
    let mut at = 0;
    while at <= c.len() {
        if at >= from
            && (at == 0 || is_line_terminator(c[at - 1]))
            && let Some((id, end)) = line_mark(&c, at)
        {
            out.push(id);
            from = end;
            at = end;
            continue;
        }
        at += 1;
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `\[(S\d+)\]` (flag `i`) over the subject.
fn bracket_marks(subject: &[char]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < subject.len() {
        let mut j = i + 1;
        if subject[i] == '['
            && let Some(id) = eat_slice_number(subject, &mut j)
            && subject.get(j) == Some(&']')
        {
            out.push(id);
            i = j + 1;
        } else {
            i += 1;
        }
    }
    out
}

/// `\bslice\/(S\d+)-` (flag `i`) over the subject.
fn branch_marks(subject: &[char]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < subject.len() {
        let mut j = i;
        if (i == 0 || !is_word(subject[i - 1]))
            && eat_ci(subject, &mut j, "slice/")
            && let Some(id) = eat_slice_number(subject, &mut j)
            && subject.get(j) == Some(&'-')
        {
            out.push(id);
            i = j + 1;
        } else {
            i += 1;
        }
    }
    out
}

/// `marksOf(message)`: slice IDs a commit message carries: `Slice: S<n>`, `[S<n>]` or
/// `slice/S<n>-` in the subject; `S0` does not exist.
#[must_use]
pub fn marks_of(message: &str) -> Vec<String> {
    let subject: Vec<char> = message.split('\n').next().unwrap_or("").chars().collect();
    let mut out: Vec<String> = Vec::new();
    for id in slice_lines(message)
        .into_iter()
        .chain(bracket_marks(&subject))
        .chain(branch_marks(&subject))
    {
        let canon = canonical_slice_id(&id);
        if canon != "S0" && !out.contains(&canon) {
            out.push(canon);
        }
    }
    out
}

/// An insertion-ordered set of ids (a JS `Set`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdSet(Vec<String>);

impl IdSet {
    /// `set.add(id)`.
    pub fn insert(&mut self, id: &str) {
        if !self.has(id) {
            self.0.push(id.to_owned());
        }
    }

    /// `set.has(id)`.
    #[must_use]
    pub fn has(&self, id: &str) -> bool {
        self.0.iter().any(|x| x == id)
    }

    /// The ids in insertion order.
    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.0.iter()
    }
}

/// `firstMarked(cwd, range)`: oldest commit time (epoch seconds) of each slice marked in the
/// commits `git log <range>` lists, in first-seen order.
fn first_marked(cwd: &Path, range: &[&str]) -> Result<Vec<(String, i64)>> {
    let mut args = vec!["log", "--format=%ct%x1f%B%x1e"];
    args.extend_from_slice(range);
    let run = git::run(cwd, &args, git::LOCAL, None);
    if !run.ok {
        return err(format!("git log {} failed", range.join(" ")));
    }
    let mut first: Vec<(String, i64)> = Vec::new();
    for record in run.stdout.split('\u{1e}') {
        let record = record.trim_start_matches(is_space);
        let mut parts = record.split('\u{1f}');
        let time = parts.next().unwrap_or("");
        let message = parts.next().unwrap_or("");
        let time = time.parse::<i64>().unwrap_or(0);
        for id in marks_of(message) {
            match first.iter_mut().find(|(k, _)| *k == id) {
                Some(slot) => slot.1 = slot.1.min(time),
                None => first.push((id, time)),
            }
        }
    }
    Ok(first)
}

/// `marksIn(cwd, range)`.
fn marks_in(cwd: &Path, range: &[&str]) -> Result<IdSet> {
    let mut set = IdSet::default();
    for (id, _) in first_marked(cwd, range)? {
        set.insert(&id);
    }
    Ok(set)
}

// ---------------------------------------------------------------------------------------------
// Refs.

/// A branch name read from data must be one git accepts and not look like an option or a
/// refspec (C1).
///
/// # Errors
/// [`PlanStateError`] `nombre de rama inválido`.
pub fn assert_branch_name(cwd: &Path, name: &str) -> Result<()> {
    if git::valid_branch_name(cwd, name) {
        Ok(())
    } else {
        err(format!("nombre de rama inválido: {name}"))
    }
}

/// `remoteRef(cwd, branch)`: the remote-tracking ref of `branch`, which must resolve.
fn remote_ref(cwd: &Path, branch: &str) -> Result<String> {
    let full = format!("refs/remotes/origin/{branch}");
    if rev_commit(cwd, &full)?.is_none() {
        return err(format!(
            "no puedo resolver origin/{branch}: corre `git fetch origin {branch}` (en CI, checkout con fetch-depth: 0)"
        ));
    }
    Ok(full)
}

/// The refspec that refreshes the remote-tracking ref of `branch` (C1: explicit, forced only
/// inside `refs/remotes/origin/`).
#[must_use]
pub fn tracking_refspec(branch: &str) -> String {
    format!("+refs/heads/{branch}:refs/remotes/origin/{branch}")
}

/// `fetchPlanBranches`, extended (C2) with the acceptance log: best effort; the warning when
/// there is no connection. `None` when everything was fetched.
fn fetch_plan_branches(cwd: &Path, acceptance: &PlanAcceptance, with_log: bool) -> Option<String> {
    let offline =
        || Some("sin conexión: uso las refs locales de origin, quizá desactualizadas".to_owned());
    let branch = tracking_refspec(&acceptance.branch);
    let target = tracking_refspec(&acceptance.target);
    let fetched = git::run(
        cwd,
        &["fetch", "--quiet", "origin", "--", &branch, &target],
        REMOTE,
        None,
    );
    if !fetched.ok {
        return offline();
    }
    if with_log {
        return fetch_log_branch(cwd).err().and_then(|()| offline());
    }
    None
}

/// Fetches `navori/acceptance` when the remote has it. `Err(())` when the remote cannot tell.
fn fetch_log_branch(cwd: &Path) -> std::result::Result<(), ()> {
    let probe = git::run(
        cwd,
        &["ls-remote", "--exit-code", "origin", LOCAL_REF],
        REMOTE,
        None,
    );
    match (probe.ok, probe.code) {
        (true, _) => {}
        // `--exit-code`: 2 is "no matching ref": nothing published yet.
        (false, Some(2)) if !probe.timed_out => return Ok(()),
        _ => return Err(()),
    }
    let spec = format!("+{LOCAL_REF}:{REMOTE_REF}");
    let fetched = git::run(
        cwd,
        &["fetch", "--quiet", "origin", "--", &spec],
        REMOTE,
        None,
    );
    if fetched.ok { Ok(()) } else { Err(()) }
}

/// Log entries (C2, C3): the descendant of the local and the remote log branch, since each may
/// hold what the other lacks; if they diverge, the read fails closed naming both.
///
/// # Errors
/// [`PlanStateError`] for a divergence, an unreadable log or a failing git call.
pub fn read_log(cwd: &Path) -> Result<Vec<LogEntry>> {
    let local = rev_commit(cwd, LOCAL_REF)?;
    let remote = rev_commit(cwd, REMOTE_REF)?;
    let chosen = match (local, remote) {
        (None, None) => return Ok(Vec::new()),
        (Some(only), None) | (None, Some(only)) => only,
        (Some(l), Some(r)) if l == r => l,
        (Some(l), Some(r)) => {
            if is_ancestor_strict(cwd, &r, &l)? {
                l
            } else if is_ancestor_strict(cwd, &l, &r)? {
                r
            } else {
                return err(format!(
                    "las ramas {LOG_BRANCH} divergen: {} (local) y origin/{LOG_BRANCH} {}; revisa `git log {LOG_BRANCH} origin/{LOG_BRANCH}`. Recuperación segura: el siguiente `navori master accept` o `navori master reject` las fusiona, o sube la rama local con `git push origin {LOG_BRANCH}`. No reinicies la rama local: perderías los veredictos que aún no publicaste",
                    &l[..l.len().min(7)],
                    &r[..r.len().min(7)],
                ));
            }
        }
    };
    let Some(content) = show_at(cwd, &chosen, LOG_FILE)? else {
        return Ok(Vec::new());
    };
    let lines: Vec<&str> = content.split('\n').collect();
    parse_log(&lines)
}

// ---------------------------------------------------------------------------------------------
// The state.

/// How much to fetch before reading (`ReadOptions.fetch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fetch {
    /// No fetch.
    #[default]
    No,
    /// Fetch and warn when offline.
    Yes,
    /// A failed fetch fails closed (`check`).
    Required,
}

/// `ReadOptions`.
#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    /// What to fetch first.
    pub fetch: Fetch,
    /// Verdicts to use instead of the log refs (`accept` validates against the merged log).
    pub log: Option<Vec<LogEntry>>,
    /// The plan to derive the state from instead of the working tree's.
    pub plan: Option<Plan>,
    /// `Date.now() / 1000`, for a deterministic "days without integrating".
    pub now_secs: Option<f64>,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Marks outside a shallow history would vanish and turn the WIP green, so refuse it.
fn assert_full_history(cwd: &Path) -> Result<()> {
    if git::git(cwd, &["rev-parse", "--is-shallow-repository"])
        .is_some_and(|out| trim(&out) == "true")
    {
        return err(
            "clon superficial: el estado necesita toda la historia (`git fetch --unshallow`; en CI, fetch-depth: 0)",
        );
    }
    Ok(())
}

/// `readPlanState(cwd, options)`.
///
/// # Errors
/// [`PlanStateError`], fail-closed: a shallow clone, an unresolvable branch, a commit of the index
/// that is not a SHA or does not exist, a failed required fetch, an unreadable log.
pub fn read_plan_state(cwd: &Path, options: &ReadOptions) -> Result<PlanState> {
    let plan = match &options.plan {
        Some(plan) => plan.clone(),
        None => read_plan(cwd)?,
    };
    let acceptance = plan.acceptance.clone();
    assert_branch_name(cwd, &acceptance.branch)?;
    assert_branch_name(cwd, &acceptance.target)?;
    let mut warnings: Vec<String> = Vec::new();
    if options.fetch != Fetch::No
        && let Some(offline) = fetch_plan_branches(cwd, &acceptance, options.log.is_none())
    {
        if options.fetch == Fetch::Required {
            return err(format!("fetch de origin falló: {offline}"));
        }
        warnings.push(offline);
    }
    assert_full_history(cwd)?;
    let acc_ref = remote_ref(cwd, &acceptance.branch)?;
    let target_ref = remote_ref(cwd, &acceptance.target)?;
    let mut in_acc = marks_in(cwd, &[&acc_ref])?;
    let mut in_target = marks_in(cwd, &[&target_ref])?;
    let anywhere = first_marked(
        cwd,
        &["--glob=refs/heads/*", "--glob=refs/remotes/origin/*"],
    )?;
    let first_anywhere = |id: &str| anywhere.iter().find(|(k, _)| k == id).map(|(_, t)| *t);
    for slice in &plan.slices {
        if !slice.commit.is_empty() && !is_sha(&slice.commit) {
            return err(format!(
                "{}: el Commit {} del índice no es un SHA",
                slice.id, slice.commit
            ));
        }
        if !slice.commit.is_empty() {
            let spec = format!("{}^{{commit}}", slice.commit);
            let probe = git::run(cwd, &["cat-file", "-e", &spec], git::LOCAL, None);
            if !probe.ok {
                return err(format!(
                    "{}: el Commit {} del índice no existe en este repo",
                    slice.id, slice.commit
                ));
            }
        }
        if is_ancestor(cwd, &slice.commit, &acc_ref)? {
            in_acc.insert(&slice.id);
        }
        if is_ancestor(cwd, &slice.commit, &target_ref)? {
            in_target.insert(&slice.id);
        }
    }

    let log = match &options.log {
        Some(log) => log.clone(),
        None => read_log(cwd)?,
    };
    let mut last: Vec<(String, LogEntry)> = Vec::new();
    let mut notes: Vec<(String, Vec<String>)> = Vec::new();
    for entry in &log {
        match last.iter_mut().find(|(k, _)| *k == entry.id) {
            Some(slot) => slot.1 = entry.clone(),
            None => last.push((entry.id.clone(), entry.clone())),
        }
        if entry.verdict == Verdict::Accepted {
            notes.retain(|(k, _)| *k != entry.id);
        } else {
            let added = entry.notes.clone().unwrap_or_default();
            match notes.iter_mut().find(|(k, _)| *k == entry.id) {
                Some(slot) => slot.1.extend(added),
                None => notes.push((entry.id.clone(), added)),
            }
        }
    }
    let verdict_of = |id: &str| last.iter().find(|(k, _)| k == id).map(|(_, e)| e);
    let accepted = |id: &str| verdict_of(id).is_some_and(|e| e.verdict == Verdict::Accepted);
    let now = options.now_secs.unwrap_or_else(now_secs);

    let mut slices: Vec<SliceStatus> = Vec::new();
    for slice in &plan.slices {
        let verdict = verdict_of(&slice.id);
        let integrated = in_acc.has(&slice.id);
        let mut state = SliceState::Pendiente;
        if accepted(&slice.id) {
            state = SliceState::Aceptado;
        } else if integrated
            && match verdict {
                Some(entry) if entry.verdict == Verdict::Rejected => {
                    // A rejection stays in force until a marked commit of the slice reaches the
                    // acceptance branch after it. A verdict commit that is unknown or no longer
                    // an ancestor (rewritten branch) keeps it in force: the range would be wrong.
                    if is_ancestor(cwd, &entry.commit, &acc_ref)? {
                        let range = format!("{}..{acc_ref}", entry.commit);
                        marks_in(cwd, &[&range])?.has(&slice.id)
                    } else {
                        warnings.push(format!(
                            "{}: el commit del rechazo no está en {}; el rechazo sigue vigente (recházalo de nuevo)",
                            slice.id,
                            acc_ref.strip_prefix("refs/remotes/").unwrap_or(&acc_ref),
                        ));
                        false
                    }
                }
                _ => true,
            }
        {
            state = SliceState::Integrado;
        } else if integrated || in_target.has(&slice.id) || first_anywhere(&slice.id).is_some() {
            state = SliceState::EnCurso;
        }
        if !integrated && let Some(first) = first_anywhere(&slice.id) {
            #[expect(
                clippy::cast_precision_loss,
                reason = "epoch seconds are far below 2^53"
            )]
            let days = ((now - first as f64) / 86_400.0).floor();
            if days > MAX_DAYS {
                warnings.push(format!(
                    "{}: {days} días sin integrarse (meta ≤{MAX_DAYS})",
                    slice.id
                ));
            }
        }
        if state == SliceState::Aceptado
            && let Some(entry) = verdict
        {
            let range = format!("{}..{acc_ref}", entry.commit);
            if marks_in(cwd, &[&range])?.has(&slice.id) {
                warnings.push(format!(
                    "{}: commits marcados después de aceptar; no se reabre",
                    slice.id
                ));
            }
        }
        slices.push(SliceStatus {
            id: slice.id.clone(),
            outcome: slice.outcome.clone(),
            spec: slice.spec.clone(),
            state,
            no_env: in_target.has(&slice.id) && !integrated,
            notes: notes
                .iter()
                .find(|(k, _)| *k == slice.id)
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
            evidence: verdict
                .and_then(|e| e.evidence.clone())
                .filter(|e| !e.is_empty()),
        });
    }

    for id in in_acc.iter().chain(in_target.iter()) {
        if !plan.slices.iter().any(|s| s.id == *id) {
            let line =
                format!("{id}: marca huérfana: hay commits marcados, pero no está en el índice");
            if !warnings.contains(&line) {
                warnings.push(line);
            }
        }
    }
    let mut counted: Vec<String> = Vec::new();
    for id in in_acc.iter().chain(in_target.iter()) {
        if !accepted(id) && !counted.contains(id) {
            counted.push(id.clone());
        }
    }
    counted.sort();
    let decisions = plan
        .decisions
        .iter()
        .map(|d| DecisionStatus {
            id: d.id.clone(),
            text: d.text.clone(),
            approved: accepted(&d.id),
        })
        .collect();
    Ok(PlanState {
        acceptance,
        slices,
        counted,
        decisions,
        warnings,
    })
}

/// `IncomingResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingResult {
    /// The PR may be integrated.
    pub ok: bool,
    /// Slices the PR brings: marked commits over the base, its branch name and its title.
    pub incoming: Vec<String>,
    /// Incoming slices that do not count yet.
    pub new_slices: Vec<String>,
    /// Slices that count.
    pub counted: Vec<String>,
    /// The WIP limit.
    pub limit: f64,
    /// The base branch the plan was read from.
    pub base: String,
    /// `origin/<base>` has no PLAN.md: there is no WIP to apply.
    pub no_plan: bool,
    /// The branch is `slice/<id>-…` but the title lacks `[<id>]`.
    pub title_missing: Option<String>,
}

/// Options of [`check_incoming`] beyond [`ReadOptions`].
#[derive(Debug, Clone, Default)]
pub struct IncomingOptions {
    /// Fetch, log and clock as for [`read_plan_state`] (its `plan` is ignored: the base's wins).
    pub read: ReadOptions,
    /// Branch of the PR: `slice/S<n>-…` counts as a mark.
    pub branch: Option<String>,
    /// Title of the PR: its `[S<n>]` marks count.
    pub title: Option<String>,
}

/// `/^slice\/(S\d+)-/i` over the branch name.
fn branch_slice(branch: &str) -> Option<String> {
    let c: Vec<char> = branch.chars().collect();
    let mut at = 0;
    (eat_ci(&c, &mut at, "slice/")).then_some(())?;
    let id = eat_slice_number(&c, &mut at)?;
    (c.get(at) == Some(&'-')).then(|| canonical_slice_id(&id))
}

/// `checkIncoming(cwd, ref, base, options)`: WIP gate of a PR (spec 0063). The plan is read from
/// `origin/<base>`, never from the working tree (a PR checkout controls its own PLAN.md).
///
/// # Errors
/// [`PlanStateError`], fail-closed as [`read_plan_state`].
pub fn check_incoming(
    cwd: &Path,
    rev: &str,
    base: &str,
    options: &IncomingOptions,
) -> Result<IncomingResult> {
    assert_branch_name(cwd, base)?;
    if options.read.fetch != Fetch::No {
        let spec = tracking_refspec(base);
        let fetched = git::run(
            cwd,
            &["fetch", "--quiet", "origin", "--", &spec],
            REMOTE,
            None,
        );
        if !fetched.ok && options.read.fetch == Fetch::Required {
            return err(format!("fetch de origin falló: no pude traer {base}"));
        }
    }
    let base_ref = remote_ref(cwd, base)?;
    let empty = IncomingResult {
        ok: true,
        incoming: Vec::new(),
        new_slices: Vec::new(),
        counted: Vec::new(),
        limit: 0.0,
        base: base.to_owned(),
        no_plan: false,
        title_missing: None,
    };
    let Some(plan) = read_plan_at(cwd, &base_ref)? else {
        return Ok(IncomingResult {
            no_plan: true,
            ..empty
        });
    };
    let slice_branch = options.branch.as_deref().and_then(branch_slice);
    let title_marks = marks_of(options.title.as_deref().unwrap_or(""));
    let limit = plan.acceptance.wip;
    if let Some(id) = &slice_branch
        && options.title.is_some()
        && !title_marks.contains(id)
    {
        return Ok(IncomingResult {
            ok: false,
            limit,
            title_missing: Some(id.clone()),
            ..empty
        });
    }
    let state = read_plan_state(
        cwd,
        &ReadOptions {
            plan: Some(plan),
            ..options.read.clone()
        },
    )?;
    let range = format!("{base_ref}..{rev}");
    let mut incoming = IdSet::default();
    for id in marks_in(cwd, &[&range])?
        .iter()
        .chain(title_marks.iter())
        .chain(slice_branch.iter())
    {
        incoming.insert(id);
    }
    let mut incoming: Vec<String> = incoming.iter().cloned().collect();
    incoming.sort();
    let new_slices: Vec<String> = incoming
        .iter()
        .filter(|id| {
            !state.counted.contains(id)
                && !state
                    .slices
                    .iter()
                    .any(|s| s.id == **id && s.state == SliceState::Aceptado)
        })
        .cloned()
        .collect();
    #[expect(clippy::cast_precision_loss, reason = "a handful of slices")]
    let after = (state.counted.len() + new_slices.len()) as f64;
    let ok = new_slices.is_empty() || after <= limit;
    Ok(IncomingResult {
        ok,
        incoming,
        new_slices,
        counted: state.counted,
        limit,
        base: base.to_owned(),
        no_plan: false,
        title_missing: None,
    })
}
