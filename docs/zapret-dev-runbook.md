# Running the zapret raw tier on a development machine

> **DEPRECATED (ADR-0044) — this runbook describes the retired host-engine track.** The raw tier's
> main path is a **Linux container exit**: `just zapret-ctr-setup` prepares the ecosystem, the product
> starts exits with `nekotui zapret exit up <strategy>` / `just zapret-ctr-exit-up`, and the probe
> enters the exit (ADR-0046). The `just zapret-dev-*` recipes this document is built around were
> removed with `scripts/stage-zapret-engine.sh`, the macOS `zapretd` path is off the tree, and the
> Linux host `nfqws` survives only as the deprecated fallback `enable` takes when no container
> runtime can serve. **On Windows the product has no host engine at all** — the raw tier there is
> the same Linux-container exit as everywhere else — so nothing below should be read as advice to
> fetch `winws.exe` or `cygwin1.dll`, and the `just zapret-dev-*` recipes no longer exist. The
> Windows `winws` lines are kept only as the record of the retired track (ADR-0044, ADR-0160).
> What still applies here: the catalog/import semantics and the §9.4 probe rules.
> The living documents are `docs/architecture/zapret-container-router-handbook.md` and
> `docs/architecture/zapret-ctr-checklist.md`.

This is the procedure for driving the zapret subsystem end to end on a developer's own machine: fetch
the engine, get strategies into a group, bring one up, prove it is up, probe it, and look at how the
machine's traffic is being captured.

It exists for two reasons. The first is that the TUI surface (handbook §15) is a later slice, and a
developer who cannot drive the raw tier from a shell cannot test it at all — `nekotui zapret …` is the
same [`neko_control::ZapretService`] calls a UI will make, printed as lines instead of drawn as a list.
The second is that **Z3's and Z4's exit criteria have never been exercised against a real engine**: no
one has yet run this product against a real `zapretd` or `nfqws`. This runbook is that procedure, and
the notes below record what is proven at each step and what is still only claimed.

Commands are `just` recipes, because they carry the environment a bare `cargo run` does not: the
engine is looked up as a **dev override** (there is no `target/debug/bin/`), and the application root
is a private `target/dev-home/` rather than the developer's real `NEKOTUI_HOME`.

## What this machine needs

| | |
|---|---|
| Host | macOS on Apple silicon. `zapretd` is published for `darwin-arm64` only — upstream ships no Intel-macOS asset, and the capability probe reports that absence rather than failing |
| Toolchain | Rust 1.98.1 (`rust-toolchain.toml`), `just`, and `cargo` on `PATH` |
| Network | Only for `just upstreams` and `just zapret-dev-engines`, which fetch and SHA-256-verify pinned releases. Nothing else here reaches the network |
| Privilege | One administrator authorization, at step 4 only. Steps 1–3 and 5–7 need none |

In the retired track this document describes, Linux and Windows were the same flow with a different
engine — `nfqws` and `winws.exe` — and on those platforms the engine was a child of the process that
started it. That is historical: on the product's current path every platform runs the **same
Linux-container exit**, and the only host engine that still exists as the deprecated fallback is
Linux `nfqws`. Windows has none, so the `winws.exe` lines below are a record, not a procedure.

## One-time setup

```sh
just upstreams          # pinned sing-box and Xray
just zapret-dev-setup   # this host's engine (SHA-256 verified per file) + the corpus + a report
```

`just zapret-dev-setup` is three steps in one, and the strategies are part of it on purpose: they are
already on disk in `fixtures/zapret`, so an engine that resolves but has an empty catalog would only
look broken. The two halves stay available alone — `just zapret-dev-engines` for the bytes and
`just zapret-dev-import` for the catalog — and every step is idempotent, so a second run is cheap.

The engine fetch is deliberately **not** part of `just upstreams` or `just setup`: the engine is not
ours to redistribute, and an installation without it stays fully functional because the capability
probe reports it as absent rather than as an error (ADR-0031).

