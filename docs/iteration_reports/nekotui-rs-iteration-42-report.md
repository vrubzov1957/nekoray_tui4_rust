# nekotui-rs — iteration 42 report (DNS control, WARP naming/detail, sing-box 1.14.3)

**Status: PARTIAL.** Four of the five asks are implemented, gated and reported: the DNS control
(rename, key, confirmation gate), the WARP device-code name, the richer WARP `e` panel, and the
`sing-box` bump to the current stable with `xray` verified already current. For the WARP connect
**latency** (task 1) the two cheap, source-backed levers the maintainer chose were implemented
(keepalive + a bounded `last_ok` memory); the full sidecar **pre-warm** was studied and deferred as
not worth it without live measurement. The embedded-mode **DNS self-heal** (task 5c) is root-caused
and carried forward. The WARP canonical URI (task 4b) is deliberately **not** done, on the
maintainer's own condition. Base commit `4fff482` (iteration 41).

## 1. What was done

1. **The resolver control is now `shift+h`, labelled `DoH`** (task 5a/5b). The handler, the header
   button, the binding registry (footer + help) and the CLI hint moved together, so the advertised
   key and the handled key cannot drift. The rename is compactness, as asked; the upstream set is
   still DoT **and** DoH, and the code comment says so rather than claiming one protocol.
2. **Turning the resolver on asks first** (task 5c). A new `ModalState::DnsEnableConfirm` names the two
   preconditions (Docker plus the initialised extra-modules subsystem) and the one consequence that
   outlives the process — the system DNS setting the app writes is **not** removed on an unexpected
   exit. Only `Enter` runs the unchanged enable transaction; `Esc` changes nothing. Disabling is not
   gated: it only puts the machine back.
3. **A generated WARP node's name carries a four-character device code** (task 3). Every generated
   `WGx` row was `WARP (WireGuard)` and every `Mu` row `WARP (MASQUE)`; now they are
   `WARP 8f3d (WireGuard)` / `WARP 8f3d (MASQUE)`, from the first four alphanumeric characters of the
   Cloudflare device id, lowercased. A `wg-quick` import (no device id) keeps its plain name. The `*`
   in the maintainer's sketch was dropped: it is a table/server name, and an unadorned code reads the
   same without adding a character some filter might treat specially.
4. **The `e` panel shows more for a WARP node** (task 4a). WireGuard adds Interface addresses, MTU,
   `reserved`, a shortened peer key, the decoy recipe with its part count, and the advertised ports;
   MASQUE adds Interface addresses, the decoy and the HTTP/2 endpoint. The secrets (`private_key`,
   `access_token`) are still never displayed, and **no other protocol's panel changed** — the extra
   rows live only in the two WARP arms.
5. **The `sing-box` pin moved to the current stable `1.14.3`** (task 2), with fresh literal SHA-256
   per target; `ADR-0123` records the move and amends `ADR-0005`. `xray` is **already** `releases/latest`
   (`26.3.27`); `26.9.x` is a *pre-release* and `ADR-0102` pins the exact version the `finalmask`
   behaviour was measured on, so `upstream/xray.toml` is untouched.
6. **Verified the config surface against the new binary, not just the docs.** The compatibility claim
   was checked by running the fetched `1.14.3` binary over a config in the compiler's shape
   (TUN + DoH server + `route.default_domain_resolver` + per-outbound `domain_resolver`):
   `sing-box check` → exit 0. This is the measurement behind "the API needs no rewrite".
7. **A bounded `last_ok` memory for WARP nodes** (task 1, lever 1). `attempts_for` tries the node's
   own registered address first and that draw is sometimes bad, so the probe could burn its budget
   before the next variant was tried — a plausible cause of the intermittent five seconds. The actor
   now remembers the variant that last tunnelled (per node, in memory, bounded by the node count) and
   tries it first; a node whose whole table fails has its entry cleared so a stale preference cannot
   stick. The ordering rule (`preferred`/`last_ok`) was already covered by
   `the_preferred_and_last_ok_endpoints_come_first`.
