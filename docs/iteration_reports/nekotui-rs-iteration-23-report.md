# nekotui-rs — iteration 23 report (W-1: WARP domain, port, account, registration)

**Status: PARTIAL.**

**W-1 is closed on everything that does not require creating a device on a third party's service.**
The account type, the port it needs, the file it lives in, and the two-step registration all exist,
and the registration is tested against an `axum` mock rather than against Cloudflare. **The live half
of the criterion — a real `usque register` and `warp=on` — was not run**, because that creates a
Cloudflare WARP device; this iteration is not authorised to make it, and the gap is recorded rather
than approximated. **The headline finding is a defect the iteration found by running a foreign
program over its own bytes:** `p256::SecretKey::to_sec1_der()` emits SEC1 that Go's
`x509.ParseECPrivateKey` — the exact call `usque` makes on this file — rejects with `x509: unknown
elliptic curve`.

**Base:** `874e64f`. **New ADR:** `ADR-0078` (Accepted).
**Schema version:** unchanged at `11` — W-1 touches no storage.

---

## 1. Why this slice

Iteration 22's W-0 read the pinned `usque` source and reported what `config.json` really holds. A
report is not a feature: nothing in the product knew about a WARP account yet, no port was reserved
for one, and there was no way to obtain a key. W-1 turns the report into code — deliberately **below**
the coordinator, so nothing is wired to a UI, and **without** the one action nobody here is
authorised to take. That is what makes the slice closable at all: everything in W-1 is testable
against a mock, and the untestable half stays visibly untestable.

The alternative was Z2-3, which remains blocked on an unmet precondition (the ZapretGUI
distribution). Taking the unblocked slice is the reason the track is still moving.

## 2. What was done

### 2.1 The account is ten measured fields

`neko-runtime::warp::account::WarpAccount` is the file `usque` actually writes — **ten fields, no
`license`** — plus `created_at_ms`. Four of those fields are the `endpoint_*` values, and **two of
them are client constants** (`162.159.198.2` and `""`, from `config/endpoints.go`), not answers the
API gave. They are named `DEFAULT_ENDPOINT_H2_V4`/`_V6` with their provenance in the doc comment, so
the next reader does not go looking for the request that produced them.

The type carries hand-written `Debug` and `Display` that print field **names** and never values, and
`is_usable()`/`unusable_because()` — because "does the file exist" and "can this account work" are
different questions with different answers. `WarpSnapshot::is_absent_without_account()` keeps the two
apart at the vocabulary level: `Absent` is a fact about the file, not a phase the account failed
through.

`AccountStore` writes `0600` into a `0700` directory, atomically. Both modes are set through
`OpenOptionsExt` on the file and the directory rather than by a `chmod` afterwards, because a window
in which the file exists with the process umask is a window in which the file exists.

### 2.2 `redact()` scans the raw text

The handbook asks for "one rule that is *tested*, not remembered". It is one function, but the
implementation choice matters: it **scans the raw JSON text** rather than deserialising and
re-serialising, because `serde_json` sorts keys and would reorder every diagnostic that mentions an
account. A redaction feature that scrambles the thing it is redacting is worse than none.

It masks `private_key`/`access_token`/`license` values, `Bearer` tokens, and long base64 runs — and
**deliberately does not mask hex digests**. A redactor that hides the `sha256` it just verified has
removed the evidence instead of the secret, and the digest is the one thing in these logs a reader
needs. That carve-out is pinned by its own test.

### 2.3 The registration protocol, against a mock

`neko-runtime::warp::register` implements `POST /v0a4471/reg` then `PATCH /v0a4471/reg/<id>`, with:

* a **5-second budget per HTTP request** (not per host — see decision 3);
* the TOS gate checked **before a single byte leaves the machine**, so a refused TOS cannot produce a
  device registration even by accident;
* `--via` carried through to the transport;
* every response body passing through `redact()` before it can reach an error's `detail`.

Six cases run against an `axum` mock: success, host failover on timeout, a 400, a body that is not
JSON, a response whose body carries a token that must not appear in any error, and `--via` through a
SOCKS5 stub. None of them touches a third party's service.

### 2.4 The defect: `p256`'s SEC1 is not Go-parseable

This is the finding the iteration is built around.

