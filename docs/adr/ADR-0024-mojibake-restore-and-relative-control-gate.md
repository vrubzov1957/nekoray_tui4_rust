# ADR-0024: Restore single-byte-decode mojibake, and make the control gate relative only

Status: Accepted
Date: 2026-09-18
Relates to: ADR-0022 (import hardening)

## Context

A subscription the user updates daily stopped importing with *"import source looks binary or uses an
unsupported text encoding"*. The file is 1,326,175 bytes and 4,784 entries (4,709 VLESS, 52
Shadowsocks, 11 Hysteria2, 7 VMess, 5 Trojan). It is **valid UTF-8** and its longest line is 1,836
bytes, so neither the encoding detector nor the overlong-line gate is at fault.

A statistical pass — streaming, never reading the file as one string — found the real shape:

- 2,366 characters in the C1 range (`U+0080..=U+009F`), grouped into 597 runs;
- **every one of them sits after the `#`**, i.e. inside the URI fragment, and none in the authority
  or query. They are cosmetic, never functional;
- 587 of 4,784 lines carry at least one, and the distinct characters are only `U+009F` (1,172),
  `U+0087` (1,150), `U+008C` (12), `U+0090` (12), `U+0092` (10) and `U+008E` (10).

Those six values are not arbitrary. They are the second and third bytes of four-byte UTF-8
sequences: `U+1F1F7` (`🇷`) is `F0 9F 87 B7`, and the observed run `ð` `U+009F` `U+0087` `·`
reassembles to exactly those bytes. The provider's pipeline had run UTF-8 through a **single-byte
(latin-1) decoder** and re-encoded the result as UTF-8, so each byte of every multi-byte sequence
survived as the character with the same code point. The damage is *baked into the file*, and it is
**exactly invertible**: map the run back to bytes and re-run the UTF-8 decoder.

So two independent defects were in play:

1. **The gate could not see past the damage.** `sanitize_or_reject_controls` allowed
   `max(chars / 4096, 32)` forbidden characters, which is 322 here, and the file has 2,366. The
   second, *relative* bound (`forbidden * 200 <= chars`, i.e. at most one damaged character per 200)
   already passed the file with a factor of 2.8 to spare. The absolute cap was the sole reason for
   the refusal, and it cannot express the property that matters: a provider that bakes a single-byte
   decode into a large list produces thousands of damaged characters while leaving the text 99.82%
   intact.
