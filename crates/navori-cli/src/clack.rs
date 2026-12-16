//! `@clack/prompts` output at its default 80 columns, for the native commands that print through
//! it (spec 0060). The questions themselves are drawn by [`crate::prompt`]. The text is plain;
//! [`paint`] and [`paint_native`] add the glyph colour and the ASCII guides of `TERM=linux`.

use std::io::IsTerminal as _;

use crate::native_io::Output;

/// The SGR open and close codes picocolors gives a clack glyph: `gray` guides, `blue` info,
/// `yellow` warn, `green` success and steps, `red` error.
const fn glyph_color(glyph: char) -> Option<(&'static str, &'static str)> {
    match glyph {
        '│' | '┌' | '└' | '├' => Some(("90", "39")),
        '●' => Some(("34", "39")),
        '▲' => Some(("33", "39")),
        '◆' | '◇' => Some(("32", "39")),
        '■' => Some(("31", "39")),
        _ => None,
    }
}

/// Colours the clack glyph at column 0 of each line of `text` when `on` (a terminal that takes
/// colour), over the plain text the core produced. Only the first character of a line is looked
/// at and nothing after it is touched: clack puts its own `│  ` in front of every line of a
/// message, so a user line that starts with a glyph is never at column 0.
#[must_use]
pub(crate) fn paint(text: &str, on: bool) -> String {
    paint_with(text, on, true)
}

/// [`paint`] for what a native command prints: colour as [`stdout_colors`] decides and, under
/// `TERM=linux`, the ASCII guides clack falls back to there (`isUnicodeSupported()`).
#[must_use]
pub(crate) fn paint_native(text: &str) -> String {
    let unicode = std::env::var_os("TERM").is_none_or(|t| t != "linux");
    paint_with(text, stdout_colors(), unicode)
}

/// `out` with its stdout through [`paint_native`].
#[must_use]
pub(crate) fn paint_output(mut out: Output) -> Output {
    out.stdout = paint_native(&out.stdout);
    out
}

/// clack's ASCII fallback of a Unicode glyph (`@clack/core` `symbols`).
const fn ascii_glyph(glyph: char) -> &'static str {
    match glyph {
        '│' => "|",
        '┌' => "T",
        '└' => "—",
        '├' => "+",
        '●' => "•",
        '▲' => "!",
        '◆' => "*",
        '◇' => "o",
        '■' => "x",
        _ => "",
    }
}

/// The rest of a note's box row in ASCII: `─` to `-`, the corners to `+` and the closing `│` of a
/// body row to `|`. Only called on a line that starts with a glyph.
fn ascii_box(rest: &str) -> String {
    let rest = rest.replace('─', "-").replace(['╮', '╯'], "+");
    let (body, newline) = rest
        .strip_suffix('\n')
        .map_or((rest.as_str(), ""), |b| (b, "\n"));
    match body.strip_suffix('│') {
        Some(inner) => format!("{inner}|{newline}"),
        None => rest,
    }
}

/// [`paint`] that can also write the ASCII guides (`unicode` false).
fn paint_with(text: &str, on: bool, unicode: bool) -> String {
    if !on && unicode {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let mut chars = line.chars();
        let Some((glyph, (open, close))) = chars
            .next()
            .and_then(|c| glyph_color(c).map(|code| (c, code)))
        else {
            out.push_str(line);
            continue;
        };
        let shown = if unicode {
            glyph.to_string()
        } else {
            ascii_glyph(glyph).to_owned()
        };
        if on {
            out.push_str(&format!("\x1b[{open}m{shown}\x1b[{close}m"));
        } else {
            out.push_str(&shown);
        }
        if unicode {
            out.push_str(chars.as_str());
        } else {
            out.push_str(&ascii_box(chars.as_str()));
        }
    }
    out
}

/// picocolors' `open text close` when `on`, the text itself otherwise.
#[must_use]
pub(crate) fn sgr(on: bool, open: &str, close: &str, text: &str) -> String {
    if on {
        format!("\x1b[{open}m{text}\x1b[{close}m")
    } else {
        text.to_owned()
    }
}