`p256::SecretKey::to_sec1_der()` emits SEC1 **without** the `[0] parameters` element that names the
curve. Go 1.27's `x509.ParseECPrivateKey` — the exact function `usque` calls when it loads
`account.json` — answers:

```
x509: unknown elliptic curve
```

Measured by running Go against the bytes our own crate produced. Had the account file been written
with p256's encoder, registration would have **passed every test in this project** — because every
test in this project is our code reading our own code — and then failed at the engine. That is the
whole class of failure this track exists to remove, arrived at from the crypto library instead of
from the packet filter.

`sec1_der_p256` therefore assembles the structure by hand (`der_tlv(0xa0, &der_tlv(0x06, &P256_OID))`
+ OCTET STRING + `[1] BIT STRING`) and is pinned **byte-for-byte** against a vector produced by Go's
`x509.MarshalECPrivateKey` for the scalar `0102…20`. The negative control was run: with the `[0]`
element deleted, `sec1_matches_go_byte_for_byte` fails and prints both vectors; restored, it passes.

The same measurement corrected a second thing. Handbook X5 requires `x25519-dalek` for the step-1
`key`. `internal.GenerateRandomWgPubkey` is `base64(rand(32))` with no Curve25519 arithmetic at all —
`curve25519` appears exactly once in the whole tree, as the string constant `KeyTypeWg`. Generating a
*real* public key would send something different from what every working client sends. The
dependency is **not** added (ADR-0078 decision 3).

### 2.5 The port

`ports::warp_port()` is `base + AUX_SLOTS + 1`, and `MAX_BASE_PORT` dropped by one so a WARP group
cannot collide with the exit's own aux range. The test that pinned the old ceiling was **corrected**,
not deleted — it was asserting a value that is now wrong, and deleting it would have hidden that the
reserved range moved. `zapret/exit.rs`'s `last_aux_port(MAX_BASE_PORT)` test was corrected in the
same way.

### 2.6 Five corrections to the W-0 note

`docs/architecture/warp-w0-findings.md` §7 records what coding against W-0 turned up. It is that file
rather than this report that W-2 will be written against, and a wrong fact in a reference document is
worse than a missing one:

| # | Correction |
|---|---|
| 7.1 | the step-1 field is `serial_number`, not `serial` — W-0 listed the Go field name, not the wire name |
| 7.2 | `endpoint_h2_v4` is a client constant, not an API answer; the response's peer carries only `v4`/`v6`/`host`/`ports` |
| 7.3 | `usque version` prints the version; `usque --version` exits 1 with `unknown flag` |
| 7.4 | the step-1 key is 32 random bytes, not Curve25519 — and Go rejects p256's SEC1 |
| 7.5 | `cf_timestamp` renders in UTC here, and **that is unverified** against the API |

Each entry names the function it landed in. §6's summary table also gained a header — it was a
three-column table with no header row, which markdown does not render — and every corrected row is
now marked rather than silently rewritten.

---

## 3. Measured, not assumed

| Claim | Evidence |
|---|---|
| `usque` latest is `v4.2.1` | GitHub `releases/latest` |
| the source revision read for the protocol is `6aa03fc97d12848dce34eedbd187fb1077b5d1ea` | the release tag's commit. Note what the manifest does and does not pin: `upstream/usque.toml` carries `version` + `sha256` + `member_sha256`, **not** the commit — the digests are the pin, and a re-tag of the same commit would be invisible to it |
| the licence is MIT | `LICENSE.md` read out of each archive, not from memory |
| all five archive digests | GitHub API `digest` **and** `shasum` of the downloaded archive agree |
| all five member digests | computed from the archives |
| `upstream-check` sees no drift | `usque: pinned=4.2.1 latest=v4.2.1` |
| `xtask usque` really fetches | binary lands in `target/nekotui-tools/bin/usque` and runs |
| **`usque --version` does not work** | `Error: unknown flag: --version`, exit 1; `usque version` → `usque version: v4.2.1` |
| **`p256`'s SEC1 is unparseable by Go** | Go 1.27 `x509.ParseECPrivateKey` on our bytes → `x509: unknown elliptic curve` |
| our SEC1 matches Go's | byte-for-byte against `x509.MarshalECPrivateKey`, scalar `0102…20` |
| the step-1 key needs no Curve25519 | `grep -rn 'curve25519\|x25519' *.go` → one hit, the string constant `KeyTypeWg` |
| `rand_core` gained no third version | `Cargo.lock` diff base↔now: 16 packages added, **0 changed**; `rand_core` was already at 0.6.4 + 0.9.5 before this iteration, and `crypto-bigint` reuses the existing 0.6.4 |
| `p256` has no `sec1` feature | crates.io feature list; `to_sec1_der` arrives via the transitive `sec1` crate that `elliptic-curve`'s `pkcs8` pulls in |
| the new tests can fail | the `[0]` element was deleted from `sec1_der_p256`, `sec1_matches_go_byte_for_byte` failed and printed both vectors, then it was restored |
| the static gate can fail | the same `[0]` element was deleted from the `verify-static.py` assertion, which reported FAIL, then it was restored |

