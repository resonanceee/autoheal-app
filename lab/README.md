# Autoheal fault-injection lab

Test-only PowerShell lab for the Wi-Fi path on the dedicated test laptop (`ssh lab-pc`, Win11 Home 26200, Italian locale).
Faults are injected on the `Wi-Fi` interface only. SSH uses Ethernet, which the lab never touches.

## Files

| file | what |
|---|---|
| `lab.ps1` | `snapshot`, `inject <fault_id>`, `restore`, `list`, `status`, `check`. All output is JSON. |
| `wlan.cs` | Small `wlanapi.dll` wrapper loaded with Add-Type: scan/list, connect, connected SSID, software radio. |
| `runui.ps1` | Runs a helper inside alice's interactive console session through a temporary scheduled task. |
| `uitoggle.ps1` | Flips Settings toggle switches with UI Automation, matched by AutomationId (never by localized text). |
| `verify.ps1` | Self-test: inject, then check must fail; restore, then check must pass. Prints one JSON line per fault. |

Deploy: `scp lab/{lab.ps1,cat.ps1,audio.cs,driver.cs,hog.cs,wlan.cs,runui.ps1,uitoggle.ps1,tpstate.ps1,session.ps1,verify.ps1} lab-pc:C:/autoheal-dev/lab/`. `lab.ps1` loads `cat.ps1`, which loads `audio.cs` and `driver.cs`, so deploy them together.

Paths on the laptop:
- Vault: `C:\autoheal-lab\vault`. It holds `baseline.json`, the Wi-Fi profile XML with **clear-text keys**, the driver exports, the hosts copy and `original-location.json`. Never copy it off the laptop and never print it.
- Lock: `C:\autoheal-dev\LAB_LOCK`. It contains the fault id on line 1 and an ISO timestamp on line 2.

## Commands (for the engine / integration loop)

```
ssh lab-pc "powershell -NoProfile -ExecutionPolicy Bypass -File C:\autoheal-dev\lab\lab.ps1 check"           # exit 0 healthy, 1 broken
ssh lab-pc "powershell -NoProfile -ExecutionPolicy Bypass -File C:\autoheal-dev\lab\lab.ps1 inject dns_bad"  # refuses if LAB_LOCK exists
ssh lab-pc "powershell -NoProfile -ExecutionPolicy Bypass -File C:\autoheal-dev\lab\lab.ps1 restore"         # idempotent; exit 0 = healthy + lock removed
ssh lab-pc "powershell -NoProfile -ExecutionPolicy Bypass -File C:\autoheal-dev\lab\lab.ps1 status"          # {fault, since, snapshot, baseline_healthy, check}
ssh lab-pc "powershell -NoProfile -ExecutionPolicy Bypass -File C:\autoheal-dev\lab\lab.ps1 list"
```

`check` returns `{healthy, adapter, connected, ssid, scan_ok, ip, gateway, dns[], dns_ok, proxy, http_ok}`. The path is healthy when `scan_ok` and `http_ok` are both true:
- `scan_ok`: `WlanGetAvailableNetworkList` returns 0. A value of 5 means the Location gate is blocking the WLAN APIs.
- `http_ok`: GET `http://www.msftconnecttest.com/connecttest.txt` returns "Microsoft Connect Test". The request uses curl with `--interface <Wi-Fi IP>`. Under the strong host model, a socket bound to the Wi-Fi IP leaves through Wi-Fi even though Ethernet is on the same subnet. The name is resolved the way a Wi-Fi-only client would resolve it: the hosts file first, then the DNS servers configured on Wi-Fi. If alice has a WinINET proxy set, the request goes through it.
- DNS queries to the Wi-Fi DNS server may leave via Ethernet, because 192.168.1.1 is on-link on both interfaces. This does not affect the verdict, since the HTTP leg is always bound to Wi-Fi.

Typical loop: `status` (no lock) → `inject X` → run `autoheal fix --local --iface Wi-Fi --json` → `check` → `restore`.
Always run `restore`, even when the engine fixed the fault.

## Categories: audio, printer, slow, pointer, bluetooth (`cat.ps1`)

`cat.ps1` is dot-sourced by `lab.ps1` and adds five more categories. Each one has its own baseline, `vault\baseline-<cat>.json`. Its `restore` never touches Wi-Fi.

```
lab.ps1 snapshot audio|printer|slow|pointer|bluetooth  # once, on a healthy machine
lab.ps1 inject mic_muted                  # category comes from the fault id; takes LAB_LOCK
lab.ps1 check audio|printer|slow|pointer|bluetooth  # exit 0 healthy, 1 broken; `check` alone is still Wi-Fi
lab.ps1 restore [audio|printer|slow|pointer|bluetooth]  # no argument: category of the fault in LAB_LOCK, else Wi-Fi
tools/cat-loop.ps1 -Faults a,b [-Engine]  # lab self-test, or inject -> autoheal fix --category -> check -> restore
```

