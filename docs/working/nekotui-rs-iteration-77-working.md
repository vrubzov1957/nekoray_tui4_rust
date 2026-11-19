# Working document: iteration 77 — a zapret exit reports its traffic, and the graph names its scopes

> Document status: complete (all items verified; changes left uncommitted)
> Started: 2026-11-19 · Last updated: 2026-11-19
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It describes the real state of the working tree, not intentions.

## 1. Task

The maintainer's message, in order:

1. **Implement the research's recommendation.** The `tmp/zapret-container-traffic-research.md` report
   found that a zapret exit's own `sing-box` already exposes a Clash API, and that reusing the
   product's existing controller poll gives both per-connection log lines and the traffic graph with
   no image rebuild. Implement that.
2. **Change the graph modes to `Off → Primary → AUX → Zapret → All`.** The scopes may overlap:
   * `Primary` — the Primary controller's traffic;
   * `AUX` — everything through AUX channels, except the Primary (i.e. the AUX controller);
   * `Zapret` — everything through zapret containers;
   * `All` — everything.
   Check that **chain mode** is accounted for correctly (in a chain the AUX payload is also carried by
   the Primary, so `All` must not count it twice).

Non-goals: changing the proxy-side accounting, the zapret strategy model, or the container image.
No commit unless asked.

## 2. Initial state

- Branch `main` at `8856571` (iteration 76 pushed), version `0.1.76`, working tree clean.
- The research report and its throwaway configs are under the git-ignored `tmp/`.
- Zapret exits are containers; their `sing-box` is rendered by `exit::singbox_document` and already
  has `with_clash_api` (measured: `sing-box 1.14.4`, tags include `with_clash_api`).
- The product's traffic accounting reads the Clash controller of its own sing-box processes
  (`app.rs:5571-5781`, 250 ms poll) and had no zapret source.
- The graph had two scopes (`Primary`, `All`); the TUI had `GraphMode::{Off,Primary,All}` and keyed
  visibility off `effective_connection_count()`.
- Chain mode: each AUX is a separate sing-box whose outbound dials the Primary's `chain-in`, so the
  same payload is counted by both controllers (`CD-03`). `All = primary + aux` double counted it.

## 3. Plan and status

| # | Item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Exit config exposes the controller | `singbox.json` carries `experimental.clash_api.external_controller = 0.0.0.0:9090`; `docker run` publishes it on `127.0.0.1:<ephemeral>` even for a LAN exit; the port is a label | done | `exit::CONTAINER_CONTROLLER_PORT`, live export below, `a_lan_shared_exit_still_publishes_its_controller_on_loopback_only` |
| 2 | Exit records carry the controller port | `LIST_FORMAT`/`parse_records`/`ExitRecord` agree; an older container without the label reads `None` | done | `LIST_FORMAT` is 9 fields / 8 tabs; `the_listing_format_asks_for_the_labels_the_records_are_built_from`, `a_label_less_record_is_no_ones_exit`, live `docker ps` parse below |
| 3 | Collector reads exits | running transport exits are listed at a bounded cadence (not 250 ms), each controller polled, failures back off; probes are excluded | done | `ZAPRET_EXIT_LIST_INTERVAL` 5 s, `ZAPRET_EXIT_RETRY` 30 s; `only_running_channels_with_a_controller_are_measurable` |
| 4 | Graph scopes | `TrafficScope` has `Aux` and `Zapret`; `GraphMode` cycles five states; `All` excludes AUX in chain mode; per-exit counter resets do not poison the rate | done | `all_scope_rates`; `the_all_scope_is_a_union_and_a_chain_does_not_count_aux_twice`; `traffic_graph_sampler_sums_exits_and_survives_one_restarting`; TUI 378 tests |
| 5 | Log panel | one `[ZAPRET <port>] conn: … -> host:port` line per new exit connection, deduped by flow id, no resolver noise | done | `zapret_connection_log_line`; `a_zapret_connection_line_names_the_destination_and_skips_the_exits_own_resolver`; live `/connections` payload below |
| 6 | Exit-only setup | the graph can be turned on and shows zapret traffic with no Primary; the mode defaults sensibly | done | `socks_channel_count()` visibility; `initial_graph_mode`; `the_graph_cycles_through_all_four_scopes_and_an_exit_alone_can_open_it` |
| 7 | Docs | ADR-0208, CHANGELOG, version `0.1.77`, report | done | `docs/adr/ADR-0208-…`, `CHANGELOG.md`, `Cargo.toml`/`Cargo.lock`, report |
| 8 | Verification | fmt, check, tests, clippy, static checks, a live measurement through a real exit | done | §5 |

## 4. Design notes

### Why the container's own sing-box

A client dials the published port, the container's sing-box terminates SOCKS and opens a new
connection inside its netns, `nfqws` desynchronises that new connection. So the container's `sing-box`
sees every byte and every destination, and its Clash API already has the exact payload shape the
product parses (`uploadTotal`, `downloadTotal`, `connections[].metadata.host`, `chains`, `rule`,
`upload`, `download`).

