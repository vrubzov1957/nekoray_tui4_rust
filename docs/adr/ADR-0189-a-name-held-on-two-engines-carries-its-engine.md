# ADR-0189 — a name held on two engines carries its engine in the name

**Status:** Accepted (iteration 69).
**Date:** 2026-11-11
**Related:** `ADR-0085` (the display name and the slug are different strings), `ADR-0086` (a name is
identity only within one engine), `ADR-0181` (a snapshot names the exit's engine),
`zapret-strategy-audit-2026-11-11.md` §4.5, `docs/working/nekotui-rs-iteration-69-working.md`.

---

## Context

Seventeen names out of the twenty-two Flowseal strategies exist **twice** — one row per engine:

```
general ALT4  [flowseal]  nfqws1=unreachable   nfqws2=reachable   ← the "9/9, and it does not work"
general ALT11 [flowseal]  nfqws1=reachable     nfqws2=harmful
general ALT3  [flowseal]  nfqws1=reachable     nfqws2=unreachable
general SIMPLE FAKE [flowseal]  nfqws1=reachable  nfqws2=unreachable
```

Two rows of one name is **legal by design** (`ADR-0086`: `zapret_insert` looks a row up on
`(group_id, name, engine_family)`), and in the TUI they are distinguishable by the engine badge in the
name cell. The ambiguity is elsewhere: `ZapretService::resolve` searches the whole catalog by name and
refuses a name that matches more than one row, so `nekotui zapret test "general ALT11 [flowseal]"`
answers `names 2 strategies`, and the user has to know to type `2:general ALT11 [flowseal]`.

The audit's reading of the user's report is that this is where the impression came from: `9/9` stood
next to the row of **the other engine**, and the row the user enabled was the one that breaks. The
number was true; the name was not specific.

## Decision

**1. A curated entry may carry an explicit `display` name, and the second engine's row uses it.**

`CuratedEntry::display: Option<String>`, applied by `PresetSource::display_override` and returned by
`display_name()`. The override replaces the **name** and never the slug: the slug is the pack identity
`pack install` reconciles against and must not move (`ADR-0085`), so the two strings stay separate for
exactly the reason they were separated.

**2. The suffix goes inside the bracket: `general ALT11 [flowseal·z2]`.**

The audit prescribes the shape, and it is the right one: the bracket already means "where this strategy
came from", so the engine belongs there. A `(z2)` after the bracket would read as a qualifier on the
strategy's own name, and a column is not an answer — the user's complaint is about the *name* they
type.

**3. Uniqueness is enforced where the names are written: the pack builder refuses two entries with one
display name.**

`build()` keeps a `BTreeSet<String>` of display names and refuses an empty or duplicate one, with the
offending name in the error. The rule is checked at the one place that assigns names, rather than
hoped for in a catalog that could be seeded from three sources.

**4. The override is a prefix of the upstream name plus a bracket, and the verifier says so.**

`verify-static.py`'s pack check was repointed: an entry with a `display` must start with
`"<upstream name> ["`, so an override can rename the source token and nothing else. A rename of the
strategy itself still has to go through the upstream name, where the slug also follows it.

## Consequences

* Every one of the 186 rows in a fresh seed holds its name once; `ambiguous_names()` is empty, and
  `nekotui zapret test "general ALT11 [flowseal]"` resolves to exactly one row.
* `general ALT13 mod+TIMER [bobr]` keeps the name the user asked for, because bobr has no `nfqws1`
  twin — the override is applied only where a second row exists.
* The TUI is unchanged: the name cell still shows the engine badge, and now the name says it too. Two
  independent statements of one fact, which is deliberate here — the badge is the column, the name is
  what a user copies.
* 16 rows in the shipped catalog carry `·z2` (17 names, one of which — `general ALT11` — is the
  `harmful` row the seeding filter removes, so it is not in the catalog at all).
* An older snapshot naming the bare `general ALT11 [flowseal]` still restores the `nfqws1` row, because
  the `nfqws1` row's name did not change (`ADR-0181` already carries the engine for the other case).

## Alternatives considered

* **A mandatory engine column in the list.** The engine badge is already in the name cell; a fourth
  column would push the row's real content off a narrow terminal, and it does not help the CLI, where
  the name is typed.
* **Refuse the second row at insert time.** Two rows of one name on two engines is what makes a
  catalog of two engines possible at all (`ADR-0086`); the duplicate is not the defect, the *identical
  display string* is.
* **Rename only at the CLI's resolution layer** (accept an ambiguous name and test both rows). A test
  of two strategies is not a test of one, and the sweep would file the result under one row anyway.
