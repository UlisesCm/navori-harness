//! citty 0.2.2's argv handling, ported once so every command that the TS CLI declared with citty
//! behaves the same way: `runMain` (help flags, error-to-usage), `runCommand` (subcommand
//! selection, `parseArgs`) and `renderUsage`.
//!
//! The leaf parser is citty's `parseRawArgs` over Node's `util.parseArgs` in non-strict mode, so
//! the quirks come with it and are on purpose:
//! - a string flag takes the next token even when it starts with `-` (or is `--`);
//! - `--x=false` is false for a boolean, any other value is true; `--no-x` is removed before
//!   parsing (until a `--`) and sets `x` to false, even for a string flag;
//! - a string flag without a value is `""`, which passes `required`;
//! - an unknown flag is `true` and never takes a value, so `link --name X` leaves `X` as a
//!   positional while `link --name=X` sets a flag nobody reads;
//! - `-h` and `--help` anywhere (even as a value, even after `--`) print usage and exit 0.
//!
//! Nothing here is command-specific, and the file depends on `std` only: the parity test of the
//! oracle crate compiles it with `#[path]` and runs it against the real citty.
//!
//! Known ceilings: a subcommand name that is a key of `Object.prototype` (`constructor`) is
//! answered by the pin as a silent no-op and is an unknown command here; `--_` and `--__proto__`
//! crash the pin and are ordinary unknown flags here; lengths of short-option groups count
//! characters, not UTF-16 units.

/// How `args` declares one entry (`type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `type: "positional"`.
    Positional,
    /// `type: "string"`.
    String,
    /// `type: "boolean"`.
    Boolean,
}

/// One entry of a citty `args` table.
#[derive(Debug, Clone, Copy)]
pub struct Arg {
    /// The key in `args`.
    pub name: &'static str,
    /// `type`.
    pub kind: Kind,
    /// `required`: a positional is required unless it says `false`, a flag only when it says
    /// `true`. Stored as the effective answer.
    pub required: bool,
    /// `alias`.
    pub aliases: &'static [&'static str],
    /// `description`.
    pub description: &'static str,
    /// `default`, only for a boolean flag. `None` is `undefined`.
    pub default: Option<bool>,
}

impl Arg {
    /// A required positional.
    #[must_use]
    pub const fn positional(name: &'static str, description: &'static str) -> Self {
        Self {
            name,
            kind: Kind::Positional,
            required: true,
            aliases: &[],
            description,
            default: None,
        }
    }

    /// An optional string flag.
    #[must_use]
    pub const fn string(name: &'static str, description: &'static str) -> Self {
        Self {
            name,
            kind: Kind::String,
            required: false,
            aliases: &[],
            description,
            default: None,
        }
    }

    /// An optional boolean flag.
    #[must_use]
    pub const fn boolean(name: &'static str, description: &'static str) -> Self {
        Self {
            name,
            kind: Kind::Boolean,
            required: false,
            aliases: &[],
            description,
            default: None,
        }
    }

    /// `required: false` on a positional.
    #[must_use]
    pub const fn optional(mut self) -> Self {
        self.required = false;
        self
    }

    /// `required: true` on a flag.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// `default: <value>` on a boolean flag. The usage then shows `(Default: <value>)` and, for
    /// `true`, a `--no-<name>` line.
    #[must_use]
    pub const fn default_bool(mut self, value: bool) -> Self {
        self.default = Some(value);
        self
    }

    /// `alias`.
    #[must_use]
    pub const fn aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }
}

/// A command: `meta` plus `args` plus `subCommands`. A command with subcommands has no `run`.
#[derive(Debug, Clone, Copy)]
pub struct Command {
    /// `meta.name`.
    pub name: &'static str,
    /// `meta.description`.
    pub description: &'static str,
    /// `meta.version`.
    pub version: Option<&'static str>,
    /// `args`.
    pub args: &'static [Arg],
    /// `subCommands`, in registration order.
    pub subs: &'static [Command],
}

/// A value of the parsed `args`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A string, or a positional.
    Str(String),
    /// A boolean.
    Bool(bool),
}

/// The `args` object a command's `run` receives. Absent and `undefined` are the same here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    values: Vec<(String, Value)>,
    /// `args._`: every positional of the argv, the ones a named positional took included.
    positionals: Vec<String>,
    /// `rawArgs` of the leaf: the tokens it received, unparsed.
    raw: Vec<String>,
}

