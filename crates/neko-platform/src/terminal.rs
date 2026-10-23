//! The Windows console input mode the TUI owns while it is running.
//!
//! # Why this exists
//!
//! `ENABLE_VIRTUAL_TERMINAL_INPUT` makes the Windows console translate key presses into the ANSI
//! sequences a Unix terminal would send (`ESC [ A` for Up, `ESC [ B` for Down, and so on). Crossterm
//! 0.29 has no ANSI **input** parser on Windows — it reads `KEY_EVENT_RECORD`s and maps their virtual
//! key codes — so under that flag every arrow arrives as three ordinary characters instead of one
//! `KeyCode::Up`/`Down`/`Left`/`Right`. The leading `ESC` also arrives as `Char('\x1b')` rather than
//! `KeyCode::Esc`, which is why Escape stopped closing modals.
//!
//! The observed failure was exactly that stream: `ESC [ B` ran `[` (previous group), `ESC [ A` ran
//! `A` (autostart) and `ESC [ D` ran `D` (delete). It looked like "the arrows break after switching
//! groups", but the switch was only the first action visible enough to notice; the console was in VT
//! input mode all along.
//!
//! # Why it is not a one-time setup call
//!
//! This is a property of the **console input buffer**, shared by every process attached to that
//! console, and a child process can turn it on. `crossterm::terminal::enable_raw_mode` deliberately
//! preserves it (and `disable_raw_mode` preserves it too), so the TUI cannot assume it starts clear
//! or stays clear. The guard clears it on entry, the event loop clears it again before waiting for
//! and reading a key, and dropping the guard puts the flag back if the shell had it on. Output
//! processing (`ENABLE_VIRTUAL_TERMINAL_PROCESSING`, `0x0004`) is a different flag and is untouched.
//!
//! The console calls themselves are unsafe; this module uses the safe `crossterm_winapi` wrapper
//! that crossterm already depends on, so `neko-tui`'s `forbid(unsafe_code)` still holds.

/// `ENABLE_VIRTUAL_TERMINAL_INPUT`: the console turns keys into VT input sequences.
const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;

/// The mode to read keys with: every flag kept except virtual-terminal **input**.
///
/// Only the one bit is cleared. Line input, echo and processed input are crossterm's business (raw
/// mode owns them), and the output-processing bit must stay as the caller set it.
#[cfg_attr(not(windows), allow(dead_code))]
const fn key_event_mode(mode: u32) -> u32 {
    mode & !ENABLE_VIRTUAL_TERMINAL_INPUT
}

#[cfg(windows)]
mod platform {
    use super::{ENABLE_VIRTUAL_TERMINAL_INPUT, key_event_mode};
    use crossterm_winapi::{ConsoleMode, Handle};
    use std::io;

    /// Clears VT input for as long as this value is alive, then restores the flag it found.
    ///
    /// Restoring only the one bit rather than the whole recorded mode is deliberate: crossterm's
    /// `disable_raw_mode` runs first, and it has its own opinion about line/echo/processed input.
    /// Replaying the whole startup mode here would overwrite that.
    #[derive(Debug)]
    pub struct InputModeGuard {
        console: ConsoleMode,
        virtual_terminal_input: bool,
    }

    impl InputModeGuard {
        /// Take ownership of the console input mode and clear VT input.
        ///
        /// # Errors
        ///
        /// The console handle or mode cannot be read/written. That usually means there is no console
        /// at all, in which case `crossterm`'s raw mode fails for the same reason.
        pub fn enter() -> io::Result<Self> {
            let console = ConsoleMode::from(Handle::current_in_handle()?);
            let mode = console.mode()?;
            let virtual_terminal_input = mode & ENABLE_VIRTUAL_TERMINAL_INPUT != 0;
            if virtual_terminal_input {
                console.set_mode(key_event_mode(mode))?;
            }
            Ok(Self {
                console,
                virtual_terminal_input,
            })
        }

