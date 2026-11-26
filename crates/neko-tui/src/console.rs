//! The one reader of the console, and the ANSI decoder it feeds.
//!
//! # Why the TUI needs a reader instead of `event::poll` in the render loop
//!
//! Iteration 58 cleared the Windows console's `ENABLE_VIRTUAL_TERMINAL_INPUT` flag before every
//! `poll`/`read` in the render loop, and that was not enough: the loop redraws a frame between the
//! clear and the wait, and a child process attached to the same console can set the flag at any
//! moment, so a key pressed in that window still arrived as `ESC [ A` — the reported "stutters, then
//! works a second later". The flag is a property of the **console input buffer**, shared by every
//! process attached to the console, and no amount of clearing from the render loop can close a window
//! whose length is the frame time.
//!
//! So the console gets one owner for the whole session. [`ConsoleInput`] starts a thread that
//!
//! * takes [`neko_platform::terminal::InputModeGuard`] and keeps it alive for as long as the TUI runs,
//! * re-asserts the mode immediately before **every** read (not before every frame), and
//! * is the only place crossterm events are read.
//!
//! The render loop then consumes a channel and never touches the console. A child that flips the flag
//! now costs at most one 15 ms poll slice, instead of a frame.
//!
//! # Why a decoder on top of that
//!
//! Owning the mode is the fix; the decoder is what makes the fix *hold*. The flag can be set by
//! something this process cannot see (a shell hook, a debugger, another agent in the same console), and
//! when it is set the console reports an arrow as three ordinary characters. [`VtDecoder`] turns those
//! sequences back into the key the user pressed, so the interface behaves the same either way.
//!
//! Only one thing needs care: `Esc` is both a key and the introducer of every sequence. A pending
//! `ESC` is therefore held for [`ESC_FLUSH`] and:
//!
//! * if a continuation arrives first, it becomes the key the sequence names,
//! * if anything else arrives first, the held `ESC` is delivered as `KeyCode::Esc` **before** that
//!   key, so no keystroke is swallowed,
//! * if nothing arrives, [`VtDecoder::tick`] delivers it after the timeout.
//!
//! On Unix crossterm's own parser already produces `KeyCode::Esc` and real `KeyCode::Up`, so the
//! decoder never sees `Char('\x1b')` there and stays inert — the macOS path is unchanged.

use crossterm::event::{self, Event as CEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// How long the console is polled for before the loop is given a chance to flush a pending `ESC`.
///
/// Small on purpose: it is also the worst-case latency of a lone `Esc` reaching the interface (two
/// slices plus [`ESC_FLUSH`]). Fifteen milliseconds is 66 wakeups a second on an idle console, which
/// is cheaper than the 40 the render loop already made.
const POLL_SLICE: Duration = Duration::from_millis(15);

/// How long a pending `ESC` waits for a sequence to continue before it is delivered as `Esc`.
///
/// A real arrow's continuation arrives with the other two bytes in the same console read — the gap is
/// microseconds — while a human pressing `Esc` and then `[` takes far longer. Thirty milliseconds is
/// the same order the terminal emulators use and is imperceptible as a modal close.
pub const ESC_FLUSH: Duration = Duration::from_millis(30);

/// The console reader: a thread that owns the input mode and the only reader of crossterm events.
///
/// Dropping it stops the thread and restores the console mode the shell had. A closed channel means
/// the thread died — a real failure, because nothing else in the process reads keys — and
/// [`Self::next_event`] reports it as an error rather than returning "no input" forever, which would
/// leave the interface drawing a frame twice a second with no way to quit.
#[derive(Debug)]
pub struct ConsoleInput {
    events: Receiver<CEvent>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ConsoleInput {
    /// Start the reader.
    ///
    /// # Errors
    ///
    /// The console cannot be opened or its mode cannot be read/written, or the thread could not be
    /// started. All three mean the interface could not receive a key press, so the TUI must not start.
    pub fn spawn() -> io::Result<Self> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (event_tx, events) = mpsc::channel::<CEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("nekotui-console".to_owned())
            .spawn(move || read_console(&ready_tx, &event_tx, &thread_stop))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                events,
                stop,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(io::Error::other(error))
            }
            // The thread died before it reported: treat it as an unusable console.
            Err(_) => {
                let _ = thread.join();
                Err(io::Error::other("the console reader did not start"))
            }
        }
    }

    /// The next event, or `None` when `timeout` elapsed with nothing to report.
    ///
    /// # Errors
    ///
    /// The reader thread is gone. This is fatal for the interface and the caller turns it into a
    /// terminal error, exactly as it did for a failed `event::read`.
    pub fn next_event(&self, timeout: Duration) -> io::Result<Option<CEvent>> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Ok(Some(event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(io::Error::other(
                "the console reader stopped; no key press can reach the interface",
            )),
        }
    }

    /// Whether the console behind this reader has hung up (a closed terminal, a vanished pty).
    ///
    /// The reader itself cannot answer once that happens: crossterm 0.29 spins inside its own
    /// `event::poll` on tty EOF and never returns, so the render loop asks the kernel directly.
    /// [`neko_platform::terminal::stdin_hung_up`] explains why this is the only place still able to
    /// notice, and why a false positive is harmless.
    #[must_use]
    pub fn hung_up(&self) -> bool {
        neko_platform::terminal::stdin_hung_up()
    }
}

