# nekotui-rs — iteration 27 report (W-4 built, W-0 measured live, and three defects the maintainer's own questions exposed)

**Status: PARTIAL — the WARP surface is complete and W-0 ran live; the tunnel is blocked from this
network; three real defects were found and fixed, one of which meant every vendored zapret2 strategy
could not have started; every Docker path is `not-run` because Docker is absent and colima is down.**

**Base:** `59e3593` (iteration 26). **New ADR:** `ADR-0083` (Accepted). **Schema version:** `12`,
unchanged — this iteration writes no migration. **New dependencies:** none.

**What this iteration is actually about.** The maintainer asked four questions: *does the WARP tunnel
work, is its control correct, is it wired in properly, and does `zapret-ctr-setup` build, land in the
database and launch?* Answering them honestly — rather than compiling and declaring success — is what
produced this iteration's substance. Three of the four questions had a **no** attached to something that
reported success:

* **The WARP sidecar had never started.** Not once, in any real process. An argv defect.
* **`forget` reported the account it had just deleted**, and the TUI header carried the same lie.
* **All 19 vendored zapret2 strategies were unlaunchable**, and `zapret export --all` cheerfully
  reported `exported 19 of 19`.

Each was verified in both directions — the fix is applied, and reverting the fix makes a test fail — so
none of them is a "looks right" claim.

---

## 1. Why this slice

Iterations 21–26 closed Z2-0…Z2-3 and W-0(partial)…W-3. What remained was **W-4 (the surface)** and
**W-5 (acceptance)**, plus the maintainer's direct question about `zapret-ctr-setup`. W-4 is the honest
precondition for W-5: acceptance cannot be attempted through a surface that does not exist, and — as this
iteration proved — a subsystem can be thoroughly unit-tested and still never have run.

## 2. What was done

### 2.1 WARP never started — the argv defect

`spec::render` builds `argv = ["socks", "-b", "127.0.0.1", "-p", …]`, where `argv[0]` is the engine's
**subcommand** and the caller already chose the binary. `RunningWarp::start` passed `&launch.argv[1..]`,
dropping `"socks"`, so every real start ran `usque -b 127.0.0.1 …` at `usque`'s root command and died with
`Error: unknown shorthand flag: 'b' in -b`. W-2's "a fake engine reaches `Ready`" test could not see it:
its shell stub printed a banner and listened regardless of its arguments. Fixed to `&launch.argv`;
`WarpLaunch::argv`'s doc now names `argv[0]` as the subcommand.

### 2.2 The live W-0 measurement

An opt-in `#[ignore]`d test (`crates/neko-runtime/tests/warp_live.rs`, `just warp-live`) registers a real
device with **this product's own** `warp::register` and probes each transport through a real sidecar.

* **Registration works.** Device `4b3aed16-…` via `api.devices.cloudflare.com`; `account.json` written
  `0600`. `usque`'s own host `api.cloudflareclient.com` is **blocked** here (TLS handshake timeout) —
  the measured justification for W-1 re-implementing registration.
* **Both sidecars start** (the argv fix). `h2` reaches `Connected to MASQUE server` and then the stream
  stalls; `h3` never connects. A sweep of `-P 2408/500/1701/4500/8443` gives `warp=on` nowhere.
* **Negative for this network**, stated as such rather than smoothed over. Baseline without WARP is
  `warp=off`; through the sidecar the same request returns nothing at all.

### 2.3 `ADR-0083`: the variant table lists transports, the probe decides

W-0's rule («`VARIANTS` holds only variants that reported `warp=on`») left the table **empty**, disabling
WARP on every machine until whoever pinned it happened to sit on a cooperating network. The rule guarded
against a bound-but-silent engine being called `Up` — which rule §22.18 already prevents at the probe. An
entry in the table decides only *what to try*; it cannot cause a false `Up`. So `VARIANTS` now lists the
two transports the pinned engine documents (`h3`, `h2`), and the measurement rule moved to
`warp_state.last_ok_variant`, written only by a probe that saw `warp=on`.

