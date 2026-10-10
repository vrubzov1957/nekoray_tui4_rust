# nekotui-rs — iteration 49 working doc

**Scope: PR B's last three declared items — M-8, M-9 and the QUIC-over-QUIC line — plus the §13 CI
wiring and the two documentation paragraphs that were Шаг 6's remainder.**

Base: `HEAD` = `6df4af9` (iteration 48 committed). Branch `feat/chain-mode-20261010`.
Constitution: `docs/architecture/nekotui-implementation-chain-handbook-v1.md` (§7.5, §8.1, §8.3, §13,
§14.6). Motivation: `docs/research/nekotui-chain-research-v3.md` (§3.4 M-8/M-9, §6.7 R2).
WARP is read against `docs/adr/ADR-0135` — the old `ADR-0080`/`0082`/`0084`/`0104`/`0112`/`0117` are
superseded and are not a source of truth for anything this iteration touches.

---

## 1. Where iteration 48 left PR B

Iteration 48's report §9.3 names the remaining items in the order they should be taken. This iteration
takes items **1–4**; item 5 (the hardening stand and the two-platform smoke) needs a machine the
sandbox is not, and item 6 is a standing rule.

| # | Item | This iteration |
|---|---|---|
| 1 | the plan-model change that unblocks M-9, and the `+`-on-the-Primary defect with it | **the defect is fixed at its root; M-9 is built as a refusal** — see §2 |
| 2 | M-8, which needs a user-facing "disconnect the primary" action first | **both** |
| 3 | the QUIC conditional line in M-2 (and M-4) | **both** |
| 4 | the §13 CI wiring + `docs/release.md` | **all three sites** (§14.6 too) |
| 5 | Шаг 5 hardening + the two-platform smoke | not started — no stand |
| 6 | re-run `just chain-spikes` on a pin bump | not run — no pin changed (`R13`) |

---

## 2. The line drawn around M-9, and why

### 2.1 What the handbook asks, and what the tree can do

`§7.5` M-9 offers the user a question — *«Этот сервер совпадает с primary. Цепочка из одного сервера
не даёт выигрыша. Подключить всё равно?»* `[Да] [Нет]` — and `Q-10` records the decision behind it
(«подключение разрешено»). Iteration 48 did not build it, because the daemon could not honour the
"yes": `toggle_aux` treated a server **already in the plan** as a *removal*, so `+` on the Primary row
took the Primary down instead of adding an AUX beside it.

This iteration measured what "connect anyway" would actually cost, and the answer is larger than
iteration 48's note guessed. The compiled plan's identity is the **server**, in four places:

* `neko_control::AppService::load_runtime_specs` builds `specs: HashMap<ServerId, ServerSpec>` — one
  entry per connection, keyed by id, so a second entry for one node **overwrites** the first.
* `neko_runtime::singbox::CompileInput.specs` is the same map, and the compiler looks the Primary up
  with `specs.get(&primary_conn.server_id)` and hands the map to `compile_aux`.
* `neko_runtime::coordinator::apply` looks up the same map three times, including the Xray-primary
  bridge, which **writes back** with `specs.insert(server_id, …)`.
* the WARP sidecar key is the bare node id (`server_id.to_string()`), and `up_spec` reuses a live
  sidecar under the same key. A `WGx` node in both roles needs **two** sidecars — the Primary's without
  the hop, the AUX's with it (`CD-04`: the hop lives inside the sidecar because the sidecar's UDP
  bypasses a `detour`) — and one key cannot hold two.

So "connect anyway" is not a modal over an action that exists; it is a migration of the plan's
**identity** from the server to the connection, across `control`, `runtime`, the compiler, the
coordinator's port allocator and the sidecar key — on the product's core proxy path — to unlock a
chain of one server, which the handbook's own M-9 text says gives no benefit.

### 2.2 The decision

**The `+`-on-the-Primary defect is fixed at its root, and M-9 is built as the model's rule stated
plainly, rather than as a question the daemon cannot answer.**

* `toggle_aux`'s `adding` predicate stops conflating "in the plan at all" with "in the AUX set". It
  becomes **role-aware**: `adding` means *no non-primary entry with this id*, and the removal targets
  that entry. That is the defect's actual root cause — the old predicate made `+` on the Primary row a
  removal, which tore down the Primary and, when it was the only connection, the whole runtime.
* A server that holds the **Primary** role is then refused, by the daemon, with a new code
  `AuxMatchesPrimary` and M-9's content in the message. The refusal is a fact about the plan model
  ("a server holds one role"), not a preference, and it is the same rule the `Enter` key has always
  enforced in the other direction.
* M-9 is therefore a **single-button notice** — the `M-5`/`M-7` shape — not a `[Да]/[Нет]` question.
  The handbook's §7.5 opens with "all modals are confirmations with two buttons, except where stated
  otherwise"; this is a case where the shape has to follow the daemon, which is the same reading
  iteration 48 applied to M-5 and M-7 (`R8`: the daemon decides, the interface presents).

### 2.3 What this is not

It is **not** papering over the root cause. The root cause is the role-blind predicate, and that is
fixed. The plan model's limit — one server, one role — is a separate, larger fact, and it is recorded
as a deferred item with its exact shape (`ADR-0138`), so the iteration that lifts it has the map
rather than a rediscovery. The user-facing behaviour is honest either way: the user is told the rule
and given the two ways forward (use another server, or disconnect the primary first).

---

## 3. M-8: the action the modal needs

