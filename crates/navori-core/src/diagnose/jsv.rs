//! Small builders for the JSON values the doctor report is made of.

use crate::js_json::{JsObject, JsValue};

/// A string value.
pub(crate) fn text(value: &str) -> JsValue {
    JsValue::string(value)
}

/// An object with `entries` in order.
pub(crate) fn object(entries: Vec<(&str, JsValue)>) -> JsValue {
    let mut out = JsObject::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    JsValue::Object(out)
}

/// An array of strings.
pub(crate) fn strings(items: &[String]) -> JsValue {
    JsValue::Array(items.iter().map(|item| text(item)).collect())
}

/// `member(value, key)`.
pub(crate) fn get<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

/// `value[key]` when it is a string.
pub(crate) fn get_text(value: &JsValue, key: &str) -> Option<String> {
    match get(value, key)? {
        JsValue::String(text) => text.to_rust(),
        _ => None,
    }
}

/// Sorts as JS `Array.prototype.sort()` does: by UTF-16 code units.
pub(crate) fn js_sort(items: &mut [String]) {
    items.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

#[cfg(test)]
mod tests {
    use super::js_sort;

    // Covers: R73
    #[test]
    fn js_sort_orders_by_utf16_units_not_by_code_points() {
        let mut ids: Vec<String> = ["b", "Z", "a", "\u{ff5e}", "\u{1f600}", "A"]
            .map(String::from)
            .to_vec();
        js_sort(&mut ids);
        // Upper case first; a non-BMP char (surrogates D83D DE00) sorts before U+FF5E.
        assert_eq!(ids, ["A", "Z", "a", "b", "\u{1f600}", "\u{ff5e}"]);
    }
}