### 2.4 W-4 — the surface

* **CLI `nekotui warp …`**: `status [--json]`, `setup --accept-tos [--via]`, `up [--variant]`, `down`,
  `toggle`, `test [--json]`, `doctor [--json]`, `forget --yes`. The read-only five build a service with
  **no coordinator** (`runtime: None`) so they answer while a TUI runs; `up`/`down`/`toggle` require a
  running `nekotuid` and say so (exit 1), because the sidecar belongs to the runtime owner (§7.4) and one
  started by a CLI would die with the CLI. `status` waits for the actor's first composed snapshot rather
  than reading the constructor's file-only one (a race that made `tos_accepted` read `false` for a machine
  whose row said otherwise).
* **API**: eight routes `/v1/warp{,/setup,/up,/down,/toggle,/test,/doctor,/forget}` plus matching
  `Client`/`RemoteClient` methods; `WarpSetup`/`WarpDoctor` gained `Serialize`. The setup handler is the
  explicit TOS gate — `WarpTosRequired` before any request leaves the machine.
* **TUI**: `w`→`WarpToggle`, `W`→`WarpWindow`, in `map_key` and the one `BINDINGS` registry (also `ц`/`Ц`);
  the header draws `w`+marker+variant+`PRIMARY`; a read-only `W` window renders the doctor line, phase,
  account and transport table; `Event::WarpStateChanged` now calls `state.set_warp` and repaints; a refused
  `w` is a one-sentence notice per `ErrorCode`.

### 2.5 `forget` reported the account it had deleted

`WarpService::forget` removes `account.json`, clears the state row, then returns `reported()` — which
composes from `engine.snapshot()`, the value the **actor** last published. The actor recomposes only on its
health tick, so the service changed two of the snapshot's inputs and read the answer it had invalidated:

```
$ nekotui warp forget --yes
  phase:       Idle          # the account file was deleted immediately above this output
  registered:  true          # and this is what the user was shown
```

The same window hit the TUI header, and `setup` had the mirror problem (it writes the file and leaves the
actor sitting in `Absent`). Fix is a seam, not a sleep: **`TunnelEngine::refresh`** asks the actor to
recompose and publish *now*; `setup` and `forget` call it before reading. The actor remains the single
publisher of every fact — the rule that makes `Up` trustworthy.

### 2.6 All 19 zapret2 strategies were unlaunchable (the maintainer's DB question)

`referenced_assets` — the one function that answers «which files does this strategy need» — walked only
the **zapret (nfqws1)** IR shapes (`spec.hostlists`, `spec.payloads`, `spec.profiles`). A zapret2 strategy
keeps its blobs and its per-profile filters under `spec.nfqws2`, and its top-level `profiles`/`payloads`
are empty. So for a z2 spec the function returned exactly the four top-level hostlists: **4 files out of
53**. `exit::plan` takes its list from there, so `nekotui zapret export --all` produced 19
complete-looking bundles that each named files they did not contain.

zapret2's own loader is not forgiving about this — `nfqws.c:3253`:

```c
if (!LoadAllHostLists())
{
    DLOG_ERR("hostlists load failed\n");
    exit_clean(1);
}
```

Across the pack: `ipset-exclude.txt` in 12 strategies, `ipset-dns.txt` in 7, `netrogat.txt` in 5,
`list-exclude.txt` in 2, plus the 45–50 blob payloads the argv references as `@name` and the image does not
ship (`packaging/zapret-ctr/Dockerfile` copies only `nfqws2` and `lua/`; the engine's cwd is the mounted
bundle). **19 of 19 bundles would have had the engine die on arrival.**

