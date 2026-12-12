//! `PLAN.md` of the master plan v2 (spec 0063), port of `lib/masterplan/plan.ts`: one page with
//! the goal, where slices are accepted, the slice index and the decisions. Pure: text in, data
//! out.
//!
//! Every JS regex the pin uses is spelled by hand or with [`crate::js_re`] classes, because the
//! `regex` crate's `\s`, `\b`, `.` and `$` are not ECMAScript's.

use std::sync::LazyLock;

use regex::Regex;

use crate::js_re::{DOT, ws};
use crate::spec::onepage::{MAX_WORDS, fold_heading};
use crate::spec::text::{is_space, trim};

/// `PlanAcceptance`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanAcceptance {
    /// Where slices are accepted (a name, no URL).
    pub env: String,
    /// The URL of the environment, if the line carried one.
    pub url: String,
    /// Branch that deploys the acceptance environment.
    pub branch: String,
    /// Branch slice PRs target.
    pub target: String,
    /// WIP limit. A JS number: `parseInt` can give a negative or a huge value.
    pub wip: f64,
}

/// `PlanSlice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSlice {
    /// `S<n>`, canonical.
    pub id: String,
    /// `actor → outcome`.
    pub outcome: String,
    /// Repo-relative path of the slice's spec, backticks removed.
    pub spec: String,
    /// Integration commit of a slice built before the v2 (no marks).
    pub commit: String,
}

/// A decision row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanDecision {
    /// `D<n>`, canonical.
    pub id: String,
    /// The decision text.
    pub text: String,
}

/// `Plan`.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The goal paragraph.
    pub goal: String,
    /// The acceptance section.
    pub acceptance: PlanAcceptance,
    /// The slice index.
    pub slices: Vec<PlanSlice>,
    /// The decisions table.
    pub decisions: Vec<PlanDecision>,
}

/// `PlanFinding.severity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Fails `check`.
    Error,
    /// Reported only.
    Warning,
}

/// `PlanFinding`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanFinding {
    /// How serious it is.
    pub severity: Severity,
    /// What is wrong, in the pin's Spanish.
    pub message: String,
}

/// `canonicalSliceId`: `S01`, `s1` and `S1` are the same slice: upper case, no leading zeros
/// (`D<n>` decisions too). `^([SD])0+(?=\d)` is applied to the trimmed, upper-cased text.
#[must_use]
pub fn canonical_slice_id(id: &str) -> String {
    let upper = trim(id).to_uppercase();
    let mut chars = upper.chars();
    let Some(first @ ('S' | 'D')) = chars.next() else {
        return upper;
    };
    let rest = chars.as_str();
    let zeros = rest.bytes().take_while(|b| *b == b'0').count();
    if zeros == 0 {
        return upper;
    }
    let after = &rest[zeros..];
    if after.starts_with(|c: char| c.is_ascii_digit()) {
        // The whole run is consumed: the next character is the digit the lookahead needs.
        format!("{first}{after}")
    } else if zeros >= 2 {
        // Backtracking: the last zero is the digit, the others are removed.
        format!("{first}0{after}")
    } else {
        upper
    }
}

/// `norm(s)`: NFD without diacritics, trimmed, lower case. `\p{Diacritic}` is wider than the marks
/// `fold_heading` strips (it also holds ``^`´¨¯·¸``), so those are removed here too.
fn norm(text: &str) -> String {
    let folded = fold_heading(text).unwrap_or_else(|| text.to_lowercase());
    let stripped: String = folded
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '^' | '`' | '\u{b4}' | '\u{a8}' | '\u{af}' | '\u{b7}' | '\u{b8}'
            )
        })
        .collect();
    trim(&stripped).to_owned()
}

const fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `text.split(/^## /m).slice(1)`: the blocks that follow a `## ` at the start of a line.
fn blocks(text: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = Vec::new();
    let mut prev: Option<char> = None;
    for (i, c) in text.char_indices() {
        if prev.is_none_or(is_line_terminator) && text[i..].starts_with("## ") {
            starts.push(i);
        }
        prev = Some(c);
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &at)| {
            let end = starts.get(n + 1).copied().unwrap_or(text.len());
            &text[at + 3..end]
        })
        .collect()
}

/// Body of each `## ` section keyed by its normalized heading; a repeated heading keeps its
/// first position and takes the last body (`Map.set`).
fn sections(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for block in blocks(text) {
        let (head, body) = match block.find('\n') {
            Some(nl) => (&block[..nl], &block[nl + 1..]),
            None => (block, ""),
        };
        let key = norm(head);
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = body.to_owned(),
            None => out.push((key, body.to_owned())),
        }
    }
    out
}

