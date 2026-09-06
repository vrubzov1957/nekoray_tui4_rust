# ADR-0016: Separate rotating full, lite and import diagnostic streams

Status: Accepted  
Date: 2026-09-06

## Context

The Rust client already had a bounded public TUI/SSE log ring, but file diagnostics were incomplete and
process-local. The Go reference keeps a detailed stream, a reduced stream that avoids high-volume
runtime chatter, and a separate import stream. The separation matters because import diagnostics have
different sensitivity and because writing every sing-box INFO line into the small support log defeats
its purpose. The foundation handbook also requires non-blocking rotating logs with a 10 MiB file bound
and five-file retention.

## Decision

1. File logging is owned by `neko-platform` and shared by `nekotui` and `nekotuid`; binaries do not
   maintain independent ad-hoc writers.
2. Each process writes a **lite** log at INFO+ while suppressing normal sing-box stdout/stderr chatter.
   In `full` mode it additionally writes a DEBUG-oriented full log. Import pipeline events are excluded
   from both normal streams.
3. `neko_import::pipeline` events go only to a dedicated private import log. Normal pipeline events are
   structured summaries (format, encoding, byte/count/timing information) and do not log raw import
   bodies, proxy credentials, subscription query strings or clipboard text.
4. Every stream uses a bounded `std::sync::mpsc::sync_channel` and a dedicated worker thread around
   an owned size-rotating writer. TUI/runtime producers use `try_send`, so a saturated or disconnected
   diagnostics queue drops that event rather than blocking the UI; dropped-event and write-error counters
   are retained by `LoggingGuards`. A current file plus four rotated files gives the handbook's five-file
   maximum; each file rotates at 10 MiB. Unix files are created and corrected to mode `0600`.
5. Explicit CLI/daemon commands may mirror the reduced stream to stderr. Interactive Ratatui does not
   mirror tracing to stderr and therefore does not corrupt the alternate screen.
6. `NEKOTUI_LOG` only tunes the full-stream filter. It does not make import diagnostics leak into the
   full/lite streams.

## Consequences

Support can request the lite log first and the full log only when needed, while import analysis stays
isolated. Rotation no longer occurs on the UI event loop. The dedicated import file remains sensitive
user data even though normal events are summarized, so it must not be included in a future doctor
bundle without an explicit redaction policy. The logging guard exposes diagnostic counters for queue
drops and write failures; surfacing those counters in a future doctor bundle plus maintaining a redaction
corpus remain handbook follow-up work.