The IR was never wrong — it carries every reference with its digest, e.g. `p1.filter.ipset_exclude` →
`{sha256: f0c2c764…, name: ipset-dns.txt}` — and the bytes were never missing from the pack
(`fixtures/zapret2/assets/lists/` holds all four files). One branch of one walk was missing. It now walks
the zapret2 program too: `Nfqws2BlobSource::Asset` blobs, then each profile's filter through a shared
`collect_filter_assets` helper, since `Nfqws2Profile::filter` *is* the z1 `FilterSet`. `Hex` and `Engine`
blobs name no file and are correctly skipped.

**After the fix: 19 of 19 bundles are self-consistent, 54–59 assets each.**

### 2.7 Z2-4 part and Z2-5 part

* **Z2-4:** the strategy cell carries the engine badge (`strategy_name_cell`, tested). The `engine:` search
  filter was **not** added: the list has no query tokenizer, and §14.3 says the badge suffices until it does.
* **Z2-5:** `neko_control::EMBEDDED_PACK` is the committed `pack-v1.jsonl.deflate` via `include_bytes!`;
  `nekotui zapret pack install` with no `--file` installs it.

### 2.8 Coherence fixes found while verifying

Three messages still asserted the pre-ADR-0083 rule («the table holds only variants that reported
`warp=on`») in code paths that had changed meaning — `variants::variants_for`'s empty-table branch and
`probe::unreachable`'s empty-attempt branch. Corrected, and `an_empty_attempt_list_says_nothing_was_tried…`
re-pointed at the new wording (it had been asserting on the stale phrase).

## 3. Measured, not assumed

| Claim | How | Result |
|---|---|---|
| the sidecar's argv was wrong | live run of the pinned engine | `unknown shorthand flag: 'b' in -b` before; `SOCKS proxy listening on 127.0.0.1:21999` after |
| the sidecar really binds and reads the account | manual run + `lsof` | `usque … TCP 127.0.0.1:21999 (LISTEN)`; `Using HTTP/2 endpoint 162.159.198.2:443` = `endpoint_h2_v4`, matching `endpoint_field()` |
| the block is the network, not the wiring | direct vs proxied probe | direct `warp=off`; through the sidecar no body; `Connected to MASQUE server` then stall |
| our registration works | `just warp-live` | device via `api.devices.cloudflare.com`; `account.json` `0600` |
| `usque`'s own host is blocked here | `usque register`, `curl` | TLS handshake timeout; `curl` `code=000` after 12 s |
| no secret reaches SQLite/logs/export | hunted the real `private_key`/`access_token` through every file and DB cell | found **only** in their `0600` account file |
| the CLI refuses correctly | `up`/`down`/`toggle` with no daemon; `setup` without `--accept-tos`; `forget` without `--yes` | each refuses with exit 1 and a §-citing reason |
| `forget` agrees with the disk | `forget --yes` after the fix | `phase: Absent, registered: false` |
| the pack reaches the DB | `pack install` on a clean home | 19 rows, all `engine_family = nfqws2`, group `zapret`; reinstall `0/0/19` |
| every referenced asset is on disk | sha256 set in `ir_json` vs the store | 49 referenced, 49 present, 0 missing, 0 orphaned |
| **the export was incomplete** | every file name in `argv.txt` vs `assets/`, all 19 bundles | **19/19 named a file they lacked** → fixed → **19/19 self-consistent** |
| `1080` absent from the nft rule is correct | compared argv filter ports to the rule's port set | `1080` is `CONTAINER_SOCKS_PORT` inside the netns; the host window deliberately excludes it |

**Every fix was checked in both directions.** The `forget` regression test was run with the fix reverted
(`FAILED`, "the service must ask the engine to republish before it reads the snapshot it invalidated"), and
the live test was run against a nonexistent binary (exit 101, "no usque binary: tried /nonexistent/usque").

## 4. Files changed