Two rows deserve reading twice. The `rand_core` row exists because the working doc first recorded
that check as "empty" — it is not empty, and never was; the hypothesis was "p256 pulls no *third*
`rand_core`", and that is what passed. And the last two rows are the same discipline iteration 22
applied to its entrypoint test: an assertion that cannot fail is documentation.

---

## 4. Files changed

| Path | What and why |
|---|---|
| `upstream/usque.toml` | **NEW** — `usque` v4.2.1 double-pinned on five platforms (archive + member digest) |
| `docs/adr/ADR-0078-warp-account-is-ten-measured-fields.md` | **NEW** — eight decisions, written before the code (rule §22.25) |
| `crates/neko-domain/src/warp.rs` | **NEW** — `WARP_GROUP_NAME`, `WARP_ROW_NAME`, `WarpPhase`, `WarpVerdict`, `WarpProbeReport`, `WarpIncident`, `WarpSnapshot`, `emergency_channel_summary()`, `is_absent_without_account()`; 7 tests |
| `crates/neko-runtime/src/warp/mod.rs` | **NEW** |
| `crates/neko-runtime/src/warp/redact.rs` | **NEW** — the raw-text scanner, with its hex-digest carve-out |
| `crates/neko-runtime/src/warp/account.rs` | **NEW** — `WarpAccount`, `AccountStore`, 0600/0700, atomic write |
| `crates/neko-runtime/src/warp/register.rs` | **NEW** — the two-step protocol, `sec1_der_p256`, the Go-derived golden vectors, the `axum` mocks |
| `crates/neko-domain/src/ports.rs` | `warp_port()`, `MAX_BASE_PORT` −1, module diagram, two new tests; `a_base_leaves_room_for_the_block` corrected |
| `crates/neko-domain/src/error.rs` | `WarpNotRegistered`, `WarpTosRequired`, `WarpEngineUnavailable`, `WarpUnreachable` |
| `crates/neko-domain/src/operation.rs` | `WarpSetup`, `WarpApply`, `WarpTest` |
| `crates/neko-domain/src/lib.rs` | `pub mod warp` |
| `crates/neko-platform/src/paths.rs` | `warp_data_dir()`, `warp_account_file()`, `warp_runtime_dir()`, `warp_sidecar_config_file()` |
| `crates/neko-platform/src/config.rs` | optional `usque_path` (serde-default, so an existing config still loads) |
| `crates/neko-runtime/src/zapret/exit.rs` | one test's expected ceiling corrected (`last_aux_port(MAX_BASE_PORT)`), plus warp-port assertions |
| `crates/neko-runtime/{Cargo.toml,src/lib.rs}` | `p256`, `base64`, `url`; dev-dep `axum`; `pub mod warp` |
| `tools/xtask/src/main.rs` | `Command::Usque { target }`, `fetch_usque()`, the `upstream-check` row, the pin test |
| `justfile` | `usque`, `upstreams: sing-box xray usque`, `warp-check` |
| `scripts/verify-static.py` | 6 WARP assertions |
| `docs/architecture/warp-w0-findings.md` | §7 added; §6's table given a header and correction marks |
| `docs/upstream-pinning.md`, `THIRD_PARTY_NOTICES` | the usque inventory row, update procedure, licence notice |
| `CHANGELOG.md`, `project.json`, working/report docs | iteration records |

**Untouched:** `neko-store` (schema stays 11; the WARP state table is `0012` and belongs to W-3),
`neko-import`, `neko-control`, `neko-api`, `neko-tui`, both bins, and the rest of
`crates/neko-runtime/src/zapret`.

---

## 5. Architectural decisions

All eight are in ADR-0078; the five that shaped the code:

1. **`WarpAccount` is ten measured fields, with no `license`** (decision 1). The handbook's struct
   carried a WARP+ key that upstream does not persist. Inventing a field for a value nothing produces
   is how a struct starts carrying `Option<T>` that is `None` forever.
2. **SEC1 is assembled by hand** (decision 2). Not for style — because the library's encoder produces
   bytes Go refuses, and the account file's only other reader is Go.
3. **`x25519-dalek` is not added** (decision 3). The field is `base64(rand(32))`; a real public key
   would send something different from every working client.
4. **The host order costs 5 seconds *per request*** (decision 4). `api.devices.cloudflare.com` first,
   then `api.cloudflareclient.com`. W-0 measured both reachable, so the order is a **decision**, not
   an observation — and the price is stated in the ADR rather than hidden behind "it retries".
5. **`redact()` is a scanner, not a re-serialisation** (decision 6), because `serde_json` sorts keys
   and key order in a diagnostic is part of what the diagnostic is for.

Plus two from the working doc: `WarpStateChanged` is **not** published in W-1 (D5) — there is no WARP
actor until W-2/W-3, and an event with no publisher is dead code; and `cf_timestamp` renders in UTC
(D7), which is reasoned rather than measured and is flagged as such everywhere it is recorded.

---

## 6. Checks

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **pass** | run after the last edit |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | **pass** | 0 errors |
| `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` | **pass** | **893 passed, 0 failed** — runtime 306, tui 121, import 123, platform 87, domain 63 (61 unit + 2 doc), xtask 22, store 29, plus the smaller bin/control/api targets. The WARP subset is 37 of the runtime's 306 |
| `cargo clippy -p neko-domain -p neko-runtime -p neko-platform --all-targets --all-features --no-deps --locked` | **pass on changed code** | **0 findings in every file this iteration touched** (verified by diffing the finding set against a `git worktree` at `874e64f`: zero new entries, `neko-runtime`'s set is a strict subset of the baseline's) |
| `python3 scripts/verify-static.py` | **148 pass / 1 fail** | the 1 fail is the **pre-existing** environment check "repository has no generated build caches", naming `dist/`, `target/`, `.git` — not ours |
| `cargo run -p xtask -- upstream-check` | **pass** | `usque: pinned=4.2.1 latest=v4.2.1` |
| `cargo run -p xtask -- usque` | **pass** | downloads and verifies both digests; the binary runs |
| `cargo test -p xtask --locked` | **pass** | 22 tests, including the double-pin assertion |
| `cargo test -p neko-domain --locked warp` | **pass** | 9 tests — 7 in `warp::tests` (the new module) and 2 in `ports::tests` (the WARP port) |
| `cargo test -p neko-platform --locked` | **pass** | 87 tests |
| `go run` against our SEC1 (Go 1.27) | **pass (defect found)** | `x509: unknown elliptic curve` on p256's output; our hand-built output parses and matches `x509.MarshalECPrivateKey` byte-for-byte |
| `cargo check --workspace --all-targets` (no `--exclude`) | **not-run** | known pre-existing: `nekotui-win-helper` does not build on a macOS host; file not ours |
| `cargo clippy --workspace … -D warnings` | **not-run** | pre-existing red on `neko-store/actor.rs` (29), `coordinator.rs` (13), `neko-platform/net.rs` (10) and others; the per-crate `--no-deps` run above is what covers this iteration's code |
| `usque register` + `warp=on` | **not-run** | creates a Cloudflare device on a third party's service; **not authorised**. Recorded in the findings and in every record this iteration wrote |
| Windows host | **not-run** | no Windows host |

---

## 7. Exact commands

