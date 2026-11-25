# Iteration 99 report: a config reaches the engine that can run it, and a dead node is not an `error`

**Project:** NekoTUI · **Date:** 2026-11-25 · **Working document:**
`docs/working/nekotui-rs-iteration-99-working.md`

## Status

**SUCCESS (nothing committed, bundle not rebuilt on purpose).** The three defects behind the live
group's 10 red `error` rows and 5 silently skipped rows are fixed and pinned by tests: the XHTTP
`xmux` block is rendered in `sing-box-lx`'s own spelling, Xray's removed `allowInsecure` is dropped
instead of turning the node into an error, and the relaxed latency tier no longer counts a
proxy-generated 502 as a working node. The importer also no longer panics on a line that starts with
a multi-byte character. The maintainer restarts the packaged instance to verify in place.

## What was done

1. **XHTTP `xmux` is rendered in lx's spelling** — **done**. `crates/neko-runtime/src/singbox/compiler.rs`:
   `xhttp_xmux` maps `maxConcurrency` / `maxConnections` / `cMaxReuseTimes` / `hMaxRequestTimes` /
   `hMaxReusableSecs` / `hKeepAlivePeriod` to the field names in `option/v2ray_xhttp.go`, keeps
   `XmuxRange` spellings (`"min-max"`, integer, `[min,max]`), and drops Xray's `cMaxLifetimeMs`
   because lx has no such field and refuses a config that carries it. Evidence: `sing-box-lx check`
   exits 0 for all 5 stored XHTTP specs; the previous renderer exited 1 with
   `unknown field "c_max_lifetime_ms"` for every one of them.
2. **Xray's removed `allowInsecure` is dropped, not refused** — **done**. `crates/neko-runtime/src/xray/mod.rs`:
   the refusal is gone and the key is never written (`infra/conf/transport_security.go:362`). This is
   `ADR-0244`'s client-preference rule, extended from NaiveProxy to Xray. Evidence: all 10 stored
   `tcp`+`headerType=http` specs now start their Xray sidecar and are probed; before, they failed in
   under 1 ms with `TLS certificate verification cannot be disabled on the pinned Xray`.
3. **A proxy-side 502 is not a reachable node** — **done**. `crates/neko-runtime/src/tester.rs`:
   `proxy_client` speaks `socks5h` to the test config's `mixed` inbound instead of HTTP. sing-box's
   HTTP forward answers a failed upstream with a local `502 Bad Gateway`
   (`transport/http/forward.go:110`), which the relaxed tier counted as traffic. Evidence: all 15
   rows reported `available=false` after the change, where the 10 Xray rows had reported
   `available=true` at ~2 011 ms; `curl` through the same sidecar always got a reset.
4. **The importer no longer panics on a multi-byte first character** — **done**.
   `crates/neko-import/src/protocols/uri.rs`: the `mieru://`/`mierus://` probe compares bytes instead
   of slicing `raw[..8]`/`raw[..9]`. Evidence: the live file contains such a line, and the full import
   scan panicked at `uri.rs:69` before the fix and completed (12 636 imported) after it.
5. **The engine matrix and the import filter were re-verified, not re-implemented** — **done**. §4.1
   of the working document records transport × engine with source lines; §4.2 records the scan
   (12 636 imported / 1 292 invalid, 644 of them the deliberate plaintext `tcp`+`http` refusal that
   `ADR-0244` added). The routing in `RequiredBackend` already matched the matrix — `tcp`+`http` and
   `mkcp` to Xray, XHTTP to lx, everything else to stock sing-box.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-runtime/src/singbox/compiler.rs` | modified | `xhttp_xmux` in lx's spelling; new `xmux_range`; `cMaxLifetimeMs` dropped |
| `crates/neko-runtime/src/xray/mod.rs` | modified | `allowInsecure` dropped instead of refused; the test now pins the render |
| `crates/neko-runtime/src/tester.rs` | modified | `proxy_client` uses `socks5h`; regression test for the 502 |
| `crates/neko-import/src/protocols/uri.rs` | modified | byte-prefix scheme probe; regression test |
| `docs/adr/ADR-0253-a-renderer-writes-the-engine-spelling.md` | new | the three decisions |
| `docs/working/nekotui-rs-iteration-99-working.md` | new | iteration memory |
| `docs/iteration_reports/nekotui-rs-iteration-99-report.md` | new | this report |
| `CHANGELOG.md` | modified | iteration 99 section |

## Key decisions

- A renderer writes the engine's own field spelling; the engine's `check` is the test — `ADR-0253`.
- An option the pinned engine removed is a client preference to drop, not a node to refuse —
  `ADR-0253`, extending `ADR-0244`.
- The measurement client speaks SOCKS to its own inbound, so a proxy failure cannot become a verdict —
  `ADR-0253`.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test --workspace` | 1 495 passed, 4 failed | the 4 are the pre-existing `zapret::lan_relay` set below; nothing this iteration touches them |
