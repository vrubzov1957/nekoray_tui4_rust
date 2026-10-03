param(
    [string]$InstallRoot = $env:NEKOTUI_INSTALL_ROOT,
    [switch]$Force,
    [switch]$Uninstall,
    [switch]$NoDns,
    [switch]$DryRun
)
$ErrorActionPreference = "Stop"

# Install the zapret raw tier for an existing NekoTUI installation.
#
# DEPRECATED (ADR-0044): the raw tier's main path is a **container exit** — its ecosystem is prepared
# by `scripts/zapret-ctr.sh`, and no host engine is on the way to a running strategy any more. This
# script stays published as the ADR-0031 release asset (the one-liner that acquires engine bytes for
# a host install) and is kept in step with `upstream/zapret.toml`; do not build anything new on it.
#
# Why this is a separate script and not part of install.ps1 (ADR-0031): the engine is not ours to
# redistribute. bol-van/zapret ships no licence file at all, so the bytes are downloaded here, from
# the copyright holder's own release, and never carried in one of our archives. Keeping the fetch out
# of install.ps1 makes "a default install acquires no zapret" a property of the code rather than a
# matter of discipline, and it is why the strategy collection is not fetched here either.
#
# Installing the files needs no Administrator: they go into the user's own application directory.
# The `WinDivert64.sys` driver requires Administrator to *load*, which happens when a strategy is
# enabled, not now.
#
# # The second ecosystem, and why this script prepares it too
#
# Since iteration 20 this script also prepares the **DNS resolver** — AdGuard Home in a container
# (ADR-0066, `dns-subsystem-decision-v1.md`). Both halves follow one rule: *prepare the ecosystem and
# activate nothing*. A machine that has run this has an engine it can enable and a resolver image it
# can start, and neither is running.
#
# The name is kept rather than changed to something like `install-ecosystems.ps1`, and that is a
# decision: this file is the ADR-0031 **published release asset**, so its name is part of a
# one-liner that people and scripts already hold. A rename would turn a working instruction into a
# 404, which is a worse cost than a slightly narrow name.
#
# The DNS half is done **by the product**, not here: the script runs the installed
# `<version>\nekotui.exe dns setup`, which fetches the image by digest, creates the directories the
# container mounts and writes the seed config. The alternative — pulling the image here — would put a
# second copy of the digest in this file, and the digest is a decision that lives in
# `upstream/adguardhome.toml` and `neko-runtime::dns::spec`, checked against each other by
# `scripts/verify-static.py`. Two pins agree until one of them moves.
#
# That half is **best effort and never fatal**, for the reason the decision document gives in its
# first paragraph: the resolver is a *bonus* subsystem, and nothing may make another subsystem depend
# on it. A machine with no container runtime can still use the whole product, so a failure here is
# reported with the command that retries it and does not fail the install. `-NoDns` skips it.

$ZapretVersion = "72.13"

if ($InstallRoot) { $installRoot = $InstallRoot } else { $installRoot = Join-Path $env:LOCALAPPDATA "NekoTUI\App" }

$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
if ($arch -ne "X64") {
    # Not an oversight: there is no signed WinDivert driver for ARM64, so a raw-tier engine cannot
    # run there at all. The capability probe reports that as a reason rather than as an error (§12.4).
    throw "No zapret engine is available for Windows $arch; a raw-tier engine needs a signed WinDivert driver, which exists for x64 only"
}

