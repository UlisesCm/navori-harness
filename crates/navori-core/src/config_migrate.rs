//! `migrateRetiredConfigKeys` (`lib/config/config.ts:190`): the repair `configure migrate` runs
//! over the raw config object, bypassing `readConfig` (whose retired-key check aborts on exactly
//! the configs this repairs). The table is [`crate::config::RETIRED`], the one `readConfig`'s
//! check already reads, so the two cannot drift.

use crate::config::{RETIRED, ROLE_SECTIONS, Retired};
use crate::js_json::{JsObject, JsValue};

/// `RetiredKeyRename`: `from` retired path onto `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    /// `<section>.<retiredKey>`.
    pub from: String,
    /// `<section>.<replacement>`.
    pub to: String,
}

/// One retired key that competes for a target.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// `<section>.<retiredKey>`.
    pub path: String,
    /// Its value in the file.
    pub value: JsValue,
}

/// `RetiredKeyDecision`: several retired keys with different values land on `target`.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    /// `<section>.<replacement>`, the key a choice is filed under.
    pub target: String,
    /// The competing keys, in table order.
    pub candidates: Vec<Candidate>,
}

/// `RetiredKeyMigration`.
#[derive(Debug, Clone, PartialEq)]
pub struct Migration {
    /// The repaired object (`{}` when the input was not an object, which callers never pass).
    pub config: JsObject,
    /// Keys renamed onto their replacement.
    pub renamed: Vec<Rename>,
    /// Keys dropped because the replacement was already set.
    pub dropped: Vec<Rename>,
    /// Collisions nobody decided.
    pub decisions: Vec<Decision>,
    /// Keys retired without a replacement, deleted outright (`<section>.<key>`).
    pub removed: Vec<String>,
}

impl Migration {
    /// `renamed.length + dropped.length + removed.length`: what the plan lists and the sweep counts.
    #[must_use]
    pub fn changes(&self) -> usize {
        self.renamed.len() + self.dropped.len() + self.removed.len()
    }
}

/// `{ ...object }`: own properties copied in JS enumeration order (array indices first).
fn spread(object: &JsObject) -> JsObject {
    let mut copy = JsObject::new();
    for (key, value) in object.ordered() {
        copy.insert(key.clone(), value.clone());
    }
    copy
}

/// `JSON.stringify(value)`, the equality `migrateRetiredConfigKeys` uses to tell two values apart.
fn fingerprint(value: &JsValue) -> Option<String> {
    value.stringify(None)
}

struct Entry {
    key: &'static str,
    path: String,
    value: JsValue,
}

/// `migrateRetiredConfigKeys(raw, choices)` over the production table; `choices` maps a
/// fully-qualified target (`models.scout`) to the value that wins, and is only read for a target
/// that is actually ambiguous. The input is not mutated.
#[must_use]
pub fn migrate_retired_config_keys(raw: &JsObject, choices: &[(String, JsValue)]) -> Migration {
    migrate_with(raw, choices, RETIRED)
}

