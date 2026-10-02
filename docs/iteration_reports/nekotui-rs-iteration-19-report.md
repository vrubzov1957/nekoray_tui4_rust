# nekotui-rs — iteration 19 report

**Status: COMPLETE (pending commit)**
**Date:** 2026-10-02
**Project id:** `nekotui-rs`
**Base commit:** `f2315ef` — `fix(zapret-ctr): load NFQUEUE modules on WSL2 and stop trusting Docker Desktop as a carrier`
**Scope:** finish what iteration 18 proved but left unbuilt — make the **product** and the **ecosystem
scripts** actually select and use a native `dockerd` inside WSL2, instead of `docker` from `PATH`
(Docker Desktop). No store schema change, no migration, no upstream version change. One runtime module
(`neko-runtime/src/zapret/carrier.rs`), one Windows script (`scripts/zapret-ctr.ps1`), a no-op twin in
`scripts/zapret-ctr.sh`, and the `justfile`.

The report this iteration answers: *«мы запускали стратегию на локальном прокси 2082 — ютуб не работал,
часть страницы быстро загружалась. Что-то недоделано у нас. Можешь проверить и доделать»*, with the
`just zapret-ctr-setup` output showing `doctor` verdict «this machine cannot run a zapret exit» and
`exit code 1`.

## 1. What was actually wrong

The port-2082 exit was running — but on the wrong daemon:

```
docker ps (Docker Desktop)  → nekotui-zapret-exit-2082 | Up 3 minutes
DOCKER_HOST=unix:///run/nekotui-docker/docker.sock → not running at that moment
```

So the desync never reached the wire: Docker Desktop terminates the container's TCP in userspace and
reopens it from the host (`zapret-container-carrier-verdict.md` §3, §10). The strategy, the bundle, the
NFQUEUE modules and the image were all fine. Two layers still chose the wrong carrier:

1. **The product.** `neko-runtime::zapret::carrier::Carrier::detect` ran `docker` from `PATH`, which is
   Docker Desktop on Windows. Iteration 18 §4.1 named this as the next step.
2. **The scripts.** `Resolve-Runtime` also ran `docker` from `PATH`, and `zapret-ctr-setup` depended on
   `zapret-ctr-doctor`, which returned 1 under Docker Desktop — so the whole setup aborted.

## 2. What was built

### 2.1 The product talks to a native WSL2 daemon (`carrier.rs`)

`Carrier` gained a `wsl: Option<WslCarrier>` transport. On Windows, `detect` prefers WSL2 over `docker` on
`PATH` (an explicit `NEKOTUI_CTR_RUNTIME` still wins). Every subcommand becomes

```
wsl -d <distro> -u root -- docker [-H <socket>] <args…>
```

* `-u root` because the daemon's socket is owned by root inside the distribution while the product runs as
  the Windows user.
* The distribution comes from `NEKOTUI_CTR_WSL_DISTRO` when the ecosystem script set it, otherwise from
  enumerating **running** distributions (a stopped one is never started — that changes the machine).
  `docker-desktop` is skipped.
* The socket is `unix:///run/nekotui-docker/docker.sock` — the one `zapret-ctr-carrier` starts — because
  **Docker Desktop's WSL integration replaces the distribution's own `/var/run/docker.sock` with its own**.
* **Answering is not enough.** The daemon's own `docker info --format {{.OperatingSystem}}` is checked:
  Docker Desktop names itself (`Docker Desktop (containerized)`) on every platform, a native `dockerd`
  names the distribution (`Ubuntu 22.04.2 LTS`). Only the second counts as a carrier.
* Bind-mount sources are translated: `C:\Users\…` → `/mnt/c/Users/…` (`Carrier::mount_path`). Without it a
  Linux daemon receives a path it cannot resolve and produces an **empty** directory — the silent
  empty-mount failure the module docs describe — and the exit starts with no `argv.txt`.

`GUIDANCE` now names `just zapret-ctr-carrier` first.

### 2.2 The scripts bring the carrier up and route every call through it

* New command/recipe **`just zapret-ctr-carrier`** (`carrier` in both scripts). On Windows it loads the
  NFQUEUE modules and **idempotently** starts a `dockerd` inside WSL2 on its own socket
  (`/run/nekotui-docker/docker.sock`, `--bip 172.31.240.1/24`) when no native daemon is up; on Linux and
  macOS it is a no-op. `zapret-ctr-setup` now depends on it **before** `zapret-ctr-doctor`, so setup no
  longer aborts on a machine whose only daemon is Docker Desktop.
* One `Invoke-Runtime` adds the WSL prefix to every runtime call; `Invoke-RuntimeOut` is the capture
  variant. `Test-WslDocker` classifies a candidate by its `OperatingSystem`, so the Docker Desktop
  integration on the default socket is rejected.
* Mount paths go through `Convert-ToCarrierPath` before they reach the daemon.
* `Invoke-Product` exports `NEKOTUI_CTR_WSL_DISTRO` / `NEKOTUI_CTR_WSL_DOCKER_HOST` to the product, so the
  CLI and the script cannot end up on two different daemons.

### 2.3 Two PowerShell 5.1 defects found and fixed along the way

