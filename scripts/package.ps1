<#
.SYNOPSIS
    Build the release binaries and stage a complete bundle into dist\<platform>\ on Windows.

.DESCRIPTION
    Native Windows counterpart of `scripts/package.sh`, for hosts where the POSIX `sh` that the
    `just` recipes run under is not available (Git Bash / MSYS).

    The staged directory carries everything the application needs at runtime: `nekotui.exe`,
    `nekotuid.exe`, the windowless daemon the service registration starts (`nekotuid-background.exe`,
    ADR-0162), the elevated TUN helper, and the digest-verified sing-box + Xray + WARP
    in `bin\` (Xray is also the WARP engine for both transports, `ADR-0203`). `xtask` resolves the
    platform directory name, and this script
    asserts the resulting bundle is complete before reporting success.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
switch ($arch) {
    "X64" { $platform = "windows-amd64" }
    default { throw "Unsupported Windows architecture for packaging: $arch" }
}

# `cargo` may not be on the PATH this session inherited (a host where the toolchain was installed
# after the shell started); see `scripts\lib\toolchain.ps1`.
. (Join-Path $PSScriptRoot 'lib\toolchain.ps1')
Assert-NekotuiCargo

Push-Location $root
try {
    cargo build --workspace --release --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    cargo run -p xtask --locked -- package
    if ($LASTEXITCODE -ne 0) { throw "xtask package failed with exit code $LASTEXITCODE" }

    $bundle = Join-Path $root "dist\$platform"
    foreach ($file in @("nekotui.exe", "nekotuid.exe", "nekotuid-background.exe", "nekotui-win-helper.exe", "bin\sing-box.exe", "bin\xray.exe", "bin\sing-box-lx.exe", "bin\mieru.exe")) {
        if (-not (Test-Path (Join-Path $bundle $file))) {
            throw "Staging is incomplete: missing $file in $bundle"
        }
    }

    Write-Host "Release bundle staged in dist\$platform"
    Write-Host "Run it with: powershell -NoProfile -File scripts\run-package.ps1"
} finally {
    Pop-Location
}
