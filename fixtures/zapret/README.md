# zapret golden fixtures

Test data for the zapret strategy track (`neko-import::zapret`, and later
`neko-runtime::zapret::compiler`). Committed to the repository on purpose: `cargo test` must never
reach the network (handbook §19).

## Provenance

| Source | Pin | Licence |
|---|---|---|
| [`Flowseal/zapret-discord-youtube`](https://github.com/Flowseal/zapret-discord-youtube) | tag `1.10.3` | MIT (see `LICENSES/`) |
| [`naladwepo/zapret-for-mac`](https://github.com/naladwepo/zapret-for-mac) | tag `v0.2.0` | MIT (see `LICENSES/`) |

Both pins are the ones fixed by handbook §1 п.10. `bat/` and `assets/` come from the first pin and are
the input to `neko-import::zapret::batconv`; `toml/` comes from the second and is the expected output of
`neko-runtime::zapret::compiler::to_toml`.

## Which fixture pairs with which

The two corpora are not the same 22 strategies, and the difference is load-bearing:

| | Count | Meaning |
|---|---|---|
| names in both `bat/` and `toml/` | 21 | the compiler is golden-compared against the published file |
| `bat/` only — `general-alt13` | 1 | no published TOML exists, so the criterion is only "reasonable TOML": it must compile and pass the schema-key guard |
| `toml/` only — `cloud-gaming` | 1 | hand-authored upstream, with no `.bat` to convert from, so it is outside the compiler's scope |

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

## `toml/` — published `zapret-for-mac` strategy files

All 22 `strategies/*.toml` files from the pinned tag, with a `#` provenance header prepended. The
upstream body is byte-for-byte untouched: this is exactly what `zapretd` loads, and
`neko-runtime::zapret::compiler::to_toml` is compared against it structurally (the parsed TOML trees,
never the raw strings, per handbook §4 «Bootstrap Z2»), so formatting and key order are free but a
value difference is a failure.

The header matters for a second reason: `zapretd`'s loader **hard-errors on any key its Go structs do
not declare** (`MetaData.Undecoded()` in `internal/strategy/load.go`), so these files also pin the
exact key vocabulary the compiler is allowed to emit. See `docs/architecture/zapret-bootstrap-z2.md`.

| File | Bytes (upstream body) | sha256 (committed file) |
|---|---|---|
| `cloud-gaming.toml` | 4188 | `93245475b6dbe3a9f3c3ad9dbcd369119265ac976d5f28ab8aa95d8fb1147730` |
| `general.toml` | 3365 | `5985a4eb91d85ad230d4866d1c59a63952c34cc99f25f266a01e782c6d97f8bb` |
| `general-alt.toml` | 4456 | `af4344248fcb35699f9db4d715f86b312b132c9b3b923ca3acb21f49f7e0f1a3` |
| `general-alt2.toml` | 3412 | `8f7330f5b96e40f23ab3476907232b01f14c1808b40dd614f966c054f24272c0` |
| `general-alt3.toml` | 3981 | `3e0a4678fdbc5b78e12a8bfa0af7d53d9fe695e6f3e1e14859bceb9170b43d48` |
| `general-alt4.toml` | 4370 | `709ebccc56b10e3378a34a655c91d9fb83314570ebe715e4eb325b8024a7b5de` |
| `general-alt5.toml` | 2371 | `228c2246d9d04e1ae3e596455c0cb3d10a6dec226048f551679f0a6d9935db12` |
| `general-alt6.toml` | 3412 | `79d89aa79e7867b2a43d4037e110c1888515549f78fccdf457c524286dc80105` |
| `general-alt7.toml` | 3284 | `48c9de813efa48efbf52b5c0b168507f5de1dc76d3ca037a61063871e57ca260` |
| `general-alt8.toml` | 3510 | `59defe0405c875d0430d0944e87686459b973df7a744be3ca2a66f8c2ebb9171` |
| `general-alt9.toml` | 3381 | `4a57c91bb0e1933a26e1bcaeb55d0a89d90fc5085967cbefdb126390789ca8dd` |
| `general-alt10.toml` | 3993 | `af78d3f3c83da82ec67f1e8f36df02dd76e23a4d96bb6e25724941f48202764d` |
| `general-alt11.toml` | 4535 | `b500ed1e445a23c2357503046bcaf9335d8b005dd3aca0a30e19787bf5323623` |
| `general-alt12.toml` | 4410 | `98a60edcfafc11d7180a190dd0fd812b18a6d3740f09061acebf9cfca78c4f8e` |
| `general-exp.toml` | 4269 | `1fb1dd393cd20c00c23a2583ea72b0cad48ae89e4741e79e5b11c50585843232` |
| `general-fake-tls-auto.toml` | 4533 | `f32bc227c6ae93e5b976b3cd317ba08b0dfea101b8bb01679996cd3fa061d12f` |
| `general-fake-tls-auto-alt.toml` | 4214 | `d6e181ac8aebd5a51d79df7d56f62d93d7db3d457ea62080548930fb89e901af` |
| `general-fake-tls-auto-alt2.toml` | 4318 | `8d858c7593e33811d9f5c3d105b88bceb082fce14c45e35d3f56d3fd2574118c` |
| `general-fake-tls-auto-alt3.toml` | 4158 | `3b0ec657fbc098fdf39b6d4f9a578e2c7787d0031a6b5d30517b5b4199c0d204` |
| `general-simple-fake.toml` | 4063 | `96d8ad0cf9ab27fd215999bfdb35c5dc2fecfcc1aeebc24b494325b28ae117c5` |
| `general-simple-fake-alt.toml` | 4204 | `aab4652adf95b7f2642df80a77ddaac68c1c9e72170e674c7eab0f732725d673` |
| `general-simple-fake-alt2.toml` | 4011 | `cfb02fa54fd3ea4b81923aaa419e321973b91f9955d6d4c9fbb8efc9182ebba0` |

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

`just zapret-golden-refresh` (manual, rare — handbook §18) re-copies `bat/`, `assets/` and `toml/` from
local checkouts of the upstream repositories and rewrites the digest tables above. Nothing in the test
suite downloads anything.
