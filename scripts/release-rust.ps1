# Builds the Rust app in release mode and packs what the updater installs:
#   dist-rust/mymux-rust-x64.zip         mymux.exe + WebView2Loader.dll at the top level
#   dist-rust/mymux-rust-x64.zip.sha256  "<sha256>  mymux-rust-x64.zip"
# Upload both to a GitHub release tagged v<version> (crates' workspace version); nothing is published here.
param([switch]$SkipBuild)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# rustup's cargo and the WinLibs MinGW tools (dlltool, gcc) for the x86_64-pc-windows-gnu toolchain.
$paths = @("$env:USERPROFILE\.cargo\bin")
$winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter 'BrechtSanders.WinLibs*' -ErrorAction SilentlyContinue | Select-Object -First 1
if ($winlibs) { $paths += Join-Path $winlibs.FullName 'mingw64\bin' }
$env:PATH = ($paths + $env:PATH) -join ';'

if (-not $SkipBuild) {
    cargo build --release -p mymux
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$out = Join-Path $root 'dist-rust'
$stage = Join-Path $out 'stage'
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
foreach ($f in 'mymux.exe', 'WebView2Loader.dll') {
    $src = Join-Path $root "target\release\$f"
    if (-not (Test-Path $src)) { throw "$src is missing" }
    Copy-Item $src $stage
}

$zip = Join-Path $out 'mymux-rust-x64.zip'
Remove-Item -Force $zip, "$zip.sha256" -ErrorAction SilentlyContinue
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
Remove-Item -Recurse -Force $stage
$hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
Set-Content -NoNewline -Encoding ascii -Path "$zip.sha256" -Value "$hash  mymux-rust-x64.zip"

Write-Host "mymux $version"
Write-Host "  $zip ($((Get-Item $zip).Length) bytes)"
Write-Host "  $zip.sha256 ($hash)"
Write-Host "Attach both to the GitHub release v$version of HRyohni/MyMux."
