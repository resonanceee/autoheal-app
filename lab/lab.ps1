# Autoheal Wi-Fi fault-injection lab. Test laptop only. See lab/README.md.
#   lab.ps1 snapshot | inject <fault_id> | restore | list | status | check
#   lab.ps1 snapshot|check|restore audio|printer|slow   (category faults live in cat.ps1)
# Everything is scoped to the "Wi-Fi" interface; the SSH session rides Ethernet and is never touched.
param([Parameter(Position = 0)][string]$Cmd, [Parameter(Position = 1)][string]$Fault)
$ErrorActionPreference = 'Stop'
$Vault = 'C:\autoheal-lab\vault'          # holds Wi-Fi keys: never copy off the laptop, never print
$Lock = 'C:\autoheal-dev\LAB_LOCK'
$If = 'Wi-Fi'
$User = 'alice'
$ProbeHost = 'www.msftconnecttest.com'      # NCSI probe: http://www.msftconnecttest.com/connecttest.txt
$HijackNames = 'www.msftconnecttest.com', 'msftconnecttest.com', 'ipv6.msftconnecttest.com', 'dns.msftncsi.com', 'www.msftncsi.com'
$Dead = '192.0.2.1'                         # TEST-NET-1, never answers
$FakeMac = '02-00-00-AD-BE-EF'                # locally administered, not on the LAN (route_hijack dead hop)
$Sid = ([Security.Principal.NTAccount]$User).Translate([Security.Principal.SecurityIdentifier]).Value
$InetKey = "Registry::HKU\$Sid\Software\Microsoft\Windows\CurrentVersion\Internet Settings"
$HostsFile = "$env:SystemRoot\System32\drivers\etc\hosts"
$LocUri = 'ms-settings:privacy-location'
$LocIds = 'SystemSettings_CapabilityAccess_Location_SystemGlobal_ToggleSwitch/DialogToggle,SystemSettings_CapabilityAccess_Location_UserGlobal_ToggleSwitch,SystemSettings_CapabilityAccess_Location_ClassicGlobal_ToggleSwitch'
$AirUri = 'ms-settings:network-airplanemode'
$AirId = 'SystemSettings_Radio_IsAirplaneModeEnabled_SettingsApp_ToggleSwitch'
Add-Type -Path "$PSScriptRoot\wlan.cs"
. "$PSScriptRoot\cat.ps1"     # audio / printer / slow faults: `snapshot|check|restore <category>`, inject by fault id

$Faults = [ordered]@{
    location_off         = 'Settings > Location master switch Off (UI Automation), WlanSvc restarted, Wi-Fi disconnected'
    radio_off            = 'Wi-Fi software radio Off (WlanSetInterface radio_state)'
    airplane_mode        = 'Settings > Airplane mode On (UI Automation)'
    adapter_disabled     = 'Disable-NetAdapter Wi-Fi'
    device_disabled      = 'Disable-PnpDevice on the Wi-Fi device'
    driver_missing       = 'pnputil /remove-device + /delete-driver of the OEM Wi-Fi packages (inbox fallback driver still exists, see README)'
    driver_broken        = 'driver service Start=4 (disabled) + device restart -> CM_PROB_DISABLED_SERVICE'
    wlansvc_stopped      = 'WlanSvc stopped + Disabled'
    profile_missing      = 'home Wi-Fi profile deleted'
    wrong_password       = 'home Wi-Fi profile re-added with a wrong key'
    autoconnect_off      = 'home profile connectionMode=manual + disconnected'
    ssid_absent          = 'all profiles deleted, only a profile for a non-existent SSID'
    static_ip_bad        = 'static 10.254.254.10/24 gw 10.254.254.1 on Wi-Fi'
    dns_bad              = 'Wi-Fi DNS servers 192.0.2.53, 198.51.100.53'
    proxy_bad            = "WinINET proxy 127.0.0.1:9 for user $User"
    hosts_hijack         = "hosts maps NCSI probe names to $Dead"
    ipv4_unbound         = 'Disable-NetAdapterBinding ms_tcpip on Wi-Fi'
    route_hijack         = "0.0.0.0/1 + 128.0.0.0/1 on Wi-Fi via dead on-link hop"
    firewall_block       = 'outbound block rule scoped to Wi-Fi (group autoheal-lab)'
    upstream_no_internet = 'MANUAL: phone hotspot with mobile data off (see README)'
}

