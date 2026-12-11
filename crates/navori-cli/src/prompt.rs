//! Native interactive prompts (spec 0067): the `confirm` and `select` of `@clack/prompts` with
//! the keys of the frozen TS, drawn on stdout like clack does and read with `console`'s raw key
//! reader. No prompt library sits on top of `console`: the keys are ours, so `q` never cancels.
//!
//! Keys (clack core 1.5.1): Enter submits the current value; `y`/`n` answer a confirm at once;
//! the arrows, `h`/`j`/`k`/`l` and Space toggle a confirm; the arrows and `h`/`j`/`k`/`l` move a
//! select, wrapping around, and Space does nothing there; Esc, Ctrl-C and end of input cancel.
//!
//! The terminal guard (R4) is evaluated at the question, never at start-up, so a command that
//! fails before asking (a missing backup) keeps its own message on a pipe. A pipe is never read.
//!
//! A `SIGINT` that reaches the process while a key is awaited (raw mode switches `ISIG` off, so a
//! Ctrl-C key never raises one) cancels the question and restores the cursor. `signal-hook`
//! cannot hand a signal back to its previous handler, so the two actions it registers stay for
//! the life of the process but are inert outside the read: a flag arms the default action
//! (terminate by the signal, like the TS) everywhere except around the read.

use std::io::{self, IsTerminal as _, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use console::{Key, Term};
use signal_hook::consts::signal::SIGINT;
use signal_hook::flag;

use navori_core::i18n;
use navori_core::render::context::Lang;

use crate::clack::Clack;
use crate::native_io::Output;

/// What the user did with a question.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer<T> {
    /// A value was submitted.
    Picked(T),
    /// Esc, Ctrl-C or end of input: the command must stop without writing.
    Cancelled,
}

/// Why a question could not be asked.
#[derive(Debug)]
pub(crate) enum PromptError {
    /// Stdin or stdout is not a terminal (R4): nothing was read or drawn.
    NotInteractive,
    /// The terminal failed.
    Io(io::Error),
}

/// One choice of a `select` or a `multiselect`: `value` is what a multiselect hands back, `hint`
/// is drawn in parentheses on the active row (and on a selected row of a multiselect).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Opt<'a> {
    pub(crate) value: &'a str,
    pub(crate) label: &'a str,
    pub(crate) hint: Option<&'a str>,
}

/// Judges the raw input of a text question: `Some` is the error to show.
pub(crate) type Validate<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// A free-text question as `@clack/prompts`' `text` takes it.
pub(crate) struct TextSpec<'a> {
    pub(crate) message: &'a str,
    /// Drawn while nothing is typed; never returned.
    pub(crate) placeholder: &'a str,
    /// What an empty submit returns, applied AFTER `validate` (clack 1.x).
    pub(crate) default: &'a str,
    /// Judges the raw input (empty when nothing was typed); `Some` is the error to show.
    pub(crate) validate: Option<&'a Validate<'a>>,
}

/// A source of answers: the terminal in the binary, a script in the tests.
///
/// The questions the wizard adds (`select_hinted`, `text`, `multiselect`) default to "no terminal"
/// so a double that only scripts yes/no and plain selects (the commands of spec 0067) stays as it
/// is; [`Terminal`] and [`Scripted`] override them.
pub(crate) trait Ask {
    /// A yes/no question; `default` is what Enter takes.
    fn confirm(&mut self, message: &str, default: bool) -> Result<Answer<bool>, PromptError>;

    /// One of `labels`; `default` is the index Enter takes.
    fn select(
        &mut self,
        message: &str,
        labels: &[&str],
        default: usize,
    ) -> Result<Answer<usize>, PromptError>;

