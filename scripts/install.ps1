param(
    [string]$Repository = "vrubzov1957/nekoray_tui4_rust",
    [string]$Version = "latest",
    [switch]$Force,
    [switch]$Uninstall,
    [switch]$PurgeConfig,
    [switch]$Subsystems,
    [switch]$Check,
    [switch]$Rollback,
    [string]$RollbackTo = "",
    [switch]$List,
    [switch]$Yes
)
$ErrorActionPreference = "Stop"
# Windows PowerShell 5.1 defaults to older TLS on some builds; both the API lookup and the asset
# downloads are HTTPS and GitHub requires TLS 1.2+.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch { }

# Install NekoTUI on Windows. The documented one-liner is:
#
#   irm https://raw.githubusercontent.com/OWNER/THIS_REPO/main/scripts/install.ps1 | iex
#
# The script lives in the repository, not in the release; the release carries only the platform
# archives, the subsystem bundle and `checksums.txt`.
# The download repository is named **once**, in the parameter default above. This is the PowerShell
# twin of the single line in install.sh; when the project moves, edit these two lines. -Repository
# and NEKOTUI_REPOSITORY override the default without editing the file.
if (-not $PSBoundParameters -or -not $PSBoundParameters.ContainsKey("Repository")) {
    if ($env:NEKOTUI_REPOSITORY) { $Repository = $env:NEKOTUI_REPOSITORY }
}
if (-not $Repository) {
    throw "The download repository is empty; set the default in install.ps1 or pass -Repository owner/name"
}
if ($Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or $Repository.Contains("..")) {
    throw "Invalid GitHub repository '$Repository'; pass -Repository owner/name"
}

$installRoot = if ($env:NEKOTUI_INSTALL_ROOT) { $env:NEKOTUI_INSTALL_ROOT } else { Join-Path $env:LOCALAPPDATA "NekoTUI\App" }
$binDir = if ($env:NEKOTUI_BIN_DIR) { $env:NEKOTUI_BIN_DIR } else { Join-Path $env:LOCALAPPDATA "NekoTUI\bin" }
$dataDir = Join-Path $env:LOCALAPPDATA "NekoTUI"
$backupDir = Join-Path $dataDir "installer-backups"
$pathMarker = Join-Path $dataDir "installer-path-added"
$currentFile = Join-Path $installRoot "current"
$previousFile = Join-Path $installRoot "previous"
$currentVersion = if (Test-Path $currentFile) { (Get-Content $currentFile -Raw).Trim() } else { "" }
$previousVersion = if (Test-Path $previousFile) { (Get-Content $previousFile -Raw).Trim() } else { "" }

function Say([string]$Text) { Write-Host $Text }
function Warn([string]$Text) { Write-Host "warning: $Text" -ForegroundColor Yellow }
function Die([string]$Text) { throw $Text }

# Run a native command whose **failure is an answer**, not an error.
#
# Windows PowerShell 5.1 writes a native program's stderr as an error record, and
# `$ErrorActionPreference = "Stop"` turns the first one into a terminating error. `schtasks /Query`
# prints "The system cannot find the file specified" when the task does not exist — which is exactly
# the clean-machine case — and that killed `-Check` before it printed a line. `zapret-ctr.ps1` solves
# the same problem with the same helper; the exit code is still the caller's to read.
function Invoke-NativeQuiet([scriptblock]$Body) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $Body } finally { $ErrorActionPreference = $previous }
}