function Emit($o) { $o | ConvertTo-Json -Depth 6 -Compress }
function Baseline { Get-Content "$Vault\baseline.json" -Raw | ConvertFrom-Json }
function WifiGuid { [guid](Get-NetAdapter -Name $If).InterfaceGuid }
function WifiIp { (Get-NetIPAddress -InterfaceAlias $If -AddressFamily IPv4 -EA 0 | ? { $_.PrefixOrigin -ne 'WellKnown' -and $_.AddressState -eq 'Preferred' } | select -First 1).IPAddress }
function Native([string]$exe, [string[]]$argv, [int[]]$ok = @(0, 3010)) { $o = & $exe @argv 2>&1; if ($LASTEXITCODE -notin $ok) { throw "$exe $($argv -join ' ') -> exit $LASTEXITCODE" } }
function Ui($uri, $ids, $state) {
    $out = Join-Path $PSScriptRoot 'ui-out.json'
    & "$PSScriptRoot\runui.ps1" -Script "$PSScriptRoot\uitoggle.ps1" -Out $out -ScriptArgs "-Uri $uri -Ids `"$ids`" -State $state" | ConvertFrom-Json
}
function ScanRc { try { [LabWlan]::Networks((WifiGuid), $false, (New-Object 'Collections.Generic.List[string]')) } catch { -1 } }
# Profile name -> connectionMode for the current Wi-Fi interface (read from WlanSvc's own XML store; keys stay encrypted there).
function Profiles {
    $m = @{}; $dir = "C:\ProgramData\Microsoft\Wlansvc\Profiles\Interfaces\{$((WifiGuid).ToString().ToUpper())}"
    Get-ChildItem $dir -Filter *.xml -EA 0 | % { $x = ([xml](Get-Content $_.FullName -Raw)).WLANProfile; $m[$x.name] = "$($x.connectionMode)" }
    $m
}
# Net-class OEM packages matching the device: the installed one plus outranked ones Windows would fall back to.
# oemNN numbers change whenever a package is re-added, so this is resolved live, never taken from baseline.json.
function OemPkgs($pnpId) {
    $hwid = ($pnpId -split '\\')[1] -replace '&REV_.*', ''   # VEN_x&DEV_y&SUBSYS_z
    Get-ChildItem "$env:SystemRoot\INF\oem*.inf" | ? { (Select-String -Path $_.FullName -SimpleMatch $hwid -Quiet) -and (Select-String -Path $_.FullName -Pattern '^\s*Class\s*=\s*Net\b' -Quiet) } | % Name
}
function HostsEntry($name) {
    foreach ($l in Get-Content $HostsFile) { $t = ($l -replace '#.*', '').Trim() -split '\s+'; if ($t.Count -gt 1 -and $t[1..($t.Count - 1)] -contains $name) { return $t[0] } }
}
function ProxyOf {
    $p = Get-ItemProperty $InetKey -EA 0
    if ($p.ProxyEnable -eq 1 -and $p.ProxyServer) { $s = "$($p.ProxyServer)"; if ($s -match 'http=([^;]+)') { $Matches[1] } else { ($s -split ';')[0] } }
}

# Health of the Wi-Fi path only: name resolution as a Wi-Fi-only client sees it (hosts, then the Wi-Fi DNS servers),
# then HTTP to the NCSI probe with the socket bound to the Wi-Fi IP (strong host model => leaves via Wi-Fi), honoring the user proxy.
function Check {
    $r = [ordered]@{ healthy = $false; adapter = 'absent'; connected = $false; ssid = $null; scan_ok = $false; ip = $null; gateway = $null; dns = @(); dns_ok = $false; proxy = $null; http_ok = $false }
    $a = Get-NetAdapter -Name $If -EA 0
    if (-not $a) { return $r }
    $r.adapter = "$($a.Status)"; $r.connected = $a.Status -eq 'Up'
    try { $r.ssid = [LabWlan]::Ssid([guid]$a.InterfaceGuid) } catch {}
    $r.scan_ok = (ScanRc) -eq 0      # 5 = WLAN APIs blocked by Location consent
    $r.ip = WifiIp
    $r.gateway = (Get-NetRoute -InterfaceAlias $If -DestinationPrefix 0.0.0.0/0 -EA 0 | sort RouteMetric | select -First 1).NextHop
    $r.dns = @((Get-DnsClientServerAddress -InterfaceAlias $If -AddressFamily IPv4 -EA 0).ServerAddresses)
    $r.proxy = ProxyOf
    if (-not $r.connected -or -not $r.ip) { return $r }
    $dst = HostsEntry $ProbeHost
    if (-not $dst) { foreach ($d in $r.dns) { try { $dst = (Resolve-DnsName $ProbeHost -Server $d -Type A -DnsOnly -QuickTimeout -EA Stop | ? Type -eq A | select -First 1).IPAddress; if ($dst) { break } } catch {} } }
    $r.dns_ok = [bool]$dst
    if (-not $dst -and -not $r.proxy) { return $r }
    $argv = @('-s', '-m', '6', '--interface', $r.ip, "http://$ProbeHost/connecttest.txt")
    if ($r.proxy) { $argv = @('-x', "http://$($r.proxy)") + $argv } else { $argv = @('--resolve', "${ProbeHost}:80:$dst") + $argv }
    for ($i = 0; $i -lt 2 -and -not $r.http_ok; $i++) {   # retry once: first packets right after association are sometimes lost
        $r.http_ok = ((& curl.exe @argv 2>$null) -join "`n") -match 'Microsoft Connect Test'
        if (-not $r.http_ok -and $i -eq 0) { Start-Sleep 3 }
    }
    $r.healthy = $r.http_ok -and $r.scan_ok
    $r
}

