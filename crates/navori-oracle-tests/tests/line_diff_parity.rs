//! `navori_core::diff::format_line_diff` against the real `formatLineDiff` (spec 0067 M3): the TS
//! cases and generated texts must give the same diff byte for byte, once the TS's colors are
//! stripped (Rust prints plain text; the CLI paints only the clack glyphs).

mod support;

use navori_core::diff::format_line_diff;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::json;
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const d = await import({:?});",
        cli_module("lib/primitives/diff.ts")
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "return d.formatLineDiff(request.current, request.proposed).replace(/\\u001b\\[[0-9;]*m/g, '');",
);

fn ts(current: Option<&str>, proposed: Option<&str>) -> Result<String, String> {
    let reply = NODE.ask(&json!({ "current": current, "proposed": proposed }))?;
    reply
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("not a string: {reply}"))
}

#[test]
fn the_ts_test_cases_match() {
    let cases: [(Option<&str>, Option<&str>); 7] = [
        (Some("a\nb"), Some("a\nb")),
        (Some("old"), Some("new")),
        (None, None),
        (None, Some("x")),
        (Some("y"), None),
        (Some("a\nb\nc"), Some("a")),
        (Some("a"), Some("a\nb\n")),
    ];
    for (current, proposed) in cases {
        assert_eq!(
            ts(current, proposed).as_deref(),
            Ok(format_line_diff(current, proposed).as_str()),
            "{current:?} / {proposed:?}"
        );
    }
}

fn text() -> BoxedStrategy<Option<String>> {
    let line = prop::sample::select(vec![
        "",
        " ",
        "a",
        "b",
        "- a",
        "+ b",
        "\ttab",
        "é😀",
        "x\r",
        "<!-- x -->",
    ]);
    prop_oneof![
        1 => Just(None),
        6 => prop::collection::vec(line, 0..6).prop_map(|lines| Some(lines.join("\n"))),
    ]
    .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn format_line_diff_matches_diff_ts(current in text(), proposed in text()) {
        let ts = ts(current.as_deref(), proposed.as_deref()).map_err(TestCaseError::fail)?;
        prop_assert_eq!(ts, format_line_diff(current.as_deref(), proposed.as_deref()));
    }
}
