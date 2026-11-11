# zapret2 strategy fixtures — the vendored corpus

Test data for the zapret2 strategy track (`neko-import::zapret::{z2preset,pack}`,
`tools/xtask::zapret_pack`). Committed on purpose: `cargo test` must never reach the network (handbook
§19), and the pack builder must be able to produce `packaging/zapret-pack/pack-v1.jsonl.deflate`
byte-for-byte from a checkout with no upstream clone on disk.

This is the z2 counterpart of `fixtures/zapret/`, and it is the same kind of artifact: raw upstream
files, normalised only where the table below says so, with every digest recorded.

## Provenance

| Source | Pin | Licence |
|---|---|---|
| [`zapret2-youtube-discord`](https://git.zapret.moe/zapretdiscordyoutube/zapret2-youtube-discord) | commit `7d5aec1bc7a8693dd20628f36ed40fb3d6897fc5` | MIT (text in `LICENSES/flowseal-zapret-discord-youtube.txt`) |

The pin is recorded machine-readably in `upstream/zapret2-youtube-discord.toml`; that file is the
authority, and this table repeats it for the reader.

### Why this source and not ZapretGUI

Handbook §1.4 assigned the pack's presets to ZapretGUI, and made the ZapretGUI **installer** a
precondition (`P0`) for their assets. Both halves of that plan were measured this iteration and neither
survives:

* **The precondition is unperformable here.** `Zapret2Setup_DEV_21_1_7_5.exe` (36 464 460 bytes, sha256
  `8ab7a8f6386abedc6c17f86a24df29bda568c86fa15b3ceef88bdb55d7951f53`, matching the published
  `.sha256`) is Inno Setup 6.7.0 behind a custom loader. `innoextract` 1.9 reports `Unexpected setup
  loader revision: 2` and `Setup loader checksum mismatch!`; `7z` reports `Cannot open the file as
  archive`. The old release `21.1.1.5` fails identically, so this is not one bad build.
* **Even with the installer, the presets would not have been vendorable.** Of ZapretGUI's 129 `winws2`
  presets, 21 pass every gate, and those 21 need three list files — `git-zapret-moe.txt`,
  `discord-media.txt`, `google-backend.txt` — that exist nowhere on this machine and nowhere in any of
  the five upstream checkouts. They are installer payload.

The Flowseal lineage is what both sources carry (`general*` is all 21 of ZapretGUI's survivors *and* the
allowlist's 19 here), and this repository's copy is **self-contained**: its `presets/`, `bin/` and
`lists/` belong to one revision, and measured against the pinned Lua index 21 of its 70 presets pass
every gate with no missing asset at all.

The trade-off is stated rather than hidden: this revision is older than ZapretGUI's
(`BuiltinVersion: 2.11`, six `--lua-init` modules, against `2.42` and eight). The vendored strategies are
these ports as this upstream ships them, not as ZapretGUI last edited them. `ADR-0081` records the
choice; `packaging/zapret-pack/README.md` records what it costs.

## Layout

| Directory | Contents |
|---|---|
| `presets/flowseal/` | the 19 allowlisted `general*` presets, verbatim (CRLF→LF only, plus the one correction below) |
| `assets/bin/` | the payload blobs those presets declare and open |
| `assets/lists/` | the hostlists and ipsets they reference |
| `ir/` | the **golden IR**: one `<slug>.json` per packed strategy, produced by `xtask zapret-pack` |

`presets/`, `assets/bin/` and `assets/lists/` are **inputs** — hand-copied from the pinned revision.
`ir/` is a **derived artifact** and is regenerated, never hand-edited: `zapret-pack-check` compares it
against a fresh build in both directions, so a stale file fails the check rather than misleading a
reader.

## `presets/flowseal/` — the 19 allowlisted presets

Every `general*` preset of the pinned revision that the handbook's MVP criterion selects: no `game
filter` in the name, no version number in the name. Two further candidates are excluded by that same
criterion — `general ALT9 1.9.4.txt` and `general ALT9 1.9.5.txt` carry versions in their names.

The only normalisation applied is CRLF → LF, **plus the corrections in the table below**. No other
flag was reordered, renamed or dropped.

### The corrections

Six presets are not byte-for-byte what `7d5aec1` ships. Every one of them was measured through a
container exit before and after the change, and every one of them measured `harmful 0/9` before and
answered `google 200` after (`docs/iteration_reports/nekotui-rs-iteration-70-report.md` §20,
`ADR-0199`).

**Two shapes, one cause each.**

`general ALT11` and `general FAKE TLS AUTO ALT3` put `repeats=8:tcp_ts=-600000` on six `multisplit`
steps. `multisplit` transmits the **real** payload, and it calls `rawsend_payload_segmented` with no
options argument, so `rawsend_dissect_segmented` hands it the whole `desync_opts()` fooling set
(`lua/zapret-antidpi.lua:483`, `lua/zapret-lib.lua:1233`). The real ClientHello therefore went out
with a rewritten timestamp, eight times. Only `:tcp_ts=-600000` was removed: `repeats` on a real step
measured harmless both here (`google 200` three times with `repeats=8` kept) and in
`general FAKE TLS AUTO ALT2`, which carries `repeats=8` on six `multisplit` steps and measures
`reachable 9/9`. `fakedsplit` is the shape the engine documents — it passes an explicit `opts_orig`
and its own comment says «do not apply fooling to original parts except tcp_ts_up»
(`lua/zapret-antidpi.lua:826`), and `hostfakesplit` says «FOOLING AND REPEATS APPLIED ONLY TO FAKES»
(`:699`).

`general FAKE TLS AUTO v2` had the same shape on `multidisorder`, with `tcp_ack=-66000` instead of
`tcp_ts`. A forged acknowledgement on a real segment is answered with a reset, so `:tcp_ack=-66000`
was removed and `tcp_ts_up:repeats=11` kept — measured `google 200` three times. The twelve `fake`
steps still carry `tcp_ack=-66000:tcp_ts_up`, which is the earlier correction and rule **P2**.

`general ALT8`, `general FAKE TLS AUTO ALT` and `general SIMPLE FAKE ALT` carried `tcp_seq=2` on
`fake` (and `fakedsplit`) steps; all three now carry `tcp_seq=1000`. This one is not an engine
contract but TCP's: the receiver keeps whichever segment arrives first, so a fake shifted by two
bytes overlaps the real payload by all but two and **is** the payload — the server reads a TLS record
whose length field is off by two and resets the connection. The corpus contains both values and both
outcomes: every preset using `2` measured `harmful`, every preset using `1000` (`general ALT4`,
`general FAKE TLS AUTO ALT2`) measured `reachable 9/9`.

| File | Bytes | sha256 |
|---|---|---|
| `general ALT11.txt` (corrected) | 5206 | `32149336bad9bb9aa02df781b6d0b88d5b79a9c11900dd0bd798bfc1b6597c13` |
| `general ALT8.txt` (corrected) | 4638 | `ec7d81eff301ab3e99fb74bd8422f8be2532711e8e8ff5dc90cf152bff8b4486` |
| `general FAKE TLS AUTO ALT.txt` (corrected) | 5095 | `62f4b4e0e6b5cca4f756f99bb29810214e0c8342091b1a959127100fcd558a84` |
| `general FAKE TLS AUTO ALT3.txt` (corrected) | 5254 | `b45eac25f8cdf684660a5f158cd6513a390590eaecc9b59ffdb7f9327dd473e0` |
| `general FAKE TLS AUTO v2.txt` (corrected twice) | 5263 | `63d1a6e7b02b1e2073caea90156a567ea3771ddbf7f57d1e800430596ad323f2` |
| `general SIMPLE FAKE ALT.txt` (corrected) | 4507 | `d039ecd7e6740932b0213ca36368f05bdac9eb23cf87b767d00359fdd4ced324` |

`scripts/zapret-z2-port-lint.py` rules **P5** and **P6** refuse both shapes, including one arriving
from a future re-vendor. Rule **P2** refuses the earlier one.

The table below records the digests of the **pinned revision**, so the six corrected files' rows are
superseded by the ones above; everything else is byte-for-byte what `7d5aec1` ships.

| File | Bytes | sha256 |
|---|---|---|
| `general ALT.txt` | 5104 | `41fd84e83493727a476119b8c62073830d9a732daf107dfc582d20f58e4cee5e` |
| `general ALT10.txt` | 4438 | `378fc4352d0f27754f055fed7ffa056f101f9893eeb12c374dbe355cdb753745` |
| `general ALT11.txt` | 5296 | `d132f9c32643f9e1cffb2fa0f1bec21db6787763bfeae70beecc635357f3552c` |
| `general ALT2 + syndata.txt` | 5082 | `1d1c9ef5ef72adf176cdd0fef1b450c9fc53b1e13954133c83e4d0ddfe354a6b` |
| `general ALT2.txt` | 4634 | `9d43f55b1b512cfc3341c7c763cb2da89b17317a50a9a2befe0f78fabda5e074` |
| `general ALT3.txt` | 5981 | `55e6768db1fa732f3f5a13ab2fbf34b05100d70cf84c4858b3bb90257570cefe` |
| `general ALT4.txt` | 4996 | `0d5c8634f7cebe670441394f55f5187cbc91f661496c0ae0c5164a88cb8c07d9` |
| `general ALT5.txt` | 3699 | `bf4c2e98d437f1fa952f038f4e9362b83108530e3094acb2299803b992099213` |
| `general ALT6.txt` | 4661 | `94e982ee42ef5b487b6b610be4c2a492fe6c25c354de8f0632a1aec85e6d29f3` |
| `general ALT7.txt` | 4656 | `848c5eb7a2af6b05d024ded8ce87aabcd1043ae4a7737bb7654ae01640943aa8` |
| `general ALT8.txt` | 4617 | `b47c888b75ba84a8785f9032330c5f43311bc3b64c42fd90400a487c562e5484` |
| `general FAKE TLS AUTO ALT.txt` | 5059 | `111cf4e177402f49a10d2b1094679da290d18e6e228624da1a7a7571a9d7ad15` |
| `general FAKE TLS AUTO ALT2.txt` | 5241 | `62452a23812adfa19218f24c4b1811521957f7ac3e6e9a5208324e75634253ad` |
| `general FAKE TLS AUTO ALT3.txt` | 5344 | `7bda6d60a78b84411d8b7782577268c4b56f9ee36299383faa9e1eb54c88cbdf` |
| `general FAKE TLS AUTO v2.txt` | 5233 | `9550c97fa007f3a15bcc69bd501fdb9a885250fd6b3523b2802079c3f64f0a17` (superseded — see above) |
| `general FAKE TLS AUTO.txt` | 5665 | `a1aebcea40d0d5feabb314f574010c46928fe220e2755d88d04b11b82d3daa93` |
| `general SIMPLE FAKE ALT.txt` | 4489 | `7a646d7b9ae388e54785ba9fa53eb4d78b86799cee598df4216809dfba45e38b` |
| `general SIMPLE FAKE ALT2.txt` | 4922 | `951f31a2363643011ab1321b555be235a3f7203ddc1dacfbb0bbbfc63ce7537d` |
| `general SIMPLE FAKE.txt` | 4534 | `732d9dc79dd6866979154a3d84026a5aaba867fa4fcde1181b4fd29fcb9e1547` |

## `assets/bin/` — 52 payload files, 41 distinct digests, 30 354 bytes

Every blob these presets *declare* is here, not only the ones they open. That is deliberate: the
importer resolves declared blobs too (a declared blob becomes a `--blob=` line in the argv, which the
engine must be able to open), so a corpus missing a declaration would fail as a build error rather than
as an exclusion — which is the right failure, but a corpus that cannot build documents nothing.

**Eleven of the 52 are byte-identical aliases of another file.** That is upstream's own duplication:
the same fake payload is published under a descriptive name and a numbered one, and two numbered names
sometimes point at the same bytes. It is recorded because it is load-bearing: the pack carries one copy
per *digest* (41 payload lines for the 52 files; 59 asset lines in all, with the hostlists and ipsets),
and it is safe only because the install writes
`assets/<digest>` and the exit materialises every referenced *name* out of it. A change to that
addressing would silently break the aliases.

| File | Bytes | sha256 |
|---|---|---|
| `dtls_clienthello_w3_org.bin` | 226 | `5bacd8cb6bd451f2374e55bc066b632e3c88fb852e3a44f19e6246c04d127be5` |
| `fake_quic.bin` | 1200 | `a7341421e156184678f11b293fd8037fbc0a2dc46ef4168b4c976f754b1f85fb` |
| `fake_quic_1.bin` | 1200 | `a7341421e156184678f11b293fd8037fbc0a2dc46ef4168b4c976f754b1f85fb` |
| `fake_quic_2.bin` | 1200 | `f4589c57749f956bb30538197a521d7005f8b0a8723b4707e72405e51ddac50a` |
| `fake_quic_3.bin` | 1200 | `4a6f8a103646793bac9cdcfff9b0ed9f23ef3b43e588ac870c835d3f23fe6e28` |
| `fake_tls_1.bin` | 225 | `417486136b2938616e10b327df4a80d80ce5de479e535e024ee5a4b20a8b7699` |
| `fake_tls_2.bin` | 228 | `b20530263cf4b4ef7bfd1ecf1d071da8d74e839328bea67410dd81696c989e4c` |
| `fake_tls_3.bin` | 652 | `e5938780152169f720383f80eabb309e9477369b83b5ec40cc137c397f862cde` |
| `fake_tls_4.bin` | 314 | `a274651c7ee20c696b1454c25355f8c2a6c8116f7746b8686c932ff63893fdf8` |
| `fake_tls_5.bin` | 306 | `de66eca5d91ecfd12593cd83218d4aee33a04674c736be4bd7b3de9ad26ba3b3` |
| `fake_tls_6.bin` | 209 | `fc3d6b7ebfcc2c2ffa348737fac7ffaeb951d541806a5efdb518330b856dab8e` |
| `fake_tls_7.bin` | 226 | `364ecb8ff5c99d1ab84df16c02602e241e8d49416035d0b3afbbb4b441014543` |
| `fake_tls_8.bin` | 318 | `83ccbc02a89a4017ccdccbb66c1aad01a52c6db1644480977355a98e398cdb69` |
| `http_iana_org.bin` | 418 | `f77d1cdaff02b6311d4276eeb8479830ab777d8fce4a4b116135c7768f3a284a` |
| `quic_1.bin` | 1200 | `f4589c57749f956bb30538197a521d7005f8b0a8723b4707e72405e51ddac50a` |
| `quic_2.bin` | 136 | `e4d572e6bf6de04c648744cb7271644cb40fd6c79d718e911716d734cbb53841` |
| `quic_3.bin` | 1357 | `f86d488593a65132c10e7e5b5e02f32ff8e0862988b30bebc6a671c5380f3976` |
| `quic_4.bin` | 1200 | `0e53683f2408bab1f52bc3db10c11b3a2bf238f68db64f4d0ea8aff37e07a61d` |
| `quic_5.bin` | 1200 | `a7ea947b0efe4690b91f6180ff16c0f750443901f0f6310d94dca9f0b8606dac` |
| `quic_6.bin` | 1200 | `97f544d62aaa0d85db91dbb611a3e1782647dda243777417d57096ed7e668a1c` |
| `quic_7.bin` | 1200 | `4a6f8a103646793bac9cdcfff9b0ed9f23ef3b43e588ac870c835d3f23fe6e28` |
| `quic_initial_vk_com.bin` | 1357 | `f86d488593a65132c10e7e5b5e02f32ff8e0862988b30bebc6a671c5380f3976` |
| `quic_initial_www_google_com.bin` | 1200 | `f4589c57749f956bb30538197a521d7005f8b0a8723b4707e72405e51ddac50a` |
| `quic_test_00.bin` | 144 | `96032bf86c2cd113f793285516822702cab4f89cbd2b7356f9682843fbb5420e` |
| `stun.bin` | 100 | `9cd5469309780ca56c0bd97266524a48c7ee529d02c3179cfecb20b260a59641` |
| `syn_packet.bin` | 32 | `92b092ff4f9c18263ba17c108bf224f99ab6c8ede28353893504937a28dc161a` |
| `tls_clienthello_1.bin` | 517 | `072a353ff8a71f44d8075ed785b18132c9a1d8d70d6db9d18485c58ea799ae4d` |
| `tls_clienthello_2.bin` | 652 | `e5938780152169f720383f80eabb309e9477369b83b5ec40cc137c397f862cde` |
| `tls_clienthello_2n.bin` | 681 | `936c2bee4cfb80aa3c426b2dcbcc834b3fbcd1adb17172959dc569c73a14275c` |
| `tls_clienthello_3.bin` | 517 | `9db8772636bb332f1970e8767bc7d628bfa640714bd0b7e699fbe92d559e666e` |
| `tls_clienthello_4.bin` | 517 | `d6d63c53bc0e1d97e913a43fc4db34f6558bb807228bf6100e3b6863f0720404` |
| `tls_clienthello_4pda_to.bin` | 284 | `eefeaf09dde8d69b1f176212541f63c68b314a33a335eced99a8a29f17254da8` |
| `tls_clienthello_5.bin` | 209 | `fc3d6b7ebfcc2c2ffa348737fac7ffaeb951d541806a5efdb518330b856dab8e` |
| `tls_clienthello_6.bin` | 208 | `b16bd9b1aa82f3fb0b81fe4856c67e9b301834e8c2db6e55ef4b92712c4544be` |
| `tls_clienthello_7.bin` | 306 | `42fda11a366a5a47b27a4567f588e62deec67c502e53445e970f8bab7dd77355` |
| `tls_clienthello_8.bin` | 280 | `901bab626e0cb8846b3bac443939b6b99bab0c5fd2211040bd58174091e5537e` |
| `tls_clienthello_9.bin` | 721 | `aaaf593606c285662286c1eef9a7d73a8ea310268c314108d61f4a58b386ced8` |
| `tls_clienthello_10.bin` | 305 | `ecabfe2280b3291acc6774d34bd1dbe7e307e8b80e4fb2cfd7f033c6316df771` |
| `tls_clienthello_11.bin` | 286 | `70d12b145219e8252aca422dfd4ea6214cec6ce9dbda911a3cf31aba1e437681` |
| `tls_clienthello_12.bin` | 289 | `0f44d524ed295e7df3ba9cae1dda7f43701dde30c98347e4cbd3dd04d05152a3` |
| `tls_clienthello_13.bin` | 300 | `b60f50c804baeefdfc711f658c1acf8c79e1b7da9a4505ce67208bdd4240869d` |
| `tls_clienthello_14.bin` | 228 | `72c0bbc8d02077e28f8b41574a0673ebbdcfb4a86274c3468160b11a320e17d1` |
| `tls_clienthello_17.bin` | 309 | `7c120e7191dab6264c8fd10f227d3a87e1d5194e530907c8f82453f4c89fcb19` |
| `tls_clienthello_18.bin` | 226 | `364ecb8ff5c99d1ab84df16c02602e241e8d49416035d0b3afbbb4b441014543` |
| `tls_clienthello_chat_deepseek_com.bin` | 517 | `713112c4ef1de109cb86b1d247f0b950e6a2d317cae033ec7ca5ef2e493a5722` |
| `tls_clienthello_gosuslugi_ru.bin` | 517 | `ec581c9877ebc4b69e6cdab48f46e0f7b0eeb67c5fefe849f21525faa1ff4f74` |
| `tls_clienthello_iana_org.bin` | 517 | `9db8772636bb332f1970e8767bc7d628bfa640714bd0b7e699fbe92d559e666e` |
| `tls_clienthello_max_ru.bin` | 193 | `741bf7660081fe572f93582735d2c36ffbb93a0e59ff8bd7a6bced05ca8ade49` |
| `tls_clienthello_sberbank_ru.bin` | 517 | `d10110e695ec16cdbed292cfbba3e779b8f08acb92bfa1023ad56a8cccd3aae6` |
| `tls_clienthello_vk_com.bin` | 517 | `d6d63c53bc0e1d97e913a43fc4db34f6558bb807228bf6100e3b6863f0720404` |
| `tls_clienthello_vk_com_kyber.bin` | 1812 | `b930e34be4a0f7fe388d4cb9886838f9a7b68fd62d3461629885e4cefcfe3805` |
| `tls_clienthello_www_google_com.bin` | 681 | `936c2bee4cfb80aa3c426b2dcbcc834b3fbcd1adb17172959dc569c73a14275c` |

### The aliases

| Digest | Files |
|---|---|
| `a7341421…` | `fake_quic.bin`, `fake_quic_1.bin` |
| `f4589c57…` | `fake_quic_2.bin`, `quic_1.bin`, `quic_initial_www_google_com.bin` |
| `4a6f8a10…` | `fake_quic_3.bin`, `quic_7.bin` |
| `e5938780…` | `fake_tls_3.bin`, `tls_clienthello_2.bin` |
| `fc3d6b7e…` | `fake_tls_6.bin`, `tls_clienthello_5.bin` |
| `364ecb8f…` | `fake_tls_7.bin`, `tls_clienthello_18.bin` |
| `936c2bee…` | `tls_clienthello_2n.bin`, `tls_clienthello_www_google_com.bin` |
| `9db87726…` | `tls_clienthello_3.bin`, `tls_clienthello_iana_org.bin` |
| `d6d63c53…` | `tls_clienthello_4.bin`, `tls_clienthello_vk_com.bin` |
| `f86d4885…` | `quic_3.bin`, `quic_initial_vk_com.bin` |

## `assets/lists/` — 18 list files, 247 218 bytes

Only the lists the presets reference. Every one resolves inside the pinned revision's own `lists/`, so
the corpus needs no third-party download — unlike the ZapretGUI corpus, whose missing lists are the
whole reason for the pivot above.

| File | Bytes | sha256 |
|---|---|---|
| `discord.txt` | 713 | `f5e85dca3c96cbe4488fecd240e70637ac9b32a553456a94c4560c4d136af421` |
| `facebook.txt` | 45 | `6cf15ee01f5c337cc2989cacacee20556de7c5939d79b6213db9b8c14ce65ff2` |
| `instagram.txt` | 31 | `faf28dd94ce5ff5524856cc849e0b2bb756a356c2e2310317e8daf5df2eb2176` |
| `ipset-all.txt` | 238929 | `47bddd7ceb076f3434552d9ccc5a1288a4b638c1d0a9227f3e257df7ca276c96` |
| `ipset-dns.txt` | 309 | `f0c2c764c7b59fb38ea7d61b6bbfb8f56f42bb51b588cfd23dfb5a35ec45640e` |
| `ipset-exclude.txt` | 135 | `96c03954012765ce4ab03b9c30f29ab1ca1b698c6752224d03828e6d182eb0fc` |
| `itch.txt` | 80 | `18a8c7f8a3ff0ba9c644d4d0170a5a6ac6e5fc3d02956c9931171022d98b42ab` |
| `list-exclude.txt` | 300 | `6e753dca5b6d166d3456aa30e04c1b44852630f1a033e3561cc42fd69a48d254` |
| `list-general.txt` | 859 | `3e6bfce8e68832a24b80619d8635097b6f1afd981c1a242e505365d0b6e792c9` |
| `netrogat.txt` | 947 | `7fcd183c2acba9cc18274b97efb58bf7d877f29582b1ff1c65409f57d77c92cf` |
| `other.txt` | 2578 | `f40834b2fb129ac3480224355a2c2b9fb5fb57ce0ca64ce16c95934ddb2218cd` |
| `roblox.txt` | 1129 | `59178ce4746749b7d32d0ae665f6a70f161e2b15f5ca7a6e300d0d8e8448ca4d` |
| `rutor.txt` | 20 | `1b32d38ef68596fb3995c03339ad13858b8e02544ec5cb8cec34a2592683a126` |
| `rutracker.txt` | 217 | `e24f1b4b14300ed8ba88e02983d002176e4928e65c1ea30bb8a9473898e8f7ed` |
| `soundcloud.txt` | 394 | `3423487db01a26394ad2731fc98eb8f5180d9cc7f62bc2168eb4aa8dd94ccda1` |
| `twitter.txt` | 35 | `5451b7fd5de5a7d8087eabc21d5f4a3995da963e596303f9f427990c2728f432` |
| `whatsapp.txt` | 72 | `67008e166d59b9259d59d98ddf98205c7c1da97db55d1ce7cb1033a9e95f6a8c` |
| `youtube.txt` | 425 | `5d50a48a8d6289ba5c8a1b6418075c94cc6fa053732f7675e1e1ba1dbabd3bf2` |

## `ir/` — the golden IR

19 files, 552 020 bytes, `<slug>.json`, pretty-printed `ZapretStrategySpec` (handbook §6.3), in the
`<source>-<engine>-<name>` slug naming of `ADR-0081`.

This is what the handbook's Z2-3 pass criterion names as the middle of «пресет → IR JSON → argv»: the
parser produces these files, and Z2-4's compiler turns each one into an argv. Nothing here is
hand-written — `cargo run -p xtask -- zapret-pack` writes them next to the pack, and
`cargo run -p xtask -- zapret-pack-check` fails when one is missing, differs, or belongs to a slug the
pack no longer ships.

The strategy `id` inside each file is derived from the slug (SHA-256, first 16 bytes, stamped as a v8
UUID), not minted per run: a UUIDv7 would differ on every build and make the pack unreproducible for a
reason no reviewer could see in a diff.

`pack_id` is in **every** strategy's `provenance`, so bumping it (step 5 below) rewrites all 19 golden
files even when only one preset's bytes changed. That is expected. Each of the three packs has its own
`pack_id`, curated allowlist and IR directory — `curated.toml`/`ir/`/`pack-v1.jsonl.deflate`,
`curated-bobr.toml`/`ir-bobr/`/`bobr-v1.jsonl.deflate` and
`curated-zapretgui-z2.toml`/`ir-zapretgui/`/`zapretgui-z2-v1.jsonl.deflate` — so a change to one never
requires rebuilding the other two. `zapret-pack-check` with the matching `--curated`/`--ir-dir`/`--out`
is what proves it.

## What is deliberately absent

* **`general ALT9 1.9.4/1.9.5`** and every non-`general*` preset of the revision — outside the MVP
  allowlist (`§2.1 Z6`). They stay in the upstream repository, not here.
* **The engine.** These are text and bytes; the `nfqws2` binary and its `lua/` are pinned in
  `upstream/zapret2.toml` and fetched by `xtask zapret-engine --family 2`.
* **The Lua modules `custom_funcs.lua`, `zapret-multishake.lua`, `fakemultisplit.lua` and
  `fakemultidisorder.lua`.** They belong to other corpora (ZapretGUI's installer, netzapret), and a
  strategy that needs one is refused by G2 rather than shipped. No preset in `presets/flowseal/` needs
  any of them.

## Refreshing

There is no recipe and the deferral is deliberate, exactly as in `fixtures/zapret/README.md`: a refresh
is a pin-bump tool whose value only materialises when the pin moves, and its acceptance test would be
that refreshing at the current pin is a byte-for-byte no-op.

To refresh by hand:

1. Check out the candidate revision of `zapret2-youtube-discord` and re-copy the `general*` presets that
   pass the MVP criterion into `presets/flowseal/`, CRLF → LF only.
2. Run `scripts/zapret-z2-port-lint.py` over the copy **before** anything else. It enforces the four
   structural rules of `docs/zapret-z1-to-z2-adaptation.md` §6 (no zapret1 flag, `tcp_ts_up` on every
   forged ack, every `blob=` resolves, `zapret-lib` first). A rule that fires is either a port to
   correct — as `general FAKE TLS AUTO v2` was — or a correction in the table above that upstream has
   since made itself, in which case the local edit and its row both go.
3. Re-copy every blob those presets declare into `assets/bin/` and every list they reference into
   `assets/lists/`, keeping upstream's own file names.
4. Update `upstream/zapret2-youtube-discord.toml` (`revision`, and `version` for the reader) and the
   digest tables in this file.
5. Update `packaging/zapret-pack/curated.toml`: one `[[strategy]]` per preset, `sort` inside the
   `flowseal-z2` band, with the slug `<source>-<engine>-<name>` and nothing else in it. Bump `pack_id`
   if the bytes change, or an install will report the previous content as unchanged. Only **this**
   pack moves: only `pack-v1.jsonl.deflate` is embedded in the binary (`include_bytes!` in
   `neko-control/src/zapret.rs`), so only it needs a binary rebuild after step 6.
6. Run `cargo run -p xtask -- zapret-pack`, then `cargo run -p xtask -- zapret-pack-check`, then
   `cargo test -p neko-import -p neko-control`. Commit the pack, the golden IR and the fixtures
   together: the check fails if any of them is stale, which is the point.
