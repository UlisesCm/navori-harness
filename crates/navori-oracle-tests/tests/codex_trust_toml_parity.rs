//! `read_home_config` (the `toml` crate behind render, doctor and status) against the real
//! `readCodexTrustState` (`smol-toml`, frozen TS), over the machine-global `config.toml` shapes
//! that decide the project's trust, and so exit code 2 of `doctor` and `status`.
//!
//! The contract: for every input Rust answers exactly what the TS answers, except three classes
//! `smol-toml` takes and the `toml` crate rejects, which Rust reads as absent (untrusted, the safe
//! direction) and which `divergences.json` declares. Dates, dotted and quoted keys, duplicate
//! tables, inline tables, invalid syntax, a BOM and non-UTF-8 bytes are all in the corpus. The
//! unsafe direction (Rust trusts what the TS does not) must never appear.
//!
//! Also pins the constants Codex health copies from the TS.

mod support;

use std::path::PathBuf;
use std::sync::LazyLock;

use navori_core::diagnose::codex_health::LAST_VERIFIED_CODEX_VERSION;
use navori_core::js_json;
use navori_core::render::codex_hooks::{codex_hook_command, codex_hook_hash, resolve_codex_hooks};
use navori_core::render::codex_trust::{read_home_config, trust_state_from};
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const t = await import({:?}); const h = await import({:?}); const d = await import({:?});",
        cli_module("lib/codex/trust.ts"),
        cli_module("engines/codex/hook-registrations.ts"),
        cli_module("commands/doctor.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "if (request.version) return d.lastVerifiedCodexVersion();\n\
     const hooks = h.resolveCodexHooks({}, []);\n\
     const s = t.readCodexTrustState(request.root, request.toml, hooks, { codexHomeConfigPath: request.home });\n\
     return { projectTrusted: s.projectTrusted, hooks: s.hooks.map((x) => [x.key, x.status]) };",
);

static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
    std::env::temp_dir().join(format!("navori-codex-toml-parity-{}", std::process::id()))
});

