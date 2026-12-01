$ErrorActionPreference='Continue'
Get-NetAdapter -IncludeHidden | Select Name,InterfaceDescription,ifIndex,Status,AdminStatus,MediaConnectionState,PnPDeviceID,DriverFileName,InterfaceGuid,PhysicalMediaType | ConvertTo-Json
$w = Get-NetAdapter -Name Wi-Fi
Get-PnpDevice -InstanceId $w.PnPDeviceID | Select Status,Problem,Class,FriendlyName,InstanceId | ConvertTo-Json
Get-PnpDeviceProperty -InstanceId $w.PnPDeviceID -KeyName DEVPKEY_Device_DriverInfPath,DEVPKEY_Device_Service,DEVPKEY_Device_HardwareIds,DEVPKEY_Device_ProblemCode | Select KeyName,Data | ConvertTo-Json
Get-NetIPConfiguration -InterfaceAlias Wi-Fi | Select InterfaceIndex,@{n='ip';e={$_.IPv4Address.IPAddress}},@{n='gw';e={$_.IPv4DefaultGateway.NextHop}},@{n='dns';e={$_.DNSServer.ServerAddresses}} | ConvertTo-Json
Get-NetIPInterface -InterfaceAlias Wi-Fi -AddressFamily IPv4 | Select Dhcp,ConnectionState | ConvertTo-Json
Get-Service WlanSvc,lfsvc | Select Name,Status,StartType | ConvertTo-Json
Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location' | ConvertTo-Json
Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\RadioManagement\SystemRadioState' -ErrorAction SilentlyContinue | ConvertTo-Json
Get-CimInstance Win32_ComputerSystem | Select UserName | ConvertTo-Json
Get-ChildItem Registry::HKEY_USERS | Select -Expand PSChildName
$PSVersionTable.PSVersion.ToString()
whoami
