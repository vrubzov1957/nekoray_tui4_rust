# ADR-0181 — a snapshot names the exit's engine, so a restore is not ambiguous

**Status:** Accepted (iteration 68).
**Date:** 2026-11-10
**Related:** `ADR-0086` (a name is identity only within one engine), `ADR-0085` (the strategy slug),
`ADR-0176` (a partial restore names the command that fixes it), `docs/working/nekotui-rs-iteration-68-working.md`.

---

## Context

**The report.** Pressing `f` restored four connections and one exit and skipped another:

```
exit general ALT [flowseal] was not restored: "general ALT [flowseal]" names 2 strategies
snapshot restored in part: 4 connections and 1 zapret raised; skipped: zapret general ALT [flowseal]
```

**Why it happened.** `LayerExit` stored the strategy's display name and nothing else. The installed
catalog holds the Flowseal names on **both** engines (`ADR-0086`), so `ZapretService::resolve` — which
refuses a name that matches more than one row, on purpose — had two candidates. The snapshot could
have known which one it meant: the container it was captured from carries
`nekotui.zapret.engine`, and `ZapretExitRow` already read it. The field was simply not carried into
the layer.

The same bug reached two other paths that pass an exit name to the product: the rollback that raises
the exits `T4` stopped, and the LAN correction that re-shares a matched exit.

## Decision

**1. `LayerExit` records the engine, optionally.**

`#[serde(default)] pub engine: Option<EngineFamily>`. `None` is an older snapshot or a container
started before the label existed; both mean "unknown", never "the other engine".

**2. The restore names the engine in the selector it hands to the product.**

The selector is the badge spelling the parser already accepts — `1:<name>` / `2:<name>` — rather
than the diagnostic name (`nfqws`), because only the badge is an engine prefix today. A layer with
no engine keeps passing the bare name, which is the old behaviour.

**3. A running exit is matched on `(name, engine, pinned port)`, with unknown on either side
matching as before.**

A snapshot that knows it ran `nfqws` must not adopt the container currently running the same name on
`nfqws2`; but an old snapshot and an old container must still be recognisable, or every restore
would re-create an exit that is already up.

## Consequences

* A snapshot captured from a real exit restores that exit on the engine it ran, on a catalog that
  holds its name twice.
* Older snapshots keep restoring exactly as they did — including the ambiguity, which is now the
  only remaining case; the refusal's own detail already names the ids and the engine qualifier.
* The wire format grows one optional field; no schema version bump is needed, and a reader that does
  not know it ignores it.
