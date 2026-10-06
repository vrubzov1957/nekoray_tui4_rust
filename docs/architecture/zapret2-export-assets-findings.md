# zapret2 pack — what the export actually contained, and the defect that made all 19 strategies unlaunchable

**Status:** measured and fixed (iteration 27). **Base:** `59e3593` (iteration 26, which shipped the pack).
**Related:** `ADR-0041` (the container exit), `ADR-0076` (the engine is named by the bundle, not guessed
from the argv), `ADR-0079` (a variant is a transport), handbook §9.3 and §10.5.

This is the audit trail for the question the maintainer asked directly — *«всё ли появляется в БД и можно
ли запустить»* — and the answer turned out to be **no, none of the 19 vendored zapret2 strategies could
have started**, while every command involved reported success. The defect was one missing branch in one
function, and it is the kind that a green test suite cannot see, so the measurement is recorded here in
full.

---

## 1. What was verified, and how

Docker is unavailable in this environment (`docker info` fails, colima is down), so the container could not
be run. Everything below is therefore verified as far as it can be *without* a container: the database, the
exported bundle, and the engine's own source for what it does with a file that is not there.

| Claim | How | Result |
|---|---|---|
| the embedded pack reaches the database | `nekotui zapret pack install` on a clean `NEKOTUI_HOME` | 19 rows, `добавлено 19`; second run `0/0/19` (idempotent) |
| the rows are zapret2 strategies | `select engine_family, count(*) from zapret_strategies group by engine_family` | `nfqws2` × 19, all in the `zapret` group |
| the IR carries provenance | `provenance_json` per row | `{"kind":"pack","pack_id":"2026.10.6","source":"https://git.zapret.moe/…"}` |
| every referenced asset is on disk | sha256 set in `ir_json` vs the content store | 49 referenced, 49 present, **0 missing, 0 orphaned** |
| the export is complete | `nekotui zapret export --all`, then every file name in `argv.txt` checked against `assets/` | **19 of 19 bundles named a file they did not contain** |

That last row is the finding.

## 2. The defect

`referenced_assets` in `crates/neko-runtime/src/zapret/assets.rs` is the one function that answers
"which files does this strategy need". It walked `spec.hostlists`, `spec.payloads` and `spec.profiles` —
the **zapret (nfqws1)** IR shapes. A zapret2 strategy keeps its blobs and its per-profile filters under
`spec.nfqws2`, a different tree, and its top-level `spec.profiles`/`spec.payloads` are empty. So for a z2
spec the function returned exactly the four top-level hostlists and nothing else: 4 files out of 53.

`exit::plan` takes its asset list from `config.assets()`, which is that same list, and `exit::write`
materialises it. So the export was **correct about what it wrote and incomplete about what the engine
needs** — and it reported `exported 19 of 19 strategies` either way.

The IR itself was never wrong. It carries every reference in full, with digests:

```jsonc
"p1": { "filter": { "proto": "udp", "ports": [443],
                    "ipset_exclude": [ { "sha256": "f0c2c764…", "name": "ipset-dns.txt", "size": 309 } ] } }
```

and the bytes were in the content-addressed store the whole time (`fixtures/zapret2/assets/lists/` holds
`ipset-dns.txt`, `netrogat.txt`, `ipset-exclude.txt` and `list-exclude.txt`). Nothing was missing upstream;
nothing was missing from the pack. One branch of one walk was missing.

## 3. Why it is fatal, from the engine's own source

Not a warning, not a degraded filter — a refusal to start. `zapret2/nfq2/hostlist.c`:

```c
bool AppendHostList(hostlist_pool **hostlist, const char *filename) {
    …
    if (!(F = fopen(filename, "rb"))) {
        DLOG_ERR("Could not open %s\n", filename);
        return false;
```

and `zapret2/nfq2/nfqws.c:3253`, at start-up:

```c
if (!LoadAllHostLists())
{
    DLOG_ERR("hostlists load failed\n");
    exit_clean(1);
}
```

So one missing `ipset-dns.txt` takes the whole engine down. Across the pack, **19 of 19** bundles named at
least one file they did not ship:

| Missing name | Strategies | Where it comes from |
|---|---|---|
| `ipset-exclude.txt` | 12 | `zapret-discord-youtube/lists/` — present upstream, never vendored |
| `ipset-dns.txt` | 7 | the DNS exclusion set zapret's own `ipset/` scripts generate |
| `netrogat.txt` | 5 | the author's own exclude list |
| `list-exclude.txt` | 2 | `zapret-discord-youtube/lists/` — present upstream, never vendored |

Plus the 45–50 blob payloads (`tls_clienthello_*.bin` and friends) that the argv references as `@name`
and the image does not ship — `packaging/zapret-ctr/Dockerfile` copies only `nfqws2` and `lua/`, and the
engine's working directory is the mounted bundle (`cd "$work_dir"` in `entrypoint.sh`).

## 4. The fix

`referenced_assets` now walks the zapret2 program as well: `Nfqws2BlobSource::Asset` blobs first, then each
profile's filter. `Nfqws2Profile::filter` *is* the z1 `FilterSet`, so the four asset fields are read through
one shared helper (`collect_filter_assets`) rather than duplicated. Literal (`Hex`) and engine-provided
(`Engine`) blobs name no file and are correctly skipped — that distinction is the IR's, and it is why the
preset `general SIMPLE FAKE`, which references `fake_default_http` without declaring bytes for it, is valid.

The invariant is now: **every file name in the emitted argv is materialised beside it.** After the fix,
`export --all` produces 54–59 assets per bundle and 19 of 19 bundles are self-consistent.

## 5. Why nothing caught it

* The pack build's `check` compares the **committed** pack against a rebuild, so it proved the pack was
  reproducible, not that it was complete.
* `materialise` refuses a *referenced* asset whose bytes are absent — but it is handed a short list, and a
  short list has nothing missing in it.
* `zapret2-lint` — the job whose entire purpose is to start the engine against a bundle — **is the gate that
  would have caught this, and it needs the image**, so it is `not-run` here. That is the honest cost of this
  defect surviving iteration 26: the check existed on paper and never executed.
* The CLI reported success at every step, which is the specific failure mode the whole container-exit track
  was opened to remove.

## 6. Next

* Add the completeness invariant as a **build-time** check in the pack builder, so a strategy whose argv
  names a file the pack does not ship is rejected at `pack build` rather than exported. The test added here
  pins the unit; the build-time gate is the part that would have caught iteration 26's pack.
* Run `just zapret2-lint` on a machine with Docker and record the result. It is the only check that starts
  the engine, and this finding is the argument for wiring it into CI.
* `zapret_assets` (the registry table) has **no production caller** — `zapret_asset_register` is called only
  from the store's own round-trip test. Nothing is broken, because assets are content-addressed and resolved
  by digest from `ir_json`; but the table that exists to answer "is this asset known" answers nothing.