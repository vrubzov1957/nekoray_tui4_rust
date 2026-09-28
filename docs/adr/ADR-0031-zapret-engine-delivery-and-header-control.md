# ADR-0031: The zapret engine is fetched, never redistributed, and the header grows one orthogonal control

Status: Accepted
Date: 2026-09-27

## Context

ADR-0028 decided *how* the raw-tier engine is acquired (fetch the pinned upstream release, verify
every file by content) and recorded why a fetch beats a build. It did not decide **where the fetched
bytes are allowed to end up**, because until now nothing put them anywhere a user could reach: the
engine lands in `target/nekotui-tools/bin/`, which exists only in a developer's checkout.

Two questions were open, and both were raised while planning the delivery slice:

1. **May the engine ship inside the main install package?** The base install
   (`scripts/install.sh`) bundles `bin/sing-box` and `bin/xray` into each version directory. A
   bundled engine would be one fewer download for the user, and on macOS the daemon is MIT-licensed
   with a `LICENSE` file present upstream.
2. **Where does the engine go once fetched?** `ZapretEngineResolver` reads
   `<install_root>/bin/<engine>`, and both `nekotui` and `nekotuid` set `install_root` to
   `current_exe().parent()` — the *version* directory the launcher execs from, not the stable install
   root. That is the same directory `bin/sing-box` lives in.

The third question — what the user sees in the TUI — turned out to depend on the answer to the first
two, and on how much of the plane is actually wired.

## Decision 1 — the engine is fetched at install time on every platform, and never redistributed

The base install carries neither the engine nor any strategy. A **separate, opt-in installer**
(`scripts/install-zapret.sh`, `scripts/install-zapret.ps1`) is published as a release asset and is
runnable as `curl -fsSL <url> | sh`. It fetches the pinned engine, verifies every file by SHA-256, and
places it where the resolver looks. `scripts/install.sh` is not touched: a default install cannot
acquire zapret even by accident, which is the property the separation exists for.

### Why not bundle it

The licensing evidence in ADR-0028 is the deciding factor, and it is not uniform across platforms in a
way that would let us bundle "the easy ones":

* `bol-van/zapret` (the Linux `nfqws` and Windows `winws` engine) **ships no licence file at all**.
  GitHub detects none for the repository; the MIT grant we rely on is the one the *redistribution
  notices* assert, naming bol-van's copyright. Downloading those bytes from the copyright holder's own
  release keeps the licence between the user and upstream. Putting them in our release archive would
  be the one act the current position avoids.
* `naladwepo/zapret-for-mac` (the macOS `zapretd`) is MIT with a `LICENSE` file, so bundling *that*
  one is defensible on its own.

Bundling only macOS would therefore be defensible and still wrong, for a reason that has nothing to do
with licences: it would give the product **two delivery mechanisms** for one engine — bundled on one
platform, fetched on two — with two code paths, two sets of failure modes and two things to keep in
sync, in exchange for saving a download the opt-in script performs anyway. For a team of one or two
people, one mechanism that is correct everywhere beats two that are each locally justifiable. The
user-visible difference is nil, because the strategies arrive through the same script regardless.

### Why the version directory, and what it costs

The engine goes to `<install_root>/versions/<version>/bin/<engine>`, next to `sing-box` and `xray`,
because that is where the resolver contract already points and where the launcher already looks. The
engine is an auxiliary binary like the other two; the only thing special about it is that it is
fetched separately, for legal reasons rather than architectural ones.

The cost is real and is recorded rather than hidden: **upgrading the base application does not carry
the engine across**, because the upgrade stages a new version directory. The installer is idempotent
and cheap to re-run, and `just zapret-dev-run-status` / the doctor report an engine that is missing for the
active version with the command that fixes it, so the state is visible rather than mysterious. Making
the engine survive upgrades instead would mean either writing into a directory the resolver does not
read, or teaching `install.sh` about zapret — and the second is exactly the coupling the separation
exists to prevent.

## Decision 2 — the header gets one control with its own accent, and it is not a header *mode*

