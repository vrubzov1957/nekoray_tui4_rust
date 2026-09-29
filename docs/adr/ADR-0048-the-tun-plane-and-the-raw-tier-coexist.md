# ADR-0048: The TUN plane and the raw tier coexist, and the header says which of the two "on" states it is in

Status: Accepted
Date: 2026-09-29

Supersedes: **ADR-0034 decision 2** and **ADR-0039 decision 1**, and the client half of **ADR-0030** —
the TUN ⇄ raw-tier exclusion as a *user-facing* rule. The backend refusal those records describe is not
deleted; it is narrowed to the placement it is actually about (decision 3).

Supersedes: **ADR-0035 decision 2** and **ADR-0040 decision 2**'s `l`-while-TUN refusal — both were
consequences of the same exclusion.

Amends: **ADR-0045 decision 5** (arming) by splitting the state it introduced into two colours. The
direction of that decision — `z`-on arms rather than activates — stands unchanged.

## Context

Every record above rests on one measured fact, stated in `coordinator.rs`'s
`tun_and_raw_tier_are_mutually_exclusive`: a host engine and a TUN interface cannot both own the host's
packet path. That measurement was about `naladwepo/zapret-for-mac`'s daemon, and it was correct — the
daemon refuses to start when a tunnel interface holds the IPv4 default route, and silently degrades to
its `proxy` transport when forced, which cannot honour a strategy's `fake`/`rst`/`seqovl` ops.

Three records then built user-facing machinery on it:

* `t` while the raw tier was live, and `z` while TUN was live, raised `ModalState::PlaneSwitch` — a
  confirmation whose "yes" stopped the other plane and started this one (ADR-0034 decision 2);
* the modal's predicate had to be the *held* slot rather than the observed one, or the prompt went
  missing in the window the user acts in (ADR-0039 decision 1);
* `l` refused to sweep strategies while TUN held the path, because the probe was an ordinary HTTPS GET
  through the OS stack and would have measured TUN instead (ADR-0040 decision 2).

**The container placement invalidates the premise.** ADR-0041/0044 put `nfqws` and sing-box inside a
container whose **network namespace is the scope**: a TCP connection terminates at the container's
published SOCKS listener on the host, and sing-box opens a *new* connection inside the container. The
host's TUN route is not on that path. The engine and TUN therefore never contend, and the exclusion —
and every piece of UI built on it — is a rule about a conflict that the placement in use cannot have.

ADR-0046 had already removed the last real interaction: the connectivity probe now enters the exit, so
`l` measures the exit's datapath rather than the host's.

The user's report is the same fact seen from the other side:

> «Убрать модалку предупреждение о том что включение tun отключает zapret (и наоборот) так как мы
> перевели zapret на aux-прокси режим и теперь zapret не отключает tun а работает независимо и
> одновременно с tun … Также после включения tun пропали все zapret стратегии из виртуальной группы.»

The second sentence is the observable consequence of the first: `t` → confirm → `SwitchToTun` →
`zapret_disable` → engine `Idle` → `zapret_entry_present()` false → **the virtual group left the
navigation order**, taking the strategies with it. Nothing was deleted; the group is a view over a
plane that the TUN toggle was switching off.

## Decision 1 — one key moves one plane, and neither key has an opinion about the other

`ModalState::PlaneSwitch`, `PlaneIntent::{SwitchToZapret, SwitchToTun}` and
`PlaneMessage::{SwitchToZapret, SwitchToTun}` are deleted. `Action::Tun` issues `PlaneIntent::TunToggle`
directly; `zapret_aux_toggle` (the `+`/`shift+<n>` path) issues `ZapretOn` directly; `zapret_sweep`
consults nothing about TUN.

`PlaneIntent` is left with four arms, and the shape is the decision: **there is no arm that moves two
planes.** The ordered stop-then-start exchange was the only reason such an arm existed, and an
interface that can express "stop A and start B" invites a future reader to believe the two are
coupled.

Deleting the prompt is the whole of the fix for the user's second sentence. `t` no longer calls
`zapret_disable`, so the tier stays on, the group stays in the order, and the strategies stay listed.

## Decision 2 — `UiState::tun_plane_held()` is deleted with the rule it served

The predicate existed to answer "which plane holds the packet path" so the confirmation could be
raised in the right window (ADR-0039 decision 1). Nothing asks that question any more, so it is
deleted rather than left as an unused public method — a live-looking predicate is how a deleted rule
gets reinstated by the next reader.

`UiState::zapret_plane_held()` **stays**, with its doc rewritten. Its one remaining caller is
`zapret_toggle_stops`: a tier in `Starting`/`Stopping` still has to be told to stop rather than armed
again. That is a question about the tier alone, which is why it survives the rule that justified it.
Its test module is renamed `raw_tier_held_tests` and the TUN half removed.

