# ADR-0208 — A zapret exit's own sing-box is its accounting source, and the graph names its scopes

**Status:** Accepted (iteration 77).
**Date:** 2026-11-19
**Related:** `ADR-0041` (the zapret container exit is the product's traffic), `ADR-0037` (a refusal is
recorded where the fact lives), `ADR-0086` (two engines share a strategy name), `ADR-0013` (process
attribution reads the 250 ms accounting snapshot), `ADR-0171` (a container exit counts as a channel),
`ADR-0076` (one exit image carries both engines).

---

## Context

A zapret exit is a container: a client dials the published SOCKS port, the container's `sing-box`
terminates SOCKS and opens a new connection inside its netns, `nfqws` desynchronises that connection
(`ADR-0041`). Until iteration 77 the product therefore knew how to *start* an exit and how to *list*
it, but not what it carried:

- the traffic graph had two sources, both belonging to the product's own `sing-box` processes
  (Primary and AUX controllers);
- the log panel showed `conn:` lines from those same controllers, so a user whose only channel was an
  exit saw an empty graph and no connection lines at all;
- the graph's two scopes, `Primary` and `All`, said nothing about AUX as a view of its own, and in
  chain mode `All = primary + aux` counted the AUX payload twice (each AUX process dials the Primary's
  `chain-in`, `CD-03`).

The research report (`tmp/zapret-container-traffic-research.md`) measured the candidates against a
real exit:

| Candidate | Measured |
|---|---|
| `nft` counters in the container | count only ACKs/requests (`tcp dport` sees what `nfqws` reinjects), not payload |
| `docker stats --no-stream` | 1–2 s per call, one lumped number, no destinations |
| the container's `sing-box` Clash API | `/connections` per flow with `host`, `destinationPort`, `rule`, `chains`, `upload`, `download`, and cumulative `uploadTotal`/`downloadTotal`; once-per-second `/traffic`; `with_clash_api` is in the shipped `sing-box 1.14.4` |
| host-side proxy in front of the exit | an extra hop and a second failure point between the client and the desync |

The container's `sing-box` is the only process that sees every byte **and** every destination of the
exit's traffic, and its JSON is the exact shape the product already parses for its own controllers.

## Decision

**1. The exit's own `sing-box` is the accounting source.** `exit::singbox_document` renders
`experimental.clash_api.external_controller = "0.0.0.0:9090"`, a new
`exit::CONTAINER_CONTROLLER_PORT`. The container side is fixed because the image is a contract and
the strategy is a later choice, exactly like `CONTAINER_SOCKS_PORT = 1080`. No image rebuild is
needed: the pinned `sing-box` already carries `with_clash_api`.

**2. The host publishes the API on loopback only, on a port it chooses.**
`ZapretService::controller_port` reserves `127.0.0.1:0`, reads the port and releases it, skipping the
shared AUX block and the chain range. `docker run` gets a second mapping,
`-p 127.0.0.1:<port>:9090`, which is **always** loopback even when the exit itself is LAN-shared: the
controller is not a channel, and a LAN-shared exit must not expose an API that can reconfigure it.
`a_lan_shared_exit_still_publishes_its_controller_on_loopback_only` fails if the publish host ever
follows the channel.

**3. The port is a container label, `nekotui.zapret.controller`.** The container **is** the state
(`ADR-0037`): an exit outlives the daemon that started it, so after a restart the reader has only the
container to ask. `LIST_FORMAT` carries the label, `ExitRecord.controller_port: Option<u16>` reads it,
and a container started before the label existed parses as `None` — "not accounted", never a guessed
port. The same reasoning already gives `LABEL_PORT`, `LABEL_STRATEGY`, `LABEL_ENGINE` and friends.