| Area | Files |
|---|---|
| **New** | `bins/nekotui/src/warp.rs`, `crates/neko-runtime/tests/warp_live.rs`, `docs/adr/ADR-0083-*.md`, `docs/architecture/zapret2-export-assets-findings.md`, this report, the working doc |
| **Changed (WARP runtime)** | `crates/neko-runtime/src/warp/{engine,spec,variants,probe,mod}.rs` |
| **Changed (WARP control)** | `crates/neko-control/src/warp.rs` (the `TunnelEngine::refresh` seam), `crates/neko-control/tests/warp_slice.rs` |
| **Changed (zapret2 export)** | `crates/neko-runtime/src/zapret/assets.rs` — the one functional change to the z2 path |
| **Changed (surface)** | `crates/neko-api/src/{wire,server,client}.rs`, `bins/nekotui/src/{main,zapret}.rs`, `crates/neko-tui/src/{action,input,state,app,render,modal/mod,table}.rs` |
| **Changed (docs/tooling)** | `justfile`, `scripts/verify-static.py` (+2 checks), `docs/architecture/warp-w0-findings.md` (§9.6–9.8), `CHANGELOG.md`, `project.json` |
| **Deliberately untouched** | `crates/neko-store/**`, every migration, `coordinator.rs`, `neko-platform`, the z1 zapret path, `packaging/zapret-ctr/**`, `packaging/zapret-pack/**` |

## 5. Architectural decisions

**ADR-0083 — `VARIANTS` lists the engine's transports, and the probe decides `Up`.** Amends handbook §2.2
W6 on the argument that §22.18 already forbids a false `Up`, and that a compile-time measurement gate made
the subsystem unusable everywhere it had not been measured.

**`TunnelEngine::refresh` — a caller that changes a snapshot input must say so.** Chosen over having the
service read the files itself, because the actor is deliberately the single publisher of every fact (that
is what makes `Up` trustworthy). Two implementors, so the seam is small; a default no-op implementation was
rejected because a silent no-op is exactly the defect being fixed.

**`referenced_assets` grows a zapret2 arm rather than a second scan site.** One function owns "every file
this strategy needs", because a missed branch is indistinguishable from a strategy that needs nothing.

No new crates. `p256`/`x25519-dalek` were W-1's; nothing here adds a dependency.

## 6. Checks

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | **clean** |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | **clean** |
| `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` | **992 passed, 1 failed, 2 ignored.** The one failure is pre-existing and environmental: `neko-platform::tun_bypass::the_rule_set_answers_the_platform_and_the_machine_separately` needs a container-router interface and colima is down. `crates/neko-platform/**` and `crates/neko-domain/**` are byte-identical to base (`git diff 59e3593` empty), so it cannot come from this iteration. |
| `cargo clippy -p neko-runtime -p neko-control -p neko-api -p neko-tui -p nekotui --all-targets --all-features --no-deps` | **zero findings in this iteration's files.** Workspace-wide there are 192 warnings, already red at base. |
| `python3 scripts/verify-static.py` | **169 passed, 1 failed** — the pre-existing `check_archive_hygiene` ("repository has no generated build caches"), which walks the working tree and therefore always flags `target/`, `dist/` and `.git`. Untouched this iteration; it passes only on an extracted archive. |
| `just warp-live` (live) | **passed**, honestly: device reused, engine resolved to an absolute path, `2 of 2 sidecar(s) started but none tunnelled`. Exits non-zero if a sidecar cannot start. |
| `just warp-live` with a missing binary (negative control) | **failed as it must** — exit 101 |
| `nekotui warp …` on a clean `NEKOTUI_HOME` | all 9 subcommands exercised; refusals exit 1; `account.json` `0600`; `doctor` reports `variants: 2 known`, engine `4.2.1`, `secret file: 0600 (unix)` |
| secret containment | the real `private_key`/`access_token` appear in **no** DB cell, log, backup or export |
| `nekotui zapret pack install` (embedded) | 19 `nfqws2` rows; reinstall idempotent `0/0/19` |
| `nekotui zapret export --all` completeness | **19/19 self-consistent**, 54–59 assets per bundle |
| `just zapret-ctr-setup` / `zapret-ctr-build` / `zapret2-lint` | **not-run** — Docker is not available (`docker info` fails) and colima is down |

