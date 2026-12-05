# Builds the Windows installer: the service exe (release, never the `lab` feature), the GUI and Tauri's NSIS setup.
# Needs cargo, `cargo install tauri-cli`, and CMake + LLVM (clang, for whisper.cpp: the chat's speech to text). The frontend is not built here: run `pnpm build` in app\ on a dev
# machine and copy app\build over.
# Output: app\src-tauri\target\release\bundle\nsis\Autoheal_<version>_x64-setup.exe
#
# CODE SIGNING (placeholder, nothing is signed unless set): AUTOHEAL_SIGN_THUMBPRINT = SHA-1 thumbprint of a code
# signing certificate in the Windows certificate store; AUTOHEAL_SIGN_TIMESTAMP_URL = its CA's timestamp server.
# Tauri then signs the GUI, autoheal.exe (a bundled resource), the uninstaller and the setup with signtool.
#
# UX-TEST BUILD: -BakeKeyFrom <KEY=VALUE file with an OPENROUTER_API_KEY line> compiles that key into autoheal.exe
# (cargo feature baked-key) so Ask Autoheal works with no key file; output Autoheal_<version>-uxtest_x64-setup.exe.
# Anyone with the installer can extract the key. The key is never printed; afterwards target\ holds it too (the exe and
# cargo's dep-info files): delete target\ when done.
#
# UPDATES: the setup is also the update package ("Update now", app\src-tauri\src\update.rs; Tauri's updater runs it in
# passive mode). Sign it on the release Mac, where the key is: tools/sign-update.sh <setup.exe> <version>, then
# tools/latest-json.sh. A test build sets AUTOHEAL_UPDATE_BASE (its own server) and AUTOHEAL_UPDATE_PUBKEY (its own key);
# never publish one.
param(
    [string]$Version, # e.g. 0.1.1; default: app\src-tauri\tauri.conf.json's version
    [string]$BakeKeyFrom
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"

$features = @()
if ($BakeKeyFrom) {
    $line = Get-Content -LiteralPath $BakeKeyFrom | Where-Object { $_ -match '^\s*(export\s+)?OPENROUTER_API_KEY\s*=' } | Select-Object -First 1
    $key = if ($line) { ($line -split '=', 2)[1].Trim().Trim('"', "'") } else { '' }
    if (-not $key) { throw "$BakeKeyFrom has no OPENROUTER_API_KEY line" }
    $env:AUTOHEAL_BAKED_OPENROUTER_KEY = $key
    Remove-Variable line, key
    $features = '--features', 'baked-key'
}
try {
    & $cargo build --release -p autoheal --manifest-path "$root\Cargo.toml" @features # cargo never prints env values
    if ($LASTEXITCODE) { throw 'cargo build of the service failed' }
} finally { Remove-Item Env:AUTOHEAL_BAKED_OPENROUTER_KEY -ErrorAction SilentlyContinue }
# Release gate: a lab build lets any user pause auto-heal by creating C:\autoheal-dev\LAB_LOCK.
$exe = "$root\target\release\autoheal.exe"
$text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe))
foreach ($bad in 'LAB_LOCK', 'autoheal-dev') {
    if ($text.Contains($bad)) { throw "$exe contains '$bad': that is a lab build, refusing to ship it" }
}
if (-not (Test-Path "$root\app\build\index.html")) { throw 'app\build is missing: run pnpm build in app\ and copy app\build here' }

if (-not ((Get-Content -Raw "$root\app\src-tauri\updater.pub") -or $env:AUTOHEAL_UPDATE_PUBKEY)) { throw 'app\src-tauri\updater.pub is empty: run tools/updater-key.sh on the release Mac' }

$extra = @{}
if ($Version) { $extra.version = $Version }
# Tauri's updater refuses plain http unless told (a local test server only).
if ($env:AUTOHEAL_UPDATE_BASE -like 'http://*') { $extra.plugins = @{ updater = @{ dangerousInsecureTransportProtocol = $true } } }
if ($env:AUTOHEAL_SIGN_THUMBPRINT) {
    $extra.bundle = @{ windows = @{ certificateThumbprint = $env:AUTOHEAL_SIGN_THUMBPRINT; digestAlgorithm = 'sha256'; timestampUrl = $env:AUTOHEAL_SIGN_TIMESTAMP_URL } }
}
$configs = @('--config', 'tauri.installer.conf.json')
if ($extra.Count) {
    $f = Join-Path $env:TEMP 'autoheal-installer.conf.json'
    $extra | ConvertTo-Json -Depth 5 | Set-Content -Encoding ASCII $f # no BOM
    $configs += '--config', $f
}
Push-Location "$root\app\src-tauri"
try {
    & $cargo tauri build --ci --bundles nsis @configs
    if ($LASTEXITCODE) { throw 'tauri build failed' }
} finally { Pop-Location }
$out = Get-ChildItem "$root\app\src-tauri\target\release\bundle\nsis\*-setup.exe" | Sort-Object LastWriteTime | Select-Object -Last 1
if ($BakeKeyFrom) {
    $out = Move-Item $out.FullName (Join-Path $out.DirectoryName ($out.Name -replace '_x64-setup', '-uxtest_x64-setup')) -Force -PassThru
}
$out.FullName
