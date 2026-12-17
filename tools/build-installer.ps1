# Builds the Windows installer: the service exe (release, never the `lab` feature), the GUI and Tauri's NSIS setup.
# Needs cargo, `cargo install tauri-cli`, and CMake + LLVM (clang, for whisper.cpp: the chat's speech to text). The frontend is not built here: run `pnpm build` in app\ on a dev
# machine and copy app\build over.
# Output: app\src-tauri\target\release\bundle\nsis\Autoheal_<version>_x64-setup.exe, unsigned, and in the folder that
# holds this checkout (C:\autoheal-dev for C:\autoheal-dev\src-<version>) sign-<version>.ps1, which Authenticode-signs it.
#
# CODE SIGNING (docs/signing.md): the certificate is Certum's cloud one, usable only while SimplySign Desktop is logged in
# (code from the phone app) in the owner's desktop session, so the build itself never signs. Afterwards, at the laptop:
#   powershell -ExecutionPolicy Bypass -File C:\autoheal-dev\sign-<version>.ps1 [-Check] [-Thumbprint <sha1>]
# = this script with -Sign: checks the build is still the one it made, signs autoheal.exe with signtool, bundles the
# setup again with Tauri signing everything else (the GUI exe, the uninstaller, NSIS's plugin DLLs, the setup; SHA-256,
# RFC 3161 timestamp), verifies with `signtool verify /pa` and writes sign-<version>.json for the release Mac
# (tools/windows-setup.sh, which then makes the update signature). -Check only reports what signing still needs.
# The certificate: -Thumbprint (default AUTOHEAL_SIGN_THUMBPRINT), else the one valid code signing certificate whose
# subject has -Subject ("Open Source Developer") in CurrentUser\My.
#
# UX-TEST BUILD: -BakeKeyFrom <KEY=VALUE file with an OPENROUTER_API_KEY line> compiles that key into autoheal.exe
# (cargo feature baked-key) so Ask Autoheal works with no key file; output Autoheal_<version>-uxtest_x64-setup.exe.
# Anyone with the installer can extract the key. The key is never printed; afterwards target\ holds it too (the exe and
# cargo's dep-info files): delete target\ when done. Never signed.
#
# UPDATES: the setup is also the update package ("Update now", app\src-tauri\src\update.rs; Tauri's updater runs it in
# passive mode). Its update signature is made on the release Mac, where the key is, after the Authenticode signature:
# tools/windows-setup.sh <version>, then tools/latest-json.sh. A test build sets AUTOHEAL_UPDATE_BASE (its own server)
# and AUTOHEAL_UPDATE_PUBKEY (its own key); never publish one.
param(
    [string]$Version, # e.g. 0.1.1; default: app\src-tauri\tauri.conf.json's version
    [string]$BakeKeyFrom,
    [switch]$Sign,
    [Alias('WhatIf')][switch]$Check,
    [string]$Thumbprint = $env:AUTOHEAL_SIGN_THUMBPRINT,
    [string]$Subject = 'Open Source Developer',
    [string]$TimestampUrl = 'http://time.certum.pl', # Certum's RFC 3161 server (http only, as timestamp servers are)
    [string[]]$Expect # SHA-256 of autoheal.exe and autoheal-app.exe as built; sign-<version>.ps1 passes them
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"
$exe = "$root\target\release\autoheal.exe"
$gui = "$root\app\src-tauri\target\release\autoheal-app.exe"
# sign-<version>.ps1 and .json: next to the checkout (C:\autoheal-dev, which holds the src-<version> checkouts).
$signDir = Split-Path $root
$v = if ($Version) { $Version } else { (Get-Content -Raw "$root\app\src-tauri\tauri.conf.json" | ConvertFrom-Json).version }

# Release gate: a lab build lets any user pause auto-heal by creating C:\autoheal-dev\LAB_LOCK.
function Assert-NotLab {
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe))
    foreach ($bad in 'LAB_LOCK', 'autoheal-dev') {
        if ($text.Contains($bad)) { throw "$exe contains '$bad': that is a lab build, refusing to ship it" }
    }
}

$extra = @{}
if ($Version) { $extra.version = $Version }
# Tauri's updater refuses plain http unless told (a local test server only).
if ($env:AUTOHEAL_UPDATE_BASE -like 'http://*') { $extra.plugins = @{ updater = @{ dangerousInsecureTransportProtocol = $true } } }

