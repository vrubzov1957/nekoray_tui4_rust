<#
.SYNOPSIS
    Bring up the zapret **container exit** ecosystem on Windows: doctor, repair, build, import, status.

.DESCRIPTION
    The Windows half of `scripts/zapret-ctr.sh`, and it exists because the container runtime is not the
    same machine on the two platforms. On macOS the daemon is a Colima or Lima VM that this repository's
    scripts can `ssh` into and inspect; on Windows it is Docker Desktop's own VM, or a `dockerd` inside a
    WSL2 distribution, and neither is reachable the way a Lima VM is. So this file does the same five
    things in the platform's own terms rather than pretending one script can drive both.

    The commands are the POSIX script's, one for one: doctor, repair, build, import, status, shell,
    nekotui (and help). The last two are the ones that touch a **home**: `import` writes a home's catalog
    and `nekotui` runs the product in it, and both read `NEKOTUI_CTR_HOME` exactly as the POSIX script
    does — `package`, `dev`, `ctr` or a directory — because a home named in one script and spelled in the
    other is how a catalog ends up where nothing reads it.

    What it deliberately shares with the POSIX script: the image name, the state directory, the build
    context layout, the labels the product reads back, and every `NEKOTUI_CTR_*` variable. The two must
    agree about those, because the product reads the same names and a divergence would produce an exit
    `nekotui` cannot see — which reads exactly like "the exit did not start".

    What it does NOT share: the routing requirement. **Docker Desktop fails it in all three of its
    network modes** — measured, and recorded in `docs/architecture/zapret-container-carrier-verdict.md`
    §3 — because it terminates the container's TCP in userspace and reopens it from its own address. On
    Windows the candidate is a `dockerd` running **inside a WSL2 distribution**, which forwards at L3.
    `doctor` measures it rather than assuming it, exactly as the POSIX script does.

.PARAMETER Command
    One of: doctor, repair, build, import, status, shell, nekotui, help. Defaults to `doctor`.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/zapret-ctr.ps1 doctor
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/zapret-ctr.ps1 build
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)][string]$Command = 'doctor',
    [Parameter(Position = 1, ValueFromRemainingArguments = $true)][string[]]$Rest = @()
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $Root

# Several commands here run `cargo run -p nekotui …`, so the toolchain has to be on PATH even when
# this session predates the rustup install; see `scripts\lib\toolchain.ps1`.
. (Join-Path $PSScriptRoot 'lib\toolchain.ps1')

$RuntimeName = if ($env:NEKOTUI_CTR_RUNTIME) { $env:NEKOTUI_CTR_RUNTIME } else { '' }
$Image = if ($env:NEKOTUI_CTR_IMAGE) { $env:NEKOTUI_CTR_IMAGE } else { 'nekotui-zapret-exit:latest' }
$Tools = if ($env:NEKOTUI_CTR_TOOLS) { $env:NEKOTUI_CTR_TOOLS } else { 'target/nekotui-ctr' }
$ProbeImage = if ($env:NEKOTUI_CTR_PROBE_IMAGE) { $env:NEKOTUI_CTR_PROBE_IMAGE } else { 'alpine:3.20' }
$ProbePeer = if ($env:NEKOTUI_CTR_PROBE_PEER) { $env:NEKOTUI_CTR_PROBE_PEER } else { '1.1.1.1:80' }

# Where the catalog goes: `NEKOTUI_CTR_HOME` names a **home**. The table is `scripts/zapret-ctr.sh`'s
# ("Where the catalog goes") and the two must not drift: `package` is not a path but the platform's own
# application directories, which only the product can resolve, so in that home `NEKOTUI_HOME` is left
# unset rather than set to a directory literally called `package` — the variable always inserts a
# `data/` segment (`AppPaths::under`) while the platform layout does not.
$HomeName = if ($env:NEKOTUI_CTR_HOME) { $env:NEKOTUI_CTR_HOME } else { 'ctr' }
$PlatformPaths = $false
if ($HomeName -in @('package', 'platform')) {
    $PlatformPaths = $true
    $HomeDir = ''
} elseif ($HomeName -eq 'dev') {
    $HomeDir = 'target/dev-home'
} elseif ($HomeName -eq 'ctr') {
    $HomeDir = 'target/ctr-home'
} else {
    $HomeDir = $HomeName
}
if ($HomeName -eq 'platform') { $HomeName = 'package' }

# The state directory is the product's `AppPaths::zapret_ctr_dir()` — `<data dir>/zapret-ctr` — and
# under a named sandbox `<home>/data/zapret-ctr`, derived from the home rather than spelled out so the
# two cannot disagree about where the bundles are. The `package` home has no such path this script can
# invent; `Assert-StateDir` refuses the commands that would need one, and `paths` is how a caller that
# needs the real path gets it.
if ($PlatformPaths) {
    $State = if ($env:NEKOTUI_CTR_STATE) { $env:NEKOTUI_CTR_STATE } else { '' }
} else {
    $State = if ($env:NEKOTUI_CTR_STATE) { $env:NEKOTUI_CTR_STATE } else { "$HomeDir/data/zapret-ctr" }
}
$Context = if ($State) { "$State/image" } else { '' }

# ---------------------------------------------------------------------------------------------
# Output
# ---------------------------------------------------------------------------------------------

function Say { param([string]$Message) Write-Host $Message }
function Ok { param([string]$Message) Write-Host ("ok       " + $Message) }
function Warn { param([string]$Message) Write-Host ("warning  " + $Message) }
function Die {
    param([string]$Message)
    Write-Error ("error    " + $Message) -ErrorAction Continue
    exit 1
}

# Run a native command whose stderr is redirected.
#
# Windows PowerShell 5.1 wraps a redirected native stderr in ErrorRecords, and under
# `$ErrorActionPreference = 'Stop'` the first line the child prints — docker's own
# "WARNING: No blkio throttle.read_bps_device support", for one — terminates the script before its
# exit code is ever read. Relaxing the preference for the duration of the call is what makes the
# script judge native commands the way `scripts/zapret-ctr.sh` judges them: by `$LASTEXITCODE`, which
# survives the call. Cmdlets keep 'Stop', which is the whole reason `$ErrorActionPreference` is set at
# all; only a native child's redirected stderr turns a warning into an error.
function Invoke-Native {
    param([Parameter(Mandatory = $true)][scriptblock]$Body)
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $Body } finally { $ErrorActionPreference = $previous }
}