fn migrate_with(raw: &JsObject, choices: &[(String, JsValue)], retired: &[Retired]) -> Migration {
    let mut out = Migration {
        config: spread(raw),
        renamed: Vec::new(),
        dropped: Vec::new(),
        decisions: Vec::new(),
        removed: Vec::new(),
    };
    for section in ROLE_SECTIONS {
        let Some(JsValue::Object(current)) = out.config.get(section) else {
            continue;
        };
        let mut next = spread(current);
        // `byReplacement`: a Map, so groups come out in the order their first key was met.
        let mut groups: Vec<(&'static str, Vec<Entry>)> = Vec::new();
        for r in retired {
            if r.only.is_some_and(|only| only != section) {
                continue;
            }
            let Some(value) = next.get(r.key).cloned() else {
                continue;
            };
            let Some(replacement) = r.replacement else {
                out.removed.push(format!("{section}.{}", r.key));
                next.remove(r.key);
                continue;
            };
            let entry = Entry {
                key: r.key,
                path: format!("{section}.{}", r.key),
                value,
            };
            match groups.iter_mut().find(|(name, _)| *name == replacement) {
                Some((_, entries)) => entries.push(entry),
                None => groups.push((replacement, vec![entry])),
            }
        }
        for (replacement, entries) in groups {
            let target = format!("{section}.{replacement}");
            if next.has(replacement) {
                for entry in &entries {
                    out.dropped.push(Rename {
                        from: entry.path.clone(),
                        to: target.clone(),
                    });
                    next.remove(entry.key);
                }
                continue;
            }
            let first = fingerprint(&entries[0].value);
            let ambiguous =
                entries.len() > 1 && !entries.iter().all(|e| fingerprint(&e.value) == first);
            let choice = choices
                .iter()
                .find(|(name, _)| *name == target)
                .map(|(_, value)| value);
            if ambiguous && choice.is_none() {
                out.decisions.push(Decision {
                    target,
                    candidates: entries
                        .into_iter()
                        .map(|e| Candidate {
                            path: e.path,
                            value: e.value,
                        })
                        .collect(),
                });
                continue;
            }
            let value = match (ambiguous, choice) {
                (true, Some(choice)) => choice.clone(),
                _ => entries[0].value.clone(),
            };
            // Appended after the keys that remain: `delete` + assignment, never in place.
            next.insert(replacement, value);
            for entry in &entries {
                out.renamed.push(Rename {
                    from: entry.path.clone(),
                    to: target.clone(),
                });
                next.remove(entry.key);
            }
        }
        out.config.insert(section, JsValue::Object(next));
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use crate::js_json;

    fn object(text: &str) -> JsObject {
        match js_json::parse(text).expect("json") {
            JsValue::Object(object) => object,
            other => panic!("not an object: {other:?}"),
        }
    }

    fn run(text: &str, choices: &[(String, JsValue)]) -> Migration {
        migrate_retired_config_keys(&object(text), choices)
    }

    fn json(migration: &Migration) -> String {
        JsValue::Object(migration.config.clone())
            .stringify(None)
            .expect("stringify")
    }

    /// The `RETIRED_CONFIG_KEYS` literal of the frozen TS, as `(key, replacement, only)`.
    fn ts_table() -> Vec<(String, Option<String>, Option<String>)> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/cli/src/lib/config/config.ts"
        );
        let source = std::fs::read_to_string(path).expect("TS config source");
        let start = source
            .find("export const RETIRED_CONFIG_KEYS")
            .expect("table start");
        let body = &source[start..];
        let body = &body[body.find("= [").expect("open") + 3..];
        let body = &body[..body.find("\n];").expect("close")];
        let code: String = body
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let quoted = |entry: &str, name: &str| -> Option<String> {
            let at = entry.find(&format!("{name}: "))? + name.len() + 2;
            let rest = entry[at..].trim_start_matches('[').trim_start();
            let rest = rest.strip_prefix('"')?;
            Some(rest[..rest.find('"')?].to_owned())
        };
        code.split('{')
            .skip(1)
            .map(|entry| {
                let entry = &entry[..entry.find('}').expect("entry end")];
                (
                    quoted(entry, "key").expect("key"),
                    quoted(entry, "replacement"),
                    quoted(entry, "sections"),
                )
            })
            .collect()
    }

    #[test]
    fn migrate_retired_table_matches_the_ts_list() {
        let rust: Vec<(String, Option<String>, Option<String>)> = RETIRED
            .iter()
            .map(|r| {
                (
                    r.key.to_owned(),
                    r.replacement.map(str::to_owned),
                    r.only.map(str::to_owned),
                )
            })
            .collect();
        assert_eq!(rust, ts_table());
    }

    #[test]
    fn migrate_retired_renames_one_key_and_appends_the_replacement_last() {
        let m = run(
            r#"{"name":"x","models":{"leader":"opus","auditor":"a","z":1,"orchestrator2":2}}"#,
            &[],
        );
        assert_eq!(
            json(&m),
            r#"{"name":"x","models":{"auditor":"a","z":1,"orchestrator2":2,"orchestrator":"opus"}}"#
        );
        assert_eq!(
            m.renamed,
            vec![Rename {
                from: "models.leader".into(),
                to: "models.orchestrator".into()
            }]
        );
        assert!(m.decisions.is_empty() && m.dropped.is_empty() && m.removed.is_empty());
    }

    #[test]
    fn migrate_retired_same_values_merge_and_different_ones_need_a_decision() {
        let same = run(r#"{"models":{"researcher":"s","explorer":"s"}}"#, &[]);
        assert_eq!(json(&same), r#"{"models":{"scout":"s"}}"#);
        assert_eq!(same.renamed.len(), 2);
        // `1` and `1.0` are the same JSON value to `JSON.stringify`.
        let numeric = run(r#"{"effort":{"researcher":1,"explorer":1.0}}"#, &[]);
        assert!(numeric.decisions.is_empty());
        let clash = run(r#"{"models":{"researcher":"a","explorer":"b"}}"#, &[]);
        assert_eq!(clash.decisions.len(), 1);
        assert_eq!(clash.decisions[0].target, "models.scout");
        assert_eq!(clash.decisions[0].candidates[1].path, "models.explorer");
        assert_eq!(
            json(&clash),
            r#"{"models":{"researcher":"a","explorer":"b"}}"#
        );
        let chosen = run(
            r#"{"models":{"researcher":"a","explorer":"b"}}"#,
            &[("models.scout".into(), JsValue::string("c"))],
        );
        assert!(chosen.decisions.is_empty());
        assert_eq!(json(&chosen), r#"{"models":{"scout":"c"}}"#);
    }

    #[test]
    fn migrate_retired_a_choice_is_ignored_unless_the_target_is_ambiguous() {
        let m = run(
            r#"{"models":{"researcher":"a"}}"#,
            &[("models.scout".into(), JsValue::string("zzz"))],
        );
        assert_eq!(json(&m), r#"{"models":{"scout":"a"}}"#);
    }

    #[test]
    fn migrate_retired_an_existing_replacement_wins_and_architect_is_harness_only() {
        let m = run(
            r#"{"harness":{"architect":true,"ticketAudit":true,"auditor":false},"models":{"architect":"opus"},"effort":{"architect":"high"}}"#,
            &[],
        );
        assert_eq!(
            json(&m),
            r#"{"harness":{"auditor":false},"models":{"architect":"opus"},"effort":{"architect":"high"}}"#
        );
        assert_eq!(m.removed, vec!["harness.architect".to_owned()]);
        assert_eq!(m.dropped.len(), 1);
        assert_eq!(m.changes(), 2);
    }

    #[test]
    fn migrate_retired_sections_run_in_harness_models_effort_order() {
        let m = run(
            r#"{"effort":{"leader":"h"},"models":{"leader":"m"},"harness":{"leader":true}}"#,
            &[],
        );
        let froms: Vec<&str> = m.renamed.iter().map(|r| r.from.as_str()).collect();
        assert_eq!(froms, ["harness.leader", "models.leader", "effort.leader"]);
    }

    #[test]
    fn migrate_retired_renames_follow_table_order_not_file_order() {
        let m = run(r#"{"models":{"commitPrPilot":"p","leader":"l"}}"#, &[]);
        let froms: Vec<&str> = m.renamed.iter().map(|r| r.from.as_str()).collect();
        assert_eq!(froms, ["models.leader", "models.commitPrPilot"]);
        assert_eq!(
            json(&m),
            r#"{"models":{"orchestrator":"l","publisher":"p"}}"#
        );
    }

    #[test]
    fn migrate_retired_integer_like_keys_sort_first_like_js() {
        let m = run(r#"{"models":{"b":1,"2":2,"leader":"l","1":3}}"#, &[]);
        assert_eq!(
            json(&m),
            r#"{"models":{"1":3,"2":2,"b":1,"orchestrator":"l"}}"#
        );
    }

    #[test]
    fn migrate_retired_duplicate_keys_keep_the_last_value() {
        let m = run(r#"{"models":{"leader":"a","leader":"b"}}"#, &[]);
        assert_eq!(json(&m), r#"{"models":{"orchestrator":"b"}}"#);
    }

    #[test]
    fn migrate_retired_non_object_sections_are_left_alone() {
        let m = run(r#"{"models":["leader"],"harness":"x","effort":null}"#, &[]);
        assert_eq!(m.changes(), 0);
        assert_eq!(
            json(&m),
            r#"{"models":["leader"],"harness":"x","effort":null}"#
        );
    }
}