fn section<'a>(all: &'a [(String, String)], names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| {
        all.iter()
            .find(|(key, _)| key == name)
            .map(|(_, body)| body.as_str())
    })
}

const GOAL: [&str; 2] = ["objetivo", "goal"];
const ACCEPTANCE: [&str; 2] = ["aceptacion", "acceptance"];
const SLICES: [&str; 1] = ["slices"];
const DECISIONS: [&str; 2] = ["decisiones", "decisions"];

/// A row of a table: normalized header to cell, in first-seen order.
type Row = Vec<(String, String)>;

/// `cells(line)`: the trimmed line without its outer pipes, split on `|`, each cell trimmed.
fn cells(line: &str) -> Vec<String> {
    let line = trim(line);
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').map(|c| trim(c).to_owned()).collect()
}

/// Data rows of the first Markdown table in `body`, keyed by normalized header.
fn table_rows(body: &str) -> Vec<Row> {
    let lines: Vec<&str> = body
        .split('\n')
        .filter(|l| trim(l).starts_with('|'))
        .collect();
    let header: Vec<String> = lines
        .first()
        .map_or_else(Vec::new, |l| cells(l).iter().map(|c| norm(c)).collect());
    lines
        .iter()
        .skip(2)
        .map(|line| {
            let mut row: Row = Vec::new();
            for (i, value) in cells(line).into_iter().enumerate() {
                let Some(key) = header.get(i).filter(|k| !k.is_empty()) else {
                    continue;
                };
                match row.iter_mut().find(|(k, _)| k == key) {
                    Some(slot) => slot.1 = value,
                    None => row.push((key.clone(), value)),
                }
            }
            row
        })
        .collect()
}

/// `pick(row, prefixes)`: the first key (in insertion order) that starts with any prefix.
fn pick(row: &Row, prefixes: &[&str]) -> String {
    row.iter()
        .find(|(k, _)| prefixes.iter().any(|p| k.starts_with(p)))
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

static BULLET: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^{ws}*[-*]{ws}*([^:]+):{ws}*({DOT}+)$",
        ws = ws()
    ))
    .ok()
});

/// `/https?:\/\/\S+/`.
static URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"https?://{}+", crate::js_re::non_ws())).ok());

/// `/[\s—–-]+$/`.
static TRAILING_DASHES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!("[{}\u{2014}\u{2013}-]+$", crate::js_re::WS_BODY)).ok());

/// `Number.parseInt(value, 10) || 1`.
fn parse_wip(value: &str) -> f64 {
    let text = trim(value);
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, text.strip_prefix('+').unwrap_or(text)),
    };
    let run: String = digits.chars().take_while(char::is_ascii_digit).collect();
    match run.parse::<f64>() {
        Ok(n) if n != 0.0 => sign * n,
        _ => 1.0,
    }
}

/// `KEYS[norm(key)]`.
fn acceptance_key(key: &str) -> Option<&'static str> {
    match norm(key).as_str() {
        "entorno" | "environment" => Some("env"),
        "rama de aceptacion" | "acceptance branch" => Some("branch"),
        "rama destino" | "target branch" => Some("target"),
        "wip" => Some("wip"),
        _ => None,
    }
}

/// `parsePlan(text)`.
#[must_use]
pub fn parse_plan(text: &str) -> Plan {
    let all = sections(text);
    let mut acceptance = PlanAcceptance {
        env: String::new(),
        url: String::new(),
        branch: String::new(),
        target: String::new(),
        wip: 1.0,
    };
    for line in section(&all, &ACCEPTANCE).unwrap_or("").split('\n') {
        let Some(caps) = BULLET.as_ref().and_then(|re| re.captures(line)) else {
            continue;
        };
        let value = trim(caps.get(2).map_or("", |m| m.as_str()));
        match caps.get(1).and_then(|m| acceptance_key(m.as_str())) {
            Some("wip") => acceptance.wip = parse_wip(value),
            Some("env") => {
                acceptance.url = URL
                    .as_ref()
                    .and_then(|re| re.find(value))
                    .map_or_else(String::new, |m| m.as_str().to_owned());
                // `value.replace(url, "")`: the first occurrence of the text, not a pattern.
                let without = value.replacen(acceptance.url.as_str(), "", 1);
                let cut = TRAILING_DASHES.as_ref().map_or_else(
                    || without.clone(),
                    |re| re.replace(&without, "").into_owned(),
                );
                acceptance.env = trim(&cut).to_owned();
            }
            Some("branch") => acceptance.branch = value.replace('`', ""),
            Some("target") => acceptance.target = value.replace('`', ""),
            _ => {}
        }
    }
    let slices = table_rows(section(&all, &SLICES).unwrap_or(""))
        .iter()
        .map(|row| PlanSlice {
            id: canonical_slice_id(&pick(row, &["id"])),
            outcome: pick(row, &["actor", "outcome", "resultado"]),
            spec: pick(row, &["spec"]).replace('`', ""),
            commit: pick(row, &["commit"]).replace('`', ""),
        })
        .collect();
    let decisions = table_rows(section(&all, &DECISIONS).unwrap_or(""))
        .iter()
        .map(|row| PlanDecision {
            id: canonical_slice_id(&pick(row, &["id"])),
            text: pick(row, &["decision"]),
        })
        .collect();
    Plan {
        goal: trim(section(&all, &GOAL).unwrap_or("")).to_owned(),
        acceptance,
        slices,
        decisions,
    }
}

