//! `read_codex_home_config` (the `toml` crate behind Codex health) against the real
//! `readCodexTrustState` (`smol-toml`, frozen TS), over the machine-global `config.toml` shapes
//! that decide the project's trust, and so exit code 2 of `doctor` and `status`.
//!
//! The contract: for every input Rust either delegates (`Unmodeled`, before any output) or answers
//! exactly what the TS answers. Dates, dotted and quoted keys, duplicate tables, inline tables,
//! invalid syntax, a BOM and non-UTF-8 bytes are all in the corpus. Where the two parsers truly
//! disagree Rust must delegate; the cases that must stay native are pinned so that a guard cannot
//! quietly widen into delegating everything.
//!
//! Also pins the constants Codex health copies from the TS.

mod support;

use std::path::PathBuf;
use std::sync::LazyLock;

use navori_core::diagnose::codex_health::{LAST_VERIFIED_CODEX_VERSION, read_codex_home_config};
use navori_core::js_json;
use navori_core::render::codex_hooks::{codex_hook_command, codex_hook_hash, resolve_codex_hooks};
use navori_core::render::codex_trust::trust_state_from;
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

/// One input: a name, its bytes, and whether Rust must answer it natively.
struct Input {
    name: String,
    bytes: Vec<u8>,
    native: bool,
}

