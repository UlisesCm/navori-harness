//! The project prompts of the wizard (`engines/claude/prompts-loader.ts` and the answer mapping of
//! `runProjectPrompts`, spec 0068 M3).
//!
//! The loader is the TS one: core prompts first, in declared order, then the prompts of each
//! plugin the user picked, in the order they were picked. The core file is the very
//! `core-assets/prompts.json` the TS ships (embedded at build time); one that does not parse or
//! does not match its schema yields no core prompts and no message, as the TS does (its
//! `warnings` are never printed).

use crate::js_json::{self, JsObject, JsValue};
use crate::render::assets;
use crate::render::context::Lang;
use crate::workspace::patterns::Unmodeled;

/// Keys of the file root.
pub const FILE_KEYS: [&str; 1] = ["prompts"];
/// Keys of one prompt; `apps/website/public/schema/prompts.v1.json` declares the same set
/// (`tests/schema_json_parity.rs`).
pub const PROMPT_KEYS: [&str; 7] = [
    "key",
    "phase",
    "question",
    "type",
    "options",
    "placeholder",
    "optional",
];
/// Keys of a bilingual text.
pub const BILINGUAL_KEYS: [&str; 2] = ["es", "en"];
/// Keys of one option of a `select` prompt.
pub const OPTION_KEYS: [&str; 2] = ["value", "label"];
/// `phase` values, as written in the file.
pub const PHASES: [(&str, Phase); 2] = [("general", Phase::General), ("specific", Phase::Specific)];
/// `type` values, as written in the file.
pub const KINDS: [(&str, Kind); 5] = [
    ("string", Kind::String),
    ("string-list", Kind::StringList),
    ("boolean", Kind::Boolean),
    ("number", Kind::Number),
    ("select", Kind::Select),
];
/// `optional` when a prompt omits it.
pub const OPTIONAL_DEFAULT: bool = false;

/// `phase`: the wizard walks `general` first, then `specific`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Repo posture.
    General,
    /// Concrete rules; also the phase of a prompt that declares none.
    Specific,
}

/// `type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One trimmed line.
    String,
    /// A comma-separated list.
    StringList,
    /// One of `options`.
    Select,
    /// Yes or no.
    Boolean,
    /// A number.
    Number,
}

/// One bilingual text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bilingual {
    /// `es`.
    pub es: String,
    /// `en`.
    pub en: String,
}

impl Bilingual {
    /// `text[lang] ?? text.es`.
    #[must_use]
    pub fn get(&self, lang: Lang) -> &str {
        match lang {
            Lang::Es => &self.es,
            Lang::En => &self.en,
        }
    }
}

/// One choice of a `select` prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptOption {
    /// `value`.
    pub value: String,
    /// `label`.
    pub label: Bilingual,
}

/// `LoadedPrompt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedPrompt {
    /// `key`, e.g. `project.posture`.
    pub key: String,
    /// `phase`; `None` when the prompt declares none.
    pub phase: Option<Phase>,
    /// `question`.
    pub question: Bilingual,
    /// `type`.
    pub kind: Kind,
    /// `options`, for a `select`.
    pub options: Vec<PromptOption>,
    /// `placeholder`.
    pub placeholder: Option<String>,
    /// `optional`.
    pub optional: bool,
}

impl LoadedPrompt {
    /// `phase ?? "specific"`.
    #[must_use]
    pub fn effective_phase(&self) -> Phase {
        self.phase.unwrap_or(Phase::Specific)
    }

    /// `key.slice("project.".length)` for a `project.` key; other keys are not supported and the
    /// walk skips them.
    #[must_use]
    pub fn sub_key(&self) -> Option<&str> {
        self.key.strip_prefix("project.")
    }
}

fn text(value: &JsValue) -> Option<String> {
    match value {
        JsValue::String(s) => s.to_rust(),
        _ => None,
    }
}

fn non_empty_text(value: &JsValue) -> Option<String> {
    text(value).filter(|s| !s.is_empty())
}

fn field<'a>(object: &'a JsObject, key: &str) -> Option<&'a JsValue> {
    object.get(key).filter(|v| !matches!(v, JsValue::Undefined))
}

fn bilingual(value: &JsValue) -> Option<Bilingual> {
    let JsValue::Object(object) = value else {
        return None;
    };
    Some(Bilingual {
        es: non_empty_text(field(object, BILINGUAL_KEYS[0])?)?,
        en: non_empty_text(field(object, BILINGUAL_KEYS[1])?)?,
    })
}