impl Drop for ConsoleInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Bounded, because the thread is not always able to see the flag: on a hung-up tty
        // crossterm's reader is stuck in its own retry loop (`read` returns `Ok(0)` forever), so an
        // unconditional join would trade one closed terminal for a process pinned at one core —
        // the reported leftover. A live console wakes from `poll` within [`POLL_SLICE`] and joins in
        // milliseconds; anything slower is a console that is already gone, and detaching the thread
        // is enough because the process is on its way out.
        let deadline = Instant::now() + Duration::from_millis(250);
        while !thread.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if thread.is_finished() {
            let _ = thread.join();
        } else {
            tracing::warn!(
                "the console reader did not stop; leaving it detached as the process exits"
            );
        }
    }
}

/// The reader thread: own the mode, read keys, decode sequences, hand events on.
fn read_console(ready: &Sender<Result<(), String>>, events: &Sender<CEvent>, stop: &AtomicBool) {
    let input_mode = match neko_platform::terminal::InputModeGuard::enter() {
        Ok(input_mode) => input_mode,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    let mut decoder = VtDecoder::new();
    while !stop.load(Ordering::Relaxed) {
        // Immediately before the wait rather than once a frame: this is the read this mode governs.
        let _ = input_mode.keep_key_events();
        match event::poll(POLL_SLICE) {
            Ok(true) => match event::read() {
                Ok(CEvent::Key(key)) => {
                    for decoded in decoder.feed(key, Instant::now()) {
                        if events.send(CEvent::Key(decoded)).is_err() {
                            return;
                        }
                    }
                }
                Ok(other) => {
                    // A resize between the bytes of a sequence is not the sequence's continuation.
                    for decoded in decoder.flush(Instant::now()) {
                        if events.send(CEvent::Key(decoded)).is_err() {
                            return;
                        }
                    }
                    if events.send(other).is_err() {
                        return;
                    }
                }
                Err(_) => return,
            },
            Ok(false) => {}
            Err(_) => return,
        }
        for decoded in decoder.tick(Instant::now()) {
            if events.send(CEvent::Key(decoded)).is_err() {
                return;
            }
        }
    }
}

/// What a partial escape sequence is currently waiting for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Partial {
    /// A bare `ESC` was read; it is either `Esc` or the introducer of a sequence.
    Escape,
    /// `ESC [` was read; the parameters so far are kept so garbage can be replayed.
    Csi(String),
    /// `ESC O` was read (the SS3 form a few hosts use for arrows).
    Ss3,
}

