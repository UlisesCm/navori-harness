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

/// A source of answers: the terminal in the binary, a script in the tests.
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
        select(&mut device, message, labels, default).map_err(PromptError::Io)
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
#[allow(dead_code, reason = "first caller is `sync` (M3)")]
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
        Phase::Active => {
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

#[allow(dead_code, reason = "first caller is `sync` (M3)")]
fn select_frame(
    phase: Phase,
    message: &str,
    labels: &[&str],
    cursor: usize,
    width: usize,
) -> Vec<String> {
    let mut frame = head(phase, message, width);
    let chosen = labels.get(cursor).copied().unwrap_or_default();
    match phase {
        Phase::Active => {
            for (index, label) in labels.iter().enumerate() {
                let mark = if index == cursor { "●" } else { "○" };
                frame.push(format!("│  {mark} {label}"));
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
                Step::Submit => Phase::Submit,
                Step::Cancel => Phase::Cancel,
            };
            let next = frame(phase, width);
            device.draw(&next, shown.len())?;
            shown = next;
            match step {
                Step::Continue => {}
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

#[allow(dead_code, reason = "first caller is `sync` (M3)")]
fn select(
    device: &mut dyn Device,
    message: &str,
    labels: &[&str],
    default: usize,
) -> io::Result<Answer<usize>> {
    let cursor = std::cell::Cell::new(default.min(labels.len().saturating_sub(1)));
    let submitted = drive(
        device,
        |phase, width| select_frame(phase, message, labels, cursor.get(), width),
        |key| {
            let mut current = cursor.get();
            let step = select_key(&mut current, labels.len(), key);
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

/// Scripted answers for the tests of the commands that ask.
#[cfg(test)]
pub(crate) struct Scripted {
    answers: std::collections::VecDeque<Result<Answer<bool>, ()>>,
    selects: std::collections::VecDeque<Result<Answer<usize>, ()>>,
    /// The messages asked, in order.
    pub(crate) asked: Vec<String>,
    /// The labels offered by each select, in order.
    pub(crate) offered: Vec<Vec<String>>,
}

#[cfg(test)]
impl Scripted {
    /// `Ok(answer)` answers; `Err(())` is a command asking without a terminal.
    pub(crate) fn new(answers: Vec<Result<Answer<bool>, ()>>) -> Self {
        Self {
            answers: answers.into(),
            selects: std::collections::VecDeque::new(),
            asked: Vec::new(),
            offered: Vec::new(),
        }
    }

    /// The answers of the selects; `Err(())` is a select asked without a terminal.
    pub(crate) fn with_selects(mut self, selects: Vec<Result<Answer<usize>, ()>>) -> Self {
        self.selects = selects.into();
        self
    }
}

#[cfg(test)]
impl Ask for Scripted {
    fn confirm(&mut self, message: &str, _default: bool) -> Result<Answer<bool>, PromptError> {
        self.asked.push(message.to_owned());
        match self.answers.pop_front() {
            Some(Ok(answer)) => Ok(answer),
            _ => Err(PromptError::NotInteractive),
        }
    }

    fn select(
        &mut self,
        message: &str,
        labels: &[&str],
        _default: usize,
    ) -> Result<Answer<usize>, PromptError> {
        self.asked.push(message.to_owned());
        self.offered
            .push(labels.iter().map(|l| (*l).to_owned()).collect());
        match self.selects.pop_front() {
            Some(Ok(answer)) => Ok(answer),
            _ => Err(PromptError::NotInteractive),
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

    fn ask_select(keys: &[Key], default: usize) -> (Answer<usize>, Fake) {
        let mut device = Fake::keys(keys);
        let answer = select(&mut device, "Pick", &["a", "b", "c"], default).expect("select");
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
        let answer = select(&mut device, "Pick", &["a", "b"], 0).expect("select");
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
            select_frame(Phase::Active, "Pick", &["a", "b"], 1, 80),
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
            select_frame(Phase::Submit, "Pick", &["a", "b"], 1, 80),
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