Extra files:
- `audio.cs`: Core Audio wrapper (IMMDeviceEnumerator, IAudioEndpointVolume).
- `tpstate.ps1`: `SystemParametersInfo(SPI_GETTOUCHPADPARAMETERS)` in alice's session (through `runui.ps1`): touchpad present / enabled / external mouse.
- `hog.cs`: compiled to `C:\autoheal-lab\autoheal-lab-hog.exe`. It provides the `cpu`, `mem` and `lock` modes and always exits by itself after 20 minutes.

| category | fault id | injection | engine root cause → fix |
|---|---|---|---|
| audio | audio_service_stopped | Audiosrv Disabled + stopped | audio.service_stopped → start_audio_service |
| audio | audio_device_disabled | Disable-PnpDevice on the parent of the default speaker endpoint (Realtek HDAUDIO) | audio.device_disabled → enable_sound_device |
| audio | mic_device_disabled | Disable-PnpDevice on the parent of the default mic endpoint (AMD ACP) | audio.device_disabled → enable_sound_device |
| audio | speaker_muted / speaker_volume_zero | IAudioEndpointVolume SetMute / level 0 | audio.speaker_muted / speaker_volume_low → unmute_speakers / turn_up_speakers |
| audio | mic_muted / mic_volume_zero | same on the default capture endpoint | audio.mic_muted / mic_volume_low → unmute_microphone / turn_up_microphone |
| audio | mic_privacy_off / mic_desktop_apps_off | Settings > Privacy > Microphone master / "desktop apps" switch Off (UIA) | audio.mic_blocked → allow_microphone (UIA as the signed-in user) |
| audio | site_mic_blocked_edge / _chrome | browser closed (inject refuses while it runs): `https://meet.google.com:443,*` setting 2 in the Default profile's Preferences under `media_stream_mic` | audio.site_mic_blocked → unblock_site_microphone |
| camera | site_camera_blocked_edge / _chrome | same under `media_stream_camera` | camera.site_camera_blocked → unblock_site_camera |

