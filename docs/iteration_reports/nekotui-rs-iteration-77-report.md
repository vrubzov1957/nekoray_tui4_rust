# Iteration 77 report: a zapret exit reports its traffic, and the graph names its scopes

**Project:** nekoray_tui4_rust · **Date:** 2026-11-19 · **Version:** 0.1.77 · **Working document:**
`docs/working/nekotui-rs-iteration-77-working.md`

## Status

**SUCCESS**

A zapret exit's own `sing-box` is now the product's third traffic source: its Clash API is rendered
into the bundle the container runs, published on a loopback-only second mapping, found again through
a container label, and read at the existing 250 ms accounting cadence. The graph gained the two scopes
the maintainer asked for and now cycles `Off → Primary → Aux → Zapret → All`; only `All` promises each
byte once, and it is chain-aware — in a chain the AUX payload is already inside the Primary, so `All`
adds `primary + zapret`. The log panel shows `[ZAPRET <port>] conn: -> host:port` lines for the flows
the exits open. An exit-only machine can turn the graph on and sees zapret traffic. No image rebuild
was needed: the pinned `sing-box` already carries `with_clash_api`. All items are done and verified,
including a live measurement through a real exported bundle; changes are left **uncommitted** because
no commit was requested.

## What was done

1. **The exit config exposes its controller** — **done**. `exit::CONTAINER_CONTROLLER_PORT` (9090) is
   rendered as `experimental.clash_api.external_controller = "0.0.0.0:9090"` by `singbox_document`.
   `ZapretService::controller_port` reserves a free `127.0.0.1` port, skipping the AUX block and the
   chain range, and `Carrier::exit_argv` publishes it as a second mapping that is **always**
   `127.0.0.1`, even for a LAN-shared exit. Evidence: the live export below;
   `the_singbox_document_resolves_over_tls_outside_the_capture_window`;
   `the_listing_format_asks_for_the_labels_the_records_are_built_from`;
   `a_lan_shared_exit_still_publishes_its_controller_on_loopback_only`.

2. **Exit records carry the controller port** — **done**. `LIST_FORMAT` gained
   `nekotui.zapret.controller` as the eighth label (nine fields, eight tabs),
   `ExitRecord.controller_port: Option<u16>` reads it positionally, and a container from an older
   build parses as `None` — "not accounted", never a guessed port. The label is written on every new
   exit, probe included. Evidence: `parse_records` tests with and without the column; a live
   `docker ps` listing parsed by the product's own `exit status`.

3. **The collector reads exits** — **done**. The exit **list** is refreshed every 5 s
   (`ZAPRET_EXIT_LIST_INTERVAL`), each controller is polled at 250 ms in the same tick as the Primary
   and AUX controllers, and a failed controller is retried after 30 s (`ZAPRET_EXIT_RETRY`).
   `ZapretService::running_exit_controllers` lists them best-effort, and `measurable_exits` keeps only
   running **transport** exits with a controller label, so a probe is never a source. Evidence:
   `only_running_channels_with_a_controller_are_measurable`.

4. **The graph has four scopes and a chain-aware union** — **done**. `TrafficScope` gained `Aux` and
   `Zapret`; the TUI's `GraphMode` cycles five states; `The graph follows the channels, not the
   Primary` — visibility and the cycle key off `socks_channel_count()`, and a fresh session starts on
   the most specific live source. `TrafficGraphSampler` has independent baselines per source and per
   exit name, drops a source that stops answering instead of counting the gap, and treats a
   backwards counter (a restarted exit) as one empty interval. `all_scope_rates(rates, chain_applied)`
   is the single place `All` is computed. Evidence:
   `traffic_graph_sampler_emits_one_second_rates_for_every_source`,
   `traffic_graph_sampler_sums_exits_and_survives_one_restarting`,
   `traffic_graph_sampler_drops_a_source_that_stops_answering`,
   `the_all_scope_is_a_union_and_a_chain_does_not_count_aux_twice`,
   `every_scope_has_its_own_series_and_its_own_graph_mode`,
   `the_graph_cycles_through_all_four_scopes_and_an_exit_alone_can_open_it`.

5. **The log panel shows exit connections** — **done**. One `[ZAPRET <port>] conn: -> host:port` line
   per new flow, deduped by the flow id across polls and bounded at 2048 remembered ids per exit. No
   process is named (inside the container the client is the Docker gateway) and the exit's own
   `:853` lookups are skipped. Evidence:
   `a_zapret_connection_line_names_the_destination_and_skips_the_exits_own_resolver`; the live
   `/connections` payload names `host`, `destinationPort`, `rule` and `chains`.

6. **Docs and packaging metadata** — **done**. `ADR-0208` records the source, the loopback boundary,
   the label and the union; `CHANGELOG.md` has an iteration-77 section; the version is `0.1.77` in
   `Cargo.toml` and `Cargo.lock`; `verify-static.py` asserts the four decisions and the new graph
   modes.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/event.rs` | modified | `TrafficScope` gained `Aux` and `Zapret`, with docs saying the scopes are views and may overlap |
