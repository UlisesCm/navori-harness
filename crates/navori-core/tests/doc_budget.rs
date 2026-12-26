//! The ceilings `measure_doc_budget` applies: computed blocks, `ceiling` and `over_by`.
//! Expectations derive from the tables, so changing a ceiling needs no edit here.

use navori_core::render::doc_budget::{CEILINGS, COMPUTED, measure_doc_budget};

fn block(id: &str, body: &str) -> String {
    format!(
        "<!-- navori:managed id=\"{id}\" hash=\"00000000\" -->\n{body}\n<!-- /navori:managed id=\"{id}\" -->\n"
    )
}

fn rows(count: usize) -> String {
    vec!["- row"; count].join("\n")
}

fn ceiling_of(id: &str) -> Result<usize, String> {
    CEILINGS
        .iter()
        .find(|(block, _)| *block == id)
        .map(|(_, ceiling)| *ceiling)
        .ok_or_else(|| format!("{id} has no row in CEILINGS"))
}

#[test]
fn computed_ceilings_scale_with_the_rows() {
    for (id, base, per_row) in COMPUTED {
        for count in [0, 3] {
            let measured = measure_doc_budget(&block(id, &rows(count)));
            assert_eq!(measured.ceiling, base + per_row * count, "{id}");
            assert_eq!(measured.unbudgeted_words, 0, "{id}");
        }
        assert!(CEILINGS.iter().all(|(block, _)| *block != id), "{id}");
    }
}

#[test]
fn only_top_level_list_lines_count_as_rows() {
    for (id, base, per_row) in COMPUTED {
        let measured = measure_doc_budget(&block(id, "- a\n  - nested\n-c\n* d\n- b"));
        assert_eq!(measured.ceiling, base + per_row * 2, "{id}");
    }
}

#[test]
fn computed_ceilings_are_generous_enough_for_real_consumer_configs() {
    let project = measure_doc_budget(&block("contexto-proyecto", &rows(9)));
    assert!(project.ceiling > 335, "{}", project.ceiling);
    let agents = measure_doc_budget(&block("agentes-disponibles", &rows(6)));
    assert!(agents.ceiling > 210, "{}", agents.ceiling);
}

#[test]
fn over_by_counts_only_the_budgeted_words_past_the_ceiling() -> Result<(), String> {
    let ceiling = ceiling_of("tipado-fuerte")?;
    let unknown = block("unknown", "outside the budget");

    let within = measure_doc_budget(&(block("tipado-fuerte", "word") + &unknown));
    assert_eq!(within.ceiling, ceiling);
    assert_eq!(within.unbudgeted_words, 3);
    assert_eq!(within.over_by, 0);

    let long = vec!["word"; ceiling + 7].join(" ");
    let over = measure_doc_budget(&(block("tipado-fuerte", &long) + &unknown));
    assert_eq!(over.managed_words, ceiling + 7 + 3);
    assert_eq!(over.over_by, 7);
    Ok(())
}

#[test]
fn ceiling_sums_every_budgeted_block() -> Result<(), String> {
    let document = block("tipado-fuerte", "a") + &block("navori-agents", "b");
    let measured = measure_doc_budget(&document);
    assert_eq!(
        measured.ceiling,
        ceiling_of("tipado-fuerte")? + ceiling_of("navori-agents")?
    );
    Ok(())
}
