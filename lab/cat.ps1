# Lab faults for the audio, printer, slow, pointer, bluetooth, camera, display, keyboard, driver and battery categories. Dot-sourced by lab.ps1 (uses its $Vault, $Lock, $Sid, Emit, Ui, Native).
# Each category has its own baseline (vault\baseline-<cat>.json), check and restore; restore never touches Wi-Fi.
Add-Type -Path "$PSScriptRoot\audio.cs"

$CatFaults = [ordered]@{
    audio   = [ordered]@{
        audio_service_stopped = 'Windows Audio service (Audiosrv) stopped + Disabled'
        audio_device_disabled = 'Disable-PnpDevice on the sound card behind the default speakers'
        speaker_muted         = 'default speakers muted (IAudioEndpointVolume::SetMute)'
        speaker_volume_zero   = 'default speakers volume 0 (SetMasterVolumeLevelScalar)'
        mic_muted             = 'default microphone muted'
        mic_volume_zero       = 'default microphone level 0'
        # Not "endpoint disabled": PnP-disabling SWD\MMDEVAPI\<mic> leaves Core Audio reporting it active, and the real
        # endpoint disable (state 2) has no documented API. Disabling the mic's sound device is what Device Manager does.
        mic_device_disabled   = 'Disable-PnpDevice on the sound device behind the default microphone'
        mic_privacy_off       = 'Settings > Privacy > Microphone access master switch Off (UI Automation)'
        mic_desktop_apps_off  = 'Settings > Privacy > Microphone "let desktop apps access" Off (UI Automation)'
        # Browser closed (inject refuses while it runs): the Default profile's Preferences gets the exception the site's
        # lock icon writes; restore copies back the file saved at snapshot. Chrome only when installed for the user.
        site_mic_blocked_edge   = 'Edge: microphone blocked for meet.google.com (Preferences exception, setting 2)'
        site_mic_blocked_chrome = 'Chrome: microphone blocked for meet.google.com (Preferences exception, setting 2)'
    }
    printer = [ordered]@{
        spooler_stopped       = 'lab printer added; Print Spooler stopped + Disabled'
        printer_paused        = 'lab printer added and paused (Win32_Printer.Pause)'
        printer_offline       = 'lab printer added with "Use printer offline" (Win32_Printer.WorkOffline)'
        print_job_stuck       = 'lab printer added; its port stops taking data, so a job is stuck in Error'
        default_printer_wrong = 'lab printer added; default printer switched to Microsoft Print to PDF'
    }
    slow    = [ordered]@{
        cpu_hog               = 'windowless lab app in the user session busy-loops all CPUs (exits by itself after 20 min)'
        memory_hog            = 'windowless lab app in the user session holds all but ~800 MB of free RAM (exits after 20 min)'
        disk_full_temp        = 'month-old filler file in the user TEMP leaves C: under max(10 GB, 5%) free (>= 30 GB kept)'
        recycle_bin_full      = 'filler file in the user Recycle Bin leaves C: under max(10 GB, 5%) free (>= 30 GB kept)'
        power_saver_plan      = 'a copy of the active plan under the Power saver GUID (SCHEME_MAX), made active'
        power_throttled       = 'active power plan capped at 20% maximum processor state, plugged in and on battery (powercfg PROCTHROTTLEMAX)'
    }
    # Touchpad only (see TpGuard). Not "leave touchpad on with a mouse" off: needs a real external mouse attached.
    # Not "driver deleted": the touchpad runs on inbox drivers only (hidi2c/input/mtconfig/msmouse.inf), nothing to vault.
    pointer = [ordered]@{
        touchpad_off             = 'Settings > Bluetooth & devices > Touchpad switch Off (UI Automation)'
        touchpad_device_disabled = 'Disable-PnpDevice on the I2C HID device behind the Precision Touchpad'
        touchpad_driver_broken   = 'touchpad driver service (hidi2c) Start=4 + device restart -> CM_PROB_DISABLED_SERVICE'
        touchpad_uninstalled     = 'pnputil /remove-device /subtree on the touchpad I2C HID device (Device Manager "Uninstall device")'
    }
    # Bluetooth (see BtGuard). Not "airplane mode on": it also switches Wi-Fi off, and Bluetooth faults must leave the Wi-Fi
    # function of the same card alone. Not "adapter disabled" / "driver service disabled": DeviceAssociationService vetoes
    # the adapter's removal, so Disable-PnpDevice and pnputil /restart-device only leave it "pending restart" (still working).
    bluetooth = [ordered]@{
        bluetooth_off             = 'Settings > Bluetooth & devices > Bluetooth switch Off (UI Automation)'
        bluetooth_service_stopped = 'Bluetooth Support Service (bthserv) stopped + Disabled'
    }
    camera    = [ordered]@{
        camera_privacy_off      = 'Settings > Privacy > Camera access master switch Off (UI Automation)'
        camera_desktop_apps_off = 'Settings > Privacy > Camera "let desktop apps access" Off (UI Automation)'
        camera_device_disabled  = 'Disable-PnpDevice on the built-in video camera'
        camera_in_use           = 'Windows Camera app started in the user session, so it holds the camera'
        site_camera_blocked_edge   = 'Edge: camera blocked for meet.google.com (Preferences exception, setting 2)'
        site_camera_blocked_chrome = 'Chrome: camera blocked for meet.google.com (Preferences exception, setting 2)'
    }
    # Not "projection: PC screen only with a second display": the lab laptop has no external display.
    display   = [ordered]@{
        display_rotated = 'built-in screen turned upside down (ChangeDisplaySettingsEx DMDO_180, in the user session)'
        brightness_low  = 'built-in screen brightness 0 (WmiSetBrightness)'
    }
    keyboard  = [ordered]@{
        sticky_keys_on   = 'Sticky Keys on (SPI_SETSTICKYKEYS, in the user session, saved to the profile)'
        filter_keys_on   = 'Filter Keys on (SPI_SETFILTERKEYS)'
        mouse_keys_on    = 'Mouse Keys on (SPI_SETMOUSEKEYS)'
        high_contrast_on = 'high contrast on (SPI_SETHIGHCONTRAST)'
        narrator_on      = 'Narrator started in the user session'
        magnifier_on     = 'Magnifier started in the user session'
    }
    # Sound device only (see DrvGuard): never a network device. Needs the maker's package plus Windows' generic
    # hdaudio.inf both offered for the device.
    driver    = [ordered]@{
        driver_generic_audio = 'Windows generic "High Definition Audio Device" driver forced onto the sound card (DiInstallDevice hdaudio.inf)'
    }
    # The ACPI control-method battery only (see BatGuard), never the AC adapter. Health faults (worn out, incompatible
    # controller) can't be injected; the check covers the device, since the lab laptop's own battery is a faulty one.
    battery   = [ordered]@{
        battery_device_disabled = 'Disable-PnpDevice on the "Microsoft ACPI-Compliant Control Method Battery" (ACPI\PNP0C0A)'
    }
}
function CatOf($id) { foreach ($c in $CatFaults.Keys) { if ($CatFaults[$c].Contains($id)) { return $c } } }

