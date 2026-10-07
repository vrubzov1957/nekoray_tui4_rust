# WARP — W-0 spike findings

**Status: partial.** Three of the four questions in handbook §5 (W-0) are answered — two of them from
the **pinned upstream source** rather than from a report, and one by live measurement. The fourth,
"does a registered device actually report `warp=on`", was **not** run, and this file says so rather than
inferring it.

**Pinned artefact.** `usque` **v4.2.1** (`api.github.com/repos/Diniboy1123/usque/releases/latest`,
2026-10-05). Source read at tag `v4.2.1`. Everything quoted below is from that tree or from a live
probe, not from the research document or from memory — handbook rule §22.26 and §11.4 step 2
("значения заголовков и пути брать из исходника pinned-usque, не из памяти").

---

## 1. The registration protocol (answered — read from source)

`api/cloudflare.go`, `cmd/register.go`, `internal/consts.go`.

### 1.1 Which hosts, and how many

```go
const (
    ApiUrl     = "https://api.cloudflareclient.com"
    ApiVersion = "v0a4471"
)
```

**One host, not two.** `usque` v4.2.1 knows `api.cloudflareclient.com` and nothing else;
`api.devices.cloudflare.com` appears nowhere in the tree.

This **diverges from handbook §2.2 W5**, which specifies a failover order of
`api.devices.cloudflare.com` first, then `api.cloudflareclient.com`. Both are measured reachable
(§3 below), so the handbook's failover is not wrong about the network — but it is not what the pinned
client does, and W-1's `warp::register` is a **re-implementation** (handbook rule §22.21), not a
wrapper. The question "which host is primary" is therefore a design decision for W-1, not an
observation, and it needs an ADR line rather than a silent pick.

Recommendation to carry into W-1: keep **both** hosts in the failover chain, ordered by measurement
from the target network, and record the chosen order in ADR-0078. The reason to keep the host usque
does not use at all is §3 below: from this network both answer identically, so the ordering is not
yet determined by evidence.

### 1.2 Step 1 — `POST /v0a4471/reg`

`api.Register(model, locale, jwt, acceptTos)`:

| Element | Value | Source |
|---|---|---|
| URL | `https://api.cloudflareclient.com/v0a4471/reg` | `ApiUrl + "/" + ApiVersion + "/reg"` |
| Method | `POST` | idem |
| `User-Agent` | `WARP for Android` | `internal.Headers` |
| `CF-Client-Version` | `a-6.35-4471` | `internal.Headers` |
| `Content-Type` | `application/json; charset=UTF-8` | `internal.Headers` |
| `Connection` | `Keep-Alive` | `internal.Headers` |
| `key` | base64 **X25519 public key** | `internal.GenerateRandomWgPubkey()` |
| `key_type` | `curve25519` | `internal.KeyTypeWg` |
| `tunnel_type` | `wireguard` | `internal.TunTypeWg` |
| `install_id` | `""` | literal |
| `fcm_token` | `""` | literal |
| `os_version` | `""` | literal |
| `model` | `PC` by default (`--model`) | `internal.DefaultModel` |
| `serial_number` | random Android-style serial | `internal.GenerateRandomAndroidSerial()` (tag `serial_number`, see §7.1) |
| `locale` | `en_US` default | `internal.DefaultLocale` |
| `tos` | Cloudflare timestamp string | `internal.TimeAsCfString(time.Now())` |

The handbook's §11.4 header values and `key_type`/`tunnel_type` are **confirmed correct**. The
handbook does not mention `model`, `serial`, `locale` or `install_id`/`fcm_token`, all of which the
request carries.

### 1.3 Is a valid X25519 key needed in the first `POST`? — **Yes**

`internal.GenerateRandomWgPubkey()` is called **before** the request is built, and its result is the
`key` field. There is no branch that omits it. A registration without a well-formed Curve25519 public
key is therefore not a thing this client can express, and W-1 must generate one
(`x25519-dalek`, per handbook X5) before step 1 — which is exactly why that dependency exists.

Note for W-1: the key is a *masking* key. The account is switched to MASQUE immediately afterwards
(§1.4), so the WireGuard key is never used to carry traffic. It is not a secret worth storing.

### 1.4 Step 2 — `PATCH /v0a4471/reg/<id>`

`api.EnrollKey(deviceId, deviceToken, pubKey, deviceName)`:

| Element | Value |
|---|---|
| URL | `https://api.cloudflareclient.com/v0a4471/reg/{deviceId}` |
| Method | `PATCH` |
| `Authorization` | `Bearer {deviceToken}` |
| `key` | base64 **ECDSA P-256 public key** from `internal.GenerateEcKeyPair()` |
| `key_type` | `secp256r1` |
| `tunnel_type` | `masque` |
| `name` | only when `--name` given |

Confirmed exactly as handbook §11.4 step 3 states.

### 1.5 TOS

`acceptTos` gates an interactive `(y/n)` prompt in `cmd/register.go`; the acceptance time is what goes
into the `tos` field of step 1. Handbook §11.4 п.6 (explicit `--accept-tos`, no step 1 without it) is
therefore implementable as written, and `warp_state.tos_accepted_at` has a real upstream counterpart.

---

## 2. `config.json` layout — answered, and **the handbook's struct is wrong**

`config/config.go`:

```go
type Config struct {
    PrivateKey     string `json:"private_key"`      // base64 ECDSA private key
    EndpointV4     string `json:"endpoint_v4"`      // IPv4 address of the endpoint
    EndpointV6     string `json:"endpoint_v6"`      // IPv6 address of the endpoint
    EndpointH2V4   string `json:"endpoint_h2_v4"`   // IPv4 used in HTTP/2 mode
    EndpointH2V6   string `json:"endpoint_h2_v6"`   // IPv6 used in HTTP/2 mode
    EndpointPubKey string `json:"endpoint_pub_key"` // PEM ECDSA public key
    ID             string `json:"id"`               // device unique identifier
    AccessToken    string `json:"access_token"`     // auth token
    IPv4           string `json:"ipv4"`             // assigned IPv4
    IPv6           string `json:"ipv6"`             // assigned IPv6
}
```

Two differences from handbook §6.2's `WarpAccount`, both of which would have caused a bug:

1. **`license` does not exist.** The handbook's struct has `license: SecretString`. `usque` has no
   such field; a WARP+ key arrives out of band as the `--jwt` argument to `register` and is **not
   written to `config.json` at all**. So a `WarpAccount` carrying a persisted `license` would either
   be always empty or would invent a storage location for a secret upstream does not persist.
   Handbook §3.3 already says WARP+ keys are not shown in the UI; W-1 should **drop the field**.
2. **The four endpoint fields are missing from the handbook's struct.** Without `endpoint_v4` /
   `endpoint_v6` / `endpoint_h2_v4` / `endpoint_h2_v6` there is nothing to put in the rendered
   `config.json`, and `config/endpoints.go` (`SelectEndpointFromConfig`) reads all four — falling back
   to `DefaultEndpointH2V4 = 162.159.198.2` only when `endpoint_h2_v4` is empty.

**Consequence for W-1:** `WarpAccount` must carry the ten fields above. `private_key` and
`access_token` are the secrets (handbook §22.11); everything else is not.

## 3. Host reachability — measured, from this machine, 2026-10-05

Not a full registration: an empty-body `POST` to each host's `/v0a4471/reg`, which is enough to
separate "unreachable" from "reachable and validating".

```
POST https://api.cloudflareclient.com/v0a4471/reg  -> 400
  {"success":false,"result":null,"errors":["Invalid registration request"],"messages":[]}
POST https://api.devices.cloudflare.com/v0a4471/reg -> 400
  {"success":false,"result":null,"errors":["Invalid registration request"],"messages":[]}
```

**Both hosts are reachable and both return a structured Cloudflare API error**, not a block page and
not a timeout. The registration service is reachable from this network.

What this does **not** say: whether a *well-formed* registration succeeds, and whether the resulting
tunnel reaches Cloudflare's edge. Reachability of the API and usability of the tunnel are different
questions, and only the first is answered.

The handbook's §1.4 claim that the two hosts differ (one answers, one does not) is **not reproduced
here** — from this network they are indistinguishable. That claim was sourced to a third party
(LxBox v2.23.0) and remains a claim, not a measurement.

## 4. `usque socks` command line — answered, and it **matches** the handbook

§6.2 left the config flag "не проверено" — it is now verified.

`-c/--config` is a **persistent flag on the root command** (`cmd/root.go`), so it is accepted after
the subcommand:

```go
rootCmd.PersistentFlags().StringP("config", "c", "config.json", "config file (default is config.json)")
```

`socks` flags (`cmd/socks.go`): `-b/--bind` (default `0.0.0.0`), `-p/--port` (default `1080`),
`-u/--username`, `-w/--password`, `-P/--connect-port` (default 443), `--http2`, `--ipv6`,
`--sni-address`, `--insecure`, `--mtu`, `--dns`, `--local-dns`, `--system-dns`, `--reconnect-delay`,
`--always-reconnect`, `--on-connect`, `--on-disconnect`.

So handbook §6.2's proposed invocation is correct:

```
usque socks -b 127.0.0.1 -p <port> -c <config_path> [--http2]
```

Note `-w` is the **password** flag in this release, not anything WARP-specific; and there is **no
`-s`/`--on-connect`-style short flag for SNI** as the research listed. W-2's golden test against the
pinned binary should assert exactly the argv above.

`--http2` selects the TCP/HTTP-2 transport, otherwise HTTP/3 (`SelectEndpointFromConfig`), which is
the `h3`/`h2` split handbook W6 describes. **Both transports use the same SNI**
(`ConnectSNI = "consumer-masque.cloudflareclient.com"`), so the "variants" table W-2 will build is
`{h3, h2} × {endpoint_v4, endpoint_h2_v4}` — not a table of distinct hostnames.

## 5. NOT verified

**`usque register` end-to-end, and `warp=on` from a real tunnel.** Not run.

Reason: it creates a real Cloudflare WARP device on a third party's service. That is an external,
account-creating side effect that this iteration's authorisation does not cover, and it is not
reversible in the way a local test is. Handbook §5 (W-0) instructs the spike, so the gap is real and
is recorded here rather than papered over (§22.26).

Consequences for what comes next:

* The `VARIANTS` table (handbook W6, §7.2) is specified as containing "только варианты, давшие
  `warp=on` хотя бы раз". **It has no entries yet.** W-2 must not invent variants; it either runs this
  spike first or ships an empty table with `warp up` reporting `WarpUnreachable` honestly.
* `fixtures/warp/usque-config.golden.json` (the golden fixture for `spec::render`) **does not exist**.
  §2 above fixes its *structure* from source; the values cannot be known without a registration.
  `spec::render`'s golden test in W-2 must therefore either wait for a fixture or be written against
  a hand-built placeholder with the provenance stated in the test's doc comment.
* Whether `POST /reg` succeeds from a **blocked** network (the case the whole emergency channel exists
  for) is untested, and is the one number that decides whether `--via` through a zapret exit is
  mandatory rather than optional.

To close this: run `usque register --accept-tos` on the maintainer's machine in the target network,
then `usque socks -b 127.0.0.1 -p <p> -c config.json` and
`curl --proxy socks5h://127.0.0.1:<p> https://www.cloudflare.com/cdn-cgi/trace`, expecting `warp=on`.
Record the result here.

## 6. Summary for W-1

Rows corrected by W-1 are marked; §7 says what the correction was.

| Question | Answer | Basis |
| --- | --- | --- |
| API hosts | `api.devices.cloudflare.com` → `api.cloudflareclient.com`; both reachable from this machine | source + live |
| Headers | `WARP for Android`, `a-6.35-4471`, JSON, keep-alive | source |
| Step 1 body | `key` (32 random bytes, base64), `curve25519`/`wireguard`, `model`/`serial_number`/`locale`/`tos` | source |
| Real X25519 key needed in step 1 | **no** — a base64 random 32 bytes is what is sent (§7.4) | source |
| Step 2 | `PATCH /reg/<id>`, Bearer token, `secp256r1`/`masque`, PKIX public key | source |
| `config.json` fields | 10, **no `license`**, four endpoint fields, two of them client constants (§7.2) | source |
| Account private key encoding | SEC1 **with** the `[0] parameters` element; `p256`'s own SEC1 encoder is rejected by Go (§7.4) | source + measured |
| `socks` argv | `socks -b … -p … -c … [--http2]`; `-c` is a root persistent flag | source |
| Transports | h3 default, `--http2` for TCP; same SNI for both | source |
| Version query | `usque version`, not `usque --version` (§7.3) | measured |
| Registration succeeds | **not verified** | — |
| `warp=on` reachable | **not verified** | — |

