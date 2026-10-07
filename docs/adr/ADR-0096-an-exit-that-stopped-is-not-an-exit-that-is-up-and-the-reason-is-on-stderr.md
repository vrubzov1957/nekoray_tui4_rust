# ADR-0096 — an exit that stopped is not an exit that is up, and the engine's reason is on its stderr

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 34. The user reported that "на некоторые конфиги тестер падает и останаливается
цикл теста (на некоторые error дает а на некотоыре падет совсем)", naming `1:general FAKE TLS AUTO 1.9.9a game
filter [zapretgui]` and `1:original_bolvan_v2_badsum_3 [bolvan]` as writing `error` but recovering, and
`1:original_bolvan_v2_badsum_2 [bolvan]` as intermittent. The production catalogue had nine rows at `error`
and every one of them named no reason at all.
**Rules invoked:** §6.1 (the verdict vocabulary is a contract), §25 (no optimistic reporting), §22 п.26 (an
unconfirmed thing is marked explicitly), ADR-0041 (the exit is a container), ADR-0058 (a user action and a
background action are different), ADR-0094 (a strategy that cannot run is a verdict), ADR-0092 (a run that
reached no endpoint is not a verdict).

---

## Context

Three symptoms, one of which had already been closed by ADR-0094 (the ALT9 pair's argv) and two of which had
not:

* a strategy writes `error` and the sweep recovers — but the row carries no reason;
* a strategy makes the sweep stop altogether, writing nothing at all;
* and in every case the *cause* was unknown, so nothing could be fixed.

The nine `error` rows in the production catalogue are all `nfqws1`:

```
YTDisBystro_31_2 [zapretgui]                          YTDisBystro_34_4 [zapretgui]
YTDisBystro_31_4 [zapretgui]                          YTDisBystro_34_Amazon3 [zapretgui]
YTDisBystro_34_2 [zapretgui]                          bystro292_2 [zapretgui]
general FAKE TLS AUTO 1.9.9a game filter [zapretgui]  original_bolvan_v2_badsum_3 [bolvan]
original_bolvan_v2_badsum_lite [bolvan]
```

### What was measured

`1:original_bolvan_v2_badsum_3 [bolvan]` is the shape of the class. Its bundle (`exits/2089`) was run directly
with `docker run`, six times, and each run compared the log it could be read at the instant `exit up` decides
the container has stopped against the log once everything had settled:

```
run 1..6: polls=6 first-non-running='exited' | early: 3 engine lines, refusal=1 | settled: 3 engine lines, refusal=1
```

So the container is `exited 1` about 1.1 s after `docker run -d` returns, and the log is complete the moment it
is read — there is no race and no ordering problem. Then the two streams were separated, which is the only way
to be sure of a demuxed log:

| stream | lines |
|---|---|
| the CLI's **stdout** (5) | `zapret-exit: capture rule installed` · `zapret-exit: socks on :1080 · nfqws pid 10` · `github version v72.13 (87e058624c72863db53bdaf7fb6f16576dddb6ab)` · *(blank)* · `we have 5 user defined desync profile(s) and default low priority profile 0` |
| the CLI's **stderr** (2) | **`could not mod tls`** · `zapret-exit: a child exited; stopping the other` |

The refusal is on the container's stderr. And so is every other error the engine will ever report, by the
engine's own construction — `nfq/nfqws.c` and `nfq2/params.c` both route the console logger by severity:

```c
int DLOG_CON(const char *format, int syslog_priority, va_list args)
{
    return DLOG_FILE(syslog_priority==LOG_ERR ? stderr : stdout, format, args);
}
```

`DLOG_ERR` is the `LOG_ERR` entry point; the version banner, the profile count and the queue binding are not.

**And the reader only ever looked at stdout.** `Carrier::logs` returned `output_owned`, which returns the
CLI's stdout — because `docker logs` demuxes the container's two streams onto the CLI's *own* two. Measured
end-to-end through `nekotui zapret exit up`, five runs:

| | before | after |
|---|---|---|
| the engine's own reason in the message | **0 of 5** | **5 of 5** |
| what was reported instead | `github version … · we have 5 user defined desync profile(s) and default low priority profile 0` | `could not mod tls` |

The routine output was reported as the reason, deterministically, every time. That is the mechanism behind all
nine rows reading `error` with nothing attached: the one thing the message existed to carry was the one thing
the reader dropped.

## Decision

1. **`Carrier::logs` reads both streams.** It returns a new `ExitLog { stdout, stderr }` rather than a
   `String`, because the distinction is the data: the CLI's stdout is the container's routine output and the
   CLI's stderr is its errors. `output_streams_owned` is the primitive and `output_owned` is its stdout half,
   so the one subcommand whose stderr is data is the only one that asks for it.

2. **`engine_last_words` reports the engine's errors first**, and falls back to its routine output only when
   the engine said nothing on stderr. This is not a table of phrases to keep in step with upstream — the
   contract in `params.c` above is what makes "the engine's stderr" *mean* "the engine's errors". The fallback
   matters for the case where the engine died silently: that it bound a queue is then the only evidence there
   is, and it is better than a blank.

3. **A container that stopped is a refusal, not an exit.** `Carrier::run` calls `confirm_running` after
   `confirm_visible`: `SETTLE_POLLS` × `SETTLE_INTERVAL` = 13 × 200 ms of `docker inspect -f {{.State.Status}}`.
   A status that is not `running` tears the container down and returns an error instead of an `ExitStarted`.
   Before this, `exit up` reported success, `exit status` listed an exit, and nine probes timed out against a
   port with nothing behind it — an exit that is up and doing nothing, which is the silent-degradation shape
   this whole track exists to remove.

4. **The engine's reason goes in the message, not the `detail`.** This is a deliberate departure from how the
   rest of the module reports, and the reason is mechanical: `PublicError`'s `Display` is the message alone and
   `nekotui` converts errors with `anyhow::Error::msg`, so a `detail` never reaches a terminal. The reason is
   also what the sweep's log line prints, so a sweep of two hundred strategies leaves a record of *why* each
   unusable one was unusable.

5. **The error code is `ZapretIncompatibleField`**, because that is the code `ZapretService::test` reads as
   "this is a property of the strategy, not of the machine" (`is_strategy_fault`). A strategy the engine
   refuses is therefore recorded as `unusable` and the sweep walks past it, rather than stopping on it or
   filing nine timeouts under its name. An `Err` from `docker inspect` is returned as-is: a machine that
   cannot answer is not a strategy that cannot run.

6. **The settle window is a liveness poll, not a health probe.** A container is `running` from the moment its
   process starts, so the only thing this can detect is a container that *stopped* — a slow start can never be
   mistaken for a failure. That is what makes a fixed window safe here where a "wait until ready" budget would
   not be.

7. **The exit's argv is a pure function.** `Carrier::exit_argv` exists for the reason `container_argv` does —
   the mapping from a description to a command line is the part that can be wrong in a way nobody notices —
   and extracting it immediately paid for itself; see the second bug below. It had been inline for as long as
   it existed, so no test could see any of it.

### The second bug the new check exposed

With a refusal now reported instead of a silent timeout, the reason for two of the nine rows turned out to be
a property of **the exit**, not of the strategy:

```
1:YTDisBystro_34_2 [zapretgui]   the exit started and stopped: the engine refused this strategy (cannot create autohostlist.txt)
1:YTDisBystro_34_4 [zapretgui]   the exit started and stopped: the engine refused this strategy (cannot create autohostlist.txt)
```

`--hostlist-auto=autohostlist.txt` is a discovery cache the engine **creates and appends to** in its working
directory. Upstream runs the engine from the zapret directory, which is writable; the exit mounted its
working directory read-only, so the feature became a startup refusal. Both strategies are in the vendored
corpus and their argv is correct — the mount was not. It is now writable, and it is the only mount that is:
the bundle is read-only because the engine only reads it.

Making the working directory writable is safe because of what it is. It is **derived state**: `exit::reset`
removes the whole bundle before every export and the export re-materialises every asset from the
content-addressed store, which is never mounted into the container. Nothing the engine writes there can
outlive one activation or reach a file the product owns, and the `..` of that mount is the container's own
`/`, not the host's parent directory.

## Rejected alternatives

* **Report the container's exit code instead of its log.** `docker inspect` gives `.State.ExitCode`, which is
  stable and structural — and says only that the engine exited 1. It names no reason, and a reason is the
  whole point.
* **Merge the two streams into one string in the carrier.** Cheap, and it throws away exactly the distinction
  that answers "why": with one string the only way to pick the error out is a phrase table.
* **Recognise an error line by its wording.** A table of phrases kept in step with an upstream project this
  product does not own, and it would go stale silently — the failure mode is a message that looks fine and
  names the wrong line.
* **Merge the streams by timestamp** (`docker logs --timestamps` on both, then a k-way merge). It reconstructs
  the true order, and the true order is not what is wanted: the engine's routine output is what it printed
  *first*, so the correct answer still needs the streams kept apart. It is a parser for nothing.
* **Run the CLI through a shell to get `2>&1`.** It changes the invocation model — the WSL2 carrier already
  spells a command as `wsl -d <distro> -u root -- docker …` — and it loses the distinction anyway.
* **Treat a non-`running` status as a runtime fault.** It would classify the strategy's own refusal as a fault
  of the machine, which is the opposite of the truth, and `is_strategy_fault` would file it as `error` again.
* **Wait until the exit is "ready" instead of polling for a stop.** A readiness budget can fail a slow start,
  which turns a working strategy into a reported failure. The liveness poll cannot: it passes as soon as the
  window closes.
* **Give the engine a writable directory somewhere other than its working directory.** The engine resolves
  every relative name in its argv against its cwd, and `--hostlist-auto` names a file there. There is nowhere
  else for it to be.

## Consequences

* **The nine stored `error` rows are not rewritten.** They keep reading `error` until the next sweep, which
  will record each as `unusable` with its reason in the sweep's log line. Nothing is relabelled from a
  measurement that did not happen.
* **Seven of the nine now report `could not mod tls` and two report `could not read bin/tls_clienthello_N.bin`.**
  Both are measured, and both are recorded below rather than guessed at.
* **`could not mod tls` is isolated, and it is the engine's own refusal of the strategy.** An A/B/C against the
  engine itself, one profile, one queue:

  | argv | the engine |
  |---|---|
  | `--dpi-desync-fake-tls=0x0F0F0E0F` | accepts |
  | `--dpi-desync-fake-tls=0x0F0F0E0F --dpi-desync-fake-tls-mod=rnd,dupsid` | **`could not mod tls`** |
  | `--dpi-desync-fake-tls=tls_clienthello_14.bin --dpi-desync-fake-tls-mod=rnd,dupsid` | accepts |

  `--dpi-desync-fake-tls=<v>` attaches a TLS modifier to the blob it just loaded
  (`nfqws.c` `IDX_DPI_DESYNC_FAKE_TLS`), so every fake TLS in a profile carrying a real `fake-tls-mod` must be
  a valid ClientHello with a session id — `onetime_tls_mod` refuses the whole command line otherwise. A 4-byte
  literal is not one. The strategy genuinely declares both halves, so for **this** exit the verdict `unusable`
  is the honest one; what is missing is a message that says so before a container is started, which is
  iteration 35's work and is recorded in `docs/working/nekotui-rs-iteration-34-working.md` §4.
* **The engine's inner reason for that refusal is invisible by design.** The line that names it is
  `DLOG("profile %d fake[%d] tls mod set but tls fake structure invalid.\n", …)` — `DLOG`, not `DLOG_ERR` — so
  it is printed only when `params.debug` is set, and enabling debug for the whole run would emit a line per
  packet. The host can decide the same question from the argv alone, which is the fix iteration 35 carries.
* **A healthy activation now costs up to 2.6 s**, because the window closes rather than opening. It is the
  price of being able to tell "up" from "died 1.1 s in", and it is paid on every `exit up` — including every
  probe a sweep starts.
* **`1:YTDisBystro_34_2` and `_34_4` get past the mount and now fail at `could not mod tls`**, which is the
  same wall as the other seven. The mount fix removed a cause; it did not make those strategies work.
* **The exit image still needs a rebuild for ADR-0094's reader fix**; this ADR needs none. The two are
  independent.