| `cargo clippy --workspace --all-targets` | passed | exit 0 |
| `python3 scripts/verify-static.py` | passed | exit 0 |
| `sing-box-lx check` on the 5 stored XHTTP specs | passed | 5/5 exit 0 after the fix; 5/5 exit 1 before |
| `ServerTester` on the 15 stored specs, pinned binaries | passed | no renderer refusal, no skip; dead nodes read `unavailable` |
| import scan of the group's source | passed | 12 636 imported / 1 292 invalid; no panic |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- `zapret::lan_relay` tests fail on this machine (`127.0.0.2` is not assignable, `os error 49`).

**Fixed errors and their regression tests** (test failed before the fix):
- `unknown field "c_max_lifetime_ms"` — `singbox::compiler::tests::xhttp_xmux_is_rendered_in_the_spelling_lx_decodes`.
- `TLS certificate verification cannot be disabled on the pinned Xray` —
  `xray::tests::an_insecure_xray_node_renders_with_verification_on_and_without_the_removed_key`.
- a node reported `reachable` through a locally generated 502 —
  `tester::tests::a_proxy_that_answers_502_is_not_a_reachable_node` (returned `Ok(1)` before).
- import panic on `raw[..9]` —
  `protocols::uri::tests::a_line_that_starts_with_a_multibyte_character_is_refused_not_panicked`.

## Commands

```bash
# build
cargo build --workspace

# tests
cargo test --workspace
cargo clippy --workspace --all-targets
python3 scripts/verify-static.py

# engine acceptance (pinned binaries)
target/nekotui-tools/bin/sing-box-lx check -c <rendered-xhttp-config>
target/nekotui-tools/bin/xray run -test -c <rendered-tcp-http-config>
```

**Manual verification:**
1. Restart the packaged instance from `dist/darwin-arm64` (not rebuilt in this iteration).
2. Run a latency sweep over `All_Configs_Sub.txt`, with or without a chain.
3. The 10 `vlessx` rows should leave `error` and the 5 `vlesslx` rows should leave `unknown`; a node
   whose server is gone reads `unavailable`, never a build error and never a skip.

## Not done and limitations

| Item | Reason | Evidence |
|---|---|---|
| Commit | The maintainer asked to verify in the live application first | this session |
| Rebuild `dist/darwin-arm64` | The packaged instance is running from it; rebuilding would disturb it | iteration 98 report |
| Full-tunnel proof of the 15 nodes | The nodes are old public relays; several answer `503 Backend unavailable` or reset. The requirement was that the engine accepts and understands the config, which is verified | working doc §4.2, tester runs |

## Notes for the next iteration

- Re-check every `xmux` field against `option/v2ray_xhttp.go` whenever `sing-box-lx` is repinned; the
  engine rejects unknown keys, so a stale spelling is a silent skip again.
- The import refusal for plaintext `tcp`+`http` on a public address assumes Xray's private-domain
  matcher (`ADR-0233`); a corpus that starts using the matcher's `.ir`-style domains will need the
  same mirroring.
- The `unknown` verdict is still correct for a sidecar that fails to start (no probe, no verdict).
  If a renderer regression ever hides behind it, the debug log line is the only trace — consider
  surfacing "sidecar failed to start" in the row detail without turning it into a node verdict.
