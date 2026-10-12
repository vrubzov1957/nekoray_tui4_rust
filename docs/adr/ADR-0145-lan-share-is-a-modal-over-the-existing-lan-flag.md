# ADR-0145 — LAN share is a modal over the existing LAN flag

**Status:** Accepted (iteration 53).
**Date:** 2026-10-13
**Related:** `ADR-0129` (no LAN-open listener for `chain-in`), `ADR-0053` (the LAN address and the
route-hint fallback), `ADR-0136` (the free plain `c`), `ADR-0142` (the restore gate is open),
`ADR-0112`/`ADR-0117` (the WARP group), `ADR-0140` (the snapshot layer's one gate).
**Specification:** `docs/architecture/nekotui-lan-share-implementation-handbook-v1.md` (`HB`),
research in `docs/architecture/nekotui-lan-share-supplement-research-v2.md`.

---

## Context

The runtime could already share a connection with the local network. `RuntimeConnection.share_lan`
exists, the compiler binds the SOCKS inbound to `0.0.0.0` instead of `127.0.0.1` when it is set, the
snapshot layer stores the flag (`F46`), and `_` toggles it for the cursor server. What the product
could **not** do was tell a user what to type into a phone.

Three things were missing, and each of them turned out to be a defect rather than a gap:

**1. The one step that matters — "here is the address" — did not exist.** A user enabling sharing had
to find the machine's LAN address elsewhere, guess the port, and know that the scheme is `socks5`.
`HB` §9.6's modal is that step: pick a connection, read the address, scan the code.

**2. `_` inverts `desired`, so a retry after a failure turned the feature off (`C1`).** `apply_failure`
deliberately keeps the *attempt* in `desired` and leaves `applied` describing what is really running
(`F3`, `CD-02`). After a refused enable the two disagree — `desired.share_lan == true`, nothing
applied. A toggling request computed from `desired` then read `true`, wrote `false`, and the retry
that was meant to turn sharing **on** turned it **off**. The user saw a modal that appeared to do
nothing, or worse, the opposite.

**3. `lan_interface()` fell back to the default route on a *successful* enumeration (`C8`).** The
function built its candidate list from `get_if_addrs().unwrap_or_default()` — which erases the `Err`
— and then applied `.or_else(|| hint.map(without_name))` unconditionally. So the route hint won
whenever `choose_lan` returned `None`, including on a machine where enumeration succeeded and the
answer was legitimately "there is no LAN address". On a TUN machine that means the modal would hand
the user the **tunnel's** address, which no phone on the LAN can reach. `ADR-0053` states the rule the
code was breaking: the hint is a fallback for a *failed* enumeration, nothing else.

A fourth, quieter problem sat under all three: several public runtime moves did a read-modify-write
with no shared gate. `ensure_runtime_free` `try_lock`s the snapshot gate and releases it immediately,
so two moves could each read the plan the other was about to replace and one user action would
disappear (`C6`, `V12`).

Finally, `ADR-0129` had already refused a LAN-open listener for `chain-in`, for a reason that applies
verbatim here: any host on the LAN can use the user's connection. This feature deliberately does the
thing that ADR refused, for a listener the *user* owns and can see.

## Decision

**1. A modal, on `n`, over the flag that already exists.** `Action::Share` (`HotkeyContext::Global`)
opens `ModalState::Share` from the main screen and from the `m` window. Three stages — Pick, Enabling,
Ready — driven by one pure function, `share_stage(share, applied, pending)`, so the screen is a
function of the snapshot rather than a state machine the render path advances. The modal shows the
connections, the LAN address, the interface name, a canonical `socks5://` URI, a QR code, and the
restart cost.

**2. `_` keeps its meaning.** The quick flip stays the quick flip (`D-02`). What the modal sends is
different in kind: an **absolute** `enabled` flag.

**3. The intent is absolute, never a toggle (`D-03`).** `set_lan(id, enabled)` states the target;
`toggle_lan(id)` resolves the flip *inside* the gate, off the plan no other move is replacing. The
absolute form makes the request idempotent — asking twice for the same thing changes nothing the
second time, and a retry after a failure is a retry. This is the whole of the `C1` fix, and it is why
the control tests are written against the `desired`-ahead-of-`applied` state rather than the settled
one: a fixture that could only reach agreement between the two could never have caught it.

**4. `move_gate` is taken by every public runtime read-modify-write move.** `HB` `D-05` names the LAN
and TUN moves and says the gate closes the `_`-versus-TUN race (`C6`). A gate taken only by `lan_move`
would not close it. So the gate is taken by `connect_primary`, `disconnect_primary`, `toggle_aux`,
`set_lan`/`toggle_lan`, `toggle_tun`, `set_system_proxy` and `set_chain` — every public move that
reads a plan, edits it and writes it back. `zapret_enable_at` calls `toggle_aux` as one step of a
longer operation and must not take the gate twice, so `toggle_aux` is a gated wrapper over a gate-free
`toggle_aux_locked`, exactly as the restore paths already reach internals. The lock order is
`layer_gate` (checked, released at once) **before** `move_gate`; the reverse would make every move
queue behind a running restore instead of being refused with `RuntimeBusy`.

**5. The generation is `max(applied, desired) + 1` (`D-20`).** Not `applied + 1`. The coordinator
refuses a plan whose generation is not strictly greater than what it holds, and after a failed apply
`desired` is *ahead* of `applied` — so `applied + 1` can name a generation that already exists and the
retry is refused as stale, which reads to the user as "the button stopped working". The maximum makes
the number strictly increasing within the process.

**6. The route hint is a fallback for a failed enumeration, and only that (`C8`, `R-06`).**
`lan_interface()` is now `resolve_lan(get_if_addrs(), route_hint)`: on `Ok` the enumerated candidates
decide, and "no LAN address" is a real answer; on `Err` the hint is used. The ranking is shared with
`lan_candidates()`, so the modal's list and the chosen answer cannot disagree about what counts as a
LAN interface.

**7. The URI is built in exactly one place (`R-07`).** `neko_domain::lan::share_uri(ip, port)` returns
`socks5://<ipv4>:<port>`; there is no IPv6 overload and no `SocketAddr` variant, because an IPv6 form
would be a second scheme decision taken by accident. `scripts/verify-static.py` fails if a second
place assembles the string.

**8. Open SOCKS without credentials is accepted, and the risk is in the UI (`D-13`).** Any host on the
LAN that can reach the port can use the user's connection. The modal says so in words. Credentials are
out of scope until a separate ADR (`D-14`) — adding authentication to a listener that already exists
would change the runtime's contract rather than the interface's.

**9. The API change is additive (`R-09`).** A new route `POST /v1/runtime/lan/set`, a new capability
`lan_share` defined once as `neko_domain::CAP_LAN_SHARE`, and `api_minor: 3`. The old
`/v1/runtime/lan` route keeps its meaning, so an older client is unaffected.

**10. The foundation handbook's §9.5 is corrected: a slot restarts, not a plane.** The listen address
is part of the slot's compiled config, so flipping `share_lan` changes the slot's `semantic_hash` and
the whole slot is rebuilt (`F15`, `F16`, `R-15`). The previous wording promised a smaller blast radius
than the code delivers; the modal's text now states the cost the user actually pays.

## Deviations from the handbook, recorded

* **The QR version is pinned to 3.** `HB`'s sketch lets the encoder choose the version. The encoder
  picks the *smallest* one a payload fits, and because a `socks5://<ip>:<port>` payload is mostly
  digits it is encoded in numeric mode — so a short address comes out at version 2 (25 modules) while
  a long one comes out at version 3 (29). The modal tells the user the code "needs 37×19", and with
  the encoder choosing, that sentence would be false exactly when the terminal is too small for the
  size it names. Pinning the version makes the reserved geometry the geometry drawn, for every address
  the product can produce. `qr.rs` carries the reasoning; the guard asserts the pin.
* **The verifier's "production code" boundary is the first test-gated *module*, not the first
  `#[cfg(test)]` token.** Five files in the tree carry inline `#[cfg(test)] fn`/`const`/`impl`
  helpers, and cutting at the token would silently discard every line after one of them — turning the
  new guard off for the rest of that file with nothing going red.
* **The lock order is asserted statically, not live.** `HB` `B3` lists
  `lan_move_is_refused_during_restore`; holding the snapshot gate long enough to observe the refusal
  deterministically needs a restore slow enough to watch, which needs a stand. The order that makes the
  deadlock impossible (`ensure_runtime_free` before `move_gate.lock()`) is asserted textually instead,
  and the live test is named as a gap.

## Consequences

* **`neko-control` gains one method pair, one gate and one capability; the runtime, the store and the
  platform's clipboard are untouched.** The flag and the apply already worked. The change is control,
  the platform resolver and the interface.
* **Four of `HB` `B3`'s eleven tests are not reachable without an engine** — `set_true_is_idempotent_when_applied`
  and `connect_primary_after_failed_share_keeps_applied_flag` both need `applied.share_lan == true`,
  which needs a successful apply. The six that are written run against the real `AppService` over a
  temporary root with no engine installed, and three of them are proven non-vacuous by reintroducing
  the defect they exist for. The gaps are named in the report.
* **The `socks5://` scheme is a hypothesis until the manual matrix runs.** `M1`–`M3` (`HB` §12.4) dial
  the URI from v2rayNG/NekoBox, Shadowrocket and Throne. If they do not accept a credential-less
  `socks5://`, the URI format is reopened by a separate ADR and the release is held — `D-09` does not
  change on the strength of this document.
* **A LAN-shared connection is visible on the LAN with no authentication.** That is the accepted risk,
  stated in the UI, and it is the reason this ADR exists rather than a note in a changelog.
* **`n` is now spoken for.** It opens the Share modal globally. The chain confirmation's handbook row
  claiming `y`/`n` confirm is corrected in the same iteration; neither key ever confirmed anything in
  the code (`submit` is `Enter`/`Ctrl+S`/`Ctrl+Enter`/`F2`), but `n` being free was load-bearing for
  that wording being harmless.
* **The modal samples interfaces in the key handler, never in the draw path (`R-05`).** The guard
  asserts that no interface enumeration is reachable from a frame.

## Alternatives rejected

* **Share only while the modal is open.** Would make the runtime's state a function of a UI window,
  and closing the terminal would silently drop every device using the connection.
* **A confirmation dialog for every enable.** Friction with no reversal benefit: the change is one key
  away from being undone, and the modal already names the cost.
* **A mDNS name instead of an IP.** Not resolved by Android and by several desktop apps, and it would
  make the address the product shows depend on a resolver it does not control.
* **A LAN password in this iteration.** It changes the listener's contract (the compiler's inbound
  configuration and every client's URI), which is a runtime decision, not an interface one (`D-14`).
* **Refusing the feature when the machine has no LAN address.** `C8`'s fix makes "no LAN address" a
  real answer; the modal shows the reason and keeps the connection pickable rather than hiding the
  feature.
