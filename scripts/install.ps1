param([string]$Source = ".", [string]$Version = "0.1.0")
$Root = Join-Path $env:LOCALAPPDATA "NekoTUI"
$Target = Join-Path $Root ("versions\" + $Version)
New-Item -ItemType Directory -Force -Path $Target | Out-Null
Copy-Item -Recurse -Force (Join-Path $Source "*") $Target
@{ version = $Version; path = $Target } | ConvertTo-Json | Set-Content (Join-Path $Root "current.json")
Write-Host "Installed NekoTUI $Version to $Target"