**4. Reading is bounded, and a failure is not an exit failure.** The exit **list** is refreshed every
5 s (`ZAPRET_EXIT_LIST_INTERVAL`: a carrier detection plus `docker ps`), the controllers themselves at
the existing 250 ms accounting cadence, and a controller that does not answer is retried after 30 s
(`ZAPRET_EXIT_RETRY`). An exit from a build without the API answers `ECONNREFUSED` forever; retrying
it four times a second would be a busy loop whose message nobody can act on. Probe exits are not
sources at all: `measurable_exits` keeps only running **transport** exits with a controller label, so
a measurement's instrument (`ZapretExitRole::Probe`) never appears as a channel's traffic.

**5. No API secret, because the mapping is the boundary.** The product's own `sing-box` controllers
are unauthenticated on loopback (`ADR-0013`), and adding a secret here would create a second policy
for the same kind of endpoint. The trust boundary is the published mapping: `127.0.0.1` on the host,
which only the same user can reach. A container that binds `0.0.0.0:9090` inside its netns is not
reachable from anywhere else, because nothing else is published to it.

**6. The scopes are views; only `All` promises each byte once.** `TrafficScope` gains `Aux` and
`Zapret` beside `Primary` and `All`, and `GraphMode` cycles `Off → Primary → Aux → Zapret → All`:

| Mode | Source | Chain on |
|---|---|---|
| `Primary` | Primary controller totals | includes the AUX payload the Primary carries |
| `Aux` | AUX controller totals | the same payload, overlapping with `Primary` on purpose |
| `Zapret` | sum of the running transport exits | unaffected |
| `All` | union | `primary + zapret` — AUX omitted because it is already inside `Primary` |

`all_scope_rates(rates, chain_applied)` is the one place that decision is made, so no emitter adds
the union a second way. `the_all_scope_is_a_union_and_a_chain_does_not_count_aux_twice` pins the
arithmetic; `Primary` and `Aux` keep overlapping because that is what each of them means.

**7. A connection line names the destination, not a client.** One
`[ZAPRET <port>] conn: -> host:port` line per new flow, deduped by the flow id across polls. No
process is named: inside the container the client is the Docker gateway, and printing it would look
like attribution. The exit's own DNS-over-TLS lookups (`:853`) are skipped — they are plumbing it
performs before it can reach anything, and one line per lookup would bury the traffic those lookups
resolve.

**8. The graph follows the channels, not the Primary.** Visibility and the `g` cycle key off
`socks_channel_count()` (`ADR-0171`), so an exit-only session can turn the graph on, and a fresh
session opens on the most specific live source: `Primary`, else `Aux`, else `Zapret`.

## Consequences

- **An exit's numbers are the exit's own view.** They include what the container's `sing-box` counted,
  which is payload seen inside the netns: retransmissions caused by the desync are counted, and the
  DoT lookups are counted even though their log lines are suppressed. That is the honest answer to
  "what went through this exit", and it is the same shape the product already shows for its own
  processes.
- **An exit started by an older build is not accounted** until it is restarted. It answers no
  controller label, keeps running, and costs nothing: the reader skips it. This is stated in the
  changelog rather than hidden.
- **A carrier may lose the mapping.** The published port can disappear (a runtime restart, a machine
  that changed networks). The poll then fails, the exit is retried after 30 s, and the rest of the
  graph keeps working — the channel itself is unaffected.
- **No image or packaging change.** `with_clash_api` was already in the binary, and the label travels
  in the same `docker run` that already carried five labels.
- **The `/traffic` push stream and the `m`-window rates** the research listed as optional are not
  used: `/connections` already carries the cumulative totals the sampler needs, and a second endpoint
  would be a second thing to keep in agreement.

## Alternatives considered

- **`nft` counters as the source** — measured to count only the packets the filter sees (ACKs and
  requests), so it under-reports payload by construction.
- **`docker stats`** — 1–2 s per call, one number per container, and no destination, so it can feed a
  total but not a log line or a scope breakdown.
- **A host-side proxy in front of the exit** — would give the host a controller of its own, at the
  cost of moving every byte through one more process and adding a failure point between the client
  and the desync the exit exists to perform.
- **Deriving the controller port from the channel port** — the two are different mappings on different
  interfaces, and the derivation would silently read whatever answers there when the runtime reassigns.
