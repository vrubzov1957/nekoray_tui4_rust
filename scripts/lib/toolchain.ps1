<#
.SYNOPSIS
    Put the Rust toolchain on PATH when the launching shell did not have it.

.DESCRIPTION
    PowerShell counterpart of `scripts\lib\toolchain.sh`. Dot-source it before running any Rust
    tool:

        . (Join-Path $PSScriptRoot 'lib\toolchain.ps1')

    rustup installs into `%CARGO_HOME%\bin` (default `%USERPROFILE%\.cargo\bin`) and registers
    that directory on the **user** PATH, but a session started before the install — or by a
    process that cached the old environment, which is how a task runner or an editor behaves —
    still runs without it. On a host that already resolves `cargo` this changes nothing.
#>

function Get-NekotuiCargoBin {
    $candidates = @()
    if ($env:CARGO_HOME) { $candidates += (Join-Path $env:CARGO_HOME 'bin') }
    if ($env:USERPROFILE) { $candidates += (Join-Path $env:USERPROFILE '.cargo\bin') }
    if ($env:HOME) { $candidates += (Join-Path $env:HOME '.cargo\bin') }

    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) {
            return $candidate
        }
    }
    return $null
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoBin = Get-NekotuiCargoBin
    if ($cargoBin) {
        $env:PATH = "$cargoBin;$env:PATH"
    }
    Remove-Variable cargoBin -ErrorAction SilentlyContinue
}

function Assert-NekotuiCargo {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $hint = if ($env:CARGO_HOME) { Join-Path $env:CARGO_HOME 'bin' } else { "$env:USERPROFILE\.cargo\bin" }
        throw "cargo: not found on PATH. Install it with rustup (https://rustup.rs) and make sure $hint is on PATH."
    }
}