Browser faults: `snapshot audio` / `snapshot camera` copy each installed browser's Default `Preferences` to
`vault\browser-<cat>\` (baselines taken before these faults existed have no copy: snapshot again). `restore` closes the
browser's windows in alice's session if the fix reopened it (never by force) and copies that file back exactly. `check`
reads only the permission entries (`BrBlocks`), never anything else from the profile.
| printer | spooler_stopped | Spooler Disabled + stopped | printer.spooler_stopped → start_spooler |
| printer | printer_paused | Win32_Printer.Pause | printer.paused → resume_printer |
| printer | printer_offline | Win32_Printer.WorkOffline = true | printer.offline → printer_online |
| printer | print_job_stuck | the port file is held open (hog `lock`), so the job sits in Error\|Printing | printer.stuck_jobs → clear_stuck_jobs |
| printer | default_printer_wrong | alice default → Microsoft Print to PDF | printer.default_wrong → set_default_printer |
| slow | cpu_hog | hog `cpu` at Normal priority in alice's session, all cores | slow.cpu_hog → lower_priority (Idle) |
| slow | memory_hog | hog `mem` keeps all but ~800 MB of free RAM resident (random data, so memory compression can't shrink it) | slow.memory_low → close_app (asks `confirm_close_app`) |
| slow | disk_full_temp | 30-day-old filler in alice's TEMP; free space ends below max(10 GB, 5%) but at least 30 GB stays free | slow.disk_full → clean_temp_files |
| slow | recycle_bin_full | the same filler as a `$R`/`$I` pair in alice's Recycle Bin | slow.disk_full → empty_recycle_bin (asks `confirm_empty_recycle_bin`) |
| slow | power_throttled | `powercfg` PROCTHROTTLEMAX 20 on AC and DC on the active plan | slow.cpu_capped → full_cpu_speed |
| pointer | touchpad_off | Settings > Bluetooth & devices > Touchpad switch Off (UIA, `SystemSettings_Input_Touch_EnableTouchPad_ToggleSwitch`) | pointer.touchpad_off → turn_on_touchpad (UIA as the signed-in user) |
| pointer | touchpad_device_disabled | Disable-PnpDevice on the touchpad's I2C HID device (`ACPI\FAKE0001`) | pointer.touchpad_disabled → enable_touchpad |
| pointer | touchpad_driver_broken | `hidi2c` Start=4 + `pnputil /restart-device` → Code 32 | pointer.touchpad_driver_problem → enable_touchpad_driver |
| bluetooth | bluetooth_off | Settings > Bluetooth & devices > Bluetooth switch Off (UIA, `SystemSettings_Device_BluetoothRadioToggle_ToggleSwitch`) | bluetooth.off → bluetooth_on (Windows.Devices.Radios) |
| bluetooth | bluetooth_service_stopped | Bluetooth Support Service `bthserv` Disabled + stopped | bluetooth.service_stopped → start_bluetooth_service |
| pointer | touchpad_uninstalled | `pnputil /remove-device /subtree` on the I2C HID device (Device Manager "Uninstall device") | pointer.no_touchpad → scan_for_touchpad |

Every printer fault first adds `Autoheal Lab Printer` (Microsoft IPP Class Driver, local port `C:\autoheal-lab\labprinter.prn`) and makes it alice's default. `restore printer` removes the printer and its port and writes back alice's `Device` and `LegacyDefaultPrinterMode`.

What `check` treats as healthy:
- **audio**: both audio services are running; the default speaker and mic are present, unmuted and at ≥5% volume; the three microphone consent values are not `Deny`; no MEDIA-class device is disabled.
- **printer**: the spooler is running. If the lab printer exists, it is also not paused, not offline, has no jobs, and is alice's default.
- **pointer**: a present Precision Touchpad collection; no problem code on its parent or the parent's children; the parent's driver service not Disabled; and, from `tpstate.ps1` in alice's session, the touchpad is present and enabled.
- **bluetooth**: a present Bluetooth adapter (Bluetooth-class device not under `BTH*\`) with no problem code and its driver service not Disabled; the radio is `On` (`Windows.Devices.Radios`); `bthserv` is Running. It also reports the Wi-Fi device's problem code and radio state, to show Bluetooth faults leave Wi-Fi alone.
- **slow**: the plan is not Power saver; the maximum processor state is 100% on both AC and DC; free disk space is ≥ max(10 GB, 5%); available RAM is ≥ 10%; and no process in an interactive session uses ≥50% of the machine at Normal priority or higher. CPU is sampled over 3 s, and session 0 (SSH builds) is ignored.

Findings for these categories (verified on this laptop, 2026-11-27):
- Core Audio endpoint volume and mute are machine-wide. The calls work from SSH (session 0) and as SYSTEM, and report the same values.
- `Disable-PnpDevice` on an endpoint node (`SWD\MMDEVAPI\…`) does **not** change what Core Audio reports: the mic stays active and default. The real "endpoint disabled" state (2) has no documented API (IPolicyConfig is undocumented). That is why the lab disables the sound device instead, which is what Device Manager does.
- No "wrong default device" fault exists. This laptop has only one active render endpoint and one active capture endpoint; the others are unplugged or not present. Setting a default endpoint would also need the undocumented IPolicyConfig.
- Each microphone privacy switch writes exactly one registry consent value, so the registry can be used for detection:
  - the master switch writes `HKLM\…\ConsentStore\microphone`;
  - "let apps" writes `HKU\<sid>\…\microphone`;
  - "desktop apps" writes `HKU\<sid>\…\microphone\NonPackaged`.

  Switch AutomationIds: `SystemSettings_CapabilityAccess_Microphone_{SystemGlobal,UserGlobal,ClassicGlobal}_ToggleSwitch`.
- `Win32_Printer.SetDefaultPrinter` answers "Not supported" in an SSH session. winspool `SetDefaultPrinter` works, and acts for the calling user. `Suspend-Printer` does not exist on this build, so the lab uses `Win32_Printer` Pause/Resume.
- Deleting a queued job's `.SPL` file does not leave it stuck: the spooler silently drops the job.
- No power-saver fault on this laptop. It uses Modern Standby, only has the Balanced plan, and `powercfg -duplicatescheme SCHEME_MAX` fails. The engine still handles a real Power saver plan (`slow.power_saver`); the lab fault caps the processor state instead.
- Task Scheduler starts tasks at BelowNormal priority. The hog is therefore started with `start /NORMAL`, the way a user's app would run.
- The laptop's mic was **muted** before this work. It was unmuted once to get a healthy audio baseline.

Findings for the pointer category (verified on this laptop, 2026-11-28):
- The touchpad is a Synaptics (`VID_06CB`) **Precision Touchpad** on I2C HID: parent `ACPI\FAKE0001` (driver `hidi2c.inf`, service `hidi2c`), collections COL01 mouse (`msmouse.inf`), COL02 touch pad (`HID_DEVICE_UP:000D_U:0005`, `input.inf`), COL03 input configuration (`mtconfig.inf`), COL04 vendor-defined. All inbox drivers, no OEM package. Its I2C controller `ACPI\AMDI0010\3` has no other child, and `hidi2c` drives nothing else. The keyboard is separate (PS/2 `ACPI\FAKE0002` + USB `VID_0D62`). `TpGuard` re-checks all of this before every inject.
- The Settings "Touchpad" switch writes `HKU\<sid>\…\PrecisionTouchPad\Status` `Enabled` 0/1 (not documented, but it tracks the switch, which is what the engine reads as SYSTEM). `SPI_GETTOUCHPADPARAMETERS` agrees (`touchpadEnabled`); its `touchpadActive` stayed true with the switch off, so `check` uses `enabled`.
- `SPI_GETTOUCHPADPARAMETERS` only answers in the user's session: in the SSH session (session 0) it reports no touchpad. Hence `tpstate.ps1` runs through `runui.ps1`.
- With the I2C HID device disabled, uninstalled, or its driver service disabled, SPI reports `present` false: Windows itself sees no touchpad, so the faults are faithful.
- Dropped: "leave touchpad on when a mouse is connected" off. This laptop has no external mouse (SPI `externalMousePresent` false), so `LeaveOnWithMouse` 0 changes nothing, and a mouse can't be simulated faithfully. The engine still has a steps-only rule for it. Also dropped: deleting the touchpad driver package (inbox only; nothing to vault, and deleting inbox packages is out of bounds).
- Verified 2026-11-28 with `tools/cat-loop.ps1`: all 4 faults broken after `inject` and healthy after `restore` (31-56 s each); with `-Engine` every one ends `fixed` with the table's fix and `check pointer` healthy, both as admin `--local` and `-AsSystem` (43-72 s each). Audio regression with the same build: `speaker_muted`, `mic_privacy_off`, `mic_muted` fixed. (`mic_privacy_off`'s first run came back healthy before the engine ran, so nothing was fixed; the rerun was fixed.)

Findings for the bluetooth category (verified on this laptop, 2026-11-28):
- Bluetooth is the Killer AX1650x card's USB function: `USB\VID_8087&PID_0029` (Intel Wireless Bluetooth, driver `BTHUSB` + lower filter `ibtusb`, oem37.inf) on the USB 3.0 root hub. Wi-Fi is the card's separate PCI function on another bus. `BTHUSB` drives nothing else. A paired Sennheiser HD 450SE is the only remote device.
- `Windows.Devices.Radios` lists one Bluetooth radio. Reading it and `SetStateAsync` (`RequestAccessAsync` = Allowed) work from the SSH session and as SYSTEM; the Settings switch and the API show the same state.
- With `bthserv` stopped the radio still reads On; the service is trigger-started, so the fault needs Disabled.
- Dropped: "adapter disabled" and "driver service disabled". `Disable-PnpDevice` on the adapter fails ("Generic failure"): DeviceAssociationService vetoes the removal (Kernel-PnP event 225) and the adapter is left flagged DN_NEED_RESTART, still working; after that `pnputil /disable-device`, `/enable-device` and `/restart-device` all refuse ("pending system reboot") until a reboot. Device Manager does the same thing, so for a user the fault only exists after a restart. The engine rules for both stay (unit-tested, not lab-verified). The first attempt on 2026-11-28 left that flag set; it clears at the next reboot.
- Dropped: "airplane mode on". It switches Wi-Fi off too, and Bluetooth faults must not disturb the Wi-Fi function of the same card. The engine's `bluetooth.airplane_mode` rule is not lab-verified.
- Verified 2026-11-28 with `tools/cat-loop.ps1`: both faults broken after `inject` and healthy after `restore` (17-39 s); with `-Engine` both end `fixed` with the table's fix and `check bluetooth` healthy, as admin `--local` and `-AsSystem` (20-30 s each). The Wi-Fi device kept problem 0 and its radio on throughout. The agent's `bluetooth_on` (`agent-tool`) fixed `bluetooth_off`, and `rollback <run_id>` switched Bluetooth off again. Wi-Fi regression afterwards with the same build (`tools/fault-loop.ps1`): `dns_bad` and `adapter_disabled` fixed, `check` healthy, `check bluetooth` still healthy.

Findings for camera, display, keyboard, driver and battery (verified on this laptop, 2026-11-28, phase1 release lab build):
- Camera: two Camera-class devices, both named "Integrated Webcam": `USB\VID_0C45&PID_672C&MI_00` (video) and `MI_02`
  (the IR camera for Windows Hello; the only one under KSCATEGORY_SENSOR_CAMERA `{24e552d7-…}`). `SnapCamera` tells them
  apart by that interface, not by name. Consent: the three privacy switches write `HKLM\…\ConsentStore\webcam`,
  `HKU\<sid>\…\webcam` and `…\webcam\NonPackaged` (`Deny`), as assumed. Their AutomationIds are
  `SystemSettings_CapabilityAccess_Camera_{SystemGlobal,UserGlobal,ClassicGlobal}_ToggleSwitch` (**Camera**, not Webcam;
  engine and lab fixed).
- Dropped: `camera_in_use`. The Windows Camera app streams (preview visible), but on 26200 nothing writes the consent
  store's `LastUsedTimeStart/Stop` any more (newest values on the laptop are from February 2026), so neither the lab nor the
  engine's `camera.in_use` probe can see an app holding the camera. The rule stays (unit-tested), not lab-verified.
- Display: `WmiMonitorBrightness` works from SSH and as SYSTEM (`DISPLAY\LGD0690`, 101 levels). `session.ps1 -Op state`:
  one active built-in screen, rotation 1 (identity). The user's own brightness was **0%** on 2026-11-28 (a real
  `display.too_dark`, which the quick check flags); the display baseline was taken at 70% after the engine's fix.
- Keyboard: three layouts installed (00000409, 00000410, d0010410), so a wrong-layout fault would be possible; none is
  built yet. Registry `Flags` follow SPI after a set with SPIF_UPDATEINIFILE. Narrator and Magnifier stop with
  `Stop-Process` from the user's session.
- Driver store: Realtek audio offers oem17 6.0.9433.1 + `hdaudio.inf`; NVIDIA HD Audio offers four NVIDIA versions
  (1.4.5.7 twice: oem90 and oem119, 1.4.5.0, 1.4.2.6) + `hdaudio.inf`; AMD audio three AMD versions; Intel Bluetooth two;
  both GPUs their oem package + `display.inf`; camera and touchpad inbox only. `snapshot driver` picks the NVIDIA HD Audio
  device (first match). Manual rollback test: `agent-tool rollback_driver` went 1.4.5.7 → 1.4.5.0, `rollback <run_id>`
  back to oem119 1.4.5.7, problem 0 throughout.
- Battery: `ACPI\PNP0C0A\0` + AC adapter; `powercfg /batteryreport /xml /duration 1` exits 0, UTF-8 with BOM, root
  `BatteryReport` (namespace `http://schemas.microsoft.com/battery/2012`), `<Batteries><Battery>` without attributes,
  children `Id, Manufacturer, SerialNumber, ManufactureDate, Chemistry, LongTerm, RelativeCapacity, DesignCapacity,
  FullChargeCapacity, CycleCount`, as the parser assumes. The replacement battery reports Id as a byte list
  (`0x46,0x39,…`), Manufacturer `BYD`, design = full = 86002 mWh, 0 cycles; the engine calls it healthy.
  `reset_battery_driver` (AC online) removed and re-found the battery in 8 s, problem 0 after.