The zapret plane gets a single right-side control in the runtime row, immediately after `TUN`, bound
to `z`, labelled `Zapret`, and painted with its own accent (`theme::PURPLE`, the same lilac the
palette already defines) whenever the plane is live. It is deliberately **not** a `HeaderMode`
variant:

* The header surface is a statement about **which port-owning plane has the runtime** (idle gray,
  SOCKS green, system proxy blue, TUN red). The zapret plane owns no port — §11.1 says so explicitly,
  and its only coupling to the others is the exclusion ADR-0030 settles.
* Zapret and the port-owning planes are **orthogonal**: the exclusion forbids zapret + TUN, but
  zapret + SOCKS and zapret + system proxy are both permitted, because packet-level capture sits below
  the level at which "a proxy port" means anything. A `HeaderMode` variant would therefore have to
  hide either the SOCKS state or the zapret state whenever both are live, and a header that can lie
  about one plane is worse than a control that names one.

So `ControlKind` gains a variant that carries its own accent — a toggle that is not a mode member —
while `Toggle` keeps borrowing the mode accent and `Status` keeps the muted readout. The practical
effect is the one that was asked for: the button is lilac when the plane is on, white when it is off,
and the header keeps telling the truth about whatever owns the port.

### Why the button cannot be added on its own

`runtime_buttons` is the easy half. The control is currently **unbacked**, and the chain has four
missing links, in dependency order:

| # | link | state |
|---|---|---|
| 1 | a strategy to activate | the catalog has a path accessor (`AppPaths::zapret_catalog_dir`) and **no reader**; `neko-store` has the tables but no query surface in use |
| 2 | `neko-control::AppService` apply/stop | **absent** — `neko-control` only *observes* `applied.slots.zapret` to compute readiness |
| 3 | `neko-api` routes | **absent** — `neko-api` contains no reference to zapret at all |
| 4 | TUI client method, action, button | absent, and the button is the only part that is small |

`RuntimeHandle::zapret_apply` exists in the coordinator and is tested, but nothing in `neko-control`
calls it. So a `z` binding today would be a control with nothing to apply, which is worse than no
control: the repository's convention is that a placeholder states the step that will fill it
(`HostEngine`'s refusing constructor is the precedent), not that it silently does nothing.

The button therefore lands with links 1-3, as one slice. This ADR fixes its *shape* — position, key,
label, accent, and the fact that it is orthogonal rather than a mode — so that slice has a target to
build against instead of a design argument to have first.

## Decision 3 — the macOS daemon is *not* installed by the installer, and this is forced rather than chosen

The installer places the `zapretd` **binary**. It does not install the LaunchDaemon jobs, and the
reason is not a preference for laziness:

Upstream's `Daemon.Run` loads its active strategy **before** it binds the control socket, and returns
the load error — so a daemon whose strategy does not resolve exits, and launchd restarts it in a
throttle loop with no socket to talk to. The strategy document is written by the first `Enable`,
because only a caller holding a compiled strategy can produce it. A job bootstrapped at install time
would therefore be a job that **cannot come up**, and it would do so before the user has chosen
anything.

So `ZapretdEngine::ensure_daemon` installs the jobs lazily on the first `start`, as one idempotent
self-healing repair that spends at most one authorization and needs none at all when the plists, the
document and the loaded jobs are all current. The installer could only duplicate that plan in shell —
a second source of truth for a privileged operation — and it would have to write a strategy document
it does not have. `just zapret-dev-run-status` reports the daemon's state so the installer's outcome is
visible either way.

## Consequences

* The engine has one delivery path on all three platforms, and the base install stays zapret-free by
  construction rather than by discipline.
* An engine present for a *different* version than the active one is a state the product must report
  clearly; it is a `ZapretEngineUnavailable` with a reason that names the path, which is already the
  shape the resolver produces for a missing engine.
* The header control's design is settled, so the strategy slice is a wiring exercise rather than a
  design debate — but it is **not** delivered by this ADR, and no control is added before it is
  backed.
* `just zapret-*` recipes cover the developer's half of the same flow, so the dev loop and the
  user-facing script exercise the same resolution rules.
