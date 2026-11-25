param(
    [string]$Repository = "@REPOSITORY@",
    [string]$Version = "latest",
    [switch]$Force,
    [switch]$Uninstall,
    [switch]$PurgeConfig
)
$ErrorActionPreference = "Stop"
$RepositoryPlaceholder = "@" + "REPOSITORY@"

if ($Repository -eq $RepositoryPlaceholder -or $Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or $Repository.Contains("..")) {
    throw "Invalid GitHub repository '$Repository'; pass -Repository owner/name"
}

$installRoot = if ($env:NEKOTUI_INSTALL_ROOT) { $env:NEKOTUI_INSTALL_ROOT } else { Join-Path $env:LOCALAPPDATA "NekoTUI\App" }
$binDir = if ($env:NEKOTUI_BIN_DIR) { $env:NEKOTUI_BIN_DIR } else { Join-Path $env:LOCALAPPDATA "NekoTUI\bin" }
$currentFile = Join-Path $installRoot "current"
$currentVersion = if (Test-Path $currentFile) { (Get-Content $currentFile -Raw).Trim() } else { "" }

if ($Uninstall) {
    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $binDir "nekotui.cmd"), (Join-Path $binDir "nekotuid.cmd")
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $installRoot
    if ($PurgeConfig) {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $env:APPDATA "NekoTUI"), (Join-Path $env:LOCALAPPDATA "NekoTUI")
        Write-Host "Removed NekoTUI application files and user configuration."
    } else {
        Write-Host "Removed NekoTUI application files; user configuration was kept."
    }
    exit 0
}

$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
switch ($arch) {
    "X64" { $platform = "windows-amd64" }
    default { throw "Unsupported Windows architecture: $arch" }
}
$asset = "nekotui-$platform.zip"
if ($Version -eq "" -or $Version -eq "latest") {
    $releaseRef = "latest/download"
} else {
    if (-not $Version.StartsWith("v")) { $Version = "v$Version" }
    $releaseRef = "download/$Version"
}
if ($env:NEKOTUI_DOWNLOAD_BASE) {
    $baseUrl = $env:NEKOTUI_DOWNLOAD_BASE.TrimEnd('/') + "/" + $releaseRef
} else {
    $baseUrl = "https://github.com/$Repository/releases/$releaseRef"
}

$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("nekotui-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $temp | Out-Null
try {
    Invoke-WebRequest "$baseUrl/version.txt" -OutFile (Join-Path $temp "version.txt")
    $releaseVersion = (Get-Content (Join-Path $temp "version.txt") -Raw).Trim()
    if ($releaseVersion -notmatch '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$') { throw "Release returned invalid version: $releaseVersion" }
    if ($Version -ne "latest" -and $Version -ne "" -and $Version -ne $releaseVersion) { throw "Requested $Version but release metadata reports $releaseVersion" }
    if (-not $Force -and $currentVersion -eq $releaseVersion) { Write-Host "NekoTUI is already up to date: $releaseVersion"; exit 0 }

    Invoke-WebRequest "$baseUrl/checksums.txt" -OutFile (Join-Path $temp "checksums.txt")
    Invoke-WebRequest "$baseUrl/$asset" -OutFile (Join-Path $temp $asset)
    $checksumLine = Get-Content (Join-Path $temp "checksums.txt") | Where-Object { $_ -match "^[0-9a-fA-F]{64}\s+$([regex]::Escape($asset))$" } | Select-Object -First 1
    if (-not $checksumLine) { throw "checksums.txt does not contain $asset" }
    $expected = ($checksumLine -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash (Join-Path $temp $asset) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { throw "Checksum mismatch for $asset" }

    Expand-Archive -Path (Join-Path $temp $asset) -DestinationPath $temp -Force
    $bundle = Join-Path $temp "nekotui-$platform"
    foreach ($file in @("nekotui.exe", "nekotuid.exe", "nekotuid-background.exe", "bin\sing-box.exe", "bin\xray.exe", "bin\sing-box-lx.exe", "bin\mieru.exe", "nekotui-defaults.toml")) {
        if (-not (Test-Path (Join-Path $bundle $file))) { throw "Release archive is incomplete: missing $file" }
    }

    New-Item -ItemType Directory -Force (Join-Path $installRoot "versions"), $binDir | Out-Null
    $releaseDir = Join-Path (Join-Path $installRoot "versions") $releaseVersion
    $staged = Join-Path (Join-Path $installRoot "versions") (".$releaseVersion.tmp." + $PID)
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $staged
    Copy-Item -Recurse $bundle $staged
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $releaseDir
    Move-Item $staged $releaseDir

    foreach ($name in @("nekotui", "nekotuid")) {
        $launcher = Join-Path $binDir "$name.cmd"
        $body = @"
@echo off
set /p NEKOTUI_VERSION=<"$currentFile"
set "NEKOTUI_SING_BOX=$installRoot\versions\%NEKOTUI_VERSION%\bin\sing-box.exe"
set "NEKOTUI_XRAY=$installRoot\versions\%NEKOTUI_VERSION%\bin\xray.exe"
set "NEKOTUI_SING_BOX_LX=$installRoot\versions\%NEKOTUI_VERSION%\bin\sing-box-lx.exe"
"$installRoot\versions\%NEKOTUI_VERSION%\$name.exe" %*
"@
        Set-Content -Path $launcher -Value $body -Encoding ASCII
    }
    Set-Content -Path $currentFile -Value $releaseVersion -Encoding ASCII
    Write-Host "Installed NekoTUI: $(if ($currentVersion) {$currentVersion} else {'none'}) -> $releaseVersion"
    Write-Host "Application files: $releaseDir"
    Write-Host "Launchers: $binDir"
    Write-Host "Run: nekotui doctor"
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $temp
}