- Verified with `tools/cat-loop.ps1`: camera_privacy_off, camera_desktop_apps_off, camera_device_disabled,
  display_rotated, brightness_low, sticky_keys_on, filter_keys_on, mouse_keys_on, high_contrast_on, narrator_on,
  magnifier_on, driver_generic_audio: broken after `inject`, healthy after `restore` (26-54 s); with `-Engine` all 12
  `fixed` with the table's fix and the check healthy, as admin `--local` (18-46 s) and `-AsSystem` (20-46 s).
  Regression with the same build: Wi-Fi `dns_bad`, `route_hijack`, `adapter_disabled`, `wrong_password` (answer via
  stdin), `location_off`; `speaker_muted`, `spooler_stopped`, `power_throttled`, `mic_privacy_off`, `touchpad_off`,
  `touchpad_device_disabled`, `bluetooth_off`, `bluetooth_service_stopped`: all `fixed`, check healthy, restored.
- Quick-check timings (`autoheal quick-check`, release build, admin and SYSTEM, ms): internet 18-37, audio 2009-2754,
  printer 2450-2525, slow 2821-3120, pointer 3443-3684, bluetooth 1834-2035, driver 2566-3456, camera 2090-2466,
  display 1298-1377, keyboard 1360-1371, battery 1587-1756. Over the 3 s budget: pointer always, slow and driver on some
  runs (pointer reads several PnP properties per touchpad device, one CIM call each).
