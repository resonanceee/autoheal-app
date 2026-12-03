# Runs one of the a11y crate's live Windows tests (crates/a11y/tests/win_live.rs) in alice's session, not elevated
# like the GUI; through runui.ps1 -RunLevel Limited. Screenshots go to -Shots.
#   lab\runui.ps1 -Script lab\a11y-win.ps1 -Out C:\autoheal-dev\a11y.out -RunLevel Limited -Wait 120 -ScriptArgs "-Exe <win_live exe> -Test transparency -Shots C:\autoheal-dev\a11y-shots"
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Test, [string]$Shots = '', [Parameter(Mandatory)][string]$Out)
if ($Shots) { New-Item -ItemType Directory -Force $Shots | Out-Null; $env:AUTOHEAL_A11Y_SHOTS = $Shots }
$log = "$Out.part"
& $Exe $Test --ignored --nocapture --test-threads 1 *> $log
"EXIT $LASTEXITCODE" | Add-Content $log
Move-Item -Force $log $Out