2. **The damage was never reversed.** ADR-0022 documented this exact artifact class as an
   observation ("C1 controls produced when emoji flags were round-tripped through a CP1251-ish
   decoder") and only sanitized it. Sanitizing replaces each damaged character with `U+FFFD`, so the
   server name becomes `ð��·ð��º` instead of `🇷🇺` — and, more importantly, the characters remain
   "forbidden" for the purposes of the gate.

A third, unrelated finding came out of the same pass. 67 entries were rejected as *"invalid URI:
invalid IPv6 address"*, which is what the `url` crate says about the stray `[` in
`vless://[email protected]:443`. The authority is Cloudflare's **email-protection placeholder**:
the feature rewrites anything resembling an email address into the literal text
`[email protected]` (non-breaking space between the words, which a later pass may flatten to a plain
space or drop). Applied to a share link it replaced the entire `credential@address` pair, so both
the credential and the address are gone. This is a third-party **redaction**, not a mangling.

## Decision

1. **A latin-1 mojibake run is restored when — and only when — the run proves it is mojibake.**
   `repair_latin1_mojibake` walks maximal runs of `U+0080..=U+00FF` and restores a run only if it
   *contains at least one C1 control* **and** its low bytes re-validate as UTF-8 **and** the result
   contains no forbidden control. Each condition is load-bearing:
   - A C1 control cannot occur in legitimate text, so its presence is proof that a single-byte
     decoder ran over UTF-8. This is what keeps the repair from firing on innocent sequences: the
     latin-1 pair `é©` (`U+00E9 U+00A9`) happens to spell `U+0269`, but it contains no C1 control
     and is therefore left untouched.
   - Re-validating as UTF-8 is a strong check: a run that is not a complete, well-formed sequence is
     left for the sanitizer instead of being guessed at.
   - Rejecting a restored run that would reintroduce a control keeps the repair from defeating the
     sanitizer it runs in front of.
2. **The control gate is relative only.** The `max(chars / 4096, 32)` absolute cap is removed.
   `chars >= 1024`, at least one line break, and `forbidden * 200 <= chars` remain. A dense payload
   is still refused — a buffer of repeated `0x01` is 100% controls, not 0.5% — and the existing
   `rejects_dense_binary_controls` regression plus a new all-C1 case keep that fail-closed.
3. **The repair is reported, not silent.** `DecodedText` carries `repaired_mojibake`, the file-import
   path emits an `repair_latin1_mojibake` warning, and both the file and subscription-fetch paths
   log it. This follows ADR-0022 decision 9: no repair changes a server silently.
4. **The email-protection placeholder is reported with its actual cause.** A dedicated check runs
   only when URL parsing has already failed, so the success path pays nothing, and it produces
   *"the credential and address were replaced by Cloudflare's email-protection placeholder, so the
   link no longer names a server"* instead of an IPv6 message that describes the bracket rather than
   the reason it is there.
5. **Placeholder entries are not recovered from a signature match.** It is tempting: 60 of the 67
   look like they match a healthy sibling on port/transport/path/host/sni. They do not. Measured on
   this file, 87 healthy lines shared the *exact* tuple of one placeholder line while naming 87
   different servers — the tuple identifies a **provider profile**, not a node. Recovering from it
   would silently attach a random server's UUID and address to the entry. The entries stay rejected.

## Consequences

On the reference subscription (`2060.txt`):

| stage | valid | rejected |
| --- | --- | --- |
| before this ADR | 0 (whole source refused) | 4,784 |
| after | 4,697 | 87 |

The 87 rejections are exactly three classes, all with no recoverable intent, and each now names its
own cause instead of sharing one message:

| count | class | why it is unrecoverable |
| --- | --- | --- |
| 67 | Cloudflare email-protection placeholder | the credential and the address were both replaced by a redaction; no UUID appears anywhere else in the line |
| 14 | provider account token in the credential slot (`tmp_user`, `Fluffy_VPN-zKZUa4Ie`, `TGM_…`, …) | a full scan of each line finds no UUID, so there is no identity to fall back to |
| 6 | Reality without a public key | the line carries only `encryption`/`headerType`/`security`/`type` (or `sni`/`sid`/`fp`); Xray Reality cannot connect without `pbk` |

The classifier routes 4,509 of the accepted servers to sing-box and 188 to the auxiliary Xray
backend. The mojibake repair also improves the 597 affected display names: `🇷🇺 [AS200350]
Yandex.Cloud LLC #7.` instead of `ð��·ð��º [AS200350] …`.

`fixtures/import/latin1-mojibake` reproduces the shape end to end with 40 synthetic entries — flag
emoji, a gem, a rocket, and one lone C1 control that must *not* be restored — and is wired into both
the fixture corpus and a dedicated test that asserts the restored name and the sanitized one. All
credentials in it are synthetic.

The main risk accepted is that the relative bound is now the only limit on how much damage a
document may carry. This is bounded by the density test itself: a document at the 0.5% ceiling is
still 199/200 clean text, and the encoding detector's separate NUL gate in `decode_legacy_text`
remains in front of the single-byte decode paths. The narrower risk — that a four-byte UTF-8
sequence could be damaged in a way that reassembles into *different* valid UTF-8 — requires the C1
bytes to survive while the lead byte does not, which the `U+00F0`-prefixed runs observed here
exclude by construction.