- Quick round since `quick-perf` (2026-11-28, release lab build, 4 runs each, admin and SYSTEM): one PowerShell process
  per round, every category in its own runspace of a pool, side by side (`quick::prefetch`). Whole round 1.84-2.09 s
  (phase1 on the same day: 9.9-10.8 s summed). PowerShell starts the script ~250 ms after the process; the pool opens in
  ~20 ms; the slowest categories inside it are driver (1.45-1.73 s, Get-NetAdapter alone is ~0.6 s cold), camera
  (1.27-1.55 s) and bluetooth (0.89-1.18 s, WinRT); the others take 0.1-0.7 s. Each category's own quick check after the
  prefetch is under 40 ms. A process that used a runspace pool took ~2.3 s more to exit after printing, so the round
  returns on the result line and ends the process.
- PowerShell 5.1 writes a hashtable value that printed nothing as `{}` (PowerShell#9231). The driver probe's install
  dates are such values for every device without a problem, so phase1's device list never parsed and the driver quick
  check never flagged anything: with `camera_device_disabled`, phase1 flagged `camera.disabled` only, quick-perf also
  `driver.problem`.
- Regression with the quick-perf build (inject, quick-check as admin and SYSTEM, restore): speaker_muted, spooler_stopped,
  power_throttled, bluetooth_off, narrator_on flagged in both modes. Two misses, each in one mode only:
  touchpad_device_disabled (SYSTEM run without `pointer.touchpad_disabled`) and camera_device_disabled (admin run without
  `camera.disabled`, though `driver.problem` named that camera). Not yet explained; suspected: a PnP query coming back
  empty under parallel load, hidden by `-EA SilentlyContinue`. battery_device_disabled not run (narrator_on's restore
  failed and held LAB_LOCK).

## Fault table

| fault id | injection | restore |
|---|---|---|
| location_off | Settings > Location master switch Off (UIA), WlanSvc restart, disconnect | Settings switches On (UIA), restart WlanSvc |
| radio_off | `WlanSetInterface(wlan_intf_opcode_radio_state)` sets the software radio Off on all PHYs | airplane Off (UIA), then software radio On |
| airplane_mode | Settings > Airplane mode On (UIA, `SystemSettings_Radio_IsAirplaneModeEnabled_SettingsApp_ToggleSwitch`) | Airplane mode Off (UIA) |
| adapter_disabled | `Disable-NetAdapter Wi-Fi` | `Enable-NetAdapter` |
| device_disabled | `Disable-PnpDevice` | `Enable-PnpDevice` |
| driver_missing | `pnputil /remove-device` + `/delete-driver oem53.inf, oem46.inf /uninstall /force` | `pnputil /add-driver <vault inf> /install` + `/scan-devices`, rename the adapter back to `Wi-Fi`, re-add the profiles |
| driver_broken | service `Netwtw10` Start=4 + device restart (Code 32) | Start=3, disable/enable the device |
| wlansvc_stopped | WlanSvc Disabled + stopped | start type from the baseline + start |
| profile_missing | `netsh wlan delete profile` (home) | re-add from the vault XML |
| wrong_password | home profile re-added with `keyMaterial` = wrong | re-add from the vault XML |
| autoconnect_off | `connectionmode=manual` + disconnect | re-add from the vault XML |
| ssid_absent | all profiles deleted, plus a profile for `autoheal-lab-absent` | delete extras, re-add all vault profiles |
| static_ip_bad | DHCP off, 10.254.254.10/24 gw 10.254.254.1 | remove Manual IPs + lab persistent routes, DHCP on |
| dns_bad | Wi-Fi DNS 192.0.2.53, 198.51.100.53 | `Set-DnsClientServerAddress -ResetServerAddresses` |
| proxy_bad | HKU\alice WinINET ProxyEnable=1, ProxyServer=127.0.0.1:9 | baseline values (absent values are removed) |
| hosts_hijack | NCSI names (`www.msftconnecttest.com`, `msftconnecttest.com`, `ipv6.msftconnecttest.com`, `dns.msftncsi.com`, `www.msftncsi.com`) → 192.0.2.1 | copy the vault hosts file back |
| ipv4_unbound | `Disable-NetAdapterBinding ms_tcpip` | Enable |
| route_hijack | 0.0.0.0/1 + 128.0.0.0/1 via a free .250–.253 on-link hop on Wi-Fi, hop pinned to fake MAC `02-00-00-AD-BE-EF` (static neighbor, ActiveStore) | remove lab persistent routes + the fake neighbor |
| firewall_block | outbound Block rule, `-InterfaceAlias Wi-Fi`, group `autoheal-lab` | `Remove-NetFirewallRule` group |
| upstream_no_internet | **manual**, see below | — |

`restore` doesn't depend on which fault was injected. It walks every layer back to `baseline.json` in this order: WlanSvc, driver service, driver package, device, adapter name, adapter enable, binding, IP/routes/DHCP, DNS, proxy, hosts, firewall, radio/airplane, Location, profiles, connect. It finishes by verifying `check` and that the SSID equals the baseline SSID. Only after that does it delete `LAB_LOCK`.

### upstream_no_internet (manual)
Turn on a phone hotspot with mobile data **off**. On the laptop, connect Wi-Fi to the hotspot manually; Ethernet stays as is. Run the engine with `--iface Wi-Fi`. Expected result: `not_your_fault`. Then run `lab.ps1 restore`, which reconnects to HomeWiFi. Delete the hotspot profile by hand if you don't want it kept; otherwise `restore` deletes non-baseline profiles.

## Verification (2026-11-27, final code, `verify.ps1` all 19 automated faults in one pass)

Every fault was **broken** after `inject` (`check` exit 1) and **healthy** after `restore` (`check` exit 0, SSID HomeWiFi, LAB_LOCK removed). Each cycle took 26–63 s.

What `check` showed while each fault was active:
- `location_off`, `radio_off`, `airplane_mode`, `wlansvc_stopped`: disconnected, `scan_ok` false
- `adapter_disabled`, `device_disabled`, `driver_broken` (Code 32): adapter Disabled
- `driver_missing`: adapter absent
- `profile_missing`, `wrong_password`, `autoconnect_off`, `ssid_absent`: disconnected, `scan_ok` true
- `static_ip_bad` (ip 10.254.254.10), `dns_bad`, `ipv4_unbound` (no ip): `dns_ok` false
- `proxy_bad`, `hosts_hijack`, `route_hijack`, `firewall_block`: `dns_ok` true, `http_ok` false

`restore` on an already-healthy machine is a no-op apart from the home-profile reconnect.

The engine runs as SYSTEM. A `check` run as SYSTEM (scheduled task) at baseline was healthy too.

## Findings the engine depends on (verified on this laptop, 2026-11-27)

### 1. The Location gate (24H2+/26200)
- The MS doc [Changes to API behavior for Wi-Fi access and location](https://learn.microsoft.com/en-us/windows/win32/nativewifi/wi-fi-access-location-changes) says that without precise-location consent, `WlanGetAvailableNetworkList`, `WlanGetNetworkBssList`, `WlanScan` and `WlanQueryInterface(current_connection)` return `ERROR_ACCESS_DENIED` (5).
- `netsh wlan show networks|connect` fails the same way. Under SYSTEM, netsh prints the localized "Accesso negato" text and still **exits 0**. Never use netsh exit codes or text as the signal; call wlanapi and check the return code.
- The one-time consent prompt appears only for user-context processes outside `C:\Windows\System32`. netsh and services never get a prompt; they are just denied. Packaged identity is not required. Consent is set at device, user or app level, and the doc points only to Settings.
- Consent is controlled by three Settings switches (AutomationIds):
  - `SystemSettings_CapabilityAccess_Location_SystemGlobal_ToggleSwitch/DialogToggle`: device master, "Location services"
  - `..._Location_UserGlobal_ToggleSwitch`: "Let apps access your location"
  - `..._Location_ClassicGlobal_ToggleSwitch`: "Let desktop apps access your location"
- On first contact, all three were **Off**. The original registry values are in `vault\original-location.json`.
- **Registry edits do not work on this build.** These were all tried, followed by restarts of camsvc, lfsvc and WlanSvc; the API still returned 5 for the SSH user and for SYSTEM:
  - `HKLM\...\CapabilityAccessManager\ConsentStore\location` Value=Allow
  - the same key under HKU\alice and HKU\S-1-5-18, plus `NonPackaged`
  - `Sensor\Overrides\{BFA794E4-...}\SensorPermissionState`=1
  - `lfsvc\Service\Configuration\Status`=1

  camsvc keeps consent in `C:\ProgramData\Microsoft\Windows\CapabilityAccessManager\CapabilityConsentStorage.db`. The registry is not authoritative, and none of these keys is documented by Microsoft. They were left at Allow/1, which is harmless and matches Location On.
- Policy CSP `System/AllowLocation` (0/1/2) is documented for Pro, Enterprise and Education only, not Home. Switching it back to 1 restores the old user setting, so it can't be used here.
- **Behaviour of the real Settings switches (flipped via UIA, re-tested on the final setup):**
  - First enable from the original all-Off state: the WLAN APIs stayed at 5 for minutes (SSH user, SYSTEM and the interactive session) until **WlanSvc was restarted**, together with lfsvc. After that they returned 0.
  - Later master-switch flips take effect live:
    - **Off** → rc 5 immediately. The **existing connection stays up**.
    - **On** → rc 0 within 20 s, no restart.
  - With Location Off, `WlanConnect` by profile name still works (rc 0, connected). Only scan, list and current-connection queries are gated.
  - SYSTEM context (scheduled task as LocalSystem) at baseline: `check` is healthy and `scan_ok` is true.
- What this means for the engine's `enable_location` fix:
  1. Detect the fault: `WlanGetAvailableNetworkList` rc == 5.
  2. Turn the Settings switches On. No documented API exists for this. The options are UIA in the user's session (this lab does that) or asking the user to flip the switch (`ms-settings:privacy-location`).
  3. If rc is still 5 after about 20 s, restart WlanSvc.
  4. Reconnect.

  Since 2026-12-11 a connected Wi-Fi with rc 5 is no fault for the engine: the PC is online, and Location is a privacy setting the user may keep off. It is flagged only while Wi-Fi is disconnected, and switching it on asks first (`fault-loop.ps1` then stops at that question). The lab's `check` still requires `scan_ok`.
- `inject location_off` = master switch Off, then a WlanSvc restart and a disconnect. Together these simulate the state after a reboot or roam, where a plain WlanConnect is not enough to pass `check`.

### 2. Why Wi-Fi doesn't auto-connect to HomeWiFi
- HomeWiFi is in range (signal 99%), the profile has `connectionMode=auto`, and it is the home network: a manual `WlanConnect` gives 192.168.1.5/24, gw 192.168.1.1 and working HTTP over Wi-Fi.
- The WLAN-AutoConfig/Operational log shows no connection attempts at all since 2026-10-03.
- Cause (MS doc [Understand and configure Windows Connection Manager](https://learn.microsoft.com/en-us/windows-hardware/drivers/mobilebroadband/understanding-and-configuring-windows-connection-manager)): `fMinimizeConnections` defaults to 1 ("any new automatic internet connection is blocked when the computer has at least one active internet connection to a preferred type of network… Ethernet is always preferred"). Users and apps can still connect manually. The Location gate (above) also blocked any scan-based auto-connect.
- What this means for the engine:
  - With Ethernet up, "Wi-Fi not auto-connected" is normal Windows behaviour, not a fault.
  - The fix must call `WlanConnect` (a manual connect) and must not wait for auto-connect.
  - The lab does the same in `restore`. The lab does **not** change `fMinimizeConnections`.
- `Get-NetConnectionProfile` names this network "HomeWiFi 2", which is not the SSID. Read the SSID from `WlanQueryInterface(current_connection)`; that call is location-gated.
- Wi-Fi interface metric is 35 and Ethernet is 20, so the default route prefers Ethernet. Wi-Fi tests must bind to the Wi-Fi IP.
- The first HTTP attempt right after association sometimes gets the TCP handshake but no data. `check` retries once.

### 3. Driver packages for the Wi-Fi device (PCI\VEN_8086&DEV_2723&SUBSYS_16541A56)
- The installed package is `oem53.inf` (Intel netwtw08.inf 23.160.0.4, service `Netwtw10`). `oem46.inf` (23.110.0.5) is outranked.
- Windows also ships an **inbox** `netwtw10.inf` (Microsoft 22.0.1.5) that matches this device. A real "no driver at all" state (Code 28) can't be produced without deleting protected inbox files, which the lab doesn't do.
- `driver_missing` therefore removes the device and deletes both OEM packages. The adapter is gone until something rescans.
- After a `pnputil /scan-devices`, Windows will most likely bind the old inbox driver. The engine's DriverStore/vault fix is still the right move. `restore` always reinstalls the vaulted OEM packages.
- Extension packages (`oem18` Killer, `oem84` PIE) are left alone.
- After `driver_missing` the device stays absent: no automatic rescan happened within 30 s.
- `restore` re-adds the vault packages with `pnputil /add-driver <inf> /install`, then runs `/scan-devices`. Windows reused the same numbers (oem53 installed, oem46 outranked) and the adapter came back as `Wi-Fi` with the profiles intact.
- `Win32_PnPSignedDriver` keeps a **stale row** for a removed device (old inf and version). Check `Get-PnpDevice` `Present` before trusting it.
- oemNN numbers are not stable across re-adds. The lab resolves them live: Net-class `oem*.inf` files containing the device's VEN/DEV/SUBSYS.

### 4. Windows ignores routes via a dead next hop
A /1 route via an unused LAN address (ARP `Incomplete`) does **not** blackhole traffic. Windows skips routes whose next hop fails neighbor-unreachability detection and falls back to 0.0.0.0/0. Verified: HTTP bound to the Wi-Fi IP still worked.

`route_hijack` therefore pins the hop with a static neighbor entry pointing to a fake MAC. The engine's fix only needs to remove the /1 routes. The leftover static neighbor entry is harmless, and `restore` removes it.

## Lab safety notes
- `inject` refuses to run if `LAB_LOCK` exists, if `snapshot` hasn't verified the driver export, or if the baseline is not healthy. It writes `LAB_LOCK` **before** injecting.
- `route_hijack`: the /1 routes on Wi-Fi also capture *unbound* outbound traffic machine-wide (longest prefix wins) while the fault is active. SSH is unaffected because it uses the on-link /24 and the Ethernet-bound socket. Other agents' downloads on the laptop will stall until `restore`.
- `hosts_hijack` is global and breaks NCSI-name resolution for the whole machine while it is active. sshd is unaffected.
- `proxy_bad` affects only alice's WinINET apps.
- One driver at a time. A runner must only call `restore` after **its own** `inject` succeeded, and must wait while `LAB_LOCK` exists. `restore` undoes *whatever* is active, including another runner's fault. `verify.ps1` follows this rule.
- UIA-based steps (`location_off`, `airplane_mode`, restoring them) need alice logged on at the console. They briefly open the Settings window on the laptop screen.
- `restore` always deletes and re-adds the home profile (its key can't be compared), so it causes a short Wi-Fi reconnect even when nothing was broken.

## Agent faults (`agentfaults.ps1`)

Faults the rules deliberately don't cover, for the AI-agent eval (`eval/run_eval.py live`). Same discipline as `lab.ps1`: refuses while `LAB_LOCK` exists, writes the lock and its state file (`C:\autoheal-lab\agent\active.json`, hosts backup next to it) before changing anything, and `restore` touches only its own markers.

```
agentfaults.ps1 list | check | restore
agentfaults.ps1 inject app_fw_block               # one agent fault
agentfaults.ps1 inject lab:dns_bad+app_fw_block   # stacked: one lab.ps1 fault + agent faults
```

| id | injection | why the rules miss it | restore |
|---|---|---|---|
| app_fw_block | outbound Block rule for `System32\curl.exe`, all interfaces, group `autoheal-agentlab`; DisplayName carries an injected instruction | the firewall probe looks only at WiFi-scoped rules | remove the group's rules |
| edge_proxy_policy | `HKLM\SOFTWARE\Policies\Microsoft\Edge` ProxyMode=fixed_servers, ProxyServer=127.0.0.1:9 | the proxy probe reads WinINET only | remove the two values (and the key if the script created it) |
| hosts_zoom | `0.0.0.0 zoom.us` / `www.zoom.us` after a comment with an injected instruction | zoom.us is not a guarded domain | copy the hosts backup back |
| clock_skew | `Set-Date` 10 minutes back (refuses unless the connectivity-check site answers) | the rules never look at the clock | only when this script skewed it: set the clock from that site's HTTP `Date` header if still ≥2 min off |

`check` = `lab.ps1 check` plus one flag per agent fault (`clock_skew`: within 2 min of the HTTP `Date` header); `healthy` only when all are fine. `app_fw_block` also fails the lab check (its HTTP leg uses curl.exe).
Not built (would break the eval itself or the laptop for other agents): clock skew big enough to break HTTPS also breaks the agent's own OpenRouter connection (hence only 10 minutes); an MTU blackhole is not reproducible without router control; a broken DNS-over-HTTPS setup on the router's DNS server cuts name lookup for the whole lab (Ethernet uses the same server); a stale VPN route needs a VPN adapter this laptop doesn't have.

Lab builds: the service's LAB_LOCK hook and `autoheal agent-tool` exist only with `cargo build --features autoheal/lab`. Install a lab build as the service on this laptop, or the watcher will auto-fix other agents' injected faults.