---

## 7. Corrections found by implementing W-1 (iteration 23)

Everything above was written from a read of the source. Re-reading it while writing code against it
found three places where the note — and in two cases the handbook — was wrong. All three are corrected
here because this file is what W-2 will be written against, and a wrong fact in a reference document
is worse than a missing one.

**7.1 The step-1 field is `serial_number`, not `serial`.** `models.Registration` declares
`Serial string \`json:"serial_number"\``. §1.2 of this file lists the field as `serial`, which is the
Go field name rather than the wire name. The API reads the tag, so a body carrying `serial` registers
a device with no serial number and nothing says so.

**7.2 `endpoint_h2_v4` is a client constant, not an API answer.** `cmd/register.go` writes
`config.DefaultEndpointH2V4` (`"162.159.198.2"`, `config/endpoints.go`) and `DefaultEndpointH2V6`
(`""`) into the file; the response's peer carries only `v4`, `v6`, `host` and `ports`. §2 of this file
lists the four endpoint fields but does not say where two of them come from, and `config.SelectEndpointFromConfig`
falls back to the same constant when `endpoint_h2_v4` is empty.

**7.3 `usque version`, not `usque --version`.** Measured on the pinned `darwin/arm64` binary:
`usque --version` prints `Error: unknown flag: --version` and exits 1; `usque version` prints
`usque version: v4.2.1`. §4 of this file documents the command line of `socks` and says nothing about
how to ask the binary its version. `ADR-0078` records it so it is not re-learned by running the wrong
flag.

**7.4 The masking "WireGuard" key is 32 random bytes, and Go rejects `p256`'s SEC1.** Two findings
that change the implementation rather than a description of it:

* `internal.GenerateRandomWgPubkey` is `base64(rand(32))` with no Curve25519 arithmetic, and
  `curve25519` appears exactly once in the whole tree — as the string constant `KeyTypeWg`. Handbook
  X5 requires `x25519-dalek` for this field; the field does not need it, and generating a real public
  key would send something *different* from what every working client sends. Not added; see
  `ADR-0078` decision 3.
* The account file's `private_key` must be **SEC1** DER, and Go's `x509.ParseECPrivateKey` — the call
  `usque` makes on this file — **rejects** what `p256::SecretKey::to_sec1_der()` produces, with
  `x509: unknown elliptic curve`, because that encoder omits the `[0] parameters` element naming the
  curve. Measured by running Go 1.27 against the crate's own output. `neko-runtime::warp::register`
  therefore writes the SEC1 structure itself and pins it byte-for-byte against a vector produced by
  `x509.MarshalECPrivateKey`.

**7.5 `cf_timestamp` is written in UTC, and that is unverified.** `internal.TimeAsCfString` renders
the local offset; this product renders `+00:00`, because the dependency set X5 permits has no source
of a local UTC offset. RFC 3339 with an explicit offset is the same instant, and **whether the
registration API is equally happy has not been measured** — the live registration W-0 could not run is
the only thing that would settle it. If step 1 ever comes back rejecting a well-formed body, this is
the first line to look at.

**Where these landed in the code**, so a reader of §7 can check the claim rather than take it:
7.1 and 7.2 in `neko-runtime::warp::register` (`RegistrationRequest`, `build_account`) and
`neko-runtime::warp::account` (`DEFAULT_ENDPOINT_H2_V4`/`_V6`); 7.3 in `tools/xtask`
(`version_flag("usque")`); 7.4 in `RegistrationKeys::{generate, public_pkix, private_sec1}` and
`sec1_der_p256`, each pinned by a test; 7.5 in `cf_timestamp`.

---

## 8. What implementing W-2 showed (iteration 24)

W-2 wrote `spec::render`, and the whole point of a renderer is that something else reads what it
produces. So the rendered file was handed to the pinned `usque` v4.2.1 binary and the binary was
listened to. Every claim below is an observation of that run, not a reading of the source. The account
used was built by hand for the test — a locally generated secp256r1 key, a token nobody has seen, an
address from the fixtures — so **nothing here is evidence about a tunnel**: no registration was made
and no packet went anywhere. What is established is what the engine does with *our document*.

### 8.1 The ten-field document is accepted, and our extra key is ignored

```text
$ usque socks -b 127.0.0.1 -p 19999 -c <rendered config.json>
2026/10/05 ... Hint: l4-socks is faster for TCP-only SOCKS use cases.
2026/10/05 ... SOCKS proxy listening on 127.0.0.1:19999
2026/10/05 ... Tunnel idle. Waiting for outbound activity before reconnecting...
$ lsof -nP -iTCP:19999 -sTCP:LISTEN
usque ... TCP 127.0.0.1:19999 (LISTEN)
```

Gate H2 / G-2 in iteration 24's working notes is settled: the file this product writes is the file the
pinned engine reads. Two details worth keeping:

* the eleventh key, our `created_at_ms`, is **not** rejected — the engine parses the document it is
  given and ignores what it does not know. That is measured here rather than assumed, because the
  alternative (strict decoding) would have shown up as an exit before the listener appeared;
* the key had to be a *real* secp256r1 SEC1. With a truncated one the engine stops at
  `failed to parse EC private key: asn1: syntax error: data truncated`, which confirms iteration 23's
  SEC1 finding from the other end: this is the exact `x509.ParseECPrivateKey` call that rejects
  `p256`'s own encoder.

### 8.2 Both tunnel addresses are parsed before the listener, and one empty value is a dead start

`config.Config`'s `ipv4` and `ipv6` are not carried around for later use — they are parsed at start.
Measured, on the pinned darwin/arm64 binary, six runs:

| `ipv4` | `ipv6` | argv beyond `-b/-p/-c` | what happened |
|---|---|---|---|
| address | address | — | **started**, bound the port |
| address | `""` | — | exit: `Failed to parse IPv6 address: ParseAddr("")` |
| address | `""` | `-S` | **started**, bound the port |
| `""` | address | — | exit: `Failed to parse IPv4 address: ParseAddr("")` |
| `""` | `""` | `-F -S` | **started**, bound the port |
| `""` | `""` | — | exit: `Failed to parse IPv4 address: ParseAddr("")` |

`-F/--no-tunnel-ipv4` and `-S/--no-tunnel-ipv6` are the engine's own switches for exactly this, and
`-S` **was not in §4's flag list** — that list is a paraphrase of `cmd/socks.go`, and the help output
below is what a launch contract should be written against:

```text
$ usque socks --help
      --http2                        Use HTTP/2 over TCP+TLS instead of HTTP/3 over QUIC.
  -6, --ipv6                         Use IPv6 for MASQUE connection.
  -F, --no-tunnel-ipv4               Disable IPv4 inside the MASQUE tunnel.
  -S, --no-tunnel-ipv6               Disable IPv6 inside the MASQUE tunnel.
  -s, --sni-address string           SNI address to use for MASQUE connection
```

(`-s/--sni-address` is the flag §4 said did not exist; `ADR-0079` records that correction.)

**The consequence for `spec::render`.** An account whose registration answered with an empty family
would, under the handbook's argv formula alone, produce a process that exits with a message about an
address three layers away from the reason — the exact failure `render` exists to prevent at the
endpoint checks. So `render` now emits `-F` for a missing IPv4 and `-S` for a missing IPv6, in that
order, before `--http2`; a family is **disabled, never invented**, and the config still carries the
account exactly as it is (asserted). An account with neither family is refused with
`WarpNotRegistered`, because `-F -S` starts a listener over a connection that cannot be made and
would report `Ready`. Handbook §6.2's base formula is unchanged for an account that carries both
families; `ADR-0079` carries the amendment.

### 8.3 Still not verified, after W-2

* **A live registration and `warp=on`** — unchanged from §5, and unchanged in consequence: `VARIANTS`
  is empty and `fixtures/warp/usque-config.golden.json` does not exist, so `spec::render`'s goldens
  are the inline accounts in the test module with their provenance stated, not a fixture file.
* **Whether Cloudflare ever answers with an empty `ipv6`.** The step-1 mock in `register.rs` does
  (`"v6":""`); the step-2 response carries an address. Whether the real PATCH can return an empty one
  is a question only a live registration answers — which is why §8.2's handling is "disable the
  family" and not "refuse".
* **Whether the engine accepts the config *and* completes a handshake.** It did not get that far:
  the run above was stopped while idle, and without a real token the first outbound would have failed
  anyway. This file is where that result goes when someone runs it.
---

## 9. Iteration 27 — the live measurement (§8.3's first bullet, and the result)

**Status: run, and the answer is negative for this network.** The step §8.3 named as not verified was
run on 2026-10-06 from the maintainer's machine (RU), with the pinned `usque` v4.2.1 and this
product's own `warp::register`. The executable form is `just warp-live`
(`crates/neko-runtime/tests/warp_live.rs`), reproduced here as prose so the result outlives the
command.

### 9.1 Registration succeeds through `api.devices.cloudflare.com`, and fails through usque's host

| Host | Result |
|---|---|
| `api.devices.cloudflare.com` | **reachable**; `POST /v0a4471/reg` answers (a garbage key returns `errors[0].code = 1051 Invalid public key`, i.e. the endpoint is live) |
| `api.cloudflareclient.com` | **blocked**: `usque register` dies with `net/http: TLS handshake timeout`; `curl` reports `code=000` after 12 s |

This is the measured justification for W-1's re-implementation (rule §22.21): `usque`'s own
`register` knows only the blocked host, so a product that wrapped it could not register here at all.
Our `register` answered with a device (`ipv4=172.16.0.2`, a `2606:4700:110:…` IPv6, and
`endpoint_v4`), and `account.json` was written 0600.

### 9.2 The sidecar starts, and the MASQUE endpoint answers — then the network drops it

After the argv defect of §9.5 was fixed, the sidecar binds its SOCKS port on both transports:

* **`h3` (QUIC, the engine's default):** `Establishing MASQUE connection to 162.159.198.2:443`, then no
  progress; `warp=on` never arrives.
* **`h2` (`--http2`):** `Establishing MASQUE connection…`, **`Connected to MASQUE server`**, then
  `Tunnel connection lost: … read tcp …->162.159.198.2:443: read: operation timed out`. The CONNECT is
  accepted and the stream then stalls.

A sweep of the upstream connect ports (`-P 2408/500/1701/4500/8443` × h3/h2) produced `warp=on`
**nowhere**. `h2` reports `Connected` on every port (that is the local HTTP/2 CONNECT, not a sign of
data), and `h3` never connects at all.

### 9.3 The conclusion, and what it does and does not mean

* **It is a block, not a bad account.** The server accepted the CONNECT; a wrong key or token is
  refused at the handshake, not stalled after it. The fault is between this machine and the WARP
  endpoint.
* **No variant reported `warp=on`, so no variant is marked *known good*.** `warp_state.last_ok_variant`
  is written only by a probe that saw `warp=on`, and none did. That is where W-0's original rule now
  lives (see §9.4).
* **This says nothing about whether WARP works elsewhere.** Reachability is a property of the network,
  exactly as W-0 said; the product's job is to report it honestly, and it does — the failure is a
  two-row table naming each transport's verdict, not a silent no-op.

### 9.4 `ADR-0083` — the rule moved to where it works

W-0's rule ("`VARIANTS` holds only variants that reported `warp=on`") left the table **empty**, which
disabled WARP on *every* machine until the person who pinned it happened to sit on a cooperating
network. That rule was protecting against an engine that binds a port and carries nothing while the
header says `Up` — and that is already forbidden by rule §22.18, enforced by the probe in the actor,
independently of the table. So `ADR-0083` lists the two transports the engine documents (`h3`, `h2`)
and keeps the measurement rule where it can be enforced: `last_ok_variant` is written only from a
`warp=on`.

### 9.5 A tenth finding: the sidecar's argv was wrong, and the fake-engine test could not see it

`spec::render` builds `argv = ["socks", "-b", …]`, where `argv[0]` is the engine's **subcommand** and
the caller already chose the binary. `RunningWarp::start` passed `&launch.argv[1..]`, dropping
`"socks"`, so every real start ran `usque -b 127.0.0.1 …` at the root command and died with
`Error: unknown shorthand flag: 'b' in -b`. W-2's "a fake engine reaches `Ready`" test passed because
its shell stub printed a banner and listened regardless of its arguments — the stub could not fail the
way the real binary does. The fix is `&launch.argv`, and `WarpLaunch::argv`'s doc now names `argv[0]`
as the subcommand. Recorded because the class of defect is general: a fake that ignores its input
proves nothing about a real binary that parses it.

### 9.6 The sidecar measurement, by hand — what is ours and what is the network's

`just warp-live` reports verdicts; this is the same run with the process inspected, so the "the
network blocks it" claim rests on the stage it stops at rather than on a timeout alone.

```
$ usque socks -b 127.0.0.1 -p 21999 -c config.json --http2        # the argv we render
MSK HTTP/2 mode enabled.
MSK Using HTTP/2 endpoint 162.159.198.2:443      <- read from the ACCOUNT (endpoint_h2_v4)
MSK SOCKS proxy listening on 127.0.0.1:21999
MSK Detected outbound activity (64 bytes). Reconnecting...
MSK Establishing MASQUE connection to 162.159.198.2:443
MSK Connected to MASQUE server
                                                   <- nothing further, ever
```

* **The port is bound** — `lsof` showed `usque … TCP 127.0.0.1:21999 (LISTEN)`. The launch contract,
  the config file and the `0600` runtime directory all hold.
* **The transport→account-field mapping is right**: `h2` dialled `endpoint_h2_v4`, which is what
  `WarpTransport::endpoint_field()` says it should, so `ADR-0079`'s "a variant is a transport" model
  is doing real work rather than describing a rename.
* **The baseline is `warp=off`.** `curl https://www.cloudflare.com/cdn-cgi/trace` directly returns
  `warp=off`; through the sidecar the same request produces no body at all. So the block is on the
  MASQUE data plane between this network and the endpoint, not on Cloudflare's side and not in the
  wiring. A handshake that completes and then stalls is a firewall dropping the stream; a bad key or
  token is refused at the handshake.
* **Both transports behave the same**, which is the observation that makes it a network property
  rather than a QUIC-specific one: `h3` never completes the handshake at all, `h2` completes it and
  then carries nothing.

### 9.7 The live test was measuring the wrong thing — twice

Two defects in `crates/neko-runtime/tests/warp_live.rs` meant a **green run proved nothing**, which is
the same lesson as §9.5 arriving from the other direction.

* **A relative `NEKOTUI_USQUE` did not resolve.** `cargo test` runs an integration test with the
  *package* directory as its cwd (`crates/neko-runtime`), so the recipe's own
  `dist/darwin-arm64/bin/usque` did not exist. The path is now resolved against the workspace root,
  and a missing binary is a loud panic that names every path tried.
* **"Started" was counted by string-sniffing the error.** The counter asked whether the detail did
  *not* contain `"exited during startup"`, which is not what a missing binary produces — so **two
  spawn failures were counted as two started sidecars** and the test passed while the engine had
  never run. The outcome is now an enum (`Attempt::Started` / `Attempt::DidNotStart`), so "did not
  start" cannot be mistaken for "started and blocked".

Proof that the fixed test can still fail, run against a binary that is not there:

```
NEKOTUI_USQUE=/nonexistent/usque cargo test -p neko-runtime --test warp_live -- --ignored
-> FAILED. 0 passed; 1 failed
   panicked: no usque binary: tried /nonexistent/usque, set NEKOTUI_USQUE to an absolute path
```

### 9.8 `forget` returned the snapshot it had just invalidated

`WarpService::forget` deletes `account.json`, clears the state row, and then returns `self.reported()`.
`reported()` composes from `engine.snapshot()`, which is the value the **actor** published — and the actor
recomposes only on its health tick. So the service changed two of the snapshot's inputs and then read the
answer it had invalidated:

```
$ nekotui warp forget --yes
  phase:       Idle          <- the account file was deleted on the line above this output
  registered:  true          <- and this is what the user was shown
```

The same window affected the TUI header (it draws the same snapshot) for up to one health tick after a
`forget`, and `setup` had the mirror-image problem: it writes the file and leaves an actor sitting in
`Absent`.

The fix is a seam, not a sleep: `TunnelEngine::refresh` asks the actor to recompose and publish **now**, and
`setup`/`forget` call it before reading. The actor stays the single publisher of every fact — the rule that
makes `Up` trustworthy — and a caller that changed an input now says so instead of hoping for the next tick.

Pinned by `forget_publishes_the_deletion_before_reading_its_own_snapshot`, whose fake engine recomposes the
way the real actor does (`registered` follows the file) rather than returning a snapshot the test fixed once.
Reverting the fix makes that test fail, which is how it was checked.

---

## 10. Re-measuring the model: config **generation** is blocked, and that is a *different* problem from the tunnel

**Status: measured, and it corrects the model in §1–§9.** Triggered by the maintainer pointing at
`ImMALWARE/bash-warp-generator` (README read 2026-10-06) with the claim that *generation* is what the
network blocks, while a config obtained elsewhere does work. §1–§9 treated "registration host blocked"
and "tunnel blocked" as one fact. They are two, and they have two different remedies.

### 10.1 What the README actually says

Quoted, because the distinction is the whole point:

> Не стоит выполнять скрипты локально, так как РКН заблокировал запросы для получения конфигурации.
> Вместо этого лучше запускать их на удалённых серверах.

"РКН заблокировал запросы для получения конфигурации" — the blocked requests are *for obtaining the
configuration*. The recommended remedy is to run the generator on a **remote server** (Killercoda /
Replit / GitHub Codespaces), then import the resulting file into AmneziaWG or Clash. So the artifact is
portable and the *generation step* is the network-bound part.

Two config shapes are described: **WARP for AmneziaWG** (WireGuard + AmneziaWG obfuscation) and **WARP
MASQUE for Clash** (`warp-masque-clash.yaml`). MASQUE is the one our engine speaks.

### 10.2 The experiments

Instrument: the product's own `dist/darwin-arm64/bin/usque` v4.2.1, plus the local proxy the maintainer
named. A throwaway ~100-line HTTP-CONNECT → SOCKS5 bridge was written for one reason only: **usque
speaks HTTP CONNECT, not SOCKS**, so pointing `HTTPS_PROXY` at the SOCKS5 proxy on 2080 does nothing.
The bridge existed solely to route usque's *registration* call. It is **not product code** and is not
committed, and re-running these experiments does not need it — this product's own `warp::register`
reaches `api.devices.cloudflare.com` directly (§10.3 item 2), and the tunnel test (E6) needs nothing but
a config file on disk.

| # | Question | Method | Result |
|---|---|---|---|
| E1 | Does `usque register` have a proxy flag? | `usque register --help` | **No.** Only `-a/--accept-tos`, `--jwt`, `-l/--locale`, `-m/--model`, `-n/--name`, and global `-c/--config`. |
| E4 | What is on 2080? | `lsof`; `curl` as HTTP proxy and as SOCKS5 | **`sing-box`, SOCKS5 only** (the HTTP attempt returned nothing; SOCKS5 answered). Exit `ip=45.95.96.170`, `loc=DE`, `colo=FRA`, **`warp=off`** — an unblocked exit that is *not* itself WARP. |
| E2 | Is the registration host really blocked, and does the proxy unblock it? | `curl https://api.cloudflareclient.com/` direct vs `--socks5-hostname 127.0.0.1:2080` | **direct `code=000`** (TLS handshake timeout) → **via proxy `code=404`** (server answers; `/` simply does not exist). |
| E5 | Can a config be **obtained** through an unblocked path? | `HTTPS_PROXY`/`HTTP_PROXY` → bridge → SOCKS 2080, then `usque register -a -c proxy-cfg.json` | **exit 0**, "Successful registration. Saving config…". 10 fields: `ipv4=172.16.0.2`, `ipv6=2606:4700:110:…`, `endpoint_v4=162.159.198.2`, `endpoint_h2_v4=162.159.198.2`, `access_token` (36 chars), `private_key` (164 chars). No `device_id`/`license` keys — usque does not write them. |
| E6-A | Does the **proxy-obtained** config tunnel from this machine? | `usque socks --http2`, probe `cdn-cgi/trace` through the sidecar | **No.** Log: `Establishing MASQUE connection to 162.159.198.2:443` → `Connected to MASQUE server` → nothing further; probe returned nothing in 14 s. |
| E6-B | Can the MASQUE session itself be routed through the unblocked exit? | same, plus `HTTPS_PROXY`=bridge | **No, and worse.** It never reaches `Connected`: `Establishing…` → `Tunnel idle. Waiting for outbound activity before reconnecting…` → `Establishing…` again. usque's MASQUE session does not ride the env proxy. |
| E3 | Is the endpoint reachable at all? | `nc -z -G 8 162.159.198.2 443` | **TCP handshake succeeds.** The block is after it, in the data plane. |

**E7, E8 and E9 were run and are reported here as inconclusive, because that is what they are.** They are
recorded so the next iteration does not mistake silence for evidence:

* **E7** — a plain HTTPS `GET` to the MASQUE endpoint, direct and via SOCKS, gave `code=000` both times.
  MASQUE is not a plain HTTPS server, so a non-answer is the expected result for a valid probe. Inconclusive.
* **E8** — 40 s run counting `Connected`/`Establishing` log lines: both counters were **0**, because the
  counters were read *before* the probe that triggers outbound activity (the sidecar is lazy by design:
  "Tunnel idle. Waiting for outbound activity"). The measurement order was wrong. Inconclusive.
* **E9** — UDP probes to WireGuard endpoints (`162.159.192.1`, `162.159.193.1`, `188.114.96.1`,
  `188.114.97.1` on 2408/500/1701/4500) were all silent. A WireGuard endpoint **does not reply to an
  invalid handshake initiation**, so silence proves nothing. Inconclusive; a real WireGuard client is
  required to answer it.

### 10.3 What is proven, and what it corrects

1. **Generation is blocked and is unblockable-by-proxy — proven (E2, E5).** The registration host is
   unreachable directly and answers normally through an unblocked exit. `usque register` has no proxy
   flag, but honours `HTTPS_PROXY` for its API calls, so with an HTTP-CONNECT bridge in front it produces
   a complete, valid config.
2. **Our own registrator was never blocked — already known, now confirmed against the alternative.** This
   product's `warp::register` talks to `api.devices.cloudflare.com`, which is reachable **directly**
   (§1.3, §9). So a config can already be produced today on this machine with no proxy at all. E5 matters
   as the portable route, not as a fix for us.
3. **The config's origin does not change the tunnel's behaviour here — proven (E6-A vs §9).** A config
   obtained through an unblocked exit produced the same result as our own: MASQUE connects, then carries
   nothing. **`endpoint_v4` is `162.159.198.2` either way** — the registration answer, not a property of
   the config's origin — so "obtain it elsewhere" cannot buy a different endpoint.
4. **The tunnel block is on this network's data plane to the WARP endpoint, not on generation.** E3
   (`nc` succeeds) plus §9.6 (`Connected to MASQUE server`, then silence) and the `warp=off` baseline
   together place the failure after the handshake and before any tunnel payload.

So the maintainer's model is **right about generation and incomplete about the tunnel**. The corrected
statement:

> On a DPI'd network, **generating** a WARP config is blocked and can be routed around (proxy/VPN/remote
> host). **Using** the tunnel is a separate question with a separate answer, and on the network measured
> here the answer is no — the MASQUE data plane is dropped after a successful handshake, regardless of
> where the config came from.

