# Changelog

## Unreleased — iteration 11

- restored a manual-only GitHub Actions surface with primary CI, five-platform native verification, extended upstream/performance/package checks, and an opt-in draft release workflow; all external Actions are full-SHA pinned and no push/PR/tag/schedule trigger is enabled yet;
- completed the `G` group-manager workflow so create, switch, edit, transactional reorder, delete confirmation and reload remain inside the manager with inline API errors and revision-aware persistence;
- implemented lossless sing-box Shadowsocks SIP003 mapping for the runtime-supported `obfs-local` and `v2ray-plugin` plugins, including deterministic Clash `plugin-opts` conversion; unknown plugins and plugin/cipher backend conflicts remain fail-closed instead of being routed heuristically to Xray;
- added the connection-gated Primary/All traffic graph in the upper-right of the log pane with the exact `Off -> Primary -> All -> Off` cycle, narrow-terminal rate fallback, independent bounded histories and no log-geometry reflow; the follow-up aligns it with the Go reference at one history sample per second while retaining the handbook's 600-sample history bound, visible-window peak labels and a `*only primary` note while AUX is active;
- introduced traffic-specific UI invalidation/coalescing with a 100 ms graph frame floor, then tightened the source path so controller accounting can remain at 250 ms while graph events are emitted only once per second; Primary rates use the primary controller only, All adds the independently sampled AUX controller, and stale AUX recovery cannot create a cumulative catch-up spike;
- hardened the iteration-11 graph follow-up around committed samples: published one-second buckets are immutable, visible `↑`/`↓` values are peaks from the exact braille window, partial AUX recovery cannot be annualized into a false spike, and the four-row overlay now shows the connected endpoint plus `[CC, City]` and a compact `(group)` label without per-frame catalog work;
- extended the supplemental static verifier with full-SHA workflow checks and iteration-11 group/graph/SIP003 architecture invariants;
- fixed full configuration restore rejecting exports written by the legacy Go NekoTUI and by pre-iteration-10 Rust builds: `parse_restore` now distinguishes a JSON syntax error, an unsupported schema and the legacy portable shape, and a new adapter converts `"app": "nekotui"` documents (flat groups with `subscription_url`/inline servers, `clash_api_port` settings, name-referenced profile selections, no stable identities) into the same `AppConfig` + `ConfigRestorePlan` the versioned path produces, reusing the compatibility importer's legacy server mapper, synthesizing UUIDv7 identities, collapsing `(group_id, dedupe_key)` collisions, guaranteeing exactly one active profile and reporting skipped servers, unmapped transports and the unresolvable legacy `selected_server_key` as event-log notes; a real 20-group/1135-server legacy export now restores as 1091 servers, 19 subscriptions, 3 profiles and 4 rules instead of failing as "not valid NekoTUI JSON v1", and ADR-0021 records the boundary that keeps `ConfigBackupV1` strict;
- fixed subscription sources being refused outright on a real 2.7 MiB/9,949-entry aggregator dump: the control-character allowance now scales with document size (`chars / 4096`, floor 32) instead of a hard cap of 32, so a valid UTF-8 document carrying 76 damaged characters is no longer reported as binary, and an overlong line is fatal only when overlong lines are a minority so a wrapped single-line payload is accepted while a genuine runaway line still fails; both gates keep their dense-binary and mixed-document regressions;
- added a repair pass for the aggregator artifacts found in that dump, each emitting a stable warning code so no repair changes a server silently: `&amp;`/`&#38;`/`&#x26;` are decoded before query parsing (recovering `pbk=` on 105 lines that were reported as "Reality public key is missing"), a transport kind is read as a bare `[A-Za-z0-9_-]` token so provider channel tags glued onto it (`type=tcp%231%E2%9B%91%EF%B8%8F@channel`, `type=tcp@channel`, `type=tcp,`, a double-decoded `tcp\u{ac}e=…`, and the same shape inside VMess `net`) resolve to the real transport, and a `ss://`/`vmess://` link carrying a UUID credential plus an Xray-style query is reparsed as VLESS under a deliberately narrow condition that leaves genuine Shadowsocks and VMess links untouched; Shadowsocks credentials are percent-decoded before base64 decoding so `%3D` padding works, and a port is read as its leading digit run so a separator left behind by a lost query delimiter no longer discards the endpoint;
- kept the deliberately unrecoverable classes rejected rather than guessed: a credential that is not a UUID is reported with an actionable message instead of being given a placeholder identity; on the reference dump rejections fall from 271 to 220 of 9,949 entries, while the valid count settles at 8,235 because the repairs unify mangled variants with their clean copies; `fixtures/import/aggregator-artifacts` reproduces every shape with synthetic hosts, UUIDs and passwords and ADR-0022 records the decisions (its `xhttp` decision was later reversed by ADR-0023, which added XHTTP as a typed canonical transport rendered by the auxiliary Xray backend);
- added XHTTP as a typed canonical transport following ADR-0015 decision 10: `Transport::Xhttp { path, host, mode }` with a kebab-case `XhttpMode` carrying Xray's exact wire spellings, `splithttp`/`split_http`/`split-http` normalized to the same variant, a shared `transport_requires_xray` predicate that routes VLESS/VMess/Trojan nodes carrying it to the auxiliary Xray sidecar, dedupe/export/round-trip participation, an `xhttpSettings` rendering in the Xray config and a fail-closed error in the sing-box compiler instead of a silent fall-through to raw TCP; on a real 1,000-entry subscription this recovered 51 VLESS nodes (81% of that file's rejections), and a `vmess://<base64>#<name>` link no longer fails as invalid base64 because the fragment is split off before decoding (ADR-0023);
- fixed a real 1.32 MB/4,784-entry subscription being refused as "import source looks binary or uses an unsupported text encoding": the file is valid UTF-8, but a provider had piped it through a single-byte decoder, so every byte of each multi-byte UTF-8 sequence survived as a `U+00xx` character — 2,366 C1 controls in 597 runs, all inside URI fragments, with `ð`+`U+009F`+`U+0087`+`·` reassembling to the exact bytes of `🇷🇺`; a new `repair_latin1_mojibake` pass restores such a run only when it contains a C1 control (which cannot occur in legitimate text, so its presence proves the mis-decode), its bytes re-validate as UTF-8 and the result introduces no new control, which is why the innocent latin-1 pair `é©` — whose bytes happen to spell `U+0269` — is left alone, and every restore is reported through `repaired_mojibake` plus a `repair_latin1_mojibake` warning on both the file and subscription-fetch paths;
- removed the absolute `chars / 4096` cap from the control gate so the relative bound is the only limit: a document at the 0.5% ceiling is still 199/200 clean text, while the cap (322 on that file against 2,366 damaged characters) refused a source the relative bound already passed with a factor of 2.8 to spare; dense binary is still refused because a buffer of repeated `0x01` is 100% controls, and the `rejects_dense_binary_controls` regression plus a new all-C1 case keep that fail-closed; the same file now imports 4,697 of 4,784 entries with 4,509 servers on sing-box and 188 on the auxiliary Xray backend;
- named the third-party redaction behind the largest remaining rejection class: 67 entries carried Cloudflare's email-protection placeholder `[email protected]` in place of the whole `credential@address` pair and were reported as "invalid IPv6 address", which describes the stray `[` rather than the cause, so a check that runs only after URL parsing has already failed now reports that the link no longer names a server; the entries stay rejected because a signature match is not sound — 87 healthy lines shared the exact port/transport/path/host/sni tuple of a single placeholder line while naming 87 different servers, so the tuple identifies a provider profile and not a node; the remaining 14 provider account tokens and 6 Reality links with no public key are likewise unrecoverable, and `fixtures/import/latin1-mojibake` reproduces the whole shape end to end with synthetic credentials while ADR-0024 records the decisions.