8. **`keepAlive` on the WireGuard sidecar peer** (task 1, lever 2). Xray's handshake is lazy (the
   first packet triggers it), so a cold session pays for a fresh handshake on the probe; a keepalive
   keeps a connected tunnel warm and spares a switch away and back. The spelling was **measured, not
   remembered**: `"keepAlive": 25` (a number) is accepted on the pinned `26.3.27`, a string `"25s"`
   is a `uint32` unmarshal error, and snake_case `keep_alive` is silently ignored.

## 2. What was **not** done, and the exact reason

* **Task 1 — WARP/xray connect latency: cheap levers done, pre-warm deferred.** Iteration 41
  (`ADR-0121`) already removed the interface *freeze*: the awaited connect left the render thread for a
  deferred slot. The remaining latency is the **tunnel bring-up** itself (`stop_running` up to
  `STOP_GRACE` 2 s + `wait_ready` up to `READY_TIMEOUT` 3 s + `probe` up to `PROBE_TIMEOUT` 8 s,
  returning as soon as it succeeds), and the Xray source shows the handshake is lazy — paid on the
  first packet, i.e. the probe. The intermittency ("через раз") is the already-live sidecar answering
  from the actor's map without touching a process, plus a bad first address draw burning the budget.
  The two levers above address the second half. **The full pre-warm was studied and deferred:** it
  would move the whole cost off `Enter`, but it needs a new public API surface (there is no warm call;
  `ensure_sidecar_for` is private), a deferred TUI slot plus a debounce/one-at-a-time bound, and it
  holds a process, memory and a secret-bearing run dir per warmed node — which `retain_warp_sidecars`
  then kills at the next apply/test. Without a live WARP endpoint in this sandbox its benefit is
  unmeasurable, so it was not built. The `probe` itself stays: it is what turns "connected but no
  internet" into a refusal. The source was then re-read **at the pin** (`v26.3.27`), not at the
  maintainer's HEAD (`26.9.30`), and the two differ: the pin's `proxy/wireguard/client.go` is the old
  wireproxy-derived implementation with no `init()` — the virtual TUN, the bind and the handshake are
  all built lazily in `processWireGuard` on the first `Process`, so there is **no config hook that
  makes the tunnel handshake at startup**, and the only warm-related knob (`persistent_keepalive`,
  a `uint32` in the pin) starts *after* the first process — it cannot pre-warm the initial handshake.
  A literal-IP endpoint is not resolved (`net.ParseAddress`, `LookupIP` only for a domain), so our
  literal endpoint pays no DNS on handshake. The upstream WireGuard reliability fixes (`#6852` startup
  races, `#6804` endpoint IP, `#6771` remoteDNS) exist **only** in pre-releases after `v26.3.27`, so
  `ADR-0102`'s pin stands and they are a recorded reason to raise it when a stable release lands.
* **Task 5c-rel — the "internet disappears" DNS case.** The enable transaction already restores the
  system resolver on any failure after the apply, and the guard restores it when the container stops
  serving — **but the guard's periodic pass is the five-second `nekotuid` tick, and the embedded mode
  (`just dev`) has only the boot pass.** A container that dies mid-session in embedded mode therefore
  leaves the machine pointed at it until restart, which is the reported class. Wiring a shared tick (for
  example inside the existing `spawn_connection_observer`) is a real change with a double-tick question
  against `nekotuid`; it is recorded rather than guessed. The "stale substitution from another session
  with no journal" case is not safely distinguishable from a third party's `127.0.0.1:53`, so silently
  clearing it was rejected as a destructive guess.
* **Task 4b — WARP canonical URI.** The maintainer asked for a portable `wireguard://` link if one is
  standard, and explicitly said to skip it otherwise. No standard `wireguard://` URI exists (the
  de-facto portable form is a `wg-quick` `.conf`), so nothing was added: `canonical_uri` still answers
  `None` for `Wgx`/`Mu` and `y` copies nothing — `ADR-0037`'s "do not draw a capability that is not
  there".

