# nekotui-rs — iteration 16 report

**Status: COMPLETE (pending commit)**  
**Date:** 2026-09-29  
**Project id:** `nekotui-rs`  
**Base commit:** `08123cc` — `feat(ui): show virtual Zapret group in groups modal`  
**Scope:** two parts, from two sessions on the same iteration.

**Part A — the TUI surface after the engine moved into a container exit** (ADR-0041/0044): (1) retire the
TUN ⇄ raw-tier exclusion — the confirmation modal, the auto-disable behind it, and the state predicates
built on it — and fix the "the strategies disappeared from the virtual group" report that is the same
rule seen from the other side; (2) give the header's zapret control four distinguishable states instead
of two; (3) verify the virtual Zapret group in the `G` modal and add a sort control to that list. No
container, runtime or store behaviour changed.

**Part B — the strategy tester, and what a sweep is allowed to claim** (ADR-0050, ADR-0051, ADR-0052):
(4) the tester called `general-alt9` broken at `6/9` while `YouTube` loaded through it — the probe was
measuring `rustls` rather than the strategy, and it now uses the platform TLS stack; (5) the same
comparison against the reference tester added its two accuracy mechanisms (retry an endpoint that did
not answer, do not follow redirects); (6) a sweep was arming each strategy on its way past, which leaked
a container per strategy, overwrote the engine row and — through a `disable` at the end — turned the
tier off by itself, taking the virtual group with it; (7) a strategy that was merely *being measured*
was drawn as connected, with a `-` marker and a green row, and the row never said `testing…` in the
present tense. This part **does** change runtime and control behaviour; the store's schema does not
change.

## 1. Inputs and roles

- The user's seven requests, in their own words (Part A's three are quoted in full in ADR-0048/0049,
  Part B's four in ADR-0050/0051/0052):
  1. remove the modal warning that enabling TUN disables zapret (and the reverse), because zapret now
     runs in AUX-proxy mode and does not disable TUN — remove the warnings and the auto-disable; also
     investigate why all zapret strategies vanished from the virtual group after enabling TUN;
     rework the state predicates and the toggles that used to be mutually exclusive;
  2. recolour the header's zapret control — on but nothing steering = blue, on with a strategy steering
     = purple, on but the Docker exit unavailable = red;
  3. verify the virtual Zapret group is correctly present in the `G` modal, and add a group-sort
     control there (standard / by name / by server count, cyclic, ascending then descending, excluding
     `Default` and the virtual `Zapret`), with the user asking me to choose the mechanism that does not
     weigh down the database;
  4. fix the strategy tester in the virtual group: passing test rows are marked `-` (connected) although
     that marker should only mean "our **transport** channel is connected, not a test one" — use
     different SOCKS ports for tests if needed — and passing rows are painted green, which is the same
     defect seen from the colour side; debug the state model properly;
  5. the test's accuracy is broken — the user has a SOCKS5 proxy at `192.168.3.60:1080` (a Windows box
     running `alt9`) where `YouTube` works, and the tester says `alt9` does not work (`d+g+c` reports
     `6/9`); re-check the reference, work with our container router;
  6. zapret mode/extension sometimes turns itself off and the virtual group disappears, and the user
     does not know why — it must never turn itself off;
  7. study the Flowseal tester and our tester's architecture, work through them comprehensively and fix
     the tester properly. Followed by two clarifications: the Flowseal clone is at
     `/Users/user/Dev/zapret-discord-youtube`; and the strategy currently being tested must render as a
     yellow `testing…` in the results, visually analogous to how VPN servers look while they are being
     tested.
- `docs/adr/ADR-0041`, `ADR-0044` — the placement that invalidated the exclusion's premise: `nfqws`
  runs inside a container whose network namespace is the scope.
- `docs/adr/ADR-0045` decision 5 — arming: `z-`on enables the tier, it does not start a strategy. This
  is what made "the tier is on" and "an engine is running" two different facts, and therefore what made
  two header colours necessary. **Part B enforces the same decision from the other side**: a *sweep*
  must not arm either.
- `docs/adr/ADR-0046` — the probe enters the exit, which had already removed the last real interaction
  between the sweep and TUN, and which is what made Part B's defects visible (the probe was finally
  measuring the strategy, so its disagreements with reality became disagreements about the strategy).
- `docs/adr/ADR-0040` — a strategy test is a sweep; Part B decision 1 amends its `enable`-then-`test`
  shape.
- `docs/adr/ADR-0037` — the raw-tier UI must not claim a state it is not in; the principle Part B
  extends from the *engine* to the *strategy row*.
- The superseded records, read for what they actually asserted: `ADR-0030` (the measurement),
  `ADR-0034` decision 2, `ADR-0035` decision 2, `ADR-0039` decision 1, `ADR-0040` decision 2.
- `ADR-0002` — `groups.sort_order` is the order `[`/`]` walks; the baseline the sort view extends.
- **The reference tester**, read as the specification it is: `Flowseal/zapret-discord-youtube`'s
  `utils/test zapret.ps1` + `utils/targets.txt`, local clone at
  `/Users/user/Dev/zapret-discord-youtube`. Side-by-side analysis in
  `docs/architecture/zapret-tester-ctl-ref.md`.

## 2. What was done

**Part A — the TUI surface** (§2.1–§2.7): the TUN ⇄ raw-tier exclusion is retired from the interface,
the "strategies disappeared" report is diagnosed and fixed, the header's control gains its four states,
the `G` modal's virtual group is verified, and the group list gains a sort view. Everything in Part A is
UI and one comment-only change to `coordinator.rs`; no container, runtime or store behaviour moved.

**Part B — the tester, and what a sweep is allowed to claim** (§2.8–§2.11): the probe stops measuring
`rustls`, the reference tester's two accuracy mechanisms are adopted, a sweep stops arming the
strategies it measures, and an exit records whether it is a channel or an instrument — which is what
lets a row say `testing…` instead of falsely claiming a connection. Part B **does** change runtime and
control behaviour; the store's schema does not move.

### 2.1 The TUN ⇄ raw-tier exclusion is retired from the interface

Every record in §1's second list rests on one measured fact — a **host** engine and a TUN interface
cannot both own the host's packet path. The container placement puts `nfqws` inside a namespace the
host's route is not on, so the conflict cannot occur and every prompt about it was a prompt about
nothing.

