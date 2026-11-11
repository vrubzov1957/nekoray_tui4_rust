# ADR-0191 — the TLS mod flag goes out after the blobs it modifies

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** `ADR-0096` (the same defect isolated by A/B/C), `ADR-0192`, `ADR-0193`,
`docs/zapret-z1-to-z2-adaptation.md` §4.1, `docs/working/nekotui-rs-iteration-70-working.md`.

---

## Context

`--dpi-desync-fake-tls-mod` is not a profile setting, and the compiler treated it as one. It sat in
`ONCE_FLAG_ORDER`, the list of single-valued flags that `emit_flags` writes out **before** the
repeatable fake blobs, because that list's whole purpose is "one value per profile, emitted in a fixed
order so the argv is diffable".

The engine's parser is positional:

```c
case IDX_DPI_DESYNC_FAKE_TLS:
    dp->tls_fake_last = load_blob_to_collection(...);
    ...
    *tls_mod = dp->tls_mod_last;        // every blob inherits the current mod
case IDX_DPI_DESYNC_FAKE_TLS_MOD:
    if (!parse_tlsmod_list(optarg, &dp->tls_mod_last)) ...
    if (dp->tls_fake_last)
        *(struct fake_tls_mod*)dp->tls_fake_last->extra2 = dp->tls_mod_last;
```

— `nfq/nfqws.c:3024-3045`. So the flag rewrites **`tls_fake_last`**, the blob the *preceding*
`--dpi-desync-fake-tls` loaded, and every blob loaded after it inherits the value. Emitted first, it
landed on the *first* blob only, and every later blob inherited it too — because `tls_mod_last` is
sticky.

A profile that keeps a four-byte literal beside a real ClientHello is then unstartable:

```c
if (!IsTLSClientHello(fake_tls->data, fake_tls->size, false) || ...)
    return false;
```

— `nfq/nfqws.c:1544`, surfaced as `could not mod tls` + `exit_clean(1)` at `nfq/nfqws.c:3517-3520`. The
literal `0x0F0F0E0F` is four bytes; `IsTLSClientHello` says no; the engine refuses the whole strategy.

Measured: 11 catalog rows, every one of them a preset that mixes a literal with a ClientHello
(`YTDisBystro_*`, `original_bolvan_v2_badsum*`). A/B in the exit image: the old argv dies with
`could not mod tls`, the same argv with the mod moved after the fakes reaches `setpcap`.

## Decision

**1. A second ordered list, emitted after the fakes.**

`AFTER_FAKES_FLAG_ORDER` holds exactly one flag today. Splitting the list rather than special-casing
the flag inside `emit_flags` keeps the property the first list has: the guard test drives every knob the
emitter knows about and asserts each flag reaches the argv from whichever list owns it, so a new knob
cannot be added and silently dropped.

**2. The position is "after the last fake of the profile", not "after the first".**

That is what the source presets do — 616 of 622 profiles in the vendored corpus put the mod last, and
the other six have a single fake where the order cannot matter — and it is the only position that
expresses "this mod belongs to this blob".

**3. A profile with no explicit fake still gets the flag.**

`dp_fake_defaults` (`nfq/params.c:245`) builds the default ClientHello **after** argv parsing and
copies `tls_mod_last` into it, which is what makes the `FAKE TLS AUTO` family work. Emitting the mod
after the fakes must therefore not be made conditional on a fake being present; a unit test pins it.

## Consequences

* The 11 rows start. Nothing else changes: the flag is still one value per profile, still in the same
  place relative to `--new` and to the passthrough options.
* The `FAKE TLS AUTO` family is unaffected in behaviour and is now covered by a test that would have
  caught a naive "emit it after the fakes, if there are any" fix.
* `ONCE_FLAG_ORDER`'s doc comment claimed the list was "the single-valued flags this backend can emit".
  It is now one of two such lists, and the comment says so.

## Alternatives rejected

* **Emit the mod immediately after each `--dpi-desync-fake-tls`.** Faithful to the parser, but wrong for
  the presets: a profile with two fakes and one mod would get the mod applied to both, which is exactly
  the behaviour the source does not have.
* **Refuse a profile that mixes a literal with a ClientHello.** The engine can run it; the preset is not
  broken; refusing would drop working strategies to avoid a compiler fix.
* **Rewrite the preset.** Out of scope for a compiler, and it would have to be redone on every corpus
  update.
