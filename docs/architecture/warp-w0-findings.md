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
| `serial` | random Android-style serial | `internal.GenerateRandomAndroidSerial()` |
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

| Question | Answer | Confidence |
|---|---|---|
| API hosts | `api.cloudflareclient.com` only, in `usque`; both hosts reachable here | source + live |
| Headers | `WARP for Android`, `a-6.35-4471`, JSON, keep-alive | source |
| Step 1 body | X25519 `key`, `curve25519`/`wireguard`, `model`/`serial`/`locale`/`tos` | source |
| X25519 needed in step 1 | **yes** | source |
| Step 2 | `PATCH /reg/<id>`, Bearer token, `secp256r1`/`masque` | source |
| `config.json` fields | 10, **no `license`**, four endpoint fields | source |
| `socks` argv | `socks -b … -p … -c … [--http2]`; `-c` is a root persistent flag | source |
| Transports | h3 default, `--http2` for TCP; same SNI for both | source |
| Registration succeeds | **not verified** | — |
| `warp=on` reachable | **not verified** | — |