//! `navori_core::render::doc_budget` against `lib/assets/doc-budgets.ts` and
//! `lib/diagnose/health.ts` (spec 0058 M8): the ceiling tables are the TS's, and
//! `measureDocBudget` agrees on documents of budgeted, computed and unknown blocks, nested
//! blocks, list rows and Unicode whitespace.

mod support;

use navori_core::render::doc_budget::{CEILINGS, COMPUTED, measure_doc_budget};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const b = await import({:?});\nconst h = await import({:?});",
        cli_module("lib/assets/doc-budgets.ts"),
        cli_module("lib/diagnose/health.ts"),
    )
}

/// Ceilings spec 0076 raised after the legacy pin (`doc-budget-ceilings-0076`).
const RAISED_0076: [(&str, u32); 2] = [("orquestacion", 885), ("planificacion", 472)];

static NODE: Shared = Shared::new(
    prelude,
    "if (request.op === 'tables') return { ceilings: b.managedBlockCeilings(), computed: b.COMPUTED_BLOCK_FORMULAS };\n\
     const m = h.measureDocBudget(request.content);\n\
     return [m.managedWords, m.unbudgetedWords, m.ceiling, m.overBy];",
);

/// The Rust tables equal `managedBlockCeilings()` and `COMPUTED_BLOCK_FORMULAS`.
// Divergence: doc-budget-ceilings-0076
#[test]
fn ceiling_tables_match_the_ts() -> Result<(), String> {
    let ts = NODE.ask(&json!({ "op": "tables" }))?;
    let ceilings: serde_json::Map<String, Value> = CEILINGS
        .iter()
        .map(|(id, c)| ((*id).to_owned(), json!(c)))
        .collect();
    let computed: serde_json::Map<String, Value> = COMPUTED
        .iter()
        .map(|(id, base, per_row)| ((*id).to_owned(), json!({ "base": base, "perRow": per_row })))
        .collect();
    // Divergence `doc-budget-ceilings-0076`: spec 0076 raised two doctrine ceilings after the pin.
    let mut ts_ceilings = ts["ceilings"].clone();
    if support::declared("doc-budget-ceilings-0076") {
        for (id, ceiling) in RAISED_0076 {
            ts_ceilings[id] = json!(ceiling);
        }
    }
    if ts_ceilings != Value::Object(ceilings) {
        return Err(format!(
            "CEILINGS drifted; managedBlockCeilings() is {}",
            ts["ceilings"]
        ));
    }
    if ts["computed"] != Value::Object(computed) {
        return Err(format!(
            "COMPUTED drifted; COMPUTED_BLOCK_FORMULAS is {}",
            ts["computed"]
        ));
    }
    Ok(())
}

fn word() -> BoxedStrategy<String> {
    prop::sample::select(vec![
        "palabra",
        "- item",
        "x",
        "\u{a0}",
        "\u{feff}",
        "\u{2028}",
        "\t",
        "",
        "ñandú",
        "\n",
        // Render syntax `countWords` skips (#1520), and comments it must not.
        "<!-- navori:if sdd -->",
        "<!-- /navori:if -->",
        "<!--navori:x",
        "<!--",
        "-->",
        "<!-- otro -->",
    ])
    .prop_map(str::to_owned)
    .boxed()
}

fn body() -> BoxedStrategy<String> {
    prop::collection::vec(word(), 0..30)
        .prop_map(|words| words.join(" "))
        .boxed()
}

fn block(id: String, inner: String) -> String {
    format!(
        "<!-- navori:managed id=\"{id}\" hash=\"00000000\" version=\"0.1.0\" source=\"@navori/core\" -->\n{inner}\n<!-- /navori:managed id=\"{id}\" -->\n"
    )
}

fn document() -> BoxedStrategy<String> {
    let id = prop::sample::select(vec![
        "orquestacion",
        "tipado-fuerte",
        "contexto-proyecto",
        "agentes-disponibles",
        "desconocido",
        "navori-agents",
    ]);
    let piece =
        (id, body(), prop::option::of(body()), body()).prop_map(|(id, inner, nested, after)| {
            let inner = match nested {
                Some(text) => format!("{inner}\n{}", block("tipado-fuerte".to_owned(), text)),
                None => inner,
            };
            format!("{}{after}\n", block(id.to_owned(), inner))
        });
    (body(), prop::collection::vec(piece, 0..5))
        .prop_map(|(head, pieces)| format!("{head}\n{}", pieces.concat()))
        .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn measure_matches_the_ts(content in document()) {
        let ts = NODE.ask(&json!({ "content": content })).map_err(TestCaseError::fail)?;
        let rust = measure_doc_budget(&content);
        // Divergence `doc-budget-ceilings-0076`: a raised block changes only ceiling and overBy.
        let raised = support::declared("doc-budget-ceilings-0076")
            && RAISED_0076.iter().any(|(id, _)| content.contains(&format!("id=\"{id}\"")));
        if raised {
            prop_assert_eq!(
                (ts[0].clone(), ts[1].clone()),
                (json!(rust.managed_words), json!(rust.unbudgeted_words)),
                "{}",
                content
            );
            return Ok(());
        }
        prop_assert_eq!(
            ts,
            json!([rust.managed_words, rust.unbudgeted_words, rust.ceiling, rust.over_by]),
            "{}",
            content
        );
    }
}
