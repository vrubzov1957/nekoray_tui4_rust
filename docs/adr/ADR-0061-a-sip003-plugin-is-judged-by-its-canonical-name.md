# ADR-0061: A SIP003 plugin is judged by its canonical name, after its value is decoded

Status: Accepted
Date: 2026-09-30

Relates to: **ADR-0005** (the sing-box policy and the pinned upstream version). This ADR decides *not* to
move that pin, and records why: the defect it was blamed for was ours.

Relates to: **ADR-0037** (the UI must not claim a state it is not in). A server that runs fine but is
labelled `unsupported` is that claim about a *capability*.

## Context

A user reported that `ss://` share links carrying a SIP003 plugin — `simple-obfs`, `v2ray-plugin` — were
marked `sing-box • unsupported • shadowsocks_sip003_plugin`, with the message *"SIP003 plugin '…' is
preserved for export but is not supported by the pinned sing-box runtime"*. The user allowed a bump to
sing-box 1.14 **only if** 1.14 has something 1.13.21 lacks.

It does not. The pinned runtime is `1.13.21` (`upstream/sing-box.toml`), and sing-box implements SIP003
internally with **exactly two** supported values: `obfs-local` and `v2ray-plugin`. That is true of 1.14 as
well. So there was nothing to gain by moving the pin, and two real defects on our side.

**Cause 1 — the plugin name was not canonicalized.** `known_sing_box_shadowsocks_plugin` (the importer)
and the compiler's own allowlist both accepted only `obfs-local` and `v2ray-plugin`. But `simple-obfs` is
the *project* name of the plugin whose SIP003 binary is `obfs-local`, and `obfs` is another common
spelling of the same thing. Both are emitted in the wild, and both name a plugin sing-box already
supports. The correct response to an alias is to **translate** it, not to call the server unsupported —
which is what the product was doing.

**Cause 2 — the plugin value was split before it was decoded.** `parse_ss` splits the `plugin` query
value on the first `;` to separate the plugin name from its options. `url::form_urlencoded::parse`
decodes once, so a value that was percent-encoded **twice** — which is common when a subscription
re-encodes a whole URI — arrives with `%3b` where the `;` should be. The split then finds no separator,
the *entire option string* becomes the "plugin name", and the allowlist rejects it. That is precisely the
reported message, where the "plugin name" is
`v2ray-plugin%3bmode%3dwebsocket%3bpath%3d…`.

The two causes are independent, and either alone produces the same user-visible outcome for a different
input. Both had to go.

## Decision 1 — one canonicalization function, in `neko-domain`

`neko_domain::canonical_sip003_plugin` maps a plugin name, case-insensitively and after trimming, to the
name sing-box uses: `obfs-local` / `simple-obfs` / `obfs` → `obfs-local`, and `v2ray-plugin` →
`v2ray-plugin`. Anything else is `None` — a plugin this build genuinely cannot run.

It lives in `neko-domain` rather than in either caller because **two crates have to agree on it**:
`neko-import`'s normalizer, which decides whether a server is marked runtime-incompatible, and
`neko-runtime`'s compiler, which refuses to emit a plugin it cannot name. A second copy of the mapping is
a second answer to the same question, and the failure mode of the two drifting is a server the importer
accepts and the compiler rejects — or the reverse, which is worse because it is silent.

Both callers use it. The compiler still checks the name even though the normalizer has already
canonicalized, because the compiler is reachable with a spec that never went through the importer — a
stored row written by an older build, or an edited server — and the failure mode of an uncanonicalized
name arriving there is a config sing-box refuses.

## Decision 2 — the stored name is canonical, the reported name is what the link said

The normalizer stores the **canonical** name, so nothing downstream has to know that `simple-obfs` and
`obfs-local` are the same binary. When it reports a plugin it does not recognize, it keeps the original
spelling in the message, because a message about a plugin has to quote what the link used or the user
cannot find it in their own subscription.

The compiler's error message quotes the name lowercased and trimmed, for the same reason: the reader is
looking at a config and a link, and a message that renames the thing it is complaining about is a message
the reader cannot act on.

## Decision 3 — decode, but only when the decode is what introduces the separator

`split_shadowsocks_plugin` percent-decodes the value **only when there is no `;` already**, and only keeps
the decoded form if the decode *produced* a `;`. A value that already has its separator is left exactly as
it arrived, so an option string that legitimately contains a `%xx` escape — `path=/a%20b` — is never
rewritten into something else.

The precision is the point. An unconditional decode would have been right about the double-encoded defect
and quietly wrong about the ordinary case, which is the kind of fix that trades one reported bug for an
unreported one. The decode is lossy on invalid UTF-8 (`decode_utf8_lossy`) for the same reason the rest of
the URI parser is: an escape that is not valid UTF-8 is a malformed link, and the replacement character
keeps the rest of the value usable instead of failing an import over one byte.

## Decision 4 — the pin does not move *for this defect*

`upstream/sing-box.toml` stayed at `1.13.21`. The two supported plugin values are the same in 1.14, so a
bump would have been a large, unrelated change — new archive hashes for six targets, a re-verification of
every compiler output against a new upstream — purchased to fix a defect that was not there.

> **Note:** iteration 42 moved the pin to `1.14.3` for a different reason — the maintainer asked for the
> latest stable upstream (`ADR-0123`). This decision's conclusion is unaffected: the SIP003 plugin values
> are the same in 1.14, so the bump neither fixes nor breaks anything recorded here.

This is recorded rather than left implicit because the user explicitly permitted a bump, and a later
reader who sees the version unchanged should be able to find out that it was considered and refused for a
stated reason.

## Consequences

**Positive.** A `ss://` link with a `simple-obfs` or `v2ray-plugin` plugin imports as a working server
instead of an `unsupported` one, and a double-encoded subscription stops producing a server whose "plugin
name" is an entire option string.

**Positive.** The alias table has one home, so the importer and the compiler cannot disagree about which
plugins this build runs. The compiler's own check remains as the backstop for specs that did not come
through the importer.

**Negative.** A plugin that is genuinely not `obfs-local` or `v2ray-plugin` — `kcptun`, `shadow-tls` — is
`unsupported`, and that is correct: sing-box does not implement it, and Xray has no lossless SIP003
plugin field. Since iteration 93 such a link is **dropped at import** rather than stored with an
`Unsupported` mark, because no pinned engine can start it and the stored row could only ever surface
as a red `error` (`ADR-0244`). The reason is reported in the import's invalid list, and the canonical
name table is unchanged.

**Neutral.** No change to the stored schema or to the exported share link: the canonical name is what
sing-box takes, and the original spelling was only ever needed for the message.

## References

* `crates/neko-domain/src/server.rs` — `canonical_sip003_plugin` and its doctest.
* `crates/neko-import/src/normalize.rs` — the SIP003 block in the Shadowsocks normalizer,
  `split_shadowsocks_plugin`, `percent_decode`, and the tests `a_simple_obfs_alias_is_translated_rather_than_rejected`,
  `a_double_encoded_sip003_value_is_split_after_decoding`, `an_ordinary_option_escape_is_left_alone`.
* `crates/neko-runtime/src/singbox/compiler.rs` — the Shadowsocks outbound and the test
  `shadowsocks_sip003_alias_is_canonicalized_before_it_reaches_sing_box`.
* `upstream/sing-box.toml` — the unchanged `1.13.21` pin.
* Upstream: sing-box's Shadowsocks outbound documents `plugin` as "implemented internally; only
  `obfs-local` and `v2ray-plugin` are supported" (re-checked against the current documentation).
