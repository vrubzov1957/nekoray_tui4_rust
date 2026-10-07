# Tachyon reference material — **indirectly related** to this project

This directory holds a **selective copy** of documentation from a *different* project. Nothing here
describes NekoTUI. It is background reading on DPI evasion, `zapret` v1/v2 and the packet-desync
functions our strategy corpus is written in — kept because it is the most compact explanation of that
machinery we have found, not because the two projects share code, design or an author.

Read it the way you would read a textbook chapter: for the mechanism, never for our behaviour. Where
this material and our own documents disagree, **our documents win** — in particular
`docs/architecture/zapret-open-work.md`, `zapret-container-router-handbook.md` and the ADRs.

## Provenance

| Field | Value |
|---|---|
| Upstream | [`Dushnilin/tachyon`](https://github.com/Dushnilin/tachyon) |
| Revision | `6f9de48b074009d093d8842d54833d64e6a01bb6` (tag `1.4.11`, 2026-10-06) |
| Licence | **GPL-2.0** — see `LICENSES/tachyon.txt` |
| Copied from | `docs/knowledge-base/` |
| Machine-readable pin | `upstream/tachyon.toml` |

The pin is the authority; this table repeats it for the reader. The copy is **verbatim** (byte-for-byte
as upstream wrote it) and is not tracked by any build, test or gate in this workspace — it is inert
text.

## What was copied, and what was not

Eight of the twenty-three files in upstream's `docs/knowledge-base/` were taken — the ones about DPI
engines and the desync corpora:

| File | Why it is here |
|---|---|
| `04_DPI_BYPASS_ENGINES.md` | The three engines side by side (`nfqws`, `nfqws2`, `ciadpi`), and where `multisplit`/`seqovl` sit |
| `14_ZAPRET2_DEEP_DIVE_MANUAL.md` | The `zapret2` Lua manual: desync functions, `wsize`, fooling, multi-profile selection |
| `15_ZAPRET1_NFQWS_FIELD_GUIDE.md` | The `zapret1` CLI: `split-pos`, `seqovl`, `syndata`, `ipfrag` — the vocabulary our z1 corpus uses |
| `16_BYEDPI_CIADPI_REFERENCE.md` | `ciadpi` split/disorder/fake/ttl — context only; we ship no ByeDPI engine |
| `17_TSPU_DPI_SIGNATURES_AND_COUNTERS.md` | What the DPI actually looks for, and how TTL distance is computed |
| `10_HOSTS_ENGINE_AND_BLOCKLISTS.md` | Hosts/blocklist ingestion — adjacent to our filter-list handling, not the same design |
| `11_TROUBLESHOOTING_AND_FIELD_MANUAL.md` | A symptom→cause matrix worth skimming when a sweep surprises us |
| `INDEX.md` | Upstream's own index, so a reader can see what the other fifteen files were |

**Not copied:** the fifteen files about Tachyon's own machinery (UCI schema, ucode modules, LuCI
frontend, job/transaction/event engines, Telegram bot, REST API, build pipeline). They describe an
OpenWrt daemon; none of it applies to a Rust TUI.

`INDEX.md` links to all twenty-three files. Fifteen of those links therefore **dangle** in this copy.
That is deliberate: the index is kept as upstream wrote it so the reader can see the shape of the
original, and the dangling targets are listed above.

## The licence, stated plainly

Upstream is **GPL-2.0**; this workspace is **MIT** (`LICENSE`). The full GPL-2.0 text is copied to
`LICENSES/tachyon.txt`, next to the other third-party notices, and the pin records its SHA-256. The
same practice is used for the Flowseal strategy corpus (`LICENSES/flowseal-zapret-discord-youtube.txt`).

This directory is **documentation only** — no code, no assets, nothing that is compiled, packaged or
shipped. If any part of it were ever to become more than reading material, the licence question would
have to be settled first rather than assumed.