# Refuse a command that needs a state directory while the `package` home is in force — the same line
# `require_state_dir` draws in the POSIX script. `build` stages a context and writes `image.stamp`
# under the state directory, and `doctor`/`status` read that receipt; none of those paths is this
# script's to invent for the platform layout.
function Assert-StateDir {
    if ($PlatformPaths) {
        Die "'$Command' needs a state directory and the '$HomeName' home has none: pass 'dev', 'ctr' or a directory instead, or keep 'package' for 'import' and 'nekotui' — the catalog is the one thing an installed app reads out of its own home"
    }
}

# Say which home is in force, before the work rather than after: the report this answers was a catalog
# written into a home nothing read, and a line naming the home is what turns that into a message.
function Write-Home {
    if ($PlatformPaths) {
        Say "home     package — the platform's own application directories"
    } else {
        Say "home     $HomeName — $HomeDir"
    }
}

# Run a product command against the home `NEKOTUI_CTR_HOME` names.
#
# In the `package` home `NEKOTUI_HOME` is removed rather than set to something empty: an empty value
# is a path, not "no home", and the previous value is restored afterwards because this script is one
# process where the POSIX script forks one per command.
function Invoke-Product {
    param(
        [Parameter(Mandatory = $true, Position = 0)][string[]]$Arguments,
        [switch]$Capture
    )
    $previous = $env:NEKOTUI_HOME
    try {
        if ($PlatformPaths) {
            Remove-Item Env:NEKOTUI_HOME -ErrorAction SilentlyContinue
        } else {
            $env:NEKOTUI_HOME = $HomeDir
        }
        if ($Capture) {
            $lines = & cargo run -p nekotui --locked -q -- @Arguments
        } else {
            Invoke-Native { & cargo run -p nekotui --locked -q -- @Arguments }
        }
    } finally {
        if ($null -eq $previous) { Remove-Item Env:NEKOTUI_HOME -ErrorAction SilentlyContinue }
        else { $env:NEKOTUI_HOME = $previous }
    }
    if ($Capture) { return $lines }
}

# One directory the **product** resolves, asked rather than guessed: `paths` emits `key=value` lines,
# the same shape the POSIX script parses. Called only by `import`, never by `doctor` — this runs the
# product, and `doctor` must not need a compiled workspace to answer whether a machine can run an exit.
function Get-ProductPath {
    param([string]$Key)
    $lines = Invoke-Product -Arguments @('paths') -Capture
    foreach ($line in @($lines)) {
        if ($line -and $line.StartsWith("$Key=")) { return $line.Substring($Key.Length + 1).Trim() }
    }
    return ''
}

# ---------------------------------------------------------------------------------------------
# The carrier
# ---------------------------------------------------------------------------------------------

function Resolve-Runtime {
    if ($RuntimeName) {
        if (-not (Get-Command $RuntimeName -ErrorAction SilentlyContinue)) { Die "$RuntimeName is not on PATH" }
        return $RuntimeName
    }
    foreach ($candidate in @('docker', 'podman')) {
        if (Get-Command $candidate -ErrorAction SilentlyContinue) { return $candidate }
    }
    Die @"
no container runtime found. On Windows the candidate is a dockerd **inside a WSL2 distribution**, not
Docker Desktop: Docker Desktop terminates the container's TCP in userspace, so an exit started under it
cannot desynchronise anything. See 'docs/architecture/zapret-container-carrier-verdict.md' §3.
"@
}

function Test-Daemon {
    param([string]$Runtime)
    Invoke-Native { & $Runtime info *> $null }
    return ($LASTEXITCODE -eq 0)
}

# Which daemon the CLI is actually talking to.
#
# The distinction decides whether the WSL-distribution probe describes the daemon at all. On a machine
# with both Docker Desktop and a WSL2 distribution that has a `dockerd` installed, `Get-WslDaemon` finds
# the distribution while the CLI is on Docker Desktop, and reading the distribution's proxy/resolver —
# or restarting its docker service — would be answering about, and editing, a daemon that is not running.
# Docker Desktop reports `OperatingSystem` beginning with "Docker Desktop" on every platform, measured on
# Windows (`Docker Desktop (containerized)`) and macOS (`Docker Desktop`); a `dockerd` inside a
# distribution reports the distribution (`Ubuntu 22.04.2 LTS`).
function Test-DockerDesktop {
    param([string]$Runtime)
    $os = (Invoke-Native { & $Runtime info --format '{{.OperatingSystem}}' 2>$null } | Select-Object -First 1)
    return ($os -match 'Docker Desktop')
}

# The daemon's architecture, normalised to a Rust target triple.
#
# From the **daemon**, never from `$env:PROCESSOR_ARCHITECTURE`: the container runs on the carrier's
# kernel, and a Linux container under WSL2 is `linux/x86_64` on a machine whose own engine is a Windows
# binary. Fetching the wrong engine produces an image whose `nfqws` cannot execute.
function Get-CarrierTarget {
    param([string]$Runtime)
    $arch = (Invoke-Native { & $Runtime info --format '{{.Architecture}}' 2>$null } | Select-Object -First 1)
    switch -Regex ($arch) {
        '^(aarch64|arm64)$' { return 'aarch64-unknown-linux-gnu' }
        '^(x86_64|amd64)$' { return 'x86_64-unknown-linux-gnu' }
        default { Die "the daemon reports an architecture this script does not know: '$arch'" }
    }
}

# The base image the build needs, taken from the Dockerfile rather than repeated here: it is the one
# registry request the build makes, so it is the whole of the build's dependence on the network.
function Get-BuildBaseImage {
    $dockerfile = Join-Path $Root 'packaging/zapret-ctr/Dockerfile'
    if (-not (Test-Path $dockerfile)) { return '' }
    $from = Select-String -Path $dockerfile -Pattern '^FROM\s+(\S+)' | Select-Object -Last 1
    if (-not $from) { return '' }
    return $from.Matches[0].Groups[1].Value
}

# Can the **daemon** reach the registry?
#
# Asked by making the daemon do it. `docker manifest inspect` would be a client call — it uses this
# machine's network, and on the reported failure the host could reach the registry perfectly well while
# the daemon could not — so the probe is the real request.
function Test-Registry {
    param([string]$Runtime)
    $base = Get-BuildBaseImage
    if (-not $base) { return 2 }
    Invoke-Native { & $Runtime pull $base *> $null }
    if ($LASTEXITCODE -eq 0) { return 0 }
    return 1
}