* **Inline `sh -c` with embedded double quotes hangs.** `Repair-NfQueue`'s health check was
  `sh -c 'grep -q "^nfnetlink_queue " /proc/modules && …'`. 5.1 drops the quotes when passing a native
  argument, so `grep` reached the distribution without a file and read **stdin**, blocking until the
  120s timeout killed it. Every multi-line script now travels as base64 through `Invoke-WslScript`, whose
  `sh -c` program contains no quotes; this also fixed the doctor's inline network probe.
* **The Go backtick template loses its key.** `{{index .Config.Labels `nekotui.zapret.nfqws`}}` reached the
  daemon without the key, and `index` with no key returns the whole map — `just zapret-ctr-status` printed
  `map[…],…]` where a digest belonged. It now asks for `{{json .Config.Labels}}` and parses it in
  PowerShell; `status` shows the nfqws/sing-box digests and the strategy again.

## 3. Measured, after the change

`just zapret-ctr-doctor` on this host (Windows 10.0.22621, WSL 3.0.1.0, Ubuntu 22.04, kernel
6.18.40.1-microsoft-standard-WSL2):

```
ok  runtime: docker (inside WSL2 Ubuntu)
ok  daemon: 27.5.1 · Ubuntu 22.04.2 LTS · x86_64
ok  carrier: a native dockerd inside WSL2 Ubuntu (unix:///run/nekotui-docker/docker.sock)
ok  the carrier forwards at L3 - packets reach the wire as packets
ok  state directory is shared with the carrier
ok  the WSL2 kernel has NFQUEUE loaded (in Ubuntu)
ok  the daemon reached the registry - it can fetch debian:bookworm-slim
verdict  this machine can run a zapret exit
```

`just zapret-ctr-setup` completes end to end (carrier → doctor → build (cached) → import 22 strategies →
status), where before it stopped at `doctor` with exit code 1.

`target/debug/nekotui.exe zapret exit up general-alt9 --port 2082` — run **without** any `NEKOTUI_CTR_WSL_*`
variables, i.e. the same auto-detection `just run-package` uses — started on the native daemon:

```
nekotui-zapret-exit-2082 | Up | 127.0.0.1:2082->1080/tcp
log  zapret-exit: capture rule installed
log  zapret-exit: socks on :1080 · nfqws pid 9
```

and, curl with OpenSSL **inside WSL**:

| | direct | through the exit (ALT9) |
|---|---|---|
| `https://www.youtube.com/` | `000` (DNS poisoned) | **`200`** |
| `https://www.google.com/` | — | `200` |
| `https://discord.com/` | — | `200` |

The user's «часть страницы быстро загружалась, ютуб не работал» is explained: the exit was on Docker
Desktop, and only its non-desynced paths worked.

## 4. Open questions and what is deliberately not done

1. **The TLS-stack divergence is untouched.** The project's own rustls probe and Windows Schannel still
   disagree with `curl`/OpenSSL on the desynced path (`zapret-open-work.md` §3.1, ADR-0050). That is a
   question about whom to trust in a measurement, not about whether the desync works — and `general-alt9`
   is `hostfakesplit`, tuned for a browser/curl ClientHello.
2. **The POSIX script was changed only additively.** `cmd_carrier` there is a no-op report; Linux/macOS do
   not need a carrier bootstrap, and no measurement says otherwise.
3. **Auto-detection only considers running distributions.** Starting a stopped one (Rancher, podman-
   machine, …) would change the machine and cost minutes, so `zapret-ctr-carrier` names the fix instead.
4. **The default socket is used when it is genuinely native.** On a distribution without Docker Desktop
   integration, `Resolve-Carrier` prefers `/var/run/docker.sock`; on this machine it is Desktop's, so the
   socket `zapret-ctr-carrier` starts is used.

## 5. Verification run

- `cargo test -p neko-runtime --lib zapret::carrier` — 9 pass, including the new
  `a_windows_drive_path_is_rewritten_for_the_distribution`,
  `the_wsl_transport_is_the_only_thing_that_rewrites_a_mount_path` and
  `wsl_names_are_decoded_from_bytes_and_a_non_name_is_dropped`.
- `cargo fmt --all -- --check` clean; `cargo build -p nekotui --locked` clean.
- `scripts/zapret-ctr.ps1` parses under PowerShell 5.1; `scripts/zapret-ctr.sh` passes `sh -n`; `just --list`
  shows `zapret-ctr-carrier`.
- `zapret-ctr-carrier`, `zapret-ctr-doctor`, `zapret-ctr-setup`, `zapret-ctr-status` run end to end, and the
  exit desynchronises YouTube (`000` direct, `200` through the exit).

## 6. How to use it (Windows)

```bash
just zapret-ctr-carrier      # start the native WSL2 dockerd (idempotent; loads NFQUEUE)
just zapret-ctr-doctor       # must say "the carrier forwards at L3"
just zapret-ctr-setup        # carrier + doctor + build + import(package) + status
just zapret-ctr-exit-up general-alt9
# then point a client at 127.0.0.1:2082 as a SOCKS5 server
```

The one-line verdict: on Windows a zapret exit desynchronises when, and only when, NFQUEUE is loaded in the
WSL2 kernel **and** the container runs under a native `dockerd` inside WSL2 — and both the product and the
recipes now choose that carrier themselves.