function Add-BinDirToUserPath {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    $parts = @($current -split ';' | Where-Object { $_ })
    $already = $false
    foreach ($part in $parts) {
        if ($part.TrimEnd('\') -ieq $binDir.TrimEnd('\')) { $already = $true }
    }
    if (-not $already) {
        foreach ($part in ($env:Path -split ';')) {
            if ($part -and ($part.TrimEnd('\') -ieq $binDir.TrimEnd('\'))) { $already = $true }
        }
    }
    if (-not $already) {
        try {
            $new = (@($parts) + $binDir) -join ';'
            [Environment]::SetEnvironmentVariable("Path", $new, "User")
            New-Item -ItemType Directory -Force $dataDir | Out-Null
            Set-Content -Path $pathMarker -Value $binDir -Encoding ASCII
            Say "Added $binDir to the user PATH."
            Say "Restart the terminal (or open a new PowerShell window) so 'nekotui' is found."
        } catch {
            Warn "Could not update the user PATH; add $binDir to Path manually."
        }
    }
    if (($env:Path -split ';') -notcontains $binDir) { $env:Path = "$binDir;$env:Path" }
}

function Remove-BinDirFromUserPath {
    if (-not (Test-Path $pathMarker)) { return }
    $added = (Get-Content $pathMarker -Raw).Trim()
    Remove-Item -Force -ErrorAction SilentlyContinue $pathMarker
    if (-not $added) { return }
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $current) { return }
    $kept = @($current -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ine $added.TrimEnd('\')) })
    try {
        [Environment]::SetEnvironmentVariable("Path", ($kept -join ';'), "User")
    } catch {
        Warn "Could not remove $added from the user PATH; edit the Path variable manually."
    }
}

function Confirm-Action([string]$Question) {
    if ($Yes) { return $true }
    $answer = Read-Host "$Question [y/N]"
    return $answer -match '^(y|yes)$'
}

function Get-ContainerRuntime {
    if (Get-Command docker -ErrorAction SilentlyContinue) { return "docker" }
    if (Get-Command podman -ErrorAction SilentlyContinue) { return "podman" }
    return ""
}

# A directory prefix that can be compared with a process path.
#
# `$installRoot` and `$binDir` may be overridden with either separator (`NEKOTUI_INSTALL_ROOT`), while
# `Process.Path` always comes back as `C:\…`. Comparing the strings as written missed every process
# on a forward-slash override, which is how an upgrade left the previous version's daemon running.
function Get-ProcessPrefix([string]$Dir) {
    $full = $Dir
    try { $full = [System.IO.Path]::GetFullPath($Dir) } catch { }
    return $full.TrimEnd('\', '/') + '\'
}

function Test-Daemon([string]$Runtime) {
    if (-not $Runtime) { return $false }
    try {
        & $Runtime info *> $null
        return $LASTEXITCODE -eq 0
    } catch { return $false }
}

function Get-DatabasePath {
    $launcher = Join-Path $binDir "nekotui.cmd"
    if (Test-Path $launcher) {
        try {
            $output = & $launcher paths 2>$null
            foreach ($line in $output) {
                if ($line -match '^db=(.+)$') { return $Matches[1] }
            }
        } catch { }
    }
    return (Join-Path $dataDir "catalog-v1.sqlite3")
}

# The scheduled task is the Windows spelling of the Unix service definition. It is discovered before
# the version switch so an upgrade can refresh it through the stable launcher and restart it only if
# it was already running — the same rule `install.sh` applies to systemd/launchd.
function Get-ServiceState {
    $schtasks = Join-Path $env:SystemRoot "System32\schtasks.exe"
    $installed = $false
    if (Test-Path $schtasks) {
        Invoke-NativeQuiet { & $schtasks /Query /TN "NekoTUI\nekotuid" *> $null }
        $installed = $LASTEXITCODE -eq 0
    }
    $running = $false
    $launcher = Join-Path $binDir "nekotuid.cmd"
    if ($installed -and (Test-Path $launcher)) {
        try {
            $status = ((Invoke-NativeQuiet { & $launcher service status 2>$null }) -join " ").Trim()
            $running = $status -eq "Running"
        } catch { }
    }
    # A release older than iteration 104 reports a registered-but-running task as `InstalledStopped`
    # (the Windows status probe only asked `schtasks` whether the task existed). The daemon's own
    # process is the same fact without the wording, so an upgrade from such a release still stops
    # what was running instead of leaving the previous version's daemon alive.
    if ($installed -and -not $running) {
        $prefix = Get-ProcessPrefix $installRoot
        foreach ($proc in @(Get-Process nekotuid-background -ErrorAction SilentlyContinue)) {
            $path = $null
            try { $path = $proc.Path } catch { continue }
            if ($path -and $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { $running = $true; break }
        }
    }
    return @{ Installed = $installed; Running = $running }
}

$serviceState = Get-ServiceState

function Update-ServiceAfterSwitch {
    if (-not $serviceState.Installed) { return }
    $launcher = Join-Path $binDir "nekotuid.cmd"
    if (-not (Test-Path $launcher)) { return }
    # The installer does not start the daemon: the product installs and starts it. What an upgrade
    # may do is **stop** the old daemon so the new version's files can replace the old ones, and
    # refresh the task definition so the next login starts the active version. `/End` addresses the
    # task by name, so stop before `/Create /F` replaces that task.
    if ($serviceState.Running) {
        Say "Stopping the background service so the new version's files can be installed."
        Invoke-NativeQuiet { & $launcher service stop *> $null }
        Stop-BackgroundDaemonProcesses
    }
    Invoke-NativeQuiet { & $launcher service install *> $null }
    if ($LASTEXITCODE -ne 0) { Warn "Could not refresh the background service definition" }
    if ($serviceState.Running) {
        Say "The background service was stopped for the upgrade; start it again from NekoTUI when needed."
    }
}

# Windows will not let a running executable's directory be removed: the old locked file stays, the new
# tree is then moved *inside* the old directory, and the launchers point at a binary that is no longer
# there. Unix replaces files under a running process and install.sh needs no such step. Stopping the
# service is the graceful half; a TUI started straight from the version directory is the other. The
# service is not started again — the product owns that — so only the files are the installer's job.
function Stop-ProcessesUnder([string]$Dir) {
    $prefix = Get-ProcessPrefix $Dir
    foreach ($proc in @(Get-Process -ErrorAction SilentlyContinue)) {
        if ($proc.Id -eq $PID) { continue }
        $path = $null
        try { $path = $proc.Path } catch { continue }
        if ($path -and $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            Say "Stopping $(Split-Path -Leaf $path) (pid $($proc.Id)) from ${Dir}."
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
    }
    for ($attempt = 0; $attempt -lt 40; $attempt++) {
        $busy = $false
        foreach ($proc in @(Get-Process -ErrorAction SilentlyContinue)) {
            $path = $null
            try { $path = $proc.Path } catch { continue }
            if ($path -and $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { $busy = $true; break }
        }
        if (-not $busy) { return }
        Start-Sleep -Milliseconds 250
    }
}

# Stop only the daemon binaries, never an interactive process the user is working in. `schtasks /End`
# is asynchronous, and a daemon that is still exiting keeps the previous version's executable locked.
function Stop-BackgroundDaemonProcesses {
    $prefix = Get-ProcessPrefix $installRoot
    $found = $false
    foreach ($proc in @(Get-Process nekotuid-background -ErrorAction SilentlyContinue)) {
        $path = $null
        try { $path = $proc.Path } catch { continue }
        if ($path -and $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            $found = $true
        }
    }
    for ($attempt = 0; $found -and $attempt -lt 40; $attempt++) {
        $busy = $false
        foreach ($proc in @(Get-Process nekotuid-background -ErrorAction SilentlyContinue)) {
            $path = $null
            try { $path = $proc.Path } catch { continue }
            if ($path -and $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { $busy = $true; break }
        }
        if (-not $busy) { return }
        Start-Sleep -Milliseconds 250
    }
}

function Stop-VersionProcesses([string]$Dir) {
    $serviceLauncher = Join-Path $binDir "nekotuid.cmd"
    if ($serviceState.Running -and (Test-Path $serviceLauncher)) {
        Say "Stopping the background service so ${Dir} can be replaced."
        Invoke-NativeQuiet { & $serviceLauncher service stop *> $null }
    }
    Stop-ProcessesUnder $Dir
}

function Backup-Database([string]$From) {
    if (-not $From) { return }
    $db = Get-DatabasePath
    if (-not (Test-Path $db)) { return }
    New-Item -ItemType Directory -Force $backupDir | Out-Null
    $stamp = (Get-Date).ToUniversalTime().ToString("yyyyMMddTHHmmssZ")
    $destination = Join-Path $backupDir "catalog-v1-$From-$stamp.sqlite3"
    $sqlite = Get-Command sqlite3 -ErrorAction SilentlyContinue
    if ($sqlite) {
        Invoke-NativeQuiet { & $sqlite.Source $db ".backup '$destination'" }
        if ($LASTEXITCODE -ne 0) { Copy-Item $db $destination -Force }
    } else {
        Copy-Item $db $destination -Force
        Warn "The database was copied while NekoTUI may be running; close it for a guaranteed-consistent backup."
    }
    Say "Database backup: $destination"
    $old = Get-ChildItem $backupDir -Filter "catalog-v1-*.sqlite3" | Sort-Object LastWriteTime -Descending | Select-Object -Skip 3
    foreach ($file in $old) { Remove-Item $file.FullName -Force -ErrorAction SilentlyContinue }
}

function Resolve-LatestVersion {
    try {
        $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repository/releases/latest" `
            -Headers @{ "User-Agent" = "NekoTUI-installer" }
    } catch {
        Die "Could not discover the latest release for $Repository; pass -Version vX.Y.Z"
    }
    $tag = [string]$release.tag_name
    if ($tag -notmatch '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$') {
        Die "The latest release of $Repository returned an invalid tag: $tag"
    }
    return $tag
}

function Resolve-ReleaseVersion([string]$VersionValue) {
    if ($VersionValue -eq "" -or $VersionValue -eq "latest") {
        if ($env:NEKOTUI_RELEASE_VERSION) { $tag = $env:NEKOTUI_RELEASE_VERSION }
        else { $tag = Resolve-LatestVersion }
    } elseif ($VersionValue.StartsWith("v")) {
        $tag = $VersionValue
    } else {
        $tag = "v$VersionValue"
    }
    if ($tag -notmatch '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$') {
        Die "Invalid release version: $VersionValue"
    }
    return $tag
}

function Switch-Version([string]$Target) {
    if (-not $Target) { Die "No version to switch to" }
    $targetDir = Join-Path (Join-Path $installRoot "versions") $Target
    if (-not (Test-Path (Join-Path $targetDir "nekotui.exe"))) { Die "Version $Target is not installed at $targetDir" }
    if ($currentVersion -eq $Target) { Say "NekoTUI is already on $Target"; return }
    if ($currentVersion) { Set-Content -Path $previousFile -Value $currentVersion -Encoding ASCII }
    Set-Content -Path $currentFile -Value $Target -Encoding ASCII
    Say "Active version: $(if ($currentVersion) { $currentVersion } else { 'none' }) -> $Target"
    Update-ServiceAfterSwitch
}

if ($Check) {
    Say "NekoTUI installer check"
    Say "  platform        windows"
    Say "  install root    $installRoot"
    Say "  launchers       $binDir"
    Say "  data            $dataDir"
    Say "  repository      $Repository"
    Say "  active version  $(if ($currentVersion) { $currentVersion } else { 'none' })"
    Say "  previous        $(if ($previousVersion) { $previousVersion } else { 'none' })"
    Say ""
    Say "Subsystem preflight"
    $wsl = Get-Command wsl.exe -ErrorAction SilentlyContinue
    if ($wsl) { Say "  WSL2            present ($($wsl.Source))" } else { Say "  WSL2            missing - -Subsystems tries 'wsl --install'" }
    $runtime = Get-ContainerRuntime
    if ($runtime) { Say "  Container CLI   ok ($runtime)" } else { Say "  Container CLI   missing - -Subsystems installs docker.io inside WSL2" }
    if ($runtime) {
        if (Test-Daemon $runtime) { Say "  Daemon          ok ($runtime)" } else { Say "  Daemon          not answering ($runtime)" }
    }
    Say "  Runtime         native dockerd inside WSL2 only; Docker Desktop cannot forward at L3"
    exit 0
}

if ($List) {
    Say "Application root: $installRoot"
    $versions = Join-Path $installRoot "versions"
    if (-not (Test-Path $versions)) { Say "no versions installed"; exit 0 }
    foreach ($dir in Get-ChildItem $versions -Directory) {
        $marker = ""
        if ($dir.Name -eq $currentVersion) { $marker += " (current)" }
        if ($dir.Name -eq $previousVersion) { $marker += " (previous)" }
        Say "  $($dir.Name)$marker"
    }
    exit 0
}

# `-RollbackTo` implies the rollback, exactly as `--rollback-to` sets `rollback=1` in install.sh.
# Without this the switch fell through to the install path, which found the current version equal to
# `latest` and reported "already up to date" — a switch that silently did nothing.
if ($Rollback -or $RollbackTo) {
    $target = $RollbackTo
    if (-not $target) { $target = $previousVersion }
    if ($target -and -not $target.StartsWith("v")) { $target = "v$target" }
    if (-not $target) { Die "No previous version is recorded; use -RollbackTo vX.Y.Z" }
    Say "Rolling back keeps the database in place. A newer release may have migrated it."
    Switch-Version $target
    exit 0
}

if ($Uninstall) {
    if ($serviceState.Installed) {
        $launcher = Join-Path $binDir "nekotuid.cmd"
        if (Test-Path $launcher) {
            & $launcher service uninstall *> $null
            if ($LASTEXITCODE -ne 0) { Warn "Could not unregister the existing background service; remove the NekoTUI scheduled task by hand" }
        }
    }
    # A daemon started from a version directory that the task no longer names (a leftover from an
    # earlier upgrade, or a TUI started straight from the tree) would keep its executable locked and
    # survive the removal below. The registration is already gone; what remains is the processes.
    if (Test-Path $installRoot) { Stop-ProcessesUnder $installRoot }
    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $binDir "nekotui.cmd"), (Join-Path $binDir "nekotuid.cmd")
    Remove-BinDirFromUserPath
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $installRoot
    if (Test-Path $installRoot) { Warn "Some files under $installRoot could not be removed; close NekoTUI and re-run -Uninstall." }
    if ($PurgeConfig) {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $dataDir
        # The config lives in Roaming while the database/state live in Local; `-PurgeConfig` means
        # both, or a "removed" installation comes back with its settings on the next launch.
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $env:APPDATA "NekoTUI")
        Say "Removed NekoTUI application files and user configuration."
    } else {
        Say "Removed NekoTUI application files; user configuration and installer backups were kept."
        Say "Backups: $backupDir"
    }
    exit 0
}

# --- Subsystems -------------------------------------------------------------------------------
#
# Windows has no Colima. The only carrier that forwards at L3 is a native `dockerd` inside WSL2
# (Docker Desktop terminates the TCP in userspace), so this half checks WSL2, installs docker.io in
# the running distribution when it is missing, and then hands the start-up to scripts/zapret-ctr.ps1.

function Test-WslReady {
    $wsl = Get-Command wsl.exe -ErrorAction SilentlyContinue
    if (-not $wsl) { return $false }
    Invoke-NativeQuiet { & wsl.exe --status *> $null }
    return $LASTEXITCODE -eq 0
}

function Get-WslDistro {
    # `wsl.exe -l -q` writes UTF-16LE even when redirected, so half the bytes are NULs; stripping
    # them is what turns the output back into text for the only consumer that reads it as text.
    $raw = (Invoke-NativeQuiet { & wsl.exe -l --running -q 2>$null }) -join "`n"
    $names = ($raw -replace "`0", '') -split "`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^[A-Za-z0-9._-]+$' -and $_ -notlike 'docker-desktop*' }
    foreach ($name in $names) {
        Invoke-NativeQuiet { & wsl.exe -d $name -u root -- sh -c 'command -v dockerd >/dev/null 2>&1' *> $null }
        if ($LASTEXITCODE -eq 0) { return $name }
    }
    return ($names | Select-Object -First 1)
}

function Ensure-WindowsRuntime([string]$Carrier) {
    if (-not $Carrier) { $Carrier = Join-Path $PSScriptRoot "zapret-ctr.ps1" }
    if (-not (Test-Path $Carrier)) { Die "subsystem bundle is incomplete: $Carrier is missing" }
    if (-not (Test-WslReady)) {
        if (-not (Confirm-Action "WSL2 is required. Run 'wsl --install' now? Windows may require a restart.")) {
            Die "WSL2 is required. Run 'wsl --install', restart Windows, then re-run -Subsystems"
        }
        & wsl.exe --install -d Ubuntu
        Die "WSL2 was installed. Restart Windows, then re-run: install.ps1 -Subsystems"
    }
    $distro = Get-WslDistro
    if (-not $distro) {
        if (-not (Confirm-Action "No WSL2 distribution was found. Install Ubuntu now?")) {
            Die "Install a WSL2 distribution (wsl --install -d Ubuntu), then re-run -Subsystems"
        }
        & wsl.exe --install -d Ubuntu
        Die "Ubuntu is being installed. Complete its first-run setup, then re-run: install.ps1 -Subsystems"
    }
    Say "WSL2 distribution: $distro"
    Invoke-NativeQuiet { & wsl.exe -d $distro -u root -- sh -c 'command -v dockerd >/dev/null 2>&1' *> $null }
    if ($LASTEXITCODE -ne 0) {
        Say "Installing docker.io inside $distro (this needs the distribution's apt and network)."
        & wsl.exe -d $distro -u root -- sh -c 'apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y docker.io'
        if ($LASTEXITCODE -ne 0) {
            Die "docker.io could not be installed inside $distro. Run 'wsl -d $distro -u root -- apt-get install docker.io' and re-run."
        }
    }
    & $Carrier carrier
    if ($LASTEXITCODE -ne 0) {
        Die "the WSL2 dockerd could not be started. Docker Desktop is not a substitute; read the output above."
    }
}

# The `tar.exe` Windows ships for this archive, not whichever one PATH finds first.
#
# Git for Windows puts GNU tar on PATH ahead of `C:\Windows\System32`, and GNU tar reads a
# `C:\…` member path as `host:file` and fails with "Cannot connect to C: resolve failed". The system
# bsdtar is the one that extracts the bundle the release actually contains.
function Get-TarExe {
    $system = Join-Path $env:SystemRoot "System32\tar.exe"
    if (Test-Path $system) { return $system }
    $found = Get-Command tar.exe -ErrorAction SilentlyContinue
    if ($found) { return $found.Source }
    Die "tar.exe is required to extract the subsystem bundle (Windows 10 1803+)"
}

function Install-Subsystems([string]$ReleaseVersion, [string]$BaseUrl, [string]$Temp) {
    $asset = "nekotui-subsystems.tar.gz"
    $bundleRoot = Join-Path $installRoot "subsystems"
    $destination = Join-Path $bundleRoot $ReleaseVersion
    $script = Join-Path $destination "scripts\zapret-ctr.ps1"
    if (-not (Test-Path $script)) {
        # An up-to-date install enters here without the application download, so the checksum file is
        # not in $Temp yet; fetch it for this asset rather than assuming the install path left it.
        $checksums = Join-Path $Temp "checksums.txt"
        if (-not (Test-Path $checksums)) { Invoke-WebRequest "$BaseUrl/checksums.txt" -OutFile $checksums }
        Invoke-WebRequest "$BaseUrl/$asset" -OutFile (Join-Path $Temp $asset)
        $expectedLine = Get-Content $checksums | Where-Object { $_ -match "^[0-9a-fA-F]{64}\s+$([regex]::Escape($asset))$" } | Select-Object -First 1
        if (-not $expectedLine) { Die "checksums.txt does not contain $asset" }
        $expected = ($expectedLine -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash (Join-Path $Temp $asset) -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) { Die "Checksum mismatch for $asset" }
        $staged = Join-Path $bundleRoot (".$ReleaseVersion.tmp." + $PID)
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $staged
        New-Item -ItemType Directory -Force $staged | Out-Null
        $tar = Get-TarExe
        Invoke-NativeQuiet { & $tar -xzf (Join-Path $Temp $asset) -C $staged }
        if ($LASTEXITCODE -ne 0) { Die "Could not extract $asset (tar.exe is required on Windows 10 1803+)" }
        New-Item -ItemType Directory -Force $bundleRoot | Out-Null
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $destination
        Move-Item (Join-Path $staged "nekotui-subsystems") $destination
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $staged
    }
    Ensure-WindowsRuntime $script
    $product = Join-Path (Join-Path (Join-Path $installRoot "versions") $ReleaseVersion) "nekotui.exe"
    $env:NEKOTUI_CTR_BIN = $product
    $env:NEKOTUI_CTR_HOME = "package"
    $imageRef = "ghcr.io/$Repository/zapret-exit:$ReleaseVersion"
    $env:NEKOTUI_CTR_PUBLISHED_IMAGE = $imageRef
    & $script pull $imageRef
    if ($LASTEXITCODE -ne 0) {
        Warn "The exit image for $ReleaseVersion was not published; falling back to latest"
        $env:NEKOTUI_CTR_PUBLISHED_IMAGE = "ghcr.io/$Repository/zapret-exit:latest"
        & $script pull "ghcr.io/$Repository/zapret-exit:latest"
        if ($LASTEXITCODE -ne 0) { Die "No published exit image could be pulled; run the 'Container images' workflow once" }
    }
    Say ""
    Say "Installing the strategy catalog into the application's own home"
    & $script import; if ($LASTEXITCODE -ne 0) { Die "The Flowseal z1 catalogue could not be imported" }
    & $script pack-install; if ($LASTEXITCODE -ne 0) { Die "The zapret2 pack could not be installed" }
    & $script pack-install-bobr; if ($LASTEXITCODE -ne 0) { Die "The bobr pack could not be installed" }
    & $script import-suppliers; if ($LASTEXITCODE -ne 0) { Warn "The community z1 profiles were not imported" }
    Say ""
    Say "Preparing the AdGuard Home image and seed configuration (starts nothing)"
    & $script dns-setup
    if ($LASTEXITCODE -eq 0) { Say "DNS resolver prepared; turn it on with shift+Z in the TUI." }
    else { Warn "The resolver's ecosystem was not prepared; the zapret half is ready and this is a bonus subsystem" }
    Say ""
    # The `package` home has no state directory, so `status` refuses it by design; install.sh runs the
    # same command with `|| true`. Mirror that rather than turning a prepared install into a failure,
    # and name the command that does report the state.
    Invoke-NativeQuiet { & $script status 2>$null }
    if ($LASTEXITCODE -ne 0) {
        Warn "The subsystem status needs a state directory; it is not part of the installed product's own home."
        Say "Review with: `$env:NEKOTUI_CTR_HOME='dev'; & '$script' status"
    }
}

# --- Application ------------------------------------------------------------------------------

$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
switch ($arch) {
    "X64" { $platform = "windows-amd64" }
    default { Die "Unsupported Windows architecture: $arch" }
}
$asset = "nekotui-$platform.zip"
$releaseVersion = Resolve-ReleaseVersion $Version
$releaseRef = "download/$releaseVersion"
if ($env:NEKOTUI_DOWNLOAD_BASE) {
    $baseUrl = $env:NEKOTUI_DOWNLOAD_BASE.TrimEnd('/') + "/" + $releaseRef
} else {
    $baseUrl = "https://github.com/$Repository/releases/$releaseRef"
}

$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("nekotui-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $temp | Out-Null
try {
    if (-not $Force -and $currentVersion -eq $releaseVersion) {
        Say "NekoTUI is already up to date: $releaseVersion"
        if ($Subsystems) { Install-Subsystems $currentVersion $baseUrl $temp }
        exit 0
    }

    Invoke-WebRequest "$baseUrl/checksums.txt" -OutFile (Join-Path $temp "checksums.txt")
    Invoke-WebRequest "$baseUrl/$asset" -OutFile (Join-Path $temp $asset)
    $checksumLine = Get-Content (Join-Path $temp "checksums.txt") | Where-Object { $_ -match "^[0-9a-fA-F]{64}\s+$([regex]::Escape($asset))$" } | Select-Object -First 1
    if (-not $checksumLine) { Die "checksums.txt does not contain $asset" }
    $expected = ($checksumLine -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash (Join-Path $temp $asset) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { Die "Checksum mismatch for $asset" }

    Expand-Archive -Path (Join-Path $temp $asset) -DestinationPath $temp -Force
    $bundle = Join-Path $temp "nekotui-$platform"
    foreach ($file in @("nekotui.exe", "nekotuid.exe", "nekotuid-background.exe", "bin\sing-box.exe", "bin\xray.exe", "bin\sing-box-lx.exe", "bin\mieru.exe", "nekotui-defaults.toml")) {
        if (-not (Test-Path (Join-Path $bundle $file))) { Die "Release archive is incomplete: missing $file" }
    }

    Backup-Database $currentVersion

    New-Item -ItemType Directory -Force (Join-Path $installRoot "versions"), $binDir | Out-Null
    $releaseDir = Join-Path (Join-Path $installRoot "versions") $releaseVersion
    $staged = Join-Path (Join-Path $installRoot "versions") (".$releaseVersion.tmp." + $PID)
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $staged
    Copy-Item -Recurse $bundle $staged
    if (Test-Path $releaseDir) { Stop-VersionProcesses $releaseDir }
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $releaseDir
    if (Test-Path $releaseDir) {
        Die "Could not replace ${releaseDir}: a process started from it is still running. Close NekoTUI and re-run."
    }
    Move-Item $staged $releaseDir
    if (-not (Test-Path (Join-Path $releaseDir "nekotui.exe"))) {
        Die "The release did not land at ${releaseDir}; the staged tree is still at ${staged}"
    }

    foreach ($name in @("nekotui", "nekotuid")) {
        $launcher = Join-Path $binDir "$name.cmd"
        $body = @"
@echo off
set /p NEKOTUI_VERSION=<"$currentFile"
set "NEKOTUI_SING_BOX=$installRoot\versions\%NEKOTUI_VERSION%\bin\sing-box.exe"
set "NEKOTUI_XRAY=$installRoot\versions\%NEKOTUI_VERSION%\bin\xray.exe"
set "NEKOTUI_SING_BOX_LX=$installRoot\versions\%NEKOTUI_VERSION%\bin\sing-box-lx.exe"
set "NEKOTUI_MIERU=$installRoot\versions\%NEKOTUI_VERSION%\bin\mieru.exe"
"$installRoot\versions\%NEKOTUI_VERSION%\$name.exe" %*
"@
        Set-Content -Path $launcher -Value $body -Encoding ASCII
    }
    if ($currentVersion -and $currentVersion -ne $releaseVersion) {
        Set-Content -Path $previousFile -Value $currentVersion -Encoding ASCII
        $previousVersion = $currentVersion
    }
    Set-Content -Path $currentFile -Value $releaseVersion -Encoding ASCII
    Say "Installed NekoTUI: $(if ($previousVersion) { $previousVersion } else { 'none' }) -> $releaseVersion"
    Say "Application files: $releaseDir"
    Say "Launchers: $binDir"
    Say "Database: $(Get-DatabasePath)"
    Add-BinDirToUserPath
    Say "Run: nekotui doctor"
    Update-ServiceAfterSwitch

    if ($Subsystems) { Install-Subsystems $releaseVersion $baseUrl $temp }
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $temp
}
