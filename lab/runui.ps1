# Runs a lab helper script inside alice's interactive console session (UI Automation of the real Settings
# switches only works there) via a throwaway scheduled task, waits for its output file and prints it.
param([Parameter(Mandatory)][string]$Script, [Parameter(Mandatory)][string]$Out, [string]$ScriptArgs = '', [int]$Wait = 40, [string]$User = 'alice', [ValidateSet('Highest', 'Limited')][string]$RunLevel = 'Highest')
Remove-Item $Out -EA 0
$a = New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$Script`" $ScriptArgs -Out `"$Out`""
$p = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel $RunLevel
Register-ScheduledTask -TaskName autoheal-lab-ui -Action $a -Principal $p -Force | Out-Null
try {
    Start-ScheduledTask autoheal-lab-ui
    for ($i = 0; $i -lt $Wait -and -not (Test-Path $Out); $i++) { Start-Sleep 1 }
    Start-Sleep 1
} finally {
    # After `session.ps1 -Op start` the task can already be gone ("cannot find the file"); that is not a failure.
    Unregister-ScheduledTask autoheal-lab-ui -Confirm:$false -EA SilentlyContinue
}
if (Test-Path $Out) { Get-Content $Out -Raw; Remove-Item $Out } else { throw "UI helper produced no output (is $User logged on at the console?)" }