# ---------------------------------------------------------------------------------------------
# The daemon's own network
# ---------------------------------------------------------------------------------------------
#
# The same two faults the POSIX script repairs, in the shape Windows presents them.
#
# 1. **A proxy the daemon cannot use.** Docker Desktop takes its proxy from its own settings and from
#    `%USERPROFILE%\.docker\config.json`; a `dockerd` inside WSL2 takes it from the distribution's
#    `/etc/environment` and `/etc/docker/daemon.json`, which is exactly the POSIX fault — a value copied
#    in at some point and a proxy port that has since gone away.
# 2. **A resolver that resolves nothing.** The same dangling `systemd-resolved` symlink, in the same
#    distribution.
#
# What this cannot do is edit Docker Desktop's settings for you. That is a GUI-owned file with no
# supported non-interactive editor, and guessing at its schema is how a repair breaks a working install;
# the honest move is to read it, name the value, and say where to change it.

# The WSL2 distribution that owns a `dockerd`, if there is one this script can reach into.
function Get-WslDaemon {
    if (-not (Get-Command wsl -ErrorAction SilentlyContinue)) { return '' }
    # `wsl -l -q` writes UTF-16LE, and Windows PowerShell 5.1 decodes a native command's stdout through
    # the console code page, so the names arrive with NUL bytes between the characters; a localized error
    # line can also arrive as a line of its own. Strip the NULs, then keep only strings that can be a
    # distribution name — otherwise a WSL error message travels on as if it were a name, `wsl -d` is
    # asked about a distribution that does not exist, and every check that used the name silently does
    # nothing (measured: a Cyrillic "WSL_E_DISTRO_NOT_FOUND" reached `wsl -d`).
    # `--running` is load-bearing, not an optimisation: `wsl -d <name>` **starts** a stopped
    # distribution, so listing every distro and probing each one boots the user's other distros
    # (Rancher, podman-machine, …), which takes minutes and changes the machine. A dockerd that is not
    # running is not a carrier anyway, so only the running ones are considered.
    $raw = (Invoke-Native { & wsl -l --running -q 2>$null }) -join "`n"
    $names = ($raw -replace "`0", '') -split "`n" |
        ForEach-Object { $_.Trim() } |
        Where-Object { $_ -match '^[A-Za-z0-9._-]+$' }
    foreach ($distro in $names) {
        Invoke-Native { & wsl -d $distro -u root -- sh -c 'command -v dockerd >/dev/null 2>&1' 2>$null }
        if ($LASTEXITCODE -eq 0) { return $distro }
    }
    return ''
}

function Repair-NfQueue {
    param([string]$Distro)
    $code = Invoke-WslScript -Distro $Distro -Script $NfQueueRepairScript
    $health = (Invoke-Native { & wsl -d $Distro -u root -- sh -c 'grep -q "^nfnetlink_queue " /proc/modules && echo nfqueue=ok || echo nfqueue=missing' 2>$null }) -join ''
    if ((Get-HealthValue $health 'nfqueue') -eq 'ok') {
        Ok 'the WSL2 kernel has NFQUEUE loaded (nfnetlink_queue, nft_queue)'
        return 0
    }
    Warn "NFQUEUE is still not loaded in the WSL2 distribution $Distro"
    Say '         the exit cannot install its capture rule without it: nft fails at `queue` and'
    Say '         nfqws cannot bind the queue, so the desync never runs.'
    Say ''
    Say 'advice   this kernel has no such module (older WSL2 ships none). Build a WSL2 kernel with'
    Say '         CONFIG_NETFILTER_NETLINK_QUEUE=y and CONFIG_NFT_QUEUE=y and point .wslconfig at it.'
    return $code
}

function Invoke-WslScript {
    param([string]$Distro, [string]$Script)
    # Fed on **stdin** rather than `-c`, and copied to a file inside the distribution: a shell reading
    # its program from stdin shares that stream with every heredoc inside it, so a script that carries
    # one of its own is silently truncated. That was measured on the POSIX side and is why the same
    # shape is used here.
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($Script)
    $payload = [Convert]::ToBase64String($bytes)
    & wsl -d $Distro -u root -- sh -c "echo $payload | base64 -d > /tmp/nekotui-ctr-net.sh && sh /tmp/nekotui-ctr-net.sh"
    return $LASTEXITCODE
}

# NOTE: no `#` comment may appear inside these here-strings. Windows PowerShell 5.1 loses everything after
# a `#` when it passes a multi-line string as a native argument, so a comment inside `sh -c <script>`
# truncates the script at that point — measured: a comment before the NFQUEUE check made the check's line
# vanish from the probe's output while the lines above it were still printed. Documentation for these
# scripts belongs in PowerShell comments like this one.
$NetworkProbeScript = @'
proxy=$(grep -hoE '"(https?)-proxy"[[:space:]]*:[[:space:]]*"[^"]*"' /etc/docker/daemon.json 2>/dev/null \
    | head -1 | sed 's/.*"\(http[^"]*\)".*/\1/')
if [ -z "$proxy" ]; then
    proxy=$(grep -hoE 'https?_proxy=[^ ]+' /etc/environment 2>/dev/null | head -1 | cut -d= -f2-)
fi
echo "proxy=$proxy"
if [ -n "$proxy" ]; then
    if command -v curl >/dev/null 2>&1 \
        && curl -sS -o /dev/null --max-time 5 -x "$proxy" http://1.1.1.1/ >/dev/null 2>&1; then
        echo "proxy_reachable=yes"
    else
        echo "proxy_reachable=no"
    fi
fi
if [ -L /etc/resolv.conf ] && [ ! -e /etc/resolv.conf ]; then
    echo "resolv=dangling"
elif [ -e /etc/resolv.conf ]; then
    echo "resolv=ok"
else
    echo "resolv=missing"
fi
if getent hosts registry-1.docker.io >/dev/null 2>&1; then
    echo "dns=ok"
else
    echo "dns=no"
fi
if [ -e /proc/net/netfilter/nfnetlink_queue ]; then
    echo "nfqueue=ok"
else
    echo "nfqueue=missing"
fi
exit 0
'@