# The pinned engine for this platform, from the same release `upstream/zapret.toml` pins.
#
# The digests are the ones the manifest pins, and `tools/xtask` asserts that agreement in
# `the_install_scripts_pin_exactly_what_the_manifests_pin`, so this table cannot drift from the
# manifest `tools/xtask`'s `zapret-engine` fetch uses.
#
# The member is named by *suffix* rather than by full path because the archive's top-level directory
# carries its version (`zapret-v72.13/`), which changes with every upstream release.
$engineUrl = "https://github.com/bol-van/zapret/releases/download/v$ZapretVersion/zapret-v$ZapretVersion.tar.gz"
$engineSha256 = "25c74e6c5f48963fa244c2955e76694a07c39447245a0457e2efdc74b3317e68"
$members = @(
    @{ Suffix = "binaries/windows-x86_64/winws.exe";       Name = "winws.exe";       Sha256 = "a14bff1df6234ea555d2e0c61b589f0707c0b12d6c9b7eeccda76012154996e8" },
    @{ Suffix = "binaries/windows-x86_64/WinDivert.dll";   Name = "WinDivert.dll";   Sha256 = "c1e060ee19444a259b2162f8af0f3fe8c4428a1c6f694dce20de194ac8d7d9a2" },
    @{ Suffix = "binaries/windows-x86_64/WinDivert64.sys"; Name = "WinDivert64.sys"; Sha256 = "8da085332782708d8767bcace5327a6ec7283c17cfb85e40b03cd2323a90ddc2" },
    @{ Suffix = "binaries/windows-x86_64/cygwin1.dll";     Name = "cygwin1.dll";     Sha256 = "103104a52e5293ce418944725df19e2bf81ad9269b9a120d71d39028e821499b" }
)

$currentFile = Join-Path $installRoot "current"
if (-not (Test-Path $currentFile)) {
    throw "NekoTUI is not installed at $installRoot; install it first, or pass -InstallRoot PATH"
}
$activeVersion = (Get-Content $currentFile -Raw).Trim()
$engineDir = Join-Path (Join-Path (Join-Path $installRoot "versions") $activeVersion) "bin"
if (-not (Test-Path $engineDir)) {
    throw "The active release directory is missing: $engineDir; re-run the NekoTUI installer, then run this script again"
}

if ($Uninstall) {
    if ($DryRun) {
        Write-Host ("Would remove from " + $engineDir + ": " + (($members | ForEach-Object { $_.Name }) -join " "))
        exit 0
    }
    foreach ($member in $members) {
        Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $engineDir $member.Name)
    }
    Write-Host "Removed the zapret engine for $activeVersion from $engineDir"
    # The resolver's half owns nothing in `$engineDir`: its image is a container image, global to the
    # daemon, and its config lives in the application's own directories. Removing an engine must not
    # silently take the resolver's configuration with it, and there is nothing here that could.
    Write-Host "The DNS resolver's ecosystem is untouched: its image is global to the container runtime and"
    Write-Host "its configuration lives in the application's own directories. Turn it off from the TUI first"
    Write-Host "if it is on, then remove the image with: docker image rm <the digest in upstream/adguardhome.toml>"
    exit 0
}

if ($DryRun) {
    Write-Host "Would fetch: $engineUrl"
    Write-Host "Would verify archive sha256: $engineSha256"
    Write-Host "Would install into: $engineDir"
    foreach ($member in $members) {
        Write-Host ("  " + $member.Suffix + " -> " + $member.Name + " (sha256 " + $member.Sha256 + ")")
    }
    if (-not $NoDns) {
        Write-Host ""
        Write-Host "Would prepare the DNS resolver's ecosystem by running:"
        Write-Host ("  " + (Join-Path (Join-Path (Join-Path $installRoot "versions") $activeVersion) "nekotui.exe") + " dns setup")
        Write-Host "which fetches the image pinned in upstream/adguardhome.toml by digest, creates the"
        Write-Host "directories the container mounts and writes the seed config. It starts nothing."
    }
    exit 0
}

# `tar.exe` is the only external tool needed: Windows 10 1803+ and Server 2019+ ship it, and the
# download itself goes through `Invoke-WebRequest`.
if (-not (Get-Command "tar" -ErrorAction SilentlyContinue)) {
    throw "Missing required command: tar (Windows 10 1803+ ships tar.exe)"
}