function Snapshot {
    if (Test-Path $Lock) { throw "LAB_LOCK present ($((Get-Content $Lock) -join ' ')): run restore first" }
    $c = Check
    if (-not $c.healthy -or -not $c.ssid) { throw "Wi-Fi path not healthy, refusing to record it as baseline: $(Emit $c)" }
    $a = Get-NetAdapter -Name $If
    $dev = Get-CimInstance Win32_PnPSignedDriver -Filter "DeviceID='$($a.PnPDeviceID.Replace('\','\\'))'"
    $svc = (Get-CimInstance Win32_PnPEntity -Filter "PNPDeviceID='$($a.PnPDeviceID.Replace('\','\\'))'").Service
    $ipif = Get-NetIPInterface -InterfaceAlias $If -AddressFamily IPv4
    if ($ipif.Dhcp -ne 'Enabled') { throw 'baseline Wi-Fi IPv4 is not DHCP; restore only supports a DHCP baseline' }
    $ns = (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{$($a.InterfaceGuid.Trim('{}'))}").NameServer
    if ($ns) { throw 'baseline Wi-Fi has static DNS; restore only supports DHCP DNS' }
    $oems = OemPkgs $a.PnPDeviceID
    if ($oems -notcontains $dev.InfName) { throw "installed driver $($dev.InfName) not found among OEM packages" }
    $px = Get-ItemProperty $InetKey -EA 0

    New-Item -ItemType Directory -Force $Vault | Out-Null
    Remove-Item "$Vault\profiles", "$Vault\driver" -Recurse -Force -EA 0
    New-Item -ItemType Directory -Force "$Vault\profiles", "$Vault\driver" | Out-Null
    Native netsh @('wlan', 'export', 'profile', 'key=clear', "folder=$Vault\profiles", "interface=$If")
    $prof = Profiles
    if ((Get-ChildItem "$Vault\profiles\*.xml").Count -ne $prof.Count -or -not $prof.ContainsKey($c.ssid)) { throw 'profile export incomplete' }
    foreach ($o in $oems) { New-Item -ItemType Directory "$Vault\driver\$o" | Out-Null; Native pnputil @('/export-driver', $o, "$Vault\driver\$o") }
    # Verify: every package has an inf + sys, and the installed package carries the driver service binary.
    foreach ($o in $oems) { if (-not (Get-ChildItem "$Vault\driver\$o" -Recurse -Include *.inf) -or -not (Get-ChildItem "$Vault\driver\$o" -Recurse -Include *.sys)) { throw "driver export $o incomplete" } }
    $img = Split-Path -Leaf (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$svc").ImagePath
    if (-not (Get-ChildItem "$Vault\driver\$($dev.InfName)" -Recurse -Filter $img)) { throw "driver export lacks $img" }
    Copy-Item $HostsFile "$Vault\hosts" -Force

    $b = [ordered]@{
        captured = (Get-Date).ToString('o'); ssid = $c.ssid; gateway = $c.gateway
        adapter = [ordered]@{ name = $a.Name; description = $a.InterfaceDescription; pnp_id = $a.PnPDeviceID; mac = $a.MacAddress; guid = $a.InterfaceGuid }
        driver = [ordered]@{ inf = $dev.InfName; version = $dev.DriverVersion; service = $svc; service_start = (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$svc").Start; oem_packages = @($oems); export_verified = $true }
        wlansvc_start = "$((Get-Service WlanSvc).StartType)"
        profiles = $prof
        persistent_routes = @(Get-NetRoute -InterfaceAlias $If -PolicyStore PersistentStore -EA 0 | % { "$($_.DestinationPrefix) $($_.NextHop)" })
        proxy = [ordered]@{ ProxyEnable = $px.ProxyEnable; ProxyServer = $px.ProxyServer; ProxyOverride = $px.ProxyOverride; AutoConfigURL = $px.AutoConfigURL }
        radio = @([LabWlan]::Radio((WifiGuid)) | % { "$($_.PhyIndex):$($_.Software)/$($_.Hardware)" })
        location = 'On'; airplane = 'Off'
    }
    Emit $b | Set-Content "$Vault\baseline.json"
    [ordered]@{ ok = $true; ssid = $b.ssid; driver = $b.driver; profiles = $prof.Keys; check = $c }
}

function Inject($id) {
    if (-not $Faults.Contains($id)) { throw "unknown fault '$id' (see: lab.ps1 list)" }
    if ($id -eq 'upstream_no_internet') { throw 'upstream_no_internet is manual, see README' }
    if (Test-Path $Lock) { throw "LAB_LOCK present: $((Get-Content $Lock) -join ' ')" }
    $b = Baseline
    if (-not $b.driver.export_verified) { throw 'driver export not verified: run snapshot' }
    if (-not (Check).healthy) { throw 'baseline not healthy: run restore first' }
    "$id`n$((Get-Date).ToString('o'))" | Set-Content $Lock     # lock first: a half-injected fault still needs restore
    $g = WifiGuid; $ssid = $b.ssid
    switch ($id) {
        location_off { $u = Ui $LocUri $LocIds.Split(',')[0] 'Off'; Restart-Service WlanSvc -Force; Start-Sleep 3; Native netsh @('wlan', 'disconnect', "interface=$If") }
        radio_off { $rc = [LabWlan]::SetRadio($g, $false); if ($rc) { throw "SetRadio rc=$rc" } }
        airplane_mode { $u = Ui $AirUri $AirId 'On' }
        adapter_disabled { Disable-NetAdapter -Name $If -Confirm:$false }
        device_disabled { Disable-PnpDevice -InstanceId $b.adapter.pnp_id -Confirm:$false }
        driver_missing {
            Native pnputil @('/remove-device', $b.adapter.pnp_id)
            foreach ($o in OemPkgs $b.adapter.pnp_id) { Native pnputil @('/delete-driver', $o, '/uninstall', '/force') }
        }
        driver_broken {
            Set-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$($b.driver.service)" -Name Start -Value 4
            Disable-PnpDevice -InstanceId $b.adapter.pnp_id -Confirm:$false; Enable-PnpDevice -InstanceId $b.adapter.pnp_id -Confirm:$false -EA 0
        }
        wlansvc_stopped { Set-Service WlanSvc -StartupType Disabled; Stop-Service WlanSvc -Force }
        profile_missing { Native netsh @('wlan', 'delete', 'profile', "name=$ssid", "interface=$If") }
        wrong_password {
            $x = [xml](Get-Content (Get-ChildItem "$Vault\profiles\*.xml" | ? { ([xml](Get-Content $_.FullName -Raw)).WLANProfile.name -eq $ssid }).FullName -Raw)
            $x.WLANProfile.MSM.security.sharedKey.keyMaterial = 'autoheal-lab-wrong-key'
            $x.WLANProfile.MSM.security.sharedKey.protected = 'false'
            $tmp = "$Vault\wrong.xml"; $x.Save($tmp)
            try { Native netsh @('wlan', 'delete', 'profile', "name=$ssid", "interface=$If"); Native netsh @('wlan', 'add', 'profile', "filename=$tmp", "interface=$If", 'user=all') } finally { Remove-Item $tmp }
            [void][LabWlan]::Connect($g, $ssid)
        }
        autoconnect_off { Native netsh @('wlan', 'set', 'profileparameter', "name=$ssid", 'connectionmode=manual', "interface=$If"); Native netsh @('wlan', 'disconnect', "interface=$If") }
        ssid_absent {
            foreach ($n in (Profiles).Keys) { Native netsh @('wlan', 'delete', 'profile', "name=$n", "interface=$If") }
            $tmp = "$Vault\absent.xml"
            @'
<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
 <name>autoheal-lab-absent</name>
 <SSIDConfig><SSID><name>autoheal-lab-absent</name></SSID></SSIDConfig>
 <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>
 <MSM><security><authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption>
 <sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>autoheal-lab-absent</keyMaterial></sharedKey></security></MSM>
</WLANProfile>
'@ | Set-Content $tmp
            try { Native netsh @('wlan', 'add', 'profile', "filename=$tmp", "interface=$If", 'user=all') } finally { Remove-Item $tmp }
        }
        static_ip_bad {
            Set-NetIPInterface -InterfaceAlias $If -Dhcp Disabled
            Get-NetIPAddress -InterfaceAlias $If -AddressFamily IPv4 -EA 0 | ? PrefixOrigin -ne 'WellKnown' | Remove-NetIPAddress -Confirm:$false
            New-NetIPAddress -InterfaceAlias $If -IPAddress 10.254.254.10 -PrefixLength 24 -DefaultGateway 10.254.254.1 | Out-Null
        }
        dns_bad { Set-DnsClientServerAddress -InterfaceAlias $If -ServerAddresses 192.0.2.53, 198.51.100.53 }
        proxy_bad { Set-ItemProperty $InetKey -Name ProxyServer -Value '127.0.0.1:9'; Set-ItemProperty $InetKey -Name ProxyEnable -Value 1 -Type DWord }
        hosts_hijack { Add-Content $HostsFile ("`r`n# autoheal-lab hosts_hijack`r`n" + (($HijackNames | % { "$Dead $_" }) -join "`r`n")) }
        ipv4_unbound { Disable-NetAdapterBinding -Name $If -ComponentID ms_tcpip }
        route_hijack {
            # Dead hop must be on-link on Wi-Fi: pick a free address in the Wi-Fi /24 (no ARP reply).
            $net = (WifiIp) -replace '\.\d+$', ''
            $hop = 250..253 | % { "$net.$_" } | ? { -not (Test-Connection $_ -Count 1 -Quiet) } | select -First 1
            if (-not $hop) { throw 'no free dead hop found' }
            # Windows skips routes whose next hop fails neighbor-unreachability detection, so pin the hop to a fake MAC:
            # the route stays "reachable" and frames go nowhere.
            New-NetNeighbor -InterfaceAlias $If -IPAddress $hop -LinkLayerAddress $FakeMac -PolicyStore ActiveStore | Out-Null
            foreach ($p in '0.0.0.0/1', '128.0.0.0/1') { New-NetRoute -DestinationPrefix $p -InterfaceAlias $If -NextHop $hop -RouteMetric 1 | Out-Null }
        }
        firewall_block { New-NetFirewallRule -DisplayName 'autoheal-lab firewall_block' -Group 'autoheal-lab' -Direction Outbound -Action Block -InterfaceAlias $If | Out-Null }
    }
    Start-Sleep 5
    [ordered]@{ injected = $id; check = Check }
}

function Restore {
    $b = Baseline; $err = New-Object Collections.Generic.List[string]; $st = @{}
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    $id = $b.adapter.pnp_id
    Step wlansvc { Set-Service WlanSvc -StartupType $b.wlansvc_start; if ((Get-Service WlanSvc).Status -ne 'Running') { Start-Service WlanSvc } }
    Step driver_service { Set-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$($b.driver.service)" -Name Start -Value $b.driver.service_start }
    Step driver_package {
        # Win32_PnPSignedDriver keeps a stale row for a removed device, so presence is checked separately.
        $dev = Get-PnpDevice -InstanceId $id -EA 0
        $cur = Get-CimInstance Win32_PnPSignedDriver -Filter "DeviceID='$($id.Replace('\','\\'))'"
        if (-not $dev.Present -or -not $cur -or $cur.DriverVersion -ne $b.driver.version) {
            foreach ($o in Get-ChildItem "$Vault\driver" -Directory) {
                $inf = (Get-ChildItem $o.FullName -Recurse -Filter *.inf | select -First 1).FullName
                Native pnputil @('/add-driver', $inf, '/install') @(0, 259, 3010)   # 259: device already has a better driver (outranked package)
            }
            Native pnputil @('/scan-devices'); Start-Sleep 10
        }
    }
    Step device {
        $d = Get-PnpDevice -InstanceId $id
        if ($d.ConfigManagerErrorCode -ne 'CM_PROB_NONE') { if ($d.ConfigManagerErrorCode -ne 'CM_PROB_DISABLED') { Disable-PnpDevice -InstanceId $id -Confirm:$false }; Enable-PnpDevice -InstanceId $id -Confirm:$false; Start-Sleep 8 }
    }
    Step adapter_name {
        $a = Get-NetAdapter | ? PnPDeviceID -eq $id
        if ($a -and $a.Name -ne $If) { Rename-NetAdapter -Name $a.Name -NewName $If }
    }
    Step adapter { if ((Get-NetAdapter -Name $If).AdminStatus -ne 'Up') { Enable-NetAdapter -Name $If -Confirm:$false; Start-Sleep 5 } }
    Step binding { if (-not (Get-NetAdapterBinding -Name $If -ComponentID ms_tcpip).Enabled) { Enable-NetAdapterBinding -Name $If -ComponentID ms_tcpip; Start-Sleep 3 } }
    Step ip {
        Get-NetIPAddress -InterfaceAlias $If -AddressFamily IPv4 -EA 0 | ? PrefixOrigin -eq 'Manual' | Remove-NetIPAddress -Confirm:$false
        # Lab-added routes are the only persistent ones on Wi-Fi (DHCP routes are never persisted).
        foreach ($r in Get-NetRoute -InterfaceAlias $If -PolicyStore PersistentStore -EA 0) {
            if ($b.persistent_routes -notcontains "$($r.DestinationPrefix) $($r.NextHop)") {
                Get-NetRoute -InterfaceAlias $If -DestinationPrefix $r.DestinationPrefix -NextHop $r.NextHop -EA 0 | Remove-NetRoute -Confirm:$false
            }
        }
        Get-NetNeighbor -InterfaceAlias $If -LinkLayerAddress $FakeMac -EA 0 | Remove-NetNeighbor -Confirm:$false
        if ((Get-NetIPInterface -InterfaceAlias $If -AddressFamily IPv4).Dhcp -ne 'Enabled') { Set-NetIPInterface -InterfaceAlias $If -Dhcp Enabled }
    }
    Step dns { Set-DnsClientServerAddress -InterfaceAlias $If -ResetServerAddresses }
    Step proxy {
        foreach ($n in 'ProxyEnable', 'ProxyServer', 'ProxyOverride', 'AutoConfigURL') {
            $v = $b.proxy.$n
            if ($null -eq $v) { Remove-ItemProperty $InetKey -Name $n -EA 0 } else { Set-ItemProperty $InetKey -Name $n -Value $v -Type ($(if ($n -eq 'ProxyEnable') { 'DWord' } else { 'String' })) }
        }
    }
    Step hosts { if ((Get-FileHash $HostsFile).Hash -ne (Get-FileHash "$Vault\hosts").Hash) { Copy-Item "$Vault\hosts" $HostsFile -Force } }
    Step firewall { Get-NetFirewallRule -Group 'autoheal-lab' -EA 0 | Remove-NetFirewallRule }
    Step radio {
        $g = WifiGuid
        if ([LabWlan]::Radio($g) | ? Software -ne 1) {
            $u = Ui $AirUri $AirId 'Off'          # airplane mode switches radios off; undo it the way a user would
            if ([LabWlan]::Radio($g) | ? Software -ne 1) { $rc = [LabWlan]::SetRadio($g, $true); if ($rc) { throw "SetRadio rc=$rc" } }
        }
    }
    Step location {
        if ((ScanRc) -ne 0) {
            $u = Ui $LocUri $LocIds 'On'
            # WlanSvc keeps the consent it saw at start; it only honors the new Location state after a restart.
            Restart-Service WlanSvc -Force; Start-Sleep 5
            if ((ScanRc) -ne 0) { throw "WLAN APIs still denied after enabling Location: $(Emit $u)" }
        }
    }
    Step profiles {
        $vx = Get-ChildItem "$Vault\profiles\*.xml" | % { [pscustomobject]@{ f = $_.FullName; n = ([xml](Get-Content $_.FullName -Raw)).WLANProfile.name } }
        $cur = Profiles
        foreach ($n in $cur.Keys) { if ($vx.n -notcontains $n) { Native netsh @('wlan', 'delete', 'profile', "name=$n", "interface=$If") } }
        foreach ($p in $vx) {
            # The home profile is always re-added: its key may have been replaced (wrong_password) and can't be compared.
            $want = $b.profiles.($p.n)
            if ($p.n -eq $b.ssid -or -not $cur.ContainsKey($p.n) -or $cur[$p.n] -ne $want) {
                if ($cur.ContainsKey($p.n)) { Native netsh @('wlan', 'delete', 'profile', "name=$($p.n)", "interface=$If") }
                Native netsh @('wlan', 'add', 'profile', "filename=$($p.f)", "interface=$If", 'user=all')
            }
        }
    }
    Step connect {
        $g = WifiGuid
        for ($i = 0; $i -lt 6; $i++) {
            if ([LabWlan]::Ssid($g) -ne $b.ssid) { [void][LabWlan]::Connect($g, $b.ssid) }
            Start-Sleep 8; $st.c = Check
            if ($st.c.healthy -and $st.c.ssid -eq $b.ssid) { break }
        }
    }
    $c = if ($st.c) { $st.c } else { Check }
    $ok = $c.healthy -and $c.ssid -eq $b.ssid
    if ($ok) { Remove-Item $Lock -EA 0 }
    [ordered]@{ restored = $ok; lock_removed = $ok; errors = @($err); check = $c }
}

try {
    switch ($Cmd) {
        'check' { $c = if ($Fault -and $Fault -ne 'internet') { CheckCat $Fault } else { Check }; Emit $c; exit ([int](-not $c.healthy)) }
        'list' { Emit @(@($Faults.Keys | % { [ordered]@{ id = $_; category = 'internet'; manual = $_ -eq 'upstream_no_internet'; how = $Faults[$_] } }) + @($CatFaults.Keys | % { $k = $_; $CatFaults[$k].Keys | % { [ordered]@{ id = $_; category = $k; manual = $false; how = $CatFaults[$k][$_] } } })) }
        'status' {
            $l = @($null, $null); if (Test-Path $Lock) { $l = @(Get-Content $Lock | % { [string]$_ }) + $null }   # plain strings, not PS-decorated
            $c = Check
            Emit ([ordered]@{ fault = $l[0]; since = $l[1]; snapshot = (Test-Path "$Vault\baseline.json"); baseline_healthy = $c.healthy; check = $c })
        }
        'snapshot' { Emit $(if ($Fault -and $Fault -ne 'internet') { SnapshotCat $Fault } else { Snapshot }) }
        'inject' { Emit $(if (CatOf $Fault) { InjectCat $Fault } else { Inject $Fault }) }
        'restore' {
            # Category from the argument, else from the active fault in LAB_LOCK; no category = the Wi-Fi restore as before.
            $cat = $Fault; if (-not $cat -and (Test-Path $Lock)) { $cat = CatOf "$((Get-Content $Lock)[0])".Trim() }
            $r = if ($cat -and $cat -ne 'internet') { RestoreCat $cat } else { Restore }; Emit $r; exit ([int](-not $r.restored))
        }
        default { throw 'usage: lab.ps1 snapshot | inject <fault_id> | restore | list | status | check' }
    }
} catch { Emit @{ error = $_.Exception.Message; at = $_.InvocationInfo.PositionMessage }; exit 2 }