/// `brand(suffix)` (`primitives/style.ts`): bold cyan "navori", then the suffix dimmed.
#[must_use]
pub(crate) fn brand(on: bool, suffix: &str) -> String {
    format!(
        "{} {}",
        sgr(on, "1", "22", &sgr(on, "36", "39", "navori")),
        sgr(on, "2", "22", suffix)
    )
}

/// Whether stdout takes colour as picocolors decides it: a terminal, no `NO_COLOR`, `TERM` not
/// `dumb`. `FORCE_COLOR` and `CI` are not read: on a terminal they paint like any other run, and
/// without one the output stays plain.
#[must_use]
pub(crate) fn stdout_colors() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    std::io::stdout().is_terminal()
        && !set("NO_COLOR")
        && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
}

/// `fast-string-width` for the characters Rust measures as one column; `None` for any other
/// (wide, combining, control or unassigned).
#[must_use]
pub(crate) fn width(text: &str) -> Option<usize> {
    text.chars()
        .map(|c| {
            let narrow = matches!(c,
                ' '..='~'
                | '\u{a1}'..='\u{2ff}'
                | '\u{370}'..='\u{3ff}'
                | '\u{400}'..='\u{482}'
                | '\u{2010}'..='\u{2027}'
                | '\u{2190}'..='\u{21ff}'
                | '\u{2713}'
                | '\u{2717}'
                | '\u{2260}'
                | '\u{25cb}'
            );
            narrow.then_some(1)
        })
        .sum()
}

/// Display columns of one character as `fast-string-width` counts them: [`width`] where it knows
/// the answer, else a range estimate (zero for controls, combining and zero-width marks, two for
/// the East Asian wide blocks and emoji, one for the rest). A ceiling: text outside the tables
/// can differ by a column from the TS.
fn cell(c: char) -> usize {
    if let Some(w) = width(c.encode_utf8(&mut [0; 4])) {
        return w;
    }
    match c {
        '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{a0}' | '\u{300}'..='\u{36f}' => 0,
        '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' => 0,
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe6f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{1f300}'..='\u{1faff}'
        | '\u{20000}'..='\u{3fffd}' => 2,
        _ => 1,
    }
}

/// A piece of text for wrapping: an SGR escape (no width) or one character.
struct Unit {
    text: String,
    width: usize,
    escape: bool,
}

/// Splits `text` into [`Unit`]s, keeping `ESC [ ... m` whole.
fn units(text: &str) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            let mut seq = String::from(c);
            for next in chars.by_ref() {
                seq.push(next);
                if next == 'm' {
                    break;
                }
            }
            out.push(Unit {
                text: seq,
                width: 0,
                escape: true,
            });
        } else {
            out.push(Unit {
                text: c.to_string(),
                width: cell(c),
                escape: false,
            });
        }
    }
    out
}

/// Columns `text` takes, SGR escapes excluded.
pub(crate) fn visible_width(text: &str) -> usize {
    units(text).iter().map(|u| u.width).sum()
}

/// `wrapWord`: hard-breaks a word longer than a row, filling the last row first.
fn wrap_word(rows: &mut Vec<String>, word: &str, columns: usize) {
    let parts = units(word);
    let mut visible = rows.last().map_or(0, |row| visible_width(row));
    for (index, unit) in parts.iter().enumerate() {
        if unit.escape {
            if let Some(last) = rows.last_mut() {
                last.push_str(&unit.text);
            }
            continue;
        }
        if visible + unit.width <= columns {
            if let Some(last) = rows.last_mut() {
                last.push_str(&unit.text);
            }
        } else {
            rows.push(unit.text.clone());
            visible = 0;
        }
        visible += unit.width;
        if visible == columns && index + 1 < parts.len() {
            rows.push(String::new());
            visible = 0;
        }
    }
    if visible == 0
        && rows.len() > 1
        && rows.last().is_some_and(|row| !row.is_empty())
        && let Some(last) = rows.pop()
        && let Some(before) = rows.last_mut()
    {
        before.push_str(&last);
    }
}

