# Sets toggle switches on a Settings page through UI Automation. Must run in the user's interactive session (see runui.ps1).
# Why UI: on this build the Location consent lives in camsvc's CapabilityConsentStorage.db (registry ConsentStore edits are
# ignored) and airplane mode has no documented API, so the real Settings switch is the only faithful mechanism.
# Matches AutomationIds only (UI text is localized). An id "A/B" means element B inside element A.
param([Parameter(Mandatory)][string]$Uri, [Parameter(Mandatory)][string]$Ids, [ValidateSet('On', 'Off')][string]$State = 'On', [string]$Out)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [Windows.Automation.AutomationElement]
function Find($parent, $id) { if ($parent) { $parent.FindFirst('Descendants', (New-Object Windows.Automation.PropertyCondition($AE::AutomationIdProperty, $id))) } }
function Window { $AE::RootElement.FindFirst('Children', (New-Object Windows.Automation.PropertyCondition($AE::ClassNameProperty, 'ApplicationFrameWindow'))) }
$r = [ordered]@{}
Start-Process $Uri; Start-Sleep 6
foreach ($id in $Ids -split ',') {
    $el = Window; foreach ($part in $id -split '/') { $el = Find $el $part }
    $p = $null
    if (-not $el -or -not $el.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { $r[$id] = 'missing'; continue }
    if ($p.Current.ToggleState.ToString() -ne $State) {
        $p.Toggle(); Start-Sleep 2
        # Some switches pop a confirmation ContentDialog; accept it if present.
        $d = Find (Window) 'PrimaryButton'; if ($d) { $d.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep 2 }
    }
    $r[$id] = $p.Current.ToggleState.ToString()
}
$w = Window; if ($w) { $w.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close() }
$r | ConvertTo-Json -Compress | Set-Content $Out
