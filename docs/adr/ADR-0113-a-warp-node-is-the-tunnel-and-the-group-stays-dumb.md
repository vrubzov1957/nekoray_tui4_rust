# ADR-0113 — a WARP node **is** the tunnel, and the group stays dumb

**Status:** Accepted — **Superseded by `ADR-0117`** (итерация 39): узел самодостаточен, секреты в `spec_json`. В свою очередь **консолидировано в [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md)** (итерация 46); файл сохранён как датированная история.
**Date:** 2026-10-08
**Introduced by:** iteration 38, third round, from the maintainer's brief after the second round
shipped: «нужно чтобы нажали `w` и у нас рядом с zapret группой в начале списка всех групп появилась
группа warp — внутри это обычная группа. там наша подсистема понимает что это wireguard работающий
через xray сайдкар (бейджик-тип протокола видим `WGx` … или `Mu` — это про MASQUE … а группа warp —
обычная группа просто с немного по иному детерминированным управлением) … что получили сейчас
(ошибочно): группа появляется не в начале в списке, а в конце; все ранее полученные туннели видим как
socks протоколы на 2096-2099 зачем то; тесты латенси делают пинг хоста локального в 1 миллисекунду, а
тесты скорости не работают так как туннель не работает и не тестируется», refined by: «надо убрать
warp probe и иные сложности … не нужны сложные warp-тестеры, гадание по портам и т.п. — warp-группа
должна быть тупой (просто обычная группа, где на `a` модалка умная появляется для получения туннеля с
клаудфлера) … а откуда это пришло обычным группам не должно быть важно».
**Rules invoked:** `ADR-0037` (the interface may not draw a capability it does not have), `ADR-0062`
(a virtual group is a derived TUI-local view, never a `groups` row), `ADR-0084` (the *subsystem* is
behind a feature — not the node kind), handbook §11.3 (a deleted row is healed by the next connect),
§22.11 (no secret leaves the `0600` file), §22.19 (ports are derived, never configured).
**Supersedes:** `ADR-0112` decision 1 (the row's shape), decision 6's **sweep** half, decision 8 (the
verdict lives in the `W` window), decision 9 (`theme::BROWN` is removed). **Amends:** `ADR-0112`
decision 2 (the port is still derived, but it is the **sidecar's** port and it lives in the spec),
decision 5 (the pin moves from "among the others" to "first"), `ADR-0110` decision 1 (the sweep is
deleted, not moved).

---

## Context

`ADR-0112` was right about the structure and wrong about the **shape of the row**, and every defect the
maintainer reported came from that one mistake rather than from three separate bugs.

The second round published each profile as `ServerSpec::Socks` on `127.0.0.1:<port>`, i.e. as a
projection **onto the sidecar**. The tunnel itself lived beside it, in the `warp_profiles` catalogue.
Under that shape:

| The maintainer's observation | What the code actually did |
|---|---|
| "all tunnels show as `SOCKS` protocols on 2096–2099" | the row *was* a SOCKS row, so `protocol_badge` printed `SOCKS`, and the `address` column printed the sidecar's loopback address |
| "latency tests ping the local host in 1 ms" | `test_server` compiles its probe config from the spec; the spec dialled loopback, so the probe measured loopback |
| "speed tests do not work because the tunnel does not work and is not tested" | `ensure_warp_sidecar` was called only from `connect_primary`/`toggle_aux`; the tester went straight to `test_server`, so nothing was behind the SOCKS port |
| "the group appears at the end of the list" | the group was created last and nothing pinned it; `group_order()` sorted it like any other row |

Four symptoms, one cause: **the node was not the thing the user was looking at.** The row described
the implementation, not the tunnel.

There is also a fifth, quieter cost. Because the row was a SOCKS row, the *only* thing that could make
it work was WARP-specific code: a WARP-specific connect, a WARP-specific sweep, a WARP-specific tester
verdict. `ADR-0112` removed the first of those and moved the other two into the `W` window — which is
how a group that was supposed to be ordinary ended up with the channel's diagnostics living in its
neighbourhood. The maintainer's second message names the destination directly: the group must be
**dumb**.

## Decision

1. **The node is the tunnel.** `ServerSpec` gains two variants, `Wgx(WarpNodeSpec)` and
   `Mu(WarpNodeSpec)`, where

   ```rust
   pub struct WarpNodeSpec {
       pub sidecar: Endpoint,   // 127.0.0.1:<warp_port_at(base, slot)> — what the plan dials
       pub tunnel: Endpoint,    // the Cloudflare endpoint — what the node *is*
       pub profile_id: String,  // the catalogue id; names a 0600 file, holds no secret
       pub source: SourceMeta,
   }
   ```

   `ServerSpec::endpoint()` answers the **tunnel**, so the `address` column, the `search_key`, the geo
   lookup and the node's name are all about the tunnel. A new `ServerSpec::sidecar_endpoint()` answers
   the loopback address the plan dials, and `ServerSpec::warp_node()` reaches the spec whichever
   variant it is. The two addresses are one struct because they are one node; they are two accessors
   because conflating them is exactly the defect above.

2. **`Wgx`/`Mu` are node kinds, not subsystem state, and they are not behind the feature.** A node of
   either kind is an ordinary `servers` row with an ordinary `protocol` column value (`"wgx"`, `"mu"`)
   and an ordinary `spec_json`. It can live in any `manual`/`subscription` group — `ensure_row_for`
   takes whatever `group_id` it is handed — and the interface merely declines to *offer* that, which is
   a policy of the `a` modal and not a property of the model. The `warp` feature gates the
   **subsystem**: registration, the `0600` files, the sidecar processes, the modal. Gating the node
   kind would put a `#[cfg]` on a `match` arm in the runtime's compiler, which is the "feature leak
   into the data plane" `ADR-0084` exists to prevent.

3. **The data plane gets exactly three WARP-aware lines, and no more.**
   * `neko-runtime::singbox::compiler::outbound` — `Wgx|Mu` → a plain `socks` outbound to
     `spec.sidecar`. The plan does not speak WireGuard or MASQUE; it speaks to a loopback listener that
     does. `compile_test_config` goes through the same function, which is *why* the tester now measures
     the tunnel.
   * `neko-runtime::xray::outbound` — refuses both, because a WARP node is never rendered by the Xray
     **plan** builder (`required_backend()` is `SingBox`). The arm exists because the match is total.
   * `AppService::ensure_sidecar_for(&ServerSpec)` — the sidecar has to be running before the node is
     dialled. Called from `connect_primary`, `toggle_aux` **and both test paths**; a no-op (`Ok(())`,
     no reads) for every other spec.

   Everything else — the badge, the address, the testers, the plan, the connect — is the ordinary code
   path. `table.rs`, `reducer.rs` and `render.rs` contain no branch on WARP at all.

4. **The prerequisite is keyed on the spec, not on a column.** `ensure_sidecar_for` reads
   `spec.warp_node().profile_id` rather than querying `warp_profiles.server_id`. The spec is written
   when the row is created and is what every data path already holds; the column is a back-reference
   that may not be written yet, and the second round's reliance on it is why the test paths had no
   prerequisite at all.

5. **The sidecar's port is derived and lives in the spec; the tunnel's port is the profile's.**
   `WarpRowRequest { profile_id, profile_name, transport, tunnel, sidecar_port }` is the contract the
   modal hands the store, and `neko-store::warp_node_spec` is its single writer. `matches_contract`
   compares the name, the variant, the profile id, the loopback sidecar port **and the tunnel
   endpoint**, so a row whose tunnel is stale (the profile was re-pinned) is repaired rather than
   believed. The tunnel comes from `neko_runtime::warp::dial_endpoint(&secrets, pinned)`, which draws
   nothing — the row would otherwise be repaired, and its group's revision bumped, on every connect.
   When a profile's `0600` file cannot be read, the tunnel is loopback: §15.3 names that as the honest
   "the tunnel has not chosen an endpoint yet", and refusing instead would hide the node the user has
   to remove.

6. **The `WARP` group is pinned to the front of the walk, and the pin is not a sort.** `group_order()`
   extracts the WARP row *before* it consults `group_sort`, so the position holds in `Original` — which
   is the state the interface is actually in until the user asks for something else. The order is
   `Warp ++ pinned(Default) ++ sorted(rest)`, which puts the group beside the virtual `Zapret` entry and
   ahead of `Default`.

7. **The WARP-specific tester is deleted.** `WarpIntent::Test`, `WarpMessage::{Sweep, SweepRefused}`,
   `warp_profile_test`, `warp_sweep_summary` and the `t` key are gone. A `WGx`/`Mu` node is tested by
   the ordinary `l`/`s` in the group, through the same `test_server` a VLESS row uses. The **internal**
   probe in `up` stays — that is how a tunnel is brought up, not a tester — and so does the CLI's
   `nekotui warp test`.

8. **The `W` window keeps the secrets catalogue and its cursor.** `d` removes the profile under the
   cursor and the confirmation names it. The cursor is *not* a tester: `WarpService::profile_remove`
   refuses the **active** profile, so without a cursor there is no way to select a non-active one to
   delete, and the secrets file has nowhere else in the interface to be removed from. What the window
   no longer has is the sweep and its verdict-driven list.

9. **`theme::BROWN` comes back**, for `Wgx` and `Mu` alike. One colour for both transports: the badge
   text is the distinction, and a second hue would be spending a colour on a difference the label
   already makes. `server_details` grows a `Network`/`Endpoint`/`Sidecar` block — the two addresses,
   read off the spec, with no arithmetic.

10. **The hide stays a filter on one `bool`.** `UiState::warp_hidden`, applied in `group_order()`
    before the partition, is what makes `w` reversible and what keeps `[`/`]`, the `G` modal's cursor
    and the bar's `i/n` agreeing about which rows are in the walk.

## Consequences

* **The four reported defects are fixed at the root.** The badge is `WGx`/`Mu` because
  `ProtocolKind::Display` says so and nothing else has to; the address column is the Cloudflare
  endpoint because `endpoint()` answers the tunnel; the latency test measures the tunnel because the
  probe config dials the sidecar and the sidecar is started first; the speed test has a tunnel to
  measure for the same reason.
* **The group is dumb in the strong sense.** Its table, cursor, markers, sort, testers and connect are
  the ordinary ones, and the proof is negative: no file in the "dumb zone" contains a WARP branch. The
  three data-plane mentions are the two `outbound` arms and the prerequisite, each of which is a fact
  about the *node* rather than about the group it sits in.
* **`ADR-0112`'s storage work stands.** One row per profile, `sidecar_slot`, the dedupe key
  `warp:sidecar:<profile_id>`, `next_free_slot`, `set_profile_row`, migration `0016` and the
  `(strategy, engine)`-independent slot allocation are all unchanged; only the row's *spec* moved.
* **`ADR-0112` decision 5's pin is strengthened, not reversed.** It said the group takes its place
  among the others; it now takes the first place. The reason is the maintainer's own: a group the user
  cannot rename or reorder must not be movable by a sort either.
* **`warp_profiles.server_id` is no longer load-bearing on the connect path.** It remains as the
  catalogue's back-reference (and `profile_by_server` still answers "which profile does this row
  publish", which `down` and `forget` ask). `ensure_sidecar_for` reads the spec instead, which is what
  makes the prerequisite reachable from a tester that only has a spec.
* **A row's `address`/`port` columns change meaning for these two protocols.** Anything that read them
  as "the address to dial" must read `sidecar_endpoint()` instead. The three data-plane call sites do,
  and `doctor`'s row check (`row_matches_sidecar`) is the only other reader.
* **A WARP node has no share-link form.** `canonical_uri` returns `None`, so `y`/`Y` copy nothing for
  such a row. That is `ADR-0037` rather than a gap: the Cloudflare endpoint means nothing without the
  profile's key, and the key is deliberately not in the spec (§22.11).
* **The `W` window is a report plus the catalogue.** It is no longer the channel's workbench, and its
  key line says `↑/↓ — выбрать · d — удалить · Enter/Esc — закрыть`. `ADR-0112` decision 7's split
  between a pre-rendered body and a live list is unchanged and is what keeps `d` off a profile a
  previous `d` removed.