| `crates/neko-runtime/src/zapret/exit.rs` | modified | `CONTAINER_CONTROLLER_PORT`, `LABEL_CONTROLLER`, `clash_api` in the rendered document, `ExitRecord.controller_port`, positional parse, tests |
| `crates/neko-runtime/src/zapret/carrier.rs` | modified | `LIST_FORMAT` carries the controller label; `ExitRun.controller_port`; the loopback publish; LAN-still-loopback and listing-format tests |
| `crates/neko-control/src/zapret.rs` | modified | `controller_port()` reservation, `ExitController`, `running_exit_controllers()`, `measurable_exits()` and its test |
| `crates/neko-control/src/app.rs` | modified | collector rewritten for an optional Primary and four sources; `TrafficGraphSampler` per-source baselines; `all_scope_rates`; exit connection lines; `fetch_aux_controller_snapshot` became `fetch_controller_snapshot`; tests |
| `crates/neko-tui/src/state.rs` | modified | `GraphMode::{Aux,Zapret}`, four histories, visibility via `socks_channel_count`, `initial_graph_mode` |
| `crates/neko-tui/src/reducer.rs` | modified | five-state graph cycle and its test |
| `crates/neko-tui/src/traffic.rs` | modified | per-mode scope notes, per-scope series test |
| `crates/neko-tui/src/render.rs` | modified | graph visible while any channel is live, including exit-only |
| `crates/neko-tui/src/action.rs` | modified | help text `graph off/primary/aux/zapret/all` |
| `scripts/verify-static.py` | modified | three new checks (rendered API and boundary, four scopes and the union, ADR-0208); markers updated for the renamed reader and the five-state cycle |
| `docs/adr/ADR-0208-a-zapret-exits-own-sing-box-is-its-accounting-source.md` | new | the decision record |
| `CHANGELOG.md` | modified | iteration 77 entry |
| `Cargo.toml`, `Cargo.lock` | modified | version `0.1.77` |
| `docs/working/nekotui-rs-iteration-77-working.md` | new | iteration memory |
| `docs/iteration_reports/nekotui-rs-iteration-77-report.md` | new | this report |

## Key decisions

- **The exit's own `sing-box` is the accounting source**, not `nft` counters (measured to count only
  ACKs/requests) and not `docker stats` (1–2 s, one lumped number, no destinations) — ADR-0208.
- **The controller is published on loopback only and is unauthenticated**, matching the product's own
  `sing-box` controllers: the published mapping is the trust boundary, not a second secret — ADR-0208.
