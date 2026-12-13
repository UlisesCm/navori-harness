//! The issue text zod 4 gives for the handoff schemas, for the shapes those schemas use.
//!
//! Callers that print `issues.map(i => `${path}: ${message}`).join("; ")` (the handoff checker, the
//! renderer and `log-review`) need zod's own words when a file is invalid. This module describes a
//! schema as data ([`Schema`]) and lists its issues in zod's order; a value that fails in a way not
//! modelled here is [`issues`]'s `None`, and the caller stops unmodeled instead of guessing.

use crate::js_json::JsValue;

/// A schema in the subset the handoff files use.
pub enum Schema {
    /// `z.string()`, with `.min(1)` when `non_empty`.
    Str { non_empty: bool },
    /// `z.string().regex(..., message)`.
    Regex {
        /// `Some(message)` when the value is a string that fails the pattern check below.
        message: &'static str,
        /// Whether a string is valid.
        valid: fn(&str) -> bool,
    },
    /// `z.enum([...])`.
    Enum(&'static [&'static str]),
    /// `z.number().int()` with optional bounds; `positive` means `> 0`.
    Int {
        /// `.min(n)`.
        min: Option<f64>,
        /// `.max(n)`.
        max: Option<f64>,
        /// `.positive()`.
        positive: bool,
    },
    /// `z.array(item)`.
    Array(Box<Schema>),
    /// `z.object({...})` (strip or passthrough: unknown keys never fail).
    Object(Vec<Field>),
    /// `z.unknown()`.
    Unknown,
}

/// One key of an object schema.
pub struct Field {
    /// The key.
    pub key: &'static str,
    /// Its schema.
    pub schema: Schema,
    /// `.optional()` or `.default(...)`: `undefined` passes.
    pub optional: bool,
}

/// A required key.
#[must_use]
pub const fn required(key: &'static str, schema: Schema) -> Field {
    Field {
        key,
        schema,
        optional: false,
    }
}

/// An optional key.
#[must_use]
pub const fn optional(key: &'static str, schema: Schema) -> Field {
    Field {
        key,
        schema,
        optional: true,
    }
}

fn received(value: &JsValue) -> &'static str {
    match value {
        JsValue::Undefined => "undefined",
        JsValue::Null => "null",
        JsValue::Bool(_) => "boolean",
        JsValue::Number(_) => "number",
        JsValue::String(_) => "string",
        JsValue::Array(_) => "array",
        JsValue::Object(_) => "object",
    }
}

fn mismatch(expected: &str, value: &JsValue) -> String {
    format!(
        "Invalid input: expected {expected}, received {}",
        received(value)
    )
}

/// The `path: message` lines zod reports for `value`, in its order; empty when it parses. `None`
/// for a failure outside the modelled classes (a number that is not finite, a lone surrogate).
#[must_use]
pub fn issues(schema: &Schema, value: &JsValue) -> Option<Vec<String>> {
    let mut out = Vec::new();
    walk(schema, value, &mut Vec::new(), &mut out)?;
    Some(out)
}

fn walk(
    schema: &Schema,
    value: &JsValue,
    path: &mut Vec<String>,
    out: &mut Vec<String>,
) -> Option<()> {
    let at = |path: &[String]| {
        if path.is_empty() {
            "(root)".to_owned()
        } else {
            path.join(".")
        }
    };
    let mut push = |path: &[String], message: String| out.push(format!("{}: {message}", at(path)));
    match schema {
        Schema::Unknown => {}
        Schema::Str { non_empty } => match value {
            JsValue::String(s) => {
                let text = s.to_rust()?;
                if *non_empty && text.is_empty() {
                    push(
                        path,
                        "Too small: expected string to have >=1 characters".to_owned(),
                    );
                }
            }
            other => push(path, mismatch("string", other)),
        },
        Schema::Regex { message, valid } => match value {
            JsValue::String(s) => {
                if !valid(&s.to_rust()?) {
                    push(path, (*message).to_owned());
                }
            }
            other => push(path, mismatch("string", other)),
        },
        Schema::Enum(options) => {
            let hit = matches!(value, JsValue::String(s) if s.to_rust().is_some_and(|t| options.contains(&t.as_str())));
            if !hit {
                let list: Vec<String> = options.iter().map(|o| format!("\"{o}\"")).collect();
                push(
                    path,
                    format!("Invalid option: expected one of {}", list.join("|")),
                );
            }
        }
        Schema::Int { min, max, positive } => match value {
            JsValue::Number(n) if n.is_finite() => {
                if n.fract() != 0.0 {
                    push(
                        path,
                        "Invalid input: expected int, received number".to_owned(),
                    );
                } else if let Some(max) = max.filter(|m| n > m) {
                    push(path, format!("Too big: expected number to be <={max}"));
                } else if let Some(min) = min.filter(|m| n < m) {
                    push(path, format!("Too small: expected number to be >={min}"));
                } else if *positive && *n <= 0.0 {
                    push(path, "Too small: expected number to be >0".to_owned());
                }
            }
            JsValue::Number(_) => return None,
            other => push(path, mismatch("number", other)),
        },
        Schema::Array(item) => match value {
            JsValue::Array(items) => {
                for (index, element) in items.iter().enumerate() {
                    path.push(index.to_string());
                    walk(item, element, path, out)?;
                    path.pop();
                }
            }
            other => push(path, mismatch("array", other)),
        },
        Schema::Object(fields) => match value {
            JsValue::Object(object) => {
                for field in fields {
                    let child = object.get(field.key).unwrap_or(&JsValue::Undefined);
                    if field.optional && matches!(child, JsValue::Undefined) {
                        continue;
                    }
                    path.push(field.key.to_owned());
                    walk(&field.schema, child, path, out)?;
                    path.pop();
                }
            }
            other => push(path, mismatch("object", other)),
        },
    }
    Some(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use crate::js_json;

    fn finding() -> Schema {
        Schema::Object(vec![
            required("category", Schema::Str { non_empty: true }),
            required(
                "severity",
                Schema::Enum(&["critical", "high", "medium", "low"]),
            ),
            required(
                "score",
                Schema::Int {
                    min: Some(0.0),
                    max: Some(100.0),
                    positive: false,
                },
            ),
            required("file", Schema::Str { non_empty: true }),
        ])
    }

    fn parse(text: &str) -> JsValue {
        js_json::parse(text).expect("json")
    }

    #[test]
    fn the_messages_are_zods() {
        let schema = Schema::Object(vec![required(
            "findings",
            Schema::Array(Box::new(finding())),
        )]);
        let value =
            parse(r#"{"findings":[{"category":"c","severity":"urgent","score":120,"file":"f"}]}"#);
        assert_eq!(
            issues(&schema, &value),
            Some(vec![
                "findings.0.severity: Invalid option: expected one of \"critical\"|\"high\"|\"medium\"|\"low\"".to_owned(),
                "findings.0.score: Too big: expected number to be <=100".to_owned(),
            ])
        );
        let missing = parse(r#"{"findings":[{"severity":"low","score":1.5}]}"#);
        assert_eq!(
            issues(&schema, &missing),
            Some(vec![
                "findings.0.category: Invalid input: expected string, received undefined"
                    .to_owned(),
                "findings.0.score: Invalid input: expected int, received number".to_owned(),
                "findings.0.file: Invalid input: expected string, received undefined".to_owned(),
            ])
        );
        assert_eq!(
            issues(&schema, &parse("[]")),
            Some(vec![
                "(root): Invalid input: expected object, received array".to_owned()
            ])
        );
        assert_eq!(issues(&schema, &parse(r#"{"findings":[]}"#)), Some(vec![]));
    }
}
