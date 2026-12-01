# Fault loop for the audio / printer / slow categories (Wi-Fi uses fault-loop.ps1). One JSON line per fault.
#   -Engine:  inject -> autoheal fix --category <cat> (answers a confirm_* question with "yes") -> check <cat> -> restore
#   default:  lab self-test: inject -> check (must be broken) -> restore -> check (must be healthy)
# Waits while someone else's LAB_LOCK exists and only restores a fault it injected itself.
#   -AsSystem: the engine runs as LocalSystem (like the service) through a throwaway task; lab steps stay as the caller.
param([Parameter(Mandatory)][string[]]$Faults, [switch]$Engine, [switch]$AsSystem, [string]$Exe = 'C:\autoheal-dev\src-cat\target\debug\autoheal.exe', [string]$Lab)
if (-not $Lab) { $Lab = Join-Path (Split-Path $PSScriptRoot) 'lab\lab.ps1' }   # $PSScriptRoot is empty in param defaults on PS 5.1
$lock = 'C:\autoheal-dev\LAB_LOCK'
$Faults = $Faults -split ','
function Run([string[]]$a) { $o = & powershell -NoProfile -ExecutionPolicy Bypass -File $Lab @a; [pscustomobject]@{ code = $LASTEXITCODE; json = ($o -join '') } }
function Fix([string]$cat, [string]$answer) {
    $argv = "fix --category $cat --json --local" + $(if ($answer) { " --answer $answer" })
    if (-not $AsSystem) { return (& $Exe $argv.Split(' ') 2>$null) -join '' | ConvertFrom-Json }
    $out = Join-Path (Split-Path $Exe) 'cat-loop-fix.json'; Remove-Item $out -EA 0
    $a = New-ScheduledTaskAction -Execute cmd.exe -Argument "/c `"`"$Exe`" $argv > `"$out`" 2> `"$out.err`"`""
    # Priority 4 = normal, like a service; the task default (7, BelowNormal) gets starved by the cpu_hog fault.
    $s = New-ScheduledTaskSettingsSet -Priority 4 -ExecutionTimeLimit (New-TimeSpan -Minutes 10)
    Register-ScheduledTask -TaskName autoheal-cat-fix -Action $a -User SYSTEM -RunLevel Highest -Settings $s -Force | Out-Null
    # Wait for the result file, not the task state: Get-ScheduledTask transiently answers "not found" while the
    # engine registers its own autoheal-settings task (UI Automation fixes).
    $r = $null
    try {
        Start-ScheduledTask autoheal-cat-fix
        for ($i = 0; $i -lt 300 -and -not $r; $i++) { Start-Sleep 1; try { $r = Get-Content $out -Raw -EA Stop | ConvertFrom-Json } catch {} }
    } finally { Unregister-ScheduledTask autoheal-cat-fix -Confirm:$false -EA SilentlyContinue }
    $r
}
function Short($f) { [ordered]@{ status = $f.status; root_cause = $f.root_cause; summary = $f.summary; actions = @($f.actions | % { "$($_.fix):$($_.status)" }); needs_user = $f.needs_user.kind } }
$cats = (Run list).json | ConvertFrom-Json
foreach ($f in $Faults) {
    $cat = ($cats | ? id -eq $f).category
    for ($i = 0; (Test-Path $lock) -and $i -lt 180; $i++) { Start-Sleep 10 }
    $r = [ordered]@{ fault = $f; category = $cat }
    $t = [Diagnostics.Stopwatch]::StartNew()
    $inj = Run inject, $f
    if ($inj.code -ne 0) {
        $r.inject_error = $inj.json
        # inject takes the lock before changing anything: a half-done inject of ours still needs its restore
        if ((Test-Path $lock) -and "$((Get-Content $lock)[0])".Trim() -eq $f) { $r.restored = (Run restore, $cat).code -eq 0 }
        $r | ConvertTo-Json -Compress -Depth 5; break
    }
    try {
        $c0 = Run check, $cat; $r.broken = $c0.code -ne 0; if (-not $Engine) { $r.check_broken = $c0.json }
        if ($Engine) {
            $fx = Fix $cat
            $r.fix = Short $fx
            if ($fx.status -eq 'needs_user' -and $fx.needs_user.kind -like 'confirm_*') {
                $fx = Fix $cat "$($fx.needs_user.kind)=yes"
                $r.fix2 = Short $fx
            }
            $c = Run check, $cat; $r.healthy_after_fix = $c.code -eq 0; if ($c.code) { $r.check = $c.json }
        }
    } finally {
        $rs = Run restore, $cat
        $r.restored = $rs.code -eq 0; if ($rs.code) { $r.restore = $rs.json }
        if (-not $Engine) { $r.healthy_after = (Run check, $cat).code -eq 0 }
        $r.lock_left = Test-Path $lock; $r.secs = [int]$t.Elapsed.TotalSeconds
        $r | ConvertTo-Json -Compress -Depth 5
    }
    if (-not $r.restored) { break }   # never stack faults on an unhealthy machine
}