$NetworkRepairScript = @'
changed=0
bak=/root/nekotui-ctr-repair-$(date +%Y%m%d-%H%M%S)

proxy=$(grep -hoE '"(https?)-proxy"[[:space:]]*:[[:space:]]*"[^"]*"' /etc/docker/daemon.json 2>/dev/null \
    | head -1 | sed 's/.*"\(http[^"]*\)".*/\1/')
if [ -z "$proxy" ]; then
    proxy=$(grep -hoE 'https?_proxy=[^ ]+' /etc/environment 2>/dev/null | head -1 | cut -d= -f2-)
fi

dead_proxy=0
if [ -n "$proxy" ]; then
    if command -v curl >/dev/null 2>&1 \
        && curl -sS -o /dev/null --max-time 5 -x "$proxy" http://1.1.1.1/ >/dev/null 2>&1; then
        echo "kept     the proxy $proxy, which answers"
    else
        dead_proxy=1
    fi
fi

if [ "$dead_proxy" = 1 ]; then
    mkdir -p "$bak"
    cp /etc/environment "$bak/" 2>/dev/null || true
    cp /etc/docker/daemon.json "$bak/" 2>/dev/null || true
    echo "removed  the proxy $proxy, which does not answer from this machine"
    sed -i '/^#LIMA-START$/,/^#LIMA-END$/d' /etc/environment 2>/dev/null || true
    sed -i -e '/^[Hh][Tt][Tt][Pp][Ss]*_[Pp][Rr][Oo][Xx][Yy]=/d' \
           -e '/^[Nn][Oo]_[Pp][Rr][Oo][Xx][Yy]=/d' /etc/environment 2>/dev/null || true
    if command -v python3 >/dev/null 2>&1; then
        python3 - <<'PY' 2>/dev/null || true
import json
path = "/etc/docker/daemon.json"
try:
    data = json.load(open(path))
except Exception:
    raise SystemExit(0)
if data.pop("proxies", None) is not None:
    with open(path, "w") as fh:
        json.dump(data, fh, indent=2)
        fh.write("\n")
PY
    else
        sed -i '/"proxies"[[:space:]]*:/,/^[[:space:]]*}/d' /etc/docker/daemon.json 2>/dev/null || true
    fi
    changed=1
fi

if [ -L /etc/resolv.conf ] && [ ! -e /etc/resolv.conf ]; then
    mkdir -p "$bak"
    ln -sfn "$(readlink /etc/resolv.conf)" "$bak/resolv.conf.symlink" 2>/dev/null || true
    echo "removed  the dangling /etc/resolv.conf -> $(readlink /etc/resolv.conf 2>/dev/null)"
    rm -f /etc/resolv.conf
    changed=1
fi

if [ ! -e /etc/resolv.conf ]; then
    gateways=$(ip route show default 2>/dev/null | awk '{print $3}' | sort -u | head -2)
    : > /etc/resolv.conf
    for gateway in $gateways; do
        printf 'nameserver %s\n' "$gateway" >> /etc/resolv.conf
    done
    printf 'nameserver 1.1.1.1\n' >> /etc/resolv.conf
    echo "wrote    /etc/resolv.conf with $(tr '\n' ' ' < /etc/resolv.conf)"
    changed=1
fi

if [ "$changed" = 1 ]; then
    if command -v systemctl >/dev/null 2>&1; then
        systemctl reset-failed docker >/dev/null 2>&1 || true
        systemctl restart docker >/dev/null 2>&1 || true
        i=0
        while [ "$i" -lt 30 ]; do
            docker info >/dev/null 2>&1 && break
            sleep 1
            i=$((i + 1))
        done
        if docker info >/dev/null 2>&1; then
            echo "restarted the daemon"
        else
            echo "FAILED   the daemon did not come back: $(systemctl is-active docker 2>&1)"
            exit 1
        fi
    fi
    echo "backup=$bak"
else
    echo "nothing to repair"
fi
exit 0
'@

# Load the two netfilter modules the capture needs, and persist them across `wsl --shutdown`.
#
# `nft_queue` is resolved by the kernel while `nft -f` installs the capture rule's `queue` expression;
# `nfnetlink_queue` is the queue `nfqws` binds. Both are `=m` in Microsoft's `config-wsl`, and neither is
# loaded at boot: measured on WSL 3.0.1.0 / kernel 6.18.40.1, `/proc/net/netfilter/` starts with only
# `nf_log` and `nfnetlink_log`, `nft -f` fails at `queue` with `No such file or directory`, and loading
# the modules turns the same run green. A container shares the WSL2 kernel and sees the module once it is
# loaded on the host, so loading it here is what makes the exit's desync possible at all.
#
# Deliberately does not restart the daemon: the modules belong to the exit, not to dockerd.
$NfQueueRepairScript = @'
needed="nfnetlink_queue nft_queue"
failed=0
for mod in $needed; do
    if grep -q "^$mod " /proc/modules 2>/dev/null; then
        echo "loaded   $mod"
    elif modprobe "$mod" 2>/dev/null; then
        echo "loaded   $mod (modprobe)"
    else
        echo "FAILED   $mod is not in this kernel: install a kernel that has it, or build one"
        failed=1
    fi
done
if [ "$failed" = 0 ]; then
    mkdir -p /etc/modules-load.d
    printf '%s\n' $needed > /etc/modules-load.d/nekotui-zapret.conf
    echo "persisted /etc/modules-load.d/nekotui-zapret.conf"
fi
if [ -e /proc/net/netfilter/nfnetlink_queue ]; then
    echo "nfqueue=ok"
else
    echo "nfqueue=missing"
fi
exit "$failed"
'@

# Docker Desktop's own proxy setting, read and named rather than edited.
function Get-DesktopProxy {
    $candidates = @(
        (Join-Path $env:APPDATA 'Docker/settings-store.json'),
        (Join-Path $env:APPDATA 'Docker/settings.json')
    )
    foreach ($path in $candidates) {
        if (Test-Path $path) {
            $text = Get-Content -Raw $path
            $match = [regex]::Match($text, '"(?:proxyHttpMode|overrideProxyHttp|overrideProxyHttps|proxyHttp|proxyHttps)"\s*:\s*"([^"]*)"')
            if ($match.Success) { return "$($match.Groups[1].Value)  ($path)" }
        }
    }
    return ''
}