impl Parsed {
    fn raw(&self, key: &str) -> Option<&Value> {
        self.values.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn set(&mut self, key: &str, value: Option<Value>) {
        let at = self.values.iter().position(|(k, _)| k == key);
        match (at, value) {
            (Some(i), Some(v)) => self.values[i].1 = v,
            (Some(i), None) => {
                self.values.remove(i);
            }
            (None, Some(v)) => self.values.push((key.to_owned(), v)),
            (None, None) => {}
        }
    }

    /// `args[key]` through citty's proxy: the key, then its camelCase, then its kebab-case.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.raw(key)
            .or_else(|| self.raw(&camel_case(key)))
            .or_else(|| self.raw(&kebab_case(key)))
    }

    /// `args._`: all the positionals in order. citty copies the list before it hands the named
    /// positionals their share, so those are in here too.
    #[must_use]
    pub fn positionals(&self) -> &[String] {
        &self.positionals
    }

    /// `rawArgs`: the tokens the leaf was given (after its own name), unparsed.
    #[must_use]
    pub fn raw_args(&self) -> &[String] {
        &self.raw
    }

    /// `args[key]` when it is a string (a flag with a value, or a positional).
    #[must_use]
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Value::Str(text)) => Some(text),
            _ => None,
        }
    }

    /// JS truthiness of `args[key]`: `true`, or a non-empty string.
    #[must_use]
    pub fn flag(&self, key: &str) -> bool {
        match self.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Str(text)) => !text.is_empty(),
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// scule: camelCase, kebabCase, snakeCase.

fn is_uppercase(c: char) -> Option<bool> {
    if c.is_ascii_digit() {
        return None;
    }
    Some(c.to_lowercase().collect::<String>() != c.to_string())
}

fn split_by_case(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    if text.is_empty() {
        return parts;
    }
    let mut buff = String::new();
    let mut previous_upper: Option<bool> = None;
    let mut previous_splitter: Option<bool> = None;
    for c in text.chars() {
        if matches!(c, '-' | '_' | '/' | '.') {
            parts.push(std::mem::take(&mut buff));
            previous_upper = None;
            continue;
        }
        let upper = is_uppercase(c);
        if previous_splitter == Some(false) {
            if previous_upper == Some(false) && upper == Some(true) {
                parts.push(std::mem::take(&mut buff));
                buff.push(c);
                previous_upper = upper;
                continue;
            }
            if previous_upper == Some(true) && upper == Some(false) && buff.chars().count() > 1 {
                let last = buff.pop().unwrap_or_default();
                parts.push(std::mem::take(&mut buff));
                buff.push(last);
                buff.push(c);
                previous_upper = upper;
                continue;
            }
        }
        buff.push(c);
        previous_upper = upper;
        previous_splitter = Some(false);
    }
    parts.push(buff);
    parts
}

fn upper_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

/// scule's `camelCase`.
#[must_use]
pub fn camel_case(text: &str) -> String {
    let pascal: String = split_by_case(text).iter().map(|p| upper_first(p)).collect();
    lower_first(&pascal)
}

/// scule's `kebabCase`.
#[must_use]
pub fn kebab_case(text: &str) -> String {
    split_by_case(text)
        .iter()
        .map(|p| p.to_lowercase())
        .collect::<Vec<_>>()
        .join("-")
}

/// scule's `snakeCase`.
#[must_use]
pub fn snake_case(text: &str) -> String {
    split_by_case(text)
        .iter()
        .map(|p| p.to_lowercase())
        .collect::<Vec<_>>()
        .join("_")
}

// ---------------------------------------------------------------------------------------------
// parseRawArgs over util.parseArgs({ strict: false }).

fn upsert<V>(map: &mut Vec<(String, V)>, key: &str, value: V) {
    match map.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => map.push((key.to_owned(), value)),
    }
}

fn lookup<'a, V>(map: &'a [(String, V)], key: &str) -> Option<&'a V> {
    map.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_owned());
    }
}

/// One option as `util.parseArgs` is given it.
struct NodeOption {
    name: String,
    string: bool,
    short: Option<String>,
}

struct NodeOptions(Vec<NodeOption>);

impl NodeOptions {
    fn long_for_short(&self, short: char) -> String {
        let short = short.to_string();
        self.0
            .iter()
            .find(|o| o.short.as_deref() == Some(short.as_str()))
            .map_or(short, |o| o.name.clone())
    }

    fn is_string(&self, long: &str) -> bool {
        self.0.iter().any(|o| o.name == long && o.string)
    }
}

