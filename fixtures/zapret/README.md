# zapret golden fixtures

Test data for the zapret strategy track (`neko-import::zapret`, and later
`neko-runtime::zapret::compiler`). Committed to the repository on purpose: `cargo test` must never
reach the network (handbook §19).

## Provenance

| Source | Pin | Licence |
|---|---|---|
| [`Flowseal/zapret-discord-youtube`](https://github.com/Flowseal/zapret-discord-youtube) | tag `1.10.3` | MIT (see `LICENSES/`) |
| [`naladwepo/zapret-for-mac`](https://github.com/naladwepo/zapret-for-mac) | tag `v0.2.0` | MIT (see `LICENSES/`) |

Both pins are the ones fixed by handbook §1 п.10. `zapret-for-mac` data is not used yet: its
`strategies/*.toml` files become the second golden source in Bootstrap Z2/Z3.

## `bat/` — normalized Flowseal `.bat` files

All 22 `general*.bat` files from the pinned tag. The only normalisation applied was rewriting CRLF
line endings as LF; no flag was reordered, renamed or dropped, so the converter is exercised against
the upstream command line exactly as published. Each file carries its own provenance header comment
(`::` lines, which the batch parser ignores), and `fixtures/zapret/README.md` records the digest.

Coverage of the corpus matters: it is what proved that IR v1's payload model was incomplete (see
`docs/architecture/zapret-bootstrap-z1.md`), and it is the input the Z2 TOML golden test will
reuse.

| File | Upstream name | sha256 |
|---|---|---|
| `general-alt.bat` | `File:      general (ALT).bat` | `da47b485a4d524c74b3abe2d76dca6d90086c431b1915cbd63454ae286b7397d` |
| `general-alt10.bat` | `File:      general (ALT10).bat` | `c0d0dd7638d447c6ba5c93056689c04b37e68a3067736203cb8d8b79ffd70af6` |
| `general-alt11.bat` | `File:      general (ALT11).bat` | `37409e9ddedfbc43d975fd7fe3ce4fed943bba1a7426c5be14600fafcd804ad3` |
| `general-alt12.bat` | `File:      general (ALT12).bat` | `c2efbcf84dc36a4116328ddcc0c2d38a47ad3765812681584c2698250be01bbe` |
| `general-alt13.bat` | `File:      general (ALT13).bat` | `b12004b76ba69f179849bdcbca636b5aac4a6154c81a7a620a03875b4a2262b4` |
| `general-alt2.bat` | `File:      general (ALT2).bat` | `06068bcd299d211b4c3b2b71d9065f8727f419dca6067f058cb77b4b3f4146cc` |
| `general-alt3.bat` | `File:      general (ALT3).bat` | `a1e327337f8e00f78fa89ac0e7a0b5afd9fb36e0928a32b6bb2051c60c295493` |
| `general-alt4.bat` | `File:      general (ALT4).bat` | `f57e0612428a97d9ab6658a6c2e1ff1111dadff88206cdac36867779b4cceaa5` |
| `general-alt5.bat` | `File:      general (ALT5).bat` | `bd7ee034ce2c84a0601dd0d14fb930c7575aab2b5dfcf457ae5d19f6e1ca1e84` |
| `general-alt6.bat` | `File:      general (ALT6).bat` | `b50b697a0e613fc9d0e9ca5fba8debc9aba7701325ba37da8f4de45691792024` |
| `general-alt7.bat` | `File:      general (ALT7).bat` | `b76ab9ed15a8611e2c185fe294c432a47c5f82e4df3f060fe3ed16402c647301` |
| `general-alt8.bat` | `File:      general (ALT8).bat` | `fb723d449d87070b6f94a5817f1b9b4b8255785904df2477b61ba75ed77ff926` |
| `general-alt9.bat` | `File:      general (ALT9).bat` | `d9f71137262f5d41701bdf6b0c90128e4bc3d2e4d1d551f838c0b1a16addb009` |
| `general-exp.bat` | `File:      general (EXP).bat` | `2f5fd8a0884328ecae6d1006b6d4892f00d2b023a5e4eaaeb0283019aa78b74e` |
| `general-fake-tls-auto-alt.bat` | `File:      general (FAKE TLS AUTO ALT).bat` | `883c47331f6f9d096146a2a3a6d6ce79cbfb5f4d30761797dc7838d28432f444` |
| `general-fake-tls-auto-alt2.bat` | `File:      general (FAKE TLS AUTO ALT2).bat` | `a89c8276e8a8b9148a72c1a7925d0c702701ac723bbd8646f53784e17fa8f8d2` |
| `general-fake-tls-auto-alt3.bat` | `File:      general (FAKE TLS AUTO ALT3).bat` | `e5edf64d755bfa34f0aa1b6b8537b68995117653bf1d0c75c4e32fcd551b394f` |
| `general-fake-tls-auto.bat` | `File:      general (FAKE TLS AUTO).bat` | `8df97cc8459dc380fc44dd7ac89804027bc0b908f261b0c9fe92d6d54b8e91aa` |
| `general-simple-fake-alt.bat` | `File:      general (SIMPLE FAKE ALT).bat` | `041f140039bd6d670865c7e78877e0c76e7036e2908a3e941ddc3c1f8b33f1d5` |
| `general-simple-fake-alt2.bat` | `File:      general (SIMPLE FAKE ALT2).bat` | `a2d25288789c78bae6d83fdb7c29509e8f4d927a7e0b8aedcad3b343077fddf4` |
| `general-simple-fake.bat` | `File:      general (SIMPLE FAKE).bat` | `50f3bd60e494bf8a452f9290bac75ac056d8ed5a2f0f4e44e1aaebe1dc3c9c8c` |
| `general.bat` | `File:      general.bat` | `701df352a33bebfc523f334fb0e1810f43275035e03b41fb0c85bad70b85f972` |

## `assets/` — real payload blobs and list files

The `bin/*.bin` payload templates and `lists/*.txt` domain/address lists the 22 strategies name,
copied verbatim from the same tag. They are small (60 KiB in total), which is why they are committed
rather than synthesised: the converter's `AssetRef` carries a real SHA-256, and the golden tests
assert digests computed over the real published bytes.

Three names are deliberately **absent**: `list-general-user.txt`, `list-exclude-user.txt` and
`ipset-exclude-user.txt`. Upstream does not ship them — `service.bat load_user_lists` creates them as
empty files on first run, because they hold lists the *user* adds. Their absence is load-bearing test
data: it is what proves the converter reports an unresolved asset by name instead of quietly dropping
the reference. `neko-import::zapret::test_support` supplies them as empty blobs, mirroring
`service.bat`.

| File | sha256 | Bytes |
|---|---|---|
| `ACTIVE_DISCORD_UDP.bin` | `2fe18b3bd20807d36704d0b072092ee49ae84edca907a4420ab9a0f0f28fddcf` | 1200 |
| `ACTIVE_GAME_UDP.bin` | `e065870cb0d13152e6132807bbf42218a9e7cd8d96f5602b61674cc540f3a56e` | 1250 |
| `ipset-all.txt` | `19123a22bf1108815c07bda3cda8df282b30bd63e4939949928969c0fd195873` | 18 |
| `ipset-exclude.txt` | `96c03954012765ce4ab03b9c30f29ab1ca1b698c6752224d03828e6d182eb0fc` | 135 |
| `list-exclude.txt` | `c5eaabb284d9e5c11340454c0d11776f8b62f519e4d71e41254f757de7bbc0d0` | 1716 |
| `list-general.txt` | `9ff3ae9e4bf0edbcf8fecb1bba7aac951aace2036cdb732ec3ef65dfc6db443b` | 1067 |
| `list-google.txt` | `4104b8f5119f76a3642e3176987bbcf817d98daa4899a7ecf9ee2c254958e33b` | 453 |
| `quic_initial_4pda_to.bin` | `e065870cb0d13152e6132807bbf42218a9e7cd8d96f5602b61674cc540f3a56e` | 1250 |
| `quic_initial_www_google_com.bin` | `f4589c57749f956bb30538197a521d7005f8b0a8723b4707e72405e51ddac50a` | 1200 |
| `stun.bin` | `9cd5469309780ca56c0bd97266524a48c7ee529d02c3179cfecb20b260a59641` | 100 |
| `stun2.bin` | `b7c2497496039c541f7337ac8536813f0a1cf52363ab2faa5213b7816d458813` | 120 |
| `tls_clienthello_4pda_to.bin` | `eefeaf09dde8d69b1f176212541f63c68b314a33a335eced99a8a29f17254da8` | 284 |
| `tls_clienthello_max_ru.bin` | `4ee0870abe0a0128600b0095189987ba1d210dae8bf963bc725aff49cf922624` | 664 |
| `tls_clienthello_sochi_park.bin` | `ad552922acfe029521da884ea29f4bb28bb6bdcee9b1a70b46adbfd266c11d4d` | 244 |
| `tls_clienthello_www_google_com.bin` | `936c2bee4cfb80aa3c426b2dcbcc834b3fbcd1adb17172959dc569c73a14275c` | 681 |

## Refreshing

`just zapret-golden-refresh` (manual, rare — handbook §18) re-copies `bat/` and `assets/` from a
local checkout of the upstream repository and rewrites the digest tables above. Nothing in the test
suite downloads anything.