# ---------- browsers (site permissions; used by the audio and camera faults) ----------
# The user's Default profile of Edge and Chrome. Reads never lock the file; writes only while the browser is closed
# (Chromium holds <User Data>\lockfile without write sharing while any of its processes runs, and rewrites Preferences
# on exit). JavaScriptSerializer, not ConvertFrom-Json: Preferences can hold keys that differ only by case.
Add-Type -AssemblyName System.Web.Extensions
$BrProf = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$Sid" -EA 0).ProfileImagePath
$LabBrowsers = [ordered]@{
    edge   = @{ exe = 'msedge'; dir = "$BrProf\AppData\Local\Microsoft\Edge\User Data" }
    chrome = @{ exe = 'chrome'; dir = "$BrProf\AppData\Local\Google\Chrome\User Data" }
}
$MeetKey = 'https://meet.google.com:443,*'
function Js { $j = New-Object Web.Script.Serialization.JavaScriptSerializer; $j.MaxJsonLength = [int]::MaxValue; $j.RecursionLimit = 1000; $j }
function BrFile($n) { "$($LabBrowsers[$n].dir)\Default\Preferences" }
function BrHeld($n) {
    $l = "$($LabBrowsers[$n].dir)\lockfile"
    if (-not (Test-Path $l)) { return $false }
    try { ([IO.File]::Open($l, 'Open', 'Write', 'ReadWrite')).Close(); $false } catch { $true }
}
function Sub($d, $k) { if (-not $d.ContainsKey($k)) { $d[$k] = New-Object 'Collections.Generic.Dictionary[string,object]' }; $d[$k] }
# Browsers whose Default profile blocks $type for meet.google.com or for every site.
function BrBlocks($type) {
    @(foreach ($n in $LabBrowsers.Keys) {
        $f = BrFile $n; if (-not (Test-Path $f)) { continue }
        $p = (Js).DeserializeObject([IO.File]::ReadAllText($f)).profile
        $e = $p.content_settings.exceptions.$type
        if (($e -and $e.ContainsKey($MeetKey) -and $e[$MeetKey].setting -eq 2) -or $p.default_content_setting_values.$type -eq 2) { $n }
    })
}
# Copies of every Default Preferences present, taken at snapshot; restore puts exactly these back.
function BrSnap($cat) {
    @(foreach ($n in $LabBrowsers.Keys) {
        $f = BrFile $n; if (-not (Test-Path $f)) { continue }
        $bk = "$Vault\browser-$cat\$n-Preferences"
        New-Item -ItemType Directory -Force (Split-Path $bk) | Out-Null
        Copy-Item $f $bk -Force
        @{ name = $n; file = $f; backup = $bk }
    })
}
function BrBlock($id, $type, $b) {
    $n = $id.Split('_')[-1]
    if (-not ($b.browsers | ? name -eq $n)) { throw "$n has no backup in this baseline (not installed, or snapshot taken before browser faults): run snapshot again" }
    if (BrHeld $n) { throw "$n is open: close it first (the lab never closes a browser that may be in use)" }
    $f = BrFile $n; $p = (Js).DeserializeObject([IO.File]::ReadAllText($f))
    $t = Sub (Sub (Sub (Sub $p 'profile') 'content_settings') 'exceptions') $type
    $t[$MeetKey] = @{ last_modified = "$([long]([DateTime]::UtcNow.ToFileTimeUtc() / 10))"; setting = 2 }
    [IO.File]::WriteAllText($f, (Js).Serialize($p))
}
function BrRestore($b, $err) {
    foreach ($x in @($b.browsers)) {
        if (-not $x) { continue }
        if (BrHeld $x.name) {
            # Opened again by the engine's fix: close its windows in the user's session (never by force), then wait.
            $null = Sess close $LabBrowsers[$x.name].exe
            for ($i = 0; $i -lt 20 -and (BrHeld $x.name); $i++) { Start-Sleep 1 }
        }
        if (BrHeld $x.name) { $err.Add("browser: $($x.name) is still running, Preferences not restored"); continue }
        Copy-Item $x.backup $x.file -Force
    }
}

# ---------- audio ----------
$ConsentKeys = [ordered]@{
    machine = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone'
    user    = "Registry::HKU\$Sid\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"
    desktop = "Registry::HKU\$Sid\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone\NonPackaged"
}
$MicUri = 'ms-settings:privacy-microphone'
$MicIds = 'SystemSettings_CapabilityAccess_Microphone_SystemGlobal_ToggleSwitch,SystemSettings_CapabilityAccess_Microphone_UserGlobal_ToggleSwitch,SystemSettings_CapabilityAccess_Microphone_ClassicGlobal_ToggleSwitch'
function Eps { try { @([LabAudio]::List()) } catch { @() } }
function DefEp($flow) { Eps | ? { $_.Flow -eq $flow -and $_.Default -and $_.State -eq 1 } | select -First 1 }
function Consent { $c = [ordered]@{}; foreach ($k in $ConsentKeys.Keys) { $c[$k] = "$((Get-ItemProperty $ConsentKeys[$k] -EA 0).Value)" }; $c }
function EpPnp($ep) { "SWD\MMDEVAPI\$($ep.Id)" }

function CheckAudio {
    $r = [ordered]@{ healthy = $false; services = [ordered]@{}; speaker = $null; mic = $null; consent = Consent; disabled_sound_devices = @(); browser_blocks = BrBlocks 'media_stream_mic' }
    foreach ($s in 'AudioEndpointBuilder', 'Audiosrv') { $r.services[$s] = "$((Get-Service $s).Status)" }
    foreach ($f in 'render', 'capture') {
        $e = DefEp $f
        $v = if ($e) { [ordered]@{ id = $e.Id; muted = $e.Muted; volume = [math]::Round($e.Volume, 2) } }
        if ($f -eq 'render') { $r.speaker = $v } else { $r.mic = $v }
    }
    $r.disabled_sound_devices = @(Get-PnpDevice -Class MEDIA -EA 0 | ? { $_.Present -and $_.Problem -eq 22 } | % InstanceId)
    $ok = { param($e) $e -and -not $e.muted -and $e.volume -ge 0.05 }
    $r.healthy = ($r.services.Values -notcontains 'Stopped') -and (& $ok $r.speaker) -and (& $ok $r.mic) -and
        -not ($r.consent.Values -contains 'Deny') -and $r.disabled_sound_devices.Count -eq 0 -and $r.browser_blocks.Count -eq 0
    $r
}

function SnapAudio {
    @{ services = @{ AudioEndpointBuilder = "$((Get-Service AudioEndpointBuilder).StartType)"; Audiosrv = "$((Get-Service Audiosrv).StartType)" }
        endpoints = @(Eps | ? State -eq 1 | % { @{ id = $_.Id; flow = $_.Flow; muted = $_.Muted; volume = $_.Volume } }); browsers = BrSnap audio }
}

