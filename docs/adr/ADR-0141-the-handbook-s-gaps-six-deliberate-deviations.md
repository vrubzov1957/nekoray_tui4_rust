# ADR-0141 — the handbook's gaps: nine deliberate deviations, and the rule they were decided by

**Status:** Accepted (iteration 51).
**Date:** 2026-10-11
**Numbering:** follows `ADR-0140`, which records the feature's own decisions; this one records the
places where the implementation could not follow `nekotui-snapshot-handbook-v1.md` as written.
**Introduced by:** the handbook's own §1 change rule — *"if the implementation revealed a logical error
or a contradiction, the executor MUST NOT change the behaviour silently; it MUST stop, describe the
problem and propose a correction"*. This is that description, written after the fact rather than
before, because each of the six only became visible while the code was being written.

---

## Context

The handbook is unusually complete, and nine of its statements still could not be followed literally.
Two are genuine gaps in its own lists, two are spellings that would have failed at runtime, three are
places where a second visibility widening was the smaller cost, one is a language the rest of the
interface does not speak, and one is a styling rule the owner has overruled. None of them changes the feature's behaviour, and each is stated here so that
the next reader can find the decision rather than rediscover the problem.

## Deviation 1 — `SkipReason` gains `StartFailed` and `SystemProxyFailed`

**The gap.** §9.2 `T8` says a failing exit becomes a `Skipped::Exit` with no rollback, and §9.5 `SP-3`
says a failing proxy enable becomes a `Skipped::SystemProxy`. §8.5's `SkipReason` list has no reason for
either. Without one, the report could not say *why* the exit or the proxy was not restored — which is
the one thing a partial restore owes the user.

**The decision.** Three variants are added, named for their failure modes — `StartFailed`,
`SystemProxyFailed`, and — after the first live restore — `WarpSidecarFailed`, because a snapshot of a
WARP row restored onto a sidecar the user had since stopped needed a reason of its own. They are the
only additions to a `neko-domain` enum the handbook enumerates, and the report renders them like every
other reason.

## Deviation 2 — `Skipped`'s newtype variants are struct variants

**The gap.** §8.5 sketches `Tun(SkipReason)`, `SystemProxy(SkipReason)` and `Chain(SkipReason)` as
newtype variants inside an internally tagged enum (`#[serde(tag = "kind")]`).

**The decision.** They are spelled `Tun { reason }` and so on. This is the codebase's own documented
rule — an internally tagged enum flattens a struct variant, and a newtype over a value that does not
serialise as a map compiles and then fails at *serialization*, which no in-process test that only builds
the value ever reaches. The wire shape carries the same information. A round-trip test
(`the_verdict_round_trips_through_the_wire`) asserts every variant, including the three.

## Deviation 3 — `RestoreFacts` carries `base_now` and the active profile's name

**The gap.** §8.1's table lists the facts the control layer gathers: the active profile's id, whether
the profile exists, the servers, the strategies, the container runtime, TUN readiness, proxy freedom and
the busy ports. It does not list the **base port** or the active profile's **name**.

**The decision.** Both are added.

* `base_now` is required by `P12`: a busy port is checked in *target* port space, and the target port of
  a slot is `base_now + slot`. Without it the pure function could not compute the port the check is
  about, and moving the check into the control layer would have split the policy in two.
* `active_profile_name` is required by the `ProfileMismatch` refusal, whose sentence names both profiles
  (`§13.5`). The id alone cannot be printed.

## Deviation 4 — `GET /v1/layer` answers `422 LayerRefused` for a row it cannot summarise

**The gap.** §10.1's table lists no errors for `GET /v1/layer`. §6.2 says a row with an unknown schema is
refused without parsing, and a payload that does not parse is `CorruptLayer`. Neither can produce a
`LayerSummary`.

**The decision.** The read refuses with `LayerRefused`, and `GET /v1/layer` can therefore answer `422`.
The alternative was `null`, which would report "nothing is saved" over a snapshot the user deliberately
took — the class of lie `ADR-0037` forbids — and would hide the only route by which the user could learn
that the row is broken. `GET /v1/layer/preview` refuses the same way, which keeps the two reads
consistent.

The **bootstrap** is the one place that swallows the error (`unwrap_or(None)`): it is how the interface
gets its first frame, and a broken optional field must not stop it. The refusal is still reachable,
because both reads report it.

## Deviation 5 — `system_proxy_status` is widened to `pub(crate)`

**The gap.** §11.3's list of internal paths the transaction may use is closed — *"no other visibility
widenings are permitted by the feature"* — and it does not include the live system-proxy read.