/// `util.parseArgs({ args, options, allowPositionals: true, strict: false })`: the values in
/// insertion order (`true` for a flag without a value) and the positionals.
fn node_parse(args: &[String], options: &NodeOptions) -> (Vec<(String, Value)>, Vec<String>) {
    let mut values: Vec<(String, Value)> = Vec::new();
    let mut positionals = Vec::new();
    let mut queue: std::collections::VecDeque<String> = args.iter().cloned().collect();
    let store = |values: &mut Vec<(String, Value)>, name: &str, value: Option<String>| {
        if name != "__proto__" {
            upsert(values, name, value.map_or(Value::Bool(true), Value::Str));
        }
    };
    while let Some(arg) = queue.pop_front() {
        if arg == "--" {
            positionals.extend(queue.drain(..));
            break;
        }
        let chars: Vec<char> = arg.chars().collect();
        let len = chars.len();
        let dash = chars.first() == Some(&'-');
        let single = dash && len >= 2 && chars[1] != '-';
        if single && len == 2 {
            let long = options.long_for_short(chars[1]);
            let value = if options.is_string(&long) {
                queue.pop_front()
            } else {
                None
            };
            store(&mut values, &long, value);
            continue;
        }
        if single && len > 2 {
            let first = options.long_for_short(chars[1]);
            if options.is_string(&first) {
                let value: String = chars[2..].iter().collect();
                store(&mut values, &first, Some(value));
            } else {
                let mut expanded = Vec::new();
                for (i, &c) in chars.iter().enumerate().skip(1) {
                    let long = options.long_for_short(c);
                    if !options.is_string(&long) || i == len - 1 {
                        expanded.push(format!("-{c}"));
                    } else {
                        let rest: String = chars[i + 1..].iter().collect();
                        expanded.push(format!("-{c}{rest}"));
                        break;
                    }
                }
                for item in expanded.into_iter().rev() {
                    queue.push_front(item);
                }
            }
            continue;
        }
        if len > 2 && arg.starts_with("--") {
            if let Some(eq) = arg.find('=') {
                store(&mut values, &arg[2..eq], Some(arg[eq + 1..].to_owned()));
            } else {
                let name = &arg[2..];
                let value = if options.is_string(name) {
                    queue.pop_front()
                } else {
                    None
                };
                store(&mut values, name, value);
            }
            continue;
        }
        positionals.push(arg);
    }
    (values, positionals)
}

/// Aliases and types as citty hands them to `parseRawArgs`.
struct RawOptions {
    booleans: Vec<String>,
    strings: Vec<String>,
    alias: Vec<(String, Vec<String>)>,
    /// `default` of the boolean flags that declare one.
    defaults: Vec<(String, bool)>,
}

/// What `parseRawArgs` returns: the `out` object and `out._`.
struct RawParsed {
    out: Parsed,
    positionals: Vec<String>,
}

fn parse_raw_args(args: &[String], opts: &RawOptions) -> RawParsed {
    let mut alias_to_main: Vec<(String, String)> = Vec::new();
    let mut main_to_aliases: Vec<(String, Vec<String>)> = Vec::new();
    let push_alias = |map: &mut Vec<(String, Vec<String>)>, key: &str, alias: &str| match map
        .iter_mut()
        .find(|(k, _)| k == key)
    {
        Some(slot) => slot.1.push(alias.to_owned()),
        None => map.push((key.to_owned(), vec![alias.to_owned()])),
    };
    for (key, targets) in &opts.alias {
        for target in targets {
            upsert(&mut alias_to_main, key, target.clone());
            push_alias(&mut main_to_aliases, target, key);
            upsert(&mut alias_to_main, target, key.clone());
            push_alias(&mut main_to_aliases, key, target);
        }
    }
    let aliases_of =
        |name: &str| -> &[String] { lookup(&main_to_aliases, name).map_or(&[][..], Vec::as_slice) };
    let is_boolean = |name: &str| {
        opts.booleans.iter().any(|b| b == name)
            || aliases_of(name)
                .iter()
                .any(|a| opts.booleans.iter().any(|b| b == a))
    };
    let is_string_type = |name: &str| {
        opts.strings.iter().any(|s| s == name)
            || aliases_of(name)
                .iter()
                .any(|a| opts.strings.iter().any(|s| s == a))
    };

    let mut all: Vec<String> = Vec::new();
    for name in opts.booleans.iter().chain(&opts.strings) {
        push_unique(&mut all, name);
    }
    for (key, _) in &opts.alias {
        push_unique(&mut all, key);
    }
    for (_, targets) in &opts.alias {
        for target in targets {
            push_unique(&mut all, target);
        }
    }
    for (name, _) in &opts.defaults {
        push_unique(&mut all, name);
    }
    let mut node = NodeOptions(
        all.iter()
            .map(|name| NodeOption {
                name: name.clone(),
                string: !is_boolean(name),
                short: None,
            })
            .collect(),
    );
    for (alias, main) in &alias_to_main {
        if alias.encode_utf16().count() == 1
            && let Some(option) = node.0.iter_mut().find(|o| &o.name == main)
            && option.short.is_none()
        {
            option.short = Some(alias.clone());
        }
    }

    // `--no-x` tokens are dropped before the parser sees them, up to a `--`.
    let mut processed = Vec::new();
    let mut negated: Vec<String> = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if arg == "--" {
            processed.extend(args[i..].iter().cloned());
            break;
        }
        if let Some(flag) = arg.strip_prefix("--no-") {
            push_unique(&mut negated, flag);
            continue;
        }
        processed.push(arg.clone());
    }

    let (mut values, positionals) = node_parse(&processed, &node);
    // `util.parseArgs` fills the defaults last, in the order of its options.
    for name in &all {
        if let Some((_, default)) = opts.defaults.iter().find(|(key, _)| key == name)
            && lookup(&values, name).is_none()
        {
            values.push((name.clone(), Value::Bool(*default)));
        }
    }
    let mut out = Parsed::default();
    for (key, value) in values {
        let coerced = match value {
            Value::Str(text) if is_boolean(&key) => Value::Bool(text != "false"),
            Value::Bool(_) if is_string_type(&key) => Value::Str(String::new()),
            other => other,
        };
        out.set(&key, Some(coerced));
    }
    for name in &negated {
        out.set(name, Some(Value::Bool(false)));
        if let Some(main) = lookup(&alias_to_main, name) {
            out.set(main, Some(Value::Bool(false)));
        }
        for alias in aliases_of(name) {
            out.set(alias, Some(Value::Bool(false)));
        }
    }
    for (alias, main) in &alias_to_main {
        if out.raw(alias).is_some() && out.raw(main).is_none() {
            let value = out.raw(alias).cloned();
            out.set(main, value);
        }
        if out.raw(main).is_some() && out.raw(alias).is_none() {
            let value = out.raw(main).cloned();
            out.set(alias, value);
        }
        // A value given under an alias beats the default of the main name.
        if out.raw(alias) != out.raw(main)
            && let Some((_, default)) = opts.defaults.iter().find(|(key, _)| key == main)
            && out.raw(main) == Some(&Value::Bool(*default))
        {
            let value = out.raw(alias).cloned();
            out.set(main, value);
        }
    }
    RawParsed { out, positionals }
}