    /// A `select` whose options may carry a hint; `default` is the index Enter takes.
    fn select_hinted(
        &mut self,
        _message: &str,
        _options: &[Opt<'_>],
        _default: usize,
    ) -> Result<Answer<usize>, PromptError> {
        Err(PromptError::NotInteractive)
    }

    /// A line of text; the answer is the typed text, or `spec.default` when nothing was typed.
    fn text(&mut self, _spec: &TextSpec<'_>) -> Result<Answer<String>, PromptError> {
        Err(PromptError::NotInteractive)
    }

    /// Any number of `options`; the answer holds their values in the order they were selected
    /// (`initial` first). With `required`, an empty submit is refused.
    fn multiselect(
        &mut self,
        _message: &str,
        _options: &[Opt<'_>],
        _initial: &[&str],
        _required: bool,
    ) -> Result<Answer<Vec<String>>, PromptError> {
        Err(PromptError::NotInteractive)
    }
}

/// R4: asks only when input and output are terminals. Pure so a test can state every case; the
/// real caller passes `is_terminal()` of stdin and stdout.
pub(crate) fn ensure_interactive(stdin_tty: bool, stdout_tty: bool) -> Result<(), PromptError> {
    if stdin_tty && stdout_tty {
        Ok(())
    } else {
        Err(PromptError::NotInteractive)
    }
}

/// The error of R4 in the language of `restore` (always the default one), naming the flag that
/// answers the question.
pub(crate) fn not_interactive_message(flag: &str) -> String {
    i18n::prompt_not_interactive(Lang::Es, flag)
}

/// Prints what a command has accumulated so far, so the question comes after its preamble.
pub(crate) fn flush(out: &mut Output) {
    // A closed stream is not an error of the command, as in `Output::emit`.
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(out.stdout.as_bytes());
    let _ = stdout.flush();
    out.stdout.clear();
}

/// The `confirm` of a command that writes only on yes: `true` to go on. On `false` the clack
/// output already holds the end of the run: "Abortado" and exit 0 on no, Esc, Ctrl-C and end of
/// input (R3), the error of R4 and exit 1 without a terminal. Texts in the default language.
pub(crate) fn proceed(clack: &mut Clack, ask: &mut dyn Ask, message: &str, flag: &str) -> bool {
    flush(&mut clack.out);
    match decide(ask, message) {
        Decision::Go => true,
        Decision::Stop => {
            clack.abort(i18n::common_aborted(Lang::Es));
            false
        }
        Decision::NoTerminal => {
            clack.cancel(&not_interactive_message(flag));
            false
        }
        Decision::Failed(error) => {
            clack.out.stderr = failed_message(&error);
            clack.out.code = 1;
            false
        }
    }
}

/// How a yes/no question that gates a write ended.
#[derive(Debug)]
pub(crate) enum Decision {
    /// Yes: the command goes on.
    Go,
    /// No, Esc, Ctrl-C or end of input (R3): stop without writing, exit 0.
    Stop,
    /// No terminal to ask on (R4): stop with exit 1 naming the flag.
    NoTerminal,
    /// The terminal failed.
    Failed(io::Error),
}

/// Asks `message` with default no (R8) and sorts the answer into a [`Decision`]. The caller
/// prints what it has accumulated first and renders the outcome with its own clack and language.
pub(crate) fn decide(ask: &mut dyn Ask, message: &str) -> Decision {
    match ask.confirm(message, false) {
        Ok(Answer::Picked(true)) => Decision::Go,
        Ok(Answer::Picked(false) | Answer::Cancelled) => Decision::Stop,
        Err(PromptError::NotInteractive) => Decision::NoTerminal,
        Err(PromptError::Io(error)) => Decision::Failed(error),
    }
}

/// The stderr line of a terminal that failed.
pub(crate) fn failed_message(error: &io::Error) -> String {
    format!("navori-rust: cannot ask: {error}\n")
}

/// The terminal of the process, as the user sees it.
pub(crate) struct Terminal;

impl Ask for Terminal {
    fn confirm(&mut self, message: &str, default: bool) -> Result<Answer<bool>, PromptError> {
        // The device (and with it the `SIGINT` scope) is dropped when this returns, before any
        // caller writes: a Ctrl-C left over from the question kills the process right there.
        let mut device = TermDevice::open()?;
        confirm(&mut device, message, default).map_err(PromptError::Io)
    }

    fn select(
        &mut self,
        message: &str,
        labels: &[&str],
        default: usize,
    ) -> Result<Answer<usize>, PromptError> {
        let mut device = TermDevice::open()?;
        let options: Vec<Opt<'_>> = labels
            .iter()
            .map(|label| Opt {
                value: "",
                label,
                hint: None,
            })
            .collect();
        select(&mut device, message, &options, default).map_err(PromptError::Io)
    }

    fn select_hinted(
        &mut self,
        message: &str,
        options: &[Opt<'_>],
        default: usize,
    ) -> Result<Answer<usize>, PromptError> {
        let mut device = TermDevice::open()?;
        select(&mut device, message, options, default).map_err(PromptError::Io)
    }

    fn text(&mut self, spec: &TextSpec<'_>) -> Result<Answer<String>, PromptError> {
        let mut device = TermDevice::open()?;
        text(&mut device, spec).map_err(PromptError::Io)
    }

    fn multiselect(
        &mut self,
        message: &str,
        options: &[Opt<'_>],
        initial: &[&str],
        required: bool,
    ) -> Result<Answer<Vec<String>>, PromptError> {
        let mut device = TermDevice::open()?;
        multiselect(&mut device, message, options, initial, required).map_err(PromptError::Io)
    }
}

/// What the loops need from a terminal; scripted in the tests.
trait Device {
    /// The next key; end of input is `UnexpectedEof`, a Ctrl-C is `Key::CtrlC`.
    fn key(&mut self) -> io::Result<Key>;
    /// Whether a `SIGINT` already arrived. A tty Ctrl-C between two reads (the terminal is in
    /// cooked mode then) raises one that no blocked read would see, so it is checked before each.
    fn interrupted(&self) -> bool;
    /// Columns of the terminal.
    fn width(&self) -> usize;
    /// Rows of the terminal (`getRows`: 20 when unknown).
    fn rows(&self) -> usize;
    /// Whether the cursor of a text field may be drawn with SGR escapes.
    fn colors(&self) -> bool;
    /// Erases the last `erase` lines and writes `frame`, one terminal line per entry.
    fn draw(&mut self, frame: &[String], erase: usize) -> io::Result<()>;
    fn show_cursor(&mut self) -> io::Result<()>;
    fn hide_cursor(&mut self) -> io::Result<()>;
}

/// The real thing: stdout for drawing, the raw key reader of `console` for keys.
struct TermDevice {
    term: Term,
    read: ReadScope,
}

impl TermDevice {
    /// Checks R4 and arms the `SIGINT` scope; the scope ends with the device.
    fn open() -> Result<Self, PromptError> {
        ensure_interactive(io::stdin().is_terminal(), io::stdout().is_terminal())?;
        Ok(Self {
            term: Term::stdout(),
            read: ReadScope::enter(),
        })
    }
}

impl Device for TermDevice {
    fn key(&mut self) -> io::Result<Key> {
        let key = self.term.read_key_raw();
        // A signal wakes the read with an error that console reports as Ctrl-C; one that landed
        // between two reads is still a cancel.
        if self.read.take_hit() {
            Ok(Key::CtrlC)
        } else {
            key
        }
    }

    fn interrupted(&self) -> bool {
        self.read.take_hit()
    }

    fn width(&self) -> usize {
        self.term
            .size_checked()
            .map_or(80, |(_, columns)| usize::from(columns))
    }

    fn rows(&self) -> usize {
        self.term
            .size_checked()
            .map_or(20, |(rows, _)| usize::from(rows))
    }

    fn colors(&self) -> bool {
        crate::clack::stdout_colors()
    }

    fn draw(&mut self, frame: &[String], erase: usize) -> io::Result<()> {
        if erase > 0 {
            self.term.clear_last_lines(erase)?;
        }
        for line in frame {
            self.term.write_line(line)?;
        }
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.term.show_cursor()
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.term.hide_cursor()
    }
}

/// The two flags of the `SIGINT` actions.
struct SigintFlags {
    /// `true` outside a read: the default action (terminate by the signal) runs.
    outside: Arc<AtomicBool>,
    /// Set by a signal; a read looks at it.
    hit: Arc<AtomicBool>,
}

static SIGINT_FLAGS: OnceLock<Option<SigintFlags>> = OnceLock::new();

/// Registers the actions on first use. The conditional default goes first: it must see the
/// signal before the flag does, and only fires while `outside` is set.
fn sigint_flags() -> Option<&'static SigintFlags> {
    SIGINT_FLAGS
        .get_or_init(|| {
            let outside = Arc::new(AtomicBool::new(true));
            let hit = Arc::new(AtomicBool::new(false));
            flag::register_conditional_default(SIGINT, Arc::clone(&outside)).ok()?;
            flag::register(SIGINT, Arc::clone(&hit)).ok()?;
            Some(SigintFlags { outside, hit })
        })
        .as_ref()
}

/// While alive, a `SIGINT` cancels the read instead of terminating the process; dropping it
/// restores the default action (B2).
struct ReadScope(Option<&'static SigintFlags>);

impl ReadScope {
    fn enter() -> Self {
        let flags = sigint_flags();
        if let Some(flags) = flags {
            flags.hit.store(false, Ordering::SeqCst);
            flags.outside.store(false, Ordering::SeqCst);
        }
        Self(flags)
    }

    /// Whether a `SIGINT` arrived, consuming it: a signal that cancels a question is answered by
    /// the question ("Abortado", exit 0) and must not be delivered again when the scope ends.
    fn take_hit(&self) -> bool {
        self.0.is_some_and(|f| f.hit.swap(false, Ordering::SeqCst))
    }
}

impl Drop for ReadScope {
    fn drop(&mut self) {
        if let Some(flags) = self.0 {
            close_scope(flags, deliver_default_sigint);
        }
    }
}

/// Ends a scope: the default action is armed again and a `SIGINT` no question consumed (typed in
/// the cooked gap after the last answer, where it only set the flag) is delivered, so a Ctrl-C
/// before the command's writes is not lost.
fn close_scope(flags: &SigintFlags, deliver: impl FnOnce()) {
    flags.outside.store(true, Ordering::SeqCst);
    if flags.hit.swap(false, Ordering::SeqCst) {
        deliver();
    }
}

/// Terminates the process by `SIGINT` itself. `emulate_default_handler` applies the default
/// action for this one delivery, so it does not depend on the order of the registered handlers
/// (a plain `raise` would only set the flag again) and leaves them in place: they live in a
/// `OnceLock` and later scopes need them.
fn deliver_default_sigint() {
    // Only returns if there is no default termination to emulate; nothing more to do then.
    let _ = signal_hook::low_level::emulate_default_handler(SIGINT);
}

/// What a key did to a question.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Continue,
    Submit,
    Cancel,
    /// Enter was refused by the question's validation: the frame shows the error until a key.
    Invalid,
}

/// Esc and Ctrl-C; a read error of kind `Interrupted` is how console reports Ctrl-C too.
fn cancels(key: &Key) -> bool {
    matches!(key, Key::Escape | Key::CtrlC)
}

/// clack's `confirm`: `y`/`n` (any case) answer, movement keys and Space toggle.
fn confirm_key(value: &mut bool, key: &Key) -> Step {
    match key {
        Key::Enter => Step::Submit,
        k if cancels(k) => Step::Cancel,
        Key::Char('y' | 'Y') => {
            *value = true;
            Step::Submit
        }
        Key::Char('n' | 'N') => {
            *value = false;
            Step::Submit
        }
        Key::ArrowUp
        | Key::ArrowDown
        | Key::ArrowLeft
        | Key::ArrowRight
        | Key::Char('h' | 'j' | 'k' | 'l' | ' ') => {
            *value = !*value;
            Step::Continue
        }
        _ => Step::Continue,
    }
}

/// clack's `select`: up/left/`k`/`h` and down/right/`j`/`l` move with wrap-around; Space and any
/// other key do nothing.
fn select_key(cursor: &mut usize, len: usize, key: &Key) -> Step {
    match key {
        Key::Enter => Step::Submit,
        k if cancels(k) => Step::Cancel,
        Key::ArrowUp | Key::ArrowLeft | Key::Char('k' | 'h') => {
            *cursor = cursor.checked_sub(1).unwrap_or(len.saturating_sub(1));
            Step::Continue
        }
        Key::ArrowDown | Key::ArrowRight | Key::Char('j' | 'l') => {
            *cursor = if *cursor + 1 >= len { 0 } else { *cursor + 1 };
            Step::Continue
        }
        _ => Step::Continue,
    }
}

/// Which frame of a question is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Active,
    /// The answer was refused: `▲` and the error under the field.
    Error,
    Submit,
    Cancel,
}

/// Greedy word wrap at `max` columns; a word longer than a line is cut. Columns are chars.
fn wrap(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut used = 0;
        for word in paragraph.split(' ') {
            let mut word = word.to_owned();
            let mut size = word.chars().count();
            if used > 0 && used + 1 + size <= max {
                line.push(' ');
                line.push_str(&word);
                used += 1 + size;
                continue;
            }
            if used > 0 {
                lines.push(std::mem::take(&mut line));
            }
            while size > max {
                let head: String = word.chars().take(max).collect();
                word = word.chars().skip(max).collect();
                size -= max;
                lines.push(head);
            }
            line = word;
            used = size;
        }
        lines.push(line);
    }
    lines
}

/// The head of every frame: a bar, then the message after the step glyph.
fn head(phase: Phase, message: &str, width: usize) -> Vec<String> {
    let glyph = match phase {
        Phase::Active => "◆",
        Phase::Error => "▲",
        Phase::Submit => "◇",
        Phase::Cancel => "■",
    };
    let mut lines = vec!["│".to_owned()];
    for (index, line) in wrap(message, width.saturating_sub(3)).iter().enumerate() {
        let lead = if index == 0 { glyph } else { "│" };
        lines.push(format!("{lead}  {line}"));
    }
    lines
}

fn confirm_frame(phase: Phase, message: &str, value: bool, width: usize) -> Vec<String> {
    let mut frame = head(phase, message, width);
    let shown = if value { "Yes" } else { "No" };
    match phase {
        Phase::Active | Phase::Error => {
            let (yes, no) = if value {
                ("●", "○")
            } else {
                ("○", "●")
            };
            frame.push(format!("│  {yes} Yes / {no} No"));
            frame.push("└".to_owned());
        }
        Phase::Submit => frame.push(format!("│  {shown}")),
        Phase::Cancel => {
            frame.push(format!("│  {shown}"));
            frame.push("│".to_owned());
        }
    }
    frame
}

/// The `select` of `@clack/prompts` 1.8.1: only the active row shows its hint.
fn select_frame(
    phase: Phase,
    message: &str,
    options: &[Opt<'_>],
    cursor: usize,
    width: usize,
) -> Vec<String> {
    let mut frame = head(phase, message, width);
    let chosen = options.get(cursor).map_or("", |o| o.label);
    match phase {
        Phase::Active | Phase::Error => {
            for (index, option) in options.iter().enumerate() {
                let active = index == cursor;
                let mark = if active { "●" } else { "○" };
                let hint = match option.hint {
                    Some(hint) if active => format!(" ({hint})"),
                    _ => String::new(),
                };
                frame.push(format!("│  {mark} {}{hint}", option.label));
            }
            frame.push("│  ↑/↓ to navigate • Enter: confirm".to_owned());
            frame.push("└".to_owned());
        }
        Phase::Submit => frame.push(format!("│  {chosen}")),
        Phase::Cancel => {
            frame.push(format!("│  {chosen}"));
            frame.push("│".to_owned());
        }
    }
    frame
}

/// Runs a question: hides the cursor, redraws after each key, and shows the cursor again on
/// every way out, including a failed read.
fn drive(
    device: &mut dyn Device,
    mut frame: impl FnMut(Phase, usize) -> Vec<String>,
    mut on_key: impl FnMut(&Key) -> Step,
) -> io::Result<bool> {
    let result = (|| {
        device.hide_cursor()?;
        let width = device.width();
        let mut shown = frame(Phase::Active, width);
        device.draw(&shown, 0)?;
        loop {
            // `console` enters raw mode only for each read, so a Ctrl-C typed before the read is a
            // tty SIGINT, seen here through the flag. A SIGINT that lands between this check and
            // console's switch to raw mode (a few syscalls) only sets the flag: the read waits, and
            // the next key, whatever it is, is taken as that Ctrl-C and cancels. Nothing is written
            // either way. Closing that window
            // needs raw mode for the whole question (termios via libc or a new dependency); the
            // residual race is accepted (spec 0067 M1, option A).
            let key = match if device.interrupted() {
                Ok(Key::CtrlC)
            } else {
                device.key()
            } {
                Ok(key) => key,
                // End of input and an interrupted read cancel.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::UnexpectedEof | io::ErrorKind::Interrupted
                    ) =>
                {
                    Key::CtrlC
                }
                Err(e) => return Err(e),
            };
            let step = on_key(&key);
            let phase = match step {
                Step::Continue => Phase::Active,
                Step::Invalid => Phase::Error,
                Step::Submit => Phase::Submit,
                Step::Cancel => Phase::Cancel,
            };
            let next = frame(phase, width);
            device.draw(&next, shown.len())?;
            shown = next;
            match step {
                Step::Continue | Step::Invalid => {}
                Step::Submit => return Ok(true),
                Step::Cancel => return Ok(false),
            }
        }
    })();
    let shown_again = device.show_cursor();
    let submitted = result?;
    shown_again?;
    Ok(submitted)
}

fn confirm(device: &mut dyn Device, message: &str, default: bool) -> io::Result<Answer<bool>> {
    let value = std::cell::Cell::new(default);
    let submitted = drive(
        device,
        |phase, width| confirm_frame(phase, message, value.get(), width),
        |key| {
            let mut current = value.get();
            let step = confirm_key(&mut current, key);
            value.set(current);
            step
        },
    )?;
    Ok(if submitted {
        Answer::Picked(value.get())
    } else {
        Answer::Cancelled
    })
}

fn select(
    device: &mut dyn Device,
    message: &str,
    options: &[Opt<'_>],
    default: usize,
) -> io::Result<Answer<usize>> {
    let cursor = std::cell::Cell::new(default.min(options.len().saturating_sub(1)));
    let submitted = drive(
        device,
        |phase, width| select_frame(phase, message, options, cursor.get(), width),
        |key| {
            let mut current = cursor.get();
            let step = select_key(&mut current, options.len(), key);
            cursor.set(current);
            step
        },
    )?;
    Ok(if submitted {
        Answer::Picked(cursor.get())
    } else {
        Answer::Cancelled
    })
}

/// The cursor of a text field: the block at the end, the character under it in inverse video
/// (when the terminal takes escapes) anywhere else.
fn text_with_cursor(input: &[char], cursor: usize, colors: bool) -> String {
    if cursor >= input.len() {
        let mut shown: String = input.iter().collect();
        shown.push('█');
        return shown;
    }
    let before: String = input[..cursor].iter().collect();
    let under = input[cursor];
    let after: String = input[cursor + 1..].iter().collect();
    if colors {
        format!("{before}\x1b[7m{under}\x1b[27m{after}")
    } else {
        format!("{before}{under}{after}")
    }
}

/// What a text field shows while nothing is typed: the placeholder (its first character in
/// inverse video), or a hidden underscore when it has none.
fn text_placeholder(placeholder: &str, colors: bool) -> String {
    let mut chars = placeholder.chars();
    match chars.next() {
        Some(first) if colors => format!("\x1b[7m{first}\x1b[27m\x1b[2m{}\x1b[22m", chars.as_str()),
        Some(first) => format!("{first}{}", chars.as_str()),
        None if colors => "\x1b[7m\x1b[8m_\x1b[28m\x1b[27m".to_owned(),
        None => "_".to_owned(),
    }
}

/// The state of a text field.
struct TextState {
    input: Vec<char>,
    cursor: usize,
    error: Option<String>,
}

impl TextState {
    fn raw(&self) -> String {
        self.input.iter().collect()
    }
}

/// What a text field answers: the raw input, or `default` when it is empty (clack's `finalize`).
fn text_value(state: &TextState, default: &str) -> String {
    let raw = state.raw();
    if raw.is_empty() {
        default.to_owned()
    } else {
        raw
    }
}

/// The keys of clack's `text` (readline underneath), as far as `console` reports them: printable
/// characters, Backspace (also Ctrl-H), Delete, the arrows, Home/End (also Ctrl-A/Ctrl-E) and
/// Ctrl-U / Ctrl-K / Ctrl-W. Tab does nothing; Esc and Ctrl-C cancel. A key after a refused Enter
/// first clears the error, as clack returns to `active`.
fn text_key(state: &mut TextState, key: &Key, validate: Option<&Validate<'_>>) -> Step {
    state.error = None;
    match key {
        k if cancels(k) => return Step::Cancel,
        Key::Enter => {
            if let Some(message) = validate.and_then(|check| check(&state.raw())) {
                state.error = Some(message);
                // clack re-writes the input into readline, which leaves the cursor at its end.
                state.cursor = state.input.len();
                return Step::Invalid;
            }
            return Step::Submit;
        }
        Key::Backspace => {
            if state.cursor > 0 {
                state.cursor -= 1;
                state.input.remove(state.cursor);
            }
        }
        Key::Del => {
            if state.cursor < state.input.len() {
                state.input.remove(state.cursor);
            }
        }
        Key::ArrowLeft => state.cursor = state.cursor.saturating_sub(1),
        Key::ArrowRight => state.cursor = (state.cursor + 1).min(state.input.len()),
        Key::Home => state.cursor = 0,
        Key::End => state.cursor = state.input.len(),
        // Ctrl-U: delete to the start of the line; Ctrl-K: to its end; Ctrl-W: the word before.
        Key::Char('\u{15}') => {
            state.input.drain(..state.cursor);
            state.cursor = 0;
        }
        Key::Char('\u{b}') => state.input.truncate(state.cursor),
        Key::Char('\u{17}') => {
            let mut start = state.cursor;
            while start > 0 && state.input[start - 1].is_whitespace() {
                start -= 1;
            }
            while start > 0 && !state.input[start - 1].is_whitespace() {
                start -= 1;
            }
            state.input.drain(start..state.cursor);
            state.cursor = start;
        }
        Key::Char(c) if !c.is_control() => {
            state.input.insert(state.cursor, *c);
            state.cursor += 1;
        }
        _ => {}
    }
    Step::Continue
}

/// Hard-wraps every row of a frame at the terminal width, as clack's render does to the whole
/// frame, so the row count the next redraw erases is the real one.
fn wrap_frame(frame: Vec<String>, width: usize) -> Vec<String> {
    frame
        .into_iter()
        .flat_map(|line| crate::clack::wrap_ansi(&line, width))
        .collect()
}

/// clack's `text` frames: the message is NOT prefixed on its wrapped rows (clack wraps the whole
/// frame), a cancelled field shows its value struck through, and a refused Enter shows `▲` and the
/// error under the field.
fn text_frame(
    phase: Phase,
    spec: &TextSpec<'_>,
    state: &TextState,
    width: usize,
    colors: bool,
) -> Vec<String> {
    let value = text_value(state, spec.default);
    let glyph = match phase {
        Phase::Active => "◆",
        Phase::Error => "▲",
        Phase::Submit => "◇",
        Phase::Cancel => "■",
    };
    let mut frame = vec!["│".to_owned(), format!("{glyph}  {}", spec.message)];
    let shown = if state.input.is_empty() {
        text_placeholder(spec.placeholder, colors)
    } else {
        text_with_cursor(&state.input, state.cursor, colors)
    };
    match phase {
        Phase::Active => {
            frame.push(format!("│  {shown}"));
            frame.push("└".to_owned());
        }
        Phase::Error => {
            frame.push(format!("│  {shown}"));
            let error = state.error.as_deref().unwrap_or_default();
            frame.push(format!("└  {error}"));
        }
        Phase::Submit => frame.push(if value.is_empty() {
            "│".to_owned()
        } else {
            format!("│  {value}")
        }),
        Phase::Cancel => {
            let struck = if colors {
                format!("\x1b[9m\x1b[2m{value}\x1b[22m\x1b[29m")
            } else {
                value.clone()
            };
            frame.push(if value.is_empty() {
                "│".to_owned()
            } else {
                format!("│  {struck}")
            });
            if !navori_core::posix::js_trim(&value).is_empty() {
                frame.push("│".to_owned());
            }
        }
    }
    wrap_frame(frame, width)
}

fn text(device: &mut dyn Device, spec: &TextSpec<'_>) -> io::Result<Answer<String>> {
    let state = std::cell::RefCell::new(TextState {
        input: Vec::new(),
        cursor: 0,
        error: None,
    });
    let colors = device.colors();
    let submitted = drive(
        device,
        |phase, width| text_frame(phase, spec, &state.borrow(), width, colors),
        |key| text_key(&mut state.borrow_mut(), key, spec.validate),
    )?;
    Ok(if submitted {
        Answer::Picked(text_value(&state.borrow(), spec.default))
    } else {
        Answer::Cancelled
    })
}

/// The state of a multiselect: the values selected in the order they were selected and the row
/// under the cursor.
struct MultiState {
    value: Vec<String>,
    cursor: usize,
}

/// clack's `multiselect` keys: up/left/`k`/`h` and down/right/`j`/`l` move with wrap-around, Space
/// toggles the row, `a` toggles all (an invert-free "all" when not all are selected, none when all
/// are) and `i` inverts. Enter is refused when `required` and nothing is selected.
fn multiselect_key(state: &mut MultiState, options: &[Opt<'_>], required: bool, key: &Key) -> Step {
    let len = options.len();
    match key {
        k if cancels(k) => return Step::Cancel,
        Key::Enter => {
            if required && state.value.is_empty() {
                return Step::Invalid;
            }
            return Step::Submit;
        }
        Key::ArrowUp | Key::ArrowLeft | Key::Char('k' | 'h') => {
            state.cursor = state.cursor.checked_sub(1).unwrap_or(len.saturating_sub(1));
        }
        Key::ArrowDown | Key::ArrowRight | Key::Char('j' | 'l') => {
            state.cursor = if state.cursor + 1 >= len {
                0
            } else {
                state.cursor + 1
            };
        }
        Key::Char(' ') => {
            if let Some(option) = options.get(state.cursor) {
                match state.value.iter().position(|v| v == option.value) {
                    Some(index) => {
                        state.value.remove(index);
                    }
                    None => state.value.push(option.value.to_owned()),
                }
            }
        }
        Key::Char('a' | 'A') => {
            state.value = if state.value.len() == len {
                Vec::new()
            } else {
                options.iter().map(|o| o.value.to_owned()).collect()
            };
        }
        Key::Char('i' | 'I') => {
            state.value = options
                .iter()
                .filter(|o| !state.value.iter().any(|v| v == o.value))
                .map(|o| o.value.to_owned())
                .collect();
        }
        _ => {}
    }
    Step::Continue
}

/// `limitOptions` of `@clack/prompts`: with a terminal shorter than the list, a window of rows
/// around the cursor and a `...` where it is cut. `style(index, active)` gives the plain text of
/// one option; the budget counts wrapped rows.
fn limit_options(
    count: usize,
    cursor: usize,
    style: &dyn Fn(usize, bool) -> String,
    columns: usize,
    rows: usize,
    column_padding: usize,
    row_padding: usize,
) -> Vec<String> {
    // Row counts go negative in the arithmetic below, as the JS numbers do.
    fn as_int(n: usize) -> isize {
        isize::try_from(n).unwrap_or(isize::MAX)
    }
    /// `I`: how many rows a pass removes, from `from` up to `to` (exclusive), or downwards from
    /// `to - 1` to `from`, until the total fits `budget`.
    fn removals(
        shown: &[Vec<String>],
        total: isize,
        from: isize,
        to: isize,
        budget: isize,
        reverse: bool,
    ) -> (isize, usize) {
        let mut left = total;
        let mut count = 0;
        let indexes: Vec<isize> = if reverse {
            (from..to).rev().collect()
        } else {
            (from..to).collect()
        };
        for i in indexes {
            if let Ok(i) = usize::try_from(i)
                && let Some(entry) = shown.get(i)
            {
                left -= as_int(entry.len());
            }
            count += 1;
            if left <= budget {
                break;
            }
        }
        (left, count)
    }

    let width = columns.saturating_sub(column_padding);
    let fits = rows.saturating_sub(row_padding);
    let window = fits.max(5);
    let mut first = 0usize;
    if cursor + 3 >= window {
        first = (as_int(cursor + 3) - as_int(window))
            .min(as_int(count) - as_int(window))
            .max(0)
            .unsigned_abs();
    }
    let mut above = window < count && first > 0;
    let mut below = window < count && first + window < count;
    let end = (first + window).min(count);
    let mut lines_total = usize::from(above) + usize::from(below);
    let start = first + usize::from(above);
    let stop = end - usize::from(below);
    let mut shown: Vec<Vec<String>> = Vec::new();
    for index in start..stop {
        let wrapped = crate::clack::wrap_ansi(&style(index, index == cursor), width);
        lines_total += wrapped.len();
        shown.push(wrapped);
    }
    if lines_total > fits {
        let (mut cut_head, mut cut_tail) = (0usize, 0usize);
        let mut total = as_int(lines_total);
        let at = as_int(cursor) - as_int(start);
        let mut budget = as_int(fits);
        let len = as_int(shown.len());
        if above {
            (total, cut_head) = removals(&shown, total, 0, at, budget, false);
            if total > budget {
                if !below {
                    budget -= 1;
                }
                (total, cut_tail) = removals(&shown, total, at + 1, len, budget, true);
            }
        } else {
            if !below {
                budget -= 1;
            }
            (total, cut_tail) = removals(&shown, total, at + 1, len, budget, true);
            if total > budget {
                budget -= 1;
                (total, cut_head) = removals(&shown, total, 0, at, budget, false);
            }
        }
        let _ = total;
        if cut_head > 0 {
            above = true;
            shown.drain(..cut_head.min(shown.len()));
        }
        if cut_tail > 0 {
            below = true;
            shown.truncate(shown.len().saturating_sub(cut_tail));
        }
    }
    let mut out = Vec::new();
    if above {
        out.push("...".to_owned());
    }
    out.extend(shown.into_iter().flatten());
    if below {
        out.push("...".to_owned());
    }
    out
}

/// The text of one option of a multiselect: a checkbox, the label and, on the active or a
/// selected row, its hint.
fn multi_row(option: &Opt<'_>, selected: bool, active: bool) -> String {
    let mark = if selected { "◼" } else { "◻" };
    let hint = match option.hint {
        Some(hint) if active || selected => format!(" ({hint})"),
        _ => String::new(),
    };
    format!("{mark} {}{hint}", option.label)
}

/// The two rows under a refused multiselect: the message and the dim key hint.
const MULTI_REFUSED: [&str; 2] = [
    "Please select at least one option.",
    "Press  space  to select,  enter  to submit",
];

fn multiselect_frame(
    phase: Phase,
    message: &str,
    options: &[Opt<'_>],
    state: &MultiState,
    screen: (usize, usize),
) -> Vec<String> {
    let (width, rows) = screen;
    let mut frame = head(phase, message, width);
    let selected = |option: &Opt<'_>| state.value.iter().any(|v| v == option.value);
    let chosen = || -> Vec<&str> {
        options
            .iter()
            .filter(|o| selected(o))
            .map(|o| o.label)
            .collect()
    };
    match phase {
        Phase::Active | Phase::Error => {
            let footer_rows = if phase == Phase::Error {
                MULTI_REFUSED.len() + 1
            } else {
                2 + 1
            };
            let row_padding = frame.len() + 1 + footer_rows;
            let style = |index: usize, active: bool| match options.get(index) {
                Some(option) => multi_row(option, selected(option), active),
                None => String::new(),
            };
            let lines = limit_options(
                options.len(),
                state.cursor,
                &style,
                width,
                rows,
                3,
                row_padding,
            );
            frame.extend(lines.into_iter().map(|line| format!("│  {line}")));
            if phase == Phase::Error {
                frame.push(format!("└  {}", MULTI_REFUSED[0]));
                frame.push(format!("   {}", MULTI_REFUSED[1]));
            } else {
                frame.push("│  ↑/↓ to navigate • Space: select • Enter: confirm".to_owned());
                frame.push("└".to_owned());
            }
        }
        Phase::Submit => {
            let labels = chosen();
            let text = if labels.is_empty() {
                "none".to_owned()
            } else {
                labels.join(", ")
            };
            frame.extend(
                crate::clack::wrap_ansi(&text, width.saturating_sub(3))
                    .into_iter()
                    .map(|line| format!("│  {line}")),
            );
        }
        Phase::Cancel => {
            let labels = chosen();
            if labels.is_empty() {
                frame.push("│".to_owned());
            } else {
                frame.extend(
                    crate::clack::wrap_ansi(&labels.join(", "), width.saturating_sub(3))
                        .into_iter()
                        .map(|line| format!("│  {line}")),
                );
                frame.push("│".to_owned());
            }
        }
    }
    frame
}

fn multiselect(
    device: &mut dyn Device,
    message: &str,
    options: &[Opt<'_>],
    initial: &[&str],
    required: bool,
) -> io::Result<Answer<Vec<String>>> {
    let state = std::cell::RefCell::new(MultiState {
        value: initial.iter().map(|v| (*v).to_owned()).collect(),
        cursor: 0,
    });
    let rows = device.rows();
    let submitted = drive(
        device,
        |phase, width| multiselect_frame(phase, message, options, &state.borrow(), (width, rows)),
        |key| multiselect_key(&mut state.borrow_mut(), options, required, key),
    )?;
    Ok(if submitted {
        Answer::Picked(state.into_inner().value)
    } else {
        Answer::Cancelled
    })
}

/// Scripted answers for the tests of the commands that ask.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Scripted {
    answers: std::collections::VecDeque<Result<Answer<bool>, ()>>,
    selects: std::collections::VecDeque<Result<Answer<usize>, ()>>,
    texts: std::collections::VecDeque<Result<Answer<String>, ()>>,
    multis: std::collections::VecDeque<Result<Answer<Vec<String>>, ()>>,
    /// The messages asked, in order.
    pub(crate) asked: Vec<String>,
    /// The labels offered by each select or multiselect, in order.
    pub(crate) offered: Vec<Vec<String>>,
    /// The hints offered by each hinted select or multiselect, in order.
    pub(crate) hints: Vec<Vec<Option<String>>>,
    /// The default of each confirm, in order.
    pub(crate) confirm_defaults: Vec<bool>,
    /// The default index of each select, in order.
    pub(crate) select_defaults: Vec<usize>,
    /// `(placeholder, default)` of each text, in order.
    pub(crate) text_specs: Vec<(String, String)>,
    /// The errors `validate` refused a scripted text with, in order.
    pub(crate) rejected: Vec<String>,
    /// `(initial values, required)` of each multiselect, in order.
    pub(crate) multi_specs: Vec<(Vec<String>, bool)>,
}

#[cfg(test)]
impl Scripted {
    /// `Ok(answer)` answers; `Err(())` is a command asking without a terminal.
    pub(crate) fn new(answers: Vec<Result<Answer<bool>, ()>>) -> Self {
        Self {
            answers: answers.into(),
            ..Self::default()
        }
    }

    /// The answers of the selects; `Err(())` is a select asked without a terminal.
    pub(crate) fn with_selects(mut self, selects: Vec<Result<Answer<usize>, ()>>) -> Self {
        self.selects = selects.into();
        self
    }

    /// The raw texts typed into the text fields. A text `validate` refuses is recorded in
    /// `rejected` and the next one is taken, as the field asks again.
    pub(crate) fn with_texts(mut self, texts: Vec<Result<Answer<String>, ()>>) -> Self {
        self.texts = texts.into();
        self
    }

    /// The values the multiselects submit.
    pub(crate) fn with_multis(mut self, multis: Vec<Result<Answer<Vec<String>>, ()>>) -> Self {
        self.multis = multis.into();
        self
    }
}

#[cfg(test)]
impl Ask for Scripted {
    fn confirm(&mut self, message: &str, default: bool) -> Result<Answer<bool>, PromptError> {
        self.asked.push(message.to_owned());
        self.confirm_defaults.push(default);
        match self.answers.pop_front() {
            Some(Ok(answer)) => Ok(answer),
            _ => Err(PromptError::NotInteractive),
        }
    }

    fn select(
        &mut self,
        message: &str,
        labels: &[&str],
        default: usize,
    ) -> Result<Answer<usize>, PromptError> {
        self.asked.push(message.to_owned());
        self.select_defaults.push(default);
        self.offered
            .push(labels.iter().map(|l| (*l).to_owned()).collect());
        match self.selects.pop_front() {
            Some(Ok(answer)) => Ok(answer),
            _ => Err(PromptError::NotInteractive),
        }
    }

    fn select_hinted(
        &mut self,
        message: &str,
        options: &[Opt<'_>],
        default: usize,
    ) -> Result<Answer<usize>, PromptError> {
        self.hints
            .push(options.iter().map(|o| o.hint.map(str::to_owned)).collect());
        let labels: Vec<&str> = options.iter().map(|o| o.label).collect();
        self.select(message, &labels, default)
    }

    fn text(&mut self, spec: &TextSpec<'_>) -> Result<Answer<String>, PromptError> {
        self.asked.push(spec.message.to_owned());
        self.text_specs
            .push((spec.placeholder.to_owned(), spec.default.to_owned()));
        loop {
            match self.texts.pop_front() {
                Some(Ok(Answer::Picked(raw))) => {
                    if let Some(error) = spec.validate.and_then(|check| check(&raw)) {
                        self.rejected.push(error);
                        continue;
                    }
                    let value = if raw.is_empty() {
                        spec.default.to_owned()
                    } else {
                        raw
                    };
                    return Ok(Answer::Picked(value));
                }
                Some(Ok(Answer::Cancelled)) => return Ok(Answer::Cancelled),
                _ => return Err(PromptError::NotInteractive),
            }
        }
    }

    fn multiselect(
        &mut self,
        message: &str,
        options: &[Opt<'_>],
        initial: &[&str],
        required: bool,
    ) -> Result<Answer<Vec<String>>, PromptError> {
        self.asked.push(message.to_owned());
        self.offered
            .push(options.iter().map(|o| o.label.to_owned()).collect());
        self.hints
            .push(options.iter().map(|o| o.hint.map(str::to_owned)).collect());
        self.multi_specs
            .push((initial.iter().map(|v| (*v).to_owned()).collect(), required));
        loop {
            match self.multis.pop_front() {
                Some(Ok(Answer::Picked(values))) => {
                    if required && values.is_empty() {
                        self.rejected.push(MULTI_REFUSED[0].to_owned());
                        continue;
                    }
                    return Ok(Answer::Picked(values));
                }
                Some(Ok(Answer::Cancelled)) => return Ok(Answer::Cancelled),
                _ => return Err(PromptError::NotInteractive),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use std::collections::VecDeque;

    /// A terminal that plays keys back and records what is drawn.
    struct Fake {
        keys: VecDeque<io::Result<Key>>,
        width: usize,
        log: Vec<String>,
        cursor_visible: bool,
        interrupted: bool,
    }

    impl Fake {
        fn new(keys: Vec<io::Result<Key>>) -> Self {
            Self {
                keys: keys.into(),
                width: 80,
                log: Vec::new(),
                cursor_visible: true,
                interrupted: false,
            }
        }

        fn keys(keys: &[Key]) -> Self {
            Self::new(keys.iter().cloned().map(Ok).collect())
        }
    }

    impl Device for Fake {
        fn key(&mut self) -> io::Result<Key> {
            self.keys.pop_front().unwrap_or_else(|| {
                Err(io::Error::new(io::ErrorKind::UnexpectedEof, "end of input"))
            })
        }
        fn interrupted(&self) -> bool {
            self.interrupted
        }
        fn width(&self) -> usize {
            self.width
        }
        fn rows(&self) -> usize {
            24
        }
        fn colors(&self) -> bool {
            false
        }
        fn draw(&mut self, frame: &[String], erase: usize) -> io::Result<()> {
            self.log.push(format!("erase {erase}"));
            self.log.extend(frame.iter().cloned());
            Ok(())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            self.cursor_visible = true;
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            self.cursor_visible = false;
            Ok(())
        }
    }

    fn ask_confirm(keys: &[Key], default: bool) -> (Answer<bool>, Fake) {
        let mut device = Fake::keys(keys);
        let answer = confirm(&mut device, "Sure?", default).expect("confirm");
        (answer, device)
    }

    fn opts<'a>(labels: &[&'a str]) -> Vec<Opt<'a>> {
        labels
            .iter()
            .map(|label| Opt {
                value: label,
                label,
                hint: None,
            })
            .collect()
    }

    fn ask_select(keys: &[Key], default: usize) -> (Answer<usize>, Fake) {
        let mut device = Fake::keys(keys);
        let options = opts(&["a", "b", "c"]);
        let answer = select(&mut device, "Pick", &options, default).expect("select");
        (answer, device)
    }

    // Covers: R2
    #[test]
    fn enter_takes_the_default() {
        assert_eq!(ask_confirm(&[Key::Enter], false).0, Answer::Picked(false));
        assert_eq!(ask_confirm(&[Key::Enter], true).0, Answer::Picked(true));
        assert_eq!(ask_select(&[Key::Enter], 1).0, Answer::Picked(1));
    }

    #[test]
    fn y_and_n_answer_a_confirm_at_once() {
        for (key, expected) in [
            (Key::Char('y'), true),
            (Key::Char('Y'), true),
            (Key::Char('n'), false),
            (Key::Char('N'), false),
        ] {
            // Nothing after the letter: it submitted on its own.
            let (answer, _) = ask_confirm(std::slice::from_ref(&key), !expected);
            assert_eq!(answer, Answer::Picked(expected), "{key:?}");
        }
    }

    #[test]
    fn movement_keys_and_space_toggle_a_confirm() {
        for key in [
            Key::ArrowRight,
            Key::ArrowLeft,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Char('h'),
            Key::Char('j'),
            Key::Char('k'),
            Key::Char('l'),
            Key::Char(' '),
        ] {
            let (answer, _) = ask_confirm(&[key.clone(), Key::Enter], false);
            assert_eq!(answer, Answer::Picked(true), "{key:?}");
        }
        let (answer, _) = ask_confirm(&[Key::ArrowRight, Key::ArrowLeft, Key::Enter], false);
        assert_eq!(answer, Answer::Picked(false));
    }

    #[test]
    fn arrows_move_a_select_and_wrap() {
        assert_eq!(
            ask_select(&[Key::ArrowDown, Key::Enter], 0).0,
            Answer::Picked(1)
        );
        assert_eq!(
            ask_select(&[Key::ArrowUp, Key::Enter], 0).0,
            Answer::Picked(2)
        );
        assert_eq!(
            ask_select(
                &[Key::Char('j'), Key::Char('j'), Key::Char('j'), Key::Enter],
                0
            )
            .0,
            Answer::Picked(0)
        );
        assert_eq!(
            ask_select(&[Key::Char('k'), Key::Enter], 1).0,
            Answer::Picked(0)
        );
    }

    #[test]
    fn space_and_q_do_not_submit_or_cancel() {
        // Space leaves the select where it was; Enter then takes the default.
        assert_eq!(
            ask_select(&[Key::Char(' '), Key::Enter], 1).0,
            Answer::Picked(1)
        );
        // `q` is not a cancel key: the next Enter still answers.
        assert_eq!(
            ask_select(&[Key::Char('q'), Key::Enter], 2).0,
            Answer::Picked(2)
        );
        assert_eq!(
            ask_confirm(&[Key::Char('q'), Key::Enter], true).0,
            Answer::Picked(true)
        );
    }

    // Covers: R3
    #[test]
    fn esc_ctrl_c_and_end_of_input_cancel_and_show_the_cursor() {
        for keys in [
            vec![Ok(Key::Escape)],
            vec![Ok(Key::CtrlC)],
            vec![],
            vec![Err(io::Error::new(io::ErrorKind::Interrupted, "signal"))],
        ] {
            let mut device = Fake::new(keys);
            let answer = confirm(&mut device, "Sure?", false).expect("confirm");
            assert_eq!(answer, Answer::Cancelled);
            assert!(device.cursor_visible, "the cursor is shown after a cancel");
            assert!(
                device.log.iter().any(|l| l.starts_with("■  Sure?")),
                "the cancel frame is drawn: {:?}",
                device.log
            );
        }
        let mut device = Fake::keys(&[Key::ArrowDown, Key::Escape]);
        let answer = select(&mut device, "Pick", &opts(&["a", "b"]), 0).expect("select");
        assert_eq!(answer, Answer::Cancelled);
        assert!(device.cursor_visible);
    }

    // A SIGINT that landed before the read cancels without reading: the read would block for ever.
    #[test]
    fn a_sigint_seen_before_the_read_cancels_without_reading() {
        let mut device = Fake::keys(&[Key::Enter]);
        device.interrupted = true;
        let answer = confirm(&mut device, "Sure?", true).expect("confirm");
        assert_eq!(answer, Answer::Cancelled);
        assert_eq!(device.keys.len(), 1, "no key was read");
        assert!(device.cursor_visible);
    }

    #[test]
    fn a_failed_read_still_shows_the_cursor() {
        let mut device = Fake::new(vec![Err(io::Error::other("boom"))]);
        assert!(confirm(&mut device, "Sure?", false).is_err());
        assert!(device.cursor_visible);
    }

    #[test]
    fn frames_follow_clack() {
        assert_eq!(
            confirm_frame(Phase::Active, "Sure?", false, 80),
            ["│", "◆  Sure?", "│  ○ Yes / ● No", "└"]
        );
        assert_eq!(
            confirm_frame(Phase::Submit, "Sure?", true, 80),
            ["│", "◇  Sure?", "│  Yes"]
        );
        assert_eq!(
            confirm_frame(Phase::Cancel, "Sure?", false, 80),
            ["│", "■  Sure?", "│  No", "│"]
        );
        assert_eq!(
            select_frame(Phase::Active, "Pick", &opts(&["a", "b"]), 1, 80),
            [
                "│",
                "◆  Pick",
                "│  ○ a",
                "│  ● b",
                "│  ↑/↓ to navigate • Enter: confirm",
                "└"
            ]
        );
        assert_eq!(
            select_frame(Phase::Submit, "Pick", &opts(&["a", "b"]), 1, 80),
            ["│", "◇  Pick", "│  b"]
        );
    }

    #[test]
    fn wrapping_keeps_every_line_inside_the_terminal() {
        assert_eq!(wrap("aaa bbb ccc", 7), ["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("one\ntwo", 80), ["one", "two"]);
        let frame = confirm_frame(Phase::Active, &"palabra ".repeat(20), true, 40);
        assert!(frame.iter().all(|l| l.chars().count() <= 40), "{frame:?}");
        // A continuation line keeps the bar, so the frame stays a column.
        assert!(frame[2].starts_with("│  "));
    }

    fn typed(text: &str) -> Vec<Key> {
        text.chars().map(Key::Char).collect()
    }

    fn ask_text(
        keys: &[Key],
        default: &str,
        validate: Option<&Validate<'_>>,
    ) -> (Answer<String>, Fake) {
        let mut device = Fake::keys(keys);
        let spec = TextSpec {
            message: "Name",
            placeholder: "my-app",
            default,
            validate,
        };
        let answer = text(&mut device, &spec).expect("text");
        (answer, device)
    }

    // Covers: R2
    #[test]
    fn text_returns_what_is_typed_or_the_default_on_an_empty_submit() {
        let mut keys = typed("abc");
        keys.push(Key::Enter);
        assert_eq!(
            ask_text(&keys, "dflt", None).0,
            Answer::Picked("abc".to_owned())
        );
        assert_eq!(
            ask_text(&[Key::Enter], "dflt", None).0,
            Answer::Picked("dflt".to_owned())
        );
        // No default: an empty submit is the empty string, never the placeholder.
        assert_eq!(
            ask_text(&[Key::Enter], "", None).0,
            Answer::Picked(String::new())
        );
        // Whitespace is a value, not an empty submit: the caller trims.
        assert_eq!(
            ask_text(&[Key::Char(' '), Key::Enter], "dflt", None).0,
            Answer::Picked(" ".to_owned())
        );
    }

    // clack 1.x validates the raw input BEFORE the default replaces an empty one.
    #[test]
    fn text_validates_the_raw_input_before_the_default_applies() {
        let seen = std::cell::RefCell::new(Vec::new());
        let validate = |raw: &str| {
            seen.borrow_mut().push(raw.to_owned());
            raw.is_empty().then(|| "empty".to_owned())
        };
        let mut keys = vec![Key::Enter];
        keys.extend(typed("x"));
        keys.push(Key::Enter);
        let (answer, device) = ask_text(&keys, "dflt", Some(&validate));
        assert_eq!(answer, Answer::Picked("x".to_owned()));
        assert_eq!(
            *seen.borrow(),
            ["", "x"],
            "the empty submit was judged empty"
        );
        assert!(
            device.log.iter().any(|line| line.as_str() == "└  empty"),
            "the refusal is drawn under the field: {:?}",
            device.log
        );
        assert!(device.log.iter().any(|line| line.starts_with("▲  Name")));
    }

    #[test]
    fn text_editing_keys_move_insert_and_delete() {
        let mut keys = typed("abc");
        keys.extend([Key::ArrowLeft, Key::Backspace, Key::Char('X'), Key::Enter]);
        assert_eq!(
            ask_text(&keys, "", None).0,
            Answer::Picked("aXc".to_owned())
        );
        let mut keys = typed("abc");
        keys.extend([Key::Home, Key::Del, Key::End, Key::Char('!'), Key::Enter]);
        assert_eq!(
            ask_text(&keys, "", None).0,
            Answer::Picked("bc!".to_owned())
        );
        let mut keys = typed("one two");
        keys.extend([Key::Char('\u{17}'), Key::Char('2'), Key::Enter]);
        assert_eq!(
            ask_text(&keys, "", None).0,
            Answer::Picked("one 2".to_owned())
        );
        let mut keys = typed("abcd");
        keys.extend([
            Key::ArrowLeft,
            Key::ArrowLeft,
            Key::Char('\u{15}'),
            Key::Enter,
        ]);
        assert_eq!(ask_text(&keys, "", None).0, Answer::Picked("cd".to_owned()));
        // Tab does nothing and `q` is a letter: neither cancels.
        let mut keys = vec![Key::Tab];
        keys.extend(typed("q"));
        keys.push(Key::Enter);
        assert_eq!(ask_text(&keys, "", None).0, Answer::Picked("q".to_owned()));
    }

    // Covers: R3
    #[test]
    fn text_cancels_on_esc_ctrl_c_and_end_of_input() {
        for keys in [
            vec![Ok(Key::Char('a')), Ok(Key::Escape)],
            vec![Ok(Key::CtrlC)],
            vec![],
        ] {
            let mut device = Fake::new(keys);
            let spec = TextSpec {
                message: "Name",
                placeholder: "",
                default: "",
                validate: None,
            };
            assert_eq!(text(&mut device, &spec).expect("text"), Answer::Cancelled);
            assert!(device.cursor_visible);
        }
    }

    #[test]
    fn text_frames_follow_clack() {
        let spec = TextSpec {
            message: "Name",
            placeholder: "my-app",
            default: "dflt",
            validate: None,
        };
        let state = |input: &str, cursor: usize, error: Option<&str>| TextState {
            input: input.chars().collect(),
            cursor,
            error: error.map(str::to_owned),
        };
        assert_eq!(
            text_frame(Phase::Active, &spec, &state("", 0, None), 80, false),
            ["│", "◆  Name", "│  my-app", "└"]
        );
        assert_eq!(
            text_frame(Phase::Active, &spec, &state("ab", 2, None), 80, false),
            ["│", "◆  Name", "│  ab█", "└"]
        );
        assert_eq!(
            text_frame(Phase::Active, &spec, &state("ab", 1, None), 80, false),
            ["│", "◆  Name", "│  ab", "└"]
        );
        assert_eq!(
            text_frame(Phase::Error, &spec, &state("ab", 2, Some("bad")), 80, false),
            ["│", "▲  Name", "│  ab█", "└  bad"]
        );
        assert_eq!(
            text_frame(Phase::Submit, &spec, &state("", 0, None), 80, false),
            ["│", "◇  Name", "│  dflt"]
        );
        // A cancelled empty field still shows the default it would have become, then a bar.
        assert_eq!(
            text_frame(Phase::Cancel, &spec, &state("", 0, None), 80, false),
            ["│", "■  Name", "│  dflt", "│"]
        );
        let bare = TextSpec {
            default: "",
            ..spec
        };
        assert_eq!(
            text_frame(Phase::Cancel, &bare, &state("", 0, None), 80, false),
            ["│", "■  Name", "│"]
        );
        assert_eq!(
            text_frame(Phase::Submit, &bare, &state("", 0, None), 80, false),
            ["│", "◇  Name", "│"]
        );
        // The message is not prefixed on its wrapped rows: clack wraps the whole frame.
        let long = TextSpec {
            message: "aaaa bbbb",
            ..bare
        };
        assert_eq!(
            text_frame(Phase::Active, &long, &state("", 0, None), 8, false)[1..3],
            ["◆  aaaa ", "bbbb"]
        );
    }

    fn ask_multi(keys: &[Key], initial: &[&str], required: bool) -> (Answer<Vec<String>>, Fake) {
        let mut device = Fake::keys(keys);
        let options: Vec<Opt<'_>> = ["claude", "codex", "pi"]
            .iter()
            .map(|v| Opt {
                value: v,
                label: v,
                hint: None,
            })
            .collect();
        let answer =
            multiselect(&mut device, "Engines", &options, initial, required).expect("multi");
        (answer, device)
    }

    fn names(values: &[&str]) -> Answer<Vec<String>> {
        Answer::Picked(values.iter().map(|v| (*v).to_owned()).collect())
    }

    // Covers: R2
    #[test]
    fn multiselect_returns_the_values_in_selection_order() {
        // initialValues first, then each toggle appends: `pi` before `claude`.
        let keys = [
            Key::Char(' '),
            Key::ArrowDown,
            Key::ArrowDown,
            Key::Char(' '),
            Key::Enter,
        ];
        assert_eq!(
            ask_multi(&keys, &["codex"], false).0,
            names(&["codex", "claude", "pi"])
        );
        let keys = [Key::Char(' '), Key::Char(' '), Key::Enter];
        assert_eq!(ask_multi(&keys, &["claude"], false).0, names(&["claude"]));
        assert_eq!(
            ask_multi(&[Key::Enter], &["pi", "claude"], false).0,
            names(&["pi", "claude"])
        );
        assert_eq!(ask_multi(&[Key::Enter], &[], false).0, names(&[]));
    }

    #[test]
    fn multiselect_a_toggles_all_and_i_inverts() {
        assert_eq!(
            ask_multi(&[Key::Char('a'), Key::Enter], &["pi"], false).0,
            names(&["claude", "codex", "pi"])
        );
        assert_eq!(
            ask_multi(&[Key::Char('a'), Key::Char('a'), Key::Enter], &[], false).0,
            names(&[])
        );
        assert_eq!(
            ask_multi(&[Key::Char('i'), Key::Enter], &["codex"], false).0,
            names(&["claude", "pi"])
        );
    }

    #[test]
    fn multiselect_moves_with_arrows_and_vim_keys_and_wraps() {
        let keys = [Key::Char('k'), Key::Char(' '), Key::Enter];
        assert_eq!(ask_multi(&keys, &[], false).0, names(&["pi"]));
        let keys = [
            Key::Char('j'),
            Key::Char('l'),
            Key::Char('j'),
            Key::Char(' '),
            Key::Enter,
        ];
        assert_eq!(ask_multi(&keys, &[], false).0, names(&["claude"]));
        // `q` is not a cancel key.
        assert_eq!(
            ask_multi(&[Key::Char('q'), Key::Enter], &[], false).0,
            names(&[])
        );
    }

    // `required` refuses an empty submit and the next key goes back to the active frame.
    #[test]
    fn multiselect_required_refuses_an_empty_submit() {
        let keys = [Key::Enter, Key::Char(' '), Key::Enter];
        let (answer, device) = ask_multi(&keys, &[], true);
        assert_eq!(answer, names(&["claude"]));
        let error = device
            .log
            .iter()
            .position(|l| l.as_str() == "└  Please select at least one option.")
            .expect("the refusal is drawn");
        assert_eq!(
            device.log[error + 1],
            "   Press  space  to select,  enter  to submit"
        );
        assert!(device.log.iter().any(|l| l.starts_with("▲  Engines")));
    }

    // Covers: R3
    #[test]
    fn multiselect_cancels_on_esc_ctrl_c_and_end_of_input() {
        for keys in [vec![Ok(Key::Escape)], vec![Ok(Key::CtrlC)], vec![]] {
            let mut device = Fake::new(keys);
            let options = opts(&["a"]);
            assert_eq!(
                multiselect(&mut device, "Pick", &options, &["a"], true).expect("multi"),
                Answer::Cancelled
            );
            assert!(device.cursor_visible);
        }
    }

    #[test]
    fn multiselect_frames_follow_clack() {
        let options = [
            Opt {
                value: "a",
                label: "Alpha",
                hint: Some("first"),
            },
            Opt {
                value: "b",
                label: "Beta",
                hint: Some("second"),
            },
            Opt {
                value: "c",
                label: "Gamma",
                hint: None,
            },
        ];
        let state = MultiState {
            value: vec!["b".to_owned()],
            cursor: 0,
        };
        // Hints show on the active row and on selected rows, not on the others.
        assert_eq!(
            multiselect_frame(Phase::Active, "Pick", &options, &state, (80, 24)),
            [
                "│",
                "◆  Pick",
                "│  ◻ Alpha (first)",
                "│  ◼ Beta (second)",
                "│  ◻ Gamma",
                "│  ↑/↓ to navigate • Space: select • Enter: confirm",
                "└"
            ]
        );
        // The submit frame lists the labels in OPTION order, `none` when empty.
        let both = MultiState {
            value: vec!["c".to_owned(), "a".to_owned()],
            cursor: 0,
        };
        assert_eq!(
            multiselect_frame(Phase::Submit, "Pick", &options, &both, (80, 24)),
            ["│", "◇  Pick", "│  Alpha, Gamma"]
        );
        let none = MultiState {
            value: Vec::new(),
            cursor: 0,
        };
        assert_eq!(
            multiselect_frame(Phase::Submit, "Pick", &options, &none, (80, 24)),
            ["│", "◇  Pick", "│  none"]
        );
        assert_eq!(
            multiselect_frame(Phase::Cancel, "Pick", &options, &none, (80, 24)),
            ["│", "■  Pick", "│"]
        );
        assert_eq!(
            multiselect_frame(Phase::Cancel, "Pick", &options, &state, (80, 24)),
            ["│", "■  Pick", "│  Beta", "│"]
        );
    }

    // A terminal shorter than the list shows a window around the cursor with `...` where it is cut.
    #[test]
    fn limit_options_windows_a_long_list_around_the_cursor() {
        let style =
            |index: usize, active: bool| format!("{}{index}", if active { ">" } else { " " });
        let all = limit_options(4, 0, &style, 80, 24, 3, 6);
        assert_eq!(all, [">0", " 1", " 2", " 3"]);
        // 12 rows of room, minus 6 of padding: a window of 6 rows with the `...` markers.
        let top = limit_options(12, 0, &style, 80, 12, 3, 6);
        assert_eq!(top, [">0", " 1", " 2", " 3", " 4", "..."]);
        let middle = limit_options(12, 6, &style, 80, 12, 3, 6);
        assert_eq!(middle, ["...", " 4", " 5", ">6", " 7", "..."]);
        let end = limit_options(12, 11, &style, 80, 12, 3, 6);
        assert_eq!(end, ["...", " 7", " 8", " 9", " 10", ">11"]);
        // A budget smaller than the window cuts the rows below the cursor first (clack's `I`).
        let tight = limit_options(12, 0, &style, 80, 7, 3, 6);
        assert_eq!(tight, [">0", "..."]);
    }

    #[test]
    fn a_select_hint_shows_only_on_the_active_row() {
        let options = [
            Opt {
                value: "",
                label: "Coexist",
                hint: Some("add what is missing"),
            },
            Opt {
                value: "",
                label: "Replace",
                hint: Some("backup first"),
            },
        ];
        assert_eq!(
            select_frame(Phase::Active, "How?", &options, 1, 80),
            [
                "│",
                "◆  How?",
                "│  ○ Coexist",
                "│  ● Replace (backup first)",
                "│  ↑/↓ to navigate • Enter: confirm",
                "└"
            ]
        );
        assert_eq!(
            select_frame(Phase::Submit, "How?", &options, 1, 80),
            ["│", "◇  How?", "│  Replace"]
        );
    }

    // Covers: R4
    #[test]
    fn the_guard_wants_a_terminal_on_input_and_output() {
        assert!(ensure_interactive(true, true).is_ok());
        for (stdin_tty, stdout_tty) in [(false, true), (true, false), (false, false)] {
            assert!(matches!(
                ensure_interactive(stdin_tty, stdout_tty),
                Err(PromptError::NotInteractive)
            ));
        }
        assert!(not_interactive_message("--yes").contains("--yes"));
    }

    // Covers: R4
    #[test]
    fn proceed_reports_each_outcome_the_ts_way() {
        let run = |answer: Result<Answer<bool>, ()>| {
            let mut clack = Clack::default();
            let mut ask = Scripted::new(vec![answer]);
            let go = proceed(&mut clack, &mut ask, "Sure?", "--yes");
            (go, clack.out.stdout, clack.out.code)
        };
        assert_eq!(run(Ok(Answer::Picked(true))), (true, String::new(), 0));
        for stop in [Ok(Answer::Picked(false)), Ok(Answer::Cancelled)] {
            assert_eq!(run(stop), (false, "└  Abortado\n\n".to_owned(), 0));
        }
        let (go, text, code) = run(Err(()));
        assert!(!go && code == 1 && text.contains("--yes"), "{text}");
    }

    // The signal registry is process-wide, so one test walks the whole life of a scope.
    #[test]
    fn a_sigint_is_caught_only_inside_a_read() {
        let flags = sigint_flags().expect("registered");
        assert!(
            flags.outside.load(Ordering::SeqCst),
            "the default action is armed before any read"
        );
        {
            let scope = ReadScope::enter();
            assert!(!flags.outside.load(Ordering::SeqCst));
            assert!(!scope.take_hit());
            signal_hook::low_level::raise(SIGINT).expect("raise");
            // Consumed as a cancel would: the drop below must not deliver it, or the runner dies.
            assert!(
                scope.take_hit(),
                "a SIGINT during the read is seen, not fatal"
            );
        }
        assert!(
            flags.outside.load(Ordering::SeqCst),
            "the default action is back after the read"
        );
        // A new read starts clean.
        assert!(!ReadScope::enter().take_hit());
    }

    // A real SIGINT would kill the runner, so the delivery is injected and counted.
    #[test]
    fn a_sigint_nobody_consumed_is_delivered_when_the_scope_closes() {
        let delivered = |hit: bool, consumed: bool| {
            let flags = SigintFlags {
                outside: Arc::new(AtomicBool::new(false)),
                hit: Arc::new(AtomicBool::new(hit)),
            };
            if consumed {
                assert!(flags.hit.swap(false, Ordering::SeqCst));
            }
            let mut calls = 0;
            close_scope(&flags, || calls += 1);
            assert!(flags.outside.load(Ordering::SeqCst), "default armed again");
            assert!(!flags.hit.load(Ordering::SeqCst), "flag cleared");
            calls
        };
        assert_eq!(delivered(true, false), 1, "left set: delivered once");
        assert_eq!(
            delivered(true, true),
            0,
            "consumed by a cancel: not delivered"
        );
        assert_eq!(delivered(false, false), 0, "nothing arrived: not delivered");
    }
}
