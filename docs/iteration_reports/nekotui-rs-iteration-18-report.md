# nekotui-rs — iteration 18 report

**Status: COMPLETE (pending commit)**
**Date:** 2026-10-02
**Project id:** `nekotui-rs`
**Base commit:** `fe23ff7` — `feat(windows,tun): introduce per-session Windows TUN helper with pipe protocol and console-hiding`
**Scope:** make the zapret container exit actually desynchronise on Windows/WSL2, and audit the
`zapret-ctr-*` recipes against what the machine really needs. No store schema change, no migration, no
upstream version change; one script (`scripts/zapret-ctr.ps1`) and one architecture record
(`zapret-container-carrier-verdict.md` §10).

The report this iteration answers was *"на виндоус не получается запустить роутер и десинк — чего-то в
ядре WSL2 не хватает"*, with the kernel-patch pipeline offered as an acceptable remedy. **No kernel
patch is needed.** Two independent causes were found, and neither was "the kernel lacks the feature".

## 1. Inputs and roles

- The user's report and its framing, quoted because the requirement is in the phrasing:

  > мы реализуем также подсистему zapret как виртуальный роутер … на виндоус не получается запустить
  > роутер и десинк пакетов — чего-то в ядре WSL2 не хватает … может есть решения какие позволят
  > пропатчить wsl ядро — процесс-пайплайн патчинга ядра перед запуском запрет-роутера нам приемлем.
- `zapret-router-tun-bypass-instruction.md` (untracked, user-provided) — the TUN-bypass research. Its
  §6 says there is no clean bypass mechanism on Windows; the user accepted that and asked only that the
  **router itself** be runnable.
- `docs/architecture/zapret-container-carrier-verdict.md` §3 — the carrier requirement: packets must
  reach the wire as packets. This iteration is the Windows half of that verdict, measured.
- `scripts/zapret-ctr.ps1`, `scripts/zapret-ctr.sh`, `justfile` (`zapret-ctr-*`) — the ecosystem tier that
  the user asked to be reviewed.

## 2. What was done

### 2.1 The kernel "lacks" the feature only as an *unloaded module* (§2.1)

Measured on this host: Windows 10.0.22621, **WSL 3.0.1.0**, Ubuntu 22.04, kernel
`6.18.40.1-microsoft-standard-WSL2`.

- `CONFIG_MODULES=y`, `CONFIG_NF_TABLES=y`, and the two netfilter pieces as **modules**:
  `CONFIG_NETFILTER_NETLINK_QUEUE=m`, `CONFIG_NFT_QUEUE=m`.
- The modules exist: `/lib/modules/<release>/kernel/net/netfilter/{nfnetlink_queue,nft_queue}.ko`
  (the modules-VHDX new WSL ships).
- They are **not loaded at boot**: `/proc/net/netfilter/` starts with `nf_log` and `nfnetlink_log` only.

The first exit had failed with:

```
/etc/zapret/rule.nft:3:123-127: Error: Could not process rule: No such file or directory
add rule … queue num 200 bypass …
                       ^^^^^
```

`nft` could not resolve the `queue` expression because `nft_queue` was absent, and `nfqws` would have
failed to bind for the same reason (`nfnetlink_queue`). A container shares the WSL2 kernel and sees the
module the moment the host loads it — verified both directions: before `modprobe`,
`docker run alpine ls /proc/net/netfilter/` shows no `nfnetlink_queue`; after it, the same container shows
both the proc entry and the `/proc/modules` line.

**Fix:** `zapret-ctr-repair` loads `nfnetlink_queue` and `nft_queue` in the WSL2 distribution and writes
`/etc/modules-load.d/nekotui-zapret.conf` so a `wsl --shutdown` does not take it back.

### 2.2 Docker Desktop is not a carrier, and the recipes were treating a distribution as the daemon (§2.2)

The verdict's test was run on Windows: while the container held a connection to `1.1.1.1:443`, the host
socket to the same address was owned by **`com.docker.backend` (pid 10080)**. Docker Desktop terminates
the container's TCP in userspace and reopens it from the host, so the desync inside the container never
reaches the wire — measured: YouTube through the exit `rc=35` while `example.com` was green.

Switching the carrier to a **`dockerd` inside WSL2** (kernel-NAT, real L3) on the same bundle, port and
image, `curl` with OpenSSL **inside WSL**:

| | direct | through the exit (ALT9) |
|---|---|---|
| `https://www.youtube.com/` | `000` (DNS poisoned) | **`200`** |
| `https://discord.com/` | — | `200` |
| `https://www.google.com/` | — | `200` |
| `https://example.com/` | — | `200` |

**Ablation:** `nft delete table inet nekotui-zapret` (engine still alive) → YouTube `000` again;
re-adding the rule → `200`. So the `200` is the desync, not just a way out to the network.

### 2.3 `scripts/zapret-ctr.ps1` — corrected to match what was measured

- **NFQUEUE is now a first-class check and repair.** `NetworkProbeScript` reports `nfqueue=ok|missing`;
  `doctor` warns with the concrete failure mode and points at `repair`; `repair` runs
  `NfQueueRepairScript` (loads and persists both modules) and re-verifies. This is what turned the first
  exit from "starts nothing" into "steers queue 200".