## 3. Changed / new files

| file | change and why |
|---|---|
| `crates/neko-tui/src/input.rs` | `Z` → `H` for `Action::Dns`; the case/distinctness test updated (Russian `Р`→`H`) |
| `crates/neko-tui/src/action.rs` | binding registry: `shift+h`, label `dns resolver`; `Action::Dns` doc |
| `crates/neko-tui/src/render.rs` | header button `H` / `DoH`; the five-state colour test's labels/key |
| `crates/neko-tui/src/state.rs` | `ModalState::DnsEnableConfirm`; two doc references |
| `crates/neko-tui/src/app.rs` | `Action::Dns` enable path now raises the confirmation; the confirm arm runs the unchanged `DnsEnable` |
| `crates/neko-tui/src/modal/mod.rs` | the confirmation's body (Docker/setup, outside-tunnel, DNS-may-remain warning) |
| `crates/neko-tui/src/server_details.rs` | WARP-only rows: Interface/MTU/Reserved/Peer/Decoy/Advertised-ports (WGx), Interface/Decoy/HTTP-2 (Mu); a test that asserts the tunnel shows and the secrets do not |
| `crates/neko-control/src/warp.rs` | `device_code` + `named_with_device`; applied to the WireGuard and MASQUE generated paths and the legacy `setup`; bounded in-memory `last_ok` map fed to `attempts_for`; a test |
| `crates/neko-runtime/src/warp/xray_wg.rs` | `keepAlive: 25` on the WireGuard peer; a test asserting the number |
| `bins/nekotui/src/dns.rs` | CLI hint names `DoH` / `shift+h` |
| `upstream/sing-box.toml` | `1.14.3` and every target's fresh literal SHA-256 |
| `THIRD_PARTY_NOTICES`, `docs/release.md`, `docs/upstream-pinning.md` | the pinned version string and the reported `latest` |
| `scripts/verify-static.py` | legacy-macOS URL/digest literals → `1.14.3`; the resolver-key guard → `H`; the README caveat guard `2–3` → `2–4` (a **pre-existing** drift, see §5) |
| `tools/xtask/src/main.rs` | the manifest-shape test's legacy asset suffix → `1.14.3` |
| `docs/adr/ADR-0123-…` (new) | the pin move, the compatibility check, the alternatives |
| `docs/adr/ADR-0005-…`, `docs/adr/ADR-0061-…` | amendment / note pointing at `ADR-0123` |
| `CHANGELOG.md` | `Unreleased — iteration 42` |
| `README.md` | the DNS key/button references |
| `docs/working/nekotui-rs-iteration-42-working.md` (new) | the live working doc (roadmap, findings, progress) |

## 4. Architectural decisions

* **`ADR-0123` — the sing-box pin moves to the 1.14 stable line.** It amends `ADR-0005` and supersedes
  the pin half of `ADR-0061` decision 4; the SIP003 conclusion is untouched.
* **No ADR for the DNS key/rename/gate.** A key binding, a label and a confirmation are UI decisions
  the existing DNS ADRs already frame; the behaviour change (a gate before the transaction) preserves
  the transaction exactly, which is the property the DNS ADRs care about.
* **`sh`/`xray` API**: no compiler change, and the ADR says the confirmation is documentary plus the
  `sing-box check` outcome, not a live end-to-end run.

## 5. Checks