/// Turns the characters a console in VT-input mode sends back into key events.
///
/// The decoder is a pure state machine over [`KeyEvent`]s: it holds at most one pending `ESC` and
/// never blocks. That is what makes it testable without a terminal, and it is also why it can be
/// enabled unconditionally — on a platform whose terminal driver already parses sequences it simply
/// never sees `Char('\x1b')`.
#[derive(Debug, Default)]
pub struct VtDecoder {
    pending: Option<(Partial, Instant)>,
}

impl VtDecoder {
    /// A decoder with nothing pending.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether an `ESC` is being held back waiting for its continuation.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Feed one key event, returning everything that is now decidable.
    ///
    /// Usually this is the event itself. It is empty while an `ESC` is held, and it is several events
    /// when a held `ESC` is released as `Esc` beside the key that ended the wait.
    pub fn feed(&mut self, key: KeyEvent, now: Instant) -> Vec<KeyEvent> {
        // A release is not a press (`ADR-0155`): it must not continue or end a sequence, and holding
        // it back would double the ordering logic for nothing.
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }
        let Some((partial, _)) = self.pending.take() else {
            if is_escape(&key) {
                self.pending = Some((Partial::Escape, now));
                return Vec::new();
            }
            return vec![key];
        };
        match partial {
            Partial::Escape => match plain_char(&key) {
                Some('[') => {
                    self.pending = Some((Partial::Csi(String::new()), now));
                    Vec::new()
                }
                Some('O') => {
                    self.pending = Some((Partial::Ss3, now));
                    Vec::new()
                }
                // Not a sequence: the held ESC was a real Escape press, and this key follows it.
                _ => {
                    let mut out = vec![escape_key()];
                    out.extend(self.feed(key, now));
                    out
                }
            },
            Partial::Ss3 => match plain_char(&key) {
                Some(final_byte @ ('A' | 'B' | 'C' | 'D' | 'H' | 'F')) => {
                    vec![arrow_key(final_byte, KeyModifiers::NONE)]
                }
                // `ESC O` alone is the Shift+Tab form on some hosts (`ESC O Z` is rare, but the
                // `ESC [ Z` spelling below is the one conhost sends).
                Some('Z') => vec![KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)],
                _ => {
                    let mut out = vec![escape_key()];
                    out.extend(self.feed(key, now));
                    out
                }
            },
            Partial::Csi(params) => match plain_char(&key) {
                Some(character) if character.is_ascii_digit() || character == ';' => {
                    let mut params = params;
                    params.push(character);
                    self.pending = Some((Partial::Csi(params), now));
                    Vec::new()
                }
                Some(final_byte) if csi_key(&params, final_byte).is_some() => {
                    vec![csi_key(&params, final_byte).expect("checked above")]
                }
                // Anything else is not the sequence we thought we were reading. The `ESC [` and the
                // parameters are delivered as they were typed rather than dropped: a keystroke the
                // user made must never vanish because a decoder guessed wrong.
                other => {
                    let mut out = vec![escape_key()];
                    out.extend(
                        std::iter::once('[')
                            .chain(params.chars())
                            .filter_map(|character| char_key(character, KeyModifiers::NONE)),
                    );
                    if let Some(character) = other
                        && let Some(key) = char_key(character, KeyModifiers::NONE)
                    {
                        out.push(key);
                    } else if other.is_none() {
                        out.extend(self.feed(key, now));
                    }
                    out
                }
            },
        }
    }

    /// Deliver a held `ESC` if it has waited longer than [`ESC_FLUSH`].
    pub fn tick(&mut self, now: Instant) -> Vec<KeyEvent> {
        match &self.pending {
            Some((_, at)) if now.duration_since(*at) >= ESC_FLUSH => {
                self.pending = None;
                vec![escape_key()]
            }
            _ => Vec::new(),
        }
    }

    /// Deliver a held `ESC` unconditionally, for an event that is not a key (a resize, say).
    pub fn flush(&mut self, _now: Instant) -> Vec<KeyEvent> {
        self.pending
            .take()
            .map(|_| vec![escape_key()])
            .unwrap_or_default()
    }
}