Measured on a throwaway container from a real export (`tmp/zapret-e2e`, strategy
`general ALT11 [flowseal]`):

```
$ docker run … -p 127.0.0.1:23999:1080 -p 127.0.0.1:<ephemeral>:9090 …
$ curl -x socks5h://127.0.0.1:23999 https://example.com     # http=200 size=577
$ curl -s http://127.0.0.1:<ephemeral>/connections
{"connections":[{"chains":["direct"],"download":4880,"id":"21c9aa81-…",
 "metadata":{"destinationPort":"443","host":"example.com","network":"tcp",
 "sourceIP":"172.17.0.1","type":"socks/in"},"rule":"final","upload":585}],
 "downloadTotal":4880,"uploadTotal":585}
```

A second request took the totals to `uploadTotal 1170 / downloadTotal 9783` with `connections: []`
— cumulative, counted once, and preserved after the flow closes. That is exactly what the sampler
subtracts.

### The controller port

- Container side: fixed `9090`, a new `exit::CONTAINER_CONTROLLER_PORT`.
- Host side: chosen once per activation (`127.0.0.1:0` bind, read, release), passed to `docker run` as
  `-p 127.0.0.1:<port>:9090`, and recorded in `nekotui.zapret.controller`.
- It is **always loopback**, even when the exit itself is published on `0.0.0.0`: the accounting API
  is not a channel and must not be reachable from the LAN.
- No secret, for consistency with the product's own sing-box controllers, which are also
  unauthenticated on loopback. The published mapping is the trust boundary; see ADR-0208.

### Scopes and chain mode

| Mode | Source | Chain on |
|---|---|---|
| `Primary` | Primary controller totals | includes the AUX payload it carries |
| `Aux` | AUX controller totals | same payload, overlapping with Primary on purpose |
| `Zapret` | sum of running transport exits | unaffected (`CD-13`) |
| `All` | union | `primary + zapret` (AUX omitted: it is already inside Primary) |

When chain is off, `All = primary + aux + zapret`. The scopes are allowed to overlap; `All` is the
only one that must not double count. The rule lives in one function, `all_scope_rates`, so the
emitter cannot add the union a second way.

### Failure behaviour

A missing controller (an exit started by `0.1.76`, an image without the tag, a carrier that lost the
mapping) must not break the exit or spam the log: the list skips records with no controller port, a
failed poll is retried after 30 s, and the rest of the graph keeps working. A counter that goes
backwards (an exit restarted) costs one empty interval rather than a negative rate.

## 5. Verification log

| Date | Command | Result | Notes |
|---|---|---|---|
| 2026-11-19 | `nekotui zapret export --out tmp/zapret-e2e "general ALT11 [flowseal]"` | passed | 110 tokens, 14 assets; `singbox.json` carries `"external_controller": "0.0.0.0:9090"` |
| 2026-11-19 | throwaway container + SOCKS transfer + `/connections` | passed | totals 585/4880 after one request, 1170/9783 after two, `connections: []` after close |
| 2026-11-19 | container with the product's labels + `nekotui zapret exit status` | passed | the row appears; the 9-field listing parsed `controller=49616` from `docker ps` |
| 2026-11-19 | `cargo fmt --all -- --check` | passed | |
| 2026-11-19 | `cargo check --workspace --all-targets` | passed | no errors, no new warnings |
| 2026-11-19 | `cargo clippy -p neko-domain -p neko-runtime -p neko-control -p neko-tui --all-targets` | passed with pre-existing findings | two new findings fixed (`single_match` in the sampler, `unused self` in `fresh_rates`); the rest are in untouched code |
| 2026-11-19 | `cargo test --workspace --no-fail-fast` | 1781 passed, 4 failed, 6 ignored | the 4 are `zapret::lan_relay` binding `127.0.0.2`; reproduced with a bare Python socket: `[Errno 49] Can't assign requested address` |
| 2026-11-19 | `python3 scripts/verify-static.py` | 255 passed, 0 failed, 1 warned | the warning is the pre-existing "no build caches" check |
| 2026-11-19 | `sh scripts/test-zapret-entrypoint.sh` | passed | 18 checks; the image's entrypoint still selects the engine correctly |
| 2026-11-19 | `sh scripts/test-install-sh.sh` | passed | `install.sh smoke: PASS` |
| 2026-11-19 | `sh scripts/test-release-packaging.sh` | passed | 5 archives, version `0.1.77` read from `Cargo.toml` |

## 6. Follow-ups

- The research report's optional extensions (`/traffic` push stream, `m`-window rates, nft counters
  for a cross-check) are not part of this iteration.
- Exits started before this build have no controller label and are not accounted until restarted.
  The live exits from `0.1.76` (2082, 2084, 2086, 2089) are in exactly that state.
- The container's numbers include retransmissions caused by the desync and the exit's own DoT
  lookups (whose log lines are suppressed). That is the honest "what went through this exit" number,
  but it is not byte-identical to a client-side counter; the ADR says so.