function InjectAudio($id) {
    $spk = DefEp render; $mic = DefEp capture
    switch ($id) {
        audio_service_stopped { Set-Service Audiosrv -StartupType Disabled; Stop-Service Audiosrv -Force }
        audio_device_disabled { Disable-PnpDevice -InstanceId (Get-PnpDeviceProperty -InstanceId (EpPnp $spk) -KeyName DEVPKEY_Device_Parent).Data -Confirm:$false }
        speaker_muted { [LabAudio]::SetMute($spk.Id, $true) }
        speaker_volume_zero { [LabAudio]::SetVolume($spk.Id, 0) }
        mic_muted { [LabAudio]::SetMute($mic.Id, $true) }
        mic_volume_zero { [LabAudio]::SetVolume($mic.Id, 0) }
        mic_device_disabled { Disable-PnpDevice -InstanceId (Get-PnpDeviceProperty -InstanceId (EpPnp $mic) -KeyName DEVPKEY_Device_Parent).Data -Confirm:$false }
        mic_privacy_off { $u = Ui $MicUri $MicIds.Split(',')[0] 'Off' }
        mic_desktop_apps_off { $u = Ui $MicUri $MicIds.Split(',')[2] 'Off' }
        { $_ -like 'site_mic_blocked_*' } { BrBlock $id 'media_stream_mic' (Get-Content "$Vault\baseline-audio.json" -Raw | ConvertFrom-Json) }
    }
}

function RestoreAudio($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step services { foreach ($s in 'AudioEndpointBuilder', 'Audiosrv') { Set-Service $s -StartupType $b.services.$s; if ((Get-Service $s).Status -ne 'Running') { Start-Service $s } } }
    Step devices {
        $d = @(Get-PnpDevice -Class MEDIA, AudioEndpoint -EA 0 | ? { $_.Present -and $_.Problem -eq 22 })
        foreach ($x in $d) { Enable-PnpDevice -InstanceId $x.InstanceId -Confirm:$false }
        if ($d) { Start-Sleep 5 }
    }
    Step levels { foreach ($e in $b.endpoints) { [LabAudio]::SetMute($e.id, [bool]$e.muted); [LabAudio]::SetVolume($e.id, [float]$e.volume) } }
    Step consent { if ((Consent).Values -contains 'Deny') { $u = Ui $MicUri $MicIds 'On'; Start-Sleep 2 } }
    Step browser { BrRestore $b $err }
}

# ---------- printer ----------
$LabPrinter = 'Autoheal Lab Printer'
$LabPort = 'C:\autoheal-lab\labprinter.prn'
$LabDriver = 'Microsoft IPP Class Driver'     # inbox, not a "save as file" driver
$PdfPrinter = 'Microsoft Print to PDF'
$WinKey = "Registry::HKU\$Sid\Software\Microsoft\Windows NT\CurrentVersion\Windows"
function UserDefault { "$((Get-ItemProperty $WinKey -EA 0).Device)".Split(',')[0] }
function LabJobs { @(Get-CimInstance Win32_PrintJob -EA 0 | ? { $_.Name -like "$LabPrinter,*" }) }
# Runs as alice over SSH, so this is alice's default (winspool SetDefaultPrinter acts for the calling user;
# Win32_Printer.SetDefaultPrinter answers "Not supported" in the SSH session).
Add-Type -Namespace LabSpool -Name W -MemberDefinition '[DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool SetDefaultPrinter(string name);'
function SetDefault($name) { if (-not [LabSpool.W]::SetDefaultPrinter($name)) { throw "SetDefaultPrinter failed: win32 error $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" } }
function PrinterCall($m) { $rc = (Invoke-CimMethod -InputObject (Get-CimInstance Win32_Printer -Filter "Name='$LabPrinter'") -MethodName $m).ReturnValue; if ($rc) { throw "Win32_Printer.$m rc=$rc" } }

function CheckPrinter {
    $s = Get-Service Spooler
    $r = [ordered]@{ healthy = $false; spooler = "$($s.Status)"; spooler_start = "$($s.StartType)"; lab_printer = $false; paused = $null; offline = $null; jobs = @(); user_default = UserDefault }
    if ($s.Status -ne 'Running') { return $r }
    $p = Get-CimInstance Win32_Printer -Filter "Name='$LabPrinter'" -EA 0
    if ($p) {
        $r.lab_printer = $true
        $r.paused = ((Get-Printer -Name $LabPrinter).PrinterStatus -eq 'Paused')
        $r.offline = [bool]$p.WorkOffline
        $r.jobs = @(LabJobs | % { [ordered]@{ id = $_.JobId; mask = $_.StatusMask; age_s = [int]((Get-Date) - $_.TimeSubmitted).TotalSeconds } })
        $r.healthy = -not $r.paused -and -not $r.offline -and $r.jobs.Count -eq 0 -and $r.user_default -eq $LabPrinter
    } else { $r.healthy = $s.StartType -ne 'Disabled' }
    $r
}

function SnapPrinter { $w = Get-ItemProperty $WinKey -EA 0; @{ spooler = "$((Get-Service Spooler).StartType)"; device = $w.Device; legacy_mode = $w.LegacyDefaultPrinterMode } }

