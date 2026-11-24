# ADR-0247: router shuffling — inbound ports and a domain → port table

> Status: accepted (iteration 95)
> Supersedes: the `ProfileMode`/`RuleAction`/`RuleKind` model of `ADR-0005` and `ADR-0015`; their
> split-rule intent survives, but only the shape below is left. Also supersedes the snapshot
> handbook's P4/P5 profile checks (`NoProfile`/`ProfileMismatch`) and the `active_profile_name`
> requirement of `ADR-0141`: a missing or different router is handled by the restore, not refused.

## Context

The `P` window used to list *profiles* with a mode (`global`, `direct`, `block`, `rules`), a final
outbound and rules whose matcher could be a domain, a process, a package, an IP range, a geosite or a
regex. The active profile was applied to every channel, and its fallback was a separate "Default"
row. Switching or editing it while the runtime was up could end the process: the modal key handler
returned the backend refusal through `?`.

The maintainer then simplified the object to the one thing it is for:

* the feature is **router shuffling**: a list of inbound local SOCKS ports and a table of
  `domain → other port` rules;
* the rule condition is a **domain pattern** and its logical negation, nothing else — no IP,
  process, package, geosite, geoip, keyword or regex matching;
* there is **no mode and no default target**. A flow no rule matches keeps the port it dialled;
* a rule sends the flow to **another local channel's port**;
* the order of the rules is the priority, and the first match wins.

That is enough to express the maintainer's example: a client dials `2080`, a rule says
`yandex.ru → 2081`, so that flow leaves through the channel listening on `2081`; the same client's
other domains keep leaving through `2080`.

## Decision

1. **The stored object keeps its type name (`Profile`); the interface calls the feature router shuffling.**
   A rename of the persisted type would be a migration for a label. The `P` window, the headers and
   the hints say "shuffle", and the settings form is only a name, an inbound set and a rule table.

2. **A router is the active row, and the base state is off.** `Off` is row 0 of the list, always
   present and not deletable. It is a persisted flag on the active row (`app_state.routing_off`),
   not the absence of a row: the row keeps its id, its inbound set and the node its channels last
   used. Selecting a router turns the flag off; selecting `Off` parks it. Fresh and upgraded
   databases start parked, which is what "off is the base state" means. A **parked** active row is
   deletable — routing is off, so it is memory, not the plan; the next row takes the active flag in
   the same transaction and the parked flag is untouched. A routed active row is still refused,
   because the engines are reading it.

3. **The inbound set is the whole scope.** A router's rules are compiled only into the listeners of
   ports in `Profile.ports`; every other listener keeps exactly the pre-router shape (its own node).
   An empty inbound set is the parked shape `AppService::plan_profile()` hands to the compiler. This
   is the member that makes "on these ports this router, on the others nothing" expressible with one
   active row.

4. **A shuffle rule is `condition + pattern + target_port + enabled + order`.** The condition is
   **has** or **not** (`negate`), the pattern is a domain suffix, and the target is a required local
   SOCKS port. There is no default target and no action: `direct`, `block` and "this channel's own
   node" are no longer values, because "no match" already means "this channel's own node".

5. **Domain patterns are the only matcher.** The stored string encodes the three cases the user has
   in mind, and the compiler turns all of them into sing-box `domain_suffix`:

   | typed | stored | covers |
   |---|---|---|
   | `yandex.ru` | `yandex.ru` | the domain and every subdomain |
   | `.yandex.ru`, `*.yandex.ru` | `.yandex.ru` | only subdomains |
   | `ru`, `.ru`, `*.ru` | `.ru` | every name under `.ru` |

   A bare label gets the leading dot so it cannot match an unrelated name that merely ends with the
   same letters. A second `*` is refused by the dialog; a pattern is never empty.

   `negate` cannot be a flat `invert` beside a scoped `inbound`: sing-box negates **the whole rule**,
   so `{inbound:["2083"], domain_suffix:[".ru"], invert:true}` means "not (arrived at 2083 **and**
   is `.ru`)" and matches every other listener. That is the leak that looped the maintainer's AUX.
   A negated rule is therefore compiled as a `logical` **and** of two independent sub-rules — the
   positive scope and the inverted domain — with the target on the logical rule:

   ```json
   {"type":"logical","mode":"and",
    "rules":[{"inbound":["aux-socks-in-1"]},{"domain_suffix":[".ru"],"invert":true}],
    "outbound":"to-2081"}
   ```

   First-match order is preserved because the logical rule is one entry in the table.

6. **A target equal to an inbound port is a real redirect from the other inbounds.** On the
   listener it names it means "if this flow arrived here, there is nothing to change"; on every
   other inbound it moves the flow. The compiler emits each rule scoped to one inbound and omits it
   on the target's own listener. The dialog offers those ports because the target list is *every
   active channel*; the table does not mark them, and only a port nothing listens on says
   `! missing`.

