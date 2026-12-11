//! The write half of `navori configure` (`persist` in `commands/configure.ts`): the raw config
//! text with one key set or dropped, validated and re-stamped as `writeConfig` does.

use crate::config::{Delegate, write_config};
use crate::js_json::{self, JsValue};

/// One edit of the raw config object.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit<'a> {
    /// `raw[key] = value`: an existing key keeps its position, a new one goes last.
    Set(&'a str, JsValue),
    /// `delete raw[key]`.
    Unset(&'a str),
}

/// `persist(path, raw)` over the file's `text`: `JSON.parse`, the edit, `delete next.$schema`,
/// then `writeConfig`. Returns the text to write.
///
/// # Errors
/// [`Delegate::Json`] when `text` is not a JSON object the port models (a BOM included: the TS's
/// `JSON.parse` throws on it); [`Delegate::Schema`] when `writeConfig` would throw.
pub fn persist(text: &str, edit: Edit<'_>) -> Result<String, Delegate> {
    let Some(JsValue::Object(mut raw)) = js_json::parse(text) else {
        return Err(Delegate::Json);
    };
    match edit {
        Edit::Set(key, value) => raw.insert(key, value),
        Edit::Unset(key) => raw.remove(key),
    }
    raw.remove("$schema");
    write_config(&raw)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;

    const BASE: &str = r#"{"name":"x","preset":"custom","engines":["claude"],"language":"en"}"#;

    #[test]
    fn set_stamps_the_schema() {
        let text = persist(BASE, Edit::Set("branchBase", JsValue::string("dev"))).expect("persist");
        assert!(text.starts_with("{\n  \"$schema\": \""), "{text}");
        assert!(text.contains("\"branchBase\": \"dev\""), "{text}");
        assert!(text.ends_with("}\n"));
    }

    #[test]
    fn unset_drops_the_key() {
        let with = persist(BASE, Edit::Set("workspace", JsValue::string("w"))).expect("persist");
        assert!(with.contains("\"workspace\": \"w\""));
        let without = persist(&with, Edit::Unset("workspace")).expect("persist");
        assert!(!without.contains("workspace"), "{without}");
    }

    #[test]
    fn a_bom_or_a_non_object_is_the_tss() {
        assert_eq!(persist("\u{feff}{}", Edit::Unset("a")), Err(Delegate::Json));
        assert_eq!(persist("[]", Edit::Unset("a")), Err(Delegate::Json));
    }
}