/// `^[a-z][a-zA-Z0-9_.]*$`.
fn key_is_valid(key: &str) -> bool {
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

/// `CorePromptSchema` over one entry; `None` when it does not match.
fn parse_prompt(entry: &JsValue) -> Option<LoadedPrompt> {
    let JsValue::Object(object) = entry else {
        return None;
    };
    let [
        k_key,
        k_phase,
        k_question,
        k_type,
        k_options,
        k_placeholder,
        k_optional,
    ] = PROMPT_KEYS;
    let key = text(field(object, k_key)?).filter(|k| key_is_valid(k))?;
    let phase = match field(object, k_phase) {
        None => None,
        Some(value) => {
            let name = text(value)?;
            Some(PHASES.iter().find(|(n, _)| *n == name)?.1)
        }
    };
    let question = bilingual(field(object, k_question)?)?;
    let kind_name = text(field(object, k_type)?)?;
    let kind = KINDS.iter().find(|(n, _)| *n == kind_name)?.1;
    let options = match field(object, k_options) {
        None => Vec::new(),
        Some(JsValue::Array(items)) => items
            .iter()
            .map(|item| {
                let JsValue::Object(option) = item else {
                    return None;
                };
                Some(PromptOption {
                    value: non_empty_text(field(option, OPTION_KEYS[0])?)?,
                    label: bilingual(field(option, OPTION_KEYS[1])?)?,
                })
            })
            .collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    let placeholder = match field(object, k_placeholder) {
        None => None,
        Some(value) => Some(text(value)?),
    };
    let optional = match field(object, k_optional) {
        None => OPTIONAL_DEFAULT,
        Some(JsValue::Bool(flag)) => *flag,
        Some(_) => return None,
    };
    Some(LoadedPrompt {
        key,
        phase,
        question,
        kind,
        options,
        placeholder,
        optional,
    })
}

/// `loadCorePrompts`: the embedded file's `prompts`, or nothing when the file is absent, does not
/// parse or has a shape other than `{ prompts: CorePrompt[] }`. Never reports why.
#[must_use]
pub fn core_prompts() -> Vec<LoadedPrompt> {
    let Some(bytes) = assets::core("core-assets/prompts.json") else {
        return Vec::new();
    };
    let Some(JsValue::Object(root)) = std::str::from_utf8(bytes).ok().and_then(js_json::parse)
    else {
        return Vec::new();
    };
    let Some(JsValue::Array(items)) = root.get(FILE_KEYS[0]) else {
        return Vec::new();
    };
    items
        .iter()
        .map(parse_prompt)
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// The `prompts[]` of one plugin manifest (`plugin.manifest.prompts`).
///
/// # Errors
/// [`Unmodeled`] for an entry the TS manifest schema would reject (the TS would drop the plugin).
pub fn plugin_prompts(manifest: &JsValue) -> Result<Vec<LoadedPrompt>, Unmodeled> {
    let JsValue::Object(object) = manifest else {
        return Err(Unmodeled);
    };
    match field(object, FILE_KEYS[0]) {
        None => Ok(Vec::new()),
        Some(JsValue::Array(items)) => items
            .iter()
            .map(|item| parse_prompt(item).ok_or(Unmodeled))
            .collect(),
        Some(_) => Err(Unmodeled),
    }
}

/// `loadPrompts(pluginsConfig)`: the core prompts, then those of every picked plugin in pick
/// order. `by_plugin` holds the prompts of every known plugin; an id it does not know adds none.
#[must_use]
pub fn load_prompts(
    core: &[LoadedPrompt],
    by_plugin: &[(String, Vec<LoadedPrompt>)],
    picked: &[String],
) -> Vec<LoadedPrompt> {
    let mut out = core.to_vec();
    for id in picked {
        if let Some((_, prompts)) = by_plugin.iter().find(|(known, _)| known == id) {
            out.extend(prompts.iter().cloned());
        }
    }
    out
}

/// The two walks of `runProjectPrompts`: `general` prompts, then `specific` ones, each in loaded
/// order. A prompt whose key is not under `project.` is skipped by the walk itself.
#[must_use]
pub fn phase_groups(prompts: &[LoadedPrompt]) -> [(Phase, Vec<&LoadedPrompt>); 2] {
    [Phase::General, Phase::Specific].map(|phase| {
        (
            phase,
            prompts
                .iter()
                .filter(|p| p.effective_phase() == phase)
                .collect(),
        )
    })
}

/// `string`: the trimmed answer, nothing when blank.
#[must_use]
pub fn string_answer(raw: &str) -> Option<JsValue> {
    let trimmed = crate::posix::js_trim(raw);
    (!trimmed.is_empty()).then(|| JsValue::string(trimmed))
}

/// `string-list`: the comma-separated, trimmed, non-empty items; nothing when there are none.
#[must_use]
pub fn list_answer(raw: &str) -> Option<JsValue> {
    let items: Vec<JsValue> = raw
        .split(',')
        .map(crate::posix::js_trim)
        .filter(|item| !item.is_empty())
        .map(JsValue::string)
        .collect();
    (!items.is_empty()).then_some(JsValue::Array(items))
}

/// `/^-?\d+(\.\d+)?$/` over the trimmed text (blank is accepted: the prompt is optional).
#[must_use]
pub fn number_is_valid(raw: &str) -> bool {
    let input = crate::posix::js_trim(raw);
    if input.is_empty() {
        return true;
    }
    let body = input.strip_prefix('-').unwrap_or(input);
    let (int, frac) = match body.split_once('.') {
        Some((int, frac)) => (int, Some(frac)),
        None => (body, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(int) && frac.is_none_or(digits)
}

/// `number`: `Number(trimmed)`, nothing when blank (or, defensively, not a number).
#[must_use]
pub fn number_answer(raw: &str) -> Option<JsValue> {
    let trimmed = crate::posix::js_trim(raw);
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<f64>().ok().map(JsValue::Number)
}

/// The text the TS hardcodes as the error of a number prompt, in Spanish whatever the language.
pub const NUMBER_ERROR: &str = "número inválido";

/// The `select` options as the walk offers them: the declared choices, plus the skip choice for
/// an optional prompt. `None` when the prompt declares no choice (it is skipped without a
/// question).
#[must_use]
pub fn select_choices(
    prompt: &LoadedPrompt,
    lang: Lang,
    skip_label: &str,
) -> Option<Vec<(String, String)>> {
    if prompt.options.is_empty() {
        return None;
    }
    let mut choices: Vec<(String, String)> = prompt
        .options
        .iter()
        .map(|o| (o.value.clone(), o.label.get(lang).to_owned()))
        .collect();
    if prompt.optional {
        choices.push((SKIP_VALUE.to_owned(), skip_label.to_owned()));
    }
    Some(choices)
}

/// The reserved value of the skip choice.
pub const SKIP_VALUE: &str = "__skip__";