/// The key an `ESC` press is: `KeyCode::Esc`, which every modal's close arm matches.
fn escape_key() -> KeyEvent {
    KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
}

/// The character a key event carries, or `None` for anything with a modifier.
///
/// A modifier changes the meaning: `Alt+[` is not the introducer of a CSI sequence, whatever the byte
/// the console reported. Sequence bytes are always unmodified.
fn plain_char(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(character) if key.modifiers.is_empty() => Some(character),
        _ => None,
    }
}

/// A printable character as a press, for replaying a sequence that turned out not to be one.
fn char_key(character: char, modifiers: KeyModifiers) -> Option<KeyEvent> {
    Some(KeyEvent::new(KeyCode::Char(character), modifiers))
}

/// Whether this event is the `ESC` character rather than the `Esc` key.
///
/// Under `ENABLE_VIRTUAL_TERMINAL_INPUT` conhost reports the Escape key as `Char('\x1b')`; without it
/// crossterm maps the virtual key and reports `KeyCode::Esc`. Both spellings mean the same press.
fn is_escape(key: &KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('\x1b')) && !key.modifiers.contains(KeyModifiers::CONTROL)
}

/// The key a final byte of `ESC O <byte>` names.
fn arrow_key(final_byte: char, modifiers: KeyModifiers) -> KeyEvent {
    let code = match final_byte {
        'A' => KeyCode::Up,
        'B' => KeyCode::Down,
        'C' => KeyCode::Right,
        'D' => KeyCode::Left,
        'H' => KeyCode::Home,
        'F' => KeyCode::End,
        _ => KeyCode::Esc,
    };
    KeyEvent::new(code, modifiers)
}

/// The key `ESC [ <params> <final>` names, or `None` when the bytes are not a sequence this console
/// can produce.
///
/// The grammar conhost emits is `ESC [ [`? `1 ; <modifier>`] <A|B|C|D|H|F|Z>` and `ESC [ <n> ~`, where
/// `<modifier>` is the `1 + bits` form every terminal uses (1 = Shift, 2 = Alt, 4 = Ctrl). Only the
/// keys the interface binds are decoded; a sequence naming nothing becomes `None` and the caller
/// replays its bytes rather than guessing at a key.
fn csi_key(params: &str, final_byte: char) -> Option<KeyEvent> {
    let modifiers = modifiers_from(params);
    match final_byte {
        'A' | 'B' | 'C' | 'D' | 'H' | 'F' => Some(arrow_key(final_byte, modifiers)),
        'Z' => Some(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
        '~' => {
            let first = params.split(';').next().unwrap_or_default();
            let code = match first {
                "1" | "7" => KeyCode::Home,
                "2" => KeyCode::Insert,
                "3" => KeyCode::Delete,
                "4" | "8" => KeyCode::End,
                "5" => KeyCode::PageUp,
                "6" => KeyCode::PageDown,
                _ => return None,
            };
            Some(KeyEvent::new(code, modifiers))
        }
        _ => None,
    }
}

/// The modifiers `ESC [ 1 ; <n>` names, in the `1 + bits` form.
fn modifiers_from(params: &str) -> KeyModifiers {
    let Some(modifier) = params.split(';').next_back() else {
        return KeyModifiers::NONE;
    };
    let Ok(value) = modifier.parse::<u8>() else {
        return KeyModifiers::NONE;
    };
    let Some(bits) = value.checked_sub(1) else {
        return KeyModifiers::NONE;
    };
    let mut modifiers = KeyModifiers::NONE;
    if bits & 1 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if bits & 2 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if bits & 4 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    modifiers
}

#[cfg(test)]
mod tests;
