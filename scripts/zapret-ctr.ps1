<#
.SYNOPSIS
    Bring up the zapret **container exit** ecosystem on Windows: doctor, repair, build, import,
    pack-install, pack-install-bobr, import-suppliers, dns-setup, status.

.DESCRIPTION
    The Windows half of `scripts/zapret-ctr.sh`, and it exists because the container runtime is not the
    same machine on the two platforms. On macOS the daemon is a Colima or Lima VM that this repository's
    scripts can `ssh` into and inspect; on Windows it is Docker Desktop's own VM, or a `dockerd` inside a
    WSL2 distribution, and neither is reachable the way a Lima VM is. So this file does the same work in
    the platform's own terms rather than pretending one script can drive both.

    The commands are the POSIX script's, one for one: carrier, doctor, repair, build, import,
    pack-install, pack-install-bobr, import-suppliers, dns-setup, status, shell, nekotui (and
    help). The six that touch a **home** are `import`, `pack-install`, `pack-install-bobr`,
    `import-suppliers`, `dns-setup` and `nekotui`: the four catalog commands write the same
    home's rows (Flowseal z1 → Flowseal z2 → bobr → community z1, ADR-0090),
    `dns-setup` writes the resolver's seed config, and `nekotui` runs the product in it. All six read
    `NEKOTUI_CTR_HOME` exactly as the POSIX script does — `package`, `dev`, `ctr` or a directory —
    because a home named in one script and spelled in the other is how a catalog ends up where
    nothing reads it.

    `dns-setup` is the second ecosystem, and the one command here that needs **no L3 carrier**: the
    DNS resolver terminates its own queries and answers from a published loopback port, so the L3
    forwarding requirement that governs every zapret command does not apply to it. It still needs an
    answering container runtime, just not the WSL2 dockerd `carrier` starts. It prepares and activates
    nothing — `just net-ctr-setup` is the recipe that prepares both halves, this script only carries
    out the individual steps.

    Set `NEKOTUI_CTR_BIN` to a prebuilt `nekotui` executable to run the catalog and resolver steps
    without `cargo run`: `NEKOTUI_CTR_BIN=dist/windows-amd64/nekotui.exe` is the packaged binary, so
    preparing a home does not rebuild the workspace. Relative paths are resolved from the repository
    root, like every other path in this script.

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
    One of: carrier, doctor, repair, pull, build, import, pack-install, pack-install-bobr,
    import-suppliers, dns-setup, status, shell, nekotui, help. Defaults to `doctor`. `carrier`
    starts the native WSL2 `dockerd` the zapret commands then talk to.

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
# An already-built product binary for the catalog/DNS steps. `cargo run` is the default because it is
# always the source tree's own binary; this override exists for the packaged flow, where rebuilding the
# workspace just to import the committed corpus is pure waste. Empty means "cargo run".
$ProductBin = if ($env:NEKOTUI_CTR_BIN) { $env:NEKOTUI_CTR_BIN } else { '' }
$Image = if ($env:NEKOTUI_CTR_IMAGE) { $env:NEKOTUI_CTR_IMAGE } else { 'nekotui-zapret-exit:latest' }
# The image the repository publishes to GHCR (`containers.yml`, ADR-0259). There is no owner written
# here: the installer passes `NEKOTUI_CTR_PUBLISHED_IMAGE`; a checkout derives it from `origin`.
$PublishedImage = if ($env:NEKOTUI_CTR_PUBLISHED_IMAGE) { $env:NEKOTUI_CTR_PUBLISHED_IMAGE } else { '' }
$Tools = if ($env:NEKOTUI_CTR_TOOLS) { $env:NEKOTUI_CTR_TOOLS } else { 'target/nekotui-ctr' }
$ProbeImage = if ($env:NEKOTUI_CTR_PROBE_IMAGE) { $env:NEKOTUI_CTR_PROBE_IMAGE } else { 'alpine:3.20' }
$ProbePeer = if ($env:NEKOTUI_CTR_PROBE_PEER) { $env:NEKOTUI_CTR_PROBE_PEER } else { '1.1.1.1:80' }

# The Lua level the build last pinned, held at script scope so `Test-EngineBanner` can compare the
# image's banner against it. It is a build-time value rather than a global constant because it comes
# out of `upstream/zapret2.toml`, and that file changes when the pin does (ADR-0076 decision 4).
$script:Zapret2LuaCompat = ''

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