/// The quoted form TOML and JSON share for the strings used here.
fn quoted(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The snake-case event name of the hooks a default config registers.
fn snake(event: &str) -> String {
    event.chars().fold(String::new(), |mut out, ch| {
        if ch.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
        out
    })
}

/// The project under test: a root with a space, an accent and a character outside the BMP.
struct Project {
    root: String,
    toml: String,
    /// `(state key, right hash)` of every hook a default config registers.
    hooks: Vec<(String, String)>,
}

fn project() -> Result<Project, String> {
    let root = format!("{}/repo é 😀", DIR.display());
    let toml = format!("{root}/.codex/config.toml");
    let config = js_json::parse("{}").ok_or("config")?;
    let hooks = resolve_codex_hooks(&config, &[]).ok_or("hooks")?;
    let mut groups: Vec<(String, usize)> = Vec::new();
    let mut out = Vec::new();
    for hook in &hooks {
        let group = match groups.iter_mut().find(|(event, _)| *event == hook.event) {
            Some((_, count)) => {
                *count += 1;
                *count - 1
            }
            None => {
                groups.push((hook.event.clone(), 1));
                0
            }
        };
        let key = format!("{toml}:{}:{group}:0", snake(&hook.event));
        let hash = codex_hook_hash(hook, &codex_hook_command(hook, "")).ok_or("hash")?;
        out.push((key, hash));
    }
    Ok(Project {
        root,
        toml,
        hooks: out,
    })
}

/// How the same trust facts are spelled.
#[derive(Clone, Copy)]
enum Form {
    /// `[projects."R"]` and `[hooks.state."K"]` tables.
    Headers,
    /// Dotted keys at the root: `projects."R".trust_level = ...`.
    Dotted,
    /// Inline tables: `projects = { "R" = { trust_level = ... } }`.
    Inline,
    /// Quoted segments and literal-string keys.
    QuotedKeys,
}

fn base(project: &Project, form: Form) -> String {
    let (root, mut out) = (quoted(&project.root), String::new());
    match form {
        Form::Headers => {
            out.push_str(&format!("[projects.{root}]\ntrust_level = \"trusted\"\n\n"));
            for (key, hash) in &project.hooks {
                out.push_str(&format!(
                    "[hooks.state.{}]\ntrusted_hash = {}\n\n",
                    quoted(key),
                    quoted(hash)
                ));
            }
        }
        Form::Dotted => {
            out.push_str(&format!("projects.{root}.trust_level = \"trusted\"\n"));
            for (key, hash) in &project.hooks {
                out.push_str(&format!(
                    "hooks.state.{}.trusted_hash = {}\n",
                    quoted(key),
                    quoted(hash)
                ));
            }
        }
        Form::Inline => {
            out.push_str(&format!(
                "projects = {{ {root} = {{ trust_level = \"trusted\" }} }}\n"
            ));
            let states: Vec<String> = project
                .hooks
                .iter()
                .map(|(key, hash)| {
                    format!("{} = {{ trusted_hash = {} }}", quoted(key), quoted(hash))
                })
                .collect();
            out.push_str(&format!("[hooks]\nstate = {{ {} }}\n", states.join(", ")));
        }
        Form::QuotedKeys => {
            out.push_str(&format!(
                "[\"projects\".{root}]\n\"trust_level\" = 'trusted'\n\n"
            ));
            for (key, hash) in &project.hooks {
                out.push_str(&format!(
                    "[ \"hooks\" . \"state\" . {} ]\n'trusted_hash' = '{hash}'\n\n",
                    quoted(key)
                ));
            }
        }
    }
    out
}

/// One input: a name and its bytes.
struct Input {
    name: String,
    bytes: Vec<u8>,
}

fn text(name: &str, body: String) -> Input {
    Input {
        name: name.to_owned(),
        bytes: body.into_bytes(),
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "one corpus, one line per input class"
)]
fn corpus(project: &Project) -> Vec<Input> {
    let headers = base(project, Form::Headers);
    let mut inputs = Vec::new();
    for (name, form) in [
        ("headers", Form::Headers),
        ("dotted-keys", Form::Dotted),
        ("inline-tables", Form::Inline),
        ("quoted-and-literal-keys", Form::QuotedKeys),
    ] {
        inputs.push(text(name, base(project, form)));
    }
    // Extra content around the trust facts: only a parse that differs flips them.
    let with = |name: &str, extra: &str| text(name, format!("{extra}\n{headers}"));
    let after = |name: &str, extra: &str| text(name, format!("{headers}\n{extra}\n"));
    inputs.extend([
        // Dates and times.
        after(
            "dates",
            "[d]\na = 1979-05-27T07:32:00Z\nb = 1979-05-27T00:32:00-07:00\nc = 1979-05-27\nd = 07:32:00\ne = 1979-05-27 07:32:00\nf = 1979-05-27T07:32:00.999999",
        ),
        after("date-impossible-day", "[d]\na = 2021-02-30"),
        after("date-month-13", "[d]\na = 1979-13-27"),
        after("time-hour-25", "[d]\na = 25:00:00"),
        after("time-without-seconds", "[d]\na = 07:32"),
        after("datetime-lowercase", "[d]\na = 1979-05-27t07:32:00z"),
        // Keys.
        after("dotted-extra", "[d]\na.b.c = 1\na.b.d = 2"),
        after("dotted-conflict", "[d]\na.b = 1\na.b.c = 2"),
        after("dotted-then-header", "[d]\na.b = 1\n[d.a]\nc = 2"),
        after("empty-key", "[d]\n\"\" = 1"),
        after("key-with-dot", "[d]\n\"a.b\" = 1"),
        after("unicode-bare-key", "[d]\nключ = 1"),
        after("bare-key-digits", "[d]\n1234 = 1"),
        after("space-around-dots", "[d]\na . b = 1"),
        after("dotted-after-subtable", "[d.e]\nx = 1\n[d]\ny = 2"),
        // Duplicates.
        after("duplicate-table", "[d]\nx = 1\n[d]\ny = 2"),
        after("duplicate-key", "[d]\nx = 1\nx = 2"),
        after("super-table-after", "[d.e]\nx = 1\n[d]\ny = 2"),
        after(
            "duplicate-project-table",
            &format!("[projects.{}]\ntrust_level = \"untrusted\"", quoted(&project.root)),
        ),
        after(
            "duplicate-trust-level",
            "[projects.\"other\"]\ntrust_level = \"trusted\"\ntrust_level = \"untrusted\"",
        ),
        // Inline tables.
        after("inline-table", "[d]\nx = { a = 1, b = { c = 2 } }"),
        after("inline-table-empty", "[d]\nx = {}"),
        after("inline-table-extended", "[d]\nx = { a = 1 }\nx.b = 2"),
        after("inline-table-trailing-comma", "[d]\nx = { a = 1, }"),
        after("inline-table-newline", "[d]\nx = {\n a = 1,\n b = 2\n}"),
        after("inline-table-duplicate-key", "[d]\nx = { a = 1, a = 2 }"),
        // Arrays and tables of arrays.
        after("array-mixed", "[d]\nx = [1, \"a\", [true]]"),
        after("array-multiline", "[d]\nx = [\n  1, # one\n  2,\n]"),
        after("array-of-tables", "[[d]]\nx = 1\n[[d]]\nx = 2"),
        after("array-then-table", "[[d]]\nx = 1\n[d]\ny = 2"),
        after("table-then-array", "[d]\nx = 1\n[[d]]\ny = 2"),
        // Scalars.
        after("integers", "[d]\na = 1_000\nb = 0xDEAD_beef\nc = 0o755\nd = 0b1101\ne = -17\nf = +0"),
        after("floats", "[d]\na = 1e3\nb = -0.5\nc = inf\nd = -inf\ne = nan\nf = 6.626e-34"),
        after("integer-overflow", "[d]\na = 9223372036854775808"),
        after("integer-underflow", "[d]\na = -9223372036854775809"),
        after("hex-overflow", "[d]\na = 0xFFFFFFFFFFFFFFFF"),
        after("leading-zero", "[d]\na = 01"),
        after("float-no-digit-after-dot", "[d]\na = 1."),
        after("float-underscore-edge", "[d]\na = 1__0"),
        after("bare-word-value", "[d]\na = nope"),
        // Strings.
        after("literal-and-multiline", "[d]\na = 'C:\\path'\nb = \"\"\"\nline\\\n  two\"\"\"\nc = '''raw\n'''"),
        after("escape-unicode", "[d]\na = \"\\u00e9\\U0001F600\""),
        after("escape-lone-surrogate", "[d]\na = \"\\uD800\""),
        after("escape-hex", "[d]\na = \"\\x41\""),
        after("escape-esc", "[d]\na = \"\\e\""),
        after("escape-unknown", "[d]\na = \"\\q\""),
        after("control-char-in-string", "[d]\na = \"\u{1}\""),
        after("del-in-string", "[d]\na = \"\u{7f}\""),
        after("tab-in-string", "[d]\na = \"a\tb\""),
        after("newline-in-basic-string", "[d]\na = \"a\nb\""),
        after("unterminated-string", "[d]\na = 'open"),
        // Syntax.
        text("syntax-bare-equals", "= broken\n".to_owned()),
        after("syntax-unclosed-header", "[d"),
        after("syntax-double-close", "[d]]"),
        after("syntax-missing-value", "[d]\na = "),
        after("syntax-two-on-a-line", "[d]\na = 1 b = 2"),
        after("syntax-unclosed-array", "[d]\na = [1, 2"),
        after("syntax-bare-key-space", "[d]\na b = 1"),
        after("syntax-trailing-comma-array", "[d]\na = [1,,2]"),
        after("syntax-empty-header", "[]"),
        after("syntax-header-trailing-dot", "[d.]"),
        text("syntax-only-garbage", "\u{1}\u{2}\n".to_owned()),
        // Whitespace and encoding.
        text("empty-file", String::new()),
        text("only-comments", "# a\n# b\n".to_owned()),
        text("crlf", headers.replace('\n', "\r\n")),
        text("lone-cr", headers.replace('\n', "\r")),
        text("no-final-newline", headers.trim_end().to_owned()),
        text("bom", format!("\u{feff}{headers}")),
        text("bom-only", "\u{feff}".to_owned()),
        after("nul-in-comment", "# \u{0}"),
        after("del-in-comment", "# \u{7f}"),
        after("control-in-comment", "# \u{1}"),
        after("line-separator-in-comment", "# a\u{2028}b"),
        with("comment-first", "# leading comment"),
        with("table-before", "[a]\nx = 1"),
        // More syntax edges, hunting for what one parser takes and the other rejects.
        after("float-leading-dot", "[d]\na = .5"),
        after("float-plus-leading-dot", "[d]\na = +.5"),
        after("float-trailing-e", "[d]\na = 1e"),
        after("float-dot-e", "[d]\na = 5.e1"),
        after("float-huge-exponent", "[d]\na = 1e400"),
        after("float-inf-upper", "[d]\na = Inf"),
        after("float-plus-nan", "[d]\na = +nan"),
        after("float-positive-exponent", "[d]\na = 0.1e+3"),
        after("int-trailing-underscore", "[d]\na = 1_"),
        after("int-leading-underscore", "[d]\na = _1"),
        after("int-signed-hex", "[d]\na = +0x1"),
        after("int-upper-hex-prefix", "[d]\na = 0X1"),
        after("int-binary-digit-2", "[d]\na = 0b2"),
        after("int-negative-zero", "[d]\na = -0"),
        after("escape-big-codepoint", "[d]\na = \"\\U00110000\""),
        after("escape-short-unicode", "[d]\na = \"\\u12\""),
        after(
            "escape-all-simple",
            "[d]\na = \"\\b\\f\\n\\r\\t\\\"\\\\\"",
        ),
        after(
            "multiline-quotes-at-end",
            "[d]\na = \"\"\"x\"\"\"\"\"",
        ),
        after("multiline-three-quotes-inside", "[d]\na = '''x''''"),
        after(
            "multiline-continuation",
            "[d]\na = \"\"\"a \\\n   b\"\"\"",
        ),
        after(
            "multiline-crlf-inside",
            "[d]\r\na = \"\"\"a\r\nb\"\"\"\r\n",
        ),
        after("key-keyword-true", "[d]\ntrue = 1\ninf = 2\nnan = 3"),
        after("key-looks-like-date", "[d]\n1979-05-27 = 1"),
        after("key-nbsp-space", "[d]\na\u{a0}= 1"),
        after("key-vertical-tab", "[d]\n\u{b}a = 1"),
        after("key-astral-bare", "[d]\n😀 = 1"),
        after("key-astral-quoted", "[d]\n\"😀\" = 1"),
        after("key-quoted-duplicates-bare", "[d]\n\"a\" = 1\na = 2"),
        after("header-empty-quoted", "[\"\"]\nx = 1"),
        after("header-spaces-and-quotes", "[ a . \"b c\" ]\nx = 1"),
        after("header-after-implicit", "[a.b]\n[a]\nx = 1\n[a.c]"),
        after("header-reopen-implicit-twice", "[a.b]\n[a]\n[a]"),
        after(
            "array-static-then-aot",
            "[d]\na = [{x = 1}]\n[[d.a]]\nx = 2",
        ),
        after("array-aot-subtable", "[[d.e]]\nx = 1\n[d.e.f]\ny = 2"),
        after("array-comment-before-comma", "[d]\na = [\n 1 # c\n , 2\n]"),
        after("array-nested-inline", "[d]\na = [{x = [1,2]}, {y = {}}]"),
        after("array-leading-comma", "[d]\na = [,1]"),
        after("array-trailing-comma-multi", "[d]\na = [\n1,\n2,\n]"),
        after("value-with-trailing-comment", "[d]\na = 1 # c\nb = \"x\" # d"),
        after("no-spaces", "[d]\na=1\nb='x'"),
        after("tabs-around", "[d]\n\ta\t=\t1\t"),
        after("comment-without-newline", "[d]\na = 1 # c"),
        after("datetime-space-z", "[d]\na = 1979-05-27 07:32:00 Z"),
        after("datetime-offset-no-colon", "[d]\na = 1979-05-27T07:32:00+0000"),
        after("datetime-long-fraction", "[d]\na = 1979-05-27T07:32:00.1234567890123"),
        after("datetime-leap-second", "[d]\na = 1979-05-27T23:59:60Z"),
        after("datetime-leap-day-invalid", "[d]\na = 2023-02-29"),
        after("datetime-leap-day-valid", "[d]\na = 2024-02-29"),
        after("datetime-year-zero", "[d]\na = 0000-01-01"),
        after("datetime-short-year", "[d]\na = 979-05-27"),
        text(
            "trust-level-multiline-string",
            headers.replace("trust_level = \"trusted\"", "trust_level = \"\"\"trusted\"\"\""),
        ),
        text(
            "trust-level-escaped",
            headers.replace("trust_level = \"trusted\"", "trust_level = \"\\u0074rusted\""),
        ),
        text(
            "project-key-escaped",
            headers.replace('é', "\\u00e9").replace('😀', "\\U0001F600"),
        ),
        text(
            "project-key-literal-string",
            headers.replace(
                &format!("[projects.{}]", quoted(&project.root)),
                &format!("[projects.'{}']", project.root),
            ),
        ),
        text(
            "project-is-array-of-tables",
            "[[projects]]\ntrust_level = \"trusted\"\n".to_owned(),
        ),
        text(
            "hooks-state-key-in-header-with-spaces",
            headers.replace("[hooks.state.", "[ hooks . state . "),
        ),
        // Trust facts of the wrong shape.
        text("trust-level-bool", base(project, Form::Headers).replace("\"trusted\"", "true")),
        text(
            "trust-level-untrusted",
            base(project, Form::Headers).replace("trust_level = \"trusted\"", "trust_level = \"untrusted\""),
        ),
        text(
            "projects-is-a-string",
            "projects = \"x\"\n".to_owned(),
        ),
        text(
            "hooks-state-is-an-array",
            "[hooks]\nstate = [1, 2]\n".to_owned(),
        ),
        text(
            "hash-is-a-number",
            base(project, Form::Headers).replace("trusted_hash = \"sha256:", "trusted_hash = 7\n# \"sha256:"),
        ),
    ]);
    // Raw bytes that are not UTF-8: in a comment, in a string, in a key.
    for (name, tail) in [
        ("invalid-utf8-comment", b"\n# \xff\xfe\n".to_vec()),
        ("invalid-utf8-string", b"\n[d]\na = \"\xff\"\n".to_vec()),
        ("invalid-utf8-key", b"\n[d]\n\xff = 1\n".to_vec()),
        ("invalid-utf8-truncated", b"\n# \xe2\x82".to_vec()),
    ] {
        let mut bytes = headers.clone().into_bytes();
        bytes.extend(tail);
        inputs.push(Input {
            name: name.to_owned(),
            bytes,
        });
    }
    inputs
}

/// What the TS answers for the file at `home`.
fn ts(project: &Project, home: &str) -> Result<Value, String> {
    NODE.ask(&json!({ "root": project.root, "toml": project.toml, "home": home }))
}

/// What Rust answers.
fn rust(project: &Project, home: &str) -> Result<Value, String> {
    let table = read_home_config(std::path::Path::new(home));
    let config = js_json::parse("{}").ok_or("config")?;
    let hooks = resolve_codex_hooks(&config, &[]).ok_or("hooks")?;
    let state = trust_state_from(table.as_ref(), &project.root, &project.toml, &hooks, "")
        .ok_or("trust state")?;
    Ok(json!({
        "projectTrusted": state.project_trusted,
        "hooks": state.hooks.iter().map(|h| json!([h.key, h.status.as_str()])).collect::<Vec<_>>(),
    }))
}

/// Inputs `smol-toml` takes and the `toml` crate rejects (impossible dates, an overflowing
/// float). Rust reads them as absent, so untrusted where the TS says trusted. Declared
/// in `divergences.json` as `codex-home-config-unparsed-is-untrusted` (#2081).
const FAIL_CLOSED: [&str; 3] = [
    "date-impossible-day",
    "datetime-leap-day-invalid",
    "float-huge-exponent",
];

// Covers: R66
// Divergence: codex-home-config-unparsed-is-untrusted
#[test]
fn rust_agrees_with_smol_toml_or_fails_closed_on_every_input() -> Result<(), String> {
    assert!(support::declared("codex-home-config-unparsed-is-untrusted"));
    let project = project()?;
    std::fs::create_dir_all(&*DIR).map_err(|e| e.to_string())?;
    let home = DIR.join("config.toml").display().to_string();
    let mut wrong = Vec::new();
    let mut declared = Vec::new();
    for input in corpus(&project) {
        std::fs::write(&home, &input.bytes).map_err(|e| e.to_string())?;
        let expected = ts(&project, &home)?;
        let actual = rust(&project, &home)?;
        if actual == expected {
            continue;
        }
        let closed = actual["projectTrusted"] == json!(false)
            && actual["hooks"]
                .as_array()
                .is_some_and(|hooks| hooks.iter().all(|h| h[1] == json!("Untrusted")));
        if closed && FAIL_CLOSED.contains(&input.name.as_str()) {
            declared.push(input.name);
        } else {
            wrong.push(format!(
                "{}: ts trusted={} rust trusted={}",
                input.name, expected["projectTrusted"], actual["projectTrusted"]
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "Rust answers differently from smol-toml:\n{}",
        wrong.join("\n")
    );
    declared.sort();
    assert_eq!(
        declared, FAIL_CLOSED,
        "the declared fail-closed classes drifted"
    );
    Ok(())
}

// Covers: R66
#[test]
fn absent_and_unreadable_files_are_untrusted_in_both() -> Result<(), String> {
    let project = project()?;
    std::fs::create_dir_all(&*DIR).map_err(|e| e.to_string())?;
    let missing = DIR.join("missing.toml").display().to_string();
    let directory = DIR.join("a-directory");
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    for home in [missing, directory.display().to_string()] {
        let expected = ts(&project, &home)?;
        assert_eq!(expected["projectTrusted"], json!(false));
        assert_eq!(rust(&project, &home)?, expected);
    }
    Ok(())
}

// Covers: R66
#[test]
fn last_verified_codex_version_matches_the_ts() {
    assert_eq!(
        NODE.ask(&json!({ "version": true })),
        Ok(json!(LAST_VERIFIED_CODEX_VERSION))
    );
}