## Unreleased — iteration 10

- fixed the native follow-up reported in `it10_test.md`: the server-details formatter is crate-private and BOM-less short UTF-16 BE/LE is detected before the byte-valid UTF-8 fast path, addressing the two importer regressions without weakening dense-binary rejection;
- made the selected-server details body an explicit aligned two-column `label │ value` view so labels and values each share a stable left edge;
- made footer flash severity semantic (neutral muted gray, success green, error red), made completed latency/speed events retain `tested/total` plus light/full counts, and changed the idle runtime-version segment to muted gray with both sing-box and Xray versions;
- implemented the first deterministic Xray runtime slice from ADR-0015: persisted `RequiredBackend`, `x` protocol badges such as `VLESSx`/`SSx`, configured/bundled/dev Xray resolution, prevalidated owner-only sidecar config, bounded loopback-SOCKS lifecycle, tester/Primary parity, and fail-closed Xray-backed AUX; ordinary nodes remain on sing-box and arbitrary sing-box failures never select Xray;
- aligned the represented classifier subset with the Go reference: legacy VLESS vision-udp443, selected Xray-only Shadowsocks methods and represented Xray-only TLS fingerprints can select Xray, while plain HY2 remains native sing-box until typed FinalMask/XHTTP/mKCP semantics are preserved instead of guessed;
- expanded selected-server `e`/`v` details to protocol/runtime/test/traffic/source/raw-URI fields with in-modal canonical-URI copy, raw-URI edit and delete actions;
- added versioned full configuration JSON backup/restore preserving stable groups/subscriptions/server IDs/profiles/rules/settings while excluding runtime observation/journals/tokens, with owner-only file export, copied-path import, destructive confirmation and stopped-runtime enforcement;
- removed duplicated group/profile/system/TUN actions from the server toolbar, changed service state labels to `Service: [installed]` / `Service: [not installed]`, and made the group-bar hint collapse preserve essential state/actions at narrower widths;
- restored the Go reference GeoIP provider priority (Cloudflare, ip-api.com, ipapi.co, ipwho.is) under a shared three-second budget instead of racing public providers, preserving country-only fallback while preferring a later city-bearing answer;
- reworked import detection around allocation-light early scheme/structured checks with bounded JSON/YAML/Base64/mixed recovery, including malformed structured-config fallback and complete leading-URI line preservation for field configs whose display fragments contain spaces;
- added ADR-0019 for full-backup replacement semantics, stable identity preservation, SQLite transaction scope and the explicit filesystem/SQLite compensating rollback boundary.