fn text(name: &str, body: String, native: bool) -> Input {
    Input {
        name: name.to_owned(),
        bytes: body.into_bytes(),
        native,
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
        inputs.push(text(name, base(project, form), true));
    }
    // Extra content around the trust facts: only a parse that differs flips them.
    let with =
        |name: &str, extra: &str, native: bool| text(name, format!("{extra}\n{headers}"), native);
    let after =
        |name: &str, extra: &str, native: bool| text(name, format!("{headers}\n{extra}\n"), native);
    inputs.extend([
        // Dates and times.
        after(
            "dates",
            "[d]\na = 1979-05-27T07:32:00Z\nb = 1979-05-27T00:32:00-07:00\nc = 1979-05-27\nd = 07:32:00\ne = 1979-05-27 07:32:00\nf = 1979-05-27T07:32:00.999999",
            true,
        ),
        after("date-impossible-day", "[d]\na = 2021-02-30", false),
        after("date-month-13", "[d]\na = 1979-13-27", false),
        after("time-hour-25", "[d]\na = 25:00:00", false),
        after("time-without-seconds", "[d]\na = 07:32", false),
        after("datetime-lowercase", "[d]\na = 1979-05-27t07:32:00z", false),
        // Keys.
        after("dotted-extra", "[d]\na.b.c = 1\na.b.d = 2", true),
        after("dotted-conflict", "[d]\na.b = 1\na.b.c = 2", false),
        after("dotted-then-header", "[d]\na.b = 1\n[d.a]\nc = 2", false),
        after("empty-key", "[d]\n\"\" = 1", true),
        after("key-with-dot", "[d]\n\"a.b\" = 1", true),
        after("unicode-bare-key", "[d]\nключ = 1", false),
        after("bare-key-digits", "[d]\n1234 = 1", true),
        after("space-around-dots", "[d]\na . b = 1", true),
        after("dotted-after-subtable", "[d.e]\nx = 1\n[d]\ny = 2", true),
        // Duplicates.
        after("duplicate-table", "[d]\nx = 1\n[d]\ny = 2", false),
        after("duplicate-key", "[d]\nx = 1\nx = 2", false),
        after("super-table-after", "[d.e]\nx = 1\n[d]\ny = 2", true),
        after(
            "duplicate-project-table",
            &format!("[projects.{}]\ntrust_level = \"untrusted\"", quoted(&project.root)),
            false,
        ),
        after(
            "duplicate-trust-level",
            "[projects.\"other\"]\ntrust_level = \"trusted\"\ntrust_level = \"untrusted\"",
            false,
        ),
        // Inline tables.
        after("inline-table", "[d]\nx = { a = 1, b = { c = 2 } }", true),
        after("inline-table-empty", "[d]\nx = {}", true),
        after("inline-table-extended", "[d]\nx = { a = 1 }\nx.b = 2", false),
        after("inline-table-trailing-comma", "[d]\nx = { a = 1, }", false),
        after("inline-table-newline", "[d]\nx = {\n a = 1,\n b = 2\n}", false),
        after("inline-table-duplicate-key", "[d]\nx = { a = 1, a = 2 }", false),
        // Arrays and tables of arrays.
        after("array-mixed", "[d]\nx = [1, \"a\", [true]]", true),
        after("array-multiline", "[d]\nx = [\n  1, # one\n  2,\n]", true),
        after("array-of-tables", "[[d]]\nx = 1\n[[d]]\nx = 2", true),
        after("array-then-table", "[[d]]\nx = 1\n[d]\ny = 2", false),
        after("table-then-array", "[d]\nx = 1\n[[d]]\ny = 2", false),
        // Scalars.
        after("integers", "[d]\na = 1_000\nb = 0xDEAD_beef\nc = 0o755\nd = 0b1101\ne = -17\nf = +0", true),
        after("floats", "[d]\na = 1e3\nb = -0.5\nc = inf\nd = -inf\ne = nan\nf = 6.626e-34", true),
        after("integer-overflow", "[d]\na = 9223372036854775808", false),
        after("integer-underflow", "[d]\na = -9223372036854775809", false),
        after("hex-overflow", "[d]\na = 0xFFFFFFFFFFFFFFFF", false),
        after("leading-zero", "[d]\na = 01", false),
        after("float-no-digit-after-dot", "[d]\na = 1.", false),
        after("float-underscore-edge", "[d]\na = 1__0", false),
        after("bare-word-value", "[d]\na = nope", false),
        // Strings.
        after("literal-and-multiline", "[d]\na = 'C:\\path'\nb = \"\"\"\nline\\\n  two\"\"\"\nc = '''raw\n'''", true),
        after("escape-unicode", "[d]\na = \"\\u00e9\\U0001F600\"", true),
        after("escape-lone-surrogate", "[d]\na = \"\\uD800\"", false),
        after("escape-hex", "[d]\na = \"\\x41\"", false),
        after("escape-esc", "[d]\na = \"\\e\"", false),
        after("escape-unknown", "[d]\na = \"\\q\"", false),
        after("control-char-in-string", "[d]\na = \"\u{1}\"", false),
        after("del-in-string", "[d]\na = \"\u{7f}\"", false),
        after("tab-in-string", "[d]\na = \"a\tb\"", true),
        after("newline-in-basic-string", "[d]\na = \"a\nb\"", false),
        after("unterminated-string", "[d]\na = 'open", false),
        // Syntax.
        text("syntax-bare-equals", "= broken\n".to_owned(), false),
        after("syntax-unclosed-header", "[d", false),
        after("syntax-double-close", "[d]]", false),
        after("syntax-missing-value", "[d]\na = ", false),
        after("syntax-two-on-a-line", "[d]\na = 1 b = 2", false),
        after("syntax-unclosed-array", "[d]\na = [1, 2", false),
        after("syntax-bare-key-space", "[d]\na b = 1", false),
        after("syntax-trailing-comma-array", "[d]\na = [1,,2]", false),
        after("syntax-empty-header", "[]", false),
        after("syntax-header-trailing-dot", "[d.]", false),
        text("syntax-only-garbage", "\u{1}\u{2}\n".to_owned(), false),
        // Whitespace and encoding.
        text("empty-file", String::new(), true),
        text("only-comments", "# a\n# b\n".to_owned(), true),
        text("crlf", headers.replace('\n', "\r\n"), true),
        text("lone-cr", headers.replace('\n', "\r"), false),
        text("no-final-newline", headers.trim_end().to_owned(), true),
        text("bom", format!("\u{feff}{headers}"), false),
        text("bom-only", "\u{feff}".to_owned(), false),
        after("nul-in-comment", "# \u{0}", false),
        after("del-in-comment", "# \u{7f}", false),
        after("control-in-comment", "# \u{1}", false),
        after("line-separator-in-comment", "# a\u{2028}b", true),
        with("comment-first", "# leading comment", true),
        with("table-before", "[a]\nx = 1", true),
        // More syntax edges, hunting for what one parser takes and the other rejects.
        after("float-leading-dot", "[d]\na = .5", false),
        after("float-plus-leading-dot", "[d]\na = +.5", false),
        after("float-trailing-e", "[d]\na = 1e", false),
        after("float-dot-e", "[d]\na = 5.e1", false),
        after("float-huge-exponent", "[d]\na = 1e400", false),
        after("float-inf-upper", "[d]\na = Inf", false),
        after("float-plus-nan", "[d]\na = +nan", false),
        after("float-positive-exponent", "[d]\na = 0.1e+3", false),
        after("int-trailing-underscore", "[d]\na = 1_", false),
        after("int-leading-underscore", "[d]\na = _1", false),
        after("int-signed-hex", "[d]\na = +0x1", false),
        after("int-upper-hex-prefix", "[d]\na = 0X1", false),
        after("int-binary-digit-2", "[d]\na = 0b2", false),
        after("int-negative-zero", "[d]\na = -0", false),
        after("escape-big-codepoint", "[d]\na = \"\\U00110000\"", false),
        after("escape-short-unicode", "[d]\na = \"\\u12\"", false),
        after(
            "escape-all-simple",
            "[d]\na = \"\\b\\f\\n\\r\\t\\\"\\\\\"",
            true,
        ),
        after(
            "multiline-quotes-at-end",
            "[d]\na = \"\"\"x\"\"\"\"\"",
            false,
        ),
        after("multiline-three-quotes-inside", "[d]\na = '''x''''", false),
        after(
            "multiline-continuation",
            "[d]\na = \"\"\"a \\\n   b\"\"\"",
            true,
        ),
        after(
            "multiline-crlf-inside",
            "[d]\r\na = \"\"\"a\r\nb\"\"\"\r\n",
            false,
        ),
        after("key-keyword-true", "[d]\ntrue = 1\ninf = 2\nnan = 3", true),
        after("key-looks-like-date", "[d]\n1979-05-27 = 1", false),
        after("key-nbsp-space", "[d]\na\u{a0}= 1", false),
        after("key-vertical-tab", "[d]\n\u{b}a = 1", false),
        after("key-astral-bare", "[d]\n😀 = 1", false),
        after("key-astral-quoted", "[d]\n\"😀\" = 1", true),
        after("key-quoted-duplicates-bare", "[d]\n\"a\" = 1\na = 2", false),
        after("header-empty-quoted", "[\"\"]\nx = 1", true),
        after("header-spaces-and-quotes", "[ a . \"b c\" ]\nx = 1", true),
        after("header-after-implicit", "[a.b]\n[a]\nx = 1\n[a.c]", true),
        after("header-reopen-implicit-twice", "[a.b]\n[a]\n[a]", false),
        after(
            "array-static-then-aot",
            "[d]\na = [{x = 1}]\n[[d.a]]\nx = 2",
            false,
        ),
        after("array-aot-subtable", "[[d.e]]\nx = 1\n[d.e.f]\ny = 2", true),
        after("array-comment-before-comma", "[d]\na = [\n 1 # c\n , 2\n]", true),
        after("array-nested-inline", "[d]\na = [{x = [1,2]}, {y = {}}]", true),
        after("array-leading-comma", "[d]\na = [,1]", false),
        after("array-trailing-comma-multi", "[d]\na = [\n1,\n2,\n]", true),
        after("value-with-trailing-comment", "[d]\na = 1 # c\nb = \"x\" # d", true),
        after("no-spaces", "[d]\na=1\nb='x'", true),
        after("tabs-around", "[d]\n\ta\t=\t1\t", true),
        after("comment-without-newline", "[d]\na = 1 # c", true),
        after("datetime-space-z", "[d]\na = 1979-05-27 07:32:00 Z", false),
        after("datetime-offset-no-colon", "[d]\na = 1979-05-27T07:32:00+0000", false),
        after("datetime-long-fraction", "[d]\na = 1979-05-27T07:32:00.1234567890123", false),
        after("datetime-leap-second", "[d]\na = 1979-05-27T23:59:60Z", false),
        after("datetime-leap-day-invalid", "[d]\na = 2023-02-29", false),
        after("datetime-leap-day-valid", "[d]\na = 2024-02-29", true),
        after("datetime-year-zero", "[d]\na = 0000-01-01", false),
        after("datetime-short-year", "[d]\na = 979-05-27", false),
        text(
            "trust-level-multiline-string",
            headers.replace("trust_level = \"trusted\"", "trust_level = \"\"\"trusted\"\"\""),
            true,
        ),
        text(
            "trust-level-escaped",
            headers.replace("trust_level = \"trusted\"", "trust_level = \"\\u0074rusted\""),
            true,
        ),
        text(
            "project-key-escaped",
            headers.replace('é', "\\u00e9").replace('😀', "\\U0001F600"),
            true,
        ),
        text(
            "project-key-literal-string",
            headers.replace(
                &format!("[projects.{}]", quoted(&project.root)),
                &format!("[projects.'{}']", project.root),
            ),
            true,
        ),
        text(
            "project-is-array-of-tables",
            "[[projects]]\ntrust_level = \"trusted\"\n".to_owned(),
            true,
        ),
        text(
            "hooks-state-key-in-header-with-spaces",
            headers.replace("[hooks.state.", "[ hooks . state . "),
            true,
        ),
        // Trust facts of the wrong shape.
        text("trust-level-bool", base(project, Form::Headers).replace("\"trusted\"", "true"), true),
        text(
            "trust-level-untrusted",
            base(project, Form::Headers).replace("trust_level = \"trusted\"", "trust_level = \"untrusted\""),
            true,
        ),
        text(
            "projects-is-a-string",
            "projects = \"x\"\n".to_owned(),
            true,
        ),
        text(
            "hooks-state-is-an-array",
            "[hooks]\nstate = [1, 2]\n".to_owned(),
            true,
        ),
        text(
            "hash-is-a-number",
            base(project, Form::Headers).replace("trusted_hash = \"sha256:", "trusted_hash = 7\n# \"sha256:"),
            true,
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
            native: false,
        });
    }
    inputs
}

