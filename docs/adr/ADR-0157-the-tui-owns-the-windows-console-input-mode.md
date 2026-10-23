# ADR-0157 — the TUI owns the Windows console input mode

**Status:** Accepted (iteration 58).
**Date:** 2026-10-23.
**Related:** `crates/neko-platform/src/terminal.rs`, `crates/neko-platform/src/lib.rs`,
`crates/neko-platform/Cargo.toml`, `crates/neko-tui/src/app.rs`, `ADR-0155`.

---

## Context

On Windows the maintainer reported a failure that looked like it started after a group switch:

* on the Russian layout, physical `х`/`ъ` still worked as `[`/`]`;
* pressing `]` switched to the next group, then **Down** acted as `[` (previous group);
* **Up** opened the Autostart error (`A`), and **Escape** could not close that modal;
* the group manager (`G`) navigated with the arrows at first, then swallowed presses and froze;
* **Left** in the group manager acted as `D` and tried to delete the WARP group.

The pattern is not a group-switch defect. It is the ANSI input stream:

| Key | Console bytes | What the TUI did |
| --- | --- | --- |
| Down | `ESC [ B` | `[` → previous group |
| Up | `ESC [ A` | `[` → previous group, then `A` → Autostart |
| Left | `ESC [ D` | `[` → previous group, then `D`/Delete |
| Right | `ESC [ C` | `[` → previous group, then `C` → Chain |
| Escape | `ESC` | `Char('\x1b')`, not `KeyCode::Esc`, so no modal closed |

The cause is `ENABLE_VIRTUAL_TERMINAL_INPUT` (`0x0200`) on the **console input buffer**. When it is
set, the console translates a key press into the VT sequence a Unix terminal would send. Crossterm
0.29 has no ANSI **input** parser on Windows: it reads each `KEY_EVENT_RECORD` and maps its virtual key
code. Under VT input the sequence arrives as ordinary characters with no `VK_UP`/`VK_DOWN`, so the
TUI receives `Char('[')`, `Char('A')` and so on — the exact actions above. The literal Escape key
arrives as `Char('\x1b')`, which is why `KeyCode::Esc` handlers never ran.

The flag is a property of the **console**, shared by every process attached to it. Crossterm's
`enable_raw_mode` deliberately preserves it; `disable_raw_mode` preserves it too. A child process can
turn it on while the TUI is running. A fresh console and a plain `powershell.exe` measured mode
`0x01F7` without the flag here, so this was not a default of the terminal; something in the
maintainer's session or a child process enabled it. The TUI cannot assume the flag is clear at start
and cannot assume it stays clear.

`ENABLE_VIRTUAL_TERMINAL_PROCESSING` (`0x0004`) is the **output** flag and is a different setting. It
is not part of this decision.

## Decision

**1. `neko-platform` owns a safe console-input-mode guard.**

`neko-platform::terminal::InputModeGuard` uses the safe `crossterm_winapi` wrapper (already in the
dependency graph through crossterm) because `GetConsoleMode`/`SetConsoleMode` are `unsafe` and this
workspace forbids `unsafe` outright. On Windows `enter()` records whether `ENABLE_VIRTUAL_TERMINAL_INPUT`
was set, clears it, and keeps the console handle. On macOS and Linux the type is a no-op. The public
surface is the guard plus `keep_key_events()`; the mode transform is a pure private function with its
own test.

**2. The event loop clears the flag before it waits and before it reads.**

`run_blocking` calls `keep_key_events()` before `event::poll` and again between a successful poll and
`event::read`. The pre-poll call is the important one: a key pressed while poll waits is translated by
the mode in force at press time. The second call closes the small window in which the poll returned
for a resize and a key arrived before the read.

**3. The guard restores the **flag**, not the whole mode, on drop.**

`TerminalGuard` drops the guard after crossterm's `disable_raw_mode` has restored line input, echo and
processed input. The guard sets `ENABLE_VIRTUAL_TERMINAL_INPUT` back only if the TUI found it set, and
only if it is still clear; it never overwrites flags the shell changed meanwhile. Output processing
and the other console bits are left as the caller set them.

**4. The TUI does not parse VT input itself.**

Mapping `Char('A')`, `Char('D')` or `Char('[')` to arrows in the key table would be a second parser
that guesses when a character is part of a sequence. It would also still run `[`/`A`/`D` for every
arrow while the console stays in VT mode, so group switching and Delete would remain. The fix is to
keep the console generating key events, not to reinterpret the wrong events.

**5. Regression coverage is two-level.**

* `key_event_mode` keeps every bit except `0x0200` (unit test, runs everywhere);
* a real-console test forces the flag, constructs the guard, asserts it is clear, drops the guard and
  asserts it is back; it returns without failing when no console exists (CI, a piped runner).
* The A/B harness starts the pre-fix staged binary and the fixed build in separate consoles, attaches
  to each, forces `0x0200` after startup, and sends keys. The pre-fix binary leaves the flag set, turns
  Up into Autostart, turns Left into Delete and cannot close the delete dialog with Escape; the fixed
  binary clears the flag, moves the group-manager cursor, leaves Left alone and closes with Escape.

## Consequences

**Positive.**

* Arrows are `KeyCode::Up`/`Down`/`Left`/`Right` again, so the group manager navigates instead of
  deleting, and Escape closes modals.
* The fix is at the source of the events, so every existing key binding — including the Russian-layout
  `[`/`]` normalization — keeps its meaning.
* The same guard covers a child process that turns the flag on after the TUI started.
* No `unsafe` enters the workspace and no new crate version enters `Cargo.lock`; `crossterm_winapi`
  was already a transitive dependency at the same version.
* macOS and Linux compile the no-op path; their terminal paths are untouched.

**Costs and limits.**

* The guard is Windows-only by construction. A future Windows terminal that delivers VT input through
  a channel where the console flag cannot be changed would need a different mechanism; that is not the
  console path crossterm uses today.
* The console flag is shared. A child that enables it between the pre-poll clear and the key press can
  still produce one sequence; the next loop clears it. There is no portable way to lock the console
  mode for the whole process lifetime.
* A `SetConsoleMode` failure while entering is reported as a terminal error, like a raw-mode failure.
  The flag is best-effort — the old behavior is never restored intentionally.
* The staged `dist/windows-amd64/nekotui.exe` predates this change. A release build must replace it
  before `just run-package` carries the fix; the setup recipes themselves still do not rebuild the
  application.

## Alternatives rejected

| Alternative | Why not |
| --- | --- |
| Map `Char('A')`, `Char('D')` and `Char('[')` to arrows | guesses which characters are sequence fragments; the leading `[` still switches groups and `D` still deletes |
| Build a VT input parser in `neko-tui` | duplicates crossterm and would have to cover every sequence, modifier and paste form; the console can supply real key events instead |
| Enable VT input and require crossterm to parse it | crossterm 0.29 has no Windows ANSI input parser; enabling it is the failure |
| Ask every child process to restore the console mode | the TUI cannot control a child it did not write, and a crashed child would leave the console broken |
| Clear the flag once at startup only | a child can re-enable it while the TUI runs, which is the reported intermittency in the group manager |
| Change the dependency or the key table | the key table was already correct on macOS; the event source was wrong |