```sh
export PATH="/opt/homebrew/bin:$PATH"

# checks
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy -p neko-domain -p neko-runtime -p neko-platform \
             --all-targets --all-features --no-deps --locked
python3 scripts/verify-static.py

# the pin
cargo run -p xtask --locked -- upstream-check          # expect: usque: pinned=4.2.1 latest=v4.2.1
cargo run -p xtask --locked -- usque                    # fetches + verifies both digests
target/nekotui-tools/bin/usque version                 # NOT --version; that exits 1
just warp-check

# the WARP tests on their own
cargo test -p neko-domain  --locked warp
cargo test -p neko-runtime --locked warp               # 37 tests, incl. the axum protocol mocks

# the finding: is p256's SEC1 parseable by Go at all?
#   1. write p256's to_sec1_der() output to a file
#   2. parse it with the call usque makes:
cat > /tmp/parse.go <<'EOF'
package main

import (
	"crypto/x509"
	"encoding/pem"
	"fmt"
	"os"
)

func main() {
	raw, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	blk, _ := pem.Decode(raw)
	if blk == nil {
		panic("not PEM")
	}
	k, err := x509.ParseECPrivateKey(blk.Bytes)
	if err != nil {
		fmt.Println("REJECTED:", err)   // p256's output lands here
		return
	}
	fmt.Println("PARSED:", k.D.Curve.Params().Name)
}
EOF
#   expect on p256's own bytes:  REJECTED: x509: unknown elliptic curve
#   expect on sec1_der_p256's:   PARSED: P-256

# the negative controls (both were run, both failed, then were restored)
#   a) delete the [0] parameters element from sec1_der_p256
#      -> sec1_matches_go_byte_for_byte FAILS, printing both vectors
#   b) delete the [0] element from the verify-static.py assertion
#      -> verify-static.py reports FAIL
```

---

## 8. Known limitations

* **A live registration was not run**, so `VARIANTS` is still empty and
  `fixtures/warp/usque-config.golden.json` still does not exist. Unchanged from iteration 22, with
  unchanged consequences: W-2's `spec::render` golden test has nothing to compare against unless
  someone runs the spike, and W-2 must **not** invent variants.
* **`bin/usque` is not in the release archive.** `scripts/archive-release.py`
  (`REQUIRED_MEMBERS`), `scripts/verify-release-bundle.py` and `scripts/install.sh`
  (`for file in nekotui nekotuid bin/sing-box bin/xray`) must all learn about it in **one** change.
  Until then a packaged install cannot register — so the changelog is currently describing a feature
  an installer never unpacks. This is W-2's first job.
* **`cf_timestamp` is unverified.** Rendered in UTC (`+00:00`) because X5's dependency set has no
  source of a local UTC offset. Same instant per RFC 3339, but whether the API accepts it is
  unmeasured. If step 1 ever rejects a well-formed body, this is the first line to look at.
* **`VARIANTS` is empty by rule, not by accident.** Handbook W6 says the table contains only variants
  that produced `warp=on`. There is no such measurement, so W-2 either runs the spike or ships an
  empty table with `warp up` reporting `WarpUnreachable` honestly.
* **Z2-3's precondition P0 is still unmet** — the ZapretGUI distribution's `lists/`+`bin/` and its
  tar digest — so the pack would build smaller than 18+12 with a printed G6 exclusion table.
* **Z2-4 and Z2-5 are not started.**
* **The account-file format is pinned to `usque` v4.2.1 only.** A future release could add a field or
  change the endpoint constants, and the version number alone would not make it visible — which is
  what the pin-bump procedure in `docs/upstream-pinning.md` is for.
* **`verify-static.py` has one pre-existing failure** (generated build caches), unchanged since
  iteration 21 and not ours.
* **Full-workspace `clippy -D warnings` remains red** on pre-existing findings. Every file this
  iteration touched is clean, verified by diffing the finding set against the base commit.

## 9. What matters next

1. **`bin/usque` in the release archive** — three scripts, one change, and it is what makes the
   changelog's claim true. Verify by running the bundle checker, not by reading the list.
2. **Z2-3** — `z2preset.rs`, `pack.rs`, `xtask zapret-pack`, `curated.toml`. Resolve P0 or accept
   the smaller pack with its G6 table.
3. **W-2** — `variants/{spec,engine,probe,resolver}`, and a `VARIANTS` table that is empty **because
   no variant has been measured**, with `warp up` reporting `WarpUnreachable` rather than inventing
   entries.
4. **Z2-4** — the badge `1`/`2`, the `engine:<n>` search token if the search supports prefix tokens,
   and `nekotui doctor` comparing the image's `lua_compat` against the pin.
5. **Z2-5** — acceptance on all three carriers into `docs/zapret-dev-runbook.md`.
6. **Open decision for the maintainer:** whether to authorise the live `usque register` run. It is
   the only thing that closes W-0's fourth question, populates `VARIANTS`, and settles `cf_timestamp`
   — and it is a device on someone else's account, so this report does not assume it.