Every recipe below that acts on this sandbox is named `zapret-dev-*`. The `zapret-pkg-*` family is the
same flow against the staged bundle in `dist/<platform>`, and the two never see each other's state —
see the packaged section under step 2.

## Step 1 — see that the engine is there

```sh
just zapret-dev-status
```

What it prints on this machine, and what each line is evidence of:

```
zapret raw tier
  engine directory: …/target/debug/bin
  this build runs:  zapretd (target zapretd strategy document)
  winws    unavailable  …/target/debug/bin/winws.exe
           reason: winws is the raw-tier engine for windows, but this host is macos
  nfqws    unavailable  …/target/debug/bin/nfqws
           reason: nfqws is the raw-tier engine for linux, but this host is macos
  zapretd  available    …/target/nekotui-tools/bin/zapretd (v0.2.0)
  daemon   not installed (installed on the first enable)
```

The two `unavailable` lines are the answer, not a problem: this build has exactly one engine, the
resolver says so before it consults the environment, and it reports the other two as *belonging to
another platform* rather than as *missing*. `zapretd available` is the one that matters, and it proves
the resolver found the bytes, canonicalised them, and read a version banner out of them.

`daemon not installed` is the state before step 4. The launchd job is installed lazily, by the first
enable, because upstream's daemon loads its strategy *before* it binds the control socket and would
otherwise be a job that cannot come up until a strategy exists (ADR-0029, ADR-0031).

## Step 2 — get strategies into a group

```sh
just zapret-dev-import
```

This imports the committed corpus — all 22 Flowseal `1.10.3` strategies — into a group called
`zapret`, creating the group. The underlying command is:

```sh
nekotui zapret import fixtures/zapret/bat --assets fixtures/zapret/assets --tag 1.10.3
```

Three things about it are worth understanding, because each one was a wall before it was handled:

* **`--assets` is required for this corpus.** The fixture tree keeps scripts and payloads apart on
  purpose — `fixtures/zapret/bat/` holds the scripts, `fixtures/zapret/assets/` holds the payload
  blobs and list files they name — so that one copy of each payload serves every strategy that
  references it. The importer searches the script's own directory and its `lists/` and `bin/`
  subdirectories first, then whatever `--assets` names. A **real Flowseal checkout** needs no
  `--assets` at all: it ships `lists/` and `bin/` beside the scripts, which is exactly the layout the
  search path was built for. Point the command at the directory instead of the fixture tree and it
  works the same way:

  ```sh
  nekotui zapret import /path/to/zapret-discord-youtube --tag 1.10.3
  ```

* **The three `*-user.txt` lists are created for you.** Every strategy in the corpus references
  `list-general-user.txt`, `list-exclude-user.txt` and `ipset-exclude-user.txt`, and **the upstream
  release does not ship them** — `service.bat`'s `load_user_lists` creates them on first run, because
  they hold the lists the *user* is meant to edit. Before the import did this, all 22 strategies were
  refused for the same three missing names. They are written empty, into
  `target/dev-home/data/zapret-catalog/user-lists/`, never overwritten, and searched *after* the
  script's own directory — so a user who has edited their own copy keeps it. The import says so when
  it creates them.

* **A directory is imported as a batch.** One file that cannot be converted is reported and the batch
  continues; the command exits non-zero if any file failed, so a script can tell a complete import
  from a partial one. `--name` is refused for a directory, where there is no single strategy to name.

A single file works too, and is how you bring in your own:

```sh
nekotui zapret import "general (ALT).bat" --group my-strategies --tag 1.10.3
nekotui zapret import - --name pasted < some-strategy.bat    # standard input
```

### For the catalog and the engine a packaged run reads

