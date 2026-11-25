<#
.SYNOPSIS
    Launch the staged Windows release bundle from dist\<platform>\.

.DESCRIPTION
    Native Windows counterpart of `scripts/run-package.sh`. The packaged build behaves exactly like
    an installed release: its catalog, configuration and logs live in the platform application
    directories (`%APPDATA%\NekoTUI` and `%LOCALAPPDATA%\NekoTUI`), so nothing is written into the
    build tree and the state survives removing `target\`.

    This script deliberately does not select a backend. `nekotui.exe` started without flags
    prefers a compatible running daemon and otherwise owns the runtime in embedded mode, and the
    in-app Engine switch moves between the two while the TUI is running. `NEKOTUI_HOME` is cleared
    rather than set, so an inherited value from a development shell cannot point the packaged run at
    a build-tree home, and `NEKOTUI_DAEMON_EXE` is cleared too, because the daemon is already a
    sibling of `nekotui.exe` and a stale inherited value would make daemon discovery fail closed.

.EXAMPLE
    powershell -NoProfile -File scripts\run-package.ps1
    powershell -NoProfile -File scripts\run-package.ps1 doctor
#>
[CmdletBinding()]
param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Arguments = @()
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
switch ($arch) {
    "X64" { $platform = "windows-amd64" }
    default { throw "Unsupported Windows architecture: $arch" }
}

$bundle = Join-Path $root "dist\$platform"
if (-not (Test-Path $bundle)) {
    throw "No staged release bundle for $platform ($bundle). Run: powershell -NoProfile -File scripts\package.ps1"
}

foreach ($file in @("nekotui.exe", "nekotuid.exe", "nekotuid-background.exe", "nekotui-win-helper.exe", "bin\sing-box.exe", "bin\xray.exe", "bin\sing-box-lx.exe", "bin\mieru.exe")) {
    if (-not (Test-Path (Join-Path $bundle $file))) {
        throw "Staged bundle is incomplete: missing $file. Re-run: powershell -NoProfile -File scripts\package.ps1"
    }
}

# No raw-tier engine check here any more. The bundle never carries a host engine (ADR-0031) and the
# `just zapret-pkg-*` recipes that used to stage one for a local preflight are gone: the raw tier runs
# in a container exit, whose ecosystem is prepared by `just zapret-ctr-setup` and whose lifecycle the
# product owns (`nekotui zapret exit up|down|status`). A packaged run is complete as staged.

Remove-Item Env:NEKOTUI_HOME -ErrorAction SilentlyContinue
$env:NEKOTUI_SING_BOX = Join-Path $bundle "bin\sing-box.exe"
$env:NEKOTUI_XRAY = Join-Path $bundle "bin\xray.exe"
$env:NEKOTUI_SING_BOX_LX = Join-Path $bundle "bin\sing-box-lx.exe"
Remove-Item Env:NEKOTUI_DAEMON_EXE -ErrorAction SilentlyContinue

& (Join-Path $bundle "nekotui.exe") @Arguments
exit $LASTEXITCODE