/// What `parseArgs` throws as a `CLIError("EARG")`: the message citty prints on stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgError(pub String);

/// citty's `parseArgs(rawArgs, argsDef)`.
///
/// # Errors
/// [`ArgError`] for a missing required positional or flag, in declaration order.
pub fn parse_args(raw: &[String], defs: &[Arg]) -> Result<Parsed, ArgError> {
    let mut opts = RawOptions {
        booleans: Vec::new(),
        strings: Vec::new(),
        alias: Vec::new(),
        defaults: Vec::new(),
    };
    for arg in defs {
        if let Some(default) = arg.default
            && arg.kind != Kind::Positional
        {
            opts.defaults.push((arg.name.to_owned(), default));
        }
        let mut aliases: Vec<String> = arg.aliases.iter().map(|a| (*a).to_owned()).collect();
        match arg.kind {
            Kind::Positional => continue,
            Kind::String => opts.strings.push(arg.name.to_owned()),
            Kind::Boolean => opts.booleans.push(arg.name.to_owned()),
        }
        let camel = camel_case(arg.name);
        let kebab = kebab_case(arg.name);
        for extra in [camel, kebab] {
            if extra != arg.name && !aliases.contains(&extra) {
                aliases.push(extra);
            }
        }
        if !aliases.is_empty() {
            opts.alias.push((arg.name.to_owned(), aliases));
        }
    }
    let RawParsed {
        mut out,
        positionals,
    } = parse_raw_args(raw, &opts);
    out.positionals.clone_from(&positionals);
    out.raw = raw.to_vec();
    let mut positionals = positionals.into_iter();
    for arg in defs {
        match arg.kind {
            Kind::Positional => match positionals.next() {
                Some(value) => out.set(arg.name, Some(Value::Str(value))),
                None if arg.required => {
                    return Err(ArgError(format!(
                        "Missing required positional argument: {}",
                        arg.name.to_uppercase()
                    )));
                }
                None => out.set(arg.name, None),
            },
            Kind::String | Kind::Boolean => {
                if arg.required && out.get(arg.name).is_none() {
                    return Err(ArgError(format!(
                        "Missing required argument: --{}",
                        arg.name
                    )));
                }
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// runMain / runCommand.

fn is_value_flag(flag: &str, defs: &[Arg]) -> bool {
    let name = flag
        .strip_prefix("--")
        .or_else(|| flag.strip_prefix('-'))
        .unwrap_or(flag);
    let normalized = camel_case(name);
    defs.iter().any(|def| {
        def.kind == Kind::String
            && (normalized == camel_case(def.name) || def.aliases.contains(&name))
    })
}

/// `findSubCommandIndex(rawArgs, argsDef)`: the first token that is not a flag, skipping the value
/// of a string flag written without `=`; `None` at a `--` or when there is none.
#[must_use]
pub fn find_sub_command_index(raw: &[String], defs: &[Arg]) -> Option<usize> {
    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        if arg == "--" {
            return None;
        }
        if arg.starts_with('-') {
            if !arg.contains('=') && is_value_flag(arg, defs) {
                i += 1;
            }
            i += 1;
            continue;
        }
        return Some(i);
    }
    None
}

/// The command and parent `showUsage` is given.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// The command whose usage is shown.
    pub cmd: &'a Command,
    /// Its parent, which only contributes to the printed name.
    pub parent: Option<&'a Command>,
}

fn find_sub<'a>(cmd: &'a Command, name: &str) -> Option<&'a Command> {
    cmd.subs.iter().find(|sub| sub.name == name)
}