Everything above writes `target/dev-home`, the disposable dev sandbox. `just run-package` starts the
staged bundle with `NEKOTUI_HOME` cleared, so that run keeps its catalog in the platform's own
application directory instead — `~/Library/Application Support/NekoTUI/catalog-v1.sqlite3` on macOS,
`$XDG_DATA_HOME/nekotui/catalog-v1.sqlite3` (or `~/.local/share/nekotui/…`) on Linux,
`%LOCALAPPDATA%\NekoTUI\catalog-v1.sqlite3` on Windows. Nothing the dev import wrote is visible from
there, which is what a packaged run reporting `catalog empty` and a `z` group with no strategies is.

**One command takes a fresh bundle to a usable raw tier:**

```sh
just package             # stage the bundle (no zapret engine — ADR-0031)
just zapret-pkg-setup    # stage the engine AND import the corpus, then report
```

`zapret-pkg-setup` is the entry point, and the packaged twin of `zapret-dev-setup`. It fetches this
host's engine if it is absent, copies it into `dist/<platform>/bin/`, imports the committed corpus
into the packaged application directory, and reports what the product makes of the result. The
strategies arrive with the engine because they are already on disk in `fixtures/zapret`: an engine
that resolves but has an empty catalog reads as a broken raw tier in the TUI, so a third command to
reach a usable state would be ceremony rather than a choice.

Its two halves are also available alone, for re-running one of them:

```sh
just zapret-pkg-engines   # fetch if needed, then copy the engine into dist/<platform>/bin/
just zapret-pkg-import    # the same corpus, into the catalog a packaged run reads
just zapret-pkg-status    # read-only: that run's engine paths, placement and catalog
```

Every one of them goes through `scripts/run-package.sh` on purpose — it is the single definition of
"a packaged run", so the preparers and the TUI cannot drift about which home counts. The recipes need
the staged bundle and fail with `run: just package` when it is missing, exactly as `run-package`
does. Close a running packaged TUI before an import: it writes the database that process holds open.
The import is idempotent — a second run reports `0 added, 22 updated in place` — and needs no engine
and no proxy binaries.

`run-package` itself never requires any of this. A bundle without a raw-tier engine is complete and
runs as an installed release does, and `run-package` prints one line naming `just zapret-pkg-setup`
rather than letting the TUI's `unavailable` be the only sign that anything is missing.

Nothing is downloaded by the recipes above except the engine. The corpus is committed in
`fixtures/zapret`, and `scripts/install-zapret.sh` fetches the *engine* only: "No strategy collection
is downloaded: strategies arrive through the application."

`just package` stages `sing-box` and `xray` into the bundle but deliberately stages no zapret engine
— ADR-0031: the engine is fetched, never redistributed — so `zapret status` from a fresh bundle
reports `zapretd` absent at `dist/<platform>/bin/zapretd`, and that is precisely the state
`zapret-pkg-engines` exists for.

The bundle resolves the engine exactly as an installed app does, because `install_root` is the
directory the executable sits in. The bytes come from `target/nekotui-tools/bin`, the same files
`zapret_env` points the dev recipes at: they are read and never moved, so the `target/dev-home`
sandbox and the dev loop are untouched. Only the file the resolver asks for travels — `zaprctl` does
not, because the product speaks the control socket itself instead of shelling out to upstream's CLI.

It cannot leak into a release either. `scripts/archive-release.py` refuses to archive a bundle that
carries a raw-tier engine, so a local copy is not a redistribution path, and `just package`
re-stages `dist/` from scratch, dropping it again — re-run `zapret-pkg-setup` after every packaging,
or `zapret-pkg-teardown` to drop the engine without re-packaging. The environment override
`NEKOTUI_ZAPRET_ZAPRETD=...` still works as a scratch alternative, since `release_mode` is `false` in
every build today, but it has to be set on every invocation while the staged copy is resolved on its
own.

### Which environment a recipe acts on