- **One key moves one plane.** `ModalState::PlaneSwitch`, `PlaneIntent::{SwitchToZapret, SwitchToTun}`
  and `PlaneMessage::{SwitchToZapret, SwitchToTun}` are deleted, with their `run_plane_intent` arms.
  `Action::Tun` issues `PlaneIntent::TunToggle` directly; `zapret_aux_toggle` (`+` / `shift+<n>`) issues
  `ZapretOn` directly. `PlaneIntent` is left with four arms and deliberately **no arm that moves two
  planes**: the ordered stop-then-start exchange was the only reason such an arm existed, and an
  interface that can express "stop A and start B" invites the next reader to believe the two are
  coupled.
- **`UiState::tun_plane_held()` is deleted with the rule it served.** It existed to raise the
  confirmation in the window the user acts in (ADR-0039 decision 1); nothing asks "which plane holds
  the packet path" any more, and an unused live-looking predicate is how a deleted rule gets reinstated.
  `zapret_plane_held()` **stays** with its doc rewritten — its one caller is `zapret_toggle_stops`,
  which needs "a tier in `Starting`/`Stopping` must be told to stop rather than armed again", a
  question about the tier alone. Its test module is renamed `raw_tier_held_tests` and the TUN half
  removed.
- **The sweep no longer refuses while TUN holds the path.** ADR-0046 had already moved the probe into
  the exit, so that refusal was a lock on an open door.
- **The backend refusal is narrowed, not deleted** (§2.3).

### 2.2 The "strategies disappeared" report

The user's second sentence is the first one's observable consequence, and the diagnosis is mechanical:
`t` → confirm → `SwitchToTun` → `zapret_disable` → engine `Idle` → `zapret_entry_present()` false →
**the virtual group left the navigation order**, taking the strategies with it. Nothing was deleted and
no bug deletes strategies; the group is a view over a plane that the TUN toggle was switching off.

Deleting the prompt is the whole of the fix: `t` no longer calls `zapret_disable`, so the tier stays on,
the group stays in the order, and the strategies stay listed. Two things guard it, and they guard
different halves: the deleted `PlaneIntent::SwitchToTun` arm (whose `client.zapret_disable()` call is
visible in the diff) is gone from the only code path that had it, and
`state::armed_tier_tests::a_tun_connection_and_an_armed_tier_coexist` is the state-level regression
guard — with a TUN connection genuinely up (`tun_active()` true, both slots applied *and* observed), the
virtual entry is still present, the walk still counts it, and the header still reads `Armed` rather than
claiming traffic. The app-layer half has no test because `app.rs` has no test harness (§7).

### 2.3 The coordinator's refusal is narrowed to the placement it is about

`mutual_exclusion_error` and `tun_and_raw_tier_are_mutually_exclusive()` keep their behaviour; what
changed is what they can reach. `enable_host_engine` — the deprecated macOS/Windows path (ADR-0044
decision 2) — is the only code that starts an engine the coordinator can see, so it is the only code
the refusal fires for. A container exit is started by the control layer, never touches
`ZapretPlane::health`, and leaves `raw_tier_is_live` false, so a TUN apply is admitted alongside it by
construction.

The policy is deliberately **not** made `false`: a machine with no container runtime still falls back
to the host engine, and there the two really do contend. Making it `false` would have broken the
no-Docker fallback to fix a prompt. The asymmetry — a host-engine machine now gets
`ZapretMutualExclusionTun` where it used to get a dialog — is recorded in ADR-0048 rather than left to
be rediscovered. The changes to `coordinator.rs` are comments only.

### 2.4 The header separates "the tier is on" from "something is going through it"

`ZapretControl` gains a state and loses one: `{Off, Armed, Active, Lost}` replaces `{Off, On, Lost}`.

| state | meaning | colour |
|---|---|---|
| `Off` | the tier is off | inactive pair |
| `Armed` | on, placement can serve, **nothing steering** | blue |
| `Active` | on, and at least one strategy's exit is up | purple |
| `Lost` | on, but the container router is **known** unavailable | red |

Arming (ADR-0045 decision 5) made the tier's two facts different, and one lit colour for both read as
"a strategy is running" over a tier steering nothing — the class of claim ADR-0037 forbids. `Lost` keeps
priority over the other two: a router that has gone away takes any running exit with it.

**The "is anything steering" question is answered from the live exit list, not the engine row.**
`UiState::zapret_strategy_steering()` reads `zapret_exits`, plus this process's own runtime slot for the
deprecated host placement (which has no exit to report). The engine row cannot answer it: several exits
run at once, each is a container the runtime journal knows nothing about, and the row is a **last
write** — `exit_down` does not rewrite it, so stopping the last exit leaves `status = Running` with an
`active_strategy_id` no container is serving. A colour derived from that would stay purple over a tier
doing nothing. Reading the exit list also makes the header agree with the table, whose `C` column and
`m` window read the same list. `None` (never read this session) is "not known", not "nothing is
running", and paints `Armed`.

### 2.5 The `G` modal's virtual group, verified

The first half of the user's third request was a verification, and it holds: the virtual row was added
in the base commit (`08123cc`) and is correct. `group_manager_rows(state, index)` in `modal/mod.rs`
places the `Zapret` entry first while the tier is enabled, typed `Zapret` where a stored row prints
`Manual`/`Subscription`, carrying `<n> strategies` instead of `srv`/`rev`. Two markers stay
independent — `>` is the cursor, `*` is what the table shows — and the handler subtracts the offset
before acting on a stored row, so position 0 refuses `N`/`e`/`D`/reorder instead of acting on the
shifted group. Tests from that commit plus one added here
(`the_modal_lists_the_stored_groups_in_the_sorted_walk_order`) cover it.

### 2.6 The group list is sorted as a view

`GroupSort { Original, NameAsc, NameDesc, ServersAsc, ServersDesc }`, cycled by `s` in the modal in
exactly that order — ascending before descending for each key, so the pair reads as one control pressed
twice. The modal's title carries the active mode (` Groups · sort: name ↑ `), because the flash expires
and a list visibly in an order the user did not arrange needs to keep saying so.

The mechanism is a **display-only permutation of data already in memory**, and the reasoning is the
user's own question answered:

- `UiState::groups` is already a `Vec<GroupSummary>` fetched once per reload, and each row already
  carries both keys — `name`, and `server_count`, which `GROUP_SELECT`'s `COUNT(s.id)` computes and
  which is therefore not even a stored column. Sorting is `O(n log n)` over a few hundred in-memory
  rows with **no I/O and no query**.
- Writing the order back through `reorder_groups` would be one `UPDATE` per group in a transaction,
  would invalidate every `updated_at`, and — the part that is not about cost at all — renumbers the
  rows `0,10,20…` from the list it is handed, so the user's hand-arranged order would be **destroyed by
  looking at a sorted list** and clearing the sort could not restore it.
- "Remember the order before sorting" therefore costs nothing: `Original` *is* the database's order,
  untouched, so clearing the sort restores the arrangement by not having disturbed it.

Supporting decisions, all in ADR-0049:

- **The order is computed, never cached.** `group_order() -> Vec<usize>` returns the permutation on
  demand; there is deliberately no `group_order` field, because `groups` is assigned from six places
  and a cached permutation would need invalidating at every one. The failure mode of getting that wrong
  is a cursor pointing at one row while `Enter` acts on another.
- **`sort_by` is stable**, so equal rows keep the database's relative order — without that, two groups
  with the same server count would reshuffle on every keystroke and the cursor would appear to wander.
  Name comparison is case-insensitive and allocation-free (`flat_map(char::to_lowercase)`), because
  `str::cmp` is a byte comparison and would put every uppercase name above every lowercase one.
- **`Default` is pinned inside the sorted part, and only there** — matched by name, case-insensitively,
  since the schema has no "this is the default group" column. `Original` does not pin it: there the
  user's own arrangement is the answer.
- **Every surface that numbers or walks the list reads the same permutation** — `group_ref_at`,
  `group_ref_position`, `group_manager_rows` and the group bar's `i/n`. The bar reads
  `current_stored_group_position()` rather than `current_group_index()`, and it has to: `]` steps
  through the sorted order, so a bar numbering the database's order would count `3/40` and then
  `37/40` on the next press.
- **A manual move is refused while a sort is active** (`K`/`J`/`Shift+↑↓`), with a message naming the
  key that clears the sort — the move would write the database order that the view is not showing.
- **The cursor follows the group, not the position.** A sort that left the cursor on row 4 would leave
  it pointing at a different group than the one the user had selected. The virtual entry is position 0
  in every mode, so it has nothing to follow.
- **`s` is the modal's submit key** (`input.rs:13`), so the sort arm carries a `!CONTROL` guard: without
  it, `Ctrl+S` inside this modal would silently re-sort the list instead of submitting.

### 2.7 Three pre-existing bugs the sort surfaced