/// `wrapAnsi(line, columns, { hard: true, trim: false })` for one line: words split on a space,
/// a trailing space stays at the end of a row, a word wider than a row is cut.
fn wrap_line(line: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut rows = vec![String::new()];
    let mut row_length = 0usize;
    for (index, word) in line.split(' ').enumerate() {
        if index != 0 {
            if row_length >= columns {
                rows.push(String::new());
                row_length = 0;
            }
            if let Some(last) = rows.last_mut() {
                last.push(' ');
            }
            row_length += 1;
        }
        let word_length = visible_width(word);
        if word_length > columns {
            let remaining = columns.saturating_sub(row_length);
            let breaks_here = 1 + (word_length - remaining - 1) / columns;
            let breaks_next = (word_length - 1) / columns;
            if breaks_next < breaks_here {
                rows.push(String::new());
            }
            wrap_word(&mut rows, word, columns);
            row_length = rows.last().map_or(0, |row| visible_width(row));
            continue;
        }
        if row_length + word_length > columns && row_length > 0 && word_length > 0 {
            rows.push(String::new());
            row_length = 0;
        }
        if let Some(last) = rows.last_mut() {
            last.push_str(word);
        }
        row_length += word_length;
    }
    rows
}

/// `wrapAnsi(text, columns, { hard: true, trim: false })`, split into rows. An embedded `\n`
/// starts a new paragraph.
pub(crate) fn wrap_ansi(text: &str, columns: usize) -> Vec<String> {
    carry_styles(
        text.split('\n')
            .flat_map(|line| wrap_line(line, columns))
            .collect(),
    )
}

/// The SGR code that closes the style `open` starts, for the styles picocolors writes.
const fn sgr_close(open: u32) -> Option<u32> {
    match open {
        1 | 2 => Some(22),
        3 => Some(23),
        4 => Some(24),
        7 => Some(27),
        9 => Some(29),
        30..=37 | 90..=97 => Some(39),
        40..=47 | 100..=107 => Some(49),
        _ => None,
    }
}

/// wrap-ansi's escape carrying: a style still open at the end of a row is closed there and
/// opened again at the start of the next one, so every row stands on its own.
fn carry_styles(rows: Vec<String>) -> Vec<String> {
    let last = rows.len().saturating_sub(1);
    let mut active: Option<u32> = None;
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let mut out = active.map_or_else(String::new, |open| format!("\x1b[{open}m"));
            out.push_str(&row);
            let mut rest = row.as_str();
            while let Some(at) = rest.find("\x1b[") {
                let tail = &rest[at + 2..];
                let Some(end) = tail.find('m') else { break };
                if let Ok(code) = tail[..end].parse::<u32>() {
                    if active.and_then(sgr_close) == Some(code) {
                        active = None;
                    } else if sgr_close(code).is_some() {
                        active = Some(code);
                    }
                }
                rest = &tail[end + 1..];
            }
            if index != last
                && let Some(close) = active.and_then(sgr_close)
            {
                out.push_str(&format!("\x1b[{close}m"));
            }
            out
        })
        .collect()
}

/// The columns clack lays out for: the terminal's, 80 without one.
pub(crate) fn terminal_columns() -> usize {
    console::Term::stdout()
        .size_checked()
        .map_or(80, |(_, columns)| usize::from(columns))
}

/// `S_BAR`, `S_INFO`, `S_SUCCESS`, `S_WARN` and `S_ERROR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Symbol {
    Bar,
    Info,
    Success,
    Warn,
    Error,
}

impl Symbol {
    const fn glyph(self) -> &'static str {
        match self {
            Self::Bar => "│",
            Self::Info => "●",
            Self::Success => "◆",
            Self::Warn => "▲",
            Self::Error => "■",
        }
    }
}

/// What clack would print, accumulated.
#[derive(Default)]
pub(crate) struct Clack {
    pub(crate) out: Output,
}