The handbook's §8.3 also routes server **deletion** of the Primary through M-8, so the modal has two
triggers and the product has none of them today: `AppService::disconnect_primary` exists but is
exposed on neither the API nor the TUI, and `Enter` on the current Primary is a no-op with a notice.

* **The action is `Enter` on the row that already holds the Primary role** — the inverse of the key
  that set it. The key becomes a toggle, which is what `+` already is for an AUX channel, and the
  no-op notice it replaces is strictly less useful than the action.
* **M-8 appears when the chain intent is on** (`§7.5` M-8's own "когда"). With no chain, the
  disconnect is immediate: it is cheap, reversible, and the handbook asks for no confirmation there.
* **The delete route** (`§8.3`) raises M-8 before the delete, with the row's deletion remembered as
  the modal's **intent** (`§5.4`: the modal remembers which row, not the command), and performs the
  disconnect and the delete on confirmation.
* `disconnect_primary` stops delegating to `toggle_aux` — with a role-aware predicate it can no longer
  be expressed that way — and returns the `RuntimeSnapshot` the two callers need.

---

## 4. The QUIC-over-QUIC line

`§7.5`'s last paragraph: "M-2 and M-4 may contain conditional lines. The QUIC line is added only if
the primary or the chosen AUX is a QUIC protocol." The research's §6.7 `R2` defines the risk more
narrowly — *«QUIC поверх QUIC (Hy2/TUIC в обеих ролях)»* — and `Q-08` is the decision.

**The line fires when the Primary is QUIC *and* at least one AUX member is QUIC.** That is `R2`'s
"both roles", and it is the reading that does not duplicate M-10: M-10 already warns when a QUIC node
is connected as an AUX, at the moment of connecting, and a second warning for one QUIC end would be
noise. The handbook's "or" is recorded as a deviation in `ADR-0138`.

The predicate is `neko_domain::is_quic_protocol` — the policy table's own, made public in iteration 48
for exactly this (`R12`). The protocols arrive as a second lookup, so `chain_view` stays a pure
function of the snapshot and the catalogue.

---

## 5. The §13 CI wiring

Three files, per `§13` and `§14.6`:

* `extended.yml` gains a `chain-live` job on `ubuntu-24.04`: `just upstreams` behind a cache, then
  `just chain-check`. `just chain-check` already depends on `chain-spikes`, which depends on
  `upstreams`, so the cache step is what makes the run cheap rather than what makes it correct.
* `native.yml` gains the two steps `§13` names (`cargo test -p neko-tui chain`,
  `cargo test -p neko-control chain`) for the macOS arm64 and Windows x86_64 legs. No live test runs
  in CI — that stays a manual smoke.
* `docs/release.md` records the rule that a release does not run unless `chain-live` was green on the
  same commit; `docs/upstream-pinning.md` records `§14.6`'s paragraph.

`ci.yml` needs no change (`§13` says so: the existing lanes pick the chain tests up by name).

---

## 6. Journal

* **Reconnaissance.** The plan-identity map (§2.1) was measured by reading `load_runtime_specs`,
  `CompileInput`, the compiler's two lookups, the coordinator's three, and `ensure_sidecar_for`. That
  measurement is what turned "M-9 needs a plan-model change" into a decision rather than a guess: four
  places key the compiled plan on `ServerId`, and the sidecar key is the bare node id, so a `WGx` node in
  both roles would need two sidecars under one key.
* **WARP was read against `ADR-0135`, not the superseded ADRs** — relevant because the sidecar key is one
  of the four places the plan's identity lives, and `ADR-0080`/`0082`/`0084`/`0112`/`0117` describe a
  subsystem that was rolled back.
* **The defect was fixed first, and tested twice.** `aux_key_intent` is a pure function on
  `DesiredRuntime`, pinned by four domain tests; `chain_slice.rs` then drove the same fact end to end. The
  end-to-end path turned out to be reachable **without an engine**: a failed `connect_primary` leaves the
  plan it asked for in the runtime (`apply_failure` keeps `desired`, `CD-02`), so the fixture can press
  `+` on a Primary row it never managed to connect.
* **`disconnect_primary` had to stop delegating to `toggle_aux`.** The delegation was correct only
  because the old predicate was role-blind; with a role-aware one, handing it the Primary's id is an
  *add*, and an add of a server holding the Primary role is M-9's refusal. It now has its own body and
  returns the snapshot.
* **`aux_intercept` was switched to the plan model's predicate too.** It had written
  `plan.aux().any(|conn| conn.server_id == id)` — a second copy of the same question, and one whose
  answer differs from the daemon's on the row that matters. With `aux_key_intent`, M-10 stops firing for
  a Primary row and the daemon's M-9 arrives instead, which is one modal rather than two.
* **The disk filled at 100 %** partway through: the incremental cache alone was 11 GB. `target/release`
  and the incremental cache were removed, and every cargo run for the rest of the iteration carried
  `CARGO_INCREMENTAL=0`. It affects how the gates were run and not what they measured.
* **Two SHAs were resolved rather than guessed** for the two actions `chain-live` needs — `actions/cache`
  v4.3.0 and `taiki-e/install-action` v2.9.4 — because the repository pins every external action to a
  full commit SHA and an invented one would be a silent lie. `just` is installed explicitly: the runner
  image does not ship it, and a job that assumed it would fail with "command not found" and read as a
  chain regression.
* **M-9's second deviation** — the QUIC line firing on both ends rather than on either — was a reading
  problem: §7.5 says "or", the research's `R2` says "in both roles". The research's own risk statement won
  because M-10 already covers one QUIC end.