Making one function the only order exposed call sites that treated a **`groups` index** as a **walk
position**. These were latent before this iteration — the virtual entry's offset had already had to be
written out of the code once — and are fixed rather than worked around: `Action::GroupManager`'s opening
cursor (`reducer.rs`) and everywhere `app.rs` reopens or re-clamps the modal (after creating, editing,
deleting or reloading a group — six sites) now convert through `group_manager_position` /
`clamp_group_position`, and the clamp is against `group_count()` (the walk order's length) rather than
`groups.len()`.

### 2.8 The probe was measuring `rustls`, not the strategy

**The report.** A Windows box at `192.168.3.60:1080` running `general-alt9` served `YouTube` — slowly,
and `alt11` was faster, but it worked — while the tester called `alt9` broken: `6/9`, with `d+g+c` as
the services that answered in full. Two observations of the same exit disagreed, so the question was
never "is the verdict wrong" but **"which of the two probes is measuring the strategy"**.

**Answered by measurement, not inference.** Three independent readings, taken in this order:

1. the same nine endpoints, issued as a `curl` script through the Windows box's SOCKS proxy **and**
   through our own exit on `127.0.0.1:2081` — **all nine answered** (`200`/`303`/`403`/`404`);
2. the product's probe, through that same exit, reported **6/9** with `youtube-web`, `youtube-short`
   and `youtube-video-redirect` cut at the 5.0 s budget;
3. `sing-box` debug logs from *inside* the exit showed the SOCKS inbound and the outbound connection to
   `www.youtube.com:443` starting, and then only `connection upload finished` — **no server bytes**.

The three endpoints that failed are exactly the SNIs whose desync the strategy exists to perform, and
`general-alt9` is a `hostfakesplit` strategy: it finds the hostname in the `ClientHello`, cuts there, and
sends a same-length fake hostname on the same TCP sequence number. That is a manipulation of a specific
byte string at a specific offset, so it is sensitive to the bytes the client actually sends — and
`rustls` and the platform stacks do not send the same `ClientHello`. Where the split lands in one and
not the other, the desync either fires or does not. From the probe's side, a `ClientHello` the engine
cannot split is indistinguishable from a blocked endpoint, which is why a probe defect read as a
strategy failure.

**The fix.** `reqwest` is built with `native-tls` — **SecureTransport** on macOS, **SChannel** on
Windows, **OpenSSL** on Linux, which is the family `curl` uses and therefore the compatibility target the
corpus is tuned for. `HttpsProbe::DESCRIPTION` names the stack that is actually linked on the running
platform, so a report states the limit rather than hiding it. The same exit now scores **9/9 in twelve
runs out of thirteen**; the one 7/9 and the one 8/9 are recorded in ADR-0050 rather than rounded away,
because a probe that is right twelve times in thirteen has an occasional miss that needs a different
explanation (the network, the exit's own start-up).

**`craftls` was considered and rejected** for two independent reasons, either of which would be enough:
it is a git-only fork and `deny.toml` sets `unknown-git = "deny"`, so it is barred by the supply-chain
policy this repository already enforces; and it would be the wrong compatibility target, because a
`ClientHello` nothing else sends is the one least likely to be handled. The same reasoning rules out
pinning `rustls` with a hand-written `ClientHello` — a second TLS implementation in exchange for a
fingerprint no user has.

This closed a divergence the tree had already recorded twice as *measured, not decided*:
`zapret-open-work.md` §3.1 and `zapret-dev-runbook.md`. It is the same class of defect as Part A's: a
number that is about something other than what its label says.

### 2.9 Two accuracy mechanisms borrowed from the reference

Reading `utils/test zapret.ps1` as a specification turned up two properties this probe did not have, and
both are about the same thing — **a verdict must be about the endpoint it names**.

- **One handshake is not a measurement.** The reference issues **three variants per host**
  (`--http1.1`, `--tlsv1.2 --tls-max 1.2`, `--tlsv1.3 --tls-max 1.3`) and calls a host `OK` when *any*
  variant answered. They are not three questions; they are three independent handshakes, and the reason
  there are three is that a handshake through a desync engine is a coin flip — `--dpi-desync-fake` and
  `hostfakesplit` insert packets whose acceptance depends on a race with the DPI's own reassembly.
  `reqwest` builds one client and cannot pin a TLS or HTTP version per request, so the *variants* are
  not expressible. What is expressible is the mechanism they implement, so
  `ZapretTestConfig::attempts_per_target` (default `ATTEMPTS_PER_TARGET = 2`) retries each target
  **while it has not answered**. The retry lives inside that target's own future, so it costs one
  endpoint's budget and never delays the endpoints that answered, and it stops at the first attempt that
  answered — a healthy endpoint costs exactly one request. A machine-level failure (`Dns`, `Connect`) is
  retried too, deliberately: the rule is "an endpoint that did not answer is tried again", and carving
  out exceptions would make the retry a judgement about *why*, a judgement `classify_transport_error`
  refuses to make where it cannot. Two rather than three because the residual after a second attempt is
  about 1% at a measured per-attempt failure rate near 0.1, and a third attempt costs another full
  `PROBE_TIMEOUT` on every endpoint a blocked strategy has — the common case for the strategies a sweep
  exists to rank.
- **A redirect is not a follow-me.** The reference passes no `-L`. `reqwest` was configured with
  `redirect::Policy::limited(3)`, so `youtu.be`'s `303 → www.youtube.com` was followed and the row
  labelled `youtu.be` reported whether `www.youtube.com` answered. `build_client` now sets
  `redirect::Policy::none()`: a `3xx` is a response, and a response is what the probe is asking for.

The report reflects both: `TargetProbe` carries `attempts`, and the CLI's per-probe note renders
`attempt N` only when `N != 1` — "answered on the second try" is a fact about the path that a bare
`answered` hides, and `attempt 1` on every healthy line would bury it. The header line states the bound
(`up to N attempt(s) each`).

### 2.10 A sweep measures and no longer arms — the "zapret turns itself off" report

`sweep_step` was `enable` followed by `test`, and that pair was correct for exactly as long as the
engine was a **host process**: `winws` and a host `nfqws` desynchronise the machine's own traffic, so
putting a strategy up meant installing a host rule, and a probe without that rule measured the
incumbent and filed the result under the candidate's name. The container placement (ADR-0044) moved the
activation **into the test** — `plan_test_route` starts the exit the strategy needs, which is precisely
what `enable` was being called for — and keeping the `enable` on top was not a harmless duplicate. It
was three defects at once:

- **it leaked exits.** `enable` starts an exit on the first free pool port for *that* strategy and
  nothing tore it down, so a sweep of twenty-two strategies left one container per strategy until the
  pool's fifteen slots ran out and the sweep died with `PortBusy`;
- **it overwrote the engine row.** `enable` records the strategy as *the* active one, so a sweep
  rewrote the machine's reported state once per step — and `z` reads that row;
- **it turned the tier off at the end.** The sweep's caller put the engine back by calling `disable`
  when nothing had been active before it, and `disable` stops **every** exit and the host engine. A user
  who had armed the tier and then swept lost the tier: the virtual group left the navigation order and
  the header control went dark, **with no keystroke behind it**. That is the report, exactly — and it is
  the same class as §2.2, one layer down: a sweep writing a state the user did not ask for.

**The fix.** `sweep_step` resolves its selector, calls `test`, and re-reads the row.
`AppService::restore_after_sweep` and the `activated` / `restored` / `restore_note` bookkeeping are
deleted, and `run_zapret_sweep` loses the `restore` parameter and the flag with them. A step is now only
what the handbook says a test is: put the strategy in the path, measure, record. The sweep leaves the
tier, the exits that were already running and the engine's own record exactly as it found them — which
is what ADR-0040 said a sweep was and what the implementation had stopped doing. **Nothing in a sweep
writes the tier, so nothing can turn it off.**

### 2.11 A probe exit is not a channel, and the row says `testing…`

**The marker and the green row.** A test starts an exit and tears it down when the measurement ends.
While it lives, that exit is a `Running` container running a strategy and publishing a port — which is
*every field* the `C` column's reader could check. `zapret_exit_connected`, `zapret_exit_marker`,
`zapret_exit_shared` and `zapret_exit_port` all matched on the strategy's **name** and then required
`running && host_port.is_some()`, so a strategy that was merely *being measured* was drawn as connected
and its row painted green. That is the claim ADR-0037 exists to keep out — a state the user did not
establish, reported as theirs — and it is why the user's two symptoms ("`-` on passing rows" and "passing
rows painted green") are one defect.

**The role is a container label.** A new label `nekotui.zapret.role` carries `transport` or `probe`.
It is a label rather than a host-side field for the same reason `nekotui.zapret.lan` is: the container
**is** the state, so the fact survives a restart and cannot drift from the container it describes. It is
written on every exit, including a channel, so that "no label" stays a fact about a container an older
build started rather than a value this build might mean anything by. The default is `Transport`, and
that is the conservative direction: an unrecognised or absent role is one this build cannot claim is a
probe, and calling a channel a probe would hide a connection the user established.

Every per-strategy reader in the TUI is now transport-only — `zapret_exit_row`, `zapret_exit_connected`,
`zapret_exit_marker`, `zapret_exit_shared`, `zapret_exit_port`, and `zapret_strategy_steering`, which
would otherwise have painted the header purple over a tier that was only being measured.
`ZapretExitRow::is_connected_channel()` is the conjunction asked **once**, so the transport half is
applied to every reader rather than restated at each one. `ZapretService::exit_share` skips probe rows
for the same reason, so the service and the UI agree on what "connected" means — the TUI already
refused `shift+-` on a strategy with no channel, and the service would have found the probe. The `m`
window is the one place a probe *is* listed, because it is a real container and that window is a list of
what is running; it is labelled `· test probe` rather than left to read as a channel.

`parse_records` reads the role **before** `.Status`, because the parser is positional and `.Status` is
the one field taken as a trailing remainder — anything appended after it would be swallowed into the
status string. `LIST_FORMAT` gained a field (five tabs → six), and `ZapretExitRow::probe` is
`#[serde(default)]`, so an absent value reads as the channel in both directions.

**The row says `testing…` in the present tense.** The latency test has always patched the server it is
about to probe to `TestStatus::Running`, which is what draws `testing…` beside that server for the
seconds a handshake takes. A strategy row had no equivalent: `TestOutcome::Testing`, its `testing…`
rendering and the store's round trip of it have all existed since the domain types landed, and
**nothing has ever set it** — so a sweep was silent for its whole duration and only the finished
verdicts appeared, with no way to tell a sweep working through a slow row from one that had wedged.
`AppService::announce_zapret_test` emits `Event::ZapretStrategyChanged` with `outcome: Some(Testing)`
**before** the step measures, and `restore_zapret_row` puts the row back if the step fails before any
observation replaced the announcement. The cancellation path needs no restore: a cancelled probe returns
`TestOutcome::Unknown` and `probe_and_record` writes nothing, so the step's own patch re-emits the row
unchanged.

Two properties of the announcement are load-bearing and invisible when wrong, which is why they are
pinned by their own test:

- **it carries the row's own revision, not a new one.** Nothing is written, so moving the revision would
  make the row claim a change no store made. `apply_zapret_strategy_patch`'s guard is `>=`, and that is
  what lets an equal revision through at all; a guard tightened to `>` would pass every other case in
  that module while silently killing `testing…`;
- **it clears the degree.** The previous run's `x/y` beside `testing…` is the disagreement between a
  verdict and its numbers that the degree exists to remove, arriving through the one event that has no
  numbers.

A row §9.4's window answers from cache is announced too. Whether the window will answer a given step is
a decision only the service makes, and asking it in advance in the event layer would be a second
implementation of that rule — the drift `cached_outcome`'s own doc warns against. The announcement names
the row the sweep is *on*; for a cached step the announcement and the result land in the same tick and
the row settles on the observation it already had.

## 3. Changed and deleted files

| Path | Change |
|---|---|
| `crates/neko-tui/src/state.rs` | `ZapretControl` → four states; `zapret_strategy_steering()` added; `zapret_control()` rewritten; `tun_plane_held()` **deleted**; `zapret_plane_held()` doc rewritten; `GroupSort` + `PINNED_GROUP_NAME` + `group_name_cmp` + `group_order` + `current_group_position` + `current_stored_group_position` added; `group_ref_at`/`group_ref_position` walk the sorted order (`group_ref_position` now `Option<usize>`); `group_sort` field; test module `plane_exclusion_tests` → `raw_tier_held_tests`, new `group_sort_tests` (5 tests), `the_zapret_control_separates_the_tier_from_the_traffic` and `a_tun_connection_and_an_armed_tier_coexist`. **Part B:** `zapret_exit_row`/`zapret_exit_connected`/`zapret_exit_marker`/`zapret_exit_shared`/`zapret_exit_port` are transport-only and delegate to `ZapretExitRow::is_connected_channel()`; `zapret_strategy_steering()` no longer counts a probe; new tests `a_probe_exit_claims_nothing_the_user_did_not_establish`, `an_announcement_at_the_rows_own_revision_is_accepted_and_clears_the_numbers`, the `probe_row` helper, and `a_strategy_is_located_by_the_exit_that_names_it` extended with a probe row |
| `crates/neko-tui/src/app.rs` | `ModalState::PlaneSwitch` handler, `PlaneIntent`/`PlaneMessage` switch arms and `run_plane_intent` arms **deleted**; `Action::Tun` simplified (no conflict branch); the TUN refusal removed from `zapret_sweep`; the `tun_plane_held()` modal removed from `zapret_aux_toggle`; the `s` sort arm (cursor follows the group, `!CONTROL` guard); reorder refused while sorted; the reorder call site now maps the modal **position** to a stored row through `state.group_order()` and re-derives the cursor from the walk order afterwards (`move_group_transactional` itself is unchanged — it still takes a `groups` index and returns `Result<bool, PublicError>`); `group_manager_position` / `clamp_group_position` helpers; four "no strategies here" notices unified to `zapret_no_selector_notice` |
| `crates/neko-tui/src/render.rs` | `ZapretControl` colour match → `Off` muted / `Armed` **blue** / `Active` **purple** / `Lost` **red**; group bar numerator → `current_stored_group_position()`; colour test replaced by `the_zapret_control_paints_its_four_states_distinctly` |
| `crates/neko-tui/src/modal/mod.rs` | `ModalState::PlaneSwitch` render arm **deleted**; `group_manager_rows` walks `state.group_order()`; title ` Groups · sort: {label} `; hint gained `s sort`; test `the_modal_lists_the_stored_groups_in_the_sorted_walk_order`. **Part B:** `zapret_exit_rows` labels a probe `· test probe`, and its test grows a probe row |
| `crates/neko-tui/src/reducer.rs` | `Action::GroupManager` opens on `current_group_position()` instead of `current_group_index()` |
| `crates/neko-runtime/src/zapret/tester.rs` | **Part B, the probe.** `PLATFORM_TLS_DESCRIPTION` (SecureTransport / SChannel / OpenSSL) becomes `HttpsProbe::DESCRIPTION`; `ATTEMPTS_PER_TARGET = 2` + `ZapretTestConfig::attempts_per_target`; `probe_all` delegates to a new `probe_target` that retries while the target has not answered; `TargetProbe` gains `attempts` (`into_target_probe` takes it); `build_client` sets `redirect::Policy::none()`; `config_with_attempts` test helper and a `FlakyProbe` double; three new tests (`an_endpoint_that_failed_once_is_retried_and_the_report_counts_the_attempts`, `an_endpoint_that_fails_every_attempt_is_cut_at_the_configured_bound`, `an_endpoint_that_answered_is_not_retried`) |
| `crates/neko-runtime/src/zapret/exit.rs` | **Part B, the role.** `LABEL_ROLE = "nekotui.zapret.role"`; `ZapretExitRole {Transport, Probe}` with `as_str`/`from_label`/`is_probe` and `Transport` as `Default`; `ExitRecord` gains `role` and `is_transport()`; `parse_records` reads the role **before** the status; both parser tests extended and the label-less row asserted to read as a channel |
| `crates/neko-runtime/src/zapret/carrier.rs` | **Part B.** `ExitRun` gains `role` and `labels()` writes it; `LIST_FORMAT` asks for it **before** `.Status` (five tabs → six); the format test's tab count and label list updated; new `a_probe_exit_writes_the_probe_role_and_a_channel_the_transport_one` |
| `crates/neko-control/src/zapret.rs` | **Part B.** `exit_up_with` takes a `role` and `exit_up`/`exit_share` pass `Transport` while `plan_test_route` passes `Probe`; `exit_share` skips probe rows; `ZapretExitRow` gains `probe` (`#[serde(default)]`) plus `is_transport()` and `is_connected_channel()`; `sweep_step` no longer calls `enable` (§2.10); new test `a_probe_exit_is_not_a_connected_channel_and_a_transport_exit_is` and `a_row_carries_the_runtime_state_and_its_own_running_flag` extended |
| `crates/neko-control/src/app.rs` | **Part B.** `run_zapret_sweep` resolves each selector before its step and announces it, with a restore on the failure path; `restore_after_sweep` **deleted** and the `restore` parameter / `activated` / `restored` bookkeeping removed with it; `zapret_testing_patch` (a free function, so its shape is testable without an `AppService`), `announce_zapret_test`, `restore_zapret_row` added; `ZapretStrategySummary` imported; new test `the_in_flight_announcement_moves_nothing_and_clears_the_numbers` |
| `bins/nekotui/src/zapret.rs` | **Part B.** The report's `probes` line states the attempt bound (`up to N attempt(s) each`), and the per-probe note renders `attempt N` only when `N != 1` |
| `Cargo.toml`, `Cargo.lock` | **Part B.** `reqwest`'s `rustls` feature → `native-tls`, with the measurement in the comment above it. The lock file was regenerated (one unlocked `cargo check -p neko-runtime` was needed, then `--locked` again) |
| `crates/neko-runtime/src/coordinator.rs` | **comments only** — the §1 п.11 refusal documented as covering the deprecated host engine alone (a container exit never touches `plane.health`) |
| `docs/adr/ADR-0048-the-tun-plane-and-the-raw-tier-coexist.md` | **new** — Part A, Task 1 + Task 2 |
| `docs/adr/ADR-0049-the-group-list-is-sorted-as-a-view.md` | **new** — Part A, Task 3 |
| `docs/adr/ADR-0050-the-probe-uses-the-platform-tls-stack-not-rustls.md` | **new** — Part B §2.8 |
| `docs/adr/ADR-0051-the-probe-retries-and-does-not-follow-redirects.md` | **new** — Part B §2.9 |
| `docs/adr/ADR-0052-a-measurement-is-not-a-connection.md` | **new** — Part B §2.10 + §2.11 |
| `docs/architecture/zapret-open-work.md` | §3.1 rewritten from "open question" to the measured resolution; §3's seven defects restated as five closed and two deliberate divergences |
| `docs/zapret-dev-runbook.md` | "A `cut` on a Google host is not yet proof the strategy failed" → the history of a fixed divergence, plus the retry/redirect rules |
| `docs/architecture/zapret-tester-ctl-ref.md` | A status block saying both of its findings are closed, and a closing section naming the three parts of the fix |
| `docs/architecture/zapret-embed-tui-work-notes.md` | §8.2 closes **O2** and **O3**; the at-a-glance count and the "where the remaining work sits" list follow |
| `docs/architecture/implementation-foundation-handbook-v1.md` | The two dependency lines stop saying `rustls` |
| `CHANGELOG.md` | `## Unreleased — iteration 16`, nine bullets (Part B's entry is on top) |
| `project.json`, this report | iteration-16 record |

Nothing was deleted from the tree: every removal above is a removal of code, not of a file.

## 4. Checks

Run after the last edit of Part B, so these numbers are the tree's current state.

| Command | Status | Result |
|---|---|---|
| `cargo fmt --all -- --check` | passed | clean (re-run after the last edit) |
| `cargo check --workspace --all-targets --all-features --locked` | passed | finished, **zero warnings** |
| `cargo test --workspace --locked --no-fail-fast` | passed | **586 passed; 0 failed; 1 ignored** (`neko-tui` lib **96**, `neko-control` lib **64**, `neko-runtime` lib **203**). Part A ended at 578 (571 at the base commit, +5 `group_sort_tests`, +1 `the_zapret_control_separates_the_tier_from_the_traffic`, +1 `a_tun_connection_and_an_armed_tier_coexist`); Part B adds **8** — +3 retry tests in `neko-runtime`, +1 carrier role test, +1 control row test, +1 announcement test in `neko-control`, +1 probe-claims-nothing test and +1 equal-revision test in `neko-tui`. Three existing tests were extended rather than added (`records_are_parsed_from_the_listing_and_unknown_rows_are_skipped`, `a_container_without_the_labels_is_reported_without_them`, `a_row_carries_the_runtime_state_and_its_own_running_flag`) |
| `python3 scripts/verify-static.py` | 79 passed, 1 failed | the failure is the pre-existing `check_archive_hygiene` (bans `.git`/`target`/`dist` inside any checkout) — unchanged and unrelated |
| `cargo clippy -p neko-tui --lib --all-features --no-deps` | **28** | measured against the stashed baseline: **28** at `08123cc` too — **zero new warnings** |
| `cargo clippy -p neko-control --lib --all-features --no-deps` | **9** | baseline **9** — zero new warnings |
| `cargo clippy -p neko-runtime --lib --all-features --no-deps` | **28** | baseline **28** — zero new warnings (this crate is where most of Part B lives) |

The clippy delta was measured properly rather than asserted: `git stash push -- crates/`, count, `git
stash pop`. The project notes' recorded baseline (26 / 8) was **stale** and has been corrected to 28 / 9.
For Part B the same check was done by inspection as well as by count — every warning reported in
`app.rs`, `zapret.rs`, `state.rs`, `table.rs`, `carrier.rs`, `exit.rs` and `modal/mod.rs` was matched to
a line that predates this stage, and none lands in the code Part B added.

**One thing a gate cannot check, stated plainly:** the accuracy claim for ADR-0050 is *measured*, not
tested. No test in this repository can assert that a live desynced path answers 9/9, because every gate
here runs without a network (`tester.rs`'s module docs say so and `ZapretProbe` exists as the seam for
it). The 6/9 → 9/9 comparison, the twelve-of-thirteen count and the `sing-box` log excerpt are all from
manual runs through a real exit on a real network, and they are recorded in ADR-0050 as such. What the
suite *does* pin is everything that can be pinned offline: the retry policy, the classification, the
role's round trip through the label format, and the announcement's shape.

## 5. Decisions

1. **Coexistence is a UI-rule removal, not a backend-policy removal.** The refusal still protects the
   no-Docker host-engine fallback, where the two planes really do contend (§2.3). Deleting it would
   have traded one wrong behaviour for a worse one.
2. **The predicate is deleted, not left unused.** `tun_plane_held()` had one caller; keeping an unused
   live-looking method is how a deleted rule returns.
3. **The steering question is answered from the exit list.** The engine row is a last write, so any
   colour derived from it can contradict the table beside it (§2.4).
4. **Sorting is a view, not a write.** The deciding argument is not the `UPDATE` cost but that
   `reorder_groups` renumbers from the list it is handed, which would destroy the hand-arranged order
   (§2.6). The user's own priority — do not weigh down the database — is satisfied as a consequence:
   no write, no query, no `updated_at` churn.
5. **The sort mode is session-only.** Persisting it would mean a preference store or a schema column
   for a view state, and nothing asked for it. Recorded as a deliberate omission in ADR-0049 so it is
   not mistaken for a bug.
6. **`Default` is pinned only in the sorted modes.** In `Original` the user's arrangement is the answer.

Part B:

7. **The probe uses the platform TLS stack, and that is a measurement rather than a preference.** A
   verdict is a verdict about *this client through this exit*, and the client was `rustls` while the
   corpus is tuned against what `curl` and browsers send. The deciding evidence is the `sing-box` log —
   the connection starts and no server bytes come back — plus the same nine endpoints answering through
   the same exit with `curl`. `craftls` is barred by `deny.toml` and would be the wrong target anyway
   (§2.8).
8. **The retry replaces the reference's three variants, not its verdicts.** `reqwest` cannot pin a TLS
   or HTTP version per request, so the *variety* is not expressible; the *mechanism* — do not decide an
   endpoint's fate on one handshake — is, and the statistical effect is the same, because what defeats
   the flakiness is the number of independent handshakes rather than their variety. Two attempts rather
   than three, on the cost/benefit written out on `ATTEMPTS_PER_TARGET` (§2.9).
9. **Redirects are not followed**, matching the reference's absent `-L`. Following one made `youtu.be`'s
   row a claim about `www.youtube.com` (§2.9).
10. **A sweep measures and does not arm.** The `enable` on top of `test` was correct for a host engine
    and wrong for a container exit, and it was three defects rather than one (§2.10). The deciding
    argument for deleting `restore_after_sweep` rather than fixing it: the tier must never be written by
    a measurement, so there is nothing to restore.
11. **A probe exit is not a channel, and the role is a container label.** A host-side field would need a
    lifetime and could drift from the container it describes; the label cannot, and it survives a
    restart. The default is `Transport` because that is the conservative direction — calling a channel a
    probe would hide a connection the user established (§2.11).
12. **`ZapretExitRow::is_connected_channel()` exists so the transport half is asked once.** Five
    per-strategy readers plus the header read it; five copies of `is_transport() && running &&
    host_port.is_some()` is five places for the one term that gets forgotten (§2.11).
13. **The in-flight announcement is emitted unconditionally, including for a row the rate-limit will
    answer.** Deciding in advance which steps will measure would be a second implementation of §9.4's
    rule in the event layer. The cost is that a cached step's row flickers to `testing…` and back within
    the same tick; the benefit is one implementation of the rule (§2.11).
14. **Part B changes runtime and control behaviour, and the report says so.** Part A's scope line
    claimed "no container, runtime or store behaviour changed"; that is no longer true of the iteration
    as a whole, and the header above states which part changed what. The **store's schema** is still
    untouched — `TestOutcome::Testing` has been in the schema since it landed, and nothing writes it.

## 6. Manual verification (not run — needs a terminal, and some items need a container runtime)

Part A:

1. `z` on, then `t` — TUN must come up with the virtual group and its strategies still listed, no
   confirmation, and the header must stay blue (armed, nothing steering) rather than dropping to off.
2. `z` on with a strategy's exit up — the header control must be **purple**; with the container runtime
   stopped it must be **red**; with the tier off, the inactive pair.
3. `G` with `z` armed — `1. Zapret · Zapret · N strategies` above the stored groups; `Enter` enters the
   view; `e`/`D`/`N`/reorder refuse it with the virtual-entry message.
4. `s` four times in the modal — `added → name ↑ → name ↓ → servers ↑ → servers ↓ → added`, the title
   tracking it, the cursor staying on the same group, and `Default` first in each sorted mode but not in
   `added`.
5. `K` while sorted — refused with the message naming `s`; after returning to `added`, `K`/`J` move the
   group and the order survives closing and reopening the modal.
6. `[`/`]` with a sort active — the walk must follow the sorted order and the bar's `i/n` must count
   the same order (no `3/40` → `37/40` jump).

Part B — items 7–10 need a container runtime and a live network; 11–12 need only a terminal:

7. **The accuracy claim, on the user's own reference.** Run `l` (or `nekotui zapret test <strategy>`)
   for `general-alt9` through the exit and compare with the same nine endpoints issued by `curl`
   through the same exit. They must agree. This is the check ADR-0050 rests on and it is not in the
   suite; it was performed manually, through both the Windows box at `192.168.3.60:1080` and our own
   exit on `127.0.0.1:2081`, and the numbers are in ADR-0050 §Consequences.
8. **The tier survives a sweep.** Arm the tier (`z`), note the header and the virtual group, then press
   `l` and let the sweep finish. The tier must still be on, the virtual group must still be in the
   navigation order, and the header must return to what it was — not `Off`. Then run `nekotui zapret
   exit status` (or open `m`): there must be **no leftover containers**, one per strategy swept. This is
   the reported *"zapret сам отключается"* and the leaked-exit defect in one check.
9. **`testing…` while a step is in flight.** Press `l` on a catalog with several unmeasured strategies.
   The row being measured must show a **yellow `testing…`** in the test column — the same colour and
   word the server table uses for a latency test — and it must move down the table as the sweep walks,
   with each finished row settling on its verdict and its `x/y`. A row must never be left showing
   `testing…` after the sweep ends, **including** when the sweep is cancelled (`Esc`/`q`) or fails.
10. **The marker and the colour.** During a sweep, the row being measured must **not** show `-` in the
    `C` column and must **not** be painted green. With a transport exit genuinely up on another
    strategy, that row **must** show `-` (and `=` with `shift+-`), and must be green — the two states
    have to be distinguishable at a glance, which is the whole point of the role label.
11. **`shift+-` on a strategy with only a probe running** must refuse with "is not connected" rather
    than turning the probe into a channel.
12. **`m` during a sweep** must list the probe with `· test probe` after the strategy name, and must not
    present it as a channel a client can be pointed at.

## 7. Known limitations

Part A:

- **`app.rs` has no test harness.** The whole of the `t`-no-longer-touches-the-tier fix lives there, and
  the only thing standing behind it is the absence of the call in the code and in the diff — no test
  fails if the `zapret_disable()` call returns. The state-level half is guarded
  (`a_tun_connection_and_an_armed_tier_coexist`), the dispatch half is not. Building a `Client` mock for
  `app.rs` is the follow-up that would close it.
- **A host-engine machine loses the dialog and gains an error.** `t` while the deprecated host engine is
  live now fails with `ZapretMutualExclusionTun` instead of raising a prompt. That is a worse message
  for a rarer case, and it is the reason decision 1 narrows rather than deletes. It needs a machine with
  no container runtime to exercise.
- **The sort mode is not persisted** and resets to `Original` on the next launch (§5 decision 5).
- **A sort cannot be combined with a manual arrangement** — they are the same storage and only one can
  win; the manual move is refused while a sort is active.
- **`Default` is matched by name.** Renaming the group un-pins it, which is the honest outcome of a rule
  this shallow, but it is a rule about a string rather than about a row.
- `scripts/verify-static.py`'s `check_archive_hygiene` still fails wherever the repository has a `.git`
  (pre-existing, unrelated).
- **Part A's stale records are still stale.** `zapret-embed-tui-work-notes.md` and `zapret-open-work.md`
  still describe `ModalState::PlaneSwitch` / `tun_plane_held()` in their historical bullets, and
  `zapret-container-router-work-plan.md` still lists `ZapretControl::{Off, On, Lost}`. Left alone in this
  stage because accepted ADRs and historical bullets are fixed documents; the current-state description
  lives in ADR-0048. (Part B's stale records were reconciled, because those were live *claims about the
  current behaviour* rather than history — see the last bullet below.)

Part B:

- **The accuracy claim is not covered by a gate, and cannot be.** No test in this repository may touch
  the network (`tester.rs`'s module docs, and `ZapretProbe` is the seam that exists for exactly this), so
  "the same exit that scored 6/9 now scores 9/9" is a manual measurement. A regression to `rustls` — or
  any change to `build_client`'s TLS configuration — would not fail a single test. What *is* pinned
  offline is everything downstream of the request: the retry policy, the classification, the role's
  round trip, and the announcement's shape. **This is the largest hole in this iteration's evidence and
  it is stated rather than hidden.**
- **`native-tls` is a workspace-wide swap, not a probe-local one.** `reqwest` is a
  `` `[workspace.dependencies]` `` entry, so `neko-api`'s client (the local API and SSE stream, and
  subscriptions) and `xtask` build against the same feature set. That was chosen over a second
  dependency entry and two feature sets to keep in step, and the other consumers gain the system trust
  store — but it is a wider blast radius than the defect required. On Linux the build now needs OpenSSL
  headers, which it did not before.
- **The reference's ranged POST is still not mirrored.** This tester sends a ranged GET. The route was
  the defect and the method is orthogonal (ADR-0046), but a disagreement with the reference on the same
  machine and the same exit should start by changing the method.
- **A probe can still be announced for a row §9.4 answers from cache** (§5 decision 13). The row
  flickers to `testing…` and back inside one tick. Accepted rather than fixed, to keep one
  implementation of the rate-limit rule.
- **Pressing `+` on a strategy that is being measured replaces the probe exit with a channel** on the
  same port, and the measurement fails. The user's explicit action wins over a transient instrument and
  the failure is visible on the row, but it is a decision rather than a non-event.
- **`exit_down(Strategy)` does not filter by role**, deliberately: `exit down --all` must be able to
  remove a leaked probe. So "stop this strategy" also stops a measurement of it.

## 8. Next

1. **Execute §6 on a machine with a container runtime** — Part A's items 1–3 and Part B's items 7–10 are
   the ones no gate can reach, and item 7 is the only evidence ADR-0050 has.
2. **Reconcile Part A's stale records** (the last bullet of §7's Part A list), or add a note to each
   saying which ADR supersedes the passage — the checklist in `zapret-embed-tui-work-notes.md` §8.2 is
   the authoritative "what is left" list and should not be read alongside contradicted prose. Part B
   showed the pattern worth copying: those four records were *live claims about current behaviour*, so
   they were corrected in place rather than left as history.
3. **Give the probe's TLS configuration a guard.** Since no test can assert the accuracy claim, the
   cheapest protection is a test that pins the *choice* — e.g. that `reqwest`'s feature set contains
   `native-tls` and not `rustls`, in the same spirit as `verify-static.py`'s other structural checks.
   That would fail on the one regression the suite currently cannot see (§7).
4. The still-open items of the container track, unchanged by this iteration: the exit registered as a
   stored server (the `C` column and `m` window reading a database row rather than container labels),
   `exit_up` reaching the coordinator, and `stop_runtime` versus the containers.
5. `ZapretPlacement`'s removal and whether `capabilities::probe_all` narrows to `nfqws` — carried
   forward from iteration 15's §8.
