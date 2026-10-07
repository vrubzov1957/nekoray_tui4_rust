# zapret golden fixtures

Test data for the zapret strategy track (`neko-import::zapret` and
`neko-runtime::zapret::compiler`). Committed to the repository on purpose: `cargo test` must never
reach the network (handbook §19).

## Provenance

| Source | Pin | Licence |
|---|---|---|
| [`Flowseal/zapret-discord-youtube`](https://github.com/Flowseal/zapret-discord-youtube) | tag `1.10.3` | MIT (see `LICENSES/`) |
| [`Flowseal/zapret-discord-youtube`](https://github.com/Flowseal/zapret-discord-youtube) | commit `3b6023c` | MIT (see `LICENSES/`) |
| [`naladwepo/zapret-for-mac`](https://github.com/naladwepo/zapret-for-mac) | tag `v0.2.0` | MIT (see `LICENSES/`) |
| ZapretGUI `21.1.1.7` | **no commit** — extracted installer, archive sha256 `5886b287…` | MIT (see `LICENSES/zapretgui.txt`) |

The first and third pins are the ones fixed by handbook §1 п.10. `bat/` and `assets/` come from the
first pin and are the input to `neko-import::zapret::batconv`; `toml/` comes from the third and is the
expected output of `neko-runtime::zapret::compiler::to_toml`.

**The fourth row has no commit to point at, and that is deliberate.** `profile/` and eight of the
`assets/` files came out of `Zapret2Setup_21_1_1_7.exe`, a Windows installer — not a git checkout — so
the pin is the archive's own sha256 plus the extraction date, recorded in full in
`upstream/zapretgui.toml`. The same rule governs every exe-sourced input: an installer is pinned by
digest, a repository by commit, and neither is ever spelled as the other.

**Which inputs a script may fetch, and which are copied by hand.** An input that exists in a public git
repository is copied by a script and pinned by commit; an input that exists **only** inside the installer
is copied into this tree by hand and recorded as installer-extracted. Three of the `assets/` files —
`dtls_clienthello_w3_org.bin`, `discord.txt`, `russia-blacklist.txt` — are in the second category:
Flowseal's public repository ships neither of the two lists nor the blob, so there is no script that could
fetch them. The distinction is the point of the pin: a commit can be re-read forever, an archive cannot.

**The second pin is not in the handbook, and it is the one that makes the golden test possible.**
`zapret-for-mac` `v0.2.0` does not record which Flowseal revision it converted, and tag `1.10.3` is not
it: upstream's own `cmd/batconv` cannot even parse the `1.10.3` corpus, because `a588c78` introduced
`--dpi-desync-fake-unknown` and the reference converter has no `case` for it. Running that same
unmodified converter over the tree at `3b6023c` — the parent of `a588c78` — reproduces all 21 published
documents exactly. `bat-parity/` is that revision, and it is the corpus the parity test compares
exhaustively. See `docs/architecture/zapret-bootstrap-z2.md` §4.

## Which fixture pairs with which

The corpora are not the same strategy set, and every difference is load-bearing:

| | Count | Meaning |
|---|---|---|
| `bat-parity/` ↔ `toml/` | 20 of 21 | the exhaustive golden comparison; the one exception is the deliberate `!` deviation in §5 of the Z2 record |
| `bat/` ↔ `toml/` | 18 of 22 | the corpus the product ships; three strategies are Flowseal input drift after `3b6023c`, and the drifted leaves are pinned by path in the test |
| `bat/` only — `general-alt13` | 1 | added after `3b6023c`, so no published TOML exists; the criterion is only "reasonable TOML": it must compile and pass the schema-key guard |
| `toml/` only — `cloud-gaming` | 1 | hand-authored upstream, with no `.bat` to convert from, so it is outside the compiler's scope |
| `profile/` | 2 | the second z1 **input** format (see below), grouped one directory per supplier; no published TOML exists, so the criterion is only "converts faithfully and passes the schema-key guard" |

## `bat/` — normalized Flowseal `.bat` files at tag `1.10.3`

All 22 `general*.bat` files from the pinned tag. The only normalisation applied was rewriting CRLF
line endings as LF; no flag was reordered, renamed or dropped, so the converter is exercised against
the upstream command line exactly as published. Each file carries its own provenance header comment
(`::` lines, which the batch parser ignores), and the digest table below records it.

Coverage of the corpus matters: it is what proved that IR v1's payload model was incomplete (see
`docs/architecture/zapret-bootstrap-z1.md`), and it is the corpus the product actually converts.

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

## `bat-parity/` — the Flowseal revision the published TOMLs came from

The same 21 `general*.bat` files at commit `3b6023c`, normalised the same way (CRLF→LF only, plus a `::`
provenance header naming the commit instead of the tag). This is the matched pair for `toml/`, so it is
the corpus `the_parity_corpus_reproduces_the_published_documents` iterates exhaustively.

It is committed in addition to `bat/` rather than instead of it, because the two corpora answer
different questions: `bat-parity/` answers "does our compiler agree with the reference converter", and
`bat/` answers "does the product compile what it actually ships". Collapsing them would make one of
those questions unanswerable.

| File | sha256 |
|---|---|
| `general-alt.bat` | `8a07b0fcf51b3d358cc74c557cb5d437c0b35257e9daaa4e13333f7741152cfd` |
| `general-alt10.bat` | `b24a251781987795049f851b7a9d4d7d28ccd3599f4b2a6f3b03ac49ea652df7` |
| `general-alt11.bat` | `e97c2b1a85c6b7d411498a17530d70671b4ce3748fbac3cef90a51874735576b` |
| `general-alt12.bat` | `f9bd9c417437e300a5387b45c1799ea94c75c45d84ed4689ae0c35b8bcdc9abc` |
| `general-alt2.bat` | `3c1aedc41fc77b85211f886551c514ca682cba3337cd00d2071d702e3dd3d031` |
| `general-alt3.bat` | `4cb4a8968dc92f477b0959dc1715fae9f5944d6e403da629216261d9c21889e8` |
| `general-alt4.bat` | `f6d64e6038d1743e86162d8f01658df1f69d2c53fa4d10d1e6369f8436a4219b` |
| `general-alt5.bat` | `243cf8a6a821ebe8313800b8e4a5f3cb362527a916ab16a5c21c1a5b487f7dc5` |
| `general-alt6.bat` | `add7d58ef2cf95feeb7585ee4d102811c6c91f97cc36e39c66e0684c4834dfab` |
| `general-alt7.bat` | `9be3710476e66ec0d4d41e7b451b02363ea81dff14d5bc25bce9e4014351dd1c` |
| `general-alt8.bat` | `304a38605427ced4500e4b2f55405adf6b21033f37ac16869ce9baa026152b91` |
| `general-alt9.bat` | `30376a5e775b09bfe763079b1e6b232de4182d3faaf129b2052bb1176abd1937` |
| `general-exp.bat` | `c31f644beec19590259f35a988d9814f8bf555e08e650c7e6fa638a17b8cdbd4` |
| `general-fake-tls-auto-alt.bat` | `290f22d36ea8c5b09784835f418acb02096d57b106efba87a671c378c623ac89` |
| `general-fake-tls-auto-alt2.bat` | `0eae6bb86bd6168402f6f5f19cc5be86aad0231c3a280dc6892d442690a3150f` |
| `general-fake-tls-auto-alt3.bat` | `3a422c32df9b4f62d86bce6211c0bea349a02f87c945f52cb2fb646876650ec8` |
| `general-fake-tls-auto.bat` | `47e760149754e5791518f10c42af395977c310dd650f2359db86d687851d03b2` |
| `general-simple-fake-alt.bat` | `fa12026a853dbee97a029b4dc470bb7e5a2a1ae2aa429223fcf921572f7967a1` |
| `general-simple-fake-alt2.bat` | `4496a0075141873f49a96a7a79dd6f3edb364a80dd80072dd35979f01f14baf0` |
| `general-simple-fake.bat` | `4bf03561ee26cfbef0eafc2c683c4e60a097d62b34ef2b10d578e5dbab2e32d6` |
| `general.bat` | `04e4e6f71b7f3662bfd278c6888c0979346ccca7bca4faf3c3d0ab35fa5565bc` |

## `toml/` — published `zapret-for-mac` strategy files

All 22 `strategies/*.toml` files from the pinned tag, with a `#` provenance header prepended. The
upstream body is byte-for-byte untouched: this is exactly what `zapretd` loads, and
`neko-runtime::zapret::compiler::to_toml` is compared against it structurally (the parsed TOML trees,
never the raw strings, per handbook §4 «Bootstrap Z2»), so formatting and key order are free but a
value difference is a failure.

The comparison runs against **both** `.bat` corpora: exhaustively against `bat-parity/` — the revision
these files were generated from, where the only permitted difference is the deliberate `!` one — and
against `bat/` with a table of Flowseal's post-`3b6023c` edits pinned by path. See the Z2 record §4.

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

The `bin/*.bin` payload templates and `lists/*.txt` domain/address lists the strategies name, copied
verbatim from the upstream trees. Sixteen of them come from the Flowseal and `zapret-for-mac` trees and
are tiny — 11 632 bytes together — which is why they are committed rather than synthesised: the
converter's `AssetRef` carries a real SHA-256, and the golden tests assert digests computed over the real
published bytes.

Eight more were added in iteration 31, for the ZapretGUI `21.1.1.7` corpus in `profile/`. They are **not**
small — `cloudflare-ipset.txt` alone is 121 333 bytes and `russia-blacklist.txt` is 1 773 215 — and they
are the reason the z1 candidates that survive the gate funnel can be converted at all. They are committed
for the same reason as the rest: the digest is asserted, so a synthetic stand-in would prove nothing.

Three of the eight exist **only inside the installer** and are therefore copied by hand rather than by a
script (see "Refreshing"): `dtls_clienthello_w3_org.bin`, `discord.txt` and `russia-blacklist.txt`. All
three are named by `discord_voice_dtls.txt`, and none of them is in Flowseal's public repository — its
`lists/` holds six files and none is `russia-blacklist.txt` or `discord.txt`, and its `bin/` holds only
Windows-oriented files (`winws.exe`, `WinDivert*`, `cygwin1.dll`). `russia-blacklist.txt` is by far the
largest file in this tree and is the price of that one preset; it is needed by the two `fake`-based TCP
profiles, not by the Discord-voice profile that makes the preset worth having.

Fifteen of the Flowseal-side names come from tag `1.10.3`. The sixteenth, `quic_initial_4pda.to.bin`,
exists only because the parity corpus needs it: `e5fde17` renamed it to `quic_initial_4pda_to.bin`
(underscore) after `3b6023c`, and only `general-exp.bat` references it — in the old spelling at `3b6023c`
and the new one at `1.10.3`. Both spellings are the same 1250 bytes, so the rename was name-only, and the
`general-exp` deviation in the Z2 test records exactly that.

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
| `cloudflare-ipset.txt` | `56986735403917c41509ccfb07e1d0640bfc3132add1845d8a70bce94d032cf1` | 121333 |
| `discord.txt` | `56f8707485b80e66e8f69041799771b94d53a80026bb3c1b65aa97b53e78d40d` | 672 |
| `dtls_clienthello_w3_org.bin` | `5bacd8cb6bd451f2374e55bc066b632e3c88fb852e3a44f19e6246c04d127be5` | 226 |
| `faceinsta.txt` | `de55901bfa80b91ea5d088506c8a448ab6310f273512cecd0031b1e8fdebc4a0` | 73 |
| `ipset-all.txt` | `19123a22bf1108815c07bda3cda8df282b30bd63e4939949928969c0fd195873` | 18 |
| `ipset-exclude.txt` | `96c03954012765ce4ab03b9c30f29ab1ca1b698c6752224d03828e6d182eb0fc` | 135 |
| `ipset-youtube.txt` | `3a0a0e35ee363c0b2c5d5129469600ef7ff9b12aa52521b822cedeabeca6ea25` | 235 |
| `list-exclude.txt` | `c5eaabb284d9e5c11340454c0d11776f8b62f519e4d71e41254f757de7bbc0d0` | 1716 |
| `list-general.txt` | `9ff3ae9e4bf0edbcf8fecb1bba7aac951aace2036cdb732ec3ef65dfc6db443b` | 1067 |
| `list-google.txt` | `4104b8f5119f76a3642e3176987bbcf817d98daa4899a7ecf9ee2c254958e33b` | 453 |
| `quic_initial_4pda.to.bin` | `e065870cb0d13152e6132807bbf42218a9e7cd8d96f5602b61674cc540f3a56e` | 1250 |
| `quic_initial_4pda_to.bin` | `e065870cb0d13152e6132807bbf42218a9e7cd8d96f5602b61674cc540f3a56e` | 1250 |
| `quic_initial_www_google_com.bin` | `f4589c57749f956bb30538197a521d7005f8b0a8723b4707e72405e51ddac50a` | 1200 |
| `russia-blacklist.txt` | `c2e4a7390c3b2a0194750ac2dd7567b168107074453711af56bc6d61f22b560b` | 1773215 |
| `stun.bin` | `9cd5469309780ca56c0bd97266524a48c7ee529d02c3179cfecb20b260a59641` | 100 |
| `stun2.bin` | `b7c2497496039c541f7337ac8536813f0a1cf52363ab2faa5213b7816d458813` | 120 |
| `tls_clienthello_11.bin` | `70d12b145219e8252aca422dfd4ea6214cec6ce9dbda911a3cf31aba1e437681` | 286 |
| `tls_clienthello_4pda_to.bin` | `eefeaf09dde8d69b1f176212541f63c68b314a33a335eced99a8a29f17254da8` | 284 |
| `tls_clienthello_max_ru.bin` | `4ee0870abe0a0128600b0095189987ba1d210dae8bf963bc725aff49cf922624` | 664 |
| `tls_clienthello_sochi_park.bin` | `ad552922acfe029521da884ea29f4bb28bb6bdcee9b1a70b46adbfd266c11d4d` | 244 |
| `tls_clienthello_www_google_com.bin` | `936c2bee4cfb80aa3c426b2dcbcc834b3fbcd1adb17172959dc569c73a14275c` | 681 |
| `youtube.txt` | `5d50a48a8d6289ba5c8a1b6418075c94cc6fa053732f7675e1e1ba1dbabd3bf2` | 425 |

## `profile/` — focused nfqws1 fixtures from the ZapretGUI installer

Two focused presets, in the **second** z1 input format, grouped into one directory per supplier. The
complete 149-file installer corpus is in `corpus/winws1/` below and is imported by the production
`import-suppliers` command in one batch.

`batconv`'s original lexer reads Flowseal `.bat` files — a Windows command line with quotes, `^`
continuations and `%VAR%` expansion. ZapretGUI ships its nfqws1 strategies as plain `.txt` profiles
instead, where one trimmed line is one token and `#` starts a comment. `convert_profile` /
`tokenize_profile` read that format; both feed the same `parse_flags`, so the flag vocabulary is shared
and only the lexing differs.

### The directory *is* the supplier

```
profile/
  bolvan/    original_bolvan_v2_badsum_test.txt
  zapretgui/ discord_voice_dtls.txt
```

A profile carries no supplier field, and a naming convention would not survive a third supplier, so the
directory name is the statement and `import` is told what it is (`--supplier`). This is the same
convention the z2 pack uses (`FixturePresets::read_preset`), and `test_support::profile_supplier`
panics on an unknown directory rather than defaulting, so a new supplier cannot arrive silently.
`scripts/zapret-ctr.sh import-suppliers` imports the **raw corpus** by default and falls back to these
directories when given one explicitly; either way it runs after `pack-install`, so that Flowseal's z1
and z2 both come first in the catalog (ADR-0090). A mixed directory is handled in a single batch:
`--supplier` is the fallback and `--supplier-prefix PREFIX=SUPPLIER` decides per file, which is how the
nine `original_bolvan*` files of the flat installer corpus keep the `[bolvan]` bracket (ADR-0091).

### What the gate funnel actually yielded

Of the 149 z1 presets in the installer, **24** get past G1 (every flag understood), **65** get past G4
(the capture window is within the 10 000-port cap), and **3** get past both:

| Preset | Outcome | Why |
|---|---|---|
| `original_bolvan_v2_badsum_test` | **vendored** | 1 new recipe — `multidisorder` \| `multisplit`, the recorded tunnel-safe split — plus the `--dup=2 --dup-cutoff=n3` layer |
| `discord_voice_dtls` | **vendored** | 1 new recipe — `fake,tamper` on UDP 50000–50099, the Discord-voice gap |
| `original_bolvan_v2_badsum_6` | **excluded** | **0 new recipes.** Its single profile is `fake,multidisorder` with `--dpi-desync-fake-tls-mod=rnd,dupsid,sni=www.google.com`, a combination this corpus already uses 22 times |

Novelty is measured per **recipe** — the `--dpi-desync` tuple — not per preset, which matters: a preset
is only worth adding if it contributes at least one recipe the catalog does not already carry. The other
three profiles of `discord_voice_dtls` are duplicates of coverage we have; the one that earns the preset
its place is the Discord-voice profile, and that one needs no asset at all.

Note what the presets' own `# Description:` header says: `Imported from bat/discord_voice_dtls.txt`.
These are not hand-authored profiles — ZapretGUI produced them by converting a `.bat` of the same name,
which is why the two formats share a vocabulary at all.

The format has a **continuation rule**, and it is the engine's rather than ours: `nfqws` reads a
profile by joining every line with a space and word-expanding the result (`config_from_file`,
`nfq/nfqws.c`), so a value written across lines is one argument list and an option may take its value
from the next line. Nine corpus files use that shape — the `--ipset-exclude-ip=1.1.1.1,` block in the
five `YTDisBystro_31_*` presets, and `--wssize` / `1:6` in the two `*wssize` presets — and the reader
rejoins them. A line that starts with one dash is the same long option (`getopt_long_only`), which is
what `original_bolvan_v2_badsum_lite.txt`'s `-dpi-desync-fake-tls=` is; and a line that continues
nothing is still reported by name rather than guessed at. See `ADR-0091`.

| File | Preset name | sha256 | Bytes |
|---|---|---|---|
| `bolvan/original_bolvan_v2_badsum_test.txt` | `original_bolvan_v2_badsum_test` | `f4129039a75e6debaaeb73bad591d96c2738a4df7555eb80f14a3c68563570fb` | 1164 |
| `zapretgui/discord_voice_dtls.txt` | `discord_voice_dtls` | `caf4c30e44de6ff6cf79e6bfa1aafe208cebfb53ddcb78c69b8f59b0cf6bdcec` | 1468 |

## Complete installer corpus — source material, not an automatic catalog import

The maintainer asked for the whole installer payload, not just the handful of candidates that pass the
IR gates. `scripts/zapret-vendor-copy.py` copies the complete non-Windows corpus from an unpacked
`exe_Zapret/Stable/` tree:

| Tree | Installer input | Repository destination | Result |
|---|---:|---|---:|
| payloads | `bin/` — 94 files / 380 KB | `fixtures/zapret/assets/` and `fixtures/zapret2/assets/bin/` | copied; `.exe`, `.dll`, `.sys`, `.py` skipped as Windows/tooling files |
| lists | `lists/base/` — 127 files / 2.7 MB | `fixtures/zapret/assets/` and `fixtures/zapret2/assets/lists/` | copied; `lists/user/` is empty and remains user-owned |
| Lua | `lua/` — 27 files / 728 KB | `fixtures/zapret2/lua/` | copied wholesale for future G2/Lua-index work |
| z1 source corpus | `presets/winws1_builtin/` — 149 profiles | `fixtures/zapret/corpus/winws1/` | all 149 are attempted by `import-suppliers` **in one batch**, and all 149 convert (`ADR-0091`) |
| z2 source corpus | `presets/winws2_builtin/` — 107 profiles | `fixtures/zapret/corpus/winws2/` | all 107 are gate-scanned; 21 build, with 19 Flowseal pack rows + 2 ZapretGUI pack rows installed |

This distinction is deliberate: copying a preset file is not the same as claiming its flags are
representable in our IR, its assets resolve, its capture window is safe, or its recipe works through
our tunnel. `scripts/zapret-vendor-candidates.py` is the gate funnel that answers *what is worth
recommending*; `import-suppliers` converts all 149 z1 files in one batch and installs every one of
them, because a file that converts is a strategy the container can run — a different question from
whether it should be a default. `pack-install` installs Flowseal's z2 pack and
`pack-install-zapretgui` installs the separate two-entry ZapretGUI z2 pack. The raw corpus is retained
so a future IR/Lua change can be re-evaluated without re-extracting an installer.

The copy script is conflict-safe: an existing same-name file is skipped only when byte-identical; a
different digest is reported and the repository copy is kept. Eleven collisions were measured between
Flowseal and ZapretGUI, including the Sberbank payload name and shared lists. The Flowseal bytes remain
because their digests are already golden-tested; ZapretGUI's distinct bytes are still available in the
raw corpus and the conflict report records both hashes.

## Refreshing

This section is the detailed procedure for this corpus. `docs/upstream-pinning.md` is the runbook for
every third-party input at once — it is where to look when the question is "what else has to change",
and it records that `just upstream-check` does **not** cover this corpus, because the corpus is
committed test data rather than something `xtask` fetches.

**No recipe exists yet, and the deferral is deliberate.** Handbook §18 names `just zapret-golden-refresh`
(backed by an `xtask ZapretRefreshFixtures` command); it is not implemented, because a refresh is a
pin-bump tool whose value only materialises when a pin moves, and its acceptance test would be that
refreshing from the current pins is a byte-for-byte no-op. It is carried as Z4 work, together with the
digest tables below and the two count assertions in `crates/neko-runtime/tests/zapret_toml_golden.rs`
that a refresh would have to rewrite. Nothing in the test suite downloads anything, so a stale corpus
fails loudly rather than silently.

To refresh by hand:

1. Check out the candidate Flowseal revision and run upstream's own `cmd/batconv` over its `general*.bat`
   files. Compare the result against the `toml/` you intend to ship. If it does not reproduce them, you
   have the wrong revision — go to step 1 with another one, do not relax the parity test.
2. Re-copy `bat-parity/` from that revision: CRLF→LF only, and rewrite the `:: Commit:` line of the
   provenance header. Do not reorder, rename or drop a flag.
3. Re-copy `bat/` from the tag the handbook pins, rewriting the `:: File:`/tag header the same way.
4. Re-copy `toml/` from the `zapret-for-mac` tag, prepending the `#` provenance header. The upstream body
   must stay byte-for-byte untouched.
5. Re-copy `assets/` and rewrite every digest table in this file and the two count assertions in
   `crates/neko-runtime/tests/zapret_toml_golden.rs`.
6. For the ZapretGUI half, re-extract the installer and run
   `just zapret-vendor-copy source=/path/to/exe_Zapret/Stable`. The script copies all 94 payloads,
   127 base lists, 27 Lua files and the 149/107 raw preset corpora; it never overwrites a conflict.
   Re-copy `profile/` only when the two accepted profiles change, then rewrite the digest tables here
   and update `upstream/zapretgui.toml` (archive sha256, version, extraction date). There is **no
   commit to bump** — see the provenance note above. A file whose digest is not the recorded one is
   not the tree these measurements were taken on.
7. Run `cargo test -p neko-runtime` and `cargo test -p neko-import`. A difference against a published
   document is a failure unless it is listed by path in the deviation tables, with its reason.
