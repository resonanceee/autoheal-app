# Engine fault loop: inject -> autoheal fix -> (answer wifi password from lab vault, never printed) -> check -> restore.
# Restores only a fault this run injected itself. Waits while another agent's LAB_LOCK exists. No-op while eng\STOP exists.
param([Parameter(Mandatory)][string]$Fault, [string]$Exe = 'C:\autoheal-dev\src\target\debug\autoheal.exe', [string]$Lab = 'C:\autoheal-dev\lab\lab.ps1')
$ah = $Exe; $lock = 'C:\autoheal-dev\LAB_LOCK'
if (Test-Path 'C:\autoheal-dev\eng\STOP') { '{"fault":"' + $Fault + '","skipped":"STOP"}'; exit }
$o = "C:\autoheal-dev\eng\out\$Fault"; New-Item -ItemType Directory -Force $o | Out-Null
function Lab($a) { & powershell -NoProfile -ExecutionPolicy Bypass -File $lab @a }
$r = [ordered]@{ fault = $Fault }
for ($i = 0; (Test-Path $lock) -and $i -lt 360; $i++) { Start-Sleep 10 }
if (Test-Path $lock) { $r.skipped = 'LAB_LOCK held by someone else'; $r | ConvertTo-Json -Compress; exit }
$mine = $false
try {
    $inj = Lab @('inject', $Fault); $inj | Set-Content "$o\inject.json"
    $r.inject = ($inj | ConvertFrom-Json).injected
    if (-not $r.inject) { $r.inject_error = "$inj"; return }
    $mine = $true
    $t = Get-Date
    & $ah fix --category internet --json --iface Wi-Fi --local 2> "$o\fix.err" | Set-Content "$o\fix.json"
    $f = Get-Content "$o\fix.json" -Raw | ConvertFrom-Json
    $r.fix = [ordered]@{ status = $f.status; root_cause = $f.root_cause; summary = $f.summary; actions = @($f.actions | % { "$($_.fix):$($_.status)" }); needs_user = $f.needs_user; secs = [int]((Get-Date) - $t).TotalSeconds }
    if ($f.needs_user.kind -eq 'wifi_password') {
        $b = Get-Content 'C:\autoheal-lab\vault\baseline.json' -Raw | ConvertFrom-Json
        $x = Get-ChildItem 'C:\autoheal-lab\vault\profiles\*.xml' | % { [xml](Get-Content $_.FullName -Raw) } | ? { $_.WLANProfile.name -eq $b.ssid } | select -First 1
        $key = $x.WLANProfile.MSM.security.sharedKey.keyMaterial
        # Through stdin (`=-`): a password on the command line is visible in the process list.
        $key | & $ah fix --category internet --json --iface Wi-Fi --local --answer 'wifi_password=-' 2> "$o\fix2.err" | Set-Content "$o\fix2.json"
        $key = $null
        $f2 = Get-Content "$o\fix2.json" -Raw | ConvertFrom-Json
        $r.fix2 = [ordered]@{ status = $f2.status; root_cause = $f2.root_cause; summary = $f2.summary; actions = @($f2.actions | % { "$($_.fix):$($_.status)" }) }
    }
    $c = Lab @('check'); $c | Set-Content "$o\check.json"
    $r.check_healthy = ($c | ConvertFrom-Json).healthy
} finally {
    if ($mine) {
        $rs = Lab @('restore'); $rs | Set-Content "$o\restore.json"
        $r.restored = ($rs | ConvertFrom-Json).restored
    }
    $r | ConvertTo-Json -Depth 5 -Compress
}