- **The controller port is a container label**, because an exit outlives the daemon that started it
  and the container is the state (`ADR-0037`'s rule) — ADR-0208.
- **The scopes are views; `All` is the only union.** In chain mode `Primary` and `Aux` name the same
  bytes on purpose, so `All` omits AUX when a chain is applied; a zapret exit is always added because
  it is dialled directly — ADR-0208.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | |
| `cargo check --workspace --all-targets` | passed | no errors and no new warnings |
| `cargo clippy -p neko-domain -p neko-runtime -p neko-control -p neko-tui --all-targets` | passed (pre-existing findings remain) | two findings in new code fixed; the rest are old pedantic warnings in untouched files |
| `cargo test --workspace --no-fail-fast` | 1781 passed, 4 failed, 6 ignored | the four are `zapret::lan_relay` binding `127.0.0.2`, environmental (below) |
| `python3 scripts/verify-static.py` | 255 passed, 0 failed, 1 warned | warning is the pre-existing "no build caches" check |
| `sh scripts/test-zapret-entrypoint.sh` | passed | 18 checks; the image entrypoint still selects the engine correctly |
| `sh scripts/test-install-sh.sh` | passed | `install.sh smoke: PASS` |
| `sh scripts/test-release-packaging.sh` | passed | 5 archives, version `0.1.77` read from `Cargo.toml` |
| live export + throwaway container + SOCKS transfer | passed | `/connections` totals 585/4880 after one request, 1170/9783 after two, persisted after close |
| live labelled container + `nekotui zapret exit status` | passed | the row appears and the 9-field listing exposes `controller=49616` |

**Pre-existing errors** (existed before the iteration):
- Four `zapret::lan_relay` tests fail because this machine cannot bind `127.0.0.2`; reproduced
  independently with a bare Python socket (`[Errno 49] Can't assign requested address`). Recorded as
  environmental in iterations 61, 63, 67, 69, 73, 74, 75 and 76.

**Fixed errors and their regression tests** (found by clippy on new code):
- `single_match` in `TrafficGraphSampler::observe` — rewritten as `if let`/`else`; covered by the
  sampler tests.
- `unused self argument` in `fresh_rates` — moved out of the `impl` as a free function; covered by
  the same tests.

## Commands

```bash
# build
cargo build -p nekotui -p nekotuid

# tests
cargo test --workspace --no-fail-fast
python3 scripts/verify-static.py

# run: a real export and a throwaway container
./target/debug/nekotui zapret export --out tmp/zapret-e2e "general ALT11 [flowseal]"
docker run -d --name nekotui-zapret-probe --cap-add NET_ADMIN --cap-add NET_RAW \
  --dns 1.1.1.1 -p 127.0.0.1:23999:1080 -p 127.0.0.1:49279:9090 \
  -v "$PWD/tmp/zapret-e2e:/etc/zapret:ro" -v "$PWD/tmp/zapret-e2e/assets:/zapret" \
  nekotui-zapret-exit:latest
curl -x socks5h://127.0.0.1:23999 https://example.com
curl -s http://127.0.0.1:49279/connections
```

**Manual verification:**
1. Start an exit with this build (`nekotui zapret exit up <strategy>`) and open the TUI.
2. Send traffic through its SOCKS port, then press `g` until the header says `*only zapret`.
3. The graph shows the exit's rate, the log panel shows `[ZAPRET <port>] conn: -> host:port`, and
   `All` shows the same bytes once — not twice.

## Not done and limitations

None.

### Limits of what the result can say

These are consequences of the design, not unfinished work; each has a reason and a source.

| Item | Reason | Evidence |
|---|---|---|
| Exits started by `0.1.76` are not accounted until restarted | They carry no controller label; the reader skips them instead of guessing a port | `ExitRecord.controller_port: Option<u16>`; changelog |
| The exit's totals include retransmissions and its own DoT lookups | The container's `sing-box` is the honest "what went through this exit" view; the log lines suppress `:853` but the counters cannot | ADR-0208, Consequences |
| The research's optional `/traffic` stream and `m`-window rates | `/connections` already carries the cumulative totals the sampler needs | ADR-0208, Alternatives |
| A live end-to-end run through the product's own `exit up` | It would change the maintainer's live exit set; the same code path was exercised with a throwaway container carrying the product's labels | working document §5 |

## Notes for the next iteration

- Restarting a `0.1.76`-era exit is what makes it appear in the graph; worth a line in the release
  notes, not a migration.
- If exits ever get a second API endpoint (the `/traffic` stream), the sampler is the only consumer
  and can be switched without touching the scopes.
- The `nexit` window's exit rows could show the graph's per-exit rate next; the sampler already keeps
  per-exit baselines by container name.
