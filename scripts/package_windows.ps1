<#
.SYNOPSIS
Package LogMMO for Windows x86_64 as a clean portable BYOR .zip archive.
#>
param(
    [switch]$Bundled
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$DistDir = Join-Path $Root "dist"
$Version = (Get-Content (Join-Path $Root "VERSION") -Raw).Trim()
$ZipName = "LogMMO-Windows-x86_64.zip"
$ZipPath = Join-Path $DistDir $ZipName
$StageDir = Join-Path $DistDir "LogMMO-Windows-x86_64"

Set-Location $Root
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

Write-Host "[1/4] Building release buus-fury-pc (LogMMO v$Version)..."
cargo build --release -p buus-fury-pc --bin buus-fury-pc

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "target" }
$BinSrc = Join-Path $TargetDir "release\buus-fury-pc.exe"
if (-not (Test-Path $BinSrc)) {
    throw "Release binary not found at $BinSrc"
}

Write-Host "[2/4] Staging Windows portable package..."
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item $BinSrc (Join-Path $StageDir "LogMMO.exe")
if (Test-Path (Join-Path $Root "assets_hd")) {
    Copy-Item -Recurse (Join-Path $Root "assets_hd") (Join-Path $StageDir "assets_hd")
}
if ($Bundled -and (Test-Path (Join-Path $Root "assets"))) {
    Copy-Item -Recurse (Join-Path $Root "assets") (Join-Path $StageDir "assets")
}

@"
LogMMO v$Version (Windows x86_64 - Bring Your Own ROM)

1. Place your legally dumped US GBA ROM (dbz.gba) and run:
   buus-tools extract dbz.gba .\assets
2. Launch LogMMO.exe.

Releases & auto-updates: https://github.com/4cecoder/logmmo/releases
"@ | Set-Content -Encoding UTF8 (Join-Path $StageDir "README-BYOR.txt")

Write-Host "[3/4] Creating $ZipName..."
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -Force

Write-Host "[4/4] Computing SHA-256..."
$Hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
"$Hash  $ZipName" | Set-Content -Encoding ASCII (Join-Path $DistDir "$ZipName.sha256")
Write-Host "Done: $ZipPath ($Hash)"