7. **The shuffle hop enters a private listener, not the target's public one.** While a router emits
   rules, every channel also binds a loopback-only `shuffle-in` SOCKS listener on an internal port.
   Its only rule is that channel's own upstream, hop included; the shuffle table is not copied
   there. `to-<port>` dials this entry, so a flow is shuffled **at most once** and the target
   listener can never re-enter the table — even if a rule is written on its own port, or two rules
   form a cycle, or an emitter later loses the per-listener omission. The ports are allocated by
   the coordinator from the `chain-in` window (admissible means `is_chain_port`, so never a public
   port), remembered across applies like `mega-in`, and they exist only while routing is on: a
   parked router compiles the pre-router shape byte for byte. The user never sees or authenticates
   to them; public listeners stay anonymous.

   This is the property the first live test exposed. `invert` leaking was one cause; the private
   entry is the structural one, and it makes the whole class — self-target, cycle, overlapping
   pattern — a wrong route rather than a loop.

8. **No fallback rule is emitted.** On a served inbound the compiler emits only the matching rules;
   the process's own `final` is always this channel's node (`proxy`, `aux-proxy-N`, or the
   third-level's `proxy`). The primary's TUN bridge and the AUX listeners are untouched by a router
   that does not serve them.

9. **DNS stays on the tunnel.** The only resolver block is `plain_dns` (`local`, `direct`, the DoH
   `remote`, `final: remote`). The shuffle needs no DNS-side rule because the condition is read from
   the SOCKS destination or the sniffed TUN name, and the exit node resolves the name. `final:
   local` would hand a hijacked query to the system resolver on the physical interface — the leak
   `ADR-0164` exists to prevent.

10. **Rules are edited as a table with a pinned meaning, not a form.** The settings screen has three
   entered sections — the form, the inbound list and the shuffle table — and the table is visible
   while the ports are being chosen. `Enter` on the `Inbound ports`/`Shuffle rules` row enters that
   half; `Esc` returns one level; `Space` toggles, `a` adds, `Enter` edits, `d` deletes and `J`/`K`
   reorder. The cursor is a full-width highlight, the WARP panel's idiom, not a `>` marker. `r` is
   not a second way into the same window: `e` is.

11. **A modal key cannot terminate the interface.** A backend refusal is painted beside the list or
    in the settings screen it came from. A refused switch, a refused rule write and a missing target
    never exit the event loop.

12. **A missing target is a warning, not a failure.** A rule may outlive the channel it names. The
    active router's name is red in the list, the rule row says `! missing`, and routing continues
    for every other destination.

13. **Switching or editing the active router reapplies the runtime.** The service builds a new
    generation from the current desired plan with the new row (or the parked shape) and applies it.
    A failure restores the previous id and, for `Off`, the previous flag.

14. **A snapshot carries the router and its posture.** `RuntimeLayer.profile_id` and
    `routing_off` are captured together; a restore activates the saved row before the apply and
    restores the parked flag. `f`/`F` therefore bring back what was running, including "stored but
    parked". A deleted row never refuses: the restore skips the switch, applies the connections
    with routing **off**, and says so in one `warn` line at the end — the log screen, not a modal.
    Losing a router must not cost the user the session the snapshot remembers.

## Consequences

* **Every pre-shuffle rule is dropped on upgrade.** Old rules named an action and a matcher kind,
  never a channel port, so the shuffle table cannot represent them. The rows are deleted by
  migration `0035`; profiles, their inbound sets, their remembered node and their active flag
  survive. A legacy backup behaves the same way and says how many rules it dropped.
* **Profiles become parked on upgrade.** `0035` does not invent an inbound set; the user assigns
  ports in the settings screen. That is deliberate: silently assigning the old "applies everywhere"
  behaviour would make the new default untrustworthy.
* **A target can outlive its channel.** The outbound is still declared, the failing destinations
  fail alone, and the window says which port is missing. This is better than refusing the plan and
  dropping every other connection.
* **There is no direct/block/geo/process routing any more.** Those were never the maintainer's
  router; removing them also removes the geoip/geosite capability refusal and the rule-kind
  dispatch from the compiler.

## Alternatives rejected

* **Keeping a mode and a default target.** With no default, "no match" is the identity; a mode would
  be a second way to say the same thing and would have to be explained next to the table. The
  maintainer asked for the table, not a mode.
* **A flat `invert` beside a scoped `inbound`.** It reads naturally and is wrong: sing-box negates
  the whole rule, so the rule leaks onto every other listener. Measured on the pinned 1.14.4 with
  the Clash API: `!(inbound=aux-socks-in-1 domain_suffix=.ru) => route(to-2081)` matched
  `aux-socks-in-2` and `aux-shuffle-in-2`, which is the maintainer's ring. The logical form is one
  extra object and no new semantics on our side.
* **Dropping a self-target everywhere.** It is a meaningful redirect for every other inbound: the
  maintainer's `not .ru → 2081` while `2081` is also inbound is the ordinary case, not a corner.
  Omitting it only on its own listener prevents the loop without losing the redirect.
* **Refusing a self-target.** It would be a new error the user has to work around while rearranging
  ports, and it would forbid the table the model is built around.
* **Per-rule inbound scoping.** A rule table is about the router's inbound set as a whole. Scoping
  each rule to a subset would add a second dimension to the table for no requested behaviour.
* **A DNS-side rule per shuffle rule.** The engine decides from the destination name; adding DNS
  routes for the same names would be a second source of truth and a new leak surface.
* **Several active routers.** The store and the plan are built around one active row; the requested
  "these ports shuffled, the rest untouched" is exactly one row with an inbound set.
