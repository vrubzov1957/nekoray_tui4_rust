# nekotui-rs — iteration 17 report

**Status: COMPLETE (pending commit)**
**Date:** 2026-10-01 (batch 1 on 2026-09-30; issues 8–10 added the same iteration)
**Project id:** `nekotui-rs`
**Base commit:** `08123cc` — `feat(ui): show virtual Zapret group in groups modal` (iteration 16 is uncommitted on top of it in the same working tree)
**Scope:** ten user-reported defects across two batches on one iteration, fixed at their causes. No store
schema change, no migration, no upstream version change. Batch 1 is issues 1–7 (§2.1–§2.6, ADR-0057…
ADR-0062); batch 2 is issues 8–10 (§2.7, ADR-0063…ADR-0065).

Three pairs of the seven reports turned out to be **one defect seen from two sides**, and saying so is what
made the iteration smaller than it looked:

* the interface corruption after `d` and the 60-second `sudo: a password is required` are both *a child
  process wrote to the terminal* (ADR-0057) — one helper, fifteen call sites across seven files;
* the "sing-box cannot start with more than three groups" report and the "`shift+<n>` says the port is
  busy by a foreign process" report are both *the 208x pool has two writers and neither could see the
  other's plan* (ADR-0059);
* the "deleting the empty `zapret` group wiped the strategies" report and the "the zapret group is
  **again** listed as an ordinary group" correction are both *the raw tier's storage partition was
  treated as a group* — first by the store, which let it be deleted (ADR-0060), and then by the read
  path, which let it be listed at all (ADR-0062). The second is what the first was a symptom of, and it
  is why ADR-0060 decision 1 is superseded: making the row honest made the wrong row *more* convincing.

The remaining two are independent: the group-list read path above (ADR-0062, which supersedes the row
half of ADR-0060), and a SIP003 alias that was called unsupported instead of translated (ADR-0061).

**A second batch arrived on the same iteration** — issues 8, 9 and 10 — and it is §2.7 below: the Primary
is a role the plan may hold zero times (ADR-0064), the distribution block has one base port and a launcher
may move it (ADR-0063), and opening the virtual `Zapret` group no longer waits on two reads (ADR-0065).
The first of the three is the direct consequence of the role work: once the plan can be AUX-only, the
header needs a sixth state, and the toggle that used to hide the missing state had to stop promoting.

## 1. Inputs and roles

- The user's seven requests, in their own words (quoted in full in the ADRs):
  1. when Xray is being latency-tested, or sing-box runs more than ~3 groups, starting sing-box does not
     fully work — "it writes a lot of open ports";
  2. pressing system actions (e.g. `d` — install/change service) corrupts the TUI: rows shift and
     duplicate, stray text such as `Could not find service app.nekotui.nekotuid in domain for user
     gui: 501` appears, the header/hotkey bar is lost and the server list moves to the header position;
     the service installs/stops correctly, only the UI breaks, and only a full restart fixes it;
  3. deleting the real-but-empty `zapret` group (created by the `zapret-ctr-setup` recipe) wipes all
     strategies from the virtual `Zapret` group — remove the desync: no group should read as empty, and
     deleting an empty group must not delete strategies;
  4. `ss://` links with SIP003 plugins (`simple-obfs`, `v2ray-plugin`) are reported as
     `sing-box • unsupported • shadowsocks_sip003_plugin` — find the real cause and fix it; bumping to
     sing-box 1.14 is allowed **only if** 1.14 has something 1.13.21 lacks;
  5. the recent TUN-once-root work made sudo prompts *more* frequent and random in the background — make
     it one real request, and never prompt from a background path;
  6. `shift+<n>` on a server row correctly replaces another server on port 208N, but when a **zapret
     strategy's exit** publishes on 208N it refuses with "busy by a foreign process" — the AUX pool is
     supposed to be **one** pool, so the action should take the slot whichever kind of occupant is on it.
- **The user's seventh request, issued after the first six were reported done** — the correction this
  report's §2.6 answers, quoted because the requirement is in the phrasing:

  > finish this inside the same iteration — you did not finish the zapret strategies. The zapret group is
  > **again** added by the zapret ecosystem install script into the list of groups as an ordinary group,
  > it is empty, although the list says it has 22 strategies. The point is that the zapret group must
  > **not** appear in the list of ordinary groups! It is a special **virtual** group which sits next to
  > `default` and is virtual. Work this out properly, architecturally, and implement the correct addition
  > and display.
- The user also asked for a working document that survives context compaction:
  `docs-working/nekotui-rs-iteration-17-working.md`. It is scratch, not a report; it holds the task
  statement, the per-issue diagnosis, the planned change and a status table.
- `docs/adr/ADR-0056` — one authorization spent on a setuid helper. It decided *how* root is obtained
  once; this iteration decides **who may ask** (ADR-0058).
- `docs/adr/ADR-0055` — the container-router bypass. Its reconcile is the mechanism that was asking.
- `docs/adr/ADR-0047` — an exit publishes from the shared AUX pool. It established the two occupants and
  made only the **exit** allocator respect them; ADR-0059 finishes the job.
- `docs/adr/ADR-0052` — a measurement is not a connection. It is why a **probe** exit is the one
  occupant the eviction refuses to displace.
- `docs/adr/ADR-0037` — the raw-tier UI must not claim a state it is not in. Extended here from the
  *header* to the *group row* (ADR-0060) and from a *state* to a *capability* (ADR-0061).
- `docs/adr/ADR-0005` — the sing-box policy and the pinned upstream version. Examined and deliberately
  not moved (ADR-0061 decision 4).
- **The upstream documentation**, read as the specification for issue 4: sing-box's Shadowsocks outbound
  documents `plugin` as "implemented internally; only `obfs-local` and `v2ray-plugin` are supported".
  Re-checked during this iteration against the current documentation, and it is true of 1.14 as well as
  of the pinned 1.13.21.

## 2. What was done

### 2.1 A child of the TUI never inherits the terminal (ADR-0057) — issue 2, and half of 5

**The report and what it actually was.** `d` wrecked the frame; the service itself was fine. The cause is
one line of Rust that is correct in every other program: `std::process::Command::status()` (and the
`tokio` one) **inherit stdin, stdout and stderr**. The TUI renders on the **alternate screen** with **raw
mode** on, so the terminal is not a stream of text a child may append to — it is a canvas `ratatui` owns
and repaints by computing a **diff** against the buffer it believes is on screen. A child that writes one
byte invalidates the premise of the diff: the frame scrolls, the cursor moves to a place the buffer does
not describe, and every later repaint draws the correct frame into the wrong place. The shift, the
duplication and the displaced regions are **one** misplaced repaint, not several bugs.

The reported string is `launchctl`'s own, and it is produced by **polling** rather than by the `d`
keystroke alone: `service::status()` runs `launchctl print gui/<uid>/app.nekotui.nekotuid`, and when the
job is not loaded — the normal state of a machine that never installed the service — it prints
`Could not find service "app.nekotui.nekotuid" in domain for user gui: 501` to **stderr**. `status()` is
reached from the periodic service-status refresh and from `Action::Service`, `Action::Engine` and
`Action::Autostart`.

**Fifteen call sites, one defect.** The sweep found the same shape in:

* `service::status`, `service::autostart_enabled` and `service::command` (the last is what `d` reaches:
  `launchctl bootout`/`bootstrap`/`kickstart` chatter), plus the `systemctl --user` and `schtasks` arms;
* `elevation.rs`: the `sudo -n -v` probes, the Linux `pkexec` path, the interactive askpass, and **the
  60-second lease keepalive**;
* `system_proxy.rs` (`gsettings set`), `identity.rs` (Windows `cmd /C exit 0`);
* `xray/mod.rs`, `supervisor.rs` and `recovery.rs` (three `/bin/kill` call sites).