# ---------------------------------------------------------------------------------------------
# doctor
# ---------------------------------------------------------------------------------------------

function Invoke-Doctor {
    Assert-StateDir
    Say 'zapret container exit — what this machine can do'
    Say ''
    $runtime = Resolve-Runtime
    Ok "runtime: $runtime"
    if (-not (Test-Daemon $runtime)) {
        Warn "the $runtime daemon is not answering"
        Say ''
        Say 'advice   start the container runtime and re-run this command.'
        return 1
    }
    Ok ("daemon: " + (& $runtime info --format '{{.ServerVersion}} · {{.OperatingSystem}} · {{.Architecture}}' | Select-Object -First 1))
    $target = Get-CarrierTarget $runtime
    Ok "engines: the container is Linux, so it needs $target (not this host's own engine)"

    Say ''
    Say "probing whether the carrier forwards at L3 (holding a connection to $ProbePeer)…"
    $verdict = 0
    $probe = Test-Forwarding $runtime
    switch ($probe) {
        0 { Ok 'the carrier forwards at L3 — packets reach the wire as packets' }
        1 {
            Warn 'the carrier TERMINATES the container''s TCP in userspace and reopens it'
            Say '         a host socket to the peer appeared while the container held one, so DPI sees'
            Say '         the host''s connection and the desync inside the container does not exist.'
            Say ''
            Say 'advice   on Windows the candidate is a dockerd **inside** WSL2, not Docker Desktop.'
            Say '         Docker Desktop cannot be fixed — all three of its network modes terminate.'
            $verdict = 1
        }
        default {
            Warn 'could not tell whether the carrier forwards'
            Say '         the probe container never established a connection, so this says nothing'
            Say "         about the carrier. Override the peer with NEKOTUI_CTR_PROBE_PEER=<host:port>."
            $verdict = 1
        }
    }

    Say ''
    if (Test-Sharing $runtime) {
        Ok "state directory is shared with the carrier: $((Get-AbsoluteState))"
    } else {
        Warn "the carrier cannot see $((Get-AbsoluteState)) through a bind mount"
        Say '         Docker creates an *empty* directory for a host path it does not share, so the'
        Say '         exit would start with no command line and report a missing argv.txt.'
        $verdict = 1
    }

    Say ''
    $distro = Get-WslDaemon
    if ($distro) {
        $health = (Invoke-Native { & wsl -d $distro -u root -- sh -c $NetworkProbeScript 2>$null }) -join "`n"
        if (-not $health) {
            # An empty probe is not "nothing to report": it means the distribution could not be entered,
            # so the kernel state is unknown and the exit's failure mode would be silent.
            Warn "could not inspect the WSL2 kernel inside $distro, so NFQUEUE there is unknown"
            Say ''
            Say "advice   run 'wsl -d $distro -u root -- modprobe nfnetlink_queue nft_queue' by hand, then"
            Say "         check /proc/net/netfilter/nfnetlink_queue and re-run 'zapret-ctr-doctor'."
            $verdict = 1
        }
        $isDesktop = Test-DockerDesktop $runtime
        if ($health -and $isDesktop) {
            # The distribution below is only the one this script can reach; it is NOT the daemon's home.
            # Reading its proxy/resolver would describe a daemon that is not running, so it is skipped.
            Say "note     the active daemon is Docker Desktop, so $distro is not its home"
            Say '         Docker Desktop runs its own dockerd; the distribution is only this script''s'
            Say '         way into the WSL2 kernel. Its proxy and resolver are Desktop settings, not files.'
            Say ''
            Say 'advice   Docker Desktop cannot forward at L3 on Windows either — it terminates the'
            Say '         container''s TCP in userspace, so an exit started under it cannot desync. Use a'
            Say '         dockerd **inside** WSL2 and point the CLI at it; the doctor''s L3 probe confirms it.'
            $verdict = 1
        }
        $proxy = if ($health) { Get-HealthValue $health 'proxy' } else { '' }
        if ($proxy -and -not $isDesktop) {
            if ((Get-HealthValue $health 'proxy_reachable') -eq 'yes') {
                Ok "the daemon's proxy answers: $proxy"
            } else {
                Warn "the daemon is configured to use $proxy, and it does not answer"
                Say "         this is a value copied into the WSL2 distribution $distro, and the proxy"
                Say '         port it names is per-session. Every registry request from the daemon fails'
                Say '         on it, which is what "proxyconnect tcp: … connection refused" means.'
                Say ''
                Say "advice   run 'zapret-ctr-repair', or just 'zapret-ctr-build', which repairs first"
                $verdict = 1
            }
        } elseif ($health -and -not $isDesktop) {
            Ok 'the daemon has no proxy configured'
        }
        if ($health -and (-not $isDesktop) -and ((Get-HealthValue $health 'resolv') -in @('dangling', 'missing'))) {
            Warn "the daemon's distribution has no resolver: /etc/resolv.conf is $(Get-HealthValue $health 'resolv')"
            Say ''
            Say "advice   run 'zapret-ctr-repair', or just 'zapret-ctr-build', which repairs first"
            $verdict = 1
        }
        if (($health) -and ((Get-HealthValue $health 'nfqueue') -eq 'missing')) {
            Warn "the WSL2 kernel has NFQUEUE unloaded, so a zapret exit cannot steer anything there"
            Say '         nft fails at `queue` ("Could not process rule: No such file or directory")'
            Say "         and nfqws cannot bind queue 200, which reads as 'the strategy does nothing'."
            Say ''
            Say "advice   run 'zapret-ctr-repair' — it loads nfnetlink_queue and nft_queue in $distro"
            Say '         and persists them across wsl --shutdown.'
            $verdict = 1
        } elseif (($health) -and ((Get-HealthValue $health 'nfqueue') -eq 'ok')) {
            Ok "the WSL2 kernel has NFQUEUE loaded (in $distro)"
        }
    } else {
        $desktop = Get-DesktopProxy
        if ($desktop) { Say "note     Docker Desktop reports a proxy: $desktop" }
        Say 'note     the daemon is not in a WSL2 distribution this script can reach, so its own'
        Say '         proxy and resolver cannot be inspected here.'
    }

    Say ''
    Say "probing the daemon's own route to the registry (the base image, which the build needs)…"
    $registry = Test-Registry $runtime
    switch ($registry) {
        0 { Ok "the daemon reached the registry — it can fetch $(Get-BuildBaseImage)" }
        2 { Warn 'could not tell whether the daemon can reach the registry' }
        default {
            Warn 'the daemon CANNOT reach the registry'
            Say "         the base image $(Get-BuildBaseImage) could not be fetched, and that fetch is"
            Say '         the whole of the build''s dependence on the network. It is made by the daemon'
            Say '         rather than by this host, so a host that can pull is not evidence.'
            Say ''
            Say "advice   run 'zapret-ctr-repair'. If it reports nothing to repair, the network the"
            Say '         daemon sits on cannot reach docker.io at all.'
            $verdict = 1
        }
    }

    Say ''
    $stampPath = Join-Path $State 'image.stamp'
    if (Test-Path $stampPath) {
        Ok "image: $Image (built; stamp $((Get-Content $stampPath -Raw).Trim()))"
    } elseif (Test-Image $runtime $Image) {
        Warn "image: $Image exists but carries no stamp from this script"
        Say "         run 'zapret-ctr-build' so the image and the pinned binaries agree"
    } else {
        Say "image    $Image — not built yet (run 'zapret-ctr-build')"
    }

    Say ''
    if ($verdict -eq 0) { Say "verdict  this machine can run a zapret exit; next is 'zapret-ctr-build'" }
    else { Say 'verdict  this machine cannot run a zapret exit as configured — see the advice above' }
    return $verdict
}