## Unreleased — iteration 9

- split persistent service installation from active backend selection in the TUI: Service manages installed/autostart state while Engine explicitly switches Temporary/Background through a disconnect/reconnect confirmation boundary;
- upgraded the footer into a 10-second event surface with idle hotkey/core-version fallback and non-expiring structured latency/speed progress while tests are active;
- added the disabled-by-default `full-parallel-tests` scheduler feature, preserving the existing 32/3 limits while optionally removing chunk-tail idle time;
- made development service control self-contained: `just run`/`just dev` incrementally build `nekotuid`, and Linux/macOS dev launches register a daemon wrapper that preserves the same isolated dev home and pinned sing-box path across service-manager startup;
- added a stable explicit daemon entrypoint for service registration, refreshed existing Unix service definitions through the version-following installer launcher, and strengthened `curl | sh`/archive packaging smoke coverage so released users receive a prebuilt daemon rather than needing Rust/Cargo;
- fixed release-installer repository placeholder validation so baking `@REPOSITORY@` no longer also rewrites the sentinel into an always-invalid repository check;
- fixed short BOM-less UTF-16 BE/LE detection exposed by native iteration-9 tests by replacing integer-divided zero-lane thresholds with direct ratio comparisons.

## Unreleased — iteration 8

- made the current speed test authoritative over older latency evidence: a failed quick+strict speed session now persists `Unavailable` even if the row was previously blue, while a real bounded quick-download proof is blue `Reachable` and full throughput success is green `Available`;
- added Go/Throne-aligned GeoIP collection during speed testing through the same disposable local proxy, with concurrent provider fallback and non-destructive persistence: successful country/city refreshes are shown as `name [CC, City]`, while failed speed/latency/Geo probes never erase previously known GeoIP;
- fixed the iteration-8 sing-box legacy macOS manifest key: TOML keys containing `10.13` are now quoted so serde sees one flat target entry; added schema-level upstream-manifest verification and an xtask regression that deserializes both sing-box and Xray manifests, preventing the `missing field url` bootstrap regression;
- fixed local sing-box bootstrap on Intel macOS 10.15/11 by selecting the upstream legacy macOS 10.13 compatibility asset; cache stamps now include the concrete upstream asset and failed version checks report process status/stdout/stderr instead of a generic error;
- hardened the existing `Reachable` status contract with domain/store regressions and exact DB round-trip coverage; destructive `u` cleanup now removes only strict `unavailable` rows and preserves blue reachable/transient-error evidence;
- fixed macOS TUN generation to leave `interface_name`/stack unset so sing-box allocates a valid `utun*` device, matching the Go and Throne references instead of forcing invalid `nekotui0`;
- added pinned Xray 26.3.27 bootstrap/release fetching beside sing-box, target-specific verified asset selection, package inclusion, third-party notices and advisory upstream checks while leaving runtime backend selection gated by ADR-0015;
- made all GitHub workflows manual-only for the pre-stable phase and expanded the release workflow into a five-target native build/package/archive/metadata pipeline with SHA-pinned Actions, pinned `cargo-deny 0.20.2`, network-free packaging smoke, and no automatic publication;
- added versioned GitHub release installers for Unix and Windows, archive/checksum metadata generation, a network-free Unix installer smoke, and release documentation;
- changed `just dev` to be a direct run recipe and added `just xray`, `just upstreams`, `just upstream-check` and `just xray-check`;
- moved file diagnostics into shared bounded non-blocking platform logging with 10 MiB rotation, five-file retention, full/lite separation, reduced sing-box chatter, queue/write-error counters, and a private import-pipeline stream with encoding/count/timing events; removed the stale unused `tracing-appender` workspace dependency that was absent from the committed lockfile;
- strengthened static verification for the status cleanup, macOS TUN shape, manual workflow policy, Xray packaging, installer and logging invariants.