**The fix.** `neko_platform::process` gains `run_quiet`, `run_quiet_with_env` and `run_quiet_at`, all
spawning with `stdin(null)`, `stdout(piped)`, `stderr(piped)` and returning the captured `Output`. Every
site above is routed through one of them. The name states the rule: **no child of this application may
write to the terminal the application is drawing on.**

Three consequences worth stating separately:

* **The diagnosis is not discarded, it is moved.** `process::stderr_text(output)` returns the child's
  trimmed stderr, and `service::command` now puts it in the returned error's `detail`. `launchctl`,
  `systemctl` and `pfctl` all explain themselves on stderr and nothing on stdout, so a failure reporting
  only the exit status would throw away the one sentence that says what went wrong.
* **`stdin` is `/dev/null` for a second reason that is not about rendering at all:** a child that
  inherits stdin can consume the user's keystrokes, and a keystroke the child eats is one the TUI never
  sees.
* **The interactive askpass is captured too.** The password dialog is `osascript`, which is what
  `SUDO_ASKPASS` exists for, so nothing user-facing is lost — and a *denied* authorization can no longer
  scribble `sudo:` diagnostics into the frame, which is the same defect in the place a user would be
  least able to see past it.

A non-zero exit status is still **not** an error: probing whether a job is loaded is *supposed* to fail
when it is not, and the caller decides what a failure means.

### 2.2 A background reconcile never asks for a password (ADR-0058) — issue 5

**The report and its two causes.** The TUN-once work made the prompt *more* frequent and random in the
background.

1. **The reconcile authorized before it knew it had work.** `coordinator::sync_container_bypass` called
   `elevation::tun_bypass_commands(...)`, and *building the commands is what raises the prompt* — the
   function calls `authorize_macos_sudo` as part of construction — **before** it consulted
   `bypass::packet_filter_document()`. So a TUN with **no container router** to keep out of it, which is
   the common case on a machine with no containers running, opened an askpass dialog and then wrote
   nothing. The `!tun_running` branch did the same: it authorized in order to run a `pfctl -F` over an
   anchor that was already empty.
   And `sync_container_bypass` is called from the runtime **health tick**, which runs about once a second
   whether or not anyone is at the keyboard, so the prompt could appear while the user was doing nothing.
   The router set changes whenever containers come and go, so the watch guarding the reconcile kept
   invalidating itself.
2. **The keepalive wrote to the terminal.** The 60-second `sudo -n -v` printing `sudo: a password is
   required` into the frame is §2.1's defect seen from the authorization side.

**The fix.**