function Get-HealthValue {
    param([string]$Health, [string]$Key)
    foreach ($line in ($Health -split "`n")) {
        if ($line.StartsWith("$Key=")) { return $line.Substring($Key.Length + 1).Trim() }
    }
    return ''
}

function Get-AbsoluteState {
    if ([System.IO.Path]::IsPathRooted($State)) { return $State }
    return (Join-Path $PWD $State)
}

# Does the carrier forward at L3? 0 forwards, 1 proxies, 2 unknown. The same probe as the POSIX script:
# hold a TCP connection from inside a container and look for a host socket to the same peer.
#
# The baseline is subtracted rather than assumed zero, because a desktop that already talks to the peer
# would otherwise be reported as a broken carrier.
function Test-Forwarding {
    param([string]$Runtime)
    $peerHost = ($ProbePeer -split ':')[0]
    $peerPort = ($ProbePeer -split ':')[1]
    $before = @(Get-NetTCPConnection -ErrorAction SilentlyContinue |
        Where-Object { $_.RemoteAddress -eq $peerHost }).Count
    $name = "nekotui-ctr-probe-$PID"
    Invoke-Native { & $Runtime rm -f $name *> $null }
    $holder = 'mkfifo /tmp/hold; nc ' + $peerHost + ' ' + $peerPort + ' < /tmp/hold > /dev/null 2>&1 & exec 3> /tmp/hold; sleep 30'
    Invoke-Native { & $Runtime run -d --name $name $ProbeImage sh -c $holder *> $null }
    if ($LASTEXITCODE -ne 0) {
        Invoke-Native { & $Runtime rm -f $name *> $null }
        return 2
    }
    Start-Sleep -Seconds 4
    # `wc -l` rather than the POSIX script's `grep -c ""`: Windows PowerShell 5.1 drops a native
    # argument's embedded double quotes when it builds the command line, so the container's shell saw
    # `grep -c /proc/net/tcp` and printed a parse error on stderr while stdout stayed empty — which the
    # probe read as "no connection" and reported as `could not tell`. The line count is the same number.
    $held = (Invoke-Native { & $Runtime exec $name sh -c 'wc -l < /proc/net/tcp' 2>$null } | Select-Object -First 1)
    $during = @(Get-NetTCPConnection -ErrorAction SilentlyContinue |
        Where-Object { $_.RemoteAddress -eq $peerHost }).Count
    Invoke-Native { & $Runtime rm -f $name *> $null }
    if (-not $held) { return 2 }
    if ([int]$held -le 1) { return 2 }
    if ($during -gt $before) { return 1 }
    return 0
}

function Test-Image {
    param([string]$Runtime, [string]$Name)
    Invoke-Native { & $Runtime image inspect $Name *> $null }
    return ($LASTEXITCODE -eq 0)
}

# Whether the carrier can see the state directory through a bind mount. Fails silently on a path the
# carrier does not share: Docker creates an empty directory rather than refusing the mount.
function Test-Sharing {
    param([string]$Runtime)
    $dir = Get-AbsoluteState
    New-Item -ItemType Directory -Force -Path $dir *> $null
    $marker = Join-Path $dir '.mount-probe'
    Set-Content -Path $marker -Value 'nekotui' -NoNewline
    $seen = (Invoke-Native { & $Runtime run --rm -v "${dir}:/probe:ro" $ProbeImage sh -c 'cat /probe/.mount-probe 2>/dev/null' 2>$null })
    Remove-Item -Force $marker -ErrorAction SilentlyContinue
    return (($seen -join '').Trim() -eq 'nekotui')
}

# ---------------------------------------------------------------------------------------------
# repair
# ---------------------------------------------------------------------------------------------