## 7. Exact commands

```
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy -p neko-runtime -p neko-control -p neko-api -p neko-tui -p nekotui \
             --all-targets --all-features --no-deps --locked
python3 scripts/verify-static.py

# live (opt-in; creates a Cloudflare device, reused across runs)
NEKOTUI_USQUE=dist/darwin-arm64/bin/usque just warp-live

# the WARP surface, on a clean home
export NEKOTUI_HOME=/tmp/neko-warp NEKOTUI_USQUE="$PWD/dist/darwin-arm64/bin/usque"
nekotui warp status; nekotui warp doctor; nekotui warp setup --accept-tos
nekotui warp test; nekotui warp forget --yes

# the embedded pack -> the database -> a launchable bundle (no Docker)
export NEKOTUI_HOME=/tmp/neko-pack
nekotui zapret pack install
nekotui zapret export --all --out /tmp/neko-export
```

## 8. Known limitations

1. **The tunnel does not carry traffic from this network.** Registration and sidecar start succeed; the
   MASQUE endpoint drops the stream. A network fact, not a code gap — W-5's acceptance must run where
   WARP is reachable.
2. **Every Docker path is unverified here.** `just zapret-ctr-setup`, `zapret-ctr-build` and
   `zapret2-lint` are `not-run`. That absence is not incidental: `zapret2-lint` is the only check that
   actually starts the engine, and its not having run is why §2.6's defect survived a full iteration.
3. **A pre-existing test flake, not introduced here.** `warp::engine::tests::a_sidecar_that_dies_is_observed_and_swept`
   failed once in ~9 full-workspace runs and 0/12 in isolation. Cause: the fixture's `free_port()` binds
   and releases, then `nc` binds again, so a concurrent test can take the port and the child exits before
   the "alive" assertion. `free_port()` and that assertion are byte-identical at base (`git show
   59e3593`), and the only change this iteration made to `engine.rs` is the `.args()` line.
4. **The `W` window is read-only.** The handbook §14.4 `s`/`t`/`u`/`d`/`x` actions and TUI golden snapshots
   for the five WARP phases are not implemented.
5. **No automatic first-run `pack install`** (§20.3). The pack is embedded and used by `pack install`, but
   the "install once on first run of a new binary" wiring is not done.
6. **`doctor` does not yet report `nfqws2`/`lua_compat`** from the image (Z2-4). It does report
   `sing-box` and the WARP line.
7. **`zapret_assets` has no production caller.** `zapret_asset_register` is called only from the store's
   own round-trip test. Nothing is broken — assets are content-addressed and resolved by digest from
   `ir_json`, verified 49/49 — but the registry table exists to answer "is this asset known" and answers
   nothing.
8. **The `engine:` search filter was not added** (no query tokenizer; §14.3 allows the badge alone).

## 9. What matters next

* **W-5 acceptance where WARP is reachable** — the §20.6 checklist, kill-sidecar with `Primary=WARP`, and
  "TUN on + Primary=WARP is not a loop".
* **Run `zapret2-lint` and `zapret-ctr-setup` on a machine with Docker, and put `zapret2-lint` in CI.**
  This iteration's most expensive defect was found *without* Docker, but only because the export was
  diffed against its own argv; the gate that would have caught it automatically never ran.
* **Add the completeness invariant as a build-time gate** in the pack builder, so a strategy whose argv
  names a file the pack does not ship is rejected at `pack build` rather than at container start.
* **Fix the `free_port()` race** so the WARP engine test stops flaking (~1 in 9 full runs).
* **Z2-4 completion** — the interactive `W` actions, TUI golden snapshots, `doctor` naming `nfqws2` and
  `lua_compat`.