## Unreleased — iteration 7

- completed group-manager editing for name, manual/subscription kind and subscription URL while preserving revision checks, reorder/switch/delete behavior and refreshing subscription state in both embedded/remote TUI flows;
- made lowercase latency/speed tests start at the current cursor and continue downward in the active sort order, while uppercase all-group tests retain full-scope behavior;
- exposed test operation scope in snapshots so the exact active `l`/`L`/`s`/`S` button can be highlighted and pressing that same action again cancels only that scope;
- added two confidence tiers for server tests: a permissive HTTP/download discovery tier persists as blue `reachable`, while the existing stricter HTTPS/full-throughput tier persists as green `available`;
- added bounded UTF-8 BOM, UTF-16 LE/BE (including BOM-less heuristic), Windows-1251/1252 decoding and sparse-control repair for large textual file/subscription inputs that were previously rejected as non-UTF-8/binary;
- fixed generated TUN paths for relative application/XDG roots, restored stable per-user temporary runtime identity, and reworked Linux one-time TUN authorization around a private TUN-only sing-box copy with file capabilities, keeping Primary/AUX on the original unprivileged executable; macOS sudo authorization is retained for the controller session across TUN restarts;
- completed an Xray fallback spike and ADR: Xray remains a deterministic indirect sidecar only for canonical semantics that cannot be represented losslessly by sing-box; runtime-error-based generic fallback is explicitly rejected until the domain/import migration is implemented;
- removed per-row UUID string allocation from original-order projection/test ordering and expanded static/unit regression coverage for the iteration-7 behavior.

## Unreleased — iteration 6

- aligned latency/speed hotkeys with the Go reference: `l`/`s` test the current group and `L`/`S` test all groups; the TUI no longer routes lowercase speed testing through the selected server;
- made URL and file imports carry source provenance into an atomic subscription-backed group, reuse the same normalized name+source identity on re-import, refresh file-backed subscriptions locally, and preserve Finder-copied files as `file://` URLs on macOS;
- made source re-import update the imported server shape for an existing dedupe key while preserving stable identity and observed latency/speed/traffic/geo state, without deleting source rows that are absent from a one-off re-import;
- normalized terminal-unstable names like the Go UI: country flags become `[CC]`, unstable emoji/pictographs and RTL/bidi runs are removed, with the same guard applied at render time for rows stored by older builds;
- split test-result styling from row styling so available latency/speed values render green while unavailable results remain muted gray;
- added bounded sing-box Clash `/connections` process attribution for Primary/TUN/AUX, including process/path fallback, target/chain/rule projection, TUN bridge de-duplication, and a once-per-flow semantic `conn:` event;
- reused the existing AUX traffic snapshot for AUX process attribution instead of adding a second high-frequency `/connections` request, and recorded the bounded background-observer exception in ADR-0013;
- extended static regression checks for group/all testing, source-backed import groups, source re-import, Finder clipboard files, stable-width names, result palette and process attribution.

## Unreleased — iteration 5

- stopped interactive tracing from writing over Ratatui's alternate screen; normal TUI tracing now goes to the platform log directory while sing-box stdout/stderr is bridged into the bounded public event log;
- rebuilt the event-log presentation around one event per visual row, Go-style severity markers/timestamps, paused unseen-line counts and robust ANSI/runtime-prefix sanitization;
- made runtime connection markers, quit guards, graph activation, system-proxy eligibility and header state require both Applied state and an Observed `ready=true` runtime plane; persisted selection remains a separate `+` marker;
- made system-proxy status re-observe the native OS state against the exact journaled applied snapshot before reporting it active, and tightened recovery to require an observed-ready Primary;
- aligned the full server-header surface with the Go reference: idle gray, SOCKS green, system-proxy blue and TUN red, with TUN > system proxy > SOCKS > idle priority;
- changed embedded startup recovery so stale remembered Desired runtime is not silently reconnected after crash cleanup; daemon mode retains continuity recovery. ADR-0012 records the policy;
- fixed EventHub log sequence allocation to happen inside the single event owner, restored the handbook 5000-line public ring, and added runtime-log lag diagnostics;
- added regression/static checks for observed runtime truth, terminal-safe tracing, header palette state and public runtime logging.