function Invoke-Repair {
    Assert-StateDir
    $runtime = Resolve-Runtime
    Say "repairing the container daemon's own network"
    Say ''
    if (-not (Test-Daemon $runtime)) {
        Warn "the $runtime daemon is not answering, so there is nothing to probe through"
        return 1
    }
    $distro = Get-WslDaemon
    if (-not $distro) {
        $desktop = Get-DesktopProxy
        Warn 'the daemon is not in a WSL2 distribution this script can reach'
        Say '         its proxy and resolver are owned by whatever starts it: Docker Desktop keeps'
        Say '         them in its own settings, and a remote or service daemon on the machine that'
        Say '         runs it. This script will not guess at a file it does not own.'
        if ($desktop) {
            Say ''
            Say "         Docker Desktop reports a proxy: $desktop"
            Say '         Settings → Resources → Proxies is where that value is changed.'
        }
        Say ''
        Say "advice   if the daemon is a dockerd inside WSL2, start it from a shell with no proxy"
        Say '         variables set — the proxy copied in at start is the fault.'
        return 1
    }

    if (Test-DockerDesktop $runtime) {
        # The network repair below edits and restarts the daemon the distribution owns — but on this
        # machine the daemon is Docker Desktop, so those files are not its, and repairing them would
        # change nothing about the carrier. The kernel fix still applies: NFQUEUE is loaded into the
        # WSL2 kernel, which every carrier on the machine shares.
        Warn 'the active daemon is Docker Desktop, which cannot forward at L3 on Windows'
        Say '         its proxy and resolver are Docker Desktop settings, not the distribution''s, so the'
        Say '         network repair is skipped — it would edit a daemon that is not the one running.'
        Say ''
        Repair-NfQueue -Distro $distro | Out-Null
        Say ''
        Say 'advice   point the CLI at a dockerd inside WSL2 and start exits there; run'
        Say "         'zapret-ctr-doctor' on that daemon — its L3 probe is what proves the carrier."
        return 1
    }

    Repair-NfQueue -Distro $distro | Out-Null
    $code = Invoke-WslScript -Distro $distro -Script $NetworkRepairScript
    Say ''
    Say 'verifying with the request the build makes…'
    if ((Test-Registry $runtime) -eq 0) {
        Ok "the daemon reached the registry — run 'zapret-ctr-build'"
        return 0
    }
    if ($code -ne 0) {
        Warn "the repair left the $runtime daemon down"
        return 1
    }
    Warn "the daemon still cannot reach $(Get-BuildBaseImage)"
    Say '         the proxy and the resolver are now correct as far as this script can see, so the'
    Say '         network the daemon sits on cannot reach docker.io at all.'
    return 1
}

# ---------------------------------------------------------------------------------------------
# build
# ---------------------------------------------------------------------------------------------

function Get-Digest {
    param([string]$Path)
    return (Get-FileHash -Algorithm SHA256 -Path $Path).Hash.ToLower()
}

function Invoke-Build {
    Assert-StateDir
    $runtime = Resolve-Runtime
    if (-not (Test-Daemon $runtime)) { Die "the $runtime daemon is not answering; run 'zapret-ctr-doctor'" }

    $target = Get-CarrierTarget $runtime
    Say "fetching the Linux engines for $target"
    $previousTools = $env:NEKOTUI_TOOLS_DIR
    $env:NEKOTUI_TOOLS_DIR = $Tools
    try {
        & cargo run -p xtask --locked -q -- zapret-engine --target $target
        if ($LASTEXITCODE -ne 0) { Die 'the zapret engine could not be fetched' }
        & cargo run -p xtask --locked -q -- sing-box --target $target
        if ($LASTEXITCODE -ne 0) { Die 'the sing-box engine could not be fetched' }
    } finally {
        if ($null -eq $previousTools) { Remove-Item Env:NEKOTUI_TOOLS_DIR -ErrorAction SilentlyContinue }
        else { $env:NEKOTUI_TOOLS_DIR = $previousTools }
    }
    foreach ($binary in @('nfqws', 'sing-box')) {
        if (-not (Test-Path "$Tools/bin/$binary")) { Die "$Tools/bin/$binary was not fetched" }
    }

    $nfqwsDigest = Get-Digest "$Tools/bin/nfqws"
    $singBoxDigest = Get-Digest "$Tools/bin/sing-box"
    $stamp = "$target $nfqwsDigest $singBoxDigest"

    $stampPath = Join-Path $State 'image.stamp'
    if ((Test-Path $stampPath) -and ((Get-Content $stampPath -Raw).Trim() -eq $stamp) -and
        (Test-Image $runtime $Image)) {
        Ok "using the cached image $Image (same $target engines)"
        return 0
    }

    # The one network request this build makes, made before the context is staged, so a machine that
    # cannot fetch a manifest finds out in a second rather than after a 64 MB transfer.
    #
    # Repaired rather than only reported, because the faults this catches are not the user's doing and
    # have no visible cause. A machine that needs no repair pays one manifest check.
    Say "checking the daemon's own route to the registry"
    if ((Test-Registry $runtime) -ne 0) {
        Warn "the daemon could not fetch $(Get-BuildBaseImage) — attempting a repair"
        $repaired = Invoke-Repair
        Say ''
        if ((Test-Registry $runtime) -ne 0) {
            if ($repaired -ne 0) {
                Die @"
the daemon cannot reach the registry and the repair did not fix it, so the image cannot be built. Run
'zapret-ctr-repair' on its own to see what it found, or 'zapret-ctr-doctor' for the full picture
"@
            }
            Die 'the daemon cannot reach the registry, so the image cannot be built'
        }
        Ok 'the daemon reached the registry after the repair'
    } else {
        Ok 'the daemon reached the registry'
    }

    Say "staging the build context in $Context"
    if (Test-Path $Context) { Remove-Item -Recurse -Force $Context }
    New-Item -ItemType Directory -Force -Path "$Context/bin" *> $null
    Copy-Item packaging/zapret-ctr/Dockerfile, packaging/zapret-ctr/entrypoint.sh -Destination $Context
    Copy-Item "$Tools/bin/nfqws", "$Tools/bin/sing-box" -Destination "$Context/bin"

    $arch = ($target -split '-')[0]
    Say "building $Image for linux/$arch"
    & $runtime build `
        --platform "linux/$arch" `
        --label "nekotui.zapret.nfqws=$nfqwsDigest" `
        --label "nekotui.zapret.sing-box=$singBoxDigest" `
        --label "nekotui.zapret.target=$target" `
        -t $Image `
        $Context
    if ($LASTEXITCODE -ne 0) { Die 'the image could not be built' }

    New-Item -ItemType Directory -Force -Path $State *> $null
    Set-Content -Path $stampPath -Value $stamp
    Ok "built $Image (nfqws $($nfqwsDigest.Substring(0,16))…, sing-box $($singBoxDigest.Substring(0,16))…)"
}

# ---------------------------------------------------------------------------------------------
# import / status
# ---------------------------------------------------------------------------------------------

# Convert the strategy corpus into the home `NEKOTUI_CTR_HOME` names — the same `cmd_import` the POSIX
# script runs. Needs no engine and no carrier: importing writes a database and an asset catalog and
# never starts a runtime, which is why this is the one command that works with no daemon at all.
function Invoke-Import {
    $source = if ($Rest.Count -gt 0) { $Rest[0] } else { 'fixtures/zapret/bat' }
    $tag = if ($env:NEKOTUI_CTR_TAG) { $env:NEKOTUI_CTR_TAG } else { '1.10.3' }
    Write-Home
    # Where it actually lands, asked of the product: the database and the asset catalog share this
    # directory, and naming it is the difference between "no strategies in the virtual group" and
    # "the strategies are in the wrong home".
    Say "database $(Get-ProductPath db)"
    Say "catalog  $(Get-ProductPath zapret-catalog)"
    Say ''
    Invoke-Product -Arguments @('zapret', 'import', $source, '--assets', 'fixtures/zapret/assets', '--tag', $tag)
    if ($LASTEXITCODE -ne 0) { Die 'the corpus could not be imported' }
    Say ''
    Invoke-Product -Arguments @('zapret', 'list')
}

