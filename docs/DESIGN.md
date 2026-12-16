# Autoheal — Design (phase 1: Windows, rules-based WiFi)

Goal: any user, any tech literacy, fixes their machine/network problems automatically.
Phase 1 target: offline rules engine diagnoses + auto-fixes **100% of lab WiFi faults** on the test laptop.

## Decisions (settled)

| Area | Decision |
|---|---|
| OS | Windows first. macOS/Linux later milestones. Keep OS-specific code behind `cfg(windows)` modules. |
| Stack | Rust core + Tauri v2 GUI + CLI, one engine. |
| Privilege | Privileged Windows service (LocalSystem) does diagnose/fix. GUI/CLI talk to it over named pipe `\\.\pipe\autoheal` (JSON lines). CLI may also run engine in-process when elevated (`--local`, used for lab tests over SSH). |
| Trigger | User-initiated + service auto-heals on WLAN disconnect / no-internet events (toast). |
| Fix autonomy | Fully automatic. Back up before destructive ops (profiles, drivers) and restore after. Ask user ONLY before reboot, for data the machine can't know (WiFi password), or irreversible data loss (one plain sentence, never code). |
| Rules | Declarative TOML decision tree (`rules/*.toml`) referencing typed Rust probes/fixes. Probes/fixes are the same functions later exposed as agent tools. |
| Drivers | On install, vault known-good network drivers (`pnputil /export-driver`) + reuse DriverStore. Fallback: guide to phone USB tethering. |
| Upstream faults | Pinpoint layer (radio/assoc/DHCP/gateway/DNS/internet), say "not your computer", router power-cycle steps, link/QR to check ISP status on phone. Router control = later. |
| Reporting | Local plain-language report + JSON. Server telemetry later (with auth). |
| UI language | English (base and fallback), Italian, German, Russian; see "Localization". |
| Locale | Test box is Italian-locale Win11 Home 26200. **Never parse localized command output** (netsh/ipconfig text). Use Win32 / WMI-CIM / registry / PowerShell objects. |
| Location gate | Win11 24H2+: WLAN scan/connect APIs return ERROR_ACCESS_DENIED (5) when Location services off — **also for SYSTEM**. Engine must detect this and fix it (it's fault `location_off`). |

### Trigger: the internet watcher (`service.rs` `watch`, every OS)

- **Repair trigger:** every 30 s it checks `online()`. When the internet is down on two checks in a row, it flags
  `internet.down` and runs `os::auto_heal`.
  - Fixed: an `auto_fixed` event, and the flag is cleared.
  - Nothing to fix after all (`auto_heal` None, or a `healthy` result): the flag is cleared.
  - Not fixed: the flag stays with the report's summary, and no new repair for 10 min (`flag::Rest`). The 30 s
    checks go on meanwhile: the first one that finds the internet working clears the flag at once.
- **Advisories are never "the internet isn't working".** A weak or crowded Wi-Fi and two routers in a row
  (`wlan.weak_signal`, `wlan.crowded_channel`, `router.double_nat`) carry `advisory = true`; while the internet works
  they are never the cause, so `Engine::cause` finds nothing and the watcher neither repairs nor flags them (Outcome
  rules, below).
- **Settings the user chose stay theirs.** The rules are marked `maybe_deliberate` for these states, and `auto_heal`
  (`Engine::cause`) then only reports and flags them, without changing anything:
  - Wi-Fi or radio switched off.
  - A proxy someone set (`proxy.dead`).
  - DNS servers typed in by hand: `dns.unreachable` with `maybe_deliberate_if = "manual"`. The probe's evidence
    `manual` comes from the Windows `NameServer` registry value, NetworkManager `ipv4.dns` / `ignore-auto-dns`, or the
    macOS `Setup:` DNS key.
  - The GUI words these flags as a possible problem. A click on the row runs the normal user fix. Wi-Fi is switched
    back on at once (the click is the request); the proxy and DNS typed in ask first (`ask`, below). The router's
    (DHCP) DNS servers are still repaired in the background.
- **Ask before undoing a chosen setting** (rule key `ask`, `Engine::consent`): a rule with an `ask` question whose
  state may be the user's choice (`maybe_deliberate`, after `maybe_deliberate_if`) ends even a user-clicked run with
  `needs_user` `confirm_change_setting` and that question, before any of its fixes runs. A yes to that question, from
  the user asked, runs the fix chain. A no skips that cause and the run goes on to the next one (disk, memory, ...);
  the summary adds "<problem> You chose to keep your setting as it is." to whatever else was fixed (status `fixed`
  when something was, else `failed`; no flag). The no is kept for 30 min in `<data_dir>/pending/kept_setting.json`
  (per user) so the follow-up runs answering the chain's other questions don't ask again; a run without an answer
  forgets it and asks again. Rules that ask: `proxy.dead`, `dns.unreachable` (manual), `slow.power_saver` on every OS,
  macOS `battery.low_power_always`. Not when the click is the request (Wi-Fi / Bluetooth off, a dark screen, Night
  Shift). The agent's `apply_fix` of such a fix only asks (`Rules::ask_before`, `autoheal_agent::gated`); the yes goes
  to the internet rules. The agent's scripts never change a proxy (also a browser's policy), the power plan / mode or
  DNS servers (`psfilter`/`shfilter` `CHOSEN`, blocked even with an undo).
- **Wake grace** (`flag::Wake`): no repair for 2 min after the computer wakes from sleep, and the down counter
  restarts. Sleep is detected when one 30 s nap took more than 45 s on the wall clock (`SystemTime`), because
  `Instant` stops during sleep on macOS and Linux. Checks and flag clearing go on during the grace.
- **One history entry per cause** (`flag::Episode`): while the same offline episode lasts, a watcher run that ends
  with the same `root_cause` and status as the previous one, and left no change applied, has its report deleted. The
  flag keeps the earlier run's id. A different cause or status, an applied change (its undo must stay reachable), or
  the internet coming back saves again.

### Watch mode: a connection that comes and goes (issue #45, `crates/core/src/watch.rs`)

One check sees nothing once a drop is over, so "it comes and goes" is watched instead of ending at "contact your
provider". Offer (rules, no model, `agent::intermittent`): the user's words for it in en/it/de/ru (`comes_and_goes`, with
an internet subject) run the internet rules first and, unless they find or fix something exact (`rules_decide`), end
with `confirm_action` "Shall I watch the connection for a while? Leave the computer on, I'll tell you what drops." (with
"It works right now." in front when the checks passed); the same offer replaces an internet answer that sends the user
to the provider without router or watch evidence, and "Still not working" after internet checks that all passed
(`watch_guard`; once per conversation, reworded when asked twice in a row). The model can offer it too
(`watch_connection`, which asks itself without `agreed`). The yes starts one watch in the service (`watch::start`, the
report is the asking user's): a sample every 5 s for up to 60 min, ended early by two drops that ended or by `watch_stop`
(the GUI's Stop). Per sample, side by side: the Wi-Fi link (macOS CoreWLAN: associated, RSSI, noise, tx rate, channel;
Windows WLAN API: connected, plus quality, BSSID, tx rate where Location consent allows; Linux nmcli: connected, signal,
channel), TCP to the router (53/80/443) and to 1.1.1.1 / 8.8.8.8:443, one DNS lookup to the first DNS server (else the
router), and the router's IGD `GetStatusInfo` / `GetExternalIPAddress` (found once by `router::look`, looked up again
when the router moves or comes back). The route and DNS servers are read again every minute (Windows: one PowerShell
call). Samples are skipped while a repair holds the run lock (`watch::pause`), and the 30 s watcher does not repair while
a watch runs. Classifier (`watch::drops`, tested on scripted timelines `watch::scripted`, also the simulator's `watch`):
runs of two or more bad samples (gaps over 30 s are sleep), plus reconnects between good samples (IGD uptime reset, new
public address). Wi-Fi lost right after a good signal for 40 s or more, or back with a fresh IGD uptime, is the router
restarting itself; else a weak signal before means a weak Wi-Fi, otherwise this computer's Wi-Fi. Router silent while
associated: the router hangs (weak signal: weak Wi-Fi); wired with the route gone for 40 s: a restart. Router fine but no
public address or IGD not Connected: the line. Only DNS: name lookups. A restart within 10 min of a line drop (or with
line trouble in the same run) is "loses its line and restarts" (`watch.line_restarts`, the Vodafone Station of #45).
Result (a History report, `watch_done` event, notification, banner with Details): one plain sentence, the timeline
(local times) as findings, and for router and line causes what to tell the provider with the times; the IGD's last error
only in the details; no BSSID or address. Ask Autoheal answers "what did you find?" from it by rule (`watch_result`).
GUI: `status.watch` / `watch` events show the line ("Watching the connection: 12 of 60 min, no drops so far.") with
Stop. CLI: `autoheal watch --minutes N` runs it in-process and prints each sample.

Router log reader (issue #45, `crates/agent/src/routerlog.rs`): when the watch's answer names the router or its line
and Autoheal can operate the browser (the `ui` A/B group, macOS and Windows), it asks "Shall I read the router's own
log too? It may ask for its password." The yes (`answer_action`, tool `router_log`) opens `router:<gateway>` in Safari or
Edge through the GUI's driver with `read_only`: only links, menu items, tabs and Refresh, never a button, a switch or
typing, and never a link that clears, saves, logs out, restarts, resets or starts a test (`allow::read_only_denied`;
driver test `the_router_log_reader_can_only_move_between_pages_and_read`). A login page ends the run with the #41
password box (`router_password`, the app logs in, the password never reaches the service); the next message continues
the read by rule. Known routers by their page (`model_of`) and their menu path: Vodafone Station "Status & Hilfe" >
"Ereignisprotokoll" (and "DOCSIS-Status" for powers and SNR out of range), FRITZ!Box "System" > "Ereignisse", TIM ZTE
"Gestione & Diagnosi" > "Registro eventi". A deterministic parser keeps only the lines it classifies (DOCSIS T3/T4
time-outs, sync and ranging losses, PPP/WAN/LCP down and up, LOS and optical power, DFS radar, restarts), redacted
(MAC, IP, device and host names, quoted names; `redact`); everything else of the log is never kept or sent. The answer
is one plain sentence (no DOCSIS or T3 in it), what to tell the provider with the log's times, and the redacted lines
in the details. Web pages' date stamps are no longer masked as phone numbers (`outline::DATE`). Not built: routers
without a known menu path (the AI summarising redacted unknown lines), FRITZ!Box TR-064 `GetDeviceLog`.

## Layout

```
crates/core      autoheal-core: probes, fixes, rules engine, journal (undo), report, rules dispatch (no lock)
crates/agent     autoheal-agent: AI agent (depends on core)
crates/cli       autoheal.exe: CLI + the service (`service run|install|uninstall`, watcher, run lock,
                 rules -> agent escalation); depends on core and agent. Protocol in `service.rs`, transports in
                 `service/pipe.rs` (Windows named pipe + SCM) and `service/unix.rs` (Linux socket + systemd).
                 Feature `lab` (lab builds only): LAB_LOCK watcher hook + hidden `agent-tool`. Shipped builds are
                 built without it.
rules/           *.toml decision trees
locales/<locale>/ translations (it, de, ru): messages.toml + rules/ mirroring rules/ (see Localization)
app/             Tauri v2 GUI (talks to the service over the named pipe; Linux: the Unix socket)
lab/             PowerShell fault-injection lab (snapshot/inject/restore), test-only
docs/
tools/build-installer.ps1   Windows installer build (see Installer)
```

## Installer (Windows)

Tauri's NSIS bundle, per-machine (`app/src-tauri/tauri.installer.conf.json`, hooks in `app/src-tauri/windows/hooks.nsh`).
`autoheal.exe` ships as a resource in `Program Files\Autoheal`; the post-install hook runs `autoheal service install`
(copies it to `ProgramData\Autoheal\bin`, secures the data dir, registers + starts the service), then
`vault-drivers --local` when no driver is saved yet. Upgrade = run the new setup: same hook, service stopped, exe
replaced, started; the data dir is kept. Languages: English, Italian, German, Russian (`languages`; NSIS picks the
Windows display language, English otherwise); each has `windows/<Language>.nsh` = Tauri's strings for it plus
Autoheal's `deleteAppData`, `serviceFailed` and `restartToFinish` (`customLanguageFiles` replaces Tauri's whole file). Uninstall: `service uninstall` (also removes a leftover `autoheal-settings`
task), every process run from the install dir or `bin\` (tray app, a console `autoheal.exe`) and the app's WebView2
processes are ended, then `bin\`, `tmp\`, `update\`, the speech model (`%APPDATA%\com.autoheal.app\models`), the installer's
`Software\Autoheal` keys and Windows' tray records of `autoheal-app.exe` are deleted. The user's data (history, Undo
records, sign-in, settings: the data dir, `%APPDATA%`/`%LOCALAPPDATA%\com.autoheal.app`) goes only when the uninstall
page's "Also remove my data" checkbox is ticked, or silently with `uninstall.exe /S /DELETEAPPDATA` (issue #55). A file
still held after 5 s (an antivirus scan) is deleted at the next restart, and a message says a restart finishes the uninstall.

Build on Windows (cargo + `cargo install tauri-cli` only): `pnpm build` in `app/` on a dev machine, copy `app/build`,
then `powershell -File tools\build-installer.ps1 [-Version x.y.z]`. It fails if the service exe contains `LAB_LOCK` or
`autoheal-dev` (a lab build). Signing: set `AUTOHEAL_SIGN_THUMBPRINT` (+ `AUTOHEAL_SIGN_TIMESTAMP_URL`).

## Linux backend (phase 1)

- `crates/core/src/linux/` behind `cfg(target_os = "linux")` (also compiled for tests on any Unix, so its parsers and fixes run in `cargo test` on the Mac). Same engine, journal and JSON contract; rules in `rules/linux/<category>.toml` (same ids where the meaning matches Windows).
- Categories: `internet` (`probes.rs`, `fixes.rs`) plus the registry `linux/categories.rs` (`CATEGORIES`, and per category its module's `RULES`, `PROBES`, `FIXES`, `quick`); one shared `Ctx` (argv runner `Ctx::run`, filesystem root `Ctx::path`, `Ctx::bad` for what the failing probe found). Unknown categories answer `failed` with a plain summary.
- The user at the screen (`linux/session.rs`): the active seat0 session from `loginctl` (Active, local, class user, type x11 or wayland), home from `getent passwd`, DISPLAY/XAUTHORITY/WAYLAND_DISPLAY from the environ of the session scope's processes (logind's `Display` is empty for GDM's X11 sessions). Programs run as that user via `timeout -k 2 10 runuser -u <user> -- env -i HOME USER LOGNAME PATH LC_ALL=C XDG_RUNTIME_DIR=/run/user/<uid> DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/<uid>/bus DISPLAY XAUTHORITY|WAYLAND_DISPLAY <argv>` (no shell; the same argv is journaled as the undo of a change made in the session).
- `slow` (`linux/slow.rs`, `rules/linux/slow.toml`): disk (`df` of / and /home, under 10 GB or 5% free), memory (MemAvailable under 10%; swap thrashing from PSI `full avg10` ≥ 10 or, without PSI, ≥ 2560 pages/s swapped), a program of the screen user at ≥ 50% of the whole machine at nice ≤ 0 (/proc sampled 2 s; desktop processes excluded), power (`powerprofilesctl` power-saver; else a `powersave` governor outside intel_pstate/amd-pstate-epp; a Jetson's nvpmodel mode other than MAXN, report only and never flagged by the quick check). Fixes: `clean_temp_files` (GNU `find -delete`: /tmp regular files unused for 10 days, hidden top-level entries and services' private folders excluded, as root; the user's thumbnail cache as the user; nothing journaled), `empty_trash` (`confirm_empty_trash`, the screen user's own Trash only, `gio trash --empty` in their session), `lower_priority` (every thread of the process to nice 19, each thread's old value journaled), `balanced_power` (`powerprofilesctl set balanced`, undo back to power-saver). Quick check: everything but the Trash walk and swap sampling, CPU over 0.5 s (about 0.7 s on the Jetson).
- `printer` (`linux/printer.rs`, `rules/linux/printer.toml`): CUPS. `systemctl show cups.service|cups.socket -p LoadState,ActiveState,UnitFileState` + `/run/cups/cups.sock` (not installed → `printer.no_cups`, said plainly, never installed as a fix; stopped, or both units disabled → `printer.spooler_stopped`); one `lpstat -t` (C locale keywords: `device for`, `accepting`/`not accepting`, `printer … disabled`, `system default destination`, job lines `Q-N`); a job is stuck when its spool file `/var/spool/cups/dNNNNN-001` is older than 10 min (root only); cups-pdf/file:/dev/null queues are not real printers. Fixes, journaled first: `start_cups` (`systemctl enable --now cups.socket cups.service`; undo disables/stops whichever was disabled/stopped), `resume_printer` (cupsenable / undo cupsdisable), `accept_jobs` (cupsaccept / cupsreject), `clear_stuck_jobs` (`cancel Q-N`, nothing to undo), `set_default_printer` (`lpadmin -d`, only when exactly one real printer exists; undo sets the old default; none before → nothing journaled, CUPS can't clear a default). Quick check: service + jobs. Left out: per-user lpoptions defaults, the Windows "use printer offline" (no CUPS equivalent).
- `battery` (`linux/battery.rs`): sysfs power-supply class (type, scope, present, status, capacity, energy_* µWh or charge_* µAh × voltage_min_design, online, charge_control_end_threshold), the same numbers UPower shows as text; DMI chassis type for laptop vs desktop. Windows' judgements (`winlogic::implausible`, `WORN_PCT`, the 50% not-charging bar) give the same hardware outcomes (`battery.none` never flagged, `not_found`, `unreadable`, `worn`, `not_charging`: steps only). `battery.saver_on` = power-profiles-daemon power-saver while the battery is above 20% → `balanced_power` (slow's fix). Quick check: no health reading (like Windows).
- `driver` (`linux/driver.rs`): unbound PCI devices of classes that need a driver (storage, network, display, multimedia, USB controllers, wireless) and unbound USB interfaces a module exists for (sysfs `driver` link, `modalias` → `modprobe -R`), modules wanted at startup (modules-load.d), loaded = `/sys/module/<m>` or `modules.builtin`, blacklists from the modprobe.d directories (same-name shadowing), the kernel log of this boot (`journalctl -k -b 0 -p warning`, 2000 lines: "Unknown symbol", "disagrees about version" for modules still not loaded), `dkms status` (dkms 2 and 3 formats) and /lib/modules (newer kernel waiting for a restart; info only). Fixes: `unblacklist_module` (only Autoheal's own `/etc/modprobe.d/autoheal-*.conf`, commented out with a file backup; distro and admin files are never edited), `load_module` (`modprobe <m>`, `rmmod` journaled only when it wasn't loaded; a module blocked by someone else's file only after `confirm_load_driver`, and only until the next start), `rescan_hardware` (PCI rescan + `drivers_probe`). Network devices are reported only (`driver.network_problem` → the internet repair); network and NVIDIA/Tegra modules are never loaded or unloaded. "Newer driver available" is the AI-tier hook, as on Windows.
- GNOME settings of the screen user (`display`, `keyboard`, `pointer`): `session::gsettings` (`gsettings list-recursively <schema>` as the user, ~30 ms per call on the Jetson) and `session::set_gsettings` (journals `gsettings set … <old>` as the user, then sets). No per-key change time exists (dconf keeps one file), so accessibility helpers are never treated as "recent".
- `display` (`linux/display.rs`): Mutter `org.gnome.Mutter.DisplayConfig.GetCurrentState` over `gdbus` for both X11 and Wayland (connected monitors; logical monitors with scale and transform): rotated (`fix_rotation`: `xrandr --output … --rotate normal`, undo the old rotation) and a connected monitor no logical monitor uses (built-in panel skipped while the lid is closed; `extend_display`: `xrandr --output … --auto --right-of <first>`, undo `--off`); both fixes X11 only, Wayland gets steps (`ApplyMonitorsConfig` needs the current serial, so no replayable undo). Built-in backlight ≤ 10% (`/sys/class/backlight`; `turn_up_brightness` writes 70% as root, old value backed up, `Undo::File`). External monitor via `ddcutil --brief getvcp 10` only if installed, report only, full check only. `idle-delay` 1–59 s (`longer_screen_blank` to 300 s; 0 = never, and `lock-delay` 0 is GNOME's default: neither flagged). Monitor scale > 2 or `text-scaling-factor` outside 0.75–2 (report). Night Light: `night-light-enabled` and gsd-color's current `Temperature` < 5500 K (`turn_off_night_light`; never flagged by the quick check). Quick check: everything but ddcutil and Night Light (~0.1 s).
- `keyboard` (`linux/keyboard.rs`): input source = front of `mru-sources` (GNOME Shell writes it on every switch; `current` is deprecated and ignored) vs first of `sources`; steps only, because the Shell never re-reads `mru-sources` while running. Helpers: Sticky/Slow/Bounce/Mouse Keys, screen reader, Zoom, High Contrast; `reset_accessibility_toggle` always asks `confirm_accessibility_off` (uid in the question, only for the person at the screen) and journals each key back on. Quick check: input source only (~40 ms).
- `pointer` (`linux/pointer.rs`): touchpads/mice from `/sys/class/input/event*` + udev's `ID_INPUT_TOUCHPAD` / `ID_INPUT_MOUSE` in `/run/udev/data`; `send-events` disabled (when a touchpad exists or no mouse does) or `disabled-on-external-mouse` with both present (`turn_on_touchpad`: set `'enabled'`); X11 `xinput list --long` "This device is disabled" for slave pointers (`enable_pointer_device`: `xinput enable <id>`, undo disable); none found (USB boot-mouse interface without a driver reported separately); `speed` |v| ≥ 0.9 (report). Quick check: setting + devices (~60 ms); "none found" is never flagged (kiosks, headless boxes).
- `audio` (`linux/audio.rs`, `rules/linux/audio.toml`): /proc/asound/cards (no card: steps), the screen user's sound server answering (`pactl -f json info`, or `wpctl status` where pactl isn't installed) and their sound units (`systemctl --user show`: a wanted unit down while its socket is down too; PipeWire's session manager only while PipeWire runs), the default sink (none usable: `no_speaker`; a dummy/null sink or one whose active port is "not available" while a usable one exists: `wrong_output`; muted; any channel's max under 5%), the default source (same, monitors left out), GNOME `org.gnome.desktop.privacy disable-microphone`, browser site permissions. Every read and change runs in the user's session; `pactl` per-channel raw volumes, `wpctl` (mute and volume of the defaults only) as a fallback. Fixes: `restart_sound_service` (`systemctl --user restart` of the down units, or of all wanted ones when the server runs but doesn't answer; not journaled), `choose_speakers` (`pactl set-default-sink`), `unmute_*`, `turn_up_speakers` (50%), `turn_up_microphone` (80%), `allow_microphone` (gsettings), `unblock_site_microphone`; each journals the exact old value as an `Undo::Exec` in the session. Quick check: every probe (about 0.2 s on the Jetson).
- `bluetooth` (`linux/bluetooth.rs`): adapters from /sys/class/bluetooth (none, but a USB interface of class e0/01 that no driver took: `driver_problem`, fix `load_bluetooth_driver` = `modprobe btusb`, undone by `modprobe -r` only if it wasn't loaded), `systemctl show bluetooth.service` (fix: start, or `enable --now` when disabled; undo stop/disable; masked or not installed: steps), the Bluetooth rfkill entries in sysfs (hard: steps; soft with every WiFi entry soft-blocked too: `airplane_mode`; else `off`; WiFi entries are only read), `Powered` of org.bluez.Adapter1 (`busctl --auto-start=no call … Properties Get`: `get-property` ignores `--auto-start=no` and would start a stopped bluetoothd). Fix `bluetooth_on`: unblock the Bluetooth rfkill entries (sysfs), then set `Powered` true if still off, each journaled. Quick check: every probe (about 20 ms).
- `camera` (`linux/camera.rs`): GNOME `disable-camera` first (the only fault on a machine without a camera), V4L2 nodes from /sys/class/video4linux (`v4l2-ctl` not needed), a USB video-control interface (0e/01) with no driver (fix `load_camera_driver` = `modprobe uvcvideo`), the screen user may open a /dev/video node (`test -r -a -w` as the user: group or logind ACL; steps only), programs holding it (`fuser`, report only, not in the quick check), browser site permissions. `camera.missing`, `camera.in_use`, `audio.no_mic` and `bluetooth.no_adapter` are never flagged by the quick check (hardware the computer may not have, or a call in progress).
- Browser site permissions (`linux/browser.rs`, formats shared with Windows in `browsers.rs`): the profiles under the screen user's home (`~/.config/{google-chrome,chromium,microsoft-edge,BraveSoftware/Brave-Browser,vivaldi,opera}`, `~/.mozilla/firefox`, snap `~/snap/chromium/common/chromium`, `~/snap/firefox/common/.mozilla/firefox`), managed policies (`/etc/opt/chrome`, `/etc/chromium`, `/etc/chromium-browser`, `/etc/opt/edge`, `/etc/brave` `policies/managed/*.json`; `/etc/firefox/policies/policies.json`). Running = the lock symlink names a live pid (Chromium `SingletonLock` → `<host>-<pid>` in the user-data dir; Firefox `lock` → `<ip>:+<pid>`). Same confirm flow as Windows: `confirm_close_browser` → SIGTERM (Chromium saves its session and exits; Firefox 122–162 treats SIGTERM like a crash, relying on its 15 s session saves), `confirm_force_close_browser` → SIGKILL, reopened with `systemd-run --user` (`--restore-last-session`; Firefox `resume_session_once`). Files are read as root (FIFOs and devices skipped) but changed only with the profile owner's fsuid/fsgid (setfsuid(2), per thread), so a link in the home can't redirect a root write; `Undo::Browser` restores the same way, only while that browser is closed.
- Data from stable machine-readable sources only, every tool run with `LC_ALL=C`: sysfs (`/sys/class/net`, `/sys/class/rfkill`, PCI), `ip -j`, `nmcli -t` with fixed fields (NM device state numbers, not words), `systemctl show -p` (Key=Value), `nft -j` (`iptables -S` only without nft), `getent ahostsv4`.
- Interface: `--iface`, else the physical interface with the default route, else the first WiFi one. A gateway-less interface while another one carries the default route is a local-only link (`ip.local_only`), never "repaired".
- Network manager: NetworkManager gets the full fix set; systemd-networkd and others get the generic fixes (link, routes, firewall, hosts, proxy) and steps. DNS/HTTP checks bind to the interface's source IP and `SO_BINDTODEVICE` (Linux routes by destination only).
- Service: a root daemon speaking the same JSON lines as the Windows pipe (IPC details below) on the Unix socket `/run/autoheal/autoheal.sock` (mode 0666 in the root-owned 0755 `RuntimeDirectory`). The caller's identity is its uid from `SO_PEERCRED` (stored as text where Windows stores the SID); root sees every user's runs. Same limits as the pipe: 5 s for the request line, 64 KiB per request, 64 connections at once (more wait in the listen backlog), plus a 10 s write timeout so a client that stops reading can't stall events. `sudo autoheal service install` copies the exe to `/usr/local/sbin/autoheal`, writes `/etc/systemd/system/autoheal.service` (`ExecStart=… service run`, `Restart=on-failure`, `RuntimeDirectory=autoheal`), enables and (re)starts it; `uninstall` disables it and removes both files (the data dir stays). Watcher: `internet`; quick checks: every supported category (`quick::categories()`). The AI assistant runs as on Windows (`status.online` true when the internet answers and a key is present or the hosted proxy answers) with the Linux machine `crates/agent/src/linux.rs` (see Agent phase). Optional local key: `/var/lib/autoheal/openrouter.env`, root:root 0600, one line `OPENROUTER_API_KEY=…` (the root service's data dir); without one, the hosted proxy (Agent phase, Provider). Lab builds read `/var/lib/autoheal-lab/LAB_LOCK` like the Windows lab hook, and their watcher repairs only an `allow-watcher <iface>` interface (it only flags otherwise: lab boxes reach SSH over the default-route link).
- CLI: asks the service like on Windows; `--local` runs the engine in-process instead. `diagnose --local` works as a normal user (root-only checks such as the firewall report "needs admin rights" and pass); `fix`/`rollback` need root. Data: `/var/lib/autoheal` (0700) for root, `$XDG_STATE_HOME/autoheal` otherwise, `AUTOHEAL_DATA` overrides.
- GUI: the Tauri app on WebKitGTK, solid window (`window_effect` = `none`), tray through AppIndicator (`libayatana-appindicator3`; GNOME needs the AppIndicator extension, on by default in Ubuntu; tray clicks aren't reported there, so left and right click both open the menu). Rows come from `status.categories` like on every OS (categories the engine doesn't have are left out rather than shown and refused); on Linux the assistant's features (Ask Autoheal, "Still not working", the Settings "Internet" row, the tour's Ask step) show only while `status.online` is true, rather than shown and then refused.
- Undo records: `Undo::Exec` (argv lists run in order), `Undo::File` (backups for /etc/hosts, /etc/environment) and `Undo::Browser` (browser site permissions).
- Lab plan: `lab/README-linux.md` (disposable machine only).

## Background checks and deliberate states (issue #53)

Owner's rule: no background fix for a state the user may have chosen. Owner's decision (16 Dec 2026): such states
are asked about once, at the first scan, and the answers are the user's **baseline**; background checks then flag only
departures from it. The tour's opt-ins (`quick::OPT_IN`: a very dark screen, Bluetooth switched off) keep their own switch.

- **Marking.** A rule marks the state `maybe_deliberate` (or `maybe_deliberate_if = "<evidence key>"`); a rule for a
  setting the organisation made (Group Policy or MDM, a macOS configuration profile, a browser's managed policy, Linux
  `/etc/*/policies`) is `policy = true` (never `fixes`, `Rules::check`; texts end "Your organisation set this. Ask your IT
  department."). Policy rules: `{camera,audio}.browser_*_policy` on all three OSes, Windows `camera.privacy_policy` and
  `audio.mic_privacy_policy` (AppPrivacy `LetAppsAccessCamera` / `LetAppsAccessMicrophone` = 2, Group Policy first,
  then MDM's `PolicyManager\current\device\Privacy`: `winlogic::app_privacy_ps`). Quick checks return these flags marked
  (`Flag::maybe_deliberate`, `Flag::policy`); `quick::background` only drops `NOT_FLAGGED` hardware.
- **Baseline store.** Per user (SID / uid), in their prefs file (`<data_dir>/prefs/<owner>.json`, `baseline`): entries
  `{category, root_cause, title, state (the flag's summary when recorded), decision: keep | fixed | policy, at}`. It
  survives updates and goes with the data folder ("Also remove my data", `--delete-data`, `apt purge`). `null`: none yet.
- **First scan.** `first_scan` lists each possibly deliberate state (summary = the rule's title,
  `evidence.maybe_deliberate`) and each organisation one (`evidence.policy`), and records them in the caller's baseline
  as keep / policy (`prefs::record_scan`), so skipping the question keeps them. The GUI's "On purpose?" card asks per
  item Keep / Fix ("Keep all" above two); Fix runs the category's usual fix (with Undo) and a good result answers
  `choose fixed`. Organisation items are listed read-only under "Locked" with the organisation line.
- **Background.** `quick::deviates`: a real fault always shows; the organisation's never; a possibly deliberate state
  only when the user has a baseline and it doesn't have the state kept (absent, or fixed: mic on in the baseline and muted
  now flags; muted on purpose and still muted doesn't). Applied per user in `Flags::hidden_from` (`Prefs::deviates`);
  the watcher's `internet.down` is never judged by it. The comparison is by rule, not by text, so a reworded rule
  never floods anyone after an update.
- **Update migration.** A subscribed user without a baseline, once the machine's first scan is done (an update from a
  version without baselines, another user of the computer), gets one built silently after the next quick round from
  what is flagged then (all kept, plus their old `dismissed` list): `service::migrate_baselines`,
  `quick::baseline_from`. Before that nothing possibly deliberate shows.
- **Answers later.** Pipe `choose {category, root_cause, decision: keep | fixed | reset}` (organisation entries refused
  with the organisation line); a flag row's keep (`dismiss`) is a keep; Settings "Your choices" lists keep and fixed
  entries with "Ask again" (reset: the state is flagged at the next check while it is there, i.e. asked again).
- **Asked about it.** A click on the category or Ask Autoheal still finds the state and offers the usual fix, except an
  organisation one: the rule has no fix, the agent's prompt says to explain and never offer, a failing `*_policy`
  finding turns off the steps-to-offer check, `app_media_access` reports the AppPrivacy policy before anything else and
  the browser web flow says "Your organisation stops {browser} from using the camera. Ask your IT department."

The health sweep's possibly deliberate items (power saver, a graphics card switched off, transparency and animations)
are left out of the first scan's flags (`health::flags`). An extreme pointer speed (macOS, Linux) is an `advisory`:
under a click on Pointer it is a tip below "working" (its failing check shows as a note, never a red cross), never the
cause. Ask Autoheal still sees the finding, so "my mouse is too fast" gets the speed steps.

Background flag sources: the internet watcher (`internet.down`: no internet is a real fault, even with WiFi switched
off), use detection (Windows: a browser failing to reach the internet while offline: real), and the quick checks below
(every finding id their `quick` can return, audited 16 Dec 2026). D = possibly deliberate, asked at the first scan and
raised only as a departure from the baseline; F = real fault, raised; H = hardware the computer may not have or a normal
state, never raised (`NOT_FLAGGED`); `*_policy` and Windows privacy blocks set by Group Policy / MDM are the
organisation's, never raised.

| Category | Windows | macOS | Linux |
|---|---|---|---|
| audio | F: service_stopped. D: device_disabled, speaker_muted, speaker_volume_low, mic_muted, mic_volume_low, mic_blocked (privacy), browser_mic_off_for_all_sites, site_mic_blocked, browser_mic_policy. H: no_speaker, no_mic | F: no_speaker. D: speaker_muted, speaker_volume_low, mic_muted, mic_volume_low, app_denied, browser_mic_off_for_all_sites, site_mic_blocked, browser_mic_policy. H: no_mic | F: no_sound_card, service_stopped, no_speaker, wrong_output. D: speaker_muted, speaker_volume_low, mic_muted, mic_volume_low, mic_blocked, browser_mic_off_for_all_sites, site_mic_blocked, browser_mic_policy. H: no_mic |
| camera | F: driver_problem. D: disabled, blocked (privacy), browser_camera_off_for_all_sites, site_camera_blocked, browser_camera_policy. H: missing | F: usb_unrecognized. D: app_denied, browser_camera_off_for_all_sites, site_camera_blocked, browser_camera_policy. H: missing | F: driver_problem, no_permission. D: blocked, browser_camera_off_for_all_sites, site_camera_blocked, browser_camera_policy. H: missing |
| pointer | F: touchpad_driver_problem. D: touchpad_disabled, touchpad_off. H: no_touchpad | F: bt_battery_low. D: off_with_mouse, speed_extreme. H: not_found, bt_disconnected | F: mouse_not_working. D: touchpad_off, off_with_mouse, device_disabled. H: not_found |
| bluetooth | F: driver_problem, service_stopped (unless set to Disabled). D: adapter_disabled, off, airplane_mode, radio_hw_off, service_stopped set to Disabled (opt-in: off, airplane_mode, radio_hw_off). H: no_adapter | F: service_stopped, not_responding. D: off (opt-in). H: no_adapter | F: driver_problem, service_stopped (unless disabled at startup, masked or not installed). D: off (rfkill soft block or adapter powered off, KDE and GNOME alike), airplane_mode, radio_hw_off (opt-in), service_stopped when disabled, masked or not installed. H: no_adapter |
| keyboard | D: accessibility_recent | D: accessibility_recent, wrong_layout, zoomed_in | D: wrong_layout |
| display | D: too_dark (opt-in) | F: external_not_detected. D: night_shift, night_shift_scheduled, mirrored, scaling_odd, too_dark (opt-in) | D: rotated, screen_unused, blank_too_soon, scaling_odd, too_dark (opt-in) |
| slow | F: disk_full. D: cpu_capped, power_saver | F: disk_full, memory_low, cpu_hog, too_hot. D: power_saver | F: disk_full, memory_low, swap_thrashing, cpu_hog. D: cpu_powersave, power_saver. H: power_limited |
| printer | F: spooler_stopped, stuck_jobs | F: spooler_stopped, stuck_jobs | F: spooler_stopped, stuck_jobs. H: no_cups |
| driver | F: wifi_problem, recent_broken, problem. D: disabled | F: extension_waiting, kext_blocked. D: extension_disabled | F: network_problem, module_missing, probe_failed, load_failed. D: blacklisted. H: no_driver |
| battery | F: not_found, device_disabled, driver_problem, unreadable, not_charging. D: saver_always. H: none | F: not_found, weak_charger, not_charging. D: charge_held, low_power_always. H: none | F: not_found, not_charging. D: saver_on. H: none |
| health (first scan) | F: the sweep's other items. D: power_saver, gpu_off, effects | same | same |

Rules for states not reached by any quick check today are marked the same way (Windows keyboard accessibility_on and
wrong_layout, display rotated and screen_unused, pointer off_with_mouse; macOS keyboard accessibility_on, repeat_off,
repeat_extreme; Linux keyboard accessibility_on, display night_light and external_dark), so a future quick check can't
raise them either. Tests: `quick::tests::possibly_deliberate_states_are_never_raised_in_the_background`,
`quick::tests::baseline_from_the_current_state_after_an_update`, `service::tests::company_pc_from_the_forum_baseline`
(the forum's company PC), `prefs::tests::baseline_per_user_persisted_and_validated`,
`winlogic::tests::app_privacy_policy_force_deny_only`, gate cases `policy-camera-windows`, `policy-camera-edge-windows`,
`engine::tests::an_extreme_pointer_speed_is_only_a_tip`, `linux::bluetooth::tests::bluetooth_off_on_purpose_is_never_flagged_in_the_background`,
gate cases `teams-chrome-camera-windows`, `mouse-too-fast-macos` (eval/gate/cases/deliberate.json).

## Contract: CLI / IPC result JSON

`autoheal diagnose --category internet --json` and `autoheal fix --category internet --json [--iface Wi-Fi] [--answer wifi_password=...]` print one JSON object:

```json
{
  "run_id": "2026-11-27T15:04:05Z-ab12",
  "category": "internet",
  "status": "fixed | not_your_fault | needs_user | needs_reboot | failed | healthy",
  "summary": "Plain-language sentence for a non-technical user.",
  "root_cause": "wlan.location_off",
  "findings": [
    {"id": "wlan.location_off", "layer": "local|association|ip|dns|upstream",
     "ok": false, "summary": "plain text", "evidence": {}}
  ],
  "actions": [
    {"fix": "enable_location", "status": "applied|failed|rolled_back|skipped",
     "journal_id": "…", "summary": "plain text"}
  ],
  "needs_user": null,
  "steps_for_user": []
}
```

`findings` of a `fix` result are the state **after** the repair (the last check; it walks every probe when the run ends `fixed` or `healthy`). A finding whose check failed before the repair carries `"before_ok": false` (omitted otherwise, and always in `diagnose` results); when it passes now, its `summary` is the rule's past-tense `resolved` line, e.g. `{"id": "bluetooth.on", "ok": true, "before_ok": false, "summary": "Bluetooth was switched off · switched back on"}`. GUI and history: ✗ for `ok: false` (present tense: still wrong), green ✓ for resolved ones (listed right after the problems), ✓ for the rest.

Outcome rules: `not_your_fault` needs the rule's positive evidence (`requires`: ok findings in the same check, e.g. WiFi connected + an address + the router answers for `internet.unreachable`), and never follows a repair of this computer that stayed in place; those runs end `failed` and the summary says what was changed first ("I switched WiFi back on. …"). Right after a fix, a cause whose rule has a `wait` line (WiFi re-joining, DHCP, router, DNS, internet) is re-checked every 2 s for up to 30 s before it counts, with one progress line ("Waiting for WiFi to reconnect…").

Advisory rules (`advisory = true`: may slow the internet but never stop it, a weak or crowded Wi-Fi, two routers in a row, in all three OSes' internet rules; on Linux also `internet.nm_check_blocked`: NetworkManager's own check, `nmcli -t networking connectivity`, says limited or portal while Autoheal's internet check passes, which is GNOME's "?" on the network icon on networks that block Ubuntu's check URL; a real sign-in page, a 3xx with `Location` on Autoheal's check URL, is `internet.captive_portal_url` and names the address): their finding doesn't stop the walk. While the rule's `requires` hold (`internet.ok`: the internet works) it is never the cause: a run that fixed something stays `fixed`, one that found nothing stays `healthy`, and each advisory goes into `tips` (its `problem`, then its `steps`; before the `healthy_tips` in a healthy run). When the internet doesn't work, an advisory is the cause only when the walk finds no other (then its own `status`, `needs_user` for the Wi-Fi ones).

GUI status: the health card and the tray icon derive only from the current flags (`status.flagged` + `flagged`/`cleared` events) and a run in progress: OK (green) / fixing (blue) / noticed N problems (amber). A finished run's outcome stays on its result screen, in the chat and in history (green for fixed, neutral grey otherwise; never amber). Tray left click opens the window and focuses the first flagged row; the menu is right click only.

`tips` (left out when empty): a `healthy` result's steps for when it still doesn't work although nothing is wrong (headphones that won't connect), from the rules' `healthy_tips`, after what advisory rules found (a `fixed` result carries those too); `summary` is then the rules' one short line (`healthy`, no full stop: "Bluetooth is on and working"). Every rules file on all three OSes has both, translated (i18n tests). GUI: the short line is the result's heading and the tips fold under it as numbered steps (`Tips.svelte`, label per category: "Still can't connect a device?"), with "Still not working" (the assistant, when online) under them; a `fixed` result's tips fold the same way under "What I did" (its heading stays the category's fixed line); the same in the chat card and History; the PDF lists them as steps, the CLI as "Still not working?" with numbers. The assistant's own results carry none.

`os_limit: true` (left out when false): the `steps_for_user` are the user's because the OS lets no app do them (a security limit, not hardware or a choice), so the GUI can say so next to them. Set from the root cause's rule (`os_limit` in rules/; every macOS rule that ends with the user says true or false: true for Bluetooth power, connecting a Bluetooth device, an app's camera or microphone permission, approving or re-enabling system extensions and drivers, and the trackpad and mouse settings only System Settings applies), or by the assistant's `finish` (and on a Mac when a call app lacks its camera or microphone permission). Windows and Linux rules leave it unset.

`summary` is one short line for the chat: one sentence when Autoheal fixed it, changed something or offers to (a `confirm_*` question; then `summary` is the question itself and is never cut), two otherwise (a closing question or the follow-up line stays). `Report::fit` (`crates/core/src/lib.rs`, applied when a report is saved and to every `fix` result the service sends) moves what doesn't fit into `details` (left out when empty): the explanation (cause, what was checked, technical detail), shown only in History, the saved report and its PDF. The GUI shows a quiet "Details" link that opens the History entry. Same split for the assistant's answers (`finish` has `summary` and `details`) and for rule texts.

`steps_reason` (left out without steps): why the `steps_for_user` are the user's: `physical` (hands: plug, press, charge), `credentials` (a password or account only they have), `user_choice` (a preference that is theirs: only in a preference request), `os_forbids` (a limit the OS really sets: `caps::OS_LIMITS`, macOS privacy permissions and device software approval, Bluetooth power on a Mac, Safari's settings, GNOME's active keyboard layout; `os_limit` is then true) or `no_tool`. Steps are the exception: see "Ask, then do it" under Agent phase.

`needs_user` example: `{"kind": "wifi_password", "ssid": "Home", "prompt": "Type the WiFi password for Home"}`. GUI shows prompt, resends with `answer`. A choice carries `options` (`choose_printer`: "Which printer do you want to use?", the installed printers' names): the GUI shows one button per option and the answer is that name; the Windows printer rules make it the signed-in user's default (and turn off "Let Windows manage my default printer"), only for that user, only when it is one of the options they were offered. Only real printers count (virtual ones by port or driver: Print to PDF, XPS, OneNote, Fax). The check asks by itself only when the default printer is off (`printer.off`) or none of the real ones (`printer.no_default`); while the default works it ends `healthy`, and the `printer.default` finding's `evidence.choices` lets the GUI offer "Use a different printer", which runs the check with `answer: {"choose_printer": ""}` (an empty answer asks the question). The AI asks it with the typed tool `choose_default_printer`. CLI: `--answer wifi_password=-` reads the value from a line of stdin (keeps it out of the process list).

IPC (named pipe, JSON lines): request `{"id":1,"method":"diagnose|fix|report|rollback","params":{...}}`, streamed progress `{"id":1,"progress":{"step":"Checking WiFi radio","pct":20}}` (`pct` only when there is a real percentage: probes yes, fix steps and agent steps no), final `{"id":1,"result":<object above>}`.

IPC details (agreed with GUI, `app/src-tauri/src/pipe.rs`):
- Pipe accepts multiple concurrent clients (one connection per request + one long-lived event connection).
- `status` `{}` → `{"online": bool, "assistant": "ready"|"offline"|"unreachable"|"limit_reached"|"update_required"|"invite_required"|"code_disabled"|"not_set_up", "limit": {"summary"}|null, "flagged": [{"category", "root_cause", "title", "summary", "run_id"?, "maybe_deliberate"?, "in_use"?}, …], "categories": ["internet", …], "version": "0.1.0", "build": "668a2ba-20261129…"|null}` (first call; detects service + gates free-text box). `assistant` = why the assistant can't run (the GUI says so; `limit.summary` is the sentence for `limit_reached`, "You've used this month's 50 questions. They reset on 2026-12-01.", which the GUI shows in place of its offline text; `update_required`: the proxy refuses this version, and the GUI shows only "Update required"). `version` = the service's (workspace) version, `build` = the id tools/build-macos.sh gives the service and the app it builds (null in other builds); the macOS app sets the service up again when it is missing, older than the app (or has no version: an older service), or another build, so a new app dragged over the old one updates its helper even at the same version. `categories` = what this OS's engine has rules for (`autoheal_core::quick::categories()`: `internet` + the OS registry `<os>::categories::CATEGORIES`; Windows all eleven, Linux `internet`, `slow` so far); the GUI shows exactly the main rows in that list, in its fixed order (Internet, Slow computer, Sound, Printer, Trackpad or mouse, Bluetooth), numbered 1-N, and keeps its old per-OS choice when the field is missing (an older service). `online` = the AI assistant can run: the internet answers and either an OpenRouter key is present or the hosted proxy answers with questions left this month. `flagged` = every problem noticed in the background and not fixed yet that the caller hasn't hidden (`dismiss`), oldest first, `[]` when none (in memory only, `crates/cli/src/flag.rs`): a set keyed by (`category`, `root_cause`), a newer report for the same key replaces the old one. `run_id` only on a watcher flag whose repair didn't fix it. `maybe_deliberate: true` (left out when false) when its rule says the state may be the user's choice (`maybe_deliberate` in rules/: WiFi or Bluetooth switched off, the opt-in low brightness); the GUI then words it as a possible problem (row reason, health card, tray tooltip). GUI: a flag for one of the six main rows turns that row yellow in place with `summary` as its reason (several rows can be yellow); a flag for any other category (`driver`, `camera`, …) adds a temporary row above the list with `title` and `summary`, which runs `fix` for that category.
- Flag `in_use: true` (field omitted otherwise): raised because something tried to use what doesn't work, not by a state check; quick-check rounds never clear it, its source does when the condition ends. Source (3) below.
- Flag sources: (3) use detection (Windows, `autoheal_core::usedetect` + `win/dnswatch.rs`): while the watcher finds the computer offline, a real-time ETW session on Microsoft-Windows-DNS-Client (stopped while online); the first failed lookup (event 3008, status not 0/87/9003/9501/9701) by a web browser (`browsers::BROWSERS` exe) in a user session flags `internet` / `internet.tried_offline` ("{browser} can't reach the internet"), once per offline episode; cleared when the watcher finds the internet working again (or any internet `fix` ends fixed/healthy). Lab builds: a `use-offline` line in LAB_LOCK counts as offline for it, and `AUTOHEAL_LAB_WATCH=1` runs the watcher on an `AUTOHEAL_PIPE` dev pipe. (1) the internet watcher (`internet` / `internet.down`, see Trigger); (2) quick checks: `autoheal_core::quick::quick_check(category) -> Vec<Flag{category, root_cause, title, summary}>`, read-only and cheap, never fixing. The service runs one round over `internet` + every rules category when a GUI subscribes, then every 5 min while at least one GUI is subscribed (not while `LAB_LOCK` exists): categories one after another, each given 3 s; one that timed out sits out the next round (and every round while its check is still stuck). A check doesn't look while a repair holds the run lock. After each category's check its flags are reconciled: problems no longer found are `cleared`, new or changed ones `flagged` (a watcher flag with a `run_id` stays).
- `fix` params: `{"category", "text"?, "answer"?: {"<needs_user.kind>": "..."}, "escalate"?: true, "run_id"?, "conversation_id"?}` e.g. `{"wifi_password": "..."}`. `escalate: true` = the user says it is still broken.
- Escalation: `freeform` (+ `text`) goes to the agent's intake. Other categories run the rules first; when they end `failed`, or `escalate` is set (and the result is not a question), the agent gets the rules report, if `online`. Otherwise the rules result comes back unchanged. Not while answering a question (`answer` present). The agent's result carries an extra `agent` object (`steps`, `cost`, `secs`, `escalated`, `stopped`).
- "Still not working" (`escalate: true` + `run_id`, any category; the GUI sends `category: "freeform"` and the user's earlier `text`, if any): the service loads that run's saved report (its own copy, only one the caller may see; else the error "No report found…") and the fix model starts from it: no intake, no rules run again. Its input spells out "Autoheal already checked: … It changed: … The user says it's still not working."; when every check passed it is told to look beyond them (browser/app/site level), and `run_rules` for that same category is refused. Without the assistant (`online` false) the result is `failed` with a plain explanation and nothing changes; the GUI shows the same explanation without calling.
- Conversations (`conversation_id`, 1-64 of `[A-Za-z0-9_-]`): Ask Autoheal sends one per chat thread (a new one for a problem typed on the home screen and for "Still not working" from a result screen). The service keeps, per (caller SID, id), in memory only (`autoheal_agent::convo::Store`): each turn's user words, the run's category, status, `run_id`, summary, steps, findings (id, ok, resolved, summary; no evidence) and actions. Bounds: 6 turns, 32 conversations (least recently used dropped), forgotten after 30 min without a turn, the transcript the models get at most 8000 characters (oldest turns left out). Never kept: an `answer` value (only "the user answered"; yes/no for `confirm_*`), and text after "password/pin/… is|:|=" or token-like strings is replaced by `[hidden]`. A follow-up (`convo::same_problem`): the new message names no subject (`agent::subjects`) or one the conversation was about → the same problem: the intake is skipped and the fix model gets the transcript and the latest message ("the user is continuing the same conversation; answer their latest message in that context", re-check only what it makes relevant). It names only other subjects → a new problem: the normal intake (rules first), with the transcript as background.
- `forget` params `{"conversation_id"}` → `{"forgotten": bool}`: drops that conversation of the caller (per SID, like the store) at once; idempotent (`false` when there was none), never waits for a running fix. The GUI sends it for every conversation of the session on "New chat", when the window is closed (hidden to the tray) while no chat run is going, and when the app quits.
- `report_problem` params `{"run_ids", "conversation_id"?, "messages"?, "comment", "send"}` → without `send` the exact body for the proxy's `POST /v1/report` (the GUI's "Report a problem" dialog shows it under "What is sent"): `{conv, comment, meta: {os, lang, version, build}, messages, runs}`, the caller's saved reports of `run_ids` (at most 10, newest last, without `user`) and the chat's messages (at most 30), redacted like telemetry (`telemetry::redact`) except the comment (1000 characters, typed in plain view), oldest runs left out above 95 KB (`runs_left_out`). With `send: true` it posts that body with the device pass or session (registering one if there is none): `{"id"}` or `{"error": "rate_limited" | "unreachable"}`. Independent of `share_chats`: the user sends it. Answered at once, never waits for a running fix. Entry points: Ask Autoheal's heading (that conversation's runs and messages) and each History entry (that run).
- `prefs` params `{}` → the caller's preferences `{"auto_brightness": bool, "dismissed": [{"category", "root_cause", "title"}, …], "share_chats": bool, "warn_bluetooth": bool}`; `{"set": {"auto_brightness": true}}` changes them (unknown or mistyped fields, and `dismissed`, are an error) and answers the prefs in force. Kept per caller (SID / uid) in `<data_dir>/prefs/<sid>.json` (`crates/cli/src/prefs.rs`); default off. `auto_brightness` (automatic brightening): the quick rounds look for `display.too_dark` (otherwise in the OSes' `NOT_FLAGGED`: 0% brightness is readable on some panels and can be a choice) while a GUI of a user who turned it on is subscribed (`quick::OPT_IN`; flagged at 10% or less, as the display check). Apart from the rounds, `service::auto_brightness` reads the brightness every `quick::BRIGHTNESS_EVERY` (10 s on macOS: one `corebrightnessdiag status-info` as the console user, ~15 ms of CPU; Linux: sysfs, no process; Windows: 5 min, every read is a PowerShell WMI run) while the user at the screen (`quick::screen_user`: the console user's uid, Windows the console SID) is one of them, so a screen dimmed to 0 is brightened within ~30 s. It acts only below 2% (`quick::AUTO_BELOW`: effectively off; a user who likes it dim but visible is left alone) and only up to 15% (`quick::AUTO_TO`: low but readable, above the 10% line so the run's after-check passes and no round flags it again): `quick::auto_fix` runs the display category's fix with the answer `auto` (the fix the user clicks still sets 70%) only when its diagnosis finds exactly `display.too_dark`, as that user's run (journaled, in their history, undoable), clears the flag and pushes `auto_fixed` to that user's GUIs only (banner, notification). Never for another user: someone else at the screen, or nobody, leaves it a flag. A try that didn't brighten it (already at the floor, a screen that can't be changed, another display cause) isn't repeated until a read sees the screen bright again (`flag::Brighten`); it stays a flag the user can click. A repair already running: tried at the next read. An opt-in flag shows only to the users who turned it on (`Flags::hidden_from`). Besides this, only the internet watcher repairs on its own. A change starts a quick round at once. The GUI asks in the tour ("Brighten the screen automatically when it's very dark?", default off) and has a switch in Settings; both are left out when the service answers no `prefs`. `warn_bluetooth` (issue #25, default off, also for existing installs): Bluetooth switched off (`quick::BLUETOOTH_OFF`: `bluetooth.off`, `bluetooth.airplane_mode`, `bluetooth.radio_hw_off`, in every OS's `NOT_FLAGGED`) is flagged by the quick rounds only for a user who turned it on; never switched on unasked. The Bluetooth button, Ask Autoheal and their offers find it either way. The tour asks ("Warn you when Bluetooth is off?", default no) when the service answers the field and the computer has the Bluetooth row; Settings has the switch under the brightness one.
- `redeem` params `{"code"}` → `{"ok": true}` or `{"error": "invalid_code"|"code_disabled"|"code_full"|"unreachable"}`. Beta: Ask Autoheal through the hosted proxy is invite only (the hosted service is a separate program, not in this repository); `status.assistant` is `invite_required` or `code_disabled` while this computer has no active code, and the chat then shows only "Enter your invite code" with a field. This posts the code to `/v1/redeem` with the device pass (`provider::post_with_pass`); after `ok` the GUI asks `status` again and the chat works. With an own OpenRouter key none of this applies.
- `first_scan` `{}` → the first scan's report, or `{"skipped": true}`. Once per machine (`<data_dir>/first-scan.done`, written after the report is saved), and only while History is empty, so an update never starts one. Read-only, rules only (no AI): the quick checks of every category in `status.categories` (Windows prefetch, 3 s per category), flagged like a quick round, saved as one History entry with category `first_scan` (the first scan's marker): status `failed` with one finding per problem (`evidence`: `{"category", "maybe_deliberate"}`) and the summary "Autoheal checked your computer and found 3 things.", or `healthy` ("...Everything looks fine."). GUI: asked the first time the service answers `status` (also while the tour is open); the home screen shows the one line with "Fix them?" Yes/No and Details (its History entry); Yes runs the usual `fix` of each category with a problem that isn't `maybe_deliberate`, one after another, stopping at a result that isn't fixed or fine. The #7 health sweep joins it in `service::first_scan` once it exists.
- `dismiss` / `undismiss` params `{"category", "root_cause"}` → the caller's prefs: hide one background flag from this user, or show it again. Strict input: a category this OS has, a root cause of 1-64 `[a-z0-9_.]`; `dismiss` only for a flag up right now ("That problem isn't showing any more." otherwise). A possible problem (`maybe_deliberate`) is dismissed **for good**: added to `dismissed` in the caller's prefs (title kept for Settings, at most 64 entries), and it stays hidden when it clears and comes back, until the user shows it again. Not cleared automatically: the user chose that state, and deliberate states come and go (power saver on battery, WiFi off on a plane) without ever becoming a problem, so a dismissal that lapsed with each episode would nag again every time. A true problem, and `internet.down` even when possibly deliberate (one key for every cause of being offline, so hiding it for good would hide a real outage), is hidden **for now**: in memory, per user, until that flag clears (fixed, no longer found, or a service restart); when it comes back it shows again. Either way the service leaves it out of that user's `status.flagged` and `flagged` events (`cleared` and other events go to everyone), so their health card and tray ignore it; other users signed in keep their own lists. Flags themselves are unchanged and shared: a click on the category still diagnoses and fixes as usual, and a fixed run clears the flag. GUI (issue #22): two buttons under every flagged row's text, main and temporary: "Fix" (the row's usual check; when its result can go on to Ask Autoheal's own offer, `assist`: Bluetooth on through System Settings, an app's microphone or camera through `app_media_access`, it opens Ask Autoheal on that Yes/No at once, `lib/flagrow.ts`) and "I did this on purpose" (dismissed for good) or "Not now" (hidden for now), the second left out when `prefs` has no `dismissed`; the GUI asks for `prefs` again on the first `status` or `flagged` event that reaches the service after it had none, since the service may come up after the window), then a short inline note with Undo (`undismiss`) for 10 s; Settings lists `dismissed` under "Dismissed problems" (hidden when empty) with "Show again".
- Stop = close the connection. The stopped run's result and saved report carry `"stopped": true` (omitted otherwise) with status `failed`; history labels it "Stopped", and a run whose changes were all undone later "Undone", both neutral. The service watches the requesting connection during a `fix`; when it drops, the run stops at its next safe point (between fixes / agent steps) and everything that request changed is rolled back through the journal (the saved report shows `rolled_back`).
- A `confirm_*` answer other than yes skips that fix (`skipped`, "You chose to …") and the summary says so; for the agent's `confirm_data_loss` nothing runs and the result says the files were left alone.
- `rollback` params: `{"run_id"}` → the updated result object (actions `rolled_back`; a summary note when some could not be undone).
- `report` params `{}` → array of result objects, newest first. GUI parses date from `run_id` prefix `YYYY-MM-DDTHH:MM:SSZ-…`.
- Events: client sends `{"id":0,"method":"subscribe"}`, service pushes `{"event":"auto_fixed","result":{…}}` (the watcher's repair, to everyone; automatic brightening, to that user only), `{"event":"flagged","category","root_cause","title","summary","run_id"?,"maybe_deliberate"?,"in_use"?}` (one flag, added or replaced: a quick check found it, use detection saw an attempt, or the watcher noticed the internet down, before it repairs and again with the report's summary when the repair didn't fix it) and `{"event":"cleared","category","root_cause"?}` (without `root_cause`: every flag of that category; sent when the watcher fixed it, any `fix` of that category ended fixed/healthy, or a check no longer finds it). A subscriber gets no `flagged` event for a problem its user hid (`dismiss`).
- Phone to computer link (issue #42, `crates/cli/src/service/link.rs`; macOS and Windows): while an account session exists the service polls `GET /v1/link/pending` every 10 s (one request at a time; after errors 20 s doubling to 5 min; no request while signed out). An open request pushes `{"event":"phone_link","id","platform":"ios"|"android","model"}` each poll until the GUI reports a state for it; with no GUI subscribed the app is started for the console user first (macOS `open -b com.autoheal.app`, Windows a task in the user's session). A request no longer open pushes `{"event":"phone_link_closed","id"}`: the phone closes it itself (`POST /v1/link/{id}` `{"state":"failed"}`) when its sheet closes or no computer opened it within 30 s, else the proxy's 10 min expiry does. `phone_check` params `{}` → the agent's `run_rules phone` result plus `phone`: none | seen | read (runs that read no phone are removed from History: the GUI asks every 3 s while it waits). `link_report` params `{id, state: opened|phone_seen|checking|done|failed, summary?, findings?}` → `POST /v1/link/{id}`; `{"ok":true}` or `{"error": code}` ("closed": expired or the phone gave up).
- Errors: `{"id":1,"error":"plain text"}`.
- Language: every request may carry `params.locale` (BCP 47 or POSIX, e.g. `"it-IT"`; `subscribe` too). The service
  answers in it: progress `step`s, the result's `summary`, findings' and actions' `summary`, `needs_user.prompt`,
  `steps_for_user`, `tips`, flags' `title`/`summary`, `error`s, and pushed events per subscriber. Unknown or missing: English.
  Reports are made and saved in English and rendered on the way out, so `report` (history) shows rule and code texts in
  the caller's current language; the AI's own sentences stay in the language they were written in. Ids, statuses,
  `root_cause`, `kind` and evidence never change. The GUI sends the user's choice (Tauri `set_locale`, added to every
  request and the subscription by `app/src-tauri/src/pipe.rs`). `fix` also hands it to the agent (Agent phase).
- Categories other than `internet` (`slow`, `audio`, `printer`, `pointer`, `bluetooth`, `driver`, `camera`, `display`, `keyboard`, `battery`, `freeform`) must be accepted. All but `freeform` have their own rules (`rules/<category>.toml`, lab faults in `lab/cat.ps1`); `driver`, `camera`, `display`, `keyboard` and `battery` are not GUI tiles, the GUI shows them as rows when the quick check flags them. `freeform` without the assistant answers `status: failed` with a plain summary, one failed finding saying why, and `steps_for_user`.
- Quick check per rules category (`win::categories::quick_check`, behind `quick::quick_check`): the module's `quick(ctx)` (read-only; no fix, no question, nothing saved, no helper in the user's session); each failing finding that has a rule becomes one flag: `title` = the rule's short title ("Your camera is turned off"), `summary` = the rule's one-sentence problem. Internet keeps the single `internet.down` flag. audio, bluetooth, pointer and camera read all their probes' data in one PowerShell run (`ps_batch`; Core Audio mute/volume in-process): service, disabled device, muted / volume 0 speakers and microphone, microphone and camera privacy switches, Bluetooth adapter / service / radio off (also by airplane mode), touchpad device and Settings switch; audio and camera also read the browsers' site permissions (files read directly). Others: printer spooler + stuck jobs, slow disk + power plan, driver problem codes, display brightness, keyboard helpers that went on recently. Left out: what needs the user's session (rotation, displays, keyboard language), CPU sampling, memory, a camera in use, offline printers, the generic-driver check (every device's driver list), long-standing accessibility helpers, and hardware the computer may simply not have (no touchpad, Bluetooth, camera, speakers or microphone). No pipe method: lab/CLI only, `autoheal quick-check [--category c]` runs it in-process and prints each category's flags and milliseconds.
- `needs_user.kind` starting with `confirm_` (`confirm_close_app`, `confirm_empty_recycle_bin`, `confirm_accessibility_off`, `confirm_change_setting`; the assistant's `confirm_data_loss`, `confirm_allow_site_media`, `confirm_printer_mode` and `confirm_action`, the offer of one registered repair) is a yes/no question before data loss, before switching off something the user may need, or before undoing a setting they may have chosen: the GUI shows the prompt with Yes/No and resends `{"answer": {"<kind>": "yes"}}` on Yes. The service stores each question it asks (`<data_dir>\pending\<kind>.json`, with the asking user's SID); a yes approves only that exact question from that user, once (the agent's `confirm_data_loss`: only the same sentence). Closing a program and emptying the Recycle Bin act only on the console user's processes / bin, and only when that user asked.
- Per user: the service records the pipe client's SID with each run (`user` in the saved report; impersonation after the request line; Linux: the socket peer's uid). `report` and `rollback` see only the caller's runs and the service's own (auto-heal); elevated administrators (Linux: root) see all.
- A request line must arrive within 5 s of connecting, or the connection is closed; at most 64 connections at once.
- `recover_search` / `recover_restore` (Windows only; pipe callers only, the local CLI is refused): see "Recover a
  deleted file" below.

## Recover a deleted file (Windows, `crates/core/src/win/recover.rs`, pure parts in `crates/core/src/recover.rs`)

"I emptied the Recycle Bin and it was the wrong file" (or a whole folder, names inside unknown). Search is read-only;
a restore copies one file or folder; nothing is ever moved, renamed or deleted in the user's folders (Undo deletes
only the copy).
- `recover_search` params `{query, folder?}` → `{results: [{id, kind, name, from, source, when, modified?, size,
  files?}], disk,
  drive, onedrive, onedrive_business, google_drive, dropbox, file_history, restore_points, truncated}`.
  - `query`: 1-100 characters of the file or folder name, no `\ / : ? " < > |` or control characters (`*` dropped; match =
    name contains, any case). `folder`: `desktop` | `documents` | `downloads` | `pictures` (the user's real folders,
    User Shell Folders of their hive) or an absolute path; resolved (junctions followed) and it must lie inside the
    caller's profile, unless the caller is an elevated administrator. None = the whole profile (AppData,
    `node_modules` and `.git` skipped) plus every item of the user's Recycle Bin.
  - Sources, for the caller's SID only: the Recycle Bin (`<drive>:\$Recycle.Bin\<SID>\$I*` on every local NTFS
    volume: version 1/2 `$I` layout, `$R*` = the data, a file or a whole deleted folder; inside a deleted folder whose
    own name doesn't match, its matching files and subfolders are listed where they were); the volume shadow copies of the searched folder's
    drive (`Win32_ShadowCopy` DeviceObject + the path without its drive; restore points and Previous Versions; a
    copy identical to the live file, same size and change time, is left out; the same file in several copies is
    listed once, from the newest); File History (`<LocalAppData>\Microsoft\Windows\FileHistory\Configuration\
    Config1.xml` `<TargetUrl>`, then `…\Data\<drive letter>\<path>`; version names `name (YYYY_MM_DD HH_MM_SS UTC).ext`;
    `file_history` = `on` | `off` | `unreachable` when the target can't be reached); Dropbox's `.dropbox.cache` in
    each folder named by `info.json` (LocalAppData or AppData).
  - Never followed: links, junctions, reparse points. Budget: 45 s, 500 000 folder entries, 200 results;
    `truncated` when cut short. The GUI's Stop closes the connection, which stops the walk.
  - `when`: the restore point's creation, the deletion time, File History's version time, or the cache file's time
    (UTC). Results newest first.
  - Folders (`kind: "folder"`, not from the Dropbox cache): a folder whose name matches and that is gone now (a
    restore point or File History folder with no live folder at that path; a `$R` folder in the bin) is one result
    with `files` (count) and `size` (total), counted within the same budget; the matching files inside it are not
    listed again. A matching folder that still exists is walked as before (deleted files in it are listed). File
    History counts the newest version of each file; its folder `when` is the newest version inside.
- `recover_points` params `{folder?}` → `{points: [{source: "restore_point", when} …, {source: "file_history"}],
  file_history}`: the earlier copies "what's missing" can compare with (restore points of that folder's drive, newest
  first; File History when it is on).
- `recover_missing` params `{folder?, source, when?}` → `{results, truncated}`: "what's missing here", for when the
  user doesn't know the names. The top-level entries of that folder in the restore point (`when` must equal one
  `points` gives) or in File History, minus the names the folder has now (any case; File History versions of a file
  are one item, the newest); files and folders, folders with `files` and `size`. Same budget, links never followed;
  results are restorable like search results (`Store` keeps a caller's last search and last missing list
  separately, so one doesn't cancel the other's ids).
  - `disk`: `MSFT_Partition.DiskNumber` of that drive → `MSFT_PhysicalDisk` `DeviceId` → MediaType 3 `hdd`, 4/5
    `ssd`, else `unknown`. `onedrive`: the user's Desktop, Documents or Pictures (or the searched folder) is inside a
    OneDrive account's `UserFolder` (`HKU\<SID>\Software\Microsoft\OneDrive\Accounts\*`; `Business*` =
    `onedrive_business`). `google_drive`: DriveFS installed for the user. The GUI uses these for the empty state
    (SSD: recovery very unlikely, File History for next time; HDD: `winfr` steps to another drive; the cloud bins).
  - Results are kept per caller SID for 10 minutes (`recover::Store`, in memory); ids are opaque and good only for
    that caller.
- `recover_restore` params `{id}` → `{path, run_id}`: under the run lock, with the caller's session token
  (`WTSQueryUserToken` of the session whose user is the caller; refused when they aren't signed in): their Desktop
  from `SHGetKnownFolderPath(FOLDERID_Desktop, token)`, then, impersonating them, `Desktop\Recovered by Autoheal\`
  and the file there with `create_new` (" (2)", " (3)", … on a clash). Writing as the user makes the copy theirs
  (owner and inherited ACL) and means a junction they planted can only lead where they may write anyway. The source
  is read as SYSTEM. The undo (`Undo::UserFile {user, path}`: delete that file as that user, then the folder if
  empty) is journaled before any data is copied. A history report (category `recover`, status `fixed`, one applied
  action `recover_copy`) makes it show in History, and `rollback` = Undo.
- A folder (`recover_restore` of a `kind: "folder"` result): listed again as SYSTEM (`recover::plan`: subfolders and
  files, links skipped, names differing only in case once; File History: the newest version of each file under its
  own name; 120 s / 2 000 000 entries, else "too big"), then `Desktop\Recovered by Autoheal\<name>` (or `<name> (2)`…)
  is created as the user, the undo journaled with the exact list (`Undo::UserTree {user, path, files, dirs}`,
  relative paths), and every folder and file created as the user (`create_new`: nothing is ever written over) with
  the source's change times (folders after their contents: `FILE_WRITE_ATTRIBUTES` + `FILE_FLAG_BACKUP_SEMANTICS`).
  Progress `{step: "Copied N of M files", pct}` at the start and a few times a second. Undo deletes exactly those
  files, then those folders only when empty: anything the user added since stays.
  - Stop (the client hangs up) or a failure removes what this copy made (only what it made, never a file that was
    there first) and answers "Stopped. Autoheal removed the partial copy." Removed rather than kept as partial: the
    source (restore point, bin, File History) is untouched by the copy, so trying again loses nothing, while a half
    folder looks like the whole one and the user may rely on it or clean up the source believing they have it all.
- Lab test (2026-11-29): see `lab/README.md` "Recover a deleted file".

## Localization (`crates/core/src/i18n.rs`)

- English is the base: code and `rules/` are written in it, reports are saved in it, and anything without a
  translation stays English. The service renders on the way out (`i18n::localize`, `i18n::tr`), so probes and fixes
  never see a locale and history follows the user's current language.
- One folder per language (a new language = new files; build.rs embeds whatever is there):
  `locales/<l>/messages.toml` = `language` (English name, for the AI), `[messages]` (texts built in code, keyed by the
  English template with `{name}`/`{0}` placeholders), `[words]` (names put into sentences, and `"{a} and {b}"` for
  lists), `[subjects]` (the agent's routing words); `locales/<l>/rules/<path>.toml` = the texts of `rules/<path>.toml`
  by rule id (`healthy`, `healthy_tips`, `[rule."<id>"]` title/problem/fixed/resolved/wait/steps).
- Matching: a text is translated whole (exact, or a template whose placeholders take the rest; values are translated
  too when known), else by the longest known runs of sentences (summaries join several). Plural forms: a table of
  CLDR categories (`one`, `few`, `many`, `other`), picked by the first numeric placeholder with `intl_pluralrules`.
- Sentences are built whole in code (no "is/are" or "it/them" pieces), so each one has its own translation.
- GUI: `app/src/lib/i18n/<l>.ts`, typed by `en.ts` (a missing key fails `pnpm check`); `strings.svelte.ts` holds the
  reactive `t`, the language list and the choice (webview localStorage `autoheal.locale`; until chosen, the first of
  `navigator.languages` Autoheal has, else English). The first tour step and Settings pick it; it switches in place,
  then `set_locale` and a fresh `status`/history so the service's texts follow. Counts use `Intl.PluralRules`
  (`i18n/plural.ts`), dates `toLocaleString(t.locale)`.
- Tests (`i18n/tests.rs`): every English rule text has every locale's translation with the same placeholders and
  steps; every user-facing literal in crates/{core,agent,cli} (a lexer + heuristic, minus model prompts and files
  listed as internal) has a `[messages]` entry with the same placeholders and every plural form the language needs;
  no stale entries; `[words]` complete. `AUTOHEAL_I18N_DUMP=<file>` lists what is missing. Status of the translations:
  `TRANSLATION_STATUS.md`.

## Contract: lab fault IDs

Lab (`lab/lab.ps1`) and engine share these IDs. `expected` = what engine must report.

| fault id | injection idea | expected engine outcome |
|---|---|---|
| location_off | Location master switch off | root_cause wlan.location_off, fixed |
| radio_off | WiFi software radio off | fixed |
| airplane_mode | airplane mode on | fixed |
| adapter_disabled | Disable-NetAdapter Wi-Fi | fixed |
| device_disabled | Disable-PnpDevice (Device Manager) | fixed |
| driver_missing | remove device + driver package | fixed (from vault/DriverStore) |
| driver_broken | driver service disabled / device error code | fixed |
| wlansvc_stopped | WlanSvc stopped + disabled | fixed |
| profile_missing | delete saved profile | needs_user wifi_password → fixed with --answer |
| wrong_password | profile with wrong key | needs_user wifi_password → fixed with --answer |
| autoconnect_off | profile connectionMode manual + disconnected | fixed |
| ssid_absent | only profile is for non-existent SSID | not_your_fault / needs_user (network not in range) |
| static_ip_bad | bogus static IPv4 on Wi-Fi | fixed (back to DHCP) |
| dns_bad | unreachable DNS servers on Wi-Fi | fixed |
| proxy_bad | WinINET proxy → dead port (user hive) | fixed |
| hosts_hijack | hosts entries for probe domains | fixed (backup kept) |
| ipv4_unbound | Disable-NetAdapterBinding ms_tcpip on Wi-Fi | fixed |
| route_hijack | 0.0.0.0/1 + 128.0.0.0/1 via dead hop on Wi-Fi | fixed |
| firewall_block | outbound block rule scoped to Wi-Fi | fixed |
| upstream_no_internet | manual (phone hotspot, mobile data off) | not_your_fault |

## Lab safety

- SSH to laptop rides **Ethernet** (`ssh lab-pc`, 192.168.1.3). Never touch the Ethernet adapter. Engine in lab mode probes only `Wi-Fi` (`--iface Wi-Fi`) and ignores Ethernet.
- `lab.ps1 snapshot` before inject; `lab.ps1 restore` must return machine to baseline even if engine fix fails. Lab vault: `C:\autoheal-lab\vault` (contains WiFi keys — never copy off the laptop).
- `C:\autoheal-dev\LAB_LOCK` exists while a fault is active; others wait.

## Agent phase (crates/agent)

Rules first, AI second. `autoheal agent --text "..." [--category c] [--tier 1|2|3] --local --json`:
1. Intake model (cheap) is forced to call `run_rules(category)` first. Rules fixed / not your fault / needs user -> done. Healthy or failed but the user's words point elsewhere -> escalate. Guards in code, applied when the intake calls `finish` (whatever the model decided; the fix model is told why):
   - Coverage: the rules that ran must cover what the user's own words name. `COVERS` (next to `CATEGORIES` in `agent.rs`) lists per category the words a user names its subject by (battery, charging, plugged in...); `uncovered(text, category)`: the text names one or more categories' subjects and the category that ran is none of them -> escalate to the first named category with the complaint and that rules result (e.g. "my battery does not work properly" routed to `slow` never ends on "nothing is slowing the computer down"). Only the user's text counts, not the name of the button they pressed. A run re-routed this way that then hits a limit ends `failed` with a generic sentence, never with the other category's result.
   - Named app: internet rules `fixed` but the user's text names a specific app/program/site (fixed list, `named_app`; browsers excluded) -> escalate, since the internet rules only check the system-wide connection.
   The fix prompt requires the final summary to answer the user's stated problem; hardware or other causes software can't fix are said plainly (status `needs_user`, 2-3 practical steps, no blame or jargon).
2. Fix model gets the rules report and typed tools: `run_probes`, `apply_fix` (the engine's probes/fixes, journaled), `hosts_remove_entry`, `firewall_disable_rule`, `run_rules`, and argument-free journaled fixes `fix_vpn_routes`, `allow_microphone`, `fix_dns_over_https`, `resync_clock`, `bluetooth_on`, `reset_battery_driver` (`ONE_SHOT` in `crates/agent/src/lib.rs`; each checks first and skips when nothing is wrong); read-only `battery_report`, `antivirus_status` (Windows Security's list without the leftovers of uninstalled programs, issue #52; psfilter sends direct SecurityCenter2 antivirus reads there); `run_powershell` by tier; `ask_user` (irreversible data loss only, one plain sentence); `finish`.
3. PowerShell tiers (service config `<data_dir>\agent.json` `{"tier":2}`, CLI `--tier`): 1 typed tools only, **2 (default on Windows and macOS) + read-only PowerShell**, 3 + changes, each with an `undo_script` journaled first. Every script: offline filter (`psfilter.rs`: deny-list in every tier, including anything network-capable — DNS lookups, pings, web/socket/COM clients, remote parameters, UNC paths, URLs — so a script can't carry data out; network diagnosis uses `run_probes`; read-only allow-list in tier 2), then the judge (`judge.rs`, Jev decisions model; ported from agent-police): safe -> run, risky -> agent must justify or use a typed tool, blocked -> another path or a plain report. Users never see PowerShell; summaries with code are bounced.
   Linux (`Machine::os() == Os::Linux`, `crates/agent/src/linux.rs`): the same tiers with `run_shell` (bash as root) and `shfilter.rs`, which tokenizes like bash (quotes, escapes, `$'…'`, `$(…)`, backticks, here-docs, operators; every substitution body checked as its own script) and blocks in every tier shells/interpreters, anything that runs other commands (eval, env, xargs, sudo, find -exec…), every network tool, `/dev/tcp`, URLs, secrets, disk/power/account/log tools, recursive rm, chmod/chown on system paths, decoders, `&`, process substitution, PATH=/LD_*= assignments, startup files when writing; tier 2 is an allow-list of read-only commands (ip/nmcli/systemctl/journalctl -n/rfkill/pactl/wpctl/lpstat/upower…, files only from /proc, /sys, /etc, /run, /var/log) with no variables, `$(…)` or writing redirections. Scripts run as argv when they are one plain command, else `bash --noprofile --norc -c`, with a scrubbed environment from an empty root-only directory, in their own process group killed after 60 s; pactl/wpctl scripts run in the desktop user's session (`linux::session`). Typed tools: `run_probes`/`apply_fix` (Linux internet engine), `hosts_remove_entry`, `battery_report` (sysfs), `bluetooth_on` (rfkill), `resync_clock` (NTP), and the privileged repairs `reinstall_package`, `repair_package_system`, `restart_service` (item 8; free-form shell stays read-only in tier 2, privileged work only through them); other categories through `run_rules` (`linux::dispatch`); a category without Linux rules answers `failed`, so the fix model diagnoses it with the shell. Judge: the same rubric worded for bash/root/Linux. Fixtures: `eval/judge_fixtures_linux.json` (`"shell": "bash"`; static-only 34/34).
   Linux defaults to **tier 3** (owner decision 2026-12-12: most Linux problems are fixed from the command line and it has few typed fixes; `Config::tier(os)`, `agent.json` `tier` still wins; Windows and macOS stay at 2). A changing script never runs from the model's call: it needs `undo_script` and `question` (one plain yes/no line naming what changes), passes the filter and the judge, then the run ends with that question (`ACTION_OFFER`, the service keeps the exact script and undo); the yes runs it (`answer_action`: filter checked again, undo journaled first so the report's Undo works, a failed change is put back at once) and asks "Done. Does it work now?". Tier 3 also blocks in `shfilter.rs`: deleting or overwriting under /home, /root, /media, /mnt, /srv, /var/log, /boot, /usr, /lib*, /bin, /sbin, /opt, /snap and the package databases (also by redirection, `sed -i`, or a file named by a variable), `cd`, boot loader and initramfs tools, taking the network down (`nmcli networking/radio off`, device disconnect, `ip link … down`, `ip … flush`, `rfkill block` of WiFi/all, stopping NetworkManager/networkd/wpa_supplicant/iwd/resolved/ssh), closing the desktop (display managers, dbus, logind, polkit, `loginctl terminate`, `pkill gnome-shell`…), changes that can't be undone (`nmcli connection delete`, `bluetoothctl remove`, `lpadmin -x`) and firewall opening (`ufw default allow`, `firewall-cmd` trusted/panic). `systemctl --user` scripts run in the desktop user's session. An undo that unloads a numbered module after a `pactl load-module` is sent back (`shfilter::guessed_id`: the number is only known when the change runs; the undo finds it with `pactl list short modules`). The report lists the change by its question ("Restart the sound system."), and Undo drops a "Does it work now?" still waiting (`engine::undone`). Reads: a `for` loop over a fixed list is checked once per value; `[`, `fuser` (without -k), sed with only print/delete/substitute programs, and patterns under /proc/asound count as reads. CUPS as a snap: the rules use `snap.cups.cupsd.service` and /snap/bin/cups.* when the system has no CUPS tools; the shell takes `/snap/bin/cups.<tool>` under the usual tool's rules.
4. Limits per run: 20 model steps, $0.10, 300 s. Every run ends with an answer. When the next turn could cross a limit (the last step, or less cost or time left than the costliest / slowest turn so far), that turn is the answer: only `finish`, forced (`answer_now`). The same happens when the evidence already answers the user (`conclusive`): `reset_battery_driver` ran (the one software repair for a battery), `browser_media_permissions` shows no blocked site, `allow_site_media` ran, or the run starts from audio/camera checks that all passed including the browsers' site permissions (`site_settled`, the "Still not working" on a passed microphone check). Remaining calls of that turn are skipped with a reply. Two replies without a tool call also lead to the forced answer. `finish` is checked: no code, a summary, and steps when the user still has the problem (rejected twice, then the unusable parts are dropped). Only a provider failure, cancel or an unusable forced answer leaves no answer from the model: then the agent's changes are rolled back and `stop` builds one: the rules' report when it is about the user's problem (else "could not finish looking into this"), what happened to changes, and steps by category (the address-bar how-to for audio/camera, hardware steps for battery, restart / save a report otherwise). The service records why in the report (`assistant.stopped` evidence `why`). One journal per agent run (rules fixes included), so `autoheal rollback <run_id>` undoes all of it.
5. Language: the app's language is `Config.locale` (from the request's `locale`); the language the user *writes* in is
   `Outcome.language` (`en`, `it`, `de`, `ru` or `other`), recorded in the trace with where it came from. The intake's
   forced `run_rules` call carries it (`language`, required, enum of the locales + `other`): no extra model call. When
   the model names none (or no intake ran: a follow-up of the same problem, "Still not working"), `guess_language`
   decides from cue words (Cyrillic is Russian; common short words of en/it/de), then the earlier turns' words, then the
   app's language. The app's language is only a hint: Italian words with an English app are Italian. GLM sometimes
   answers `other` for plain Italian or English words: then cue words that clearly name a language win.
   Not English: the prompts end with a line telling the model the user's language (`language` of
   `locales/<l>/messages.toml`; for `other`, "the language the user writes in"): summary, steps_for_user and ask_user
   sentences in it, ids/statuses/tool arguments in English. The intake prompt follows the app's language, the fix
   prompt the user's. English prompts are unchanged. One language per answer (issue #29): `turn_language` decides it once
   per turn (clear cue words of the message; the intake model's for a longer message without them; the conversation's
   for "ok", "yes", a number or a click; else the app's), the result carries it as `language`, and the service
   localizes the whole answer in it (`i18n::answer_locale`: check lines, rule texts, printer options, offers), the
   GUI its buttons too; menus and Settings stay in the app's language. Texts added to the fix model's answer (the
   closing "Tell me what you see…" question, fallback steps) are rendered in that language at once. The routing guards (`subjects`) add each locale's `[subjects]` words to
   `COVERS`. The judge sees only scripts: language-agnostic.
   Models (`Config`, overridable in `agent.json`, CLI `--intake-model` / `--fix-model` / `--non-english-fix-model`):
   intake `z-ai/glm-5.3-flash`; fix `z-ai/glm-5.3-flash` for English; `non_english_fix_model`
   `anthropic/claude-haiku-5.5` for every other language (`Config::fix_model_for`; `""` = the fix model for every
   language); judge `typesafe/jev-1.14`. Why: GLM flash led the English sim evals, but garbles Italian ("cosiiii1") and
   scored 8/12 on the Italian live eval against Haiku's 10/10. OpenRouter prices (2026-11-29, per million tokens):
   Haiku 5.5 $0.10 in / $0.50 out, GLM 5.3 flash $0.15 / $0.50; about $0.001-0.003 per answer. The per-run cost cap
   counts every model's turns together (intake, fix, judge).
   Sim eval 2026-11-29 (`run_eval.py sim --langs it,de,ru,en`, the suite translated in `eval/scenarios_i18n.json`, the
   app in English so the words alone route): language named right in
   138/140 runs (both misses were GLM's `other`, now corrected by cue words); fix-model runs Haiku it 9/18, de 8/16,
   ru 10/18, GLM en 12/16. Most Haiku misses were the simulator's: the tier-3 scenarios accepted only PowerShell
   repairs, and Haiku uses the typed tools (`fix_vpn_routes`, `resync_clock`, `allow_microphone`,
   `fix_dns_over_https`); with those accepted, 3 of the 4 pass in Italian. Left: Haiku's read-only PowerShell trips
   the offline filter more often than GLM's (Edge policy scenario), and it asks before removing a hosts entry a
   parental control added (linux-hosts-zoom expects the removal).
6. Provider: `Provider` trait (`chat`, `decide`). A local OpenRouter key wins (development, self-hosting): `OPENROUTER_API_KEY` or `<data_dir>\openrouter.env` (Linux: `/var/lib/autoheal/openrouter.env`, root-only 0600). Otherwise the hosted proxy (`provider::Hosted`; the proxy is a separate program, not in this repository), so release builds carry no key:
   - The proxy holds the only OpenRouter key (a Worker secret). URL: `Config.api_url`, default `https://api.autoheal.app`; env `AUTOHEAL_API_URL` or `agent.json` `api_url` move it (a VPS, a test server) with no new build.
   - `POST /v1/register` gives an anonymous device pass (256 random bits; the proxy keeps only its SHA-256), at most `REGISTER_PER_IP_DAY` (5) per IP per UTC day. The service keeps it in `<data_dir>/device-pass.env` (`AUTOHEAL_DEVICE_PASS=…`; the data dir is SYSTEM/root only, Unix mode 0600; the `.env` name keeps it out of the PowerShell and shell filters' reach) and registers again if the proxy forgets it.
   - `POST /v1/chat` and `POST /v1/decide` (the Jev judge) with `Authorization: Bearer <pass>`: only the models in `CHAT_MODELS` / `DECIDE_MODELS`; chat keeps only `messages`, `tools`, `tool_choice`, `temperature`, `top_p`, `stop`, `response_format`, `reasoning.effort`, caps `max_tokens` (`MAX_TOKENS`, 4096), sets `stream: false` and forces `provider: {zdr: true, data_collection: "deny"}`. `GET /v1/usage` → `{used, limit, resets}`.
   - Limits: `MONTHLY_LIMIT` (50) questions per device per UTC month. The service makes one `Hosted` per user question (`assistant()`), and all its model calls carry one random `X-Autoheal-Question`: the proxy counts a new id once, repeats of the current id are free up to `TURNS_PER_QUESTION` (40) calls, then count again (so one id can't be reused forever). A failed upstream call counts nothing. `DAILY_USD_CAP` ($5) over all devices per UTC day, from OpenRouter's `usage.cost` (else tokens times `PRICES`).
   - Errors are JSON `{"error"}`: `bad_pass` (401), `limit_reached` with `limit` and `resets` (429; the run's summary and `status.limit` say "You've used this month's 50 questions. They reset on <date>." in the user's language), `daily_cap` (503, the run stops with the generic line), `bad_model`, `register_limit`, `bad_request`, `too_large`, `upstream`.
   - Stored: pass hashes, per-device month, count, the current question's random id and call count, per-day USD, and per-day registration counts under a hash of (day, IP) deleted the next day. Never prompts, answers or IP addresses.
   Zero data retention (`Config.zdr`, default on; `agent.json` `"zdr": false` turns it off): every chat request of an
   agent run (intake, fix, a chat-model judge) carries OpenRouter's `provider: {"zdr": true, "data_collection":
   "deny"}` (`provider::Zdr`), so it is routed only to ZDR endpoints. ZDR hosts (OpenRouter's `/api/v1/endpoints/zdr`,
   2026-11-29): GLM 5.3 flash on 33 endpoints of 26 hosts (Fireworks, Together, Mistral, DeepInfra, Parasail...; most of them
   fp4/fp8 quantized, which OpenRouter may pick when cheapest), Haiku 5.5 on Google
   Vertex and Amazon Bedrock (not Anthropic's own API or Azure), Jev 1.14 on TypeSafe (its only host). Decisions (the
   Jev judge) go unchanged: that API documents no routing preferences, and its one host is on the ZDR list.
7. Follow-ups and "Still not working" (see IPC details): `Config.earlier` (the conversation) and `Config.still_broken` (the result in `rules` didn't solve it). CLI for evals: `autoheal agent --convo <file.json>` (conversation kept in that file, this turn added) and `--still-broken <run_id>` (starts from that saved report).
8. Ask, then do it (`caps.rs`, `claims.rs`, `repair.rs`). The default is to offer to do it, with permission; steps are the exception.
   - Capability registry (`caps::CAPS`): every typed tool that changes something, on every OS and category (a test keeps it complete against each OS's tool list), the engine fixes answers most often hand to the user (`apply_fix:radio_on`, `disable_proxy`, `use_public_dns`), and the privileged repairs; each with what it does, the words (all four languages) of steps it makes unnecessary, where its arguments come from (fixed, the model's, or the app the conversation names) and how the yes reaches it: the tool asks itself (called without `agreed` it only checks and asks), Autoheal asks one line (`confirm_action`), or it is a direct fault repair (hosts, firewall rule, driver rollback; never offered).
   - `finish` with steps carries `steps_reason`; `caps::check_steps` accepts a reason only with its evidence (physical / credentials words, a preference request, a real OS limit), otherwise it counts as `no_tool`. `claims::claims_limit` (one regex set for "isn't allowed", "only you can", "Autoheal can't", "you need to run", "Windows/macOS doesn't let" in en/it/de/ru; hardware sentences excepted) is checked on answers and, by a test, on every rule text and translation without `os_limit`. When a registered tool on this machine covers the steps (`no_tool`, or a claim next to `user_choice`), the answer goes back once: "Autoheal can do this itself with <tool>: offer it as a yes/no question". On the last turn the code builds the offer itself when it can find valid arguments (`offer_instead`: fixed ones, or `reinstall_package` for each app named in the conversation, snap then apt then flatpak, until one is installed); the claim sentences go, and the model's explanation moves to `details`. `propose_action {tool, args, reason}` lets the model offer any offerable tool directly; it never runs anything.
   - `confirm_action`: `needs_user.offer` = `{tool, args}` (validated by the tool when it asked). The service keeps it with the question (`ask_with`, bound to the asking user, one answer); the yes goes to `answer_action`, which runs only a registered offerable tool for this OS, with its fixed arguments where it has them and `agreed: true` added there (the agent strips `agreed` from every model call). A no changes nothing ("Autoheal left it as it is.").
   - Privileged repairs (`repair::plan` checks and only reads; `repair::apply` runs fixed argv lists, no shell, then checks). Question: one line, "Firefox is damaged. Reinstall it? About a minute, needs the internet." (time, internet, and "can't be undone" when there is no undo). Linux, as root: `reinstall_package {manager: apt|snap|flatpak, name}` only for an installed package (`dpkg-query`, `snap list`, `flatpak info --system`), names checked against each manager's grammar first: apt `apt-get -q -y -o DPkg::Lock::Timeout=120 -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold install --reinstall NAME=INSTALLED_VERSION` when `apt-cache policy` still lists that version (nothing to undo), else the candidate (no undo); snap: when snap-confine (`stat`/`getcap` of /usr/lib/snapd/snap-confine) lost its setuid bit or capabilities, which stops every snap app at launch, `apt-get install --reinstall snapd` (the Jetson's Firefox); otherwise `snap info` (the store must answer before anything is removed), `snap remove`, `snap install --channel=<tracking>`, `snap restore <set>` of the automatic snapshot (data kept; no undo, since removal drops the old revisions); flatpak `flatpak install --system -y --noninteractive --reinstall ORIGIN ID`, undo `flatpak update --commit=<previous>` (journaled). `repair_package_system`: only when `dpkg --audit` or `apt-get check` finds something; `dpkg --configure -a`, then `apt-get -f install`. `restart_service {unit}`: a loaded `.service` unit, never the session, login screen, remote access, D-Bus, systemd's own, Autoheal, nor NetworkManager in lab mode; checked with `systemctl is-active`. Reads run with 30 s, repairs with 15 min, scrubbed environment, `DEBIAN_FRONTEND=noninteractive`; afterwards the app is launched as the signed-in user (`/snap/bin/NAME --version`) or `dpkg --verify` must be clean. Windows: `repair_app {id}` (winget id): `winget repair`, else `winget upgrade --force`, run in the signed-in user's session through a one-shot task (the winget command line is unsupported as SYSTEM), elevated, or unelevated for an app installed only for the user (0x8A15007D); `system_file_repair`: `DISM /Online /Cleanup-Image /RestoreHealth`, then `sfc /scannow`, as SYSTEM, up to an hour, no undo. macOS: `reinstall_package {manager: brew}` as the console user (`brew reinstall --formula|--cask`, `HOMEBREW_NO_AUTO_UPDATE=1`; Homebrew refuses root), no undo; App Store apps stay steps.
   - Steps stay for what only hands can do, a password, the user's choice and real OS limits (tests: `caps::tests::offer_or_steps_by_case`).
Eval: `eval/run_eval.py` (judge fixtures, simulated machine, live lab faults incl. `lab/agentfaults.ps1`), $5 cap enforced against the key's usage. Live `follow_up` scenarios run `turns` first in one conversation and grade `text`; `still_broken` ones run that category's rules (`fix --local`) and then the agent with `--still-broken`. Grades: `says` / `never_says` (regex over summary + steps), `rules_runs` (max rules runs that actually ran), `language` (the run's `language` is the scenario's `lang`, default en), `answer_lang` (when the fix model answered: cue words of summary + steps name no other language). `sim --langs it,de,ru,en` runs the suite in those languages (`en`: as written; others from `eval/scenarios_i18n.json`, id `<id>@<lang>`); rows record `fix_models_used` and the table splits by language and the fix model that answered.

## macOS backend (`crates/core/src/macos`, `rules/macos/*.toml`)

Same engine, journal, rules format and result JSON; OS code behind `cfg(target_os = "macos")`. Data from SystemConfiguration (dynamic store), CoreWLAN, Core Audio, libcups, sysctl/NSProcessInfo; tools only for exit codes or unlocalized output under `LC_ALL=C` (`networksetup`, `netstat -rn`, `route`, `pfctl`, `pmset`, `ps`). Undo records for command-line changes are `Undo::Cmds` (argv lists, no shell).
- Location gate: since macOS 14 SSID/BSSID are nil for processes without Location authorization, and a root daemon can't get it. Wi-Fi itself keeps working, so it's never a fault; the engine decides on power, interface mode, preferred-network names (`networksetup`) and directed scans, never on the current SSID.
- Probe sockets are pinned to Wi-Fi with `IP_BOUND_IF` + source IP (weak host model); the connectivity check is `http://captive.apple.com/hotspot-detect.html` ("Success", else captive portal).
- Service: the Linux daemon's code (`service.rs`, `service/unix.rs`), same JSON lines and limits, as the launchd daemon
  `com.autoheal.service`. It runs `/Library/PrivilegedHelperTools/autoheal service run` from
  `/Library/LaunchDaemons/com.autoheal.service.plist` and restarts on failure.
  - Socket `/var/run/autoheal/autoheal.sock` (0666). The service makes the 0755 folder itself at start and refuses it
    when it is not its own real folder.
  - Caller = `getpeereid` euid (history, prefs and `forget` per uid; root sees all).
  - Watcher, quick checks (internet = `net::online`; other categories = their probes, `macos::categories::quick_check`),
    flags and events as on Linux.
  - No AI assistant on macOS yet (`status.online` false).
  - Lab builds read `LAB_LOCK` under the console user's `~/Library/Application Support/autoheal-lab/` (or
    `/var/root/autoheal-lab/`). Their watcher repairs only an `allow-watcher` interface. `AUTOHEAL_PIPE=<name>` serves
    `<run dir>/<name>.sock`, on Linux too.
  - CLI: asks the service; `--local` runs in-process (`diagnose` as any user, `fix`/`rollback` need root). Data dir
    `/Library/Application Support/Autoheal` (0700, owner-checked).
- The user at the screen (`macos/session.rs`): `SCDynamicStoreCopyConsoleUser`. Programs run as them via
  `launchctl asuser <uid> sudo -n -u <user> -- env -i HOME USER LOGNAME PATH LC_ALL=C LANG=C <argv>` (no shell; killed with
  its process group after 10 s). The argv can be journaled as the undo of a change made as the user.
- GUI: the socket client shared with Linux. Liquid Glass with a vibrancy fallback (`tauri.macos.conf.json`). Menu-bar
  coloured dot (not a template image), and close hides to the menu bar. A Dock click reopens the window.
- Download: `tools/build-macos.sh` builds `Autoheal-<version>.dmg` (signed; the app plus an Applications link, laid out
  by `tools/macos/dmg/layout.swift`). No installer runs, so the app sets up its helper itself: when no service answers or
  `status.version` is older than the app, it asks, then runs its own `autoheal service install` as root behind the macOS
  password prompt (`osascript … with administrator privileges`), after root checks its private copy of the exe against
  the SHA-256 built into the signed app (`app/src-tauri/src/helper.rs`). "Not now" = limited mode (helper not running).
  The app menu's "Uninstall Autoheal…" runs `uninstall.sh` the same way.
- Installer (scripted and managed installs, lab Macs): the same script also builds an unsigned flat `.pkg`:
  - the payload is `/Applications/Autoheal.app`, with the service exe in `Contents/MacOS/autoheal` and `uninstall.sh` in
    `Resources`; it is not relocatable.
  - postinstall runs `autoheal service install`.
  - the app and the exe are signed with the local self-signed "Autoheal Local Signing" identity (stable designated
    requirement, so TCC grants persist). Developer ID, notarization and SMAppService are parked.
  - it refuses lab builds.
  - uninstall: `sudo /Applications/Autoheal.app/Contents/Resources/uninstall.sh [--delete-data]`.
- Mic permission (TCC) is unreadable without Apple entitlements: reported as not checked. Lab plan: `lab/README-macos.md`.
- Categories (`macos/categories.rs`, Linux shape: `quick`, `NOT_FLAGGED`, LAB test against `lab/macos/cat-<c>.sh`): slow, audio, printer, pointer, bluetooth, battery, display, keyboard. Per-user state is read and changed as the console user (`macos/session.rs`: `launchctl asuser` + `sudo -u`); property lists (`ioreg -a`, `defaults export`, `corebrightnessdiag`) are parsed in-process (`macos/read.rs`). Low Power Mode is the user's choice whichever way it is on: `slow.power_saver` and `battery.low_power_always` ("Always" in Battery settings) are never flagged by the quick check, only reported (and asked about) when the user clicks Slow or Battery.

## Category: trackpad / mouse (`pointer`, Windows)

Common complaint: "the trackpad stopped working". Rules `rules/pointer.toml`, probes/fixes `crates/core/src/win/pointer.rs`, lab faults in `lab/cat.ps1` (see `lab/README.md`).
- The touchpad = the Precision Touchpad HID collection (hardware id `HID_DEVICE_UP:000D_U:0005`, Digitizer / Touch Pad) and its parent device. Fixes act on those ids only: enable, restart, driver service back to demand start. Restart and driver fixes refuse when the parent also carries a Keyboard-class child.
- Probes in order: device (missing / disabled (22) / other problem code), Settings switch (the user's `PrecisionTouchPad\Status\Enabled`, read from their hive so it works as SYSTEM), "leave touchpad on when a mouse is connected" off (`LeaveOnWithMouse`, documented) while an external HID mouse is present.
- Turned off in Settings: fixed by flipping the real Settings switch in the signed-in user's session (`settings_switch`, like `allow_microphone`). `SPI_SETTOUCHPADPARAMETERS` can't do it: `touchpadEnabled` is a read-only status field there.
- Missing touchpad (uninstalled in Device Manager, or hidden by the BIOS): one hardware rescan, then plain steps (Fn key, BIOS via the maker's support, mouse checks). The BIOS can't be changed from Windows.
- "Leave on with mouse" off: steps only (unplug the mouse or tick the setting). Not lab-tested: the lab laptop has no external mouse and one can't be simulated faithfully.
- Not covered: vendor (non-Precision) touchpad drivers and their own hotkey utilities, a wrong vendor driver package (the lab touchpad uses inbox drivers only), external mouse faults.

Keyboard path (the user may have no working pointer): the app is fully keyboard-operable (Tab order sidebar then tiles, Enter/Space on tiles, visible `:focus-visible` ring), and on the home screen the number keys 1-6 pick a row directly, so "Trackpad or mouse" is one key press (5) once Autoheal is open. Temporary rows for background-detected problems sit above the six rows (first in Tab order) and have no number key, so 1-6 never move. Opening Autoheal without a pointer: Start menu (Windows key, type "Autoheal", Enter) or the tray (Win+B, arrows, Enter). A global OS hotkey to open Autoheal is out of scope for now.

## Category: Bluetooth (`bluetooth`, Windows)

"Bluetooth doesn't work" / headphones won't connect. Rules `rules/bluetooth.toml`, probes/fixes `crates/core/src/win/bluetooth.rs`, lab faults in `lab/cat.ps1`.
- Only the computer's own Bluetooth: the adapter (Bluetooth-class device on its own bus; `BTH*\` children are profiles and paired devices and are never touched), the Bluetooth Support Service `bthserv`, and the radio switch. Probes in that order.
- Radio state and switch: `Windows.Devices.Radios` (documented). Reading and `SetStateAsync` work from SSH and as LocalSystem on the lab laptop (`RequestAccessAsync` = Allowed), so `bluetooth_on` needs no signed-in user and no UI Automation. It switches only the Bluetooth radio, so with airplane mode on it is meant to bring Bluetooth back while airplane mode (WiFi off) stays (Windows allows Bluetooth in airplane mode); that path is not lab-verified, since an airplane-mode fault would switch WiFi off too.
- Service: Manual (trigger start) is the Windows default; the fix only lifts Disabled and starts it.
- Adapter disabled / driver service disabled / missing: enable, driver service back to demand start + restart, rescan. Not lab-verified (see `lab/README.md`: DeviceAssociationService vetoes the adapter's removal, so a disable only takes effect after a reboot).
- One device that won't pair or play: out of scope for the rules; the healthy result's `tips` give plain steps, the AI agent can look further.
- Agent: `bluetooth_on` typed tool (same fix, journaled), and the fix prompt says to check a thing's own switch, service, adapter and airplane mode before devices and pairings.

## Categories: driver, camera, display, keyboard (Windows)

Not GUI tiles: the engine, service and agent run them, and the GUI shows a row when the quick check flags one. Probes and
fixes in `crates/core/src/win/{driver,camera,display,keyboard}.rs`; their decisions (pure, unit-tested on any OS) in
`crates/core/src/winlogic.rs`; rules in `rules/<category>.toml`.
- **driver**: devices of the kinds the engine knows (sound, Bluetooth adapter, touchpad, camera, display adapters; the
  WiFi device is only reported, the internet repair owns it). Root causes: a problem code (`driver.problem`), a problem
  code on a device whose driver changed within 14 days (`driver.recent_broken`, DEVPKEY_Device_InstallDate vs
  FirstInstallDate), Windows' generic fallback driver (`display.inf`/`basicdisplay.inf`/`hdaudio.inf`) while the maker's
  package is in the driver store (`driver.generic`). Recently changed drivers without a problem are evidence only.
  Fixes are offline: restart the device, `rollback_driver` (the newest older version from the same provider among the
  device's compatible drivers, SetupDiBuildDriverInfoList), `use_vendor_driver`. A driver is installed on exactly one
  device by INF + version (DiInstallDevice); the current third-party package is exported to
  `<data_dir>\driver-backup\` first (kept apart from the WiFi vault, which the WiFi repair installs), and the journal
  records `Undo::Driver {device, inf, version}` to put back. Network devices are never changed. "A newer driver is
  available" is online-only: a marked hook (driver.rs, agent fix prompt), nothing is downloaded.
- **camera**: device (any camera switched off or with a problem code; none found), the three privacy switches (consent
  registry values, flipped through Settings by AutomationId as the signed-in user), an app holding the camera (consent
  store: started, not stopped; closing it asks `confirm_close_app`).
- **display**: rotation of the built-in screen and connected-but-unused displays come from QueryDisplayConfig in the
  user's session (`fixes::user_code`: a one-shot task in the user's session whose exit code carries the packed answer);
  `fix_rotation` (ChangeDisplaySettingsEx, only while the built-in screen is the one display in use), `extend_display`
  (SetDisplayConfig, not lab-verified: no external display), brightness at or below 10% (WMI WmiMonitorBrightness).
  Dropped: Night light (no documented interface) and display scaling (no documented recommended value).
- **keyboard**: Sticky/Filter/Toggle/Mouse Keys and high contrast (flags the user's hive keeps for SystemParametersInfo;
  switched in the user's session), Narrator and Magnifier (processes; "at sign-in" from the Accessibility
  `Configuration` value), the foreground window's input language vs the user's first layout. A helper that went on in
  the last 3 days (its settings key's last write, or the process start) is switched off directly; an older one only
  after a yes to `confirm_accessibility_off`. The quick check flags only the recent ones.
- Agent tools: `camera_on`, `fix_rotation`, `reset_accessibility_toggle` (a question it must ask ends the agent run
  with that `confirm_*`; the yes goes to the category's rules), `rollback_driver {device}` (instance id or kind).

## Browser site permissions (audio and camera, Windows)

"Nobody in the Google Meet call can hear me" while Windows' own checks pass: the browser blocks the site. File formats,
detection and edits are pure (`crates/core/src/browsers.rs`, unit-tested on any OS with real-looking fixtures); the
Windows side (`win/browser.rs`) reads as SYSTEM the console user's folders (User Shell Folders, expanded against their
profile), browser policies (HKLM + their HKCU) and Windows' consent store (`ConsentStore\microphone|webcam\NonPackaged`,
browser exes only, to put the browser used last for calls first).
- Browsers: Chrome, Edge, Brave, Vivaldi (LocalAppData `...\User Data\<profile>\Preferences`, every profile but
  System/Guest), Opera / Opera GX (roaming `Opera Software\Opera [GX] Stable`, profile in the folder itself or
  `Default`), Firefox (roaming `Mozilla\Firefox\profiles.ini` -> `permissions.sqlite` + `prefs.js`).
- Chromium: `profile.content_settings.exceptions.media_stream_mic|media_stream_camera` keys `"<primary>,<secondary>"`
  (Page Info writes `https://meet.google.com:443,*`; `[*.]` = subdomains), value `{"setting": 1 allow | 2 block | 3 ask}`;
  browser-wide `profile.default_content_setting_values.<same>` (2 = "don't allow sites"; absent = ask). Not MAC-protected
  (chrome_pref_service_factory.cc tracked prefs), so editing `Preferences` holds. Firefox: `moz_perms` rows type
  `microphone|camera`, permission 2 = deny (expired `expireType` 2 rows ignored; temporary blocks live in memory only),
  `prefs.js` `permissions.default.<type>` 2. Firefox's database is read from a copy (with its -wal), never in place.
- Video-call sites (one list, `CALL_SITES`): meet.google.com, teams.microsoft.com / teams.live.com /
  teams.cloud.microsoft, zoom.us, webex.com, meet.jit.si, whereby.com, discord.com, web.whatsapp.com, messenger.com,
  facebook.com (each with subdomains).
- Findings (one per probe, last in each category's probes): `audio.browser_mic_off_for_all_sites` >
  `audio.site_mic_blocked` > `audio.browser_mic_policy` (report only: `AudioCaptureAllowed` 0 without an allowed-URL list,
  Firefox `Permissions\Microphone\BlockNewRequests` 1); camera the same (`camera.*camera*`). Rule texts take `{browser}`
  and `{site}` from the finding's evidence (`Rule::filled`), e.g. "Google Meet can't use your microphone". Quick checks
  include them (one more part in the category's PowerShell batch; the files are read directly).
- Fix `unblock_site_microphone` / `unblock_site_camera`: for every blocked call site and browser-wide block it removes
  the entry (back to "ask": the browser asks on the next call; never "allow"), journaling the exact old values first
  (`Undo::Browser`: JSON values, Firefox rows, prefs.js lines). Only while the browser is closed: a running browser keeps
  these in memory and writes them back. "Open" = its lock is held (Chromium `<User Data>\lockfile`, Firefox
  `parent.lock`, opened without write sharing), which also catches windowless background processes (Edge startup boost).
  Open browser: `confirm_close_browser` ("To fix this, Autoheal needs to close Microsoft Edge. Your tabs will come back
  when it opens again."), then WM_CLOSE to its visible windows in the user's session, wait 20 s; still running ->
  `confirm_force_close_browser` (a second yes before ending it by force). No -> the rule's click steps. Afterwards the
  browser is opened again as the user, not elevated, with `--restore-last-session` (chrome_switches.h; Firefox:
  `browser.sessionstore.resume_session_once`). Undo refuses while the browser is open.
- Agent: `browser_media_permissions` (read-only, any blocked site; `open` = browsers running now; `call_apps` = call
  services' desktop apps the user has open, `browsers::CALL_APPS` by process name), `allow_site_media
  {browser, origin, kind}` (same fix for one browser and site; a close question ends the run and the yes goes to the
  category's rules). With `allow: true` (kind may be `both`) it sets an explicit Allow instead (`browsers::allow_saved`:
  Chromium exception `https://<host>:443,*` = `{"setting": 1, "last_modified": <µs since 1601 as a string>}`, Firefox a
  `moz_perms` row permission 1, expireType 0, replacing any row for that origin and type), in every profile of that
  browser, each change journaled (`Undo::Browser`, the old values put back).
- Offer (`confirm_allow_site_media`, `agent::call_end`, deterministic, no model turn): when an audio/camera run finds no
  site block (`site_settled`, or `browser_media_permissions` with nothing blocked) and the conversation names a call
  site (`CALL_NAMES`: Meet, Teams (teams.microsoft.com + teams.live.com), Zoom app.zoom.us, Webex web.webex.com,
  Whereby, Jitsi meet.jit.si, Discord, Slack app.slack.com), the run ends with "Shall I allow the camera and microphone
  for meet.google.com in Google Chrome for you? Google Chrome will close and reopen." (the last sentence only when it
  runs). Browser: the one the user names, else the open one, else the one Windows saw using the device last, else the
  only one installed; none (how-to steps instead) for Safari, a named browser that isn't there, a policy block, or a
  machine whose `allow_site_media` can't set an Allow (Linux). macOS sets it too (`macos::browser::allow`: the
  Chromium and Firefox profiles the screen user owns, written with their file rights, owner and mode kept, an open
  browser closed with SIGTERM after the yes and reopened; Safari never). The service keeps what a yes does with the question
  (`autoheal_core::ask_with`, per user, once); the answer runs `agent::answer_offer` with no model and no rules: yes →
  the Allow (the yes counts as the close; a browser that won't close is never forced); a browser opened since → the
  question again, saying it closes; no → nothing changed, the address-bar steps. The model's own `allow_site_media`
  with allow can never pre-approve a close (`agreed` is stripped); an open browser turns it into the same question.
- Desktop app first (`agent::app_answer`): when the named service has a desktop app (Zoom, Teams, Webex, Discord,
  Slack; not Meet, Whereby, Jitsi) and `call_apps` says it is open (Windows: Zoom.exe, ms-teams.exe / Teams.exe,
  CiscoCollabHost.exe / webexhost.exe, Discord.exe, slack.exe in the user's session, any case), the call is in the app:
  no browser offer. Its system permission instead: macOS `macos_permission_of_call_apps` (TCC, read-only) denying the
  app → the privacy-settings steps; Windows the privacy switches (desktop apps included) through `allow_microphone` /
  `camera_on`, skipped when the rules already found that device allowed → applied: fixed, "Close Zoom and open it
  again."; failed: its message and the privacy-settings steps. Nothing blocking it → the in-app steps (device and mute
  in the app's audio/video settings). The app closed (or no `call_apps`, e.g. Linux) → the offer as above.

## Category: battery (`battery`, Windows)

"My battery doesn't work properly", "not charging", "dies quickly". Not a GUI tile: a row when the quick check flags it,
and Ask Autoheal. Probes/fixes `crates/core/src/win/battery.rs`, judgements (pure, unit-tested on any OS) in
`crates/core/src/winlogic.rs`, rules `rules/battery.toml`, lab fault in `lab/cat.ps1`.
- Sources (documented, unlocalized): GetSystemPowerStatus (AC, charging flag, percent, battery saver via
  SystemStatusFlag), Win32_PnPEntity `PNPClass='Battery'` (devices + problem codes), Win32_ComputerSystem.PCSystemType
  (2 = laptop), the battery report (`powercfg /batteryreport /output <data_dir>\battery-report.xml /xml /duration 1`,
  parsed as XML and deleted: design and full-charge capacity, chemistry, cycle count), the active plan's Energy Saver
  threshold (SUB_ENERGYSAVER / ESBATTTHRESHOLD, Win32_PowerSettingDataIndex).
- Probes in order: device (`battery.none` desktop, never flagged; `battery.not_found` laptop without a battery;
  `battery.device_disabled` 22; `battery.driver_problem` other codes), health (`battery.unreadable`: values a battery
  Windows reads properly never reports: status or percent unknown (255), no battery in the report, design or
  full-charge capacity missing/0/0xFFFFFFFF, design outside 1-200 Wh, full charge more than 130% of design, empty or
  garbage chemistry: the sign of an incompatible controller or a faulty battery; `battery.worn`: full charge < 50% of
  design), charging (`battery.not_charging`: plugged in, not charging, under 50%; 50-95% is reported as a probable
  battery-care charge limit and left alone: no documented cross-vendor interface), saver (`battery.saver_always`:
  threshold 100% and on).
- Fixes (journal first): `scan_for_battery`, `enable_battery_device`, `reset_battery_driver` (`pnputil /remove-device`
  + `/scan-devices` on `ACPI\PNP0C0A\*` only, never the AC adapter or a vendor battery; only while plugged in; undo =
  rescan), `battery_saver_default` (threshold back to 20%). The engine re-reads the report after each fix.
- Honest hardware outcome: unreadable / driver problem / not found / not charging after the driver restart, and worn,
  end `needs_user` with "Autoheal can't fix hardware" and steps (check the model against the maker's list, try the
  original battery, have it checked). Never `fixed`, never `healthy`, and no AI escalation by default.
- Quick check: device, power status, charging and saver (one PowerShell run + GetSystemPowerStatus). The battery report
  (seconds) is left out, so a worn battery is found by a full check only.
- Agent: `battery_report` (read-only summary of all four probes), `reset_battery_driver`.

## Health sweep and Microsoft Defender (`crates/core/src/health.rs`, `win/health.rs`)

- Category `health` on every OS (`dispatch`): read-only checks of what slows an older PC (startup apps, disk space,
  HDD vs SSD, old temporary files, Recycle Bin, memory and its top users, two antivirus programs on at once, Power
  saver, transparency and animations on weak hardware, the maker's extras; macOS/Linux: login items, disk, old caches,
  memory). Ranked by weight; the top ones with a fix (at most 3, as many as one short line holds in every language)
  are offered in one question that says what each fix does ("Delete 4 GB of temporary files. Stop 6 apps starting with
  Windows. Do both? Your documents and photos stay.", `health::KIND`; one item alone: what was found, then the fix as
  the question, "Apps and updates left 4 GB of temporary files. Delete them? Your documents and photos stay."), bound to those items in
  that state, so a yes runs exactly them and nothing else. The rest is in `details` with the user's steps. Power saver
  and effects are `maybe_deliberate`: offered, never changed on their own. Startup apps are turned off as Task Manager
  does (StartupApproved 03 + time), undo puts the old value back. Updates join it in the agent (`sweep_updates`, via
  `check_updates`): behind next to the sweep's question goes into the details; behind alone is the update offer.
- Entry points: the Slow button runs it when its own checks find nothing acute; the service's `first_scan` adds its
  findings (top 3 flagged under category `health`); a yes to `health::KIND` from any button or the chat goes to the
  sweep (`service::fix_run`).
- Defender (Windows slow rules): MsMpEng runs in session 0, so its processor time is read from Win32_Process. When it
  is the busiest and uses 80% of one core or 25% of the machine, whichever is less (a scan runs mostly on one core: 6% of
  a 16-core machine), the Defender/Operational log (running: the newest scan start, event 1000, has no 1001/1002/1005
  with the same scan id and is under 6 h old; `Get-MpComputerStatus` keeps the previous scan's times until a scan ends)
  and SecurityCenter2 (`productState & 0x1000`: real-time on) decide: `slow.two_antivirus`, `slow.defender_quick_scan` /
  `full_scan` (since when, roughly how long), `slow.defender_update`, else `slow.defender_busy`, whose fix asks first
  and sets `ScanAvgCPULoadFactor 30`, `ScanOnlyIfIdleEnabled` and `EnableLowCpuPriority` (undo: the old values; read
  back, since Tamper Protection or a policy can ignore it). Protection is never turned off.

## Backlog

- Global hotkey to open Autoheal (for users with no working pointer).
- Pointer: vendor touchpad utilities (Synaptics/Elan/ASUS etc.) that keep their own on/off state.
