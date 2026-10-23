# ADR-0158 — the console reader owns the session, and a sequence is decoded rather than hoped away

**Status:** Accepted (iteration 59). Supersedes the mechanism of `ADR-0157`, not its diagnosis.
**Date:** 2026-10-23.
**Related:** `crates/neko-tui/src/console.rs` (new), `crates/neko-tui/src/app.rs`,
`crates/neko-platform/src/terminal.rs`, `crates/neko-runtime/src/zapret/carrier.rs`,
`crates/neko-platform/src/process.rs`, `ADR-0155`, `ADR-0157`.

---

## Context

`ADR-0157` diagnosed the Windows failure correctly: `ENABLE_VIRTUAL_TERMINAL_INPUT` (`0x0200`) on the
console input buffer makes the console report an arrow as the ANSI sequence `ESC [ A`, and crossterm
0.29 has no ANSI **input** parser on Windows. Its fix cleared the flag on entry and again immediately
before `event::poll`/`event::read` in the render loop.

The maintainer's live run after that iteration found it **still intermittently broken**:

* navigation occasionally "stutters" — an arrow press lags, then works;
* an arrow sometimes runs the action of a character in the sequence (Up → Autostart, which is `A`);
* it recovers by itself a second later;
* the zapret container start and the LAN-share key froze the interface for about ten seconds, during
  which keys pressed were part of the same report.

Two defects are behind that, and only one of them is about the mode.

**1. The clear was on the wrong clock.** The render loop clears the flag, then *draws a frame*, then
waits up to 25 ms for a key. A child process attached to the same console can set the flag after the
clear, so a key pressed in that window is translated by the mode in force at press time — a window whose
length is the frame time, not a race this process can win by clearing more often from the same thread.

**2. Nothing stopped a child from setting it.** The carrier runs `wsl.exe` → `docker` for every exit
operation with inherited stdio (`carrier.rs::output_streams_owned`) and no creation flags, although
`neko_platform::process` already provides `console_hiding_flags()` and the DNS path uses it. A console
application that enables VT input for itself leaves the flag set on a console it shares with us.

The ten-second freeze is a separate defect with the same shape as the ones already fixed for the views
(see `ADR-0159` for the LAN share, and the code comments in `app.rs`): the two exit keys ran
`rt.block_on(client.zapret_exits())` and, for `shift+-`, the whole container re-creation — `docker run`
— on the render thread. In embedded mode those futures execute their body on the caller's thread, so
the freeze is the container runtime's latency, not a slow engine.

## Decision

**1. One reader thread owns the console for the session.**

`neko_tui::console::ConsoleInput::spawn` starts a thread that takes
`neko_platform::terminal::InputModeGuard`, re-asserts the mode immediately before **every** read, reads
crossterm events, decodes them, and forwards them over a channel. The render loop consumes the channel
and never calls `event::poll`/`event::read` again, so the mode is owned by the thread that is actually
waiting on the console rather than by the thread that is drawing. A child that flips the flag now costs
at most one 15 ms poll slice.

**2. A held `ESC` is decided by what follows it, or by a timeout.**

`VtDecoder` is a pure state machine over `KeyEvent`s: `ESC`, `ESC [ …`, `ESC O …` and the `~` family
are decoded to `Up`/`Down`/`Left`/`Right`/`Home`/`End`/`PageUp`/`PageDown`/`Delete`/`Insert`, with the
`1 + bits` modifier field. A lone `ESC` is delivered as `KeyCode::Esc` after `ESC_FLUSH` (30 ms), or
immediately (and *before* the following key) when an ordinary key arrives first. A sequence this decoder
does not know is **replayed** as `Esc` plus its characters: a keystroke the user made must never vanish
because a decoder guessed wrong.

This is not the "second parser" `ADR-0157` rejected. That decision rejected *interpreting characters in
the key table*, which would still let `[`/`A`/`D` act while the console stays in VT mode, and would guess
on every character of every frame. Here the interpretation lives at the event source, only for byte
streams a console produced by itself, and the primary fix is still "keep the console in key-event mode".

**3. Children never share this console.**

Every carrier subcommand is spawned with `CREATE_NO_WINDOW` (`neko_platform::process::console_hiding_flags`),
i.e. without our console: it cannot set the input mode and it cannot read the user's keys. This removes
the cause; the decoder handles the consequence if the flag is set by something outside the process.

**4. The two exit keys defer like every other backend key.**

`+`/`shift+<n>` and `shift+-` hand an `ExitIntent` to the Tokio runtime through a new `PendingExit`
slot; the task re-reads the exits, decides (`exit_plan`), acts, and returns an `ExitOutcome` that
`apply_pending_exit` lands. A start hands over to the existing `PlaneIntent::ZapretOn`. A second press
while one is in flight is refused with a notice, like the plane keys.

## Consequences

**Positive.**

* Arrows are key events again and no longer depend on the frame cadence; an occasional VT sequence is
  decoded to the key the user pressed, including a lone `Esc` closing a modal.
* The interface keeps painting while an exit starts, stops or is re-shared: the notice appears in the
  first frame after the keypress, which is the macOS behaviour the maintainer contrasted with Windows.
* The reader's errors are fatal and explicit: a closed channel is a terminal error, not "no input
  forever" with an interface that cannot be quit.
* macOS and Linux are unchanged in behaviour: `InputModeGuard` is a no-op there, crossterm already
  delivers real key events, and the decoder never sees `Char('\x1b')`.
* `unsafe` is still forbidden workspace-wide: both halves use safe wrappers.

**Costs and limits.**

* One more thread, which is joined on exit; a thread that fails to start is a startup error.
* The decoder holds a real `Esc` for up to 30 ms before delivering it. Imperceptible for a modal close,
  and the alternative — delivering it immediately — would break every arrow.
* A sequence split across two console reads still decodes, because the decoder's state survives reads;
  a sequence *interrupted* by a resize is flushed as bytes rather than misread.
* Keys the UI does not bind but a terminal can send (some function keys) are replayed as characters.
* The A/B console harness from `ADR-0157` remains the manual regression check for the mode half; the
  decoder half is covered by unit tests that need no console.

## Alternatives rejected

| Alternative | Why not |
| --- | --- |
| Keep clearing the flag from the render loop, more often | the window is the frame time and the drawing thread is not the one waiting for input |
| Clear the flag in a timer thread | still a race, and it competes with the reader for the same console handle |
| Require `wsl.exe`/`docker` to restore the console mode | they are third-party programs; a crash leaves the console broken and we cannot audit them |
| Run every carrier subcommand with `DETACHED_PROCESS` | that drops the inherited pipes as well, so the output could not be captured |
| Parse sequences in the key table | the reason `ADR-0157` rejected it: `[`/`A`/`D` still run while the flag is set, and the table would have to guess on every character |
| Keep the blocked `shift+-` and only fix the start | the share re-creates the container, so it is the longer freeze of the two |