$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("nekotui-zapret-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $temp | Out-Null
try {
    $archive = Join-Path $temp "engine.tar.gz"
    $extract = Join-Path $temp "extract"
    New-Item -ItemType Directory -Force $extract | Out-Null

    Write-Host "Fetching the zapret engine for windows-amd64 (upstream $ZapretVersion)"
    Invoke-WebRequest -Uri $engineUrl -OutFile $archive

    $actual = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()
    if ($actual -ne $engineSha256) {
        throw "Checksum mismatch for the engine archive: expected $engineSha256, got $actual"
    }

    $listing = & tar -tzf $archive
    if ($LASTEXITCODE -ne 0) { throw "Cannot list the engine archive" }

    # Every member is verified by its own digest, not only by the archive's. The archive digest
    # proves the container; the per-file pin names the exact bytes that will later run with
    # Administrator, which is the stronger claim and the one worth making.
    foreach ($member in $members) {
        $escaped = [Regex]::Escape($member.Suffix)
        # Built by concatenation rather than interpolation: a pattern ending in `$` inside a
        # double-quoted string is legal but reads as a typo, and this one is the whole match.
        $pattern = "(^|/)" + $escaped + '$'
        $found = $listing | Where-Object { $_ -match $pattern } | Select-Object -First 1
        if (-not $found) { throw "The engine archive does not contain $($member.Suffix)" }

        & tar -xzf $archive -C $extract $found
        if ($LASTEXITCODE -ne 0) { throw "Cannot extract $found" }

        # `tar` reports members with forward slashes; Windows accepts them in paths, so the listing
        # entry can be joined as-is.
        $extracted = Join-Path $extract $found
        $actual = (Get-FileHash -Algorithm SHA256 $extracted).Hash.ToLowerInvariant()
        if ($actual -ne $member.Sha256) {
            throw "Checksum mismatch for $found : expected $($member.Sha256), got $actual"
        }

        $target = Join-Path $engineDir $member.Name
        if (-not $Force -and (Test-Path $target)) {
            $existing = (Get-FileHash -Algorithm SHA256 $target).Hash.ToLowerInvariant()
            if ($existing -eq $member.Sha256) {
                Write-Host ("  " + $member.Name + " already installed and unchanged")
                continue
            }
        }
        Move-Item -Force $extracted $target
        Write-Host ("  installed " + $member.Name)
    }
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $temp
}

Write-Host "Installed the zapret engine for NekoTUI $activeVersion into $engineDir"
Write-Host "Check it with: nekotui zapret status"
Write-Host "Enabling a strategy needs Administrator, because loading the WinDivert driver does."

# ── The DNS resolver's ecosystem, prepared by the product and best effort ────────────────────────
#
# Every reason this is the product's job rather than this script's, and every reason a failure here
# is not fatal, is in the header under "The second ecosystem". In short: one pin, one implementation,
# and a bonus subsystem that nothing else may depend on.
#
# The three ways this can be unable to run are all ordinary states of a machine and none of them is a
# failed install — an older release with no `dns` command, a missing binary, and no container
# runtime — so each says what it is and how to retry rather than exiting non-zero.
if (-not $NoDns) {
    Write-Host ""
    Write-Host "Preparing the DNS resolver's ecosystem (fetches the pinned image; starts nothing)"
    $nekotuiExe = Join-Path (Join-Path (Join-Path $installRoot "versions") $activeVersion) "nekotui.exe"
    if (-not (Test-Path $nekotuiExe)) {
        Write-Warning "no nekotui.exe at $nekotuiExe, so the resolver's ecosystem was not prepared"
    } else {
        # The capability probe, not the setup: an older release answers a non-zero status to `dns
        # --help` because clap rejects the subcommand, and reporting that as "the setup failed" would
        # send the user to look for a container-runtime problem that does not exist.
        #
        # `| Out-Null` rather than `*> $null`, and that is not a style choice: redirecting a native
        # command's stderr in Windows PowerShell 5.1 wraps each line in an ErrorRecord, and under
        # `$ErrorActionPreference = "Stop"` the first line clap prints about an unknown subcommand
        # would terminate this script before its exit status is ever read — which is the whole point
        # of the probe. `Out-Null` takes the success stream only and leaves stderr on the console,
        # where the user can see what the older release actually said.
        & $nekotuiExe dns --help | Out-Null
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "this NekoTUI release has no 'dns' command, so the resolver's ecosystem was not prepared. Update NekoTUI and run 'nekotui dns setup'."
        } else {
            & $nekotuiExe dns setup
            if ($LASTEXITCODE -eq 0) {
                Write-Host "The resolver's ecosystem is ready and not running. Turn it on with the DNS control in"
                Write-Host "the TUI (shift+Z)."
            } else {
                Write-Warning "the resolver's ecosystem was not prepared. The zapret engine above is installed, and the resolver is a bonus subsystem, so this is not a failed install."
                Write-Host "      Retry with: nekotui dns setup   (it needs a running container runtime)"
            }
        }
    }
}