function InjectPrinter($id) {
    if (-not (Get-PrinterPort -Name $LabPort -EA 0)) { Add-PrinterPort -Name $LabPort }
    Add-Printer -Name $LabPrinter -DriverName $LabDriver -PortName $LabPort
    SetDefault $LabPrinter
    switch ($id) {
        spooler_stopped { Set-Service Spooler -StartupType Disabled; Stop-Service Spooler -Force }
        printer_paused { PrinterCall Pause }
        printer_offline { Get-CimInstance Win32_Printer -Filter "Name='$LabPrinter'" | Set-CimInstance -Property @{ WorkOffline = $true } }
        print_job_stuck {
            # The "printer" stops taking data (its port file is held open), so the job sits in Error|Printing for good.
            # (Deleting a queued job's spool file does not work: the spooler silently drops such a job.)
            Set-Content $LabPort ''; StartHog "lock 20 `"$LabPort`""   # read-only exclusive open: the hog runs as a standard user
            'autoheal lab stuck job' | Out-Printer -Name $LabPrinter
            for ($i = 0; $i -lt 20 -and -not (LabJobs | ? { $_.StatusMask -band 2 }); $i++) { Start-Sleep 1 }
            if (-not (LabJobs | ? { $_.StatusMask -band 2 })) { throw 'lab job did not get stuck' }
        }
        default_printer_wrong { SetDefault $PdfPrinter }
    }
}

function RestorePrinter($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step holder { Hogs | Stop-Process -Force }
    Step spooler { Set-Service Spooler -StartupType $b.spooler; if ((Get-Service Spooler).Status -ne 'Running') { Start-Service Spooler; Start-Sleep 2 } }
    Step jobs {
        LabJobs | Remove-CimInstance -EA 0
        for ($i = 0; $i -lt 5 -and (LabJobs); $i++) { Start-Sleep 1 }
        if (LabJobs) {   # a job that is mid-write can hang in Deleting: drop the spool files with the spooler down
            Stop-Service Spooler -Force
            try { Get-ChildItem "$env:SystemRoot\System32\spool\PRINTERS" -Include *.SHD, *.SPL -Recurse | Remove-Item -Force -EA Continue }
            finally { Start-Service Spooler; Start-Sleep 2 }
        }
    }
    Step printer { if (Get-Printer -Name $LabPrinter -EA 0) { Remove-Printer -Name $LabPrinter } }
    Step port { if (Get-PrinterPort -Name $LabPort -EA 0) { Start-Sleep 2; Remove-PrinterPort -Name $LabPort } }
    Step default {
        if ($null -eq $b.device) { Remove-ItemProperty $WinKey -Name Device -EA 0 } else { Set-ItemProperty $WinKey -Name Device -Value $b.device }
        if ($null -ne $b.legacy_mode) { Set-ItemProperty $WinKey -Name LegacyDefaultPrinterMode -Value $b.legacy_mode -Type DWord }
    }
    Remove-Item $LabPort -EA 0
}

# ---------- slow ----------
$HogExe = 'C:\autoheal-lab\autoheal-lab-hog.exe'
$PowerSaver = 'a1841308-3541-4fab-bc81-f71556f20b4a'   # SCHEME_MAX
$TempFiller = "C:\Users\$User\AppData\Local\Temp\autoheal-lab-filler.tmp"
$BinDir = "C:\`$Recycle.Bin\$Sid"
$BinFiller = "$BinDir\`$RAHLAB01.tmp"; $BinInfo = "$BinDir\`$IAHLAB01.tmp"
$GB = 1GB
$ThrMax = 'bc5038f7-23e0-4960-96da-33abaf5935ec'      # PROCTHROTTLEMAX: maximum processor state %
function ActivePlan { ((Get-CimInstance -Namespace root\cimv2\power Win32_PowerPlan | ? IsActive).InstanceID -replace '.*\{(.*)\}.*', '$1').ToLower() }
# Maximum processor state of the active plan, plugged in (ac) and on battery (dc).
function Throttle {
    $t = [ordered]@{ ac = $null; dc = $null }
    Get-CimInstance -Namespace root\cimv2\power Win32_PowerSettingDataIndex -Filter "InstanceID LIKE '%$(ActivePlan)%$ThrMax%'" | % { $t[$(if ($_.InstanceID -match '\\AC\\') { 'ac' } else { 'dc' })] = [int]$_.SettingIndexValue }
    $t
}
function Disk { Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='C:'" }
function DiskLimit($size) { [math]::Max(10 * $GB, 0.05 * $size) }   # same rule as the engine's slow.disk_full
function Hogs { @(Get-Process -EA 0 | ? { $_.Path -eq $HogExe }) }

# CPU% per process over $secs, as a share of the whole machine. Only interactive sessions count (SSH builds run in session 0).
function CpuTop($secs = 3) {
    $a = @{}; Get-Process | ? SessionId -ne 0 | % { try { $a[$_.Id] = $_.TotalProcessorTime.TotalSeconds } catch {} }
    Start-Sleep $secs
    $n = [Environment]::ProcessorCount
    Get-Process | ? { $_.SessionId -ne 0 -and $a.ContainsKey($_.Id) } | % {
        try { [pscustomobject]@{ pid = $_.Id; name = $_.ProcessName; prio = [int]$_.PriorityClass; pct = [math]::Round(100 * ($_.TotalProcessorTime.TotalSeconds - $a[$_.Id]) / $secs / $n, 1) } } catch {}
    } | sort pct -Descending | select -First 3
}

function CheckSlow {
    $os = Get-CimInstance Win32_OperatingSystem; $d = Disk
    $top = @(CpuTop)
    # Normal(32), High(128), RealTime(256), AboveNormal(32768); Idle(64) and BelowNormal(16384) don't slow the user down.
    $hog = $top | ? { $_.pct -ge 50 -and $_.prio -in 32, 128, 256, 32768 } | select -First 1
    $r = [ordered]@{ healthy = $false; power_plan = ActivePlan; max_cpu = Throttle; disk_free_gb = [math]::Round($d.FreeSpace / $GB, 1); disk_limit_gb = [math]::Round((DiskLimit $d.Size) / $GB, 1)
        mem_avail_pct = [math]::Round(100 * $os.FreePhysicalMemory / $os.TotalVisibleMemorySize, 1); cpu_top = $top; cpu_hog = $hog }
    $r.healthy = $r.power_plan -ne $PowerSaver -and $r.max_cpu.ac -ge 100 -and $r.max_cpu.dc -ge 100 -and $d.FreeSpace -ge (DiskLimit $d.Size) -and $r.mem_avail_pct -ge 10 -and -not $hog
    $r
}

function SnapSlow { $t = Throttle; @{ power_plan = ActivePlan; max_cpu_ac = $t.ac; max_cpu_dc = $t.dc } }

# Starts the hog in alice's console session (a real user app), through a throwaway task; cmd's `start` detaches it so the task ends at once.
function StartHog($hogArgs) {
    if (-not (Test-Path $HogExe) -or (Get-Item $HogExe).LastWriteTime -lt (Get-Item "$PSScriptRoot\hog.cs").LastWriteTime) { Stop-Process -Name autoheal-lab-hog -Force -EA 0; Remove-Item $HogExe -EA 0; Add-Type -Path "$PSScriptRoot\hog.cs" -OutputAssembly $HogExe -OutputType WindowsApplication }
    # /NORMAL: tasks run at BelowNormal priority, and a user's runaway app runs at Normal.
    $a = New-ScheduledTaskAction -Execute cmd.exe -Argument "/c start `"`" /NORMAL `"$HogExe`" $hogArgs"
    $p = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName autoheal-lab-hog -Action $a -Principal $p -Force | Out-Null
    try { Start-ScheduledTask autoheal-lab-hog; for ($i = 0; $i -lt 15 -and -not (Hogs); $i++) { Start-Sleep 1 } } finally { Unregister-ScheduledTask autoheal-lab-hog -Confirm:$false }
    if (-not (Hogs)) { throw "hog did not start (is $User logged on at the console?)" }
}

function MaxCpu($ac, $dc) {
    Native powercfg @('/setacvalueindex', 'SCHEME_CURRENT', 'SUB_PROCESSOR', 'PROCTHROTTLEMAX', "$ac")
    Native powercfg @('/setdcvalueindex', 'SCHEME_CURRENT', 'SUB_PROCESSOR', 'PROCTHROTTLEMAX', "$dc")
    Native powercfg @('/setactive', 'SCHEME_CURRENT')   # re-applies the plan so the new values take effect
}

function Filler($path) {
    $d = Disk; $limit = DiskLimit $d.Size; $target = $limit - 10 * $GB
    if ($target -lt 30 * $GB) { throw "disk too small to fill safely (limit $([int]($limit / $GB)) GB)" }
    $bytes = [int64]($d.FreeSpace - $target)
    if ($bytes -le 0) { throw 'disk already below the lab target' }
    Native fsutil @('file', 'createnew', $path, "$bytes")
    (Get-Item $path -Force).LastWriteTime = (Get-Date).AddDays(-30)
}

function InjectSlow($id) {
    switch ($id) {
        cpu_hog { StartHog 'cpu 20' }
        memory_hog {
            $os = Get-CimInstance Win32_OperatingSystem
            $mb = [int][math]::Min($os.FreePhysicalMemory / 1KB - 800, 0.6 * $os.TotalVisibleMemorySize / 1KB)
            if ($mb -lt 1024) { throw "only $mb MB to take, memory already low" }
            StartHog "mem 20 $mb"; Start-Sleep 20   # let it fill
        }
        disk_full_temp { Filler $TempFiller }
        recycle_bin_full {
            if (-not (Test-Path $BinDir)) { New-Item -ItemType Directory $BinDir -Force | Out-Null }
            Filler $BinFiller
            # $I record (format 2): version, size, deletion FILETIME, path length in chars incl. NUL, UTF-16 path.
            $orig = "C:\Users\$User\Documents\autoheal-lab-filler.tmp`0"
            $ms = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter($ms)
            $w.Write([int64]2); $w.Write([int64](Get-Item $BinFiller -Force).Length); $w.Write((Get-Date).AddDays(-30).ToFileTime()); $w.Write([int32]$orig.Length); $w.Write([Text.Encoding]::Unicode.GetBytes($orig))
            [IO.File]::WriteAllBytes($BinInfo, $ms.ToArray())
        }
        power_throttled { MaxCpu 20 20 }
        # This Modern Standby laptop has no SCHEME_MAX: a copy of the active plan under its GUID, made active.
        power_saver_plan { Native powercfg @('/duplicatescheme', (ActivePlan), $PowerSaver); Native powercfg @('/setactive', $PowerSaver) }
    }
}

function RestoreSlow($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step hogs { Hogs | Stop-Process -Force; Start-Sleep 2 }
    Step fillers { Remove-Item $TempFiller, $BinFiller, $BinInfo -Force -EA 0 }
    Step power {
        if ((ActivePlan) -ne $b.power_plan) { Native powercfg @('/setactive', $b.power_plan) }
        if ($b.power_plan -ne $PowerSaver -and (Get-CimInstance -Namespace root\cimv2\power Win32_PowerPlan | ? InstanceID -like "*$PowerSaver*")) { Native powercfg @('/delete', $PowerSaver) }
        $t = Throttle; if ($t.ac -ne $b.max_cpu_ac -or $t.dc -ne $b.max_cpu_dc) { MaxCpu $b.max_cpu_ac $b.max_cpu_dc }
    }
}

# ---------- pointer ----------
# The touchpad is the HID top-level collection Digitizer/Touch Pad (HID_DEVICE_UP:000D_U:0005, what a Precision
# Touchpad exposes) plus its parent (here the I2C HID device ACPI\DELL0A6F, driver hidi2c). Nothing else is touched.
$TpUri = 'ms-settings:devices-touchpad'
$TpSwitch = 'SystemSettings_Input_Touch_EnableTouchPad_ToggleSwitch'
$TpStatus = "Registry::HKU\$Sid\Software\Microsoft\Windows\CurrentVersion\PrecisionTouchPad\Status"
function TpCol { Get-PnpDevice -Class HIDClass -EA 0 | ? { $_.Present -and $_.HardwareID -contains 'HID_DEVICE_UP:000D_U:0005' } | select -First 1 }
function Prop($id, $key) { (Get-PnpDeviceProperty -InstanceId $id -KeyName $key -EA 0).Data }
function SvcKey($svc) { "HKLM:\SYSTEM\CurrentControlSet\Services\$svc" }
# Touchpad state as the signed-in user sees it: SystemParametersInfo(SPI_GETTOUCHPADPARAMETERS) only answers in the user's session.
function TpSpi { & "$PSScriptRoot\runui.ps1" -Script "$PSScriptRoot\tpstate.ps1" -Out (Join-Path $PSScriptRoot 'tp-out.json') | ConvertFrom-Json }

function CheckPointer {
    $r = [ordered]@{ healthy = $false; touchpad = $null; parent = $null; problems = @(); driver_start = $null; setting = "$((Get-ItemProperty $TpStatus -EA 0).Enabled)"; spi = TpSpi }
    $c = TpCol
    if ($c) {
        $r.touchpad = $c.InstanceId; $r.parent = Prop $c.InstanceId DEVPKEY_Device_Parent
        $tree = @($r.parent) + @(Prop $r.parent DEVPKEY_Device_Children)
        $r.problems = @($tree | % { Get-PnpDevice -InstanceId $_ -EA 0 } | ? { [int]$_.Problem -ne 0 } | % { "$($_.InstanceId)=$([int]$_.Problem)" })
        $r.driver_start = (Get-ItemProperty (SvcKey (Prop $r.parent DEVPKEY_Device_Service)) -EA 0).Start
    }
    $r.healthy = [bool]$c -and $r.problems.Count -eq 0 -and $r.driver_start -ne 4 -and $r.spi.present -and $r.spi.enabled -and $r.spi.active
    $r
}

function SnapPointer {
    $c = TpCol; $p = Prop $c.InstanceId DEVPKEY_Device_Parent; $svc = Prop $p DEVPKEY_Device_Service
    @{ touchpad = $c.InstanceId; parent = $p; controller = Prop $p DEVPKEY_Device_Parent; children = @(Prop $p DEVPKEY_Device_Children); service = $svc; start = (Get-ItemProperty (SvcKey $svc)).Start }
}

# Refuses unless the parent is still the baseline touchpad device, none of its children is a keyboard, and its driver
# service drives nothing else (so a disabled service can't take another device down).
function TpGuard($b) {
    $c = TpCol
    if (-not $c -or (Prop $c.InstanceId DEVPKEY_Device_Parent) -ne $b.parent) { throw "touchpad is not the baseline one ($($b.parent))" }
    $kids = @(Prop $b.parent DEVPKEY_Device_Children | % { Get-PnpDevice -InstanceId $_ })
    if ($kids | ? { $_.Class -eq 'Keyboard' }) { throw 'touchpad device also carries a keyboard: refusing' }
    $others = @(Get-CimInstance Win32_PnPEntity -Filter "Service='$($b.service)'" | ? { $_.PNPDeviceID -ne $b.parent })
    if ($others) { throw "service $($b.service) also drives $($others.PNPDeviceID -join ', '): refusing" }
}

function InjectPointer($id) {
    $b = Get-Content "$Vault\baseline-pointer.json" -Raw | ConvertFrom-Json
    TpGuard $b
    switch ($id) {
        touchpad_off { $u = Ui $TpUri $TpSwitch 'Off' }
        touchpad_device_disabled { Disable-PnpDevice -InstanceId $b.parent -Confirm:$false }
        touchpad_driver_broken {
            Set-ItemProperty (SvcKey $b.service) -Name Start -Value 4
            $o = & pnputil.exe /restart-device $b.parent 2>&1   # fails on purpose: the driver can't start
        }
        touchpad_uninstalled { Native pnputil @('/remove-device', $b.parent, '/subtree') }
    }
}

function RestorePointer($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    function Back { Get-PnpDevice -InstanceId $b.parent -EA 0 | ? Present }
    Step driver { if ((Get-ItemProperty (SvcKey $b.service)).Start -ne $b.start) { Set-ItemProperty (SvcKey $b.service) -Name Start -Value $b.start } }
    Step present {
        if (-not (Back)) {
            Native pnputil @('/scan-devices')
            for ($i = 0; $i -lt 15 -and -not (Back); $i++) { Start-Sleep 1 }
            if (-not (Back)) { Native pnputil @('/scan-devices', '/instanceid', $b.controller); Start-Sleep 5 }
        }
    }
    Step enable { $d = @(@($b.parent) + @($b.children) | % { Get-PnpDevice -InstanceId $_ -EA 0 } | ? { $_.Present -and $_.Problem -eq 22 }); foreach ($x in $d) { Enable-PnpDevice -InstanceId $x.InstanceId -Confirm:$false }; if ($d) { Start-Sleep 3 } }
    Step restart { if ((Back) -and [int](Back).Problem -ne 0) { Native pnputil @('/restart-device', $b.parent); Start-Sleep 3 } }
    Step setting { if (-not (TpSpi).enabled) { $u = Ui $TpUri $TpSwitch 'On' } }
}

# ---------- bluetooth ----------
# The adapter is the Bluetooth-class device on its own bus (here the Intel AX1650's Bluetooth function, USB\VID_8087&PID_0029,
# driver BTHUSB); BTH*\ devices are its children (profiles, paired devices). The card's Wi-Fi function is a separate PCI device.
$BtUri = 'ms-settings:bluetooth'
$BtSwitch = 'SystemSettings_Device_BluetoothRadioToggle_ToggleSwitch'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$AsTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | ? { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | select -First 1
function Await($op, [type]$t) { $task = $AsTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(-1) | Out-Null; $task.Result }
[void][Windows.Devices.Radios.Radio, Windows.System.Devices, ContentType = WindowsRuntime]
# The Bluetooth radio (Windows.Devices.Radios, documented; works from SSH and as SYSTEM on this laptop).
function BtRadioObj { (Await ([Windows.Devices.Radios.Radio]::GetRadiosAsync()) ([Collections.Generic.IReadOnlyList[Windows.Devices.Radios.Radio]])) | ? { "$($_.Kind)" -eq 'Bluetooth' } | select -First 1 }
function BtRadio { try { "$((BtRadioObj).State)" } catch { '' } }
function BtAdapter { Get-PnpDevice -Class Bluetooth -EA 0 | ? { $_.Present -and $_.InstanceId -notmatch '^(BTH|SWD\\)' } | select -First 1 }
function WifiDev { $a = Get-NetAdapter -Name $If -EA 0; if ($a) { Get-PnpDevice -InstanceId $a.PnPDeviceID -EA 0 } }

function CheckBluetooth {
    $a = BtAdapter; $s = Get-Service bthserv; $w = WifiDev
    $r = [ordered]@{ healthy = $false; adapter = $a.InstanceId; problem = $null; driver_start = $null; radio = BtRadio; service = "$($s.Status)"; service_start = "$($s.StartType)"
        wifi_problem = $(if ($w) { [int]$w.Problem }); wifi_radio = @(try { [LabWlan]::Radio((WifiGuid)) | % { "$($_.Software)/$($_.Hardware)" } } catch {}) }
    if ($a) { $r.problem = [int]$a.Problem; $r.driver_start = (Get-ItemProperty (SvcKey (Prop $a.InstanceId DEVPKEY_Device_Service)) -EA 0).Start }
    $r.healthy = [bool]$a -and $r.problem -eq 0 -and $r.driver_start -ne 4 -and $r.radio -eq 'On' -and $r.service -eq 'Running'
    $r
}

function SnapBluetooth { @{ adapter = (BtAdapter).InstanceId; bthserv = "$((Get-Service bthserv).StartType)"; wifi = (WifiDev).InstanceId } }

# Refuses unless the adapter is still the baseline one and is not the Wi-Fi device.
function BtGuard($b) {
    $a = BtAdapter
    if (-not $a -or $a.InstanceId -ne $b.adapter) { throw "Bluetooth adapter is not the baseline one ($($b.adapter))" }
    if ($a.InstanceId -eq $b.wifi -or $a.InstanceId -eq (WifiDev).InstanceId) { throw 'Bluetooth adapter is the Wi-Fi device: refusing' }
}

function InjectBluetooth($id) {
    BtGuard (Get-Content "$Vault\baseline-bluetooth.json" -Raw | ConvertFrom-Json)
    switch ($id) {
        bluetooth_off { $u = Ui $BtUri $BtSwitch 'Off' }
        bluetooth_service_stopped { Set-Service bthserv -StartupType Disabled; Stop-Service bthserv -Force }
    }
}

function RestoreBluetooth($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step service {
        if ("$((Get-Service bthserv).StartType)" -ne $b.bthserv) { Set-Service bthserv -StartupType $b.bthserv }
        if ((Get-Service bthserv).Status -ne 'Running') { Start-Service bthserv; Start-Sleep 3 }
        Get-Service BluetoothUserService_* -EA 0 | ? Status -ne 'Running' | Start-Service -EA 0   # stopped with bthserv
    }
    Step radio {
        if ((BtRadio) -ne 'On') { $u = Ui $BtUri $BtSwitch 'On'; Start-Sleep 2 }
        if ((BtRadio) -ne 'On') { $s = Await ((BtRadioObj).SetStateAsync([Windows.Devices.Radios.RadioState]::On)) ([Windows.Devices.Radios.RadioAccessStatus]); Start-Sleep 2 }
    }
}

# ---------- camera ----------
$CamUri = 'ms-settings:privacy-webcam'
$CamIds = 'SystemSettings_CapabilityAccess_Camera_SystemGlobal_ToggleSwitch,SystemSettings_CapabilityAccess_Camera_UserGlobal_ToggleSwitch,SystemSettings_CapabilityAccess_Camera_ClassicGlobal_ToggleSwitch'
$CamStore = 'SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam'
function CamConsent { [ordered]@{ machine = "$((Get-ItemProperty "HKLM:\$CamStore" -EA 0).Value)"; user = "$((Get-ItemProperty "Registry::HKU\$Sid\$CamStore" -EA 0).Value)"; desktop = "$((Get-ItemProperty "Registry::HKU\$Sid\$CamStore\NonPackaged" -EA 0).Value)" } }
function Cams { @(Get-PnpDevice -Class Camera, Image -EA 0 | ? Present) }
# Apps holding the camera now: consent-store entries started and not stopped (what Settings shows as "in use").
function CamUsers {
    @(@(Get-ChildItem "Registry::HKU\$Sid\$CamStore" -EA 0 | ? PSChildName -ne 'NonPackaged') + @(Get-ChildItem "Registry::HKU\$Sid\$CamStore\NonPackaged" -EA 0) |
        ? { $p = Get-ItemProperty $_.PSPath -EA 0; [int64]$p.LastUsedTimeStart -gt 0 -and [int64]$p.LastUsedTimeStop -eq 0 } | % PSChildName)
}
function CheckCamera {
    $r = [ordered]@{ healthy = $false; consent = CamConsent; cameras = @(Cams | % { [ordered]@{ id = $_.InstanceId; name = $_.FriendlyName; class = "$($_.Class)"; problem = [int]$_.Problem } }); in_use = CamUsers; browser_blocks = BrBlocks 'media_stream_camera' }
    $r.healthy = -not ($r.consent.Values -contains 'Deny') -and $r.cameras.Count -gt 0 -and -not ($r.cameras | ? problem -ne 0) -and $r.in_use.Count -eq 0 -and $r.browser_blocks.Count -eq 0
    $r
}
# The video camera: the Camera/Image-class device that is not the infrared (Windows Hello) one. Baseline records it.
# The IR camera can share the video camera's name ("Integrated Webcam" on the lab laptop); it is the one registered
# under KSCATEGORY_SENSOR_CAMERA.
$SensorCams = @(Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\DeviceClasses\{24e552d7-6523-47f7-a647-d3465bf1f5ca}' -EA 0 | % { $_.PSChildName.ToUpper() })
function IsIrCam($d) { $d.FriendlyName -match '\bIR\b|Infrared' -or ($SensorCams -like "##?#$($d.InstanceId.ToUpper() -replace '\\', '#')#*") }
function SnapCamera { $v = @(Cams | ? { -not (IsIrCam $_) }); if ($v.Count -ne 1) { throw "expected one video camera, found $($v.Count)" }; @{ camera = $v[0].InstanceId; all = @(Cams | % InstanceId); browsers = BrSnap camera } }

function InjectCamera($id) {
    $b = Get-Content "$Vault\baseline-camera.json" -Raw | ConvertFrom-Json
    switch ($id) {
        camera_privacy_off { $u = Ui $CamUri $CamIds.Split(',')[0] 'Off' }
        camera_desktop_apps_off { $u = Ui $CamUri $CamIds.Split(',')[2] 'Off' }
        camera_device_disabled { Disable-PnpDevice -InstanceId $b.camera -Confirm:$false }
        { $_ -like 'site_camera_blocked_*' } { BrBlock $id 'media_stream_camera' $b }
        camera_in_use {
            $s = Sess start 'microsoft.windows.camera:'
            for ($i = 0; $i -lt 20 -and -not (CamUsers); $i++) { Start-Sleep 1 }
            if (-not (CamUsers)) { throw 'the Camera app did not take the camera' }
        }
    }
}

function RestoreCamera($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step app { Get-Process WindowsCamera -EA 0 | Stop-Process -Force; Start-Sleep 2 }
    Step device { $d = @($b.all | % { Get-PnpDevice -InstanceId $_ -EA 0 } | ? { $_.Problem -eq 22 }); foreach ($x in $d) { Enable-PnpDevice -InstanceId $x.InstanceId -Confirm:$false }; if ($d) { Start-Sleep 3 } }
    Step consent { if ((CamConsent).Values -contains 'Deny') { $u = Ui $CamUri $CamIds 'On'; Start-Sleep 2 } }
    Step browser { BrRestore $b $err }
}

# ---------- display ----------
# Screen layout and accessibility state only answer in alice's session: session.ps1 through runui.ps1.
function Sess($op, $arg = 'x') { & "$PSScriptRoot\runui.ps1" -Script "$PSScriptRoot\session.ps1" -ScriptArgs "-Op $op -Arg `"$arg`"" -Out (Join-Path $PSScriptRoot 'sess-out.json') | ConvertFrom-Json }
function Brightness { Get-CimInstance -Namespace root\wmi -ClassName WmiMonitorBrightness -EA 0 | ? Active | select -First 1 }
function SetBrightness($level) { Get-CimInstance -Namespace root\wmi -ClassName WmiMonitorBrightnessMethods | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{ Timeout = [uint32]0; Brightness = [byte]$level } | Out-Null }
function CheckDisplay {
    $s = Sess state; $br = Brightness
    $r = [ordered]@{ healthy = $false; screens = $s.screens; brightness = $(if ($br) { [int]$br.CurrentBrightness }) }
    $r.healthy = $s.screens -and $s.screens.rotation -le 1 -and $r.brightness -gt 10
    $r
}
function SnapDisplay { @{ brightness = [int](Brightness).CurrentBrightness } }
function InjectDisplay($id) {
    switch ($id) {
        display_rotated { $s = Sess rotate 2; if (-not $s.ok) { throw "rotate failed: $(Emit $s)" } }
        brightness_low { SetBrightness 0 }
    }
}
function RestoreDisplay($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step rotation { if ((Sess state).screens.rotation -gt 1) { $s = Sess rotate 0; Start-Sleep 2 } }
    Step brightness { if ([int](Brightness).CurrentBrightness -ne $b.brightness) { SetBrightness $b.brightness; Start-Sleep 1 } }
}

# ---------- keyboard ----------
function Helpers { @(Get-Process Narrator, Magnify -EA 0 | ? SessionId -ne 0 | % ProcessName) }
function CheckKeyboard {
    $s = Sess state
    $r = [ordered]@{ healthy = $false; on = @($s.toggles.PSObject.Properties | ? { $_.Value.on } | % Name); helpers = Helpers; hkl = $s.hkl }
    $r.healthy = $null -ne $s.toggles -and $r.on.Count -eq 0 -and $r.helpers.Count -eq 0
    $r
}
function SnapKeyboard { @{ hkl = (Sess state).hkl } }
function InjectKeyboard($id) {
    switch ($id) {
        narrator_on { $s = Sess start "$env:SystemRoot\System32\Narrator.exe"; for ($i = 0; $i -lt 15 -and -not (Get-Process Narrator -EA 0); $i++) { Start-Sleep 1 } }
        magnifier_on { $s = Sess start "$env:SystemRoot\System32\Magnify.exe"; for ($i = 0; $i -lt 15 -and -not (Get-Process Magnify -EA 0); $i++) { Start-Sleep 1 } }
        default { $s = Sess spi "$($id -replace '_on$', ''):on"; if (-not $s.ok) { throw "SPI failed: $(Emit $s)" } }
    }
}
function RestoreKeyboard($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step helpers { Get-Process Narrator, Magnify -EA 0 | Stop-Process -Force; Start-Sleep 1 }
    Step toggles { foreach ($t in @((Sess state).toggles.PSObject.Properties | ? { $_.Value.on } | % Name)) { $s = Sess spi "${t}:off" } }
}

# ---------- driver ----------
# One sound device (MEDIA class, never a network device) that runs on its maker's package while Windows' generic
# hdaudio.inf is offered too. snapshot exports the maker's package to the vault and checks the export before any change.
Add-Type -Path "$PSScriptRoot\driver.cs"
function DrvOf($id) { $p = @{}; Get-PnpDeviceProperty -InstanceId $id -KeyName DEVPKEY_Device_DriverInfPath, DEVPKEY_Device_DriverVersion -EA 0 | % { $p[$_.KeyName] = "$($_.Data)" }; [ordered]@{ inf = $p['DEVPKEY_Device_DriverInfPath'].ToLower(); version = $p['DEVPKEY_Device_DriverVersion'] } }
function CheckDriver {
    $b = Get-Content "$Vault\baseline-driver.json" -Raw -EA 0 | ConvertFrom-Json
    $probs = @(Get-PnpDevice -PresentOnly -Class MEDIA, Camera, Image, Display, Bluetooth -EA 0 | ? { $_.Problem -ne 0 -and $_.InstanceId -notmatch '^(BTH|SWD\\)' } | % { "$($_.InstanceId)=$([int]$_.Problem)" })
    $r = [ordered]@{ healthy = $false; problems = $probs; device = $null; driver = $null }
    if ($b) { $r.device = $b.device; $r.driver = DrvOf $b.device }
    $r.healthy = $probs.Count -eq 0 -and (-not $b -or ($r.driver.inf -eq $b.inf -and $r.driver.version -eq $b.version))
    $r
}
function SnapDriver {
    $dev = Get-PnpDevice -Class MEDIA -PresentOnly -EA 0 | ? { (DrvOf $_.InstanceId).inf -like 'oem*' -and ([LabDriver]::List($_.InstanceId) | ? Inf -eq 'hdaudio.inf') } | select -First 1
    if (-not $dev) { throw 'no sound device with both its maker''s driver and hdaudio.inf' }
    $d = DrvOf $dev.InstanceId; $dir = "$Vault\driver-$($d.inf -replace '\.inf$', '')"
    New-Item -ItemType Directory -Force $dir | Out-Null
    Native pnputil @('/export-driver', $d.inf, $dir)
    if (-not (Get-ChildItem $dir -Filter *.inf -Recurse)) { throw "export of $($d.inf) has no INF" }
    @{ device = $dev.InstanceId; name = $dev.FriendlyName; inf = $d.inf; version = $d.version; vault = $dir; generic = ([LabDriver]::List($dev.InstanceId) | ? Inf -eq 'hdaudio.inf' | select -First 1).Version }
}
function DrvGuard($b) { if ((Get-PnpDevice -InstanceId $b.device).Class -ne 'MEDIA') { throw "$($b.device) is not a sound device: refusing" } }
function InjectDriver($id) {
    $b = Get-Content "$Vault\baseline-driver.json" -Raw | ConvertFrom-Json; DrvGuard $b
    switch ($id) { driver_generic_audio { $null = [LabDriver]::Install($b.device, 'hdaudio.inf', $b.generic); Start-Sleep 5 } }
}
function RestoreDriver($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step driver {
        DrvGuard $b; $d = DrvOf $b.device
        if ($d.inf -ne $b.inf -or $d.version -ne $b.version) {
            if (-not ([LabDriver]::List($b.device) | ? { $_.Inf -eq $b.inf -and $_.Version -eq $b.version })) { Native pnputil @('/add-driver', "$($b.vault)\*.inf", '/subdirs') }
            # The same version can sit in the store twice (oem90 and oem119 on the lab laptop): the baseline INF first.
            $x = [LabDriver]::List($b.device) | ? { $_.Version -eq $b.version -and $_.Inf -like 'oem*' } | sort { $_.Inf -ne $b.inf } | select -First 1
            $null = [LabDriver]::Install($b.device, $x.Inf, $x.Version); Start-Sleep 5
        }
    }
}

# ---------- battery ----------
function BatDev { Get-PnpDevice -Class Battery -EA 0 | ? { $_.Present -and $_.InstanceId -like 'ACPI\PNP0C0A\*' } | select -First 1 }
function CheckBattery {
    $d = BatDev
    $r = [ordered]@{ healthy = $false; device = $d.InstanceId; problem = $(if ($d) { [int]$d.Problem }) }
    $r.healthy = [bool]$d -and $r.problem -eq 0
    $r
}
function SnapBattery { @{ device = (BatDev).InstanceId } }
function BatGuard($b) { $d = BatDev; if (-not $d -or $d.InstanceId -ne $b.device) { throw "battery device is not the baseline one ($($b.device))" } }
function InjectBattery($id) {
    BatGuard (Get-Content "$Vault\baseline-battery.json" -Raw | ConvertFrom-Json)
    switch ($id) { battery_device_disabled { Disable-PnpDevice -InstanceId (BatDev).InstanceId -Confirm:$false } }
}
function RestoreBattery($b, $err) {
    function Step($name, [scriptblock]$sb) { try { & $sb } catch { $err.Add("${name}: $($_.Exception.Message)") } }
    Step device {
        if (-not (Get-PnpDevice -InstanceId $b.device -EA 0 | ? Present)) { Native pnputil @('/scan-devices'); Start-Sleep 5 }
        if ([int](Get-PnpDevice -InstanceId $b.device -EA 0).Problem -eq 22) { Enable-PnpDevice -InstanceId $b.device -Confirm:$false; Start-Sleep 3 }
    }
}

# ---------- dispatch ----------
$CatFn = @{ audio = 'Audio'; printer = 'Printer'; slow = 'Slow'; pointer = 'Pointer'; bluetooth = 'Bluetooth'; camera = 'Camera'; display = 'Display'; keyboard = 'Keyboard'; driver = 'Driver'; battery = 'Battery' }
function CheckCat($cat) { if (-not $CatFn[$cat]) { throw "unknown category '$cat'" }; & "Check$($CatFn[$cat])" }

function SnapshotCat($cat) {
    if (Test-Path $Lock) { throw "LAB_LOCK present ($((Get-Content $Lock) -join ' ')): run restore first" }
    $c = CheckCat $cat
    if (-not $c.healthy) { throw "$cat not healthy, refusing to record it as baseline: $(Emit $c)" }
    $b = & "Snap$($CatFn[$cat])"
    New-Item -ItemType Directory -Force $Vault | Out-Null
    Emit $b | Set-Content "$Vault\baseline-$cat.json"
    [ordered]@{ ok = $true; category = $cat; baseline = $b; check = $c }
}

function InjectCat($id) {
    $cat = CatOf $id
    if (Test-Path $Lock) { throw "LAB_LOCK present: $((Get-Content $Lock) -join ' ')" }
    if (-not (Test-Path "$Vault\baseline-$cat.json")) { throw "no $cat baseline: run snapshot $cat" }
    if (-not (CheckCat $cat).healthy) { throw "$cat not healthy: run restore $cat first" }
    "$id`n$((Get-Date).ToString('o'))" | Set-Content $Lock     # lock first: a half-injected fault still needs restore
    & "Inject$($CatFn[$cat])" $id
    Start-Sleep 3
    [ordered]@{ injected = $id; category = $cat; check = CheckCat $cat }
}

function RestoreCat($cat) {
    $b = Get-Content "$Vault\baseline-$cat.json" -Raw | ConvertFrom-Json
    $err = New-Object Collections.Generic.List[string]
    & "Restore$($CatFn[$cat])" $b $err
    $c = $null
    for ($i = 0; $i -lt 5; $i++) { $c = CheckCat $cat; if ($c.healthy) { break }; Start-Sleep 3 }
    if ($c.healthy) { Remove-Item $Lock -EA 0 }
    [ordered]@{ restored = $c.healthy; category = $cat; lock_removed = $c.healthy; errors = @($err); check = $c }
}