- **Docker Desktop is recognised as a daemon, not as the distribution.** `Test-DockerDesktop` reads
  `docker info --format {{.OperatingSystem}}` (`Docker Desktop (containerized)` here, `Docker Desktop` on
  macOS, `Ubuntu 22.04.2 LTS` for a distribution's own `dockerd`). `doctor` previously ran the
  distribution's proxy/resolver probes as if that distribution hosted the active daemon; on a machine
  with both Docker Desktop and `docker.io` in WSL it inspected the wrong daemon. Now that branch is skipped
  with an explicit note, and `repair` skips the network repair that would have edited and restarted a
  daemon that is not running.
- **`Get-WslDaemon` no longer boots the user's other distributions.** It iterated `wsl -l -q` and ran
  `wsl -d <name>`, which **starts** a stopped distribution — on a machine with Rancher and podman-machine
  installed this made `repair` hang. It now reads `wsl -l --running -q`, and a stopped daemon is not a
  carrier anyway.
- **`Get-WslDaemon` no longer mistakes a WSL error for a name.** PowerShell 5.1 decodes a native command's
  UTF-16 stdout through the console code page, so names arrived NUL-separated and a localized
  `WSL_E_DISTRO_NOT_FOUND` message travelled on as a distribution name; every later `wsl -d` was then
  answered about a distribution that does not exist, and the NFQUEUE check silently did nothing. The
  output is now stripped of NULs and filtered to name-shaped strings.
- **An empty probe is reported, not skipped.** `doctor` says "could not inspect the WSL2 kernel inside
  `<distro>`" instead of silently omitting NFQUEUE.
- **No `#` comment may live inside these shell here-strings.** Adding a documenting comment before the
  NFQUEUE check in `$NetworkProbeScript` made the check's line disappear from the probe's output: Windows
  PowerShell 5.1 loses everything after a `#` when it passes a multi-line string as a native argument, so
  the script is truncated at the comment and `sh -c` never reaches the lines below it. Measured by
  extracting the here-string and printing the raw health: the output ended at `dns=ok`; removing the
  comment restored `nfqueue=ok`. The constraint is now stated in a PowerShell comment above the probe.
- **A latent formatting bug fixed while reading the output.** `"… stamp $(Get-Content $stampPath
  -Raw).Trim()…"` printed the literal `.Trim()`; the call is now `$((…).Trim())`.

## 3. What was measured, and where it is recorded

Measured on the machine above; the numbers, the failure messages and the carrier socket belong in
`docs/architecture/zapret-container-carrier-verdict.md`, which is where the carrier requirement lives. §10
of that record is new: the two conditions, the A/B table, the ablation, and the "what to fix in the
product" list.

## 4. Open questions and what is deliberately not done

1. **The product still picks Docker Desktop on Windows.** `neko-runtime`'s `Carrier::detect` runs
   `docker` from `PATH`, which is Docker Desktop; `zapret-ctr-doctor` now warns correctly, but
   `nekotui zapret exit up` would still start an exit on a carrier that cannot desync. Choosing a native
   `dockerd` inside WSL2 (socket or TCP) is the next step and is **not** in this iteration.
2. **No kernel-build pipeline.** It is unnecessary on current WSL (modules ship and load). The fallback
   for an old WSL whose `/lib/modules` is empty is a kernel with `CONFIG_NETFILTER_NETLINK_QUEUE=y` and
   `CONFIG_NFT_QUEUE=y`, pointed at by `.wslconfig`. The repair prints that advice; the pipeline itself is
   not built.
3. **The POSIX script was not changed.** On Linux/macOS the modules are loaded by the distribution's own
   module-loading; the fault is WSL2-specific. If a Linux carrier is ever measured with the same symptom,
   the same check belongs in `zapret-ctr.sh`.
4. **The audit found no install path, by design.** Neither script installs a container runtime; both name
   the candidate and refuse. With §2.2 understood, the Windows advice is now accurate but still manual —
   the commands are in §6 below.

## 5. Verification

- `scripts/zapret-ctr.ps1 help` parses under PowerShell 5.1 (the file's BOM and syntax), and
  `doctor` runs end to end: it reports Docker Desktop by name, reports the L3 probe as userspace, reports
  NFQUEUE loaded in Ubuntu, and returns the correct verdict.
- The strategy catalog was checked on Windows: `%LOCALAPPDATA%\NekoTUI\catalog-v1.sqlite3`,
  `zapret_strategies` = **22 rows** — the packaged home, which is the home both `zapret-ctr-setup` and the
  `zapret-ctr-exit-*` recipes default to.

## 6. How to install and verify (Windows)

```powershell
# 1. One-time: do NOT use Docker Desktop as the carrier. The kernel needs NFQUEUE loaded.
wsl -d Ubuntu -u root -- sh -c 'modprobe nfnetlink_queue nft_queue; echo nfnetlink_queue nft_queue > /etc/modules-load.d/nekotui-zapret.conf'
wsl -d Ubuntu -u root -- ls /proc/net/netfilter/          # expect nfnetlink_queue

# 2. Bring up a dockerd inside WSL2 (its own socket, real kernel NAT) and build/import against it.
wsl -d Ubuntu -u root -- dockerd --host unix:///run/nekotui-docker/docker.sock `
    --data-root /var/lib/nekotui-docker --bip 172.31.240.1/24

# 3. On the host, point NEKOTUI_CTR_RUNTIME at that daemon for the ecosystem commands, then:
just zapret-ctr-doctor      # must say "the carrier forwards at L3"
just zapret-ctr-setup       # doctor + build + import(package) + status
just zapret-ctr-exit-up general-alt9

# 4. Prove it: the exit's SOCKS opens YouTube only while the capture rule is installed.
#    (from inside WSL, where curl is OpenSSL)
```

The verdict is one line: on Windows the exit desynchronises when, and only when, (a) NFQUEUE is loaded in
the WSL2 kernel and (b) the container runs under a `dockerd` inside WSL2 rather than Docker Desktop.
