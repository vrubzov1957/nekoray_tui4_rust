# ADR-0176: A partial restore names the command that fixes it

- Status: Accepted
- Date: 2026-10-31
- Scope: iteration 66, items 1 and 2 — the TUN that was silently skipped and the container that was not found

## Context

Two reports, one shape: the restore reported a loss without saying what to do about it.

1. A snapshot with `tun: true` restored without the TUN. The reader's line carried no TUN at all, and
   no password was ever asked for. The mechanism is deliberate, not a bug in one branch: the restore
   transaction runs in the **daemon**, and every daemon path uses
   `neko_platform::elevation::Prompt::Never` — a background reconcile must never raise a dialog. So
   `restore_facts.tun_ready` was `false`, `plan_restore` pushed
   `Skipped::Tun { reason: NotAuthorized }`, and the only sentence it produced was
   *"TUN is not authorized (no helper)"* — true, and useless.
2. The zapret container was not raised because `container_runtime` was `false`, and the reason
   (`ContainerMissing`) rendered as *"no zapret container runtime is available"*. The reader's own
   message was *"пишет docker ps failed"*: the loss plus the name of a command that failed, with no
   statement of what to install or start.

The brief's own words for the second item were *"Нужно чтобы или восстанавливала нашла программа сама
доккер а если не получается - писать конкретные действия какие пользователю надо сделать"*. The first
half is ADR-0175. This is the second.

## Decision

**A skip that has a command names it, on the same line as the loss and in the confirmation that
precedes it.**

1. `neko-control::layer::remedy(skipped)` maps the two actionable skip reasons to one sentence each:
   `NotAuthorized` → `nekotui helper install`, `ContainerMissing` → start the carrier
   (`colima start`), `docker context ls`, `just zapret-ctr-doctor`. Both present → both commands.
2. `restore_outcome` appends it as a `; fix: …` clause **after** the skipped list, so the remedy is
   read with the fact it belongs to and one line still describes one transaction.
3. The confirmation a reader sees before restoring uses the same reasoning: `reason_sentence` in the
   TUI spells the command for both reasons, so the loss is known *before* it is accepted.
4. No new field and no new message channel: the remedy is derived from `skipped`, which the plan
   already carries, and `restore_outcome` stays pure and testable.

## Consequences

- A restore that drops the TUN now says `TUN needs the privileged helper: run nekotui helper install`
  — the reader can act without reading the source.
- A restore that cannot find the container runtime says which command starts the carrier, and that the
  machine's own capability report is `just zapret-ctr-doctor`.
- The line remains **partial**: naming a remedy does not turn a loss into a success (`ADR-0149`'s rule
  that a warning is not a loss stands; so does the opposite).
- The daemon still does not prompt. A password belongs to the window, and this ADR does not make the
  background transaction interactive; it makes the daemon say what the window must do.
- Tests: `remedy_tests` pins each reason, the combined sentence, and that a non-actionable skip
  (`ServerGone`) has none; the TUI test pins the sentence a reader reads in the confirmation.

## Alternatives rejected

- **Leave the sentence and document the commands in the runbook.** The reader is looking at the
  restore line, not at the runbook, and the line is where the loss is announced.
- **Turn the skip into a refusal.** A snapshot whose TUN cannot be authorized still restores every
  connection; refusing the whole restore would trade a partial success for a total loss.
- **Prompt from the daemon.** `Prompt::Never` exists because a background reconcile that raises a
  dialog asks for a password while nothing is being done; the fix for a missing authorization is the
  user's own action, and this ADR names it.