| command | result | note |
|---|---|---|
| `cargo fmt --all -- --check` | **passed** | |
| `cargo check --workspace --all-targets --locked` | **passed** | warning-free |
| `cargo check --workspace --all-targets --all-features --locked` | **passed** | |
| `cargo test --workspace --locked --no-fail-fast` | **passed, 0 failed**, exit 0 | all `test result: ok`; no environmental failures on this host |
| `cargo clippy -p neko-tui -p neko-control -p neko-domain --all-targets --all-features --no-deps` | **no findings on the changed lines** | pre-existing debt elsewhere unchanged; the two new findings (`format_collect`, identical match arms) were fixed |
| `python3 scripts/verify-static.py` | **186 passed, 0 failed, 1 warned** | warn = the known build-cache artefact check |
| `cargo run -p xtask -- sing-box` | **passed** | fetched `1.14.3`, digest verified |
| `target/nekotui-tools/bin/sing-box version` | **1.14.3** (go1.26.8, darwin/arm64) | |
| `target/nekotui-tools/bin/sing-box check -c <compiler-shaped config>` | **exit 0** | TUN + DoH + default/per-outbound `domain_resolver` |
| `xray run -test -config <wg peer keepAlive>` | **`Configuration OK.` for `"keepAlive": 25`** | and a measured **failure** for `"25s"` (uint32), a silent no-op for `keep_alive` — on the pinned `26.3.27` |

The two `verify-static` failures this iteration first hit were: the resolver-key guard (expected —
the key moved) and the README `2–3` vs `2–4` caveat. The latter was confirmed **pre-existing** by
`git show HEAD` (README said `2–4` while the guard asserted `2–3`), i.e. iteration 41's "186/0" claim
was inaccurate; the guard now matches the README it checks.

## 6. Exact commands to build / run / verify manually

```sh
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py
cargo run -p xtask -- sing-box            # fetch + verify the 1.14.3 pin
target/nekotui-tools/bin/sing-box version # expect 1.14.3
just dev                                   # manual: shift+h -> confirmation; Enter enables, Esc leaves it off
                                           # manual: `a` in the WARP group -> two generated nodes named WARP <code> (...)
                                           # manual: `e` on a WGx row -> Interface/MTU/Reserved/Peer/Decoy rows, no key
```

Manual checks that need a human: the header button now reads `DoH` and lights lilac; `shift+h` opens the
confirmation; `z` is still Zapret; the WARP `e` panel shows the new rows and no secret.

## 7. Known limitations

* **T1 is improved, not fully fixed.** The bounded `last_ok` memory and the peer keepalive reduce the
  visible lag, but the tunnel bring-up cost remains and the full pre-warm is deferred pending a live
  measurement.
* **T5c-rel is analysed, not fixed.** Embedded mode has no periodic DNS guard pass, so a mid-session
  container death is not repaired until restart.
* **The 1.14 compatibility check is documentary + `sing-box check`**, not a live connect on a real
  server; `ADR-0123` says so explicitly and marks it under §22.26.
* **Xray's literal digests remain empty** (the documented stable-release blocker); not this iteration's
  decision.
* **No `wireguard://` export**, by the maintainer's own condition.
* `plan_test_route` reuse across `NEKOTUI_HOME`s (iteration 30 finding) and the `zapret2` engine
  vertical (iteration 39) remain carried forward, untouched.

## 8. What the next iteration should do

1. **WARP connect smoothness (task 1):** measure the `keepAlive`/`last_ok` levers against a live WARP
   endpoint, and only if the wait is still visible write the ADR for sidecar pre-warm on
   focus/selection — the only way to keep the "connected = traffic" invariant while removing it. The
   pin-level source read this iteration settles *why* there is no cheaper path: Xray offers no
   startup handshake, so any pre-warm is a full `up_spec` (process + probe). Separately, re-check
   `upstream/xray.toml` against `releases/latest` once `26.9.x` leaves pre-release, since `#6852`
   addresses WG startup races.
2. **A shared DNS guard tick (task 5c-rel):** decide the embedded/daemon tick ownership (one function,
   not two loops), so a container that dies mid-session restores the system resolver within seconds.
3. **The carried-forward items:** `just run-package` on a DB copy, the iteration-39 archive/report,
   the README WARP section refresh, and the `zapret2` vertical.