impl Clack {
    pub(crate) fn intro(&mut self, title: &str) {
        self.out.stdout.push_str(&format!("┌  {title}\n"));
    }

    pub(crate) fn outro(&mut self, message: &str) {
        self.out.stdout.push_str(&format!("│\n└  {message}\n\n"));
    }

    /// `p.cancel(message)` followed by `process.exit(1)`.
    pub(crate) fn cancel(&mut self, message: &str) {
        self.out.stdout.push_str(&format!("└  {message}\n\n"));
        self.out.code = 1;
    }

    /// `p.cancel(message)` after a question answered no or cancelled: clack does not exit, so the
    /// command returns and the exit code stays 0.
    pub(crate) fn abort(&mut self, message: &str) {
        self.out.stdout.push_str(&format!("└  {message}\n\n"));
    }

    /// `p.log.message(text, { symbol })` (and `info`, `warn`, ...): a bar line, then the first
    /// line after the symbol and the rest after a bar; empty lines keep only their symbol.
    pub(crate) fn log(&mut self, symbol: Symbol, text: &str) {
        let mut lines = vec!["│".to_owned()];
        for (index, line) in text.split('\n').enumerate() {
            let lead = if index == 0 { symbol.glyph() } else { "│" };
            lines.push(if line.is_empty() {
                lead.to_owned()
            } else {
                format!("{lead}  {line}")
            });
        }
        self.out.stdout.push_str(&lines.join("\n"));
        self.out.stdout.push('\n');
    }

    /// `note(message, title)` as clack lays it out on a terminal of `columns`: the message is
    /// wrapped at `columns - 6` and the box grows to its widest row. Total: a character
    /// [`width`] does not know is measured by [`cell`].
    pub(crate) fn note_wrapped(&mut self, message: &str, title: &str, columns: usize) {
        let mut lines = vec![String::new()];
        lines.extend(wrap_ansi(message, columns.saturating_sub(6)));
        lines.push(String::new());
        let widths: Vec<usize> = lines.iter().map(|l| visible_width(l)).collect();
        let n = visible_width(title);
        let t = widths.iter().copied().max().unwrap_or(0).max(n) + 2;
        let mut text = format!(
            "│\n◇  {title} {}╮\n",
            "─".repeat(t.saturating_sub(n + 1).max(1))
        );
        for (line, w) in lines.iter().zip(widths) {
            text.push_str(&format!("│  {line}{}│\n", " ".repeat(t - w)));
        }
        text.push_str(&format!("├{}╯\n", "─".repeat(t + 2)));
        self.out.stdout.push_str(&text);
    }