/// A slice named after a single layer ("todo el backend de pagos"): `HORIZONTAL`, `i` flag.
static HORIZONTAL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u:\b)(?i-u:todo|toda|todos|solo|only|all|entire|whole)(?-u:\b){DOT}*(?-u:\b)(?i-u:backend|frontend|api|ui|base de datos|database|modelo|model|infraestructura|infrastructure|migraciones|migrations)(?-u:\b)"
    ))
    .ok()
});

fn is_slice_id(id: &str) -> bool {
    id.strip_prefix('S').is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit() && c != '0')
            && rest.bytes().all(|b| b.is_ascii_digit())
    })
}

/// `/^[0-9a-f]{4,64}$/i`.
#[must_use]
pub fn is_sha(value: &str) -> bool {
    (4..=64).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `checkPlan(text)`.
#[must_use]
pub fn check_plan(text: &str) -> Vec<PlanFinding> {
    let mut findings: Vec<PlanFinding> = Vec::new();
    let mut error = |message: String| {
        findings.push(PlanFinding {
            severity: Severity::Error,
            message,
        });
    };
    let all = sections(text);
    let plan = parse_plan(text);
    if plan.goal.is_empty() {
        error("falta la sección Objetivo".to_owned());
    }
    if section(&all, &ACCEPTANCE).is_none() {
        error("falta la sección Aceptación".to_owned());
    } else {
        if plan.acceptance.env.is_empty() {
            error("Aceptación: falta Entorno".to_owned());
        }
        if plan.acceptance.branch.is_empty() {
            error("Aceptación: falta Rama de aceptación".to_owned());
        }
        if plan.acceptance.target.is_empty() {
            error("Aceptación: falta Rama destino".to_owned());
        }
    }
    if plan.slices.is_empty() {
        error("Slices: índice vacío".to_owned());
    }
    let mut seen: Vec<&str> = Vec::new();
    for slice in &plan.slices {
        let shown = if slice.id.is_empty() {
            "(sin ID)"
        } else {
            slice.id.as_str()
        };
        if !is_slice_id(&slice.id) {
            error(format!("{shown}: el ID debe ser S<n>"));
        }
        if seen.contains(&slice.id.as_str()) {
            error(format!("{}: ID duplicado", slice.id));
        }
        seen.push(&slice.id);
        if !slice.commit.is_empty() && !is_sha(&slice.commit) {
            error(format!(
                "{}: el Commit debe ser un SHA hexadecimal",
                slice.id
            ));
        }
        if HORIZONTAL
            .as_ref()
            .is_some_and(|re| re.is_match(&slice.outcome))
        {
            error(format!("{}: slice horizontal (una sola capa)", slice.id));
        } else if !slice.outcome.contains('→') {
            error(format!("{}: debe ser \"actor → resultado\"", slice.id));
        }
    }
    // `text.trim().split(/\s+/).length`: an empty text still counts one.
    let words = trim(text)
        .split(is_space)
        .filter(|w| !w.is_empty())
        .count()
        .max(1);
    if words > MAX_WORDS {
        error(format!(
            "{words} palabras: el plan cabe en una página (≤{MAX_WORDS})"
        ));
    }
    findings
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    const PLAN: &str = "# Plan: x\n\n## Objetivo\n\nUsuarios pagan.\n\n## Aceptación\n\n- Entorno: qa — https://qa.example.test\n- Rama de aceptación: `qa`\n- Rama destino: main\n- WIP: 2\n\n## Slices\n\n| ID | Actor → resultado | Spec | Commit |\n|---|---|---|---|\n| S01 | Cliente → paga | `specs/a/spec.md` | abcd123 |\n| s2 | Cliente → ve | | |\n\n## Decisiones\n\n| ID | Decisión |\n|---|---|\n| D01 | Usar stripe |\n";

    #[test]
    fn canonical_ids_follow_the_pin_regex() {
        for (input, want) in [
            ("S01", "S1"),
            (" s1 ", "S1"),
            ("S0", "S0"),
            ("S00", "S0"),
            ("S007", "S7"),
            ("D003", "D3"),
            ("S00x", "S0X"),
            ("s0x", "S0X"),
            ("X01", "X01"),
            ("", ""),
        ] {
            assert_eq!(canonical_slice_id(input), want, "{input:?}");
        }
    }

    #[test]
    fn parses_every_section() {
        let plan = parse_plan(PLAN);
        assert_eq!(plan.goal, "Usuarios pagan.");
        assert_eq!(plan.acceptance.env, "qa");
        assert_eq!(plan.acceptance.url, "https://qa.example.test");
        assert_eq!(plan.acceptance.branch, "qa");
        assert_eq!(plan.acceptance.target, "main");
        assert!((plan.acceptance.wip - 2.0).abs() < f64::EPSILON);
        assert_eq!(plan.slices.len(), 2);
        assert_eq!(plan.slices[0].id, "S1");
        assert_eq!(plan.slices[0].spec, "specs/a/spec.md");
        assert_eq!(plan.slices[0].commit, "abcd123");
        assert_eq!(plan.slices[1].id, "S2");
        assert_eq!(plan.decisions[0].id, "D1");
        assert!(check_plan(PLAN).is_empty(), "{:?}", check_plan(PLAN));
    }

    #[test]
    fn wip_follows_parse_int() {
        for (input, want) in [
            ("3", 3.0),
            ("0", 1.0),
            ("abc", 1.0),
            ("-2", -2.0),
            ("+4x", 4.0),
            ("1e3", 1.0),
            ("0x10", 1.0),
            ("", 1.0),
        ] {
            assert!((parse_wip(input) - want).abs() < f64::EPSILON, "{input:?}");
        }
    }

    #[test]
    fn a_crlf_acceptance_line_does_not_match_like_in_js() {
        // `.` stops at `\r` and `$` is the end of the line text, so the pin skips such a line.
        let plan = parse_plan(&PLAN.replace('\n', "\r\n"));
        assert_eq!(plan.acceptance.branch, "");
    }

    #[test]
    fn check_reports_the_pin_findings() {
        let text = "## Objetivo\n\n## Slices\n\n| ID | Actor |\n|---|---|\n| S1 | todo el backend de pagos |\n| S1 | sin flecha |\n| X | a → b |\n";
        let messages: Vec<String> = check_plan(text).into_iter().map(|f| f.message).collect();
        assert_eq!(
            messages,
            [
                "falta la sección Objetivo",
                "falta la sección Aceptación",
                "S1: slice horizontal (una sola capa)",
                "S1: ID duplicado",
                "S1: debe ser \"actor → resultado\"",
                "X: el ID debe ser S<n>",
            ]
        );
    }

    #[test]
    fn the_word_limit_applies() {
        let text = format!("{PLAN}\n{}", "palabra ".repeat(1300));
        assert!(
            check_plan(&text)
                .iter()
                .any(|f| f.message.contains("el plan cabe en una página"))
        );
    }

    // Divergence: master-plan-heading
    #[test]
    fn headings_lose_accents_and_backticks() {
        let sections = sections("## `Aceptación`\nx\n## SLICES \ny\n");
        assert_eq!(sections[0].0, "aceptacion");
        assert_eq!(sections[1].0, "slices");
    }

    #[test]
    fn is_slice_id_is_s_n() {
        assert!(is_slice_id("S1") && is_slice_id("S10"));
        assert!(
            !is_slice_id("S0") && !is_slice_id("S") && !is_slice_id("s1") && !is_slice_id("S1a")
        );
    }

    #[test]
    fn the_static_patterns_compile() {
        assert!(BULLET.is_some() && URL.is_some() && HORIZONTAL.is_some());
        assert!(TRAILING_DASHES.is_some());
        assert!(HORIZONTAL.as_ref().expect("regex").is_match("All the API"));
    }
}