# A shell inside a running exit, for debugging. Not part of the normal flow: the exit has no agent and
# no protocol, so there is nothing to talk to in there — only a rule, a resolver and a process.
function Invoke-Shell {
    Assert-StateDir
    $runtime = Resolve-Runtime
    $name = if ($Rest.Count -gt 0) { $Rest[0] } else { '' }
    if (-not $name) {
        # No default port: the port is the product's choice now, so guessing one would send the user
        # into a container that does not exist. The first exit is a better guess than a fixed number.
        $name = (Invoke-Native { & $runtime ps --filter 'label=nekotui.zapret.exit=1' --format '{{.Names}}' 2>$null } |
            Where-Object { $_ -and $_.Trim() -ne '' } | Select-Object -First 1)
    }
    if (-not $name) { Die "no running exit to enter; 'nekotui zapret exit up <strategy>' starts one" }
    Invoke-Native { & $runtime exec -it $name sh }
}

# Run the product in the home `NEKOTUI_CTR_HOME` names, with the arguments given verbatim. This exists
# so the home is resolved in exactly one place: `zapret-ctr-exit-*` are this command pointed at a home,
# and a justfile that spelled the home itself would be a second copy of the table that drifts.
function Invoke-Nekotui {
    if ($Rest.Count -eq 0) { Die "'nekotui' needs a command: 'nekotui zapret exit status'" }
    Write-Home
    Invoke-Product -Arguments $Rest
}

function Invoke-Status {
    Assert-StateDir
    $runtime = Resolve-Runtime
    if (-not (Test-Daemon $runtime)) { Die "the $runtime daemon is not answering" }
    Say "carrier  $runtime $(& $runtime info --format '{{.ServerVersion}} · {{.Architecture}}' | Select-Object -First 1)"
    Invoke-Native { & $runtime image inspect $Image *> $null }
    if ($LASTEXITCODE -eq 0) {
        Say "image    $Image"
        # Go's template strings are written with backticks here, not double quotes: 5.1 passes a native
        # argument's embedded `"` through unescaped and the template then fails to parse (measured —
        # `{{index .Config.Labels "x"}}` reaches the daemon as `{{index .Config.Labels x}}`).
        $nfqwsLabel = & $runtime image inspect $Image --format '{{index .Config.Labels `nekotui.zapret.nfqws`}}'
        $singBoxLabel = & $runtime image inspect $Image --format '{{index .Config.Labels `nekotui.zapret.sing-box`}}'
        Say "         nfqws $nfqwsLabel"
        Say "         sing-box $singBoxLabel"
    } else {
        Say "image    $Image — not built; run 'zapret-ctr.ps1 build'"
    }
    Say ''
    # The exits the **product** is running, read back through the same label the product filters on.
    # Reporting, not ownership: the script cannot start or stop an exit any more, and the label rather
    # than a name prefix, because a name is something a user can reproduce by hand.
    $names = @(Invoke-Native { & $runtime ps -a --filter 'label=nekotui.zapret.exit=1' --format '{{.Names}}' 2>$null } |
        Where-Object { $_ -and $_.Trim() -ne '' })
    if ($names.Count -eq 0) {
        Say "exits    none — start one with 'nekotui zapret exit up <strategy>'"
        Say ''
        Say 'on the host, the exit owns no rule:  nft list table inet nekotui-zapret  →  not found'
        return
    }
    Say 'exits    (started by the product; the script only reports them)'
    foreach ($name in $names) {
        $strategy = & $runtime inspect $name --format '{{index .Config.Labels `nekotui.zapret.strategy`}}'
        $line = (Invoke-Native { & $runtime ps -a --filter "name=^$name$" --format '{{.Status}} · {{.Ports}}' 2>$null }) -join ' '
        Say "  $name  [$strategy]  $line"
        # The rule lives in the container's own netns, which is the whole point: asking the host for it
        # would be asking the wrong machine, and the answer would always be "none".
        Invoke-Native { & $runtime exec $name nft list table inet nekotui-zapret *> $null }
        if ($LASTEXITCODE -eq 0) {
            Say '           capture rule: installed (inside the container''s netns)'
        } else {
            $running = @(Invoke-Native { & $runtime ps --filter "name=^$name$" --filter 'status=running' --format '{{.Names}}' 2>$null } |
                Where-Object { $_ -and $_.Trim() -ne '' })
            if ($running.Count -gt 0) {
                Say '           capture rule: NOT installed — the exit is not steering anything'
            }
        }
        Invoke-Native { & $runtime exec $name sh -c 'grep -q . /proc/net/tcp' *> $null }
        if ($LASTEXITCODE -eq 0) { Say '           nfqws: running' }
    }
    Say ''
    Say 'on the host, the exit owns no rule:  nft list table inet nekotui-zapret  →  not found'
}

# ---------------------------------------------------------------------------------------------
# dispatch
# ---------------------------------------------------------------------------------------------

$exit = 0
switch ($Command.ToLowerInvariant()) {
    'doctor' { $exit = Invoke-Doctor }
    'repair' { $exit = Invoke-Repair }
    'build' { Invoke-Build }
    'import' { Invoke-Import; $exit = $LASTEXITCODE }
    'status' { Invoke-Status }
    'shell' { Invoke-Shell; $exit = $LASTEXITCODE }
    'nekotui' { Invoke-Nekotui; $exit = $LASTEXITCODE }
    'help' { Get-Help $MyInvocation.MyCommand.Path -Detailed }
    { $_ -in @('export', 'up', 'down') } {
        Die "'$Command' is not this script's business any more: the product owns the exits. Run 'nekotui zapret exit up <strategy>' (or 'exit down --all')"
    }
    default { Die "unknown command '$Command' (try: doctor, repair, build, import, status, shell, nekotui)" }
}
exit $exit