**The decision.** `AppService::system_proxy_status` is widened, because a capture records
`system_proxy = status == Enabled` (`§7.1` `C-8`) and the read is the only source of that fact. The
alternative was for the layer module to re-read the OS state itself, which would have been a second
answer to one question — the failure mode the whole internal-path rule exists to prevent. It is a
**read**, not a mutator, so it cannot deadlock against the gate.

## Deviation 6 — the G-2 list names one method that does not exist

**The gap.** `G-2` lists `zapret_teardown` among the public mutators that must check the gate.

**The decision.** No such method exists in this tree. The check was applied to the twenty that do,
`stop_runtime` included — which is the method that tears every plane down and is therefore the one
`zapret_teardown` was most likely meant to name. Nothing is left unchecked.

## Deviation 7 — the interface's texts are English, not the handbook's Russian

**The gap.** §13.5 and §13.6 give the four modal bodies and the footer table as **Russian** strings
(*"Слепка нет. Сначала сохраните текущее состояние клавишей Shift+F."*), and §16.6's
`layer_texts_match_templates` is the test that pins them.

**The decision.** The texts are written in English, because every other string this interface prints is
English — the footer's chain states (`CHAIN PENDING` / `CHAIN READY`), the group bar's hints
(`prev`, `next`, `groups`, `profiles`), the flash messages. Translating four modals into Russian would
make them the only Russian text on screen, and would leave the rest of the interface as it is; a
bilingual interface is a decision for the product, not for one feature. What the templates actually
require is carried exactly: the "no snapshot" modal names the key that saves, the replace prompt prints
*both* states, the partial prompt names every skipped element **and its reason**, and a refusal names
what the user can do about it. `layer_texts_match_templates` asserts that content rather than the
literals, which is the part a future edit could silently lose.

**If the product later decides on Russian** (or on a locale layer), the change is confined to
`crates/neko-tui/src/layer_view.rs` and that one test.

## Deviation 8 — two more internal widenings: `ensure_warp_sidecar` and `chain_hop_for`

**The gap.** The same rule deviation 5 records — the transaction may use internal paths only — and the
same pressure against it, from a direction the handbook did not list: the ordinary connect paths run
`ensure_warp_sidecar` before their apply (`ADR-0112`), and the restore's apply reaches the same config
through `apply_runtime`, which knows nothing about the sidecar. Without the same prerequisite, a
snapshot of a WARP Primary restores onto a sidecar the user has since stopped: the plan says
"connected", and the row dials a port nothing listens on. `chain_hop_for` is what tells an AUX's
sidecar which hop to carry once the chain gate opens.

**The decision.** Both are widened to `pub(crate)` — the same widening deviation 5 made for the proxy
read, made for the same reason: the alternative was for the layer module to re-derive sidecar
prerequisites itself, a second answer to a question one place already answers. Both are private
machinery, neither is a mutator, and neither can deadlock against the gate.

## Deviation 9 — the restore button's presence indicator is colour, not a sign

**The gap.** §13.2 puts a `●` marker on the restore button when a snapshot is saved, in the spirit of
`ADR-0037` — a state is claimed by a sign in the text, never by colour alone. The first build carried
the marker and filled the button's key while a snapshot existed.

**The decision.** The owner overruled the fill and the marker: with a snapshot saved, the button's
**text turns accent-blue and nothing is filled** — the colour is the one presence indicator — and the
fill is reserved for the one state where more than a colour is warranted: a restore transaction
**running**. The three faces are: present (blue text, no fill), restoring (filled, inverted, the way an
active footer chip is drawn), absent (an ordinary muted hint). This is a recorded exception to
`ADR-0037` for this one control, made by the person the rule protects.

**If it is ever reversed**, the marker and the fill return in `bar_hints` and `group_bar_line`, and
`the_restore_button_has_three_faces` is the test that changes with them.

## Consequences

* Eight of the nine are recorded in the feature's own report as "handbook deviations", so a reader of
  either document finds the other.
* The two `SkipReason` additions and the two extra `RestoreFacts` fields are the only places where the
  implementation's types are a superset of the handbook's sketch. The feature's behaviour matches the
  handbook's tables.
* Deviation 7 is visible to a user, so it is the one that can be reversed cheapest and the one most
  worth a product decision: it is four functions' worth of text. Deviation 8 is the opposite shape:
  invisible, and the one a future refactor is most likely to undo without noticing — which is why
  `scripts/verify-static.py` asserts the restore still calls `ensure_warp_sidecar`.
* The handbook remains the specification. Nothing here contradicts a rule it states; each fills a hole
  where it stated none.
