# Lab self-test: for each fault, inject -> check (must be broken) -> restore -> check (must be healthy). One JSON line per fault.
# Shares the laptop with the engine loop: waits while LAB_LOCK exists, and never restores after a refused inject.
param([Parameter(Mandatory)][string[]]$Faults, [int]$WaitMin = 30)
$lab = "$PSScriptRoot\lab.ps1"; $lock = 'C:\autoheal-dev\LAB_LOCK'
$Faults = $Faults -split ','   # powershell -File passes "a,b" as one string
function Run([string[]]$a) { $o = & powershell -NoProfile -ExecutionPolicy Bypass -File $lab @a; [pscustomobject]@{ code = $LASTEXITCODE; json = ($o -join '') } }
foreach ($f in $Faults) {
    $until = (Get-Date).AddMinutes($WaitMin)
    while ((Test-Path $lock) -and (Get-Date) -lt $until) { Start-Sleep 10 }
    $t = [Diagnostics.Stopwatch]::StartNew()
    $i = Run inject, $f
    if ($i.code -ne 0) { [ordered]@{ fault = $f; inject_ok = $false; inject_out = $i.json } | ConvertTo-Json -Compress; break }
    $c1 = Run check; $r = Run restore; $c2 = Run check
    [ordered]@{ fault = $f; inject_ok = $true; broken = $c1.code -ne 0; check_broken = $c1.json; restore_ok = $r.code -eq 0
        restore_errors = (($r.json | ConvertFrom-Json).errors); healthy_after = $c2.code -eq 0; lock_left = (Test-Path $lock); secs = [int]$t.Elapsed.TotalSeconds } | ConvertTo-Json -Compress -Depth 4
    if ($c2.code -ne 0) { break }   # never stack faults on an unhealthy machine
}