> **§10.6 answers the open half of that statement with a measurement.** Enabling the VPN made the tunnel
> work on this same machine, with the same config. So the rule is not «the tunnel is blocked» but «the
> tunnel is blocked **on a network whose egress is blocked**». Read §10.6 before relying on the paragraph
> above — this one states the blocked case and §10.6 states the unblocked one.

### 10.4 Why this does not change ADR-0083, and what it changes about the surface

ADR-0083 stands: the table lists transports, the probe decides `Up`. This section adds a **third** state
the interface must be able to say, alongside `Absent` (no config) and `Unreachable` (config, no tunnel):

* **`No config yet` — the machine has no WARP artifact, and obtaining one needs unblocked access.**

Today the product answers that state as `Absent` plus a CLI error on `setup`, which understates it: a
user on a blocked network is told to run `nekotui warp setup`, and that command's own host may be
unreachable. That is a bad answer to a predictable situation, and it is fixable in the surface rather than
in the engine.

### 10.5 Recommendations for the next iteration

**R1 — a WARP config becomes a row, not a single machine-local file.** The maintainer's second request —
`w` opening a **second virtual group, like zapret**, with `a` creating a config that lands in the DB — is
the right model, and the reason is §10.1: the artifact is *portable*, so the catalogue of configs belongs
next to the strategy catalogue, not in one `account.json` that `forget` deletes wholesale. Concretely this
means a migration (`schema 12 → 13`) adding a `warp_profiles` table: `id`, `name`, `source` (generated /
imported / bundled), `created_at`, `last_ok_at`, and the config **by reference**, not by value (§22.11 —
the private key and access token must stay out of SQLite, so a row stores a path or a digest, exactly as
`zapret_assets` already does). `forget` then means "remove this profile", not "wipe WARP".

