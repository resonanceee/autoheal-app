# Precision Touchpad state as Windows reports it to the signed-in user: SystemParametersInfo(SPI_GETTOUCHPADPARAMETERS)
# (Windows 11 24H2+, TOUCHPAD_PARAMETERS_V1 from WinUser.h). Must run in the user's session (runui.ps1); in session 0 it
# reports no touchpad at all.
param([Parameter(Mandatory)][string]$Out)
Add-Type -Namespace LabTp -Name U -MemberDefinition '[DllImport("user32.dll", SetLastError = true)] public static extern bool SystemParametersInfoW(uint a, uint p, [In, Out] uint[] v, uint w);'
$v = New-Object 'UInt32[]' 11; $v[0] = 1          # TOUCHPAD_PARAMETERS_VERSION_1, 11 DWORDs = 44 bytes
$ok = [LabTp.U]::SystemParametersInfoW(0xAE, 44, $v, 0)   # SPI_GETTOUCHPADPARAMETERS
$s = $v[3]; $u = $v[4]                            # status bitfield, user-settings bitfield
[ordered]@{ ok = $ok; present = [bool]($s -band 1); external_mouse = [bool]($s -band 4); enabled = [bool]($s -band 8); active = [bool]($s -band 16); leave_on_with_mouse = [bool]($u -band 1) } | ConvertTo-Json -Compress | Set-Content $Out
