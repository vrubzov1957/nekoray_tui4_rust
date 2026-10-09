# nekotui-rs — iteration 40 report (the TUN stops swallowing the WARP transport)

**Status: DONE for the defect it was opened for.** A WARP node works over SOCKS and dies the moment
TUN is switched on; that is fixed, measured, and guarded by two tests. Two further freezes the
maintainer reported in the same message are **not** addressed here and are listed in §7.

The maintainer's report, verbatim:

```
подключаемся к варпу - работает по сокс; включаем тун - не работает
пакеты в тун видны, но браузер ругается на днс
```

## 1. What was done

1. **Root cause found and measured, not inferred** (`ADR-0120`). The WARP sidecar speaks
   WireGuard/MASQUE over an ordinary UDP socket. On macOS nothing binds that socket to the physical
   interface: `sockopt.interface` is applied through `syscall.BindToDevice` in
   `transport/internet/sockopt_linux.go` — **Linux only** — and the generated sidecar config sets no
   `sockopt` at all. With `auto_route: true` the default route is the TUN, so the transport enters the
   TUN; `process_path: [sing-box, usque, xray, nekotui] → direct` matches it and re-originates the
   flow, and **a re-originated WireGuard/MASQUE session does not survive the round trip**.
2. **A controlled A/B/C experiment settled it** (`scripts/diag-tun-warp-capture.sh`, §2 below). With
   the endpoint captured: plain traffic and SOCKS 2080 both time out, while the TUN log shows the
   packet correctly matched and correctly sent `direct`. With the endpoint in `route_exclude_address`:
   both pass and `captures = 0`.
3. **The fix: every tunnel endpoint of the plan goes into the TUN's `route_exclude_address`**
   (`ADR-0120`). `ServerSpec::warp_tunnel()` is a new accessor that answers only for `Wgx`/`Mu`;
   `CompileInput::tun_route_exclude_endpoints` carries the list; `tun_route_exclusions` appends
   `IP/32` or `IP/128` after the fixed 27 LAN/reserved prefixes, sorted and deduplicated.
4. **The endpoint cannot be read off the plan's spec**, because `ADR-0117` has already replaced it
   with the bridged loopback SOCKS dial by then. `AppService::load_runtime_specs` now reads it off the
   **stored** spec before the bridge and returns it beside the specs (`LoadedRuntimeSpecs`).
5. **A host-name endpoint is refused rather than ignored.** `route_exclude_address` needs a static
   prefix; leaving a host-name transport inside the TUN is precisely the failure the list exists to
   prevent. `ADR-0102` already fixes an endpoint as `IP:port`.
6. **A correction to the neighbouring test's doc comment.** It claimed the sidecar's packets would be
   "captured again" and the emergency channel would become a loop. Measurement showed **one capture is
   enough** — the rule is satisfied while the tunnel is dead. The comment now says so.

## 2. The measurement that decided it

`scripts/diag-tun-warp-capture.sh` — written at the maintainer's request so the experiments can run
outside the agent's sandbox (which has no `sudo`, and a TUN needs it). It discovers the live runtime
directory, reads the live Primary and sidecar configs (endpoint read dynamically), runs three arms,
and cleans up after itself.

| Arm | Setup | Result |
|---|---|---|
| A | no TUN (baseline) | the tunnel works |
| B | TUN up, endpoint **not** excluded | **FAIL** — `curl: (28)` on both plain and SOCKS 2080; TUN: `captures = 1`, `xray matches = 2`, `direct = 1` |
| C | TUN up, endpoint in `route_exclude_address` | **PASS** — `ip=104.28.198.244` on both; TUN: `captures = 0`, `matches = 0`, `direct = 0`; route to the endpoint is `en0` |

Cleanup verified: `utun4 present = 0`, default route restored to `192.168.3.1 en0`.

Arm B is the important one: **the `process_path → direct` rule is satisfied and the tunnel is still
dead**, which is why the fix is a route exclusion rather than a rule change.

Independent arithmetic check: Python `ipaddress` reproduced the live route table (116 predicted vs 117
observed, the extra being the interface route) and showed `162.159.192.7` covered by `160.0.0.0/5`,
matching `route -n get` exactly.

## 3. Changed / new files

| Path | What and why |
|---|---|
| `crates/neko-domain/src/server.rs` | `ServerSpec::warp_tunnel() -> Option<&Endpoint>` — deliberately **not** `endpoint()`, which every node answers; test `only_a_warp_node_reports_a_tunnel_of_its_own` proves a `Socks` node with the *same* address answers `None`. |
| `crates/neko-runtime/src/singbox/compiler.rs` | `CompileInput::tun_route_exclude_endpoints`; `tun_config` takes `&TunExclusions { interfaces, endpoints }` (one argument instead of two, which also drops it from 8 parameters to 7 without an `allow`); `tun_route_exclusions()` appends sorted `/32`/`/128` prefixes after the fixed 27, refusing a host name; test `the_tun_keeps_the_plans_tunnel_endpoints_out_of_its_route`; the `process_path` test's doc comment corrected. |
| `crates/neko-runtime/src/coordinator.rs` | `Command::Apply`, `RuntimeHandle::apply`, the inner `apply` and the `CompileInput` construction carry the list through. |
| `crates/neko-control/src/app.rs` | `LoadedRuntimeSpecs { specs, tun_route_exclude_endpoints }`; `load_runtime_specs` reads each endpoint off the stored spec **before** the bridge; `apply_runtime` passes it to `RuntimeHandle::apply`. |
| `scripts/diag-tun-warp-capture.sh` | The self-cleaning A/B/C experiment (new). |
| `docs/adr/ADR-0120-the-tun-keeps-the-tunnel-endpoint-out-of-its-route.md` | The decision, the measurement, and the one observation it does **not** explain. |
| `docs/working/nekotui-rs-iteration-40-working.md` | The chain, the root cause, the coordinates, the gates. |
| `CHANGELOG.md` | The iteration-40 entry. |