    /// `note(message, title)`; `None` when a line could wrap at 74 columns or Rust cannot
    /// measure it.
    pub(crate) fn note(&mut self, message: &str, title: &str) -> Option<()> {
        let mut lines = vec![""];
        lines.extend(message.split('\n'));
        lines.push("");
        let widths: Vec<usize> = lines.iter().map(|l| width(l)).collect::<Option<_>>()?;
        if widths.iter().any(|w| *w > 74) {
            return None;
        }
        let n = width(title)?;
        let t = widths.iter().copied().max().unwrap_or(0).max(n) + 2;
        let mut text = format!(
            "│\n◇  {title} {}╮\n",
            "─".repeat(t.saturating_sub(n + 1).max(1))
        );
        for (line, w) in lines.iter().zip(widths) {
            text.push_str(&format!("│  {line}{}│\n", " ".repeat(t - w)));
        }
        text.push_str(&format!("├{}╯\n", "─".repeat(t + 2)));
        self.out.stdout.push_str(&text);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R73
    #[test]
    fn notes_and_logs_draw_like_clack() {
        let mut clack = Clack::default();
        assert_eq!(clack.note("  · a", "T"), Some(()));
        assert_eq!(
            clack.out.stdout,
            "│\n◇  T ─────╮\n│         │\n│    · a  │\n│         │\n├─────────╯\n"
        );
        assert_eq!(Clack::default().note(&"x".repeat(75), "T"), None);
        assert_eq!(Clack::default().note("界", "T"), None);
        assert_eq!(width("⇡ ✓"), Some(3));
        assert_eq!(width("✔"), None);
        let mut clack = Clack::default();
        clack.log(Symbol::Info, "a\n\nb");
        assert_eq!(clack.out.stdout, "│\n●  a\n│\n│  b\n");
    }

    // Covers: R-4
    #[test]
    fn paint_colours_only_the_glyph_at_column_zero() {
        assert_eq!(paint("│\n●  a\n", false), "│\n●  a\n");
        assert_eq!(
            paint("│\n●  a ● b\n", true),
            "\x1b[90m│\x1b[39m\n\x1b[34m●\x1b[39m  a ● b\n"
        );
        // A user line inside a log message sits behind clack's `│  `: only that is painted.
        assert_eq!(
            paint("│  ● mine\n│  ■ x\n", true),
            "\x1b[90m│\x1b[39m  ● mine\n\x1b[90m│\x1b[39m  ■ x\n"
        );
        assert_eq!(paint("plain\nlast", true), "plain\nlast");
    }

    #[test]
    fn paint_with_draws_clack_ascii_guides_for_term_linux() {
        let note = "┌  t\n│\n◇  T ─────╮\n│  a  │\n├─────╯\n│\n●  i\n│  ● mine\n└  bye\n\n";
        assert_eq!(
            paint_with(note, false, false),
            "T  t\n|\no  T -----+\n|  a  |\n+-----+\n|\n•  i\n|  ● mine\n—  bye\n\n"
        );
        assert_eq!(paint_with("└  x\n", true, false), "\x1b[90m—\x1b[39m  x\n");
    }

    // Expected rows come from `fast-wrap-ansi` (clack core 1.5.1) with `{ hard: true, trim: false }`.
    #[test]
    fn wrap_ansi_matches_the_wrap_clack_uses() {
        let cases: [(&str, usize, &[&str]); 9] = [
            ("aaaa bbbb cccc", 9, &["aaaa bbbb", " cccc"]),
            ("aaaa bbbb cccc", 4, &["aaaa", " ", "bbbb", " ", "cccc"]),
            ("abcdefghij klm", 4, &["abcd", "efgh", "ij ", "klm"]),
            ("abcdefgh", 4, &["abcd", "efgh"]),
            ("abcdefghi", 4, &["abcd", "efgh", "i"]),
            ("a  b   c", 3, &["a  ", "b  ", " c"]),
            (
                "one two\nthree four five",
                8,
                &["one two", "three ", "four ", "five"],
            ),
            (
                "日本語のテキスト mix",
                6,
                &["日本語", "のテキ", "スト ", "mix"],
            ),
            ("", 5, &[""]),
        ];
        for (text, columns, expected) in cases {
            assert_eq!(wrap_ansi(text, columns), expected, "{text:?} at {columns}");
        }
    }

    #[test]
    fn wrap_ansi_keeps_escapes_whole_and_out_of_the_width() {
        assert_eq!(visible_width("\x1b[2mab\x1b[22m"), 2);
        let rows = wrap_ansi("\x1b[2mabcd efgh\x1b[22m", 4);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(rows.iter().all(|row| visible_width(row) <= 4), "{rows:?}");
    }

    #[test]
    fn wrap_ansi_closes_and_reopens_a_style_across_rows() {
        let rows = wrap_ansi("\x1b[2maaaa bbbb cccc\x1b[22m", 9);
        assert_eq!(rows, ["\x1b[2maaaa bbbb\x1b[22m", "\x1b[2m cccc\x1b[22m"]);
    }

    #[test]
    fn a_wrapped_note_boxes_the_wrapped_rows() {
        let mut note = Clack::default();
        note.note_wrapped("aaaa bbbb cccc", "T", 15);
        assert_eq!(
            note.out.stdout,
            "│\n◇  T ─────────╮\n│             │\n│  aaaa bbbb  │\n│   cccc      │\n│             │\n├─────────────╯\n"
        );
    }
}