Every environment-scoped recipe says so in its name: `zapret-dev-*` acts on `target/dev-home` plus
the `target/nekotui-tools` engine overrides, and `zapret-pkg-*` acts on `dist/<platform>` through
`scripts/run-package.sh`. `just --list | grep zapret-dev` and `grep zapret-pkg` therefore print two
complete surfaces, and no recipe has to be guessed at. The two environments are independent by
construction: the dev sandbox is disposable and lives in the build tree, while the packaged run keeps
its state in the platform's own application directories, so neither can see the other's catalog.

## Step 3 — see what you got

```sh
just zapret-dev-list
```

One line per strategy: a `*` when it is the active one, its name, its capability tier, its last probe
outcome, and its id. The names are the upstream ones with the source in brackets (ADR-0086), so the
corpus gives you `general [flowseal]`, `general ALT [flowseal]`, `general ALT2 [flowseal]` …
`general ALT13 [flowseal]`, `general EXP [flowseal]`, `general FAKE TLS AUTO [flowseal]` and its
`ALT` variants, `general SIMPLE FAKE [flowseal]` and its `ALT` variants. The engine is not in the
name — it is the badge in the list, and a packed zapret2 strategy of the same lineage carries the
same name beside it.

Any of those is a valid argument to `--strategy` in the next steps: an exact id, a unique id prefix,
a name, or a name qualified with its engine (`1:general ALT9 [flowseal]`, `nfqws2:…`) all resolve. A
name that matches more than one strategy is **refused** with the candidates and their engines listed
rather than resolved to whichever came first — picking one for you is how the wrong strategy (or the
wrong engine's strategy) ends up enabled.

Nothing is active yet, and nothing is capturing. That is the state the next step changes.

## Step 4 — bring one up, and see that it is up

```sh
just zapret-dev-enable 'general ALT [flowseal]'
```

**This is the step that asks for privilege.** On macOS the first enable installs a system launchd job,
so expect **one** administrator authorization dialog — not one per file. The step plan is deliberately
built to prompt once: the two plists and the strategy document are staged into a directory the caller
can write, and a single authorized batch copies them into place, sets root ownership and the modes
launchd requires, and runs `launchctl bootstrap system`.

What lands on the system:

| | |
|---|---|
| `/Library/LaunchDaemons/dev.nekotui.zapretd.plist` | the daemon job |
| `/Library/LaunchDaemons/dev.nekotui.zapretd.guard.plist` | the anchor guard, re-checked every 5 s |
| `/Library/Application Support/NekoTUI-Zapret/` | the daemon's own state directory |
| `/var/run/nekotui-zapretd.sock` | the control socket this product speaks the control protocol to |
| `/var/log/nekotui-zapretd.log`, `.err.log` | launchd captures the daemon's output here, as root |

The pf anchor is `nekotui-zapret`, and it is the daemon's to own — see step 6.

Now look at the same two reports again:

```sh
just zapret-dev-status
just zapret-dev-list
```

`status` should now show `daemon installed, answering on the control socket`, and an engine snapshot
that reads `running` with the strategy id and a pid. `list` should show `*` against the strategy you
enabled. **That is what "enabled and visible" means here**: the `*` is the persisted active row and the
snapshot is the engine's own reported state, so the two agreeing is the claim, and either one alone is
not.

To take it down:

```sh
just zapret-dev-stop
```

Stop is safe when nothing is running — a stop after a crash, or before anything was ever enabled, is
not an error.

### Enabling again after a stop

**This is the failure that made a working strategy look broken**, so it is worth knowing what the
words mean. The daemon keeps two flags, and only one of them is about traffic:

| Flag | Meaning | Set by |
|---|---|---|
| `enabled` | the user *wants* the datapath | `start` sets it, `stop` clears it |
| `running` | the datapath is *actually steering* | the datapath goroutine |

Selecting a strategy (`use`) switches it and touches **neither**. So a strategy can be selected,
reported as active, and desynchronise nothing at all — the daemon says so in the reply, in a
`warnings` field that reads *"the datapath is not running, so this takes effect when it starts"*.
`enable` therefore sends **`use` and then `start`**, and `start` is what blocks until `running` is
true (bounded at 12 s, and idempotent when it is already up). If it cannot come up, the daemon's own
reason is what `enable` reports — it does not leave the slot `running` with a footnote.

The one-line check that the datapath is really up, rather than merely selected:

```sh
just zapret-dev-status   # the transport line must read `divert is running`, not `enabled`
```

Read the daemon's own stderr if the transport never comes up — `/var/log/nekotui-zapretd.err.log`,
which launchd writes as root. There is deliberately no `just` recipe for it: reading a root-owned log
is `sudo`'s job, not the build system's.

## Step 5 — probe it, the way the upstream tester does

```sh
just zapret-dev-test                  # the active strategy
just zapret-dev-test general-simple-fake
just zapret-dev-test --refresh        # ignore the rate-limit and probe again
```

The endpoint set mirrors Flowseal's own `utils/test zapret.ps1` / `utils/targets.txt`: Discord,
YouTube (including `redirector.googlevideo.com` and `i.ytimg.com`), Google and Cloudflare. The
difference is deliberate — the upstream script's lightest checks stop at connect, and the failure this
subsystem exists to defeat happens *after* the handshake, so every probe here issues a real ranged GET
and reports what came back.

Each probe is classified as `answered`, `cut`, or `failed`, and the strategy's outcome is derived from
the set: all answered is `reachable`, none answered with a cut among them is `unreachable`, and none
answered with no cut at all is `error` (nothing reached the network, which is a different problem).
The command **exits non-zero** for `unreachable` and `error`, which is what makes it usable in a loop
over the catalog.

Two properties are worth knowing before you read the output:

* Probes go out with `no_proxy()`. A probe that travelled through the system proxy would report the
  proxy's health and call it the strategy's.
* A second probe of the same strategy within 60 s returns the **persisted** observation and performs
  no network I/O (handbook §9.4). That window survives the process boundary, because the observation
  time is a column — so `just zapret-dev-test` twice in a row is one probe and one cache hit, and the
  output says `(cached; …)`.

### Before you trust a sweep, scrub the probe exits

A `zapret test` measures through an exit that is **already running** when one matches, instead of starting
its own — that is the whole point of `plan_test_route`, and it is why a test is honest on a machine where a
channel is armed. The match is `(strategy, engine)`, and **neither half is unique across `NEKOTUI_HOME`s**:
an exit started from one home is a container like any other, so a test run from a *different* home can find
it, match it, and report **that** strategy's result against the other catalog's row. The number looks like a
number; nothing says it came from elsewhere.

That is not hypothetical — it happened during iteration 30 and produced a wrong measurement
(`nekotui-zapret-exit-2081`, started from a `dev`-style home, served a sweep from another home whose own
`general ALT4 [flowseal]` row carried a different IR). Until the home is part of the exit's identity,
**start every sweep from a clean container state**:

```sh
# every zapret exit this product started, running or stopped
docker ps -aq --filter "name=nekotui-zapret-exit-" | xargs -r docker rm -f

# and prove it, before the first probe
docker ps --filter "name=nekotui-zapret-exit-" --format '{{.Names}}\t{{.Status}}'   # expect no rows
```

Two more things this costs you, both worth knowing:

* **A probe whose process is killed is never collected.** `zapret test` tears down the probe it started
  when the measurement ends, so `Ctrl-C`ing a long sweep leaves one container behind per interrupted step.
  `nekotui zapret exit status` shows them; the command above removes them.
* **`docker rm -f` on a probe mid-measurement is not free.** The run you killed reports fewer endpoints
  than the tester has (a `6/9 endpoints answered, 0 cut` line means three endpoints never reported at all),
  which is a *different* signature from a strategy that cut them. Re-run it rather than reading it.

### A `cut` on a Google host — the divergence was real, and it is fixed

Measured on this host with the datapath **up**, at the same moment, all direct (no proxy):

| probe | `www.youtube.com` | `youtu.be` | `redirector.googlevideo.com` | `discord.com`, `i.ytimg.com`, `google.com`, `cloudflare.com` |
|---|---|---|---|---|
| ours (`reqwest` + rustls) | timeout | timeout | timeout | ok |
| `curl` (LibreSSL) | ok < 0.6 s | ok | ok | ok |
| `python ssl` (OpenSSL) | ok < 0.2 s | ok | ok | ok |

With the datapath **down** all three agree. So the probe was not broken in general — it diverged *only
on the desynced path*, and only for some hosts. The cause was the one the table suggests: the desync
(`fake`, `tlsrec`, `segment`) is tuned against a browser/`curl` ClientHello and rustls's differs in
cipher list, extension set and length, so it was split at a different offset. `general-alt9` is
`raw-required`, which made this the path that mattered.

**Resolved: the probe now uses the platform TLS stack (ADR-0050).** `reqwest` is built with
`native-tls` — SecureTransport on macOS, SChannel on Windows, OpenSSL on Linux, which is what `curl`
uses — and the same exit scores 9/9 in twelve runs out of thirteen. A `cut`/`unreachable` verdict on a
Google host is now a verdict about the strategy. The probe's description line names the stack it was
linked against, so a report can still be argued with; the history of the divergence is in
`docs/architecture/zapret-open-work.md` §3.1.

Two accuracy mechanisms came out of the same comparison and are now in the probe (ADR-0051): each
endpoint that does **not** answer is retried (up to `ATTEMPTS_PER_TARGET`, because one handshake is not
a measurement), and redirects are **not** followed (so `youtu.be`'s `303` no longer reports
`www.youtube.com`'s answer under `youtu.be`'s name). The report's per-probe note shows `attempt N` only
when there was more than one.

## Step 6 — how the machine's traffic is being captured

```sh
just zapret-dev-capture
```

There is **no separate capture switch, on any platform**, and the output says so out loud:

```
capture  pf anchor + divert socket — owned by the zapretd daemon; ON
         the daemon loads its own pf anchor and reads from a divert socket; the control socket is /var/run/nekotui-zapretd.sock
         there is no separate capture switch: enabling a strategy is enabling capture
```

That is not a missing feature. On macOS `zapretd` loads its own pf anchor and reads from a divert
socket; on Linux the engine's supervisor installs the nftables rule as part of `start`; on Windows
`winws.exe` opens the WinDivert driver. Modelling a second toggle would mean a switch that has to be
kept in sync with the first, and the only honest thing to do with it is report which mechanism is
active. `ON`/`off` here tracks the engine snapshot from step 4, so this line is the *same fact* as
step 4's `running`, stated in terms of packet capture.

One consequence is worth stating plainly: **while a strategy is enabled, this machine's traffic is
being captured and rewritten.** If you want your machine back, `just zapret-dev-stop`.

## Step 7 — the whole thing, in order

The unprivileged half is one recipe:

```sh
just zapret-dev-e2e
```

which fetches the engine, imports the corpus, lists it, and reports capture. It stops short of
`enable`, because that is the step that asks for privilege and a recipe should not spring a password
dialog on someone who ran it for the listing. The privileged half is then, in order:

```sh
just zapret-dev-enable 'general ALT [flowseal]'
just zapret-dev-test
just zapret-dev-capture
just zapret-dev-stop
```

## Undoing it

| | |
|---|---|
| Stop the engine, and remove the launchd jobs with it | `just zapret-dev-stop` |
| Remove the fetched engines | `just zapret-dev-teardown` |
| Start over completely | `rm -rf target/dev-home` — the catalog, the group and the seeded user lists all live under it, and nothing outside it is touched by steps 1–3 |

`just zapret-dev-stop` runs `nekotui zapret stop`, which is the *teardown*: it sends the daemon a
`stop` even when this process holds no engine slot (a fresh process holds none, which is why this used
to be a no-op), then boots both launchd jobs out and removes both plists
(`zapret_daemon::uninstall_steps`). That plan is deliberately **not** duplicated in a recipe — a
second source of truth for a privileged operation — so the recipe calls the product's own.

The upstream `zapret-for-mac` installation, if the machine has one, is **never touched**: the probe
notices it and `status` says so (§9.5). It is a different label, a different socket and a different
plist, and this product does not manage it.

## Finding and removing a daemon that is already installed

Use this to confirm a clean slate before checking that the product brings the raw tier up correctly,
or to clean up after a run that died badly. Everything in the first block is **read-only and
unprivileged except where marked**, and none of it starts or stops anything.

```sh
# The product's own view. This is the one command that answers "is any of this ours, and is it live?",
# and it reads the plist, the socket and the capability probe rather than a shell guess.
just zapret-dev-status

# The two jobs, and the two job definitions.
launchctl print system/dev.nekotui.zapretd
launchctl print system/dev.nekotui.zapretd.guard
ls -la /Library/LaunchDaemons/dev.nekotui.zapretd*.plist

# The process and the control socket it listens on.
pgrep -fl zapretd
ls -la /var/run/nekotui-zapretd.sock

# The pf rules the daemon owns, one anchor per placement. Needs root, and starts nothing.
sudo pfctl -a nekotui-zapret -s rules
sudo pfctl -a nekotui-zapret-embed -s rules

# Leftovers. None of these is a running datapath — the data directory is deliberately kept across an
# uninstall so a re-install remembers the last strategy, and `state/` is root-only.
ls -la "/Library/Application Support/NekoTUI-Zapret"
ls -la /var/log/nekotui-zapretd.log /var/log/nekotui-zapretd.err.log

# A foreign install, which we report and never touch.
ls -la /Library/LaunchDaemons/io.zapretmac.zapretd.plist /var/run/zapret-mac.sock
```

To suppress all of it, use the product's own teardown — it is one command and one authorization:

```sh
just zapret-dev-stop          # dev sandbox; `just zapret-pkg-stop` for a packaged run
```

If the application is gone but its job is not, do it by hand. **The order matters**: boot the guard
out first, then the daemon. `bootout` sends `SIGTERM`, and the daemon answers it by running its own
rollback — it flushes its anchor and reverts what it journalled — so nothing here has to touch pf.
Removing the plists without booting out first would leave a loaded job with no definition, which
launchd keeps until the next boot.

```sh
sudo launchctl bootout system/dev.nekotui.zapretd.guard
sudo launchctl bootout system/dev.nekotui.zapretd
sudo rm -f /Library/LaunchDaemons/dev.nekotui.zapretd.plist \
           /Library/LaunchDaemons/dev.nekotui.zapretd.guard.plist
```

The leftovers are optional, and each has a cost worth knowing before you remove it:

```sh
# The daemon's own state, including the strategy document it last loaded. Removing it means a
# re-install starts from "no strategy was ever active".
sudo rm -rf "/Library/Application Support/NekoTUI-Zapret"

# launchd's captured stdout/stderr. The `.err.log` is what step 4's troubleshooting table points at.
sudo rm -f /var/log/nekotui-zapretd.log /var/log/nekotui-zapretd.err.log
```

Two things **not** to do. Do not `kill -9` the daemon and stop there: the steering rule carries a
`route-to` at the daemon's own `utun`, and the rule outlives the process, so a hard kill leaves every
connection in the strategy's port window black-holed until something flushes the anchor. The guard job
exists to bound exactly that window, and `bootout` avoids the situation entirely by letting the daemon
roll back. And do not remove the **upstream** plist or socket: `io.zapretmac.zapretd.plist` and
`/var/run/zapret-mac.sock` belong to `zapret-for-mac`, not to this product.

On Linux and Windows there is nothing persistent to find or remove: the engine is a child of the
process that started it, so stopping that process (or `just zapret-dev-stop`) takes the datapath and
its rule with it, and no job is ever installed.

## When something goes wrong

| Symptom | What it means |
|---|---|
| `zapretd unavailable` in step 1 | `just zapret-dev-engines` was never run, or `target/nekotui-tools/bin/zapretd` was removed. The `reason:` line says which |
| Every strategy refused for three `*-user.txt` names | An import that predates the user-list seeding, run against a tree that does not have them. Re-run `just zapret-dev-import`; the files are created on the way through |
| `3 referenced asset(s) could not be resolved: …` naming a payload | The strategy names a blob that is not in the search path. For the fixture corpus that means `--assets fixtures/zapret/assets` was omitted; for a checkout it means the file is genuinely missing from `bin/` |
| `another NekoTUI runtime owns this installation` | Something else holds the runtime owner lock — a running TUI, or another `nekotui zapret` command. Stop it, or run the command from that runtime's own UI. This message is now used **only** for that case; a lock that could not be taken for any other reason says so instead |
| `could not take the runtime owner lock` | The lock itself failed — most often because the process probe could not run. The `Caused by:` line carries the underlying error |
| `the runtime needs the sing-box binary even for a zapret-only command` | A mutating command spawns the runtime, which owns every plane. Run `just upstreams` |
| `no strategy is active; pass one explicitly` | `just zapret-dev-test` with nothing enabled. Enable one first, or name one |
| The engine reads `running` but nothing is unblocked | The datapath is selected but not steering. Before iteration 12 this was the normal outcome of enabling after a stop, because only `use` was sent; `enable` now sends `start` too. If it still happens, the transport line in `just zapret-dev-status` is the fact to read, not the engine's pid |
| The daemon is installed but not answering | `just zapret-dev-status` says `installed, not answering`. Read `/var/log/nekotui-zapretd.err.log` — it is the daemon's own stderr, as root |

## What is still not proven

Honesty about the boundary is part of the procedure. As of this writing:

* **Z3's exit criterion has never been demonstrated.** Every clause has an owner and the two things an
  argv engine cannot be told — where its assets are, and what traffic reaches the queue — are
  implemented, but no run has ever happened against a real `nfqws`, because this host is not Linux.
* **Z4's exit criterion HAS been demonstrated** (2026-09-27, macOS). A real `zapretd` v0.2.0 activated
  `general-alt9`, brought the datapath up on `divert`, and direct `curl` reached `www.youtube.com`,
  `youtu.be` and `i.ytimg.com` in under 0.6 s **only while it was up** — with the datapath down the
  same three time out. The evidence, the `use`-vs-`start` defect it exposed and the fix are in
  `docs/architecture/zapret-open-work.md` §1–§2.
* **The TUI does not reach the raw tier yet.** This runbook is the CLI, which makes the same
  `ZapretService` calls a UI will. `neko-api` has no zapret routes and the header control has no
  zapret screen; the specified behaviour is in `docs/architecture/zapret-open-work.md` §4 and both are
  named as remaining in `project.json`.
* **Two steering questions are open** and are answered by a test, not a run: whether the TUN plane and
  the raw tier may coexist on a platform where the transports are structurally different, and whether
  traffic arriving through a **SOCKS inbound** can be kept out of the capture window at all. Today
  steering is output-only and `WindowSpec` has no direction field, so an inbound window is
  *unrepresentable in the IR* rather than merely unimplemented — see §5 of the same document.

The end-to-end test that *is* run on every `cargo test` is
`crates/neko-control/tests/zapret_slice.rs`: it imports the whole committed corpus through the same
service the CLI uses, checks the group, the catalog, the resolution and the capture report, and stops
at the engine boundary on purpose — a test must not install a system daemon.