**R2 — `a` must have two branches, and the second is the important one.** `a` = "add a WARP profile":
* **generate now** — our own `warp::register`, which works on this network (§10.3 item 2);
* **import a config obtained elsewhere** — paste a file or path, for the blocked case.

An `a` that only generates would reproduce the trap this section documents. Import is the branch a user on
a blocked network actually needs, and it is also what the bash-warp-generator workflow produces (a file
to import).

**R3 — the honest text is a first-class requirement, not an error message.** Wherever a config is requested
— the `W` window, `warp setup`, the import branch, the CLI refusal — the interface must say what is
actually needed: *«нужен доступ без блокировок, чтобы получить конфиг сейчас — например, через VPN»*, and
must not imply the product will fetch it in the background. The maintainer's wording is exactly right and
should be preserved verbatim in the Russian UI.

**R4 — the tunnel verdict and the config verdict are separate lines.** `doctor` should report both
("config: present (imported 2026-10-06)" and "tunnel: unreachable from this network — the MASQUE endpoint
accepts the handshake and then drops the stream"). §9.6's by-hand evidence is exactly the shape that makes
this useful, and it is the honest report of a negative measurement rather than a refusal to report.

**R5 — run the experiment that could not be run here.** With TUN/VPN on, repeat E6-A: does the MASQUE
session carry traffic and report `warp=on`? Everything in §10 is conditional on the answer being "no" for
this network only. If it is "yes", R2's import branch becomes the primary path and the `setup` error text
in R3 should point at the VPN rather than at our registrator.

**R6 — do not confuse the WireGuard path with MASQUE.** The README's first recipe is AmneziaWG/WireGuard,
which is a *different* protocol and a different endpoint set (`engage.cloudflareclient.com`, UDP 2408 and
friends). E9 proved nothing about it. If MASQUE stays blocked on a target network, WireGuard+AmneziaWG is
the documented fallback and deserves its own spike — but as a separate decision, not folded into this one.

---

## 11. R5 — the VPN was enabled, and the answer is the opposite of §10.3's blocked case

**Status: measured, both ways, with the *same* config file.** This is the experiment §10.5 R5 asked for and
§10.3 could not run. It changes what the product is for, so it is recorded in full.

### 11.1 With the VPN on: the tunnel works, and the product says so

The maintainer enabled the VPN's TUN mode. Egress changed from the local network to an unblocked exit,
and then — with no other change — the tunnel carried traffic:

| Probe | Result |
|---|---|
| `usque register -a -c tun-cfg.json`, **no proxy** | **exit 0** — the config host that was `code=000` in §10.2 E2 now answers `404`, confirming the VPN is what unblocked it |
| `usque socks --http2` (h2) | **`warp=on`**, exit IP `2a09:bac5:27b8:2464::3a0:57` (a Cloudflare WARP address), `loc=DE` |
| `usque socks` (h3, QUIC/UDP) | **`warp=on`**, exit IP `2a09:bac5:27bd:126e::1d6:126` |
| **`just warp-live` — the product's own live test** | **`h2: On`**, `h3: Unreachable`; `warp-live: h2 tunnelled (warp=on\|plus)`; `test result: ok. 1 passed` |

The last row is the one that matters for this repository: the whole chain — the actor starting the
sidecar, the probe reading `cdn-cgi/trace`, `WarpVerdict::is_tunnelled()`, and the CLI's own verdict —
reported `Up` **from a live tunnel**, not from a fake. ADR-0083 and rule §22.18 are confirmed against a
real WARP session.

One observation, recorded as an observation and not yet explained: the product's h3 verdict was
`Unreachable` while a manual probe of the same transport with a 30-second window returned `warp=on`. The
product's probe budget is **8 s**, and h3's MASQUE session takes **~4 s** to come up *after the first
outbound packet* — the sidecar is lazy by design («Tunnel idle. Waiting for outbound activity»). 8 s is
therefore marginal for h3 and comfortable for h2. **Hypothesis, not a conclusion:** the probe timeout
should be raised for the slower transport or made per-transport. It needs one more measurement to confirm,
and it is cheap to test.

### 11.2 With the VPN off again: the *same saved config* does not work

The config obtained while the VPN was on was saved outside the repository (§22.11) and the VPN was turned
off. Nothing else changed — same file, same machine, same binary:

```
saved: /tmp/warp-saved/warp-tun-obtained.json   sha256 10d5cd3d…   device bdc6ccaa-…
control: api.cloudflareclient.com -> code=000 (blocked again)   baseline warp=off

h2: no warp in 3 attempts. Engine reached:
      Connected to MASQUE server
      Tunnel connection lost: connection closed while reading from IP connection:
      read tcp 192.168.3.202:60463->162.159.198.2:443: read: operation timed out. Reconnecting...
h3: no warp in 3 attempts. Engine reached: Connected to MASQUE server
just warp-live: h3 Unreachable, h2 Unreachable
```

**A config obtained through an unblocked path does not, by itself, bypass the block.** The determining
factor is the machine's **egress**, not the config's origin.

### 11.3 The corrected model

| | blocked egress | unblocked egress |
|---|---|---|
| generate config — our `warp::register` | **works** (`api.devices.cloudflare.com` is reachable) | works |
| generate config — `usque register` | **blocked** (`code=000`) | works |
| use the tunnel — either config | **no tunnel** (handshake completes, stream dropped) | **`warp=on`** |

So there are **two independent requirements**, and the earlier work had merged them into one:

1. **To obtain a config** you may need unblocked access — unless you use our own registrator, which is not
   blocked. (This is §10.3 item 2, and it is why the maintainer's premise felt half-right.)
2. **To use the tunnel at all** you need unblocked access, always, on this network — and no config,
   imported or self-made, changes that.

Requirement 2 is the one the product's text must lead with. R3 below is corrected accordingly.

### 11.4 What WARP is then for — and what it is not

Measured, so it is worth stating plainly: **WARP does not help this machine bypass the tunnel block.** The
block is on the path to WARP's own endpoint, so a WARP tunnel cannot be the thing that routes around it.

What remains true is the narrower and still-useful claim: WARP changes the **egress identity** to
Cloudflare's. So on a network that blocks *specific destinations* while leaving `162.159.198.2:443`
reachable, WARP reaches the destinations and the blocked network does not. This iteration did **not**
measure that case — no such destination was tested while the VPN was on — and it is the next experiment
worth running, because it decides whether the emergency channel has a use at all on a DPI'd network.

### 11.5 Corrections to the recommendations

* **R3 is stronger than written.** The text is not «you need unblocked access to get the config now» — it
  is «**WARP needs unblocked access to work at all**; without it there is nothing to obtain and nothing to
  connect». The maintainer's wording («нужен доступ без блокировок, чтобы получить конфиг сейчас») is
  correct for obtaining, and the same sentence must also appear at the point of *connecting*, or the user
  will obtain a config and then find the tunnel silently dead.
* **R5 is answered.** The VPN is not an optimisation for this feature; on a DPI'd network it is a
  **precondition**, and the interface should say so before the user spends effort on a config.
* **R2 gains a measured detail.** An imported config **is** accepted by the product as-is: copying
  `warp-tun-obtained.json` to `data/warp/account.json` gave `registered: true, phase: idle` with no
  conversion, which is the whole of R2's import branch. But `nekotui warp test` then refused with
  **`Cloudflare's terms have not been accepted`** — §11.4's gate is per-installation state in
  `warp_state`, not a property of the config, so an import flow must set the TOS state as well or the
  imported profile is unusable. Worth a test before the migration in R1 lands. (Handbook **§11.4**'s TOS
  gate — not §11.4 of this document, which is the "what WARP is for" section above.)
* **R1 is unaffected** and still correct: the config stays by reference, outside SQLite.

---

## 12. Iteration 35 — WG-0: the WireGuard path works, and §11's conclusion was too broad

§9–§11 measured **MASQUE** (`usque`). §11 concluded «WARP cannot route around a block on the path to its
own endpoint» and `ADR-0084` left the subsystem default-off. That conclusion was drawn from one protocol.
Iteration 35 measured a second one, on the same machine, same day, same egress.

**Method.** `dist/darwin-arm64/bin/xray` (Xray 26.3.27, the pin already shipped) with a `wireguard`
outbound, a SOCKS inbound on loopback, and `streamSettings.finalmask.udp[noise]`; the probe is
`https://www.cloudflare.com/cdn-cgi/trace` through `socks5h://127.0.0.1:<port>`. The registration used the
API host the pinned client does *not* know (`api.devices.cloudflare.com`), with a real X25519 key and no
PATCH.

**Results (masked ⇒ tunnelled; mask removed ⇒ hard hang).**

| config | mask | k/n | time |
|---|---|---|---|
| `XrayWARP_11.json` + `noKernelTun` | `dialerProxy`+`freedom.noises` | 8/8 `warp=on` | 0.30–0.42 s |
| the same, mask removed | — | 0/8 | hang at 10.02 s (the budget) |
| our `finalmask` render of `WARP4501618.conf` | `finalmask` | 8/8 | 0.21–0.36 s |
| `finalmask` with an empty noise list | — | 0/8 | hang |
| generated WG profile (real X25519), endpoint `162.159.192.3:2408` | decoy + Jc | 3/3 | — |
| the same profile, mask removed | — | 0/3 | — |

**Five measured facts that the code now depends on.**

1. **`finalmask` is the carrier.** A bare WireGuard profile hangs for the entire probe budget; the decoy
   recipe turns it into 0.2–0.4 s. This is a fingerprint of a drop, not slowness.
2. **The recipe is both halves.** The `I` chain *and* `Jc × rand(Jmin–Jmax)`. Neither alone was reliable
   (I1 alone: 0/6; `rand 40–70` alone: 0/6; together: 6/6).
3. **`finalmask.packet` is base64**, not the hex the handbook draws. Hex is rejected with
   `illegal base64 data at input byte 184`.
4. **`noKernelTun: true` is mandatory.** Without it the WireGuard outbound tries to own routing table
   `10230`, which the product's own Xray already holds (`ADR-0015`).
5. **The endpoint is an address.** `engage.cloudflareclient.com` is blocked on this network; the same
   profile spelled with the name answered 0 of 1 where the address form answered 6 of 6. A host name must
   never be dialled or resolved.

The registration answer was captured as a golden fixture: the WireGuard response is **unwrapped** (the
device is at the root), `config.client_id` is 4 base64 chars = 3 bytes (`reserved`),
`config.interface.addresses` is an object, `endpoint.v4` carries a placeholder port of `0`, and the real
ports are in `endpoint.ports`. The full run and the commands are in
`docs/working/nekotui-rs-iteration-35-working.md` §4/§9; the decisions are `ADR-0099`–`ADR-0102`.

**§11 stands, narrowed.** WARP's *own* endpoint block is real for MASQUE on this network. It is **not** a
block on the WireGuard path, which is a different protocol to a different endpoint shape. The subsystem is
no longer default-off for that reason (the feature gate itself is unchanged in code and left as the next
iteration's call; see the report).
