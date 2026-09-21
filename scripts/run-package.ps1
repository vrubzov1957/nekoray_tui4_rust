<#
.SYNOPSIS
    Launch the staged Windows release bundle from dist\<platform>\.

.DESCRIPTION
    Native Windows counterpart of `scripts/run-package.sh`. The packaged build runs against its
    own NEKOTUI_HOME (`target\package-home`) so it never mixes state with `just dev` or with an
    installed release.

    This script deliberately does not select a backend. `nekotui.exe` started without flags
    prefers a compatible running daemon and otherwise owns the runtime in embedded mode, and the
    in-app Engine switch moves between the two while the TUI is running. `NEKOTUI_DAEMON_EXE` is
    cleared rather than set, because the daemon is already a sibling of `nekotui.exe` and a stale
    inherited value would make daemon discovery fail closed.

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

foreach ($file in @("nekotui.exe", "nekotuid.exe", "bin\sing-box.exe", "bin\xray.exe")) {
    if (-not (Test-Path (Join-Path $bundle $file))) {
        throw "Staged bundle is incomplete: missing $file. Re-run: powershell -NoProfile -File scripts\package.ps1"
    }
}

$env:NEKOTUI_HOME = Join-Path $root "target\package-home"
$env:NEKOTUI_SING_BOX = Join-Path $bundle "bin\sing-box.exe"
$env:NEKOTUI_XRAY = Join-Path $bundle "bin\xray.exe"
Remove-Item Env:NEKOTUI_DAEMON_EXE -ErrorAction SilentlyContinue

& (Join-Path $bundle "nekotui.exe") @Arguments
exit $LASTEXITCODE
