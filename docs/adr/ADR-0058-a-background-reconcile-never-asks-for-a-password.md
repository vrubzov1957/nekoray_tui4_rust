# ADR-0058: A background reconcile never asks for a password

Status: Accepted
Date: 2026-09-30

Extends: **ADR-0056** (one authorization, spent on a setuid helper). That ADR decided *how* root is
obtained once; this one decides **who is allowed to ask for it**. Together they are the two halves of
"the user is asked once, deliberately": 0056 removes the repetition, 0058 removes the surprise.

Relates to: **ADR-0055** (the container-router bypass). That is the mechanism whose reconcile was asking.

## Context

Iterations 14–16 followed the reference implementation (`Throne`) in trying to make TUN need root
**once**. The user reported the opposite outcome: the system now asked for the sudo password *more*
often, and could ask it **randomly, in the background, while nothing was being changed**.

Two distinct defects, both in the macOS privilege path, both producing that one experience:

1. **The reconcile authorized before it knew it had work.** `coordinator::sync_container_bypass` calls
   `elevation::tun_bypass_commands(...)`, and *building the commands is what raises the prompt* — the
   function calls `authorize_macos_sudo` as part of construction, before it consults
   `bypass::packet_filter_document()`. So a TUN with **no container router** to keep out of it — the
   common case on a machine with no containers running — opened an askpass dialog and then wrote
   nothing. The `!tun_running` branch did the same: it authorized in order to run a `pfctl -F` over an
   anchor that was already empty.

   And `sync_container_bypass` is called from the runtime **health tick**, which runs about once a
   second whether or not anyone is at the keyboard. The router set changes whenever containers come and
   go, so the watch that guards the reconcile kept invalidating itself and the prompt could appear at
   any moment. That is the "randomly, in the background" half.

2. **The sudo lease keepalive wrote to the terminal.** When the lease was not live, the 60-second
   keepalive's `sudo -n -v` printed `sudo: a password is required` to stderr, into whatever terminal the
   process had — which in embedded mode is the TUI. That is diagnosed as a rendering defect in ADR-0057;
   here it is the other reason the prompting felt constant.

The two are separable and both had to go: a prompt with no work behind it, and a timer that announced
its own failure every minute.

## Decision 1 — `Prompt` is a required argument, not a default

`elevation::Prompt` has two variants: `Allowed` (a user action — the user pressed a key, so a dialog is
the correct answer to "I need root") and `Never` (a background caller — spend an authorization that is
already live or fail, never prompt). `tun_bypass_commands` and `authorize_macos_sudo` take it as a
**required parameter**.

It is required rather than defaulted because a default is a decision made once and silently inherited by
whichever caller is added next. The compiler now asks every new caller the question the defect was made
of: *did a person ask for this?*

## Decision 2 — decide first, authorize second

`sync_container_bypass` computes what has to happen **before it builds a single command**, because
building one is the act that spends authorization:

* `!tun_running` **and** no rule of ours in the kernel → there is nothing to clear; return, and record
  the watch so the next tick does not ask again.
* `tun_running` but `packet_filter_document()` is `None` → there is no document to load; return, and
  record the watch.

Both paths call `record_bypass_watch(tun_up, routers)`, which is what makes "nothing to do" a remembered
answer rather than a question re-asked once a second. The watch is still recorded **only after work
succeeded** on the paths that do work, so a step that failed is retried by the next caller rather than
being remembered as done — `stop_all` depends on that.

The ordering is the whole of Decision 2: **an authorization is spent on an action, never on a decision
about whether an action is needed.**

## Decision 3 — `Prompt::Never` fails with a name, and the failure is benign

A non-interactive caller that has no live authorization returns
`ErrorCode::TunAuthorizationRequired` instead of opening a dialog. The health tick logs it and carries
on. That is not a degradation to be apologised for: a rule that could not be installed means a
tunnel-captured container exit, which is the behaviour this product had before the bypass existed, and it
is strictly better than a password prompt appearing while the user is reading something else. The next
**user** action — a TUN apply, or `nekotui helper install` — requests the one authorization.

`Prompt::Never` does not forbid *spending* privilege, only *asking* for it. The setuid helper (ADR-0056)
needs no prompt at all, and `sudo -n` succeeds while the lease is live; both are still available to the
tick. This is what makes "one real request" true without making the tick useless.

## Decision 4 — the three call sites are named, and two of them are `Never`

`sync_container_bypass` has exactly three callers, and the standing of each is written at the call site:

* the **health tick** → `Prompt::Never` (nothing caused it);
* the **TUN apply** → `Prompt::Allowed` (the user asked for the TUN; this is the one place a dialog is
  right);
* **`stop_all`** → `Prompt::Never` (a shutdown is not a place to ask for a password, and it does not have
  to — clearing an anchor that this process installed is exactly the work a live authorization or the
  helper covers).

## Consequences

**Positive.** The password is asked for on a user action and nowhere else. A machine with no container
routers — the common case — never reaches the prompt at all, because the reconcile returns before
building a command.

**Positive.** The reconcile stops being a source of noise in a second sense: with the watch recorded on
the no-work paths, the once-a-second tick is a comparison of two values rather than a question.

**Negative.** A machine whose containers come and go while a TUN is up, and which has neither the helper
installed nor a live `sudo` lease, will not get its bypass rule installed until the user acts. The exit
then routes through the tunnel instead of around it. This is accepted deliberately: the alternative is a
password dialog appearing from a timer, and the fix for the person who wants the rule without the prompt
is to install the helper once (ADR-0056).

**Neutral.** The `sudo` path is not removed and the interactive form is unchanged for the callers that
may use it. A development build with no helper behaves as it always did on a user action.

## References

* `crates/neko-platform/src/elevation.rs` — `Prompt`, `tun_bypass_commands`, `authorize_macos_sudo`, and
  the `TunAuthorizationRequired` return.
* `crates/neko-runtime/src/coordinator.rs` — `sync_container_bypass`, `record_bypass_watch`, and the
  three call sites (`health tick`, `TUN apply`, `stop_all`).
* `crates/neko-platform/src/process.rs` — the keepalive's `sudo -n -v` and the terminal rule (ADR-0057).
* ADR-0056 (the helper the non-interactive caller may spend), ADR-0055 (the bypass mechanism).