## Unreleased — iteration 4

- fixed generated sing-box 1.12+/1.13 configs to use explicit `domain_resolver` / `route.default_domain_resolver` across disposable tests, Primary, AUX and TUN, and aligned Primary DNS roles with the Go reference so proxied DNS goes through the Primary outbound;
- extended compatibility mapping with runtime-only compact UUID canonicalization, Xray TCP HTTP-header mapping, VLESS packet-encoding parity, malformed hierarchical credential repair, strict uTLS/Reality/Hysteria2/SOCKS validation and additional stable repair diagnostics;
- fixed bounded nested-Base64 recursion so the existing `nested-base64` compatibility fixture reaches its inner URI instead of being rejected after the first decode;
- made latency-test failures retain bounded redacted stdout/stderr from the disposable sing-box and report individual probe target errors, making config/start/probe failures distinguishable instead of collapsing to `unavailable`;
- added cyclic server-list and event-log navigation, correct per-pane page sizes, `Home`/`End` log semantics and paused-log viewport stability while new events arrive;
- removed the reported dead `neko-control::app::io_error` helper and expanded regression tests/static architecture checks for the resolver, mapper, nested-import and navigation fixes;
- fixed the iteration-4 native Ratatui compile regression where `Terminal::size()` returns `Size` but navigation geometry requires `Rect`; the call now uses Ratatui's `Size -> Rect` conversion before `navigation_rows`.

## Unreleased — iteration 3

- added disposable per-server sing-box test processes so latency and speed checks exercise the actual imported protocol without changing the selected Primary/TUN/AUX runtime;
- added bounded all-groups latency/speed operations with cancellation, same-scope `test_busy` protection, and 32/3 concurrency limits;
- added a 500 ms runtime child-health poll; unexpected Primary exit now marks the runtime failed, tears down TUN/AUX dependents and allows owned system-proxy state to be restored;
- made system-proxy enable transactional and added administrator-authorized macOS `networksetup` writes while refusing states that cannot be restored exactly;
- aligned the wide TUI split and decorative timing with the Go reference: half server/half log content, slow star-cohort changes and a periodic upper-right meteor under the 12 FPS handbook cap;
- updated generated sing-box routing for 1.13 ICMP matching and fail closed on enabled legacy GeoIP/Geosite rules pending the ADR-0011 rule-set migration;
- bounded `sing-box check`, strengthened config-error redaction, and restored the five handbook workflow skeletons.

## Unreleased — iteration 2

- fixed the Tokio runtime-event bridge so a `watch::Ref` is not held across an async send, restoring `Send` safety for `tokio::spawn`;
- fixed mixed-text VLESS extraction where the `ss://` suffix inside `vless://` was incorrectly treated as a second URI;
- restored explicit TLS/Reality repair warnings while keeping safe default-port inference for malformed legacy inputs;
- hardened terminal text normalization to remove CSI/OSC/string escape sequences and bidi controls instead of leaking escape payload text;
- reused the shared Base64 container decoder, surfaced WireGuard URIs as explicitly unsupported, and removed the reported dead-code warnings;
- restored handbook CI workflow skeletons and made developer/run/xtask recipes consistently use the committed lockfile with `--locked`;
- fixed the iteration-2 native follow-up compile error in `finish_draft`: `canonical_uri` already returns `Option<String>`, so the invalid `Option::ok()` call was removed;
- removed the now-unused `parse_vmess_object` import that was surfaced by the same native build;
- set the workspace/clippy MSRV to Rust 1.98.0 for the current Homebrew baseline while keeping the preferred rustup/CI toolchain at 1.98.1.

## 0.1.1 — bootstrap iteration 1.1

- expanded compatibility importer and repair/mapping pipeline;
- completed selected-only sing-box compiler for Primary/AUX/TUN profile routing;
- wired TUN/system-proxy/runtime actions through embedded and daemon clients;
- expanded SQLite actor operations for reorder/dedupe/drop-unavailable/profile rules/telemetry;
- rebuilt Ratatui interaction layer around declarative hotkeys, modal states, visible-row virtualization and braille traffic history;
- hardened daemon/embedded ownership and bootstrap recovery flow;
- added deterministic parser/store/TUI fixtures and iteration report.

## 0.1.0 — bootstrap iteration 1

Initial architecture bootstrap and vertical proof of concept.