## Decision 3 — the backend refusal is narrowed, not deleted

`mutual_exclusion_error` and `tun_and_raw_tier_are_mutually_exclusive()` are unchanged in behaviour.
What changed is what they can reach: `enable_host_engine` (the deprecated macOS/Windows path, ADR-0044)
is the only code that starts an engine the coordinator can see, so it is the only code the refusal can
fire for. A container exit is started by the control layer, never touches `ZapretPlane::health`, and
therefore leaves `raw_tier_is_live` false — TUN applies alongside it by construction.

The function's doc now says this explicitly. It is deliberately **not** made `false`: a machine with no
container runtime still falls back to the host engine (ADR-0044 decision 2), and there the two planes
really do contend.

## Decision 4 — the header separates "the tier is on" from "something is going through it"

`ZapretControl` gains a state and loses one: `{Off, Armed, Active, Lost}` replaces `{Off, On, Lost}`.

| state | meaning | colour |
| --- | --- | --- |
| `Off` | the tier is off | inactive pair |
| `Armed` | on, placement can serve, **nothing steering** | blue |
| `Active` | on, and at least one strategy's exit is up | purple |
| `Lost` | on, but the container router is **known** unavailable | red |

Arming (ADR-0045 decision 5) made "the tier is enabled" and "an engine is running" different facts, and
one lit colour for both read as "a strategy is running" over a tier steering nothing — the same class
of claim ADR-0037 forbids. `Lost` keeps priority over the other two: a router that has gone away takes
any running exit with it.

**The "is anything steering" question is answered from the live exit list, not the engine row.**
`UiState::zapret_strategy_steering()` reads `zapret_exits`, plus this process's own runtime slot for the
deprecated host placement (which has no exit to report). The engine row cannot answer it: several exits
run at once (Р9), each is a container the runtime journal knows nothing about, and the row is a **last
write** rather than a live report — `exit_down` does not rewrite it, so stopping the last exit leaves
`status = Running` with an `active_strategy_id` that no container is serving. A colour derived from that
would stay purple over a tier doing nothing.

Reading the exit list is also what makes the header agree with the table: the `C` column and the `m`
window read the same list, so the header cannot claim a state the rows contradict. `None` (never read
this session) is *not* "nothing is running" — it is "not known", and the control paints `Armed` rather
than a purple it cannot back up.

## Consequences

**Positive.** `t` and `z` are ordinary toggles again, and the interface no longer contains a prompt
about a conflict the placement cannot have. A strategy and a TUN connection can be used at the same
time, which is the point of the container exit: the exit's namespace means the host's routing does not
decide what the strategy sees. The header now distinguishes four states a user can act on, and the
"strategies disappeared" report has a mechanical explanation and a test rather than a shrug.

**Negative.** Two things a user might expect are now *not* prevented. (1) A strategy can be started
while TUN steers, and the traffic an exit carries does not go through TUN — an application pointed at
`127.0.0.1:208x` bypasses the tunnel entirely, which is a routing decision the user now owns. (2) A
machine on the deprecated host engine keeps the backend refusal, so `t` there fails with
`ZapretMutualExclusionTun` instead of raising a prompt — a worse message for a rarer case, and the
reason decision 3 is a narrowing rather than a deletion. Both are recorded here so the asymmetry is not
mistaken for an oversight.

**Neutral.** `stop_runtime()` (reset, and quitting the embedded runtime) still stops every plane at
once — coexistence is about *steering*, not about teardown. The `m` window, the `C` column and the
`sweep` are unchanged: ADR-0046 had already moved the probe into the exit, so removing the sweep's TUN
refusal is the last of the coupling rather than a new relaxation.

## References

* `crates/neko-tui/src/app.rs` — `PlaneIntent`, `run_plane_intent`, `Action::Tun`, `zapret_aux_toggle`,
  `zapret_sweep`, `zapret_toggle_stops`.
* `crates/neko-tui/src/state.rs` — `ZapretControl`, `zapret_control`, `zapret_strategy_steering`,
  `zapret_plane_held`.
* `crates/neko-tui/src/render.rs` — `ControlKind::Zapret`, `HeaderMode::control_style`.
* `crates/neko-runtime/src/coordinator.rs` — `tun_and_raw_tier_are_mutually_exclusive`,
  `mutual_exclusion_error`.
* ADR-0030 (the measurement), ADR-0034 / ADR-0039 (the UI rule, superseded), ADR-0041 / ADR-0044 (the
  placement that invalidated it), ADR-0045 (arming), ADR-0046 (the probe enters the exit).