        /// Clear VT input again, without disturbing the flags the console has now.
        ///
        /// Called before `poll` and before `read`: a child process attached to the same console can
        /// set the flag at any time, and a key pressed while `poll` waits is translated by the mode
        /// in force at press time. Checking before `poll` keeps that window as small as this
        /// process can make it.
        ///
        /// # Errors
        ///
        /// The console mode cannot be read or written.
        pub fn keep_key_events(&self) -> io::Result<()> {
            let mode = self.console.mode()?;
            let wanted = key_event_mode(mode);
            if wanted != mode {
                self.console.set_mode(wanted)?;
            }
            Ok(())
        }
    }

    impl Drop for InputModeGuard {
        fn drop(&mut self) {
            if !self.virtual_terminal_input {
                return;
            }
            // Put the flag back only if it is still clear, and never overwrite the other bits: the
            // shell may have changed them while the TUI ran. A failure here cannot be reported from
            // `Drop`, and leaving a console with line/echo wrong would be worse than leaving this.
            if let Ok(mode) = self.console.mode()
                && mode & ENABLE_VIRTUAL_TERMINAL_INPUT == 0
            {
                let _ = self.console.set_mode(mode | ENABLE_VIRTUAL_TERMINAL_INPUT);
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::io;

    /// A no-op on platforms whose terminal already reports key events, not input sequences.
    #[derive(Debug)]
    pub struct InputModeGuard;

    impl InputModeGuard {
        /// Nothing to do outside Windows.
        ///
        /// # Errors
        ///
        /// Never.
        pub fn enter() -> io::Result<Self> {
            Ok(Self)
        }

        /// Nothing to do outside Windows.
        ///
        /// # Errors
        ///
        /// Never.
        pub fn keep_key_events(&self) -> io::Result<()> {
            Ok(())
        }
    }
}

pub use platform::InputModeGuard;

#[cfg(test)]
mod tests {
    use super::key_event_mode;

    #[test]
    fn key_event_mode_clears_virtual_terminal_input_and_nothing_else() {
        let every_flag = 0x0001
            | 0x0002
            | 0x0004
            | 0x0008
            | 0x0010
            | 0x0040
            | 0x0080
            | super::ENABLE_VIRTUAL_TERMINAL_INPUT;
        assert_eq!(
            key_event_mode(every_flag),
            every_flag & !super::ENABLE_VIRTUAL_TERMINAL_INPUT
        );
        assert_eq!(key_event_mode(super::ENABLE_VIRTUAL_TERMINAL_INPUT), 0);
        assert_eq!(key_event_mode(0), 0);
        assert_eq!(key_event_mode(0x0004), 0x0004);
    }

    /// A real console is required; a test runner without one (CI, a piped process) has nothing to
    /// prove and returns instead of failing.
    #[cfg(windows)]
    #[test]
    fn the_guard_clears_vt_input_and_restores_it_on_drop() {
        use crossterm_winapi::{ConsoleMode, Handle};

        // Restores the exact startup mode even if an assertion below panics.
        struct Restore<'a>(&'a ConsoleMode, u32);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                let _ = self.0.set_mode(self.1);
            }
        }

        let Ok(handle) = Handle::current_in_handle() else {
            return;
        };
        let console = ConsoleMode::from(handle);
        let Ok(original) = console.mode() else {
            return;
        };
        let _restore = Restore(&console, original);

        if console
            .set_mode(original | super::ENABLE_VIRTUAL_TERMINAL_INPUT)
            .is_err()
        {
            // Windows older than 10 1511 has no VT input; there is nothing to clear.
            return;
        }

        {
            let guard = super::InputModeGuard::enter().expect("a console mode is readable");
            let cleared = console.mode().expect("a console mode is readable");
            assert_eq!(cleared & super::ENABLE_VIRTUAL_TERMINAL_INPUT, 0);
            drop(guard);
        }

        assert_ne!(
            console.mode().expect("a console mode is readable")
                & super::ENABLE_VIRTUAL_TERMINAL_INPUT,
            0
        );
    }
}