## 4. Important architectural decisions

* **"The address a node is about" and "the far side of a tunnel this process carries" are two
  different questions.** `endpoint()` answers the first for every node; excluding an ordinary node's
  remote server from the TUN route would silently un-capture exactly the traffic the user turned the
  TUN on for. `warp_tunnel()` answers the second, for `Wgx`/`Mu` only.
* **The exclusion is a route, not a rule.** The measured arm B shows the existing `process_path →
  direct` rule doing its job and the tunnel still dying, so the only fix that does not depend on the
  re-origination being transparent is to keep the transport out of the TUN entirely.
* **The endpoint is collected by the caller, before the bridge** (`ADR-0117`), and returned beside
  the specs rather than smuggled through a field, so the compiler's input stays a pure function of
  what the caller passes.
* **Deduplication belongs to the compiler**, which sorts anyway. A second, weaker copy of that
  guarantee at the caller would be redundant; the caller's list may repeat.

## 5. Checks

Commands run from the repository root, after `export PATH="/opt/homebrew/bin:$PATH"`.

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | **passed** |
| `cargo check --workspace --all-targets --locked` | **passed**, no warnings |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, no warnings |
| `cargo check -p neko-control --no-default-features --all-targets --locked` | **passed** — exercises the `cfg(not(feature = "warp"))` arm of `load_runtime_specs` |
| `cargo test --workspace --locked --no-fail-fast` | **A/B, warm both sides: HEAD 1130/4/2 → with the change 1132/4/2.** Delta **+2 passed / +0 failed / +0 ignored** — the two new tests. The four failures are identical on both sides and environmental (the sandbox refuses `/bin/ps`): 2 × `neko-platform::identity`, 2 × `neko-runtime::warp::engine`. |
| `cargo clippy --workspace --all-targets --all-features --locked` | **395 warning lines at HEAD and 395 with the change, and the sorted message sets are byte-identical.** Counts alone are not evidence here (a cold run and a warm run differ); the comparison is set-vs-set. Three warnings this change introduced were fixed rather than tolerated: a `doc_markdown`, a `collapsible_if`, and the 8th argument of `tun_config`. |
| `python3 scripts/verify-static.py` | **186 passed / 0 failed / 1 warned** — the warning is the known build-cache note. |
| mutation probe | Substituting `&[]` for the endpoint list **fails** `the_tun_keeps_the_plans_tunnel_endpoints_out_of_its_route`, so the guard is not vacuous. |

A note on the baseline: the `1140/6/2` recorded in the iteration-36 notes is **stale**. The measured
baseline at this `HEAD` is `1130/4/2`, which is why this report states the A/B pair rather than a
remembered total.

## 6. Exact commands to build / run / verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test  --workspace --locked --no-fail-fast
python3 scripts/verify-static.py
```

The live experiment needs real privileges and a live WARP node as Primary:

```sh
bash scripts/diag-tun-warp-capture.sh
```

It needs `sudo` for the two TUN processes only, and removes the TUNs and the host route it added.

## 7. Known limitations / next iteration

* **The two freezes reported in the same message are not addressed here.** They are the next work
  item and are investigated after this change lands:
  1. The **first** connect after a restart (or after another process has held the same port, e.g. a
     sing-box Primary on 2080) hangs the interface hard for ~5 seconds, then unfreezes with no
     internet even over SOCKS; switching to another WARP config — also as Primary — then works,
     including TUN.
  2. Switching/enabling a `WGx` node hangs, responds slowly, and blocks the whole interface from
     refreshing, while other groups (plain sing-box) are unaffected.
* **The AUX-WARP-alongside-TUN observation is recorded but not explained.** The maintainer saw an AUX
  WARP sidecar (SOCKS 2081) keep working while the TUN was up. Its transport is captured by the same
  rule as arm B, so by the mechanism above it should have failed too. It was not reproduced in the
  script (the script drives the live Primary as the exit so that two WireGuard clients do not fight
  over the key), so `ADR-0120` states it as an open question. The fix does not depend on the answer:
  the exclusion covers **every** WARP node in the plan, whatever its role.
* `just run-package` against a copy of the production DB is still not run (carried over from
  iteration 39).
* The iteration-39 report and its delivery archive remain outstanding (carried over).