* `elevation::Prompt` has two variants — `Allowed` (a user action; a dialog is the correct answer to "I
  need root") and `Never` (a background caller; spend an authorization that is already live or fail).
  It is a **required argument** of `tun_bypass_commands` and `authorize_macos_sudo`, not a default,
  because a default is a decision made once and silently inherited by whichever caller is added next.
  The compiler now asks every new caller the question the defect was made of: *did a person ask for
  this?*
* `sync_container_bypass` **decides first and authorizes second**: `!tun_running` with no rule of ours in
  the kernel, or `tun_running` with no document to load, both return before a command is built — and both
  call the new `record_bypass_watch`, which is what makes the next tick a comparison of two values rather
  than a question. The watch is still recorded **only after work succeeded** on the paths that do work, so
  a step that failed is retried rather than remembered as done; `stop_all` depends on that.
* The three call sites are named in the code: the **health tick** is `Prompt::Never`, the **TUN apply**
  the user caused is `Prompt::Allowed` (the one place a dialog is right), and **`stop_all`** is `Never`,
  because a shutdown is not a place to ask for a password and it does not have to — clearing an anchor
  this process installed is exactly the work a live authorization or the helper covers.
* A non-interactive caller that has no live authorization returns `ErrorCode::TunAuthorizationRequired`,
  which the tick logs and carries on from. That is not a degradation: a rule that could not be installed
  means a tunnel-captured exit, which is the behaviour before the bypass existed and is strictly better
  than a password prompt appearing while the user is reading something else. The next **user** action
  requests the one authorization. `Prompt::Never` forbids *asking*, not *spending*: the setuid helper
  (ADR-0056) needs no prompt at all, and `sudo -n` succeeds while the lease is live.

### 2.3 The AUX pool is one pool, and its occupants displace each other (ADR-0059) — issues 1 and 6

**One defect, two reports.** The pool is `2081..=2095` — fifteen ports, one per AUX slot the runtime
model can hold (`exit::HOST_PORT_BASE = 2081`, `HOST_PORT_SPAN = 14`, `exit_slot_port(slot) = 2081 + slot
- 1` for slot `1..=15`). The runtime's own SOCKS base is 2080, so its AUX connections live at 2081, 2082,
… — **the same ports**, by design.

The reservation was **one-directional**:

* `exit_port_reservations` unions the runtime's *applied* and *desired* ports into the set the **exit**
  allocator avoids. ✔
* The **runtime** allocator did not return the favour. `find_available_port` checked only the ports the
  runtime already owned plus `ports::is_free`, and it searched **128 ports upward** from the primary —
  straight out of the pool and into the 2200s. A *running* exit is caught by the bind probe, but a
  *planned* one is not (the gap between "the exit decided" and "the container is listening"), and neither
  is a port a removed container has not released yet.

So the two writers could each plan into the other's space, and each report is one side of the race:

* **Issue 6**: the runtime planned an AUX on 208N while an exit was (or was about to be) published there.
  `validate_requested_ports` ran its bind probe, found the port held, and reported
  `PortBusy: port 208N is busy by a foreign process` — true about the *bind*, false about the *owner*,
  because the holder was this product's own exit. `toggle_aux` evicted a **connection** on the slot and
  had no idea a container could hold it.
* **Issue 1**: the exit published first, then the runtime's AUX sing-box slot tried to bind 2081…2095, one
  inbound per connection. Every colliding inbound logged `bind: address already in use`, the slot never
  became ready, and the more connections there were the likelier the overlap — the reported ">3 groups"
  and the "lots of open ports". The Xray latency test's sidecar adds transient holders on the same machine
  at the same time, which is why the test made it worse.

**The fix, in three parts.**

1. **One owner, in the layer that can see both occupants.** The allocation is owned by `neko-control`,
   which is the only layer that reaches both the runtime handle and the container carrier. The runtime
   keeps its allocator as a **fallback**, but the fallback is now **bounded to the pool**
   (`AUX_POOL_SPAN`, taken from `exit::HOST_PORT_SPAN` rather than written as a literal so the two cannot
   drift) and reports a full pool as `PortBusy` instead of escaping it. The primary keeps its wide search
   (`PRIMARY_PORT_SPAN = 128`), because the primary is not an AUX channel: it has no slot number, nothing
   publishes over it, and its port is the one the user configured.
2. **A pinned slot is an eviction, in both directions.** `AppService::toggle_aux`'s pinned path already
   removed a connection that held the port; it now also calls the new `release_aux_exit(target)`, which
   stops the exit publishing there — **before** the plan is applied, so the port is released rather than
   raced for. The mirror is `AppService::zapret_enable_at`: if a connection holds the port it is taken off
   the slot first (`toggle_aux(holder, Some(port))`), and the slot is **re-checked** afterwards, failing
   with a message naming the holder rather than proceeding into `exit_up`'s refusal and reporting a
   collision one layer away from its cause.
3. **The one occupant that is not displaced, refused by name.** A **probe** exit is not displaced: it is
   a measurement's instrument rather than a channel (ADR-0052), and stopping it would silently end a test
   the user is running. `release_aux_exit` refuses with `Conflict` and a message that says the truthful
   thing — the slot is measuring a strategy and frees itself when the test finishes.

Everything else follows from "whose port is it?": a connection → release the connection; a running
transport exit → stop the exit; a running probe exit → refuse by name; free → nothing to do; a **foreign**
process → not an error here at all, because the plan's own port validation is the layer that names that
case. `release_aux_exit` probes the port first and only enumerates containers when the port is genuinely
held, because an empty slot is the common case and these are keystrokes.

### 2.4 A zapret group is deleted only when it holds no strategies, and never reads as empty (ADR-0060) — issue 3

**The report and its two causes.**

1. **The row said the group was empty.** `GroupSummary::server_count` is **`0` for a zapret group by
   construction** — the group holds strategies, not servers (handbook §1 п.4) — and the group modal
   rendered every stored group as `{name} · {kind:?} · {server_count} srv · rev {revision}`. So the row
   did not merely omit the count, it **asserted the wrong one**, and the user believed it. The count that
   describes the group was already on the row (`zapret_strategy_count`) and simply was not read.
2. **The delete was unconditional.** `delete_group` removed the row after only the "cannot delete the
   last group" guard, and `zapret_strategies.group_id` is `ON DELETE CASCADE`, so the catalog went with
   it — and the virtual `Zapret` view is a view over exactly those strategies, so the view emptied.

**The fix.** `delete_group` refuses a `GroupKind::Zapret` group that still holds strategies, with
`ErrorCode::Conflict`, the count in the message (`this group holds {n} zapret strategies; delete them
first`) and a `detail` that says why: a zapret group's strategies are removed with the group, and the
`Zapret` view is a view over exactly those strategies.

That is the same rule `update_group` already applied one function away — "a zapret group with strategies
cannot change kind" — so the store now treats *losing the strategies* the same way whether it happens
through a kind change or a delete. A genuinely **empty** zapret group still deletes cleanly and touches no
strategy, because there is nothing in it to touch; that is what the report asked for in its own words.

> **Decision 1 of ADR-0060 is superseded by ADR-0062, in the same iteration.** It made the stored row
> *readable* — `{zapret_strategy_count} strategies` instead of `0 srv` — and the user's seventh report is
> what showed that a readable row is a **more** convincing row, not a less dangerous one. The row is now
> not listed at all; see §2.6. Decision 2 (the delete guard) is unaffected and stands, and it is what
> ADR-0062 calls the second line of defence.

Decision 2 is fixed because either half alone leaves the report true: fixing only the guard would leave
the lie (a user refused a delete for a reason the row never explained), and fixing only the row would
leave the cascade armed for anyone who deleted the group deliberately. ADR-0062 adds the third: the row
is not shown, so neither the lie nor the cascade has a row to start from.

### 2.5 A SIP003 plugin is judged by its canonical name, after its value is decoded (ADR-0061) — issue 4

**The report, and why the version pin is not the answer.** `ss://` links with a SIP003 plugin were marked
`sing-box • unsupported • shadowsocks_sip003_plugin`. The pinned runtime is `1.13.21`, and sing-box
implements SIP003 internally with **exactly two** supported values — `obfs-local` and `v2ray-plugin` —
which is equally true of 1.14. So a bump would have bought nothing, and there were two real defects on
our side.

1. **The plugin name was not canonicalized.** `known_sing_box_shadowsocks_plugin` (the importer) and the
   compiler's own allowlist both accepted only `obfs-local` and `v2ray-plugin`. But `simple-obfs` is the
   *project* name of the plugin whose SIP003 binary is `obfs-local`, and `obfs` is another spelling of the
   same thing. Both are emitted in the wild and both name a plugin sing-box already supports, so the
   correct response to an alias is to **translate** it — which is what the product was not doing.
2. **The plugin value was split before it was decoded.** `parse_ss` splits the `plugin` query value on the
   first `;` to separate the name from its options, and `url::form_urlencoded::parse` decodes **once** — so
   a value percent-encoded **twice** (common when a subscription re-encodes a whole URI) arrives with
   `%3b` where the separator should be. The split finds no separator, the *entire option string* becomes
   the "plugin name", and the allowlist rejects it. That is precisely the reported message, where the
   "plugin name" is `v2ray-plugin%3bmode%3dwebsocket%3bpath%3d…`.

**The fix.** `neko_domain::canonical_sip003_plugin` maps a plugin name, trimmed and case-insensitively,
to the name sing-box uses (`obfs-local`/`simple-obfs`/`obfs` → `obfs-local`, `v2ray-plugin` →
`v2ray-plugin`) and answers `None` for a plugin this build genuinely cannot run. It lives in
`neko-domain` because **two crates have to agree on it** — the importer's normalizer, which decides
whether a server is marked runtime-incompatible, and the compiler, which refuses to emit a plugin it
cannot name. A second copy is a second answer, and the failure mode of the two drifting is a server the
importer accepts and the compiler rejects, or the reverse, which is worse because it is silent.

The normalizer stores the **canonical** name, so nothing downstream has to know that `simple-obfs` and
`obfs-local` are the same binary, but it keeps the **original** spelling in the message when it reports a
plugin it does not recognize — a message about a plugin has to quote what the link used or the user cannot
find it in their own subscription. The compiler keeps its own check as a backstop, because it is reachable
with a spec that never went through the importer (a stored row from an older build, an edited server), and
its error message quotes the name lowercased and trimmed.

`split_shadowsocks_plugin` percent-decodes the value **only when there is no `;` already**, and keeps the
decoded form only if the decode *produced* a `;`. A value that already has its separator is left exactly
as it arrived, so an option string that legitimately contains a `%xx` escape — `path=/a%20b` — is never
rewritten into something else. An unconditional decode would have been right about the double-encoded
defect and quietly wrong about the ordinary case.

**The pin does not move**, and that is recorded rather than left implicit: the user explicitly permitted a
bump, and a later reader who sees `1.13.21` unchanged should be able to find out that it was considered
and refused for a stated reason.

### 2.6 The raw tier's storage partition is not a group the user manages (ADR-0062, superseding ADR-0060 decision 1) — issue 7

**The report, and why the first fix was not enough.** The user reported the *same symptom* a second time,
in stronger terms: the zapret group is "**again**" in the list of ordinary groups, and the requirement is
that it "must **not** appear in the list of ordinary groups" — it is a **virtual** group that sits next to
`default`.

The stored row is not a mistake by the install script, and that is the part that took a second look.
`just zapret-ctr-setup` → `scripts/zapret-ctr.sh import` → `nekotui zapret import` →
`ZapretService::ensure_group` → `db.create_group("zapret", GroupKind::Zapret, None)`. That row is
**required**: `zapret_strategies.group_id` is a `NOT NULL` foreign key into `groups(id)`
(migration `0004_zapret.sql`), so the strategies need a parent to hang from, and the parent is also what
lets `ON DELETE CASCADE` clean them up. It is the raw tier's **storage partition** — a place strategies
are stored — and it carries no servers at all, because `zapret_strategies` and `servers` are different
tables.

The defect is therefore not that the row exists; it is that the row was **listed**. `AppService::groups()`
and `AppService::bootstrap()` returned `db.list_groups()` verbatim, so the same catalog appeared twice in
the `G` modal — once as the stored row, and once as the virtual entry ADR-0036 built, which is the entry
§4 of `zapret-open-work.md` specifies as *"first in the group list, next to `default`"*. And the half that
looked manageable was the half a user acts on: that is exactly how ADR-0060's cascade came to be reachable
at all.

**The fix is a boundary, not a renderer.**

1. **One predicate, on the kind.** `GroupKind::is_user_group()` is
   `matches!(self, Manual | Subscription)` — a `const fn` on the domain type, so the question "is this a
   group a user manages?" is answered in one place. `Manual`/`Subscription` are groups a user creates,
   names, sorts and deletes; `Zapret` is the raw tier's storage.
2. **`neko-control` applies it**, because that is the layer the TUI, the CLI and `GET /v1/groups` /
   `GET /v1/bootstrap` all read. `AppService::groups` and `AppService::bootstrap` filter through
   `crate::groups::user_groups`. The bootstrap is the load-bearing one: it is how the TUI gets its
   **first** list, so a partition left in it would be a row the `G` modal renders before any reload could
   take it away.
3. **The store stays raw, deliberately.** `ZapretService::catalog` walks the partitions to build the
   virtual view, `ensure_group` looks one up by name to find the partition to import into, and
   `export_json_v1` / `legacy_backup` need them or a backup would not be lossless. A store that hid them
   would have to grow a second, unfiltered accessor — the same rule in two shapes, one of which would
   eventually be missed. The store's `delete_group` guard from ADR-0060 stays as the second line of
   defence.
4. **The mutations refuse a partition, and say how to reach one.** `create_group`/`update_group` refuse a
   non-user `kind`; `rename_group`/`update_group`/`delete_group` refuse a non-user target. All five raise
   one error from one constructor (`not_a_user_group`) whose `detail` names `nekotui zapret` as the route
   that owns partitions — because the question a user has when they hit this is "then how do I add a
   strategy", and that answer is not in the error's title. The rule holds even though the list already
   hides the row: the HTTP API addresses a group by id, and a rule that holds only because a list happens
   not to show a row lasts until the next client.
5. **`reorder_groups` completes the visible permutation with the partitions.** `neko-store::reorder_groups`
   insists on *every* group exactly once — a contract worth keeping, because a partial list would
   renumber the rows it names and leave the rest interleaved at whatever values they held — but the caller
   can only see the user's groups. `crate::groups::complete_group_reorder` appends the partitions in their
   stored order; their absolute position is deliberately not preserved, because nothing a user sees
   depends on it and the only thing that does — the order the virtual view lists them in — is their order
   *relative to each other*. A reorder that names a group the list would not have shown, or names one
   twice, is refused rather than repaired: that is a caller that has drifted from the boundary.
6. **The TUI asserts the invariant rather than trusting the daemon.** `UiState::groups` is documented as
   holding only managed groups, and `UiState::set_groups` is the single funnel every assignment goes
   through — the bootstrap fills the field as `Vec::new()` and then calls the funnel, so the one place a
   filter is easy to forget is the one place it cannot be. It calls `neko_control::user_groups`, the same
   function `AppService::groups` uses, which also corrects a TUI talking to a daemon of an **older** build.
   The funnel also re-derives the one thing that names a group — `TrafficConnectionMeta::group_label` is a
   name lookup with an id fallback, so a list that changed without the label following would leave the
   traffic header showing a UUID where it used to show a name. That is the same class of defect one layer
   down, and it is why the funnel does both: it also makes the *order* of `from_bootstrap`'s two
   derivations non-load-bearing.
7. **With that stated, `group_manager_rows`' `match` on the kind is deleted.** The strategies now appear
   exactly once, under the virtual entry the raw tier owns, and a managed row's contents are always
   `{n} srv`. The branch was removed rather than kept as a safety net: a net that catches an invariant
   violation by rendering it *legibly* is how this defect survived an iteration.

No schema change and no migration: the partition keeps its meaning and its `NOT NULL` FK, and
`CURRENT_SCHEMA_VERSION` does not move. What changed is who is allowed to *see* the row.

### 2.7 The Primary is a role, the block has one base port, and the view opens without waiting (ADR-0063, ADR-0064, ADR-0065) — issues 8, 9 and 10

**Issue 8 — AUX with no Primary promoted the server to Primary.** Two halves. The *action*: `toggle_aux`
opened with `if applied.connections.is_empty() { return connect_primary(server_id).await }`, so with
nothing connected `+` / `shift+<n>` put the server on the **base** port instead of an AUX slot — and
`shift+1`, which names `base+1`, landed on `base`. The *model*: removing the shortcut was not enough,
because `DesiredRuntime::normalize` **forced** index 0 to be the Primary, so an AUX-only set was not
representable and the shortcut was what hid that. `normalize` now **preserves** the role — moving a
flagged member to the front when one carries the flag and promoting nothing otherwise — and the type
exposes `primary()`, `aux()` and `has_primary()`. Every reader that wrote `connections[0]` now asks one of
them: `compile_plan` renders a Primary slot only when the role is held, `compile_aux` iterates `aux()`
(`.skip(1)` would drop a real AUX on an AUX-only set), and the coordinator's `preserve_role_ports`,
`assign_missing_ports`, applied mapping and Xray guard all read the flag. The ceiling is the **block**
(one Primary plus `ports::AUX_SLOTS`) rather than a flat 16, so a plan with no Primary has one fewer
member. `toggle_aux` never changes the role in either direction — the promotion-on-removal path went with
the shortcut, because it was the other half of the same defect. TUN and the system proxy need a Primary
(its config carries the bridge, and the proxy dials its port), and the first cut of this change made both
**refuse** an AUX-only set — which lost the behaviour the empty-runtime path already had: **nothing
connected** used to start the persisted selection (`profile.selected_server_id`, what the last connected
server left behind, surviving a restart). AUX-only added a second such state, so both actions now
**resolve** a Primary through one shared `ensure_primary`: the persisted selection (promoted if already in
the set, added if not), else the first connection already up, else the action's own "select a server"
refusal (TUN and the system proxy each name themselves). A promoted connection's port is cleared so the
role lands on the block's **base**, not the AUX slot it held. `compile_plan` still refuses a TUN plan with
no Primary, because it is a pure function reachable without going through `toggle_tun`. The **header**
gains its sixth state:
`UiState::aux_only_active()` = `!primary_active() && runtime_slot_ready(Aux)`, labelled `AUX` and painted
on `theme::HEADER_AUX_SURFACE` — a step **lighter** than `HEADER_IDLE_SURFACE`, `neutral`, because there is
no mode colour to borrow. Before it, an AUX-only runtime fell through to `SERVER SELECTED` or `RUNTIME
OFF`: the screen said nothing was running while a listener was answering.

**Issue 9 — one base port.** The block (Primary on `base`, AUX slots `base+1 ..= base+15`) was spelled in
four places, and the two that mattered were literals: the runtime's AUX search derived from `socks_port`
correctly, but `exit::HOST_PORT_BASE = 2081` did not, so `socks_port = 3055` moved the AUX listeners to
3056 while every zapret exit stayed on 2081 — two subsystems silently published into two different pools,
which nothing failed loudly about. `neko_domain::ports` now owns the block: `DEFAULT_BASE_PORT`,
`AUX_SLOTS`/`AUX_SPAN`, `aux_port`/`aux_range`/`is_aux_port`, the environment variable's *name* and
`parse_base_port` — pure, and in the domain crate because `DesiredRuntime::normalize` states the ceiling in
terms of the same count. `AppConfig::socks_port` is documented as **the base port** and defaulted from it,
and `load_or_create` applies `NEKOTUI_BASE_PORT` **in memory, never written back** — a launcher flag is not
a configuration change — with a malformed value a **refusal** rather than a fallback, because a user who
asked for 3055 and silently got 2080 would read the wrong ports off a screen that looks like it works.
`exit::HOST_PORT_BASE` is **deleted**, not re-pointed (a second literal *is* the defect): `HOST_PORT_SPAN`
is `ports::AUX_SPAN`, the exit allocator takes `ZapretService::base_port`, and
`neko_control::exit_slot_port(base, slot)` is a thin call to `ports::aux_port`, so the server-row mapping
and the exit-slot mapping are literally the same function. The TUI never invents a port: it reads the
owner's base from `InfoSnapshot::base_port` (`serde(default)` for older daemons), which is the only honest
answer in remote mode, where there is no local configuration. `just run-package-port base="2080"` runs the
staged bundle with the block moved, defaulting to 2080 and passing a written number through unpersisted.

**Issue 10 — the view entry waited on two reads.** `enter_zapret_view` called `refresh_zapret_state`
**synchronously** before flipping `zapret_view`, and that function is two `rt.block_on(client.…)` calls — a
catalog read (a store query plus a catalog read) and an engine snapshot — so the keystroke waited for two
round trips. An ordinary group switch is one `set_current_group` and is under 100 ms; that is the budget.
The rule was already written two functions away: the container-router check is *asynchronous* precisely
because opening the view must not wait. `enter_zapret_view` now flips the view first and requests one
`PendingZapret` on the Tokio runtime, polled in `run_blocking` in the same place `PendingImport`,
`PendingPlane` and `PendingRouter` are polled. The two halves are one task returning
`ZapretReads { catalog, engine }`, so a finished read writes both surfaces together rather than at two
moments, and both are best-effort because a transient failure must not stop the view opening.
`place_zapret_cursor` is shared by the entry (from whatever the TUI already held) and the late catalog, and
is a no-op when a cursor exists. The startup read stays synchronous on purpose: it is once, before the
first frame, where there is no frame to delay.

## 3. Changed and deleted files

Nothing was deleted.

| File | Change |
|---|---|
| `crates/neko-platform/src/process.rs` | **the iteration's centre** — `run_quiet`, `run_quiet_with_env`, `run_quiet_at`, `stderr_text`, and the module explanation of the alternate screen and the diff repaint |
| `crates/neko-platform/src/service.rs` | all four `Command` sites routed through `run_quiet_at`; `command()` returns the child's trimmed stderr as the error's `detail` |
| `crates/neko-platform/src/elevation.rs` | `Prompt` (`Allowed`/`Never`) as a required argument; the six inheriting sites routed through `run_quiet`; `tun_bypass_commands` and `authorize_macos_sudo` gated on it; the keepalive stops inheriting |
| `crates/neko-platform/src/identity.rs`, `system_proxy.rs` | one inheriting site each |
| `crates/neko-runtime/src/coordinator.rs` | `sync_container_bypass` decides before authorizing and takes `Prompt`; `record_bypass_watch` (now infallible) records the no-work answer; the three call sites classified; `AUX_POOL_SPAN`/`PRIMARY_PORT_SPAN`; bounded `find_available_port`; two new tests |
| `crates/neko-runtime/src/xray/mod.rs`, `supervisor.rs`, `recovery.rs` | the `/bin/kill` and `term_command` sites stop inheriting |
| `crates/neko-runtime/src/singbox/compiler.rs` | the Shadowsocks outbound uses the shared canonicalization; a new test |
| `crates/neko-domain/src/server.rs` | `canonical_sip003_plugin` and its doctest — the mapping's one home |
| `crates/neko-import/src/normalize.rs` | the SIP003 block uses the shared mapping; `split_shadowsocks_plugin` decodes before splitting; `percent_decode`; three new tests |
| `crates/neko-store/src/actor.rs` | `delete_group` refuses a non-empty zapret group; a new test |
| `crates/neko-domain/src/group.rs` | `GroupKind::is_user_group()` and the variant doc that says a `Zapret` row is storage, not a group; a new test |
| `crates/neko-control/src/groups.rs` | **new** — the boundary: `user_groups`, `complete_group_reorder`, and the argument for putting the rule here; five tests |
| `crates/neko-control/src/app.rs` | (a) **the boundary** — `AppService::groups` **and `bootstrap`** filter through it; `require_user_group` + `not_a_user_group`; `create_group`/`update_group` refuse a non-user kind; `reorder_groups` completes the permutation. (b) the AUX work — `release_aux_exit`; `toggle_aux`'s pinned path evicts an exit; `zapret_enable_at` evicts a connection and re-checks |
| `crates/neko-control/src/lib.rs` | `pub mod groups;` and the `user_groups` re-export (`complete_group_reorder` deliberately **not** re-exported — how a reorder reaches the store is `AppService`'s business) |
| `crates/neko-tui/src/state.rs` | `UiState::groups`' invariant documented; `UiState::set_groups` as the single funnel (filter + the traffic label re-derived); `from_bootstrap` goes through it; `group_partition_tests` |
| `crates/neko-tui/src/app.rs` | the five `state.groups = …` assignments become `state.set_groups(…)`, and the now-redundant explicit `refresh_traffic_connection_group_label()` at the `GroupsChanged` site is dropped |
| `crates/neko-tui/src/modal/mod.rs` | the kind branch in `group_manager_rows` **deleted**; `the_stored_zapret_partition_is_not_a_row_of_the_modal` replaces ADR-0060's row test |
| `crates/neko-control/src/zapret.rs` | `runtime_port_holder` + the pure `snapshot_port_holder`; the pinned-port guard in `exit_up_with`; four new tests |
| `scripts/verify-static.py` | the SIP003 invariant repointed at the mapping's new home and strengthened to assert the alias arms literally; a **new** invariant asserting the group boundary statically |
| `docs/adr/ADR-0057…ADR-0062` | **new** — one ADR per decision, six in total; ADR-0060's header and decision 1 carry the supersession note |
| `CHANGELOG.md`, `project.json` | the iteration's record |
| `docs-working/nekotui-rs-iteration-17-working.md` | **new** — scratch, written so the work survives a context compaction; not a report |

### Batch 2 — issues 8, 9 and 10 (ADR-0063–ADR-0065)

| File | Change |
| --- | --- |
| `crates/neko-domain/src/ports.rs` | **new** — the one distribution block: `DEFAULT_BASE_PORT`, `AUX_SLOTS`/`AUX_SPAN`, `primary_port`/`first_aux_port`/`last_aux_port`/`aux_port`/`aux_range`/`is_aux_port`, `BASE_PORT_ENV`, `MAX_BASE_PORT`, `parse_base_port`, and five tests |
| `crates/neko-domain/src/runtime.rs` | `normalize` preserves the role and bounds the AUX count by the block; `primary()`, `aux()`, `has_primary()`; four tests |
| `crates/neko-domain/src/dto.rs` | `InfoSnapshot::base_port`, `serde(default)` |
| `crates/neko-platform/src/config.rs` | `socks_port` documented as the base port; `with_base_port_override`; `load_or_create` applies `NEKOTUI_BASE_PORT` |
| `crates/neko-runtime/src/singbox/compiler.rs` | the Primary slot is optional; `compile_aux` iterates `aux()`; the TUN-without-Primary refusal |
| `crates/neko-runtime/src/coordinator.rs` | `preserve_role_ports`/`assign_missing_ports` are role-aware; `apply_runtime` writes `primary: conn.primary`; the Xray guard asks `aux()`; the AUX test derives from `ports` |
| `crates/neko-runtime/src/zapret/exit.rs` | `HOST_PORT_BASE` **deleted**; `HOST_PORT_SPAN = neko_domain::ports::AUX_SPAN`; the module doc and the pool test repointed |
| `crates/neko-runtime/src/zapret/mod.rs`, `ports.rs` | the removed re-export and the doc reference |
| `crates/neko-control/src/zapret.rs` | `ZapretService::base_port` (from the owner), `exit_slot_port(base, slot)`, `allocate_exit_port`, the exit range check; tests use the base |
| `crates/neko-control/src/app.rs` | `info()` fills `base_port`; `toggle_aux` stops promoting and sizes its ceiling to the block; `ensure_primary` (shared) plus `toggle_tun` and `set_system_proxy` resolving a Primary on an empty/AUX-only set; `zapret_service` passes the base |
| `crates/neko-control/tests/zapret_slice.rs` | the read-only service builders pass the base |
| `crates/neko-tui/src/state.rs` | `UiState::base_port`; `aux_only_active()`; two tests (the predicate, and the owner's base reaching the TUI) |
| `crates/neko-tui/src/theme.rs`, `render.rs` | `HEADER_AUX_SURFACE`; the sixth `header_mode` branch; a header test |
| `crates/neko-tui/src/app.rs` | the two pinned-slot call sites read `state.base_port`; `PendingZapret`/`ZapretReads`/`request_zapret_read`/`apply_pending_zapret`/`place_zapret_cursor`; the poll; `enter_zapret_view` requests instead of awaiting |
| `bins/nekotui/src/zapret.rs` | the read-only and session builders take the base from the configuration |
| `justfile` | `run-package-port` |
| `scripts/verify-static.py` | the header invariant extended with the AUX state; three new invariants (the role, the block, the non-blocking entry) |
| `docs/adr/ADR-0063…ADR-0065` | **new** — the base port, the role, and the view entry |
| `CHANGELOG.md`, `project.json` | the iteration's record |

## 4. Checks

Run after the last edit of the iteration, so these numbers are the tree's current state.

| Command | Status | Result |
|---|---|---|
| `cargo fmt --all -- --check` | passed | clean (re-run after the last edit) |
| `cargo check --workspace --all-targets --all-features --locked` | passed | finished, **zero warnings** |
| `cargo test --workspace --locked --no-fail-fast` | passed | **675 passed; 0 failed; 1 ignored** (per-crate lib: `neko-tui` **116**, `neko-runtime` **212**, `neko-import` **123**, `neko-control` **73**, `neko-platform` **40**, `neko-store` **26**, `neko-domain` **34**, `neko-api` **6**, plus the bins, the three `neko-runtime` integration targets, `neko-control`'s `zapret_slice` and one doctest). This iteration adds **22 test functions**: 4 `snapshot_port_holder` tests and 2 AUX-pool tests in `neko-control`/`neko-runtime`, 1 `delete_group` guard test, 3 SIP003 import tests, 1 compiler canonicalization test, the `canonical_sip003_plugin` doctest, and **9 for the group boundary** — 5 in `neko-control/src/groups.rs`, 1 in `neko-domain/src/group.rs`, and 3 in `neko-tui/src/state.rs`'s `group_partition_tests` (the filter, the bootstrap, and the traffic label `set_groups` re-derives). The modal's `a_zapret_group_row_counts_strategies_rather_than_servers` was **replaced** by `the_stored_zapret_partition_is_not_a_row_of_the_modal`, because the row it asserted is now required not to exist. **Batch 2** adds the role tests in `neko-domain/src/runtime.rs` (the AUX-only set, the role moved first, the block-sized ceiling, the cleared plan), the header test in `render.rs`, and `neko-tui/src/state.rs`'s `aux_only_active` and owner-base tests; the exit pool test was **replaced** rather than deleted — it now derives the block from `ports` instead of the deleted `HOST_PORT_BASE` |
| `/Users/user/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3 scripts/verify-static.py` | 83 passed, 1 failed | the failure is the pre-existing `check_archive_hygiene` (bans `.git`/`target`/`dist` inside any checkout) — unchanged and unrelated. **The SIP003 invariant was repointed, not deleted**: it used to assert `known_sing_box_shadowsocks_plugin` inside `normalize.rs`, which no longer exists, so it now asserts the mapping's one home and — stronger than before — the three alias arms literally, plus that *both* callers use it. Without that edit the gate would have reported the same defect the ADR fixes, one layer up. **A new invariant was added for the group boundary** (`the group list holds the user's groups and never the raw tier's storage partition`), asserting the predicate, both filtered readers, the completed reorder, the mutation guards, the TUI funnel, and — the part that keeps the fix from being undone by a well-meaning "safety net" — that the kind branch is *absent* from `group_manager_rows` |
| `cargo clippy -p <crate> --lib --all-features --no-deps` | **zero new warnings** | measured properly rather than asserted: `git stash push` over the 16 changed crate files, count, `git stash pop`. Baseline → current, real warning counts: `neko-domain` 1→1, `neko-import` 7→7, `neko-platform` 12→12, `neko-store` 27→27, `neko-runtime` **32→31**, `neko-control` 9→9, `neko-tui` 28→28. `neko-runtime` ends **one below** its baseline because rewriting `sync_container_bypass`'s no-work condition removed an `unnecessary_not`. Two warnings the work did introduce were found and fixed rather than counted: `record_bypass_watch` returned a `Result` it could never fail with (`unnecessary_wraps`), and the new `if let`-shaped plugin branch had been written as a `match` (`single_match_else`). **Re-measured after the ADR-0062 work**, which is the last change of the iteration: `neko-domain` 1, `neko-control` 9, `neko-tui` 28 — all three identical to the figures above, so the boundary added no warnings either. **Re-measured again after batch 2** (`neko-domain` 1, `neko-platform` 12, `neko-import` 7, `neko-store` 27, `neko-runtime` 31, `neko-tui` 28) and once more after the TUN/system-proxy resolution: every touched crate is at or below its baseline, so the role, the base port, the non-blocking entry and the shared `ensure_primary` added no warnings. `neko-control` ends **one below** its 9 (8), because `toggle_aux`'s `expect("cursor position checked")` became a `filter`, which removed a panic path as well as the lint |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | pre-existing and recorded in `project.json.knownLimitations`: `-D warnings` fails compilation of `neko-import`/`neko-platform`/`neko-store`, so every crate depending on them — including `neko-runtime`, `neko-control` and `neko-tui` — is never compiled at all. The per-crate form above is the substitute, and it is why the baselines are per-crate |

**Counting method, stated because it changed a number.** `grep -c "^warning:"` over clippy's output
counts clippy's own trailing summary line (`\`neko-runtime\` (lib) generated 32 warnings`), so it reads
one higher than the real figure. The table above uses the summary line's own number. The first pass of
this iteration's measurement used the naive form and produced a spurious `+1` for `neko-runtime`; it was
the counting, not the code, and the stash-based comparison is what settled it.

## 5. Decisions

1. **One helper, not fifteen edits** (ADR-0057). The defect had fifteen authors and one cause, and a fix
   applied site by site would have left the sixteenth site to be found by a user. The rule is stated over
   the *terminal*, not over the keystroke paths, which is what brought the 60-second background keepalive
   inside it — the worst instance, and the one no keystroke-shaped rule would have caught.
2. **Diagnostics are moved, not discarded** (ADR-0057 decision 2). Capturing stderr would have been a
   regression if it meant losing `launchctl`'s explanation; it does not, because the text goes into the
   error's `detail`. That is where a diagnostic belongs, and it is why the fix could be unconditional.
3. **`Prompt` is a required argument, not a default** (ADR-0058). The defect was a decision made by
   omission, so the fix is a signature the compiler enforces rather than a comment asking callers to be
   careful. A default would have been inherited silently by whichever caller came next.
4. **An authorization is spent on an action, never on a decision about whether an action is needed**
   (ADR-0058 decision 2). This is the ordering rule, and it is the whole of the "random prompt" fix: the
   reconcile now answers "is there work?" before it can raise a dialog.
5. **`Prompt::Never` forbids asking, not spending** (ADR-0058 decision 3). A background caller may use the
   setuid helper or a live `sudo` lease; it may not open a dialog. Without that distinction the tick would
   have had to stop doing its job entirely, which would have traded a prompt for a missing rule.
6. **The pool has one owner, in the layer that can see both occupants** (ADR-0059 decision 1).
   `neko-control` is the only layer reaching both the runtime handle and the container carrier. The
   runtime's allocator survives as a fallback **bounded by the exit side's own span**, taken from
   `exit::HOST_PORT_SPAN` rather than written as a literal — one source of truth for the range, and the
   two cannot drift.
7. **A pinned slot is an eviction, and the two directions are the same rule** (ADR-0059 decision 2). This
   is what makes the pool one pool *from the user's side* and not only in the allocation code. The
   post-condition is checked rather than assumed, so a failure names the holder instead of reporting a
   collision one layer away from its cause.
8. **A probe exit is not a channel** (ADR-0059 decision 3, extending ADR-0052). It is the one occupant the
   eviction refuses to displace, because stopping it would silently end a measurement the user is
   running — so the refusal is by name, and the message says the slot frees itself.
9. **A group's row must describe what the group holds** (ADR-0060 decision 1) — **superseded by
   decision 14 below, in the same iteration.** `server_count` is `0` for a zapret group by construction,
   so the row asserted a state the group was not in, and the counts are mutually exclusive, which is what
   makes the kind the correct discriminator. The reasoning was sound and the conclusion was wrong: the
   right move was not to make the row honest but to stop showing it.
10. **The store refuses the delete that would cascade, and the precedent already existed** (ADR-0060
    decision 2). `update_group` already refused a kind change while the losing side was non-empty; the
    delete now applies the same rule. A genuinely empty group still deletes — the guard is on the
    contents, not on the kind. **Unaffected by ADR-0062** and now the second line of defence.
11. **The alias table has one home** (ADR-0061 decision 1). Two crates must agree on which plugins this
    build runs, and a second copy is a second answer whose failure mode is silent disagreement.
12. **Decode only when the decode is what introduces the separator** (ADR-0061 decision 3). An
    unconditional decode would have fixed the reported defect and broken the ordinary `%xx` case — a fix
    that trades one reported bug for an unreported one.
13. **The upstream pin does not move** (ADR-0061 decision 4). The user permitted a bump *if* 1.14 had
    something 1.13.21 lacks; it does not, so a bump would have been a large unrelated change — six target
    hashes and a re-verification of every compiler output — purchased to fix a defect that was ours. The
    refusal is recorded, because a later reader who sees the version unchanged must be able to find out it
    was considered.
14. **The zapret storage partition is storage, and the list is a *read* boundary** (ADR-0062). The row is
    required — `zapret_strategies.group_id` is `NOT NULL` — so the defect is not its existence but its
    visibility, and the fix belongs where visibility is decided. Three placements were considered and two
    rejected: **not in the store**, because `ZapretService::catalog` and `ensure_group` need the
    partitions and a store that hid them would need a second, unfiltered accessor (the same rule in two
    shapes); **not in a view**, because the `G` modal's cursor, the `[`/`]` order and the bar's `i/n` all
    read one permutation and a row list filtered in one place while the cursor is computed in another is
    exactly the drift `group_manager_rows` warns about. `AppService` is the layer every consumer already
    reads from, so the rule goes there once. One predicate (`GroupKind::is_user_group`) is what makes it
    one rule rather than three filters that agree today.
15. **An invariant the code relies on is stated where it is relied on, not defended at each reader**
    (ADR-0062 decision 3). `UiState::groups` documents what it holds and `set_groups` is the single funnel
    that makes it true; `group_manager_rows` therefore has **no** branch for a kind it can no longer see.
    The alternative — keeping the branch as a safety net — was rejected explicitly: a net that catches an
    invariant violation by rendering it *legibly* is precisely how this defect survived an iteration, and
    the net's own output was the thing the user reported.
16. **A boundary needs a refusal on the write side too** (ADR-0062 decision 5). Hiding a row from a list
    is not a rule about who may mutate it: the HTTP API addresses a group by id. So all five group
    mutations refuse a partition, through one error constructor whose `detail` names the route that
    legitimately owns partitions. The refusal and the hidden row are the same rule seen from two sides,
    and only one of them is enforceable by the compiler.
17. **The Primary is a role the plan may hold zero times** (ADR-0064). The shortcut was the symptom and
    `normalize` was the cause: a model that *forces* index 0 to be the Primary cannot express an AUX-only
    set, so the caller that wanted one had to promote. The fix is to preserve the role and to make every
    reader ask `primary()`/`aux()` instead of reading index 0 — a role lookup, not a positional one.
18. **The role moves only when the user names the server** (ADR-0064 decision 3). `toggle_aux` neither
    promotes from empty nor promotes on removal. Promotion-on-removal was kept in step with the shortcut
    for one reason: both were the same conflation, and leaving one would have left the defect reachable
    from the other direction.
19. **The ceiling is the block, not a flat 16** (ADR-0064 decision 2). Once the role is optional, "one
    Primary plus fifteen AUX" and "sixteen AUX" are different plans, and only the first fits the port
    block. Expressing the ceiling in terms of `ports::AUX_SLOTS` is what keeps the model and the namespace
    from disagreeing.
20. **A plane that needs a Primary resolves one, remembering the user's intent** (ADR-0064 decision 4).
    TUN's bridge lives in the Primary's config and the system proxy dials its port, so an AUX-only set
    cannot serve either — but *refusing* was the regression: the empty-runtime path had always started
    the persisted selection (`profile.selected_server_id`, remembered across a restart), and allowing
    AUX-only added a second state that lost it. Both actions now go through one `ensure_primary`
    (selection, promoted or added; else the connection already up; else the action's own refusal), so the
    rule is one function while the sentence names the action. `compile_plan` keeps its refusal because it
    is a pure function with no access to a selection.
21. **The block has one definition and one runtime value** (ADR-0063). `DEFAULT_BASE_PORT` is the only
    literal; `AppConfig::socks_port` is the only runtime value; `exit::HOST_PORT_BASE` is **deleted**
    rather than re-pointed, because a second literal is the defect and not its value. The environment
    override is applied in `load_or_create`, in memory, and is not persisted: a launcher flag is not a
    configuration change.
22. **The TUI never invents a port** (ADR-0063 decision 4). It reads the owner's base from
    `InfoSnapshot::base_port`, because in remote mode it has no local configuration and the daemon's
    block is the one in use. A local default here would be a second source of truth that is *wrong on
    exactly the screen it is used from* — the pinned-slot key.
23. **A view entry that reads is asynchronous** (ADR-0065). The catalog and the engine are reads, not
    decisions, and the existing `PendingRouter`/`PendingPlane` pattern is the shape to copy. Folding both
    reads into one task is what keeps the two surfaces from being written at two different moments, and
    the cursor placement is shared between the entry and the late arrival so neither path special-cases
    the other.

## 6. Manual verification (not run — needs a terminal, and one item needs a container runtime)

No check here can observe a *negative* — that a dialog does **not** appear, or that the frame is **not**
disturbed — and this shell has no TTY, no root, no container runtime and no `ps`. These are the checks a
machine can run, with the exact commands:

1. **Frame integrity after a system action** (ADR-0057). Build and run the TUI, press `d`, accept the
   service change, and confirm the header, the hotkey bar and the server list stay where they are. Repeat
   with the service **not** installed, which is the case whose `launchctl print` produced the reported
   string. Expected: no stray text anywhere in the frame, and no restart needed.
2. **No background prompt** (ADR-0058). With the setuid helper **not** installed and no live `sudo` lease,
   start a TUN profile on macOS and leave the machine alone for several minutes. Expected: no askpass
   dialog; the log shows at most one `TunAuthorizationRequired` from the tick, and a second TUN apply
   asks exactly once.
3. **The pool's two directions** (ADR-0059), on a machine with a container runtime:
   `nekotui zapret enable <strategy>` with an exit published on 2081, then `shift+1` on a server row —
   expected: the exit stops and the server takes the slot, with no `PortBusy`. Then the reverse:
   connect a server as AUX on 2081 and press `shift+1` on a strategy row — expected: the connection is
   taken off the slot and the exit starts. Then press `shift+1` on a **probe** row while a test runs —
   expected: refused by name, and the test is not disturbed.
4. **The pool is not escaped** (ADR-0059 decision 1). Fill the AUX slots with servers and confirm the
   sixteenth is refused with `PortBusy` naming the range, rather than being placed at 2208.
5. **The group row and the delete** (ADR-0060 decision 2, and ADR-0062). Run the `zapret-ctr-setup`
   recipe and open the `G` modal: the list must contain **exactly one** zapret entry — the **virtual**
   one, `Zapret · Zapret · {n} strategies · virtual`, sitting beside the pinned `Default` — and **no**
   row named `zapret`. Walk `[`/`]` through the whole list and confirm the virtual entry is visited once
   and the cursor never lands on a partition. Then confirm the store-side guard is still reachable in
   principle: with the partition's id (from `nekotui zapret catalog`), a `DELETE /v1/groups/{id}` is
   refused as a partition and not as a cascade. Finally `nekotui zapret catalog` must still list the
   partition — the raw tier's own surface is not the user's list.
6. **A SIP003 link imports as a working server** (ADR-0061). Import an `ss://` link with
   `plugin=simple-obfs` and one with a double-encoded `plugin=v2ray-plugin%3bmode%3dwebsocket…`, and
   confirm neither is marked `unsupported` and that the stored plugin name is `obfs-local` /
   `v2ray-plugin`. Then compile a config from each and confirm sing-box accepts it.
7. **The group boundary holds across a restart** (ADR-0062). With the partition present, quit and relaunch
   the TUI — the **bootstrap** path is the one that matters, because it is the first list and it is the
   one a filter is easiest to forget — and confirm the modal still shows one zapret entry. Then create,
   rename and delete an ordinary group and confirm all three still work, which is the check that the
   boundary did not over-reach.
8. **AUX with no Primary** (ADR-0064). With nothing connected, press `+` on a server row: expected — the
   server comes up on the **first AUX** port (`base+1`), the header turns the lighter grey and reads
   `AUX`, and `Enter` is still what makes a server Primary. Then press `shift+1` on another row: expected —
   it takes `base+1` from the first. Then press `o` / `t`: expected — the remembered/selected server comes
   up as the Primary and the plane (system proxy or TUN) turns on, rather than a refusal.
9. **The block moves as a unit** (ADR-0063). Run `just package` then `just run-package-port 3055`:
   expected — the Primary listens on 3055 and the first AUX is 3056 for both a server row and a zapret
   strategy exit. Quit and relaunch without the flag: expected — the bundle's stored configuration is
   unchanged (the override was not persisted).
10. **The virtual group opens immediately** (ADR-0065). On a corpus of hundreds of strategies, open the
    virtual `Zapret` group with `]`/`[` and confirm the view flips on the keypress with the strategy list
    filling in a frame later, rather than the whole interface pausing.

## 7. Known limitations

* **The eviction's two directions are proven at the snapshot level only.** `snapshot_port_holder`'s four
  tests pin the *decision* (applied and desired both count, applied wins), and the coordinator's two tests
  pin the *bound* (the pool is the exit side's span, and a full pool is refused rather than escaped). What
  no test here executes is `release_aux_exit` stopping a real container and `zapret_enable_at` taking a
  real connection off a slot — that needs a container runtime, and it is item 3 of §6.
* **The prompt gating is covered by construction, not by observation.** `Prompt` being a required argument
  is what makes the defect unrepeatable for the *next* caller; that no dialog appears from the tick is
  item 2 of §6, and no test in this repository can assert a dialog did not open.
* **`-D warnings` remains unenforceable workspace-wide** (`project.json.knownLimitations`, unchanged): the
  three crates that fail it stop their dependents from compiling, so the per-crate clippy run in §4 is the
  substitute and its baselines are per-crate.
* **`scripts/verify-static.py`'s archive-hygiene failure is pre-existing and untouched**: this checkout has
  a `target/` and a `dist/`, which the check bans by design. 80/1 is the baseline, and it is the same
  80/1 after this iteration.
* **The group boundary is a rule about a *read*, not a schema constraint** (ADR-0062). `AppService` is what
  every in-tree consumer reads, so the TUI, the CLI's control path and `/v1/groups` are all covered — but a
  client that opens SQLite directly still sees the partition. Two in-tree callers do, deliberately:
  `nekotui zapret catalog` (the raw tier's own surface, which *must* list partitions) and `nekotui doctor`
  / `self-check`, whose `{n} groups` line counts store rows and therefore reads one high on a machine where
  `zapret-ctr-setup` has run. That is recorded as a known cosmetic inconsistency rather than fixed here,
  because the diagnostic is offline and reads the database rather than the API.
* **No test here can observe a real `zapret-ctr-setup` followed by a real `G` keypress.** The invariant is
  asserted at four layers — the predicate (`neko-domain`), the boundary and its refusals (`neko-control`),
  the TUI funnel and its bootstrap (`neko-tui`), and statically (`scripts/verify-static.py`) — but the
  end-to-end check is item 5 of §6, and the "after a restart" half is item 7.
* **The `docs-working/` scratch document is not a repository artefact.** It exists because the user asked
  for it; if the repository's convention is that working notes do not ship, it should be removed at commit
  time rather than left beside `docs/`.
* **Three reports were reproduced from their descriptions, not from a session on the reporting machine.**
  The two defect pairs (§2.1/§2.2 and §2.3) are diagnosed from the code with the user's exact error strings
  located in it — `Could not find service "app.nekotui.nekotuid" in domain for user gui: 501` in
  `launchctl print`, and `port 208N is busy by a foreign process` in `validate_requested_ports` — but the
  fixes are verified by tests and by §6's manual list rather than by re-running the reporter's session.

## 8. Next

1. **Execute §6.** Seven checks, six of them cheap on a real terminal, and item 3 is the one that needs a
   machine with a container runtime. Item 3 is also the only evidence the eviction has.
2. **A dispatch-level test for the eviction.** The `Client`/`AppService` mock iteration 16 asked for is the
   same mock this needs: `release_aux_exit` and `zapret_enable_at` are decision code that a mock would let
   a test drive, rather than only their pure helpers.
3. **A test that a new background caller cannot prompt.** `Prompt` is now required, which is the strong
   form, but the classification of each caller is prose. A test asserting that the tick's path never
   reaches the askpass would make it mechanical.
4. **A test for the group boundary at the `AppService` level.** `crate::groups`' five tests are pure
   (a `Vec<GroupSummary>` in, a `Vec<GroupSummary>` out), and `UiState::set_groups` is tested in the TUI —
   but `AppService::groups`, `bootstrap` and the five mutation refusals are exercised only through the
   static invariant. They need the same `AppService` harness item 2 asks for; until then the wiring is
   asserted by `scripts/verify-static.py` and read by inspection.
5. **Decide whether `nekotui doctor`'s `{n} groups` should count managed groups.** It reads the store
   directly and counts partitions, so it disagrees with the UI by one on a machine where
   `zapret-ctr-setup` has run. Small, but it is the kind of number a user checks when something is wrong.
6. **Execute the batch-2 manual items.** §6 items 8–10 cover the role, the moved block and the view
   entry; item 8 is the one that proves the reported gesture (issue 8) end to end on a terminal.
7. **A `Client`/`AppService` harness for `toggle_aux`/`toggle_tun`.** The role code is pure in
   `neko-domain` and tested there, but `toggle_aux`'s "never promote" rule and `toggle_tun`'s refusal are
   only covered by the static invariant and by reading. The same mock item 2 asks for would exercise both.
8. **Z5's remaining items are unchanged and still first in the queue** (`project.json.nextIteration`): the
   Windows arm, `/v1/zapret/*` and the SSE event, and the TUI surface. This iteration touched none of
   them, and it changed no cross-crate contract that would alter their shape — the one API-visible
   signature that moved, `tun_bypass_commands`, is in `neko-platform` and has two callers, both in
   `neko-runtime`. ADR-0062 did change what `/v1/groups` returns (it no longer lists partitions), which
   is a *behaviour* change on an existing route rather than a shape change, and it is the only one.
9. **The stale records iteration 16 listed in §7 of its report are still stale**, and this iteration added
   six ADRs rather than reconciling them. The two that matter most for a reader arriving now are
   `zapret-bootstrap-z5.md` (which still denies the TUI exists) and the unreconciled
   `zapret-bootstrap-z4.md` vs `zapret-open-work.md` §1.