# The carrier the WSL2 distribution hosts, when there is one. On Windows `docker` on PATH is Docker
# Desktop, and Docker Desktop terminates the container's TCP in userspace and cannot desynchronise, so
# the carrier that works is a `dockerd` inside a running WSL2 distribution — and every runtime command
# then has to be spelled `wsl -d <distro> -u root -- docker …`. Set by `Resolve-Carrier` and read only
# by `Invoke-Runtime`; the product reads the same two facts back out of `NEKOTUI_CTR_WSL_*`, which
# `Invoke-Product` exports.
$script:RuntimeCli = 'docker'
$script:WslDistro = ''
$script:WslDockerHost = ''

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
#
# `NEKOTUI_CTR_BIN` replaces `cargo run -p nekotui` with a prebuilt executable. It is opt-in: the
# default stays the source tree, so a script run after a code change cannot silently use yesterday's
# binary. The packaged recipes set it when they have a release binary and no reason to compile.
function Invoke-Product {
    param(
        [Parameter(Mandatory = $true, Position = 0)][string[]]$Arguments,
        [switch]$Capture
    )
    $product = ''
    if ($ProductBin) {
        $product = $ProductBin
        if (-not [System.IO.Path]::IsPathRooted($product)) { $product = Join-Path $Root $product }
        if (-not (Test-Path $product -PathType Leaf)) { Die "NEKOTUI_CTR_BIN does not name a file: $product" }
    }
    $previousHome = $env:NEKOTUI_HOME
    $previousDistro = $env:NEKOTUI_CTR_WSL_DISTRO
    $previousHost = $env:NEKOTUI_CTR_WSL_DOCKER_HOST
    try {
        if ($PlatformPaths) {
            Remove-Item Env:NEKOTUI_HOME -ErrorAction SilentlyContinue
        } else {
            $env:NEKOTUI_HOME = $HomeDir
        }
        # Tell the product which carrier it must use, in the same terms this script uses. On Windows the
        # product prefers a native WSL2 `dockerd`, and these two variables are that choice made here —
        # so the CLI and the script cannot end up talking to two different daemons, one of which cannot
        # desynchronise. `Invoke-Nekotui` resolves the carrier before it gets here; the other callers
        # (`import`, `paths`) leave the variables unset, because they need no carrier at all.
        if ($script:WslDistro) {
            $env:NEKOTUI_CTR_WSL_DISTRO = $script:WslDistro
            if ($script:WslDockerHost) { $env:NEKOTUI_CTR_WSL_DOCKER_HOST = $script:WslDockerHost }
            else { Remove-Item Env:NEKOTUI_CTR_WSL_DOCKER_HOST -ErrorAction SilentlyContinue }
        } else {
            Remove-Item Env:NEKOTUI_CTR_WSL_DISTRO -ErrorAction SilentlyContinue
            Remove-Item Env:NEKOTUI_CTR_WSL_DOCKER_HOST -ErrorAction SilentlyContinue
        }
        if ($product) {
            if ($Capture) {
                $lines = & $product @Arguments
            } else {
                Invoke-Native { & $product @Arguments }
            }
        } elseif ($Capture) {
            $lines = & cargo run -p nekotui --locked -q -- @Arguments
        } else {
            Invoke-Native { & cargo run -p nekotui --locked -q -- @Arguments }
        }
    } finally {
        if ($null -eq $previousHome) { Remove-Item Env:NEKOTUI_HOME -ErrorAction SilentlyContinue }
        else { $env:NEKOTUI_HOME = $previousHome }
        if ($null -eq $previousDistro) { Remove-Item Env:NEKOTUI_CTR_WSL_DISTRO -ErrorAction SilentlyContinue }
        else { $env:NEKOTUI_CTR_WSL_DISTRO = $previousDistro }
        if ($null -eq $previousHost) { Remove-Item Env:NEKOTUI_CTR_WSL_DOCKER_HOST -ErrorAction SilentlyContinue }
        else { $env:NEKOTUI_CTR_WSL_DOCKER_HOST = $previousHost }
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

# Choose the carrier and record how to talk to it, returning a name for the report.
#
# The order is the whole point on Windows: a **native dockerd inside WSL2** is preferred over `docker`
# on PATH, because the latter is Docker Desktop and Docker Desktop cannot forward at L3. The distro is
# taken from a running distribution that has `dockerd`; its own default socket is used when a daemon
# answers there, otherwise the socket `zapret-ctr-carrier` starts. `NEKOTUI_CTR_RUNTIME` still wins
# when it is set, because a user who named a runtime meant that runtime.
function Resolve-Carrier {
    if ($RuntimeName) {
        if (-not (Get-Command $RuntimeName -ErrorAction SilentlyContinue)) { Die "$RuntimeName is not on PATH" }
        $script:RuntimeCli = $RuntimeName
        $script:WslDistro = ''
        $script:WslDockerHost = ''
        return $RuntimeName
    }
    $distro = Get-WslDaemon
    if ($distro) {
        $script:RuntimeCli = 'docker'
        $script:WslDistro = $distro
        # Prefer the socket `carrier` starts; the distribution's default socket may be Docker Desktop's
        # WSL integration, which `Test-WslDocker` recognises and rejects. When the default is genuinely
        # a native daemon (a distribution without Desktop integration) it is used instead.
        $custom = 'unix:///run/nekotui-docker/docker.sock'
        if (Test-WslDocker -Distro $distro -Socket $custom) {
            $script:WslDockerHost = $custom
        } elseif (Test-WslDocker -Distro $distro -Socket '') {
            $script:WslDockerHost = ''
        } else {
            # Nothing native is running yet; `carrier` will start the socket of our own.
            $script:WslDockerHost = $custom
        }
        return "docker (inside WSL2 $distro)"
    }
    foreach ($candidate in @('docker', 'podman')) {
        if (Get-Command $candidate -ErrorAction SilentlyContinue) {
            $script:RuntimeCli = $candidate
            $script:WslDistro = ''
            $script:WslDockerHost = ''
            return $candidate
        }
    }
    Die @"
no container runtime found. On Windows the candidate is a dockerd **inside a WSL2 distribution**, not
Docker Desktop: Docker Desktop terminates the container's TCP in userspace, so an exit started under it
cannot desynchronise anything. See 'docs/architecture/zapret-container-carrier-verdict.md' §3.
"@
}

# Choose a runtime for the **resolver**, which does not need the L3 carrier.
#
# The difference from `Resolve-Carrier` is the fallback: a native WSL2 daemon is still preferred when
# it is already answering (so `net-ctr-setup` and a later `dns start` use the same daemon as zapret),
# but a distribution whose `dockerd` is not running must not make `dns-ctr-setup` fail. In that case
# the product is left on the default `docker`/`podman` CLI — Docker Desktop is sufficient for a
# resolver, which terminates its own queries on a published loopback port. `Resolve-Carrier` would
# instead select the not-yet-started custom socket, which only `carrier` can bring up.
function Resolve-DnsCarrier {
    if ($RuntimeName) {
        if (-not (Get-Command $RuntimeName -ErrorAction SilentlyContinue)) { Die "$RuntimeName is not on PATH" }
        $script:RuntimeCli = $RuntimeName
        $script:WslDistro = ''
        $script:WslDockerHost = ''
        return $RuntimeName
    }
    $distro = Get-WslDaemon
    if ($distro) {
        $custom = 'unix:///run/nekotui-docker/docker.sock'
        if (Test-WslDocker -Distro $distro -Socket $custom) {
            $script:RuntimeCli = 'docker'
            $script:WslDistro = $distro
            $script:WslDockerHost = $custom
            return "docker (inside WSL2 $distro)"
        }
        if (Test-WslDocker -Distro $distro -Socket '') {
            $script:RuntimeCli = 'docker'
            $script:WslDistro = $distro
            $script:WslDockerHost = ''
            return "docker (inside WSL2 $distro)"
        }
        # No native daemon is running. Do not force a socket that `carrier` was never asked to start;
        # fall through to the host's default CLI, which is Docker Desktop on Windows.
    }
    foreach ($candidate in @('docker', 'podman')) {
        if (Get-Command $candidate -ErrorAction SilentlyContinue) {
            $script:RuntimeCli = $candidate
            $script:WslDistro = ''
            $script:WslDockerHost = ''
            return $candidate
        }
    }
    Die 'no container runtime found: install docker or podman'
}

# Does a `dockerd` inside `Distro` answer at `Host` (`''` = the distribution's default socket)?
function Test-WslDocker {
    # The parameter is `$Socket` and not `$Host`: `$Host` is a read-only PowerShell automatic variable,
    # and naming a parameter after it fails at binding time with a VariableNotWritable error.
    #
    # Answering is not enough. Docker Desktop's WSL integration replaces the distribution's default
    # `/var/run/docker.sock` with its own, so `docker info` there succeeds and reports `Docker Desktop
    # (containerized)` — the carrier that cannot desynchronise. The daemon's own `OperatingSystem` is
    # what separates the two: Docker Desktop names itself on every platform, a native `dockerd` names the
    # distribution (`Ubuntu 22.04.2 LTS`). So this returns true only for the native daemon, and the socket
    # `zapret-ctr-carrier` starts is the one to use when the default is Docker Desktop's.
    param([string]$Distro, [string]$Socket)
    $arguments = @('-d', $Distro, '-u', 'root', '--', 'docker')
    if ($Socket) { $arguments += @('-H', $Socket) }
    $arguments += @('info', '--format', '{{.OperatingSystem}}')
    $os = (Invoke-Native { & wsl @arguments 2>$null } | Select-Object -First 1)
    if (-not $os) { return $false }
    return ($os -notmatch 'Docker Desktop')
}

# The runtime prefix a command carries: empty for a direct CLI, `wsl -d … -- docker …` for the WSL2
# carrier. `-u root` because the daemon's socket is owned by root inside the distribution while this
# script (and the product) run as the Windows user, and `-H` only when the daemon is at the socket
# `carrier` started rather than the distribution's own.
function Get-RuntimePrefix {
    if (-not $script:WslDistro) { return @() }
    $prefix = @('-d', $script:WslDistro, '-u', 'root', '--', 'docker')
    if ($script:WslDockerHost) { $prefix += @('-H', $script:WslDockerHost) }
    return $prefix
}

# One runtime subcommand, with stdout/stderr left to the caller. The exit code is `$LASTEXITCODE`,
# which a native child sets and a function call does not clear — the same thing `Invoke-Native` relies
# on.
function Invoke-Runtime {
    param([Parameter(Mandatory = $true)][string[]]$Arguments)
    $prefix = Get-RuntimePrefix
    if ($prefix.Count -gt 0) {
        Invoke-Native { & wsl @prefix @Arguments }
    } else {
        Invoke-Native { & $script:RuntimeCli @Arguments }
    }
}

# The same, for the calls that parse stdout and discard stderr.
function Invoke-RuntimeOut {
    param([Parameter(Mandatory = $true)][string[]]$Arguments)
    $prefix = Get-RuntimePrefix
    if ($prefix.Count -gt 0) {
        Invoke-Native { & wsl @prefix @Arguments 2>$null }
    } else {
        Invoke-Native { & $script:RuntimeCli @Arguments 2>$null }
    }
}

# A container's or image's labels, parsed from the JSON `{{json .Config.Labels}}` returns.
#
# The template carries no quotes and no backticks on purpose. Windows PowerShell 5.1 drops a native
# argument's embedded double quotes, and the Go backtick spelling did not survive either: measured,
# `{{index .Config.Labels `key`}}` reached the daemon without its key, and `index` with no key returns
# the whole map — which printed as `map[…],…]` where a digest belonged. `{{json …}}` needs neither, and
# the map is then parsed here.
function Get-ObjectLabels {
    param([string[]]$Arguments)
    $json = (Invoke-RuntimeOut -Arguments ($Arguments + @('--format', '{{json .Config.Labels}}'))) -join ''
    if (-not $json) { return $null }
    try { return ($json | ConvertFrom-Json) } catch { return $null }
}

# A host path as the carrier must see it. A Windows drive path has to become `/mnt/<drive>/…` for a
# Linux `dockerd`: it cannot interpret `C:\…`, and a bind mount it cannot resolve is an *empty*
# directory rather than an error. Unchanged for every other carrier.
function Convert-ToCarrierPath {
    param([string]$Path)
    if (-not $script:WslDistro) { return $Path }
    if ($Path -match '^([A-Za-z]):[\\/](.*)$') {
        $drive = $Matches[1].ToLowerInvariant()
        $rest = $Matches[2] -replace '\\', '/'
        return "/mnt/$drive/$rest"
    }
    return ($Path -replace '\\', '/')
}

function Test-Daemon {
    Invoke-Runtime -Arguments @('info') *> $null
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
    # A WSL2 carrier is by construction not Docker Desktop: the question is only worth asking about the
    # daemon the CLI is actually talking to, and with `-d … -- docker` it is the distribution's own.
    if ($script:WslDistro) { return $false }
    $os = (Invoke-RuntimeOut -Arguments @('info', '--format', '{{.OperatingSystem}}') | Select-Object -First 1)
    return ($os -match 'Docker Desktop')
}

# The daemon's architecture, normalised to a Rust target triple.
#
# From the **daemon**, never from `$env:PROCESSOR_ARCHITECTURE`: the container runs on the carrier's
# kernel, and a Linux container under WSL2 is `linux/x86_64` on a machine whose own engine is a Windows
# binary. Fetching the wrong engine produces an image whose `nfqws` cannot execute.
function Get-CarrierTarget {
    $arch = (Invoke-RuntimeOut -Arguments @('info', '--format', '{{.Architecture}}') | Select-Object -First 1)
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
    $base = Get-BuildBaseImage
    if (-not $base) { return 2 }
    Invoke-Runtime -Arguments @('pull', $base) *> $null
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
    $fallback = ''
    foreach ($distro in $names) {
        # Docker Desktop's own distribution is not a native carrier.
        if ($distro -like 'docker-desktop*') { continue }
        Invoke-Native { & wsl -d $distro -u root -- sh -c 'command -v dockerd >/dev/null 2>&1' 2>$null }
        if ($LASTEXITCODE -ne 0) { continue }
        # Prefer a native daemon that is actually answering, first at the socket `zapret-ctr-carrier`
        # starts and then on the distribution's own; a distribution with `dockerd` but nothing native
        # running is only a fallback, which keeps `doctor` able to name the fix instead of the wrong
        # daemon.
        if (Test-WslDocker -Distro $distro -Socket 'unix:///run/nekotui-docker/docker.sock') { return $distro }
        if (Test-WslDocker -Distro $distro -Socket '') { return $distro }
        if (-not $fallback) { $fallback = $distro }
    }
    return $fallback
}

function Repair-NfQueue {
    param([string]$Distro)
    $code = Invoke-WslScript -Distro $Distro -Script $NfQueueRepairScript
    $health = @(Invoke-WslScript -Distro $Distro -Script $NfQueueHealthScript -Capture) -join "`n"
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
    param([string]$Distro, [string]$Script, [switch]$Capture)
    # Fed on **stdin** rather than `-c`, and copied to a file inside the distribution: a shell reading
    # its program from stdin shares that stream with every heredoc inside it, so a script that carries
    # one of its own is silently truncated. That was measured on the POSIX side and is why the same
    # shape is used here.
    #
    # The script travels as **base64**, and the `sh -c` program is a variable with no double quotes in
    # it, because Windows PowerShell 5.1 drops a native argument's embedded `"`. A command written with
    # quoted patterns — `sh -c 'grep -q "^nfnetlink_queue " /proc/modules'` — reaches the distribution
    # with the quotes gone, `grep` then reads **stdin** instead of the file, and the call blocks for as
    # long as nothing writes to it (measured: a health check that never returned). Base64 plus a
    # quote-free `sh -c` is the fix, and every multi-line script here goes through it.
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($Script)
    $payload = [Convert]::ToBase64String($bytes)
    $program = "echo $payload | base64 -d > /tmp/nekotui-ctr-net.sh && sh /tmp/nekotui-ctr-net.sh"
    if ($Capture) {
        Invoke-Native { & wsl -d $Distro -u root -- sh -c $program 2>$null }
        return
    }
    Invoke-Native { & wsl -d $Distro -u root -- sh -c $program }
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

# Read back whether the two modules are loaded. A script of its own rather than an inline `sh -c` with
# a quoted grep pattern, because Windows PowerShell 5.1 strips the quotes and the grep then waits on
# stdin forever; see `Invoke-WslScript`.
$NfQueueHealthScript = @'
if grep -q "^nfnetlink_queue " /proc/modules; then
    echo nfqueue=ok
else
    echo nfqueue=missing
fi
exit 0
'@

# Start a native `dockerd` inside the WSL2 distribution, on a socket of its own.
#
# This is the carrier the verdict measures as forwarding at L3, and the one thing Docker Desktop cannot
# be: its own daemon terminates the container's TCP in userspace. A socket of our own is used rather
# than `/var/run/docker.sock` so this never collides with a `docker.service` the distribution may also
# run, and `--bip` gives the bridge a subnet no other network on the machine uses. `set -e` is omitted
# on purpose: the checks below are the control flow, and the script decides success by whether the
# daemon answers, not by the last command's status.
$DockerdBootstrapScript = @'
sock=/run/nekotui-docker/docker.sock
mkdir -p /run/nekotui-docker /var/lib/nekotui-docker
if [ -S "$sock" ] && docker -H "unix://$sock" info >/dev/null 2>&1; then
    echo "already running"
    exit 0
fi
if [ -S "$sock" ]; then
    rm -f "$sock"
fi
nohup dockerd \
    --host "unix://$sock" \
    --data-root /var/lib/nekotui-docker \
    --exec-root /run/nekotui-docker/exec \
    --pidfile /run/nekotui-docker/docker.pid \
    --bip 172.31.240.1/24 --iptables=true --ip-forward=true \
    > /var/log/nekotui-dockerd.log 2>&1 < /dev/null &
i=0
while [ "$i" -lt 45 ]; do
    if docker -H "unix://$sock" info >/dev/null 2>&1; then
        echo "started"
        exit 0
    fi
    sleep 1
    i=$((i + 1))
done
echo "the dockerd did not come up; see /var/log/nekotui-dockerd.log" >&2
exit 1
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
# carrier
# ---------------------------------------------------------------------------------------------

# Bring up the carrier the exits need on Windows: a native `dockerd` inside a running WSL2
# distribution, on its own socket. Idempotent — an answering daemon is left alone — and it loads the
# NFQUEUE modules first, because the kernel is shared and the capture rule needs them whatever starts
# the daemon.
function Invoke-Carrier {
    $distro = Get-WslDaemon
    if (-not $distro) {
        Warn 'no running WSL2 distribution with a native dockerd was found'
        Say '         Docker Desktop cannot forward at L3, so it is not a candidate. Install docker.io'
        Say '         inside the distribution (apt-get install docker.io) or start the distribution that'
        Say '         has it, then re-run this command.'
        return 1
    }
    Ok "WSL2 distribution: $distro"
    Repair-NfQueue -Distro $distro | Out-Null
    $sock = 'unix:///run/nekotui-docker/docker.sock'
    if (Test-WslDocker -Distro $distro -Socket $sock) {
        Ok "the native carrier dockerd is already running at $sock"
        return 0
    }
    if (Test-WslDocker -Distro $distro -Socket '') {
        Ok "a native dockerd already answers on $($distro)'s own default socket"
        return 0
    }
    Say "starting a native dockerd inside $distro (kernel NAT, socket $sock)…"
    Invoke-WslScript -Distro $distro -Script $DockerdBootstrapScript | Out-Null
    Say ''
    if (Test-WslDocker -Distro $distro -Socket $sock) {
        Ok "the native carrier is up: $distro at $sock"
        Say "         next: 'zapret-ctr-doctor' must report that the carrier forwards at L3"
        return 0
    }
    Warn 'the native dockerd did not come up'
    Say '         its log is /var/log/nekotui-dockerd.log inside the distribution:'
    Say "         wsl -d $distro -u root -- tail -n 40 /var/log/nekotui-dockerd.log"
    return 1
}

# ---------------------------------------------------------------------------------------------
# doctor
# ---------------------------------------------------------------------------------------------

function Invoke-Doctor {
    Assert-StateDir
    Say 'zapret container exit — what this machine can do'
    Say ''
    $runtime = Resolve-Carrier
    Ok "runtime: $runtime"
    if (-not (Test-Daemon)) {
        Warn "the $runtime daemon is not answering"
        Say ''
        if ($script:WslDistro) {
            Say "advice   start the native carrier: 'zapret-ctr-carrier' brings up a dockerd inside"
            Say "         $($script:WslDistro)$(if ($script:WslDockerHost) { " at $($script:WslDockerHost)" } else { '' }), which is the"
            Say '         only carrier on Windows that forwards at L3.'
        } else {
            Say 'advice   start the container runtime and re-run this command.'
        }
        return 1
    }
    Ok ("daemon: " + (Invoke-RuntimeOut -Arguments @('info', '--format', '{{.ServerVersion}} · {{.OperatingSystem}} · {{.Architecture}}') | Select-Object -First 1))
    $target = Get-CarrierTarget
    Ok "engines: the container is Linux, so it needs $target (not this host's own engine)"
    if ($script:WslDistro) {
        $where = if ($script:WslDockerHost) { $script:WslDockerHost } else { 'the distribution''s default socket' }
        Ok "carrier: a native dockerd inside WSL2 $($script:WslDistro) ($where)"
    } elseif (Test-DockerDesktop $runtime) {
        Warn 'carrier: Docker Desktop terminates the container''s TCP in userspace and cannot desync'
        Say "         on Windows the carrier is a dockerd **inside** WSL2: run 'zapret-ctr-carrier'"
        Say '         to start one, then re-run this command.'
    }

    Say ''
    Say "probing whether the carrier forwards at L3 (holding a connection to $ProbePeer)…"
    $verdict = 0
    $probe = Test-Forwarding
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
    if (Test-Sharing) {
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
        $health = @(Invoke-WslScript -Distro $distro -Script $NetworkProbeScript -Capture) -join "`n"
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
    $registry = Test-Registry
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
    } elseif (Test-Image $Image) {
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
    $peerHost = ($ProbePeer -split ':')[0]
    $peerPort = ($ProbePeer -split ':')[1]
    # On the WSL2 carrier the container's socket lives in the Linux kernel, so no Windows socket to the
    # peer ever appears: `$during` stays at `$before`, and the probe reports that packets reached the
    # wire as packets — which is what the kernel-NAT carrier does. The check is still made, because on
    # a carrier that *does* proxy (Docker Desktop) the Windows socket is exactly what appears.
    $before = @(Get-NetTCPConnection -ErrorAction SilentlyContinue |
        Where-Object { $_.RemoteAddress -eq $peerHost }).Count
    $name = "nekotui-ctr-probe-$PID"
    Invoke-Runtime -Arguments @('rm', '-f', $name) *> $null
    $holder = 'mkfifo /tmp/hold; nc ' + $peerHost + ' ' + $peerPort + ' < /tmp/hold > /dev/null 2>&1 & exec 3> /tmp/hold; sleep 30'
    Invoke-Runtime -Arguments @('run', '-d', '--name', $name, $ProbeImage, 'sh', '-c', $holder) *> $null
    if ($LASTEXITCODE -ne 0) {
        Invoke-Runtime -Arguments @('rm', '-f', $name) *> $null
        return 2
    }
    Start-Sleep -Seconds 4
    # `wc -l` rather than the POSIX script's `grep -c ""`: Windows PowerShell 5.1 drops a native
    # argument's embedded double quotes when it builds the command line, so the container's shell saw
    # `grep -c /proc/net/tcp` and printed a parse error on stderr while stdout stayed empty — which the
    # probe read as "no connection" and reported as `could not tell`. The line count is the same number.
    $held = (Invoke-RuntimeOut -Arguments @('exec', $name, 'sh', '-c', 'wc -l < /proc/net/tcp') | Select-Object -First 1)
    $during = @(Get-NetTCPConnection -ErrorAction SilentlyContinue |
        Where-Object { $_.RemoteAddress -eq $peerHost }).Count
    Invoke-Runtime -Arguments @('rm', '-f', $name) *> $null
    if (-not $held) { return 2 }
    if ([int]$held -le 1) { return 2 }
    if ($during -gt $before) { return 1 }
    return 0
}

function Test-Image {
    param([string]$Name)
    Invoke-Runtime -Arguments @('image', 'inspect', $Name) *> $null
    return ($LASTEXITCODE -eq 0)
}

# Whether the carrier can see the state directory through a bind mount. Fails silently on a path the
# carrier does not share: Docker creates an empty directory rather than refusing the mount.
function Test-Sharing {
    $dir = Get-AbsoluteState
    New-Item -ItemType Directory -Force -Path $dir *> $null
    $marker = Join-Path $dir '.mount-probe'
    Set-Content -Path $marker -Value 'nekotui' -NoNewline
    # The mount source is named as the carrier sees it: a Linux `dockerd` gets `/mnt/c/…`, not `C:\…`,
    # and a path it cannot resolve would make this probe report a false "not shared".
    $source = Convert-ToCarrierPath $dir
    $seen = (Invoke-RuntimeOut -Arguments @('run', '--rm', '-v', "${source}:/probe:ro", $ProbeImage, 'sh', '-c', 'cat /probe/.mount-probe 2>/dev/null'))
    Remove-Item -Force $marker -ErrorAction SilentlyContinue
    return (($seen -join '').Trim() -eq 'nekotui')
}

# ---------------------------------------------------------------------------------------------
# repair
# ---------------------------------------------------------------------------------------------

function Invoke-Repair {
    Assert-StateDir
    $runtime = Resolve-Carrier
    Say "repairing the container daemon's own network"
    Say ''
    if (-not (Test-Daemon)) {
        Warn "the $runtime daemon is not answering, so there is nothing to probe through"
        if ($script:WslDistro) { Say "advice   start it with 'zapret-ctr-carrier', then re-run this" }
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
    if ((Test-Registry) -eq 0) {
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

# One digest standing for a whole directory: the `*.lua` files, in sorted name order.
#
# Sorted because an unsorted enumeration would make the cache key depend on the filesystem's idea of
# directory order, which differs between a Windows host and a macOS one for no reason a user could
# see. The order of the concatenation is fixed on purpose so the `.sh` mirror computes the same value
# and the two stamps stay comparable (ADR-0076 decision 3).
function Get-DirectoryDigest {
    param([string]$Path)
    $files = @(Get-ChildItem $Path -Filter '*.lua' -File | Sort-Object Name)
    $accumulator = [System.Text.StringBuilder]::new()
    foreach ($file in $files) {
        [void]$accumulator.Append($file.Name)
        [void]$accumulator.Append((Get-Digest $file.FullName))
    }
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($accumulator.ToString())
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        return ([System.BitConverter]::ToString($sha.ComputeHash($bytes)) -replace '-', '').ToLower()
    } finally {
        $sha.Dispose()
    }
}

# Run the image's zapret2 engine and require the banner to report the pinned `lua_compat`.
#
# Windows cannot do this any earlier than macOS: `nfqws2` is a Linux binary and the Docker Desktop or
# WSL2 daemon runs it inside the image, so the banner is readable here for exactly the same reason and
# nowhere else (ADR-0076 decision 5). A build whose engine disagrees with its own pin would let every
# `--lua-desync` name the product compiled resolve against a different Lua, silently.
function Test-EngineBanner {
    param([string]$ImageName)
    $banner = (& Invoke-Runtime -Arguments @('run', '--rm', '--entrypoint', '/opt/zapret2/nfqws2', $ImageName, '--version') 2>&1) -join ' '
    if ($banner -notmatch 'lua_compat_ver\s') {
        Warn "the image's zapret2 engine printed no banner"
        Say "         it said: $(if ($banner) { $banner } else { '<nothing>' })"
        return $false
    }
    if ($banner -match "lua_compat_ver $script:Zapret2LuaCompat") {
        Ok "zapret2 engine banner confirms lua_compat $($script:Zapret2LuaCompat)"
        return $true
    }
    Warn 'the image reports a different Lua level than upstream/zapret2.toml pins'
    Say "         image: $banner"
    Say "         pinned: lua_compat=$($script:Zapret2LuaCompat)"
    Say '         every --lua-desync name this product compiled would resolve against a different'
    Say '         Lua, silently. Rebuild after ''just zapret-ctr-setup''.'
    return $false
}

function Get-DefaultPublishedImage {
    try {
        $origin = (& git config --get remote.origin.url 2>$null)
        if ($LASTEXITCODE -ne 0 -or -not $origin) { return $null }
        if ($origin -match 'github\.com[:/](?<repo>[^/]+/[^/]+?)(?:\.git)?$') {
            return "ghcr.io/$($Matches['repo'])/zapret-exit:latest"
        }
    } catch { return $null }
    return $null
}

function Invoke-Pull {
    $runtime = Resolve-Carrier
    if (-not (Test-Daemon)) {
        Die "the $runtime daemon is not answering; start it (on Windows, 'zapret-ctr.ps1 carrier')"
    }
    $reference = if ($Rest.Count -gt 0) { $Rest[0] } else { $PublishedImage }
    if (-not $reference) {
        $reference = Get-DefaultPublishedImage
        if (-not $reference) {
            Die 'the published image reference is unknown; set NEKOTUI_CTR_PUBLISHED_IMAGE or pass an image'
        }
    }
    Say "pulling $reference"
    Invoke-RuntimeOut -Arguments @('image', 'inspect', $reference) *> $null
    if ($LASTEXITCODE -eq 0) {
        Say "using the local image $reference (no registry request)"
    } else {
        Invoke-Runtime -Arguments @('pull', $reference)
        if ($LASTEXITCODE -ne 0) {
            Die "could not pull $reference; check that the container workflow published this tag"
        }
    }
    if ($reference -ne $Image) {
        Invoke-Runtime -Arguments @('tag', $reference, $Image)
        if ($LASTEXITCODE -ne 0) { Die "could not tag $reference as $Image" }
    }
    Ok "tagged $reference -> $Image"
    Say 'the first exit fetches the pinned engines into the product''s cache; later exits reuse them'
}

function Invoke-Build {
    Assert-StateDir
    $runtime = Resolve-Carrier
    if (-not (Test-Daemon)) { Die "the $runtime daemon is not answering; run 'zapret-ctr-doctor'" }

    $target = Get-CarrierTarget
    Say "fetching the Linux engines for $target"
    $previousTools = $env:NEKOTUI_TOOLS_DIR
    $env:NEKOTUI_TOOLS_DIR = $Tools
    try {
        & cargo run -p xtask --locked -q -- zapret-engine --target $target
        if ($LASTEXITCODE -ne 0) { Die 'the zapret engine could not be fetched' }
        # Family 2 is fetched alongside family 1 rather than on demand: `nfqws2` and its `lua/` are one
        # unit (ADR-0076), and the image is shared by every exit on the machine, so a user who only
        # runs z1 today and a z2 strategy tomorrow must get the same image either way.
        & cargo run -p xtask --locked -q -- zapret-engine --family 2 --target $target
        if ($LASTEXITCODE -ne 0) { Die 'the zapret2 engine could not be fetched' }
        & cargo run -p xtask --locked -q -- sing-box --target $target
        if ($LASTEXITCODE -ne 0) { Die 'the sing-box engine could not be fetched' }
    } finally {
        if ($null -eq $previousTools) { Remove-Item Env:NEKOTUI_TOOLS_DIR -ErrorAction SilentlyContinue }
        else { $env:NEKOTUI_TOOLS_DIR = $previousTools }
    }
    foreach ($binary in @('nfqws', 'nfqws2', 'sing-box')) {
        if (-not (Test-Path "$Tools/bin/$binary")) { Die "$Tools/bin/$binary was not fetched" }
    }
    if (-not (Test-Path "$Tools/zapret2/lua")) { Die "$Tools/zapret2/lua was not fetched" }
    # Asserted rather than globbed: an empty or partial directory would stage a context the Dockerfile
    # accepts and the engine cannot use, because the compiler's `--lua-init` paths would then name
    # files that are not there.
    $luaModules = @(Get-ChildItem "$Tools/zapret2/lua" -Filter '*.lua' -File)
    if ($luaModules.Count -ne 6) { Die "$Tools/zapret2/lua holds $($luaModules.Count) modules, expected 6" }

    $nfqwsDigest = Get-Digest "$Tools/bin/nfqws"
    $nfqws2Digest = Get-Digest "$Tools/bin/nfqws2"
    $singBoxDigest = Get-Digest "$Tools/bin/sing-box"
    $luaDigest = Get-DirectoryDigest "$Tools/zapret2/lua"
    $luaCompat = (& cargo run -p xtask --locked -q -- zapret-lua-index --compat-only | Select-Object -Last 1).ToString().Trim()
    if ($LASTEXITCODE -ne 0 -or -not $luaCompat) { Die 'the pinned lua_compat could not be read' }
    $stamp = "$target $nfqwsDigest $nfqws2Digest $singBoxDigest $luaDigest"

    $stampPath = Join-Path $State 'image.stamp'
    if ((Test-Path $stampPath) -and ((Get-Content $stampPath -Raw).Trim() -eq $stamp) -and
        (Test-Image $Image)) {
        Ok "using the cached image $Image (same $target engines)"
        return 0
    }

    # The one network request this build makes, made before the context is staged, so a machine that
    # cannot fetch a manifest finds out in a second rather than after a 64 MB transfer.
    #
    # Repaired rather than only reported, because the faults this catches are not the user's doing and
    # have no visible cause. A machine that needs no repair pays one manifest check.
    Say "checking the daemon's own route to the registry"
    if ((Test-Registry) -ne 0) {
        Warn "the daemon could not fetch $(Get-BuildBaseImage) — attempting a repair"
        $repaired = Invoke-Repair
        Say ''
        if ((Test-Registry) -ne 0) {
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
    New-Item -ItemType Directory -Force -Path "$Context/bin", "$Context/zapret2" *> $null
    Copy-Item packaging/zapret-ctr/Dockerfile, packaging/zapret-ctr/entrypoint.sh -Destination $Context
    Copy-Item "$Tools/bin/nfqws", "$Tools/bin/sing-box" -Destination "$Context/bin"
    # The zapret2 engine and its Lua travel together, and land at the paths
    # `neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR` names in every compiled argv.
    Copy-Item "$Tools/bin/nfqws2" -Destination "$Context/zapret2/nfqws2"
    New-Item -ItemType Directory -Force -Path "$Context/zapret2/lua" *> $null
    Copy-Item "$Tools/zapret2/lua/*.lua" -Destination "$Context/zapret2/lua"

    $arch = ($target -split '-')[0]
    Say "building $Image for linux/$arch"
    # The context is named as the carrier sees it: a `dockerd` inside WSL2 cannot read `$Context` as a
    # Windows path, so the same directory is passed as `/mnt/<drive>/…`.
    Invoke-Runtime -Arguments @(
        'build',
        '--platform', "linux/$arch",
        '--label', "nekotui.zapret.nfqws=$nfqwsDigest",
        '--label', "nekotui.zapret.nfqws2=$nfqws2Digest",
        '--label', "nekotui.zapret.zapret2-lua=$luaDigest",
        '--label', "nekotui.zapret.lua_compat=$luaCompat",
        '--label', "nekotui.zapret.sing-box=$singBoxDigest",
        '--label', "nekotui.zapret.target=$target",
        '-t', $Image,
        (Convert-ToCarrierPath $Context)
    )
    if ($LASTEXITCODE -ne 0) { Die 'the image could not be built' }

    New-Item -ItemType Directory -Force -Path $State *> $null
    Set-Content -Path $stampPath -Value $stamp
    $script:Zapret2LuaCompat = $luaCompat
    if (-not (Test-EngineBanner -ImageName $Image)) { Die 'the image could not confirm the zapret2 engine banner' }
    Ok "built $Image (nfqws $($nfqwsDigest.Substring(0,16))…, nfqws2 $($nfqws2Digest.Substring(0,16))…, sing-box $($singBoxDigest.Substring(0,16))…)"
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

# Install the **zapret2 pack** into the home `NEKOTUI_CTR_HOME` names — the same `cmd_pack_install` the
# POSIX script runs, and the z2 half of "the strategies are in the group".
#
# `import` converts the z1 `.bat` corpus and this installs the vendored pack the binary carries
# (`include_bytes!`, §20.2), because the two tiers have separate sources of truth. Both write rows into
# the same `zapret` group and neither touches the other's rows: the pack reconciles by
# `provenance.slug` and only ever writes rows whose provenance is `Pack` (§22.8).
#
# It is a step of the pipeline rather than a manual extra so that a prepared home holds both engines.
# No network and no `--file`: the pack is inside the binary, so this works on a machine that has never
# seen the upstream corpus. Idempotent — a second run reports `0 added, 0 replaced`.
function Invoke-PackInstall {
    Write-Home
    Say "database $(Get-ProductPath db)"
    Say ''
    Invoke-Product -Arguments @('zapret', 'pack', 'install')
}

# Install the one-strategy **bobr** pack into the home `NEKOTUI_CTR_HOME` names — the same
# `cmd_pack_install_bobr` the POSIX script runs, and the step between the Flowseal z2 pack and the
# community profiles (ADR-0090).
#
# Unlike `pack-install` this pack is a file, not `include_bytes!`, so its absence is a real missing
# input and is reported rather than skipped. The packaging scripts put it in the subsystem bundle at
# `packaging/zapret-pack/bobr/`, and this script's `$Root` is the bundle root, so the default relative
# path resolves there exactly as it does in a checkout.
function Invoke-PackInstallBobr {
    $pack = if ($env:NEKOTUI_BOBR_Z2_PACK) { $env:NEKOTUI_BOBR_Z2_PACK } else { 'packaging/zapret-pack/bobr/bobr-v1.jsonl.deflate' }
    if (-not [System.IO.Path]::IsPathRooted($pack)) { $pack = Join-Path $Root $pack }
    if (-not (Test-Path $pack -PathType Leaf)) { Die "bobr pack is missing: $pack (run just bobr-pack-build)" }
    Write-Home
    Say "database $(Get-ProductPath db)"
    Say ''
    Invoke-Product -Arguments @('zapret', 'pack', 'install', '--file', $pack)
}

# Convert the salvaged community z1 profiles into the home `NEKOTUI_CTR_HOME` names — the same
# `cmd_import_suppliers` the POSIX script runs, and the third catalog step.
#
# It must run *after* `pack-install`, not before: `zapret_insert` orders rows by
# `MAX(sort_order)+10`, so the sequence of calls is the catalog's order, and the order is
# Flowseal z1 -> Flowseal z2 -> bobr -> community z1 (ADR-0090).
#
# Every directory under `fixtures/zapret/profile/` is one supplier; the directory name is passed with
# `--supplier` instead of being inferred from a file name. The old flat installer corpus was removed in
# iteration 72. A rejected source file is reported, not fatal: the batch exit is non-zero when any file
# failed, and the other files still belong in the catalog.
function Invoke-ImportSuppliers {
    $sourceRoot = if ($Rest.Count -gt 0) { $Rest[0] } else { 'fixtures/zapret/profile' }
    $tag = if ($env:NEKOTUI_CTR_PROFILE_TAG) { $env:NEKOTUI_CTR_PROFILE_TAG } else { '21.1.1.7' }
    Write-Home
    Say "database $(Get-ProductPath db)"
    Say "catalog  $(Get-ProductPath zapret-catalog)"
    foreach ($dir in @(Get-ChildItem -Path $sourceRoot -Directory -ErrorAction SilentlyContinue)) {
        Say ''
        Say "the $($dir.Name) corpus (nfqws profiles, tag $tag)"
        Invoke-Product -Arguments @(
            'zapret', 'import', $dir.FullName,
            '--assets', 'fixtures/zapret/assets',
            '--tag', $tag,
            '--supplier', $dir.Name
        )
        if ($LASTEXITCODE -ne 0) { Say "rejected supplier directory $($dir.FullName)" }
    }
    Say ''
    Invoke-Product -Arguments @('zapret', 'list')
}

# A shell inside a running exit, for debugging. Not part of the normal flow: the exit has no agent and
# no protocol, so there is nothing to talk to in there — only a rule, a resolver and a process.
function Invoke-Shell {
    Assert-StateDir
    Resolve-Carrier | Out-Null
    $name = if ($Rest.Count -gt 0) { $Rest[0] } else { '' }
    if (-not $name) {
        # No default port: the port is the product's choice now, so guessing one would send the user
        # into a container that does not exist. The first exit is a better guess than a fixed number.
        $name = (Invoke-RuntimeOut -Arguments @('ps', '--filter', 'label=nekotui.zapret.exit=1', '--format', '{{.Names}}') |
            Where-Object { $_ -and $_.Trim() -ne '' } | Select-Object -First 1)
    }
    if (-not $name) { Die "no running exit to enter; 'nekotui zapret exit up <strategy>' starts one" }
    Invoke-Runtime -Arguments @('exec', '-it', $name, 'sh')
}

# Run the product in the home `NEKOTUI_CTR_HOME` names, with the arguments given verbatim. This exists
# so the home is resolved in exactly one place: `zapret-ctr-exit-*` are this command pointed at a home,
# and a justfile that spelled the home itself would be a second copy of the table that drifts.
function Invoke-Nekotui {
    if ($Rest.Count -eq 0) { Die "'nekotui' needs a command: 'nekotui zapret exit status'" }
    Write-Home
    # Resolve the carrier first so `Invoke-Product` can export the same choice to the product: an exit
    # the user starts must land on the daemon the doctor measured, not on `docker` from PATH.
    Resolve-Carrier | Out-Null
    Invoke-Product -Arguments $Rest
}

function Invoke-Status {
    Assert-StateDir
    $runtime = Resolve-Carrier
    if (-not (Test-Daemon)) { Die "the $runtime daemon is not answering" }
    Say "carrier  $runtime $((Invoke-RuntimeOut -Arguments @('info', '--format', '{{.ServerVersion}} · {{.Architecture}}')) | Select-Object -First 1)"
    Invoke-Runtime -Arguments @('image', 'inspect', $Image) *> $null
    if ($LASTEXITCODE -eq 0) {
        Say "image    $Image"
        $labels = Get-ObjectLabels -Arguments @('image', 'inspect', $Image)
        Say "         nfqws $(if ($labels) { $labels.'nekotui.zapret.nfqws' } else { '' })"
        Say "         sing-box $(if ($labels) { $labels.'nekotui.zapret.sing-box' } else { '' })"
    } else {
        Say "image    $Image — not built; run 'zapret-ctr.ps1 build'"
    }
    Say ''
    # The exits the **product** is running, read back through the same label the product filters on.
    # Reporting, not ownership: the script cannot start or stop an exit any more, and the label rather
    # than a name prefix, because a name is something a user can reproduce by hand.
    $names = @(Invoke-RuntimeOut -Arguments @('ps', '-a', '--filter', 'label=nekotui.zapret.exit=1', '--format', '{{.Names}}') |
        Where-Object { $_ -and $_.Trim() -ne '' })
    if ($names.Count -eq 0) {
        Say "exits    none — start one with 'nekotui zapret exit up <strategy>'"
        Say ''
        Say 'on the host, the exit owns no rule:  nft list table inet nekotui-zapret  →  not found'
        return
    }
    Say 'exits    (started by the product; the script only reports them)'
    foreach ($name in $names) {
        $labels = Get-ObjectLabels -Arguments @('inspect', $name)
        $strategy = if ($labels) { $labels.'nekotui.zapret.strategy' } else { '' }
        $line = (Invoke-RuntimeOut -Arguments @('ps', '-a', '--filter', "name=^$name$", '--format', '{{.Status}} · {{.Ports}}')) -join ' '
        Say "  $name  [$strategy]  $line"
        # The rule lives in the container's own netns, which is the whole point: asking the host for it
        # would be asking the wrong machine, and the answer would always be "none".
        Invoke-Runtime -Arguments @('exec', $name, 'nft', 'list', 'table', 'inet', 'nekotui-zapret') *> $null
        if ($LASTEXITCODE -eq 0) {
            Say '           capture rule: installed (inside the container''s netns)'
        } else {
            $running = @(Invoke-RuntimeOut -Arguments @('ps', '--filter', "name=^$name$", '--filter', 'status=running', '--format', '{{.Names}}') |
                Where-Object { $_ -and $_.Trim() -ne '' })
            if ($running.Count -gt 0) {
                Say '           capture rule: NOT installed — the exit is not steering anything'
            }
        }
        Invoke-Runtime -Arguments @('exec', $name, 'sh', '-c', 'grep -q . /proc/net/tcp') *> $null
        if ($LASTEXITCODE -eq 0) { Say '           nfqws: running' }
    }
    Say ''
    Say 'on the host, the exit owns no rule:  nft list table inet nekotui-zapret  →  not found'
}

# ---------------------------------------------------------------------------------------------
# dns-setup — the second ecosystem, and the one command here that needs no carrier
# ---------------------------------------------------------------------------------------------

# Prepare the DNS resolver's ecosystem: the AdGuard Home image the resolver runs in
# (`dns-subsystem-decision-v1.md` §D1, §D7). The POSIX script's `cmd_dns_setup` is the same command,
# and the reasoning is written out there; what is Windows-specific is at the end of this comment.
#
# It starts **nothing** — not the container, and not the machine's resolver change. That is the `DNS`
# control in the TUI (shift+Z), and it is the user's decision rather than an installer's. Same contract
# as the zapret half, for the same reason: a preparation step that also activated would make "which
# resolver is running" a question answered by a shell script.
#
# No `Assert-StateDir`, deliberately. The commands that need a state directory stage a build context in
# it and write a receipt; this one stages nothing — the image belongs to the daemon and the seed config
# belongs to the home — so the `package` home, the one the recipes pass, is exactly right here.
#
# Best-effort after the runtime resolves: a runtime that is present but not running is the ordinary
# state of a fresh install, and it must not turn "prepare both" into a failure. The zapret engine the
# other half installed is unaffected and the resolver is a bonus, so a failed preparation is a
# `Warn` and this command returns success, with the retry spelled out.
#
# Windows-specific, and the reason `Resolve-DnsCarrier` is called even though the resolver needs no
# L3 forwarding: on this platform there can be **two** daemons — Docker Desktop on PATH and a native
# `dockerd` inside a WSL2 distribution — and the image should be pulled into the one the product will
# later use. The helper prefers an **already answering** native daemon and falls back to the default
# CLI when it is not running, instead of forcing a socket that only `carrier` can start.
#
# The exit code, which is the one thing here that is not the POSIX script's shape: the dispatcher reads
# `$LASTEXITCODE`, and the product's own failure code is still sitting in it after the warn path — so
# the success of the *command* is stated explicitly at the end. `$global:` rather than a bare name
# because an assignment inside a function would otherwise create a local that the dispatcher never
# sees, and the command would report the product's failure as its own.
function Invoke-DnsSetup {
    # The resolver needs an answering runtime, not the L3 carrier. Prefer the already-running native
    # daemon (so both halves use one daemon), but fall back to the default CLI instead of a WSL socket
    # that only `carrier` can start — `dns-ctr-setup` alone must not require `carrier`.
    Resolve-DnsCarrier | Out-Null
    Write-Home
    Say ''
    Say "Preparing the DNS resolver's ecosystem: the pinned image is fetched by digest and the seed"
    Say 'config is written. Nothing is started, and the machine''s resolver is not touched.'
    Say ''
    # Not `-Capture`: this command writes to stderr when it fails, and a captured native stderr is an
    # ErrorRecord that `$ErrorActionPreference = 'Stop'` turns into a throw — the hazard `Invoke-Native`
    # exists to avoid. Letting the output through keeps the failure a report instead of an exception.
    Invoke-Product -Arguments @('dns', 'setup')
    if ($LASTEXITCODE -eq 0) {
        Ok "the resolver's ecosystem is ready and not running"
    } else {
        Warn "the resolver's ecosystem was not prepared"
        Say '         This is a bonus subsystem and the zapret engine is unaffected, so this is not a'
        Say '         failed setup. The usual cause is a container runtime that is installed but not'
        Say "         running; 'zapret-ctr.ps1 doctor' explains the rest."
        Say "         Retry with: `$env:NEKOTUI_CTR_HOME='$HomeName'; scripts/zapret-ctr.ps1 dns-setup"
    }
    $global:LASTEXITCODE = 0
}

# ---------------------------------------------------------------------------------------------
# dispatch
# ---------------------------------------------------------------------------------------------

$exit = 0
switch ($Command.ToLowerInvariant()) {
    'carrier' { $exit = Invoke-Carrier }
    'doctor' { $exit = Invoke-Doctor }
    'repair' { $exit = Invoke-Repair }
    'pull' { Invoke-Pull; $exit = 0 }
    'build' { $exit = Invoke-Build }
    'import' { Invoke-Import; $exit = $LASTEXITCODE }
    # The z2 half of the catalog: the vendored pack the binary carries, composed by the recipes with
    # `import` so that a prepared home holds both engines' strategies rather than only the z1 corpus.
    'pack-install' { Invoke-PackInstall; $exit = $LASTEXITCODE }
    'pack-install-bobr' { Invoke-PackInstallBobr; $exit = $LASTEXITCODE }
    # The salvaged community z1 profiles. Runs *after* the two
    # Flowseal layers because the order of these calls is the catalog's order (ADR-0090).
    'import-suppliers' { Invoke-ImportSuppliers; $exit = $LASTEXITCODE }
    # The second ecosystem, prepared and not activated — the same contract as the zapret half, and the
    # other half of `just net-ctr-setup`. `$LASTEXITCODE` rather than a return value because the
    # function lets the product's output through, exactly as `import` and `nekotui` do.
    'dns-setup' { Invoke-DnsSetup; $exit = $LASTEXITCODE }
    'status' { Invoke-Status }
    'shell' { Invoke-Shell; $exit = $LASTEXITCODE }
    'nekotui' { Invoke-Nekotui; $exit = $LASTEXITCODE }
    'help' { Get-Help $MyInvocation.MyCommand.Path -Detailed }
    { $_ -in @('export', 'up', 'down') } {
        Die "'$Command' is not this script's business any more: the product owns the exits. Run 'nekotui zapret exit up <strategy>' (or 'exit down --all')"
    }
    default { Die "unknown command '$Command' (try: carrier, doctor, repair, pull, build, import, pack-install, import-suppliers, pack-install-bobr, dns-setup, status, shell, nekotui)" }
}
exit $exit