# Runs `cargo tauri <args>` in app\src-tauri with the installer config and $extra.
function Invoke-Tauri([string[]]$TauriArgs) {
    $configs = @('--config', 'tauri.installer.conf.json')
    if ($extra.Count) {
        $f = Join-Path $env:TEMP 'autoheal-installer.conf.json'
        $extra | ConvertTo-Json -Depth 5 | Set-Content -Encoding ASCII $f # no BOM
        $configs += '--config', $f
    }
    Push-Location "$root\app\src-tauri"
    try {
        & $cargo tauri @TauriArgs @configs | Out-Host # its output isn't this function's result
        if ($LASTEXITCODE) { throw "tauri $($TauriArgs[0]) failed" }
    } finally { Pop-Location }
    Get-ChildItem "$root\app\src-tauri\target\release\bundle\nsis\*-setup.exe" | Sort-Object LastWriteTime | Select-Object -Last 1
}

if ($Sign) {
    if ($BakeKeyFrom) { throw 'a UX-test build is never signed' }
    $missing = [Collections.Generic.List[string]]::new()
    function Report([bool]$ok, [string]$what) {
        if ($ok) { Write-Host "  ok       $what" } else { Write-Host "  MISSING  $what"; $missing.Add($what) }
    }
    Write-Host "Signing Autoheal $v$(if ($Check) { ' (check only, nothing is changed)' })"

    # signtool: where Tauri looks too (TAURI_WINDOWS_SIGNTOOL_PATH, else the newest Windows 10/11 SDK).
    $signtool = $env:TAURI_WINDOWS_SIGNTOOL_PATH
    if (-not $signtool) {
        $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
            Where-Object { $_.Directory.Parent.Name -match '^\d+(\.\d+)+$' } | Sort-Object { [version]$_.Directory.Parent.Name } |
            Select-Object -Last 1 -ExpandProperty FullName
    }
    Report ($signtool -and (Test-Path $signtool)) "signtool (Windows SDK, Signing Tools for Desktop Apps: winget install -e --id Microsoft.WindowsSDK.10.0.26100)"

    $uninstall = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
    Report ([bool](Get-ItemProperty $uninstall -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -like '*SimplySign*' })) 'SimplySign Desktop installed (Certum)'
    Report ([bool](Get-Process SimplySignDesktop -ErrorAction SilentlyContinue)) 'SimplySign Desktop running (tray icon > Connect to SimplySign, code from the phone app)'

    $certs = @(Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Where-Object {
            $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) -and $(if ($Thumbprint) { $_.Thumbprint -eq $Thumbprint } else { $_.Subject -like "*$Subject*" })
        })
    $want = if ($Thumbprint) { "thumbprint $Thumbprint" } else { "subject '$Subject'" }
    Report ($certs.Count -eq 1) "one valid code signing certificate with $want in CurrentUser\My$(if ($certs.Count -gt 1) { ': several, pass -Thumbprint ' + ($certs.Thumbprint -join ' or ') })"
    $cert = if ($certs.Count -eq 1) { $certs[0] }

    # The files are the release build sign-<version>.ps1 was written for: unchanged since, or signed by an earlier run
    # of this (which checked them first).
    Report ((Test-Path $exe) -and (Test-Path $gui)) "the build ($exe, $gui)"
    if ((Test-Path $exe) -and (Test-Path $gui)) {
        try { Assert-NotLab } catch { Report $false $_.Exception.Message }
        $i = 0
        foreach ($f in $exe, $gui) {
            $same = $Expect -and $Expect.Count -eq 2 -and (Get-FileHash $f -Algorithm SHA256).Hash -eq $Expect[$i]
            $ours = $cert -and (Get-AuthenticodeSignature $f).SignerCertificate.Thumbprint -eq $cert.Thumbprint
            Report ($same -or $ours) "$(Split-Path -Leaf $f) is the one the build made (run the sign-$v.ps1 it wrote)"
            $i++
        }
    }
    # PowerShell 5.1 turns redirected stderr of a native command into errors, which 'Stop' makes fatal.
    $bundle = $false
    try { & $cargo tauri bundle --help *> $null; $bundle = $LASTEXITCODE -eq 0 } catch {}
    Report $bundle 'cargo tauri bundle (tauri-cli 2: cargo install tauri-cli --version "^2" --locked)'

    if ($missing.Count) {
        Write-Host "Not ready to sign: $($missing.Count) missing (docs/signing.md)."
        exit 1
    }
    if ($Check) { Write-Host 'Ready to sign: run the same without -Check.'; exit 0 }

    # Both exes first (Tauri leaves files that are already signed alone, and its own signing of the main binary did not
    # reach target\release in the 0.8.7 run), then the bundle, which signs the rest (uninstaller, plugins, setup).
    foreach ($f in $exe, $gui) {
        & $signtool sign /sha1 $cert.Thumbprint /fd SHA256 /tr $TimestampUrl /td SHA256 /d Autoheal /v $f
        if ($LASTEXITCODE) { throw "signtool sign $f failed ($LASTEXITCODE)" } # 2 = no timestamp: not good enough
    }
    $extra.bundle = @{ windows = @{ certificateThumbprint = $cert.Thumbprint; digestAlgorithm = 'sha256'; timestampUrl = $TimestampUrl; tsp = $true } }
    $setup = Invoke-Tauri 'bundle', '--ci', '--bundles', 'nsis'

    $verified = @{}
    foreach ($f in $setup.FullName, $exe, $gui) {
        & $signtool verify /pa /tw /v $f
        $verified[(Split-Path -Leaf $f)] = $LASTEXITCODE -eq 0
    }
    if ($verified.Values -contains $false) { throw "signtool verify failed: $(($verified.GetEnumerator() | Where-Object { -not $_.Value }).Key -join ', ')" }
    $result = [ordered]@{
        version = $v
        setup = $setup.FullName
        sha256 = (Get-FileHash $setup.FullName -Algorithm SHA256).Hash.ToLower()
        signer = $cert.Subject
        thumbprint = $cert.Thumbprint
        verified = $verified
        signed_at = (Get-Date).ToUniversalTime().ToString('s') + 'Z'
    }
    [IO.File]::WriteAllText("$signDir\sign-$v.json", ($result | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
    $verified.GetEnumerator() | Where-Object { -not $_.Value } | ForEach-Object { Write-Warning "$($_.Key) did not verify as signed" }
    Write-Host "Signed $($setup.FullName). On the Mac: tools/windows-setup.sh $v"
    exit 0
}

$features = @()
if ($BakeKeyFrom) {
    $line = Get-Content -LiteralPath $BakeKeyFrom | Where-Object { $_ -match '^\s*(export\s+)?OPENROUTER_API_KEY\s*=' } | Select-Object -First 1
    $key = if ($line) { ($line -split '=', 2)[1].Trim().Trim('"', "'") } else { '' }
    if (-not $key) { throw "$BakeKeyFrom has no OPENROUTER_API_KEY line" }
    $env:AUTOHEAL_BAKED_OPENROUTER_KEY = $key
    Remove-Variable line, key
    $features = '--features', 'baked-key'
}
Push-Location $root # cargo finds .cargo\config.toml (static C runtime) from the cwd, not from --manifest-path
try {
    & $cargo build --release -p autoheal --manifest-path "$root\Cargo.toml" @features # cargo never prints env values
    if ($LASTEXITCODE) { throw 'cargo build of the service failed' }
} finally { Pop-Location; Remove-Item Env:AUTOHEAL_BAKED_OPENROUTER_KEY -ErrorAction SilentlyContinue }
Assert-NotLab
if (-not (Test-Path "$root\app\build\index.html")) { throw 'app\build is missing: run pnpm build in app\ and copy app\build here' }

if (-not ((Get-Content -Raw "$root\app\src-tauri\updater.pub") -or $env:AUTOHEAL_UPDATE_PUBKEY)) { throw 'app\src-tauri\updater.pub is empty: run tools/updater-key.sh on the release Mac' }

$out = Invoke-Tauri 'build', '--ci', '--bundles', 'nsis'
if ($BakeKeyFrom) {
    $out = Move-Item $out.FullName (Join-Path $out.DirectoryName ($out.Name -replace '_x64-setup', '-uxtest_x64-setup')) -Force -PassThru
} else {
    $sums = ($exe, $gui | ForEach-Object { (Get-FileHash $_ -Algorithm SHA256).Hash }) -join "', '"
    $verArg = if ($Version) { " -Version '$Version'" } else { '' }
    Set-Content -Encoding ASCII "$signDir\sign-$v.ps1" @"
# Authenticode-signs the Autoheal $v build of $(Get-Date -Format s) (written by tools\build-installer.ps1; docs/signing.md).
# At this laptop, SimplySign Desktop connected: powershell -ExecutionPolicy Bypass -File $signDir\sign-$v.ps1 [-Check]
& '$PSCommandPath' -Sign$verArg -Expect '$sums' @args
exit `$LASTEXITCODE
"@
}
$out.FullName