/// What the TS answers for the file at `home`.
fn ts(project: &Project, home: &str) -> Result<Value, String> {
    NODE.ask(&json!({ "root": project.root, "toml": project.toml, "home": home }))
}

/// What Rust answers, or `None` when it delegates.
fn rust(project: &Project, home: &str) -> Result<Option<Value>, String> {
    let Ok(table) = read_codex_home_config(std::path::Path::new(home)) else {
        return Ok(None);
    };
    let config = js_json::parse("{}").ok_or("config")?;
    let hooks = resolve_codex_hooks(&config, &[]).ok_or("hooks")?;
    let state = trust_state_from(table.as_ref(), &project.root, &project.toml, &hooks, "")
        .ok_or("trust state")?;
    Ok(Some(json!({
        "projectTrusted": state.project_trusted,
        "hooks": state.hooks.iter().map(|h| json!([h.key, h.status.as_str()])).collect::<Vec<_>>(),
    })))
}

// Covers: R66
#[test]
fn rust_delegates_or_agrees_with_smol_toml_on_every_input() -> Result<(), String> {
    let project = project()?;
    std::fs::create_dir_all(&*DIR).map_err(|e| e.to_string())?;
    let home = DIR.join("config.toml").display().to_string();
    let mut wrong = Vec::new();
    let mut widened = Vec::new();
    let mut seen = Vec::new();
    for input in corpus(&project) {
        std::fs::write(&home, &input.bytes).map_err(|e| e.to_string())?;
        let expected = ts(&project, &home)?;
        let answer = rust(&project, &home)?;
        seen.push((
            input.name.clone(),
            expected["projectTrusted"].clone(),
            answer.is_some(),
        ));
        match answer {
            Some(actual) if actual != expected => {
                wrong.push(format!(
                    "{}: ts trusted={} rust trusted={}",
                    input.name, expected["projectTrusted"], actual["projectTrusted"]
                ));
            }
            None if input.native => widened.push(input.name.clone()),
            _ => {}
        }
    }
    assert!(
        wrong.is_empty(),
        "Rust answers differently from smol-toml (it must delegate these):\n{}",
        wrong.join("\n")
    );
    assert!(
        widened.is_empty(),
        "Rust delegates inputs both parsers read the same: {widened:?}\n{seen:?}"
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
        assert_eq!(rust(&project, &home)?, Some(expected));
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
