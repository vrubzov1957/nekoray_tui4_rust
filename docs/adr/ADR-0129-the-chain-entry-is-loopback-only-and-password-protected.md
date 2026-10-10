# ADR-0129 — the chain entry is loopback-only, password-protected, and its password is redacted

**Status:** Accepted (implemented in iteration 43, extended in iteration 44)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the ADR-0129
the handbook names for `CD-05` and `CD-21` (§16.2).
**Introduced by:** the chain implementation handbook §4.6 and §9.

---

## Context

`chain-in` is a SOCKS listener that the Primary opens for its AUX channels. Whatever can reach it can
reach the Primary's proxy — which is the user's tunnel, paid for and, on the networks this product is
built for, the difference between a working connection and none. So it is not an ordinary inbound:

* a listener on `0.0.0.0` would let every host on the LAN use the user's tunnel, and the Primary may
  legitimately be sharing the LAN (`share_lan`) for its own SOCKS port;
* a listener with no password would let **any** local process — including one the user did not
  intend — send its traffic through the Primary.

At the same time the session password is a secret that has to be written into two config files, one
for sing-box and one for Xray, and those files are the most likely thing to be quoted into a
diagnostic when something goes wrong.

## Decision

1. `chain-in` listens on `127.0.0.1` and on nothing else, in every configuration, including one
   whose Primary shares the LAN. There is no flag that changes this.
2. It always requires credentials. The user name is `CHAIN_USER` (`"chain"`) and the password is a
   32-byte CSPRNG value, base64, created with the session and fixed for as long as intent = on. The
   password is never reused across sessions, and a session ends when the application does.
3. The port comes from a closed window, `CHAIN_PORT_FIRST..=CHAIN_PORT_LAST` (`20000..=32767`), which
   sits below every desktop platform's ephemeral range — `32768` on Linux, `49152` on macOS and
   Windows. A port in the ephemeral range can be won by a bind probe and then handed to an outgoing
   connection, which is a listener that stops listening for reasons the user cannot see.
   `is_chain_port(base, port)` is the one predicate that says which answers are admissible, and it
   excludes the installation's own AUX block.
4. The password is redacted at the boundary. `neko-runtime/src/warp/redact.rs` treats `password` and
   `pass` as secret keys — the two names the two engines use for the same value — and
   `scripts/verify-static.py` refuses a `tracing` call that names a password at all, because a
   redactor downstream is not a reason to write it in the first place.

## Consequences

- The port window and the two exclusions live in `neko-domain::ports`, so a second caller cannot
  invent its own range (`R14`). `CHAIN_PORT_LAST` being below `49152` is asserted by a test, so the
  day someone widens the window the test says why it was narrow.
- The TUN bridge is always below the window (`tun_bridge_port` answers `2208` or at most `2224`), so
  the predicate does not need to exclude it. A test asserts that instead, which is what turns "it
  cannot collide" from an assumption into a fact that fails loudly if the bridge's default moves.
- A machine with a widened ephemeral range can still collide. That is accepted (handbook §6): the
  answer is the bind probe's retry and `PortBusy`, and reading the platform's setting is platform
  code written for a rare case.
- On Windows the password's privacy rests on the user profile's ACL rather than on a per-file mode.
  Documented in the handbook §6; not silently assumed.

## Alternatives rejected

- **No password, loopback only.** Any local process on the machine could use the tunnel. The cost of
  the password is one field in two configs.
- **Listen on the LAN when `share_lan` is set.** `share_lan` is a decision about the user's own SOCKS
  port, not about a hop the user never asked to publish.
- **Read the OS ephemeral range and pick outside it.** Platform-specific code, three
  implementations, for a case the retry already handles.
- **Rely on the redactor's run-length rule alone.** The rule catches anything base64-shaped over
  forty characters, and a real session password is 44 — so it would *usually* work. "Usually" is not
  a control, and the failure mode is the secret appearing in a bug report.