/// `resolveSubCommand(cmd, rawArgs, parent)`: the deepest command the argv names.
#[must_use]
pub fn resolve_sub_command<'a>(
    cmd: &'a Command,
    raw: &[String],
    parent: Option<&'a Command>,
) -> Target<'a> {
    if !cmd.subs.is_empty()
        && let Some(i) = find_sub_command_index(raw, cmd.args)
        && let Some(sub) = find_sub(cmd, &raw[i])
    {
        return resolve_sub_command(sub, &raw[i + 1..], Some(cmd));
    }
    Target { cmd, parent }
}

/// How `runMain` ends for an argv.
#[derive(Debug, Clone)]
pub enum Resolved<'a> {
    /// `-h` / `--help` present: print this usage, exit 0.
    Help(Target<'a>),
    /// A leaf ran: its command, its parent and its parsed `args`.
    Run {
        /// The leaf.
        cmd: &'a Command,
        /// Its parent.
        parent: Option<&'a Command>,
        /// `args`.
        args: Parsed,
    },
    /// A `CLIError`: print this usage on stdout, the message on stderr, exit 1.
    Fail {
        /// The usage to show.
        target: Target<'a>,
        /// `error.message`.
        message: String,
    },
}

impl PartialEq for Target<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmd.name == other.cmd.name
            && self.parent.map(|p| p.name) == other.parent.map(|p| p.name)
    }
}

/// `-h` and `--help` unless the root declares them itself (`_resolveBuiltinFlags`).
fn help_flags(root: &Command) -> Vec<&'static str> {
    let declares = |name: &str| {
        root.args
            .iter()
            .any(|a| a.name == name || a.aliases.contains(&name))
    };
    if declares("help") {
        return Vec::new();
    }
    if declares("h") {
        return vec!["--help"];
    }
    vec!["--help", "-h"]
}

/// `runMain(root, { rawArgs })` without running anything: what it would print and exit with, and
/// for a successful leaf the `args` it receives. `color` paints `Unknown command <name>` as citty
/// does when it has color.
#[must_use]
pub fn run_main<'a>(root: &'a Command, raw: &[String], color: bool) -> Resolved<'a> {
    let flags = help_flags(root);
    if raw.iter().any(|arg| flags.contains(&arg.as_str())) {
        return Resolved::Help(resolve_sub_command(root, raw, None));
    }
    match run_command(root, raw, None, color) {
        Ok((cmd, parent, args)) => Resolved::Run { cmd, parent, args },
        Err(message) => Resolved::Fail {
            target: resolve_sub_command(root, raw, None),
            message,
        },
    }
}

type Leaf<'a> = (&'a Command, Option<&'a Command>, Parsed);

fn run_command<'a>(
    cmd: &'a Command,
    raw: &[String],
    parent: Option<&'a Command>,
    color: bool,
) -> Result<Leaf<'a>, String> {
    let args = parse_args(raw, cmd.args).map_err(|e| e.0)?;
    if cmd.subs.is_empty() {
        return Ok((cmd, parent, args));
    }
    match find_sub_command_index(raw, cmd.args) {
        Some(i) if !raw[i].is_empty() => {
            let name = &raw[i];
            let Some(sub) = find_sub(cmd, name) else {
                let shown = if color {
                    format!("\u{1b}[36m{name}\u{1b}[39m")
                } else {
                    name.clone()
                };
                return Err(format!("Unknown command {shown}"));
            };
            run_command(sub, &raw[i + 1..], Some(cmd), color)
        }
        _ => Err("No command specified.".to_owned()),
    }
}

// ---------------------------------------------------------------------------------------------
// renderUsage.

fn sgr(on: bool, open: u8, close: u8, text: &str) -> String {
    if on {
        format!("\u{1b}[{open}m{text}\u{1b}[{close}m")
    } else {
        text.to_owned()
    }
}

fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `formatLineColumns(lines, "  ")`: the first column right-aligned, the rest padded on the right.
fn format_columns(lines: &[Vec<String>]) -> String {
    let columns = lines.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for line in lines {
        for (i, cell) in line.iter().enumerate() {
            widths[i] = widths[i].max(js_len(cell));
        }
    }
    lines
        .iter()
        .map(|line| {
            line.iter()
                .enumerate()
                .map(|(i, cell)| {
                    let pad = " ".repeat(widths[i].saturating_sub(js_len(cell)));
                    if i == 0 {
                        format!("  {pad}{cell}")
                    } else {
                        format!("  {cell}{pad}")
                    }
                })
                .collect::<Vec<_>>()
                .join("  ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn value_hint(arg: &Arg) -> String {
    if arg.kind == Kind::String {
        format!("=<{}>", snake_case(arg.name))
    } else {
        String::new()
    }
}

/// `/^no[-A-Z]/.test(name)`.
fn starts_with_negation(name: &str) -> bool {
    name.strip_prefix("no")
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c == '-' || c.is_ascii_uppercase())
}

/// `renderUsage(cmd, parent)`, without the trailing blank line `showUsage` adds.
#[must_use]
pub fn render_usage(target: Target<'_>, color: bool) -> String {
    let Target { cmd, parent } = target;
    let cyan = |t: &str| sgr(color, 36, 39, t);
    let gray = |t: &str| sgr(color, 90, 39, t);
    let heading = |t: &str| sgr(color, 4, 24, &sgr(color, 1, 22, t));
    let command_name = format!(
        "{}{}",
        parent.map_or(String::new(), |p| format!("{} ", p.name)),
        cmd.name
    );
    let mut positionals: Vec<Vec<String>> = Vec::new();
    let mut options: Vec<Vec<String>> = Vec::new();
    let mut usage_line: Vec<String> = Vec::new();
    for arg in cmd.args {
        let hint = value_hint(arg);
        let required_hint = if arg.required {
            gray("(Required)")
        } else {
            String::new()
        };
        let default_hint = arg
            .default
            .map_or_else(String::new, |d| gray(&format!("(Default: {d})")));
        let description = [
            arg.description,
            required_hint.as_str(),
            default_hint.as_str(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        if arg.kind == Kind::Positional {
            let name = arg.name.to_uppercase();
            positionals.push(vec![cyan(&format!("{name}{hint}")), description]);
            usage_line.push(if arg.required {
                format!("<{name}>")
            } else {
                format!("[{name}]")
            });
        } else {
            let names: Vec<String> = arg
                .aliases
                .iter()
                .map(|a| format!("-{a}"))
                .chain(std::iter::once(format!("--{}", arg.name)))
                .collect();
            options.push(vec![
                cyan(&format!("{}{hint}", names.join(", "))),
                description,
            ]);
            // citty also lists `--no-<name>` for a flag that is on by default, unless the name
            // already starts with `no-` or `no<Upper>`.
            if arg.kind == Kind::Boolean
                && arg.default == Some(true)
                && !starts_with_negation(arg.name)
            {
                let negated: Vec<String> = arg
                    .aliases
                    .iter()
                    .map(|a| format!("--no-{a}"))
                    .chain(std::iter::once(format!("--no-{}", arg.name)))
                    .collect();
                options.push(vec![cyan(&negated.join(", ")), required_hint.clone()]);
            }
            if arg.required {
                usage_line.push(format!("--{}{hint}", arg.name));
            }
        }
    }
    let mut commands: Vec<Vec<String>> = Vec::new();
    if !cmd.subs.is_empty() {
        for sub in cmd.subs {
            commands.push(vec![cyan(sub.name), sub.description.to_owned()]);
        }
        usage_line.push(
            cmd.subs
                .iter()
                .map(|s| s.name)
                .collect::<Vec<_>>()
                .join("|"),
        );
    }
    let version = cmd
        .version
        .or_else(|| parent.and_then(|p| p.version))
        .map_or(String::new(), |v| format!(" v{v}"));
    let has_options = !options.is_empty() || !positionals.is_empty();
    let mut lines = vec![
        gray(&format!("{} ({command_name}{version})", cmd.description)),
        String::new(),
        format!(
            "{} {}",
            heading("USAGE"),
            cyan(&format!(
                "{command_name}{} {}",
                if has_options { " [OPTIONS]" } else { "" },
                usage_line.join(" ")
            ))
        ),
        String::new(),
    ];
    for (title, rows) in [("ARGUMENTS", &positionals), ("OPTIONS", &options)] {
        if !rows.is_empty() {
            lines.extend([
                heading(title),
                String::new(),
                format_columns(rows),
                String::new(),
            ]);
        }
    }
    if !commands.is_empty() {
        lines.extend([
            heading("COMMANDS"),
            String::new(),
            format_columns(&commands),
            String::new(),
            format!(
                "Use {} for more information about a command.",
                cyan(&format!("{command_name} <command> --help"))
            ),
        ]);
    }
    lines.join("\n")
}

/// citty's `noColor`: `NO_COLOR=1`, `TERM=dumb`, or a non-empty `TEST` or `CI`.
#[must_use]
pub fn no_color(var: impl Fn(&str) -> Option<String>) -> bool {
    var("NO_COLOR").is_some_and(|v| v == "1")
        || var("TERM").is_some_and(|v| v == "dumb")
        || var("TEST").is_some_and(|v| !v.is_empty())
        || var("CI").is_some_and(|v| !v.is_empty())
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    const CMD: Command = Command {
        name: "link",
        description: "Link",
        version: None,
        args: &[
            Arg::positional("name", "Name").optional(),
            Arg::string("cwd", "Dir"),
            Arg::boolean("yes", "Yes").aliases(&["y"]),
            Arg::string("dry-run", "Dry"),
        ],
        subs: &[],
    };

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn parse(items: &[&str]) -> Parsed {
        parse_args(&v(items), CMD.args).expect("parses")
    }

    #[test]
    fn a_string_flag_takes_the_next_token_even_with_a_dash() {
        assert_eq!(parse(&["--cwd", "-x"]).text("cwd"), Some("-x"));
        assert_eq!(parse(&["--cwd", "--"]).text("cwd"), Some("--"));
        assert_eq!(parse(&["--cwd"]).text("cwd"), Some(""));
    }

    #[test]
    fn boolean_forms() {
        assert!(!parse(&["--yes=false"]).flag("yes"));
        assert!(parse(&["--yes=0"]).flag("yes"));
        assert!(!parse(&["--no-yes"]).flag("yes"));
        assert!(parse(&["-y"]).flag("yes"));
        assert!(!parse(&["--yes", "--no-y"]).flag("yes"));
        assert_eq!(parse(&["--yes", "false"]).text("name"), Some("false"));
    }

    #[test]
    fn negation_stops_at_the_terminator() {
        assert_eq!(parse(&["--", "--no-x"]).text("name"), Some("--no-x"));
        assert!(!parse(&["--no-cwd"]).flag("cwd"));
    }

    #[test]
    fn an_unknown_flag_never_takes_a_value() {
        assert_eq!(parse(&["--name", "X"]).text("name"), Some("X"));
        assert_eq!(parse(&["--name=X"]).text("name"), None);
    }

    #[test]
    fn camel_and_kebab_names_read_the_same_flag() {
        assert_eq!(parse(&["--dry-run", "a"]).text("dryRun"), Some("a"));
        assert_eq!(parse(&["--dryRun", "a"]).text("dry-run"), Some("a"));
    }

    #[test]
    fn required_arguments_fail_in_declaration_order() {
        let defs = [
            Arg::positional("workspace", ""),
            Arg::string("path", "").required(),
        ];
        let err = parse_args(&[], &defs).expect_err("missing");
        assert_eq!(err.0, "Missing required positional argument: WORKSPACE");
        let err = parse_args(&v(&["w"]), &defs).expect_err("missing");
        assert_eq!(err.0, "Missing required argument: --path");
        assert!(parse_args(&v(&["w", "--path"]), &defs).is_ok());
    }

    #[test]
    fn subcommand_index_skips_values_of_string_flags_only() {
        let defs = [Arg::string("cwd", "")];
        assert_eq!(
            find_sub_command_index(&v(&["--cwd", "a", "x"]), &defs),
            Some(2)
        );
        assert_eq!(
            find_sub_command_index(&v(&["--cwd=a", "x"]), &defs),
            Some(1)
        );
        assert_eq!(find_sub_command_index(&v(&["--yes", "x"]), &defs), Some(1));
        assert_eq!(find_sub_command_index(&v(&["--", "x"]), &defs), None);
        assert_eq!(find_sub_command_index(&[], &defs), None);
    }

    const GROUP: Command = Command {
        name: "workspace",
        description: "Group",
        version: None,
        args: &[],
        subs: &[CMD],
    };
    const ROOT: Command = Command {
        name: "navori",
        description: "Root",
        version: Some("1.2.3"),
        args: &[],
        subs: &[GROUP],
    };

    #[test]
    fn run_main_routes_help_unknown_and_missing() {
        let help = run_main(&ROOT, &v(&["workspace", "link", "--cwd", "-h"]), false);
        assert!(matches!(&help, Resolved::Help(t) if t.cmd.name == "link"));
        let help = run_main(&ROOT, &v(&["workspace", "nope", "--help"]), false);
        assert!(matches!(&help, Resolved::Help(t) if t.cmd.name == "workspace"));
        let Resolved::Fail { target, message } = run_main(&ROOT, &v(&["workspace", "nope"]), false)
        else {
            panic!("unknown command must fail");
        };
        assert_eq!(
            (target.cmd.name, message.as_str()),
            ("workspace", "Unknown command nope")
        );
        let Resolved::Fail { message, .. } = run_main(&ROOT, &v(&["workspace"]), false) else {
            panic!("bare group must fail");
        };
        assert_eq!(message, "No command specified.");
        let Resolved::Run { cmd, args, .. } = run_main(
            &ROOT,
            &v(&["--yes", "workspace", "--x", "link", "a"]),
            false,
        ) else {
            panic!("a leaf must run");
        };
        assert_eq!((cmd.name, args.text("name")), ("link", Some("a")));
    }

    #[test]
    fn usage_marks_optional_positionals_and_aliases() {
        let text = render_usage(
            Target {
                cmd: &CMD,
                parent: Some(&GROUP),
            },
            false,
        );
        assert!(
            text.contains("USAGE workspace link [OPTIONS] [NAME]"),
            "{text}"
        );
        assert!(text.contains("-y, --yes"), "{text}");
        assert!(text.contains("--dry-run=<dry_run>"), "{text}");
        let root = render_usage(
            Target {
                cmd: &GROUP,
                parent: Some(&ROOT),
            },
            false,
        );
        assert!(
            root.starts_with("Group (navori workspace v1.2.3)"),
            "{root}"
        );
        assert!(root.ends_with(
            "Use navori workspace <command> --help for more information about a command."
        ));
    }

    const VERDICT: Command = Command {
        name: "accept",
        description: "Record a verdict",
        version: None,
        args: &[
            Arg::positional("ids", "Ids").optional(),
            Arg::string("notes", "Notes"),
            Arg::string("approved-by", "Who"),
            Arg::boolean("fetch", "Fetch first").default_bool(true),
            Arg::string("cwd", "Dir"),
        ],
        subs: &[],
    };

    fn verdict(items: &[&str]) -> Parsed {
        parse_args(&v(items), VERDICT.args).expect("parses")
    }

    #[test]
    fn a_boolean_default_applies_until_negated_or_set() {
        assert!(verdict(&[]).flag("fetch"));
        assert!(!verdict(&["--no-fetch"]).flag("fetch"));
        assert!(!verdict(&["--fetch=false"]).flag("fetch"));
        assert!(verdict(&["--fetch"]).flag("fetch"));
        assert!(verdict(&["--no-fetch", "--"]).get("fetch").is_some());
        assert_eq!(verdict(&["S1"]).get("fetch"), Some(&Value::Bool(true)));
    }

    #[test]
    fn positionals_keep_every_token_even_the_named_one() {
        let parsed = verdict(&["S1", "--cwd", "x", "S2", "--", "--no-fetch"]);
        assert_eq!(parsed.text("ids"), Some("S1"));
        assert_eq!(parsed.positionals(), ["S1", "S2", "--no-fetch"]);
        assert!(parsed.flag("fetch"));
    }

    #[test]
    fn raw_args_are_the_leaf_tokens_unparsed() {
        let root = Command {
            name: "master",
            description: "Group",
            version: None,
            args: &[],
            subs: &[VERDICT],
        };
        let Resolved::Run { args, .. } = run_main(
            &root,
            &v(&["accept", "S1", "--notes", "a", "--notes=b"]),
            false,
        ) else {
            panic!("a leaf must run");
        };
        assert_eq!(args.raw_args(), ["S1", "--notes", "a", "--notes=b"]);
        // citty keeps the last value of a repeated flag.
        assert_eq!(args.text("notes"), Some("b"));
    }

    #[test]
    fn usage_lists_the_default_and_the_negated_flag() {
        let text = render_usage(
            Target {
                cmd: &VERDICT,
                parent: None,
            },
            false,
        );
        assert!(text.contains("Fetch first (Default: true)"), "{text}");
        assert!(text.contains("--no-fetch"), "{text}");
        assert!(text.contains("USAGE accept [OPTIONS] [IDS]"), "{text}");
    }

    #[test]
    fn case_conversions_follow_scule() {
        assert_eq!(camel_case("dry-run"), "dryRun");
        assert_eq!(camel_case("dryRun"), "dryRun");
        assert_eq!(kebab_case("dryRun"), "dry-run");
        assert_eq!(snake_case("dry-run"), "dry_run");
        assert_eq!(kebab_case("URLPath"), "url-path");
    }
}
