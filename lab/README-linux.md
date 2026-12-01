# Linux fault-injection lab

Proves `sudo autoheal fix --category internet --json --iface <dev>` fixes real faults on real Linux hardware, the
way `lab/lab.ps1` does on the Windows laptop. Rules: `rules/linux/internet.toml`.

## Machine: `ssh lab-linux` (ProxyJump `jumphost`)

- Jetson AGX Orin, Ubuntu 22.04 (L4T R36.4.4), aarch64. NetworkManager 1.36.6 + wpa_supplicant + systemd-resolved
  (`/etc/resolv.conf` is the 127.0.0.53 stub). iptables 1.8.7 **legacy** (Docker), nftables 1.0.2.
- WiFi `wlP1p1s0` (Realtek RTL8822CE on PCIe, module `rtl8822ce`), profile `GuestWiFi` (an **open** network, no
  password, locked to `wlP1p1s0`), default route metric 600. Five other SSIDs are in range (OfficeWiFi, ...).
- Wired `eno1` 192.168.2.60/24, profile `Wired connection 1` (manual, gateway 192.168.2.50 = the jumphost, metric 20100).
  It has no internet of its own: the jumphost does not route for it.
- SSH: Mac -> jumphost (Tailscale) -> lab-linux over eno1. Phase 2 (eno1 faults) uses the Jetson's own Tailscale address
  instead (`ssh -o ProxyJump=none -o HostName=100.64.0.10 -o HostKeyAlias=192.168.2.60 lab-linux`: the alias checks the
  host key already trusted for the LAN address), which rides WiFi.
- The jump host is only a jump host: nothing on it is changed. Docker (open-webui),
  `l4tbr0`, `usb0/1`, `can0/1` and `tailscale0` are never touched.

## Files

| file | where on the Jetson | what |
|---|---|---|
| `lab/lab.sh` | `/var/lib/autoheal-lab/lab.sh` (root 0755; the dead-man timer runs this copy) | `snapshot`, `inject <fault>`, `restore [eth]`, `check [eth]`, `list`, `status`. JSON out. Re-execs itself with `sudo -n`. |
| `tools/linux-loop.sh` | `~/autoheal-dev/lab/linux-loop.sh` | per fault: wait for the lock, inject, `sudo autoheal fix --category internet --json --iface <dev>`, a `wifi_password` question answered from the vault through stdin (`--answer wifi_password=-`, only for the snapshot's own SSID, never printed), `check`, optional journal rollback check (`ROLLBACK=1`), `restore`. One JSON line per fault; raw files in `~/autoheal-dev/out/<fault>/`. |
| `lab/cat-linux.sh` | `/var/lib/autoheal-lab/cat-linux.sh` (root 0755; a branch may install its own copy, e.g. `cat-linux-av.sh`: the dead-man timer runs the copy that armed it) | faults of the other categories (see "Category faults" below): `inject <fault>`, `restore` (undoes every fault, idempotent), `check <fault>`, `list`, `status`. Same lock and dead-man timer (`autoheal-cat-deadman`). With `CAT=<category>`, `tools/linux-loop.sh` drives it (`fix --category <c> --local`, a `confirm_*` question answered yes in a second run). |
| `lab/undo-all.sh` | `/var/lib/autoheal-lab/undo-all.sh` | reverts every line of the shared change log `/var/lib/autoheal-lab/CHANGES.md`, newest first; safe twice. `--everything` also removes base setup (sudoers, rustup, apt packages, the lab dir). |

Engine binary: cross-built on the Mac (`aarch64-unknown-linux-musl`, static, rust-lld) and copied to
`~/autoheal-dev/bin/autoheal`. The bundled SQLite needs musl C headers: the build script points
`CFLAGS_aarch64_unknown_linux_musl` at headers generated from the musl 1.2.5 source (`-nostdlibinc -isystem ...`).
(A native rustup install on the Jetson was blocked by the command reviewer.)

## Protocol

- **Lock** `/var/lib/autoheal-lab/LAB_LOCK`: line 1 fault id, line 2 UTC time, line 3 owner. `inject` refuses while it
  exists; `restore` removes it only once the path is healthy again. The Linux service/GUI agent honours it too.
- **Dead-man restore**: before every inject, `systemd-run --collect --unit=autoheal-lab-deadman --on-active=20min`
  arms a transient timer that runs `lab.sh restore` if the lock still exists. A normal restore stops it.
- **Vault** `/var/lib/autoheal-lab/vault` (root 0700): all NM keyfiles, connection UUID list, rfkill state, NM radio
  state, `/etc/hosts`, `/etc/environment`, resolv.conf + `resolvectl status`, `nft list ruleset`, `iptables-legacy-save`,
  WiFi and main routes, eno1 address/routes/gateway, WiFi driver module and modalias, and whether the driver can be
  reloaded (alias resolves to an on-disk module that nothing holds).
- **restore** (WiFi): delete table `inet ahlab`, the legacy iptables drop, the 0.0.0.0/1 and 128.0.0.0/1 routes;
  copy `/etc/hosts` and `/etc/environment` back if they differ; reload the driver if the interface is gone; rfkill
  unblock, NM radio on, link up, managed again; delete WiFi profiles the snapshot did not have; put the snapshot keyfile
  back (`nmcli connection load`) if it differs; reconnect; wait for `check` (up to 60 s). It never touches eno1.
  `restore eth` (or a lock holding an `eth_*` fault) does the same for eno1 only and never touches WiFi.
- **check** (WiFi): healthy = `GET http://www.msftconnecttest.com/connecttest.txt` returns "Microsoft Connect Test"
  with curl bound to `wlP1p1s0`; the name comes from `/etc/hosts` first, else `resolvectl query -4 -i wlP1p1s0
  --cache=no` (the WiFi link's own DNS servers only); the proxy is the one a new login gets from `/etc/environment`.
  **check eth**: eno1 has the snapshot address and the LAN gateway 192.168.2.50 answers ping from eno1.

## Phase 1: WiFi faults (`--iface wlP1p1s0`)

Verified 2026-11-28 with the final build: every fault was broken after `inject` and healthy after `restore`.
"rollback" = `autoheal rollback <run_id>` afterwards put the fault back (lab check broken again).

| fault | injection |
|---|---|
| rfkill_off | `rfkill block wlan` |
| nm_radio_off | `nmcli radio wifi off` |
| link_down | `ip link set dev wlP1p1s0 down` |
| unmanaged | `nmcli device set wlP1p1s0 managed no` |
| autoconnect_off | profile `connection.autoconnect no` + `nmcli device disconnect` |
| disconnected | `nmcli device disconnect wlP1p1s0` |
| profile_missing | `nmcli connection delete` of the GuestWiFi profile |
| static_ip_bad | `ipv4.method manual`, 192.168.77.23/24 via 192.168.77.1 (another network's setup) + `connection up` |
| dns_bad | `ipv4.dns 10.254.254.53`, `ipv4.ignore-auto-dns yes` + `connection up` |
| route_hijack | `0.0.0.0/1` and `128.0.0.0/1` via a silent address in the WiFi subnet, metric 1 |
| blackhole_route | `ip route add blackhole 0.0.0.0/1` and `128.0.0.0/1` |
| nft_drop | table `inet ahlab`, output hook, `oifname "wlP1p1s0" drop` |
| iptables_drop | `iptables-legacy -A OUTPUT -o wlP1p1s0 -j DROP` |
| proxy_bad | `http_proxy`/`https_proxy="http://127.0.0.1:9"` appended to `/etc/environment` |
| hosts_hijack | `10.254.254.9 www.msftconnecttest.com` appended to `/etc/hosts` |
| upstream_down | nft `oifname "wlP1p1s0" ip daddr != <WiFi subnet> drop`: the router answers, nothing beyond it does |
| driver_unloaded | `modprobe -r rtl8822ce` (kept: the snapshot proved the alias resolves and nothing holds the module) |

Results (final build, one run each, `ROLLBACK=1`):

| fault | broken after inject | engine root cause | actions | status | s | lab check after fix | rollback | restored |
|---|---|---|---|---|---|---|---|---|
| rfkill_off | yes | wlan.radio_off | radio_on:applied | fixed | 16 | yes | fault back | yes |
| nm_radio_off | yes | wlan.radio_off | radio_on:applied | fixed | 17 | yes | fault back | yes |
| link_down | yes | adapter.disabled | bring_link_up:applied | fixed | 4 | yes | fault back | yes |
| unmanaged | yes | adapter.disabled | bring_link_up:applied, manage_device:applied | fixed | 21 | yes | fault back | yes |
| autoconnect_off | yes | wlan.autoconnect_off | set_autoconnect:applied | fixed | 11 | yes | undone, still online | yes |
| disconnected | yes | wlan.not_connected | connect_wifi:applied | fixed | 11 | yes | nothing journaled | yes |
| profile_missing | yes | wlan.no_profile | connect_wifi:applied | fixed | 11 | yes | fault back | yes |
| static_ip_bad | yes | ip.static_bad | use_dhcp:applied | fixed | 19 | yes | fault back | yes |
| dns_bad | yes | dns.unreachable | reset_dns:applied | fixed | 31 | yes | fault back | yes |
| route_hijack | yes | ip.route_hijack | remove_bad_routes:applied | fixed | 2 | yes | fault back | yes |
| blackhole_route | yes | ip.route_hijack | remove_bad_routes:applied | fixed | 1 | yes | fault back | yes |
| nft_drop | yes | fw.outbound_block | disable_block_rules:applied | fixed | 3 | yes | fault back | yes |
| iptables_drop | yes | fw.outbound_block | disable_block_rules:applied | fixed | 3 | yes | fault back | yes |
| proxy_bad | yes | proxy.dead | disable_proxy:applied | fixed | 0 | yes | fault back | yes |
| hosts_hijack | yes | dns.hosts_hijack | clean_hosts:applied | fixed | 1 | yes | fault back | yes |
| upstream_down | yes | internet.unreachable | - | not_your_fault | 11 | no | - | yes |
| driver_unloaded | yes | device.no_driver | load_driver:applied | fixed | 16 | yes | nothing journaled | yes |

`blackhole_route` is from a rerun with the three-ping gateway probe: in the full run one lost ping first made the
engine blame the router and reconnect (`renew_dhcp`) before it removed the routes (still `fixed`). Dead-man check:
`hosts_hijack` injected with `AH_DEADMAN=1min` and no restore; the timer restored the box by itself after 60 s.

- `upstream_down` is the one expected non-fix: "internet down beyond the router, not your fault", no change made.
- `autoconnect_off`: the undo sets autoconnect back to "no" but does not disconnect, so the WiFi stays up (correct:
  the journal undoes settings, not the reconnection). `disconnected` and `driver_unloaded` journal nothing
  (reconnecting and loading a driver leave nothing persistent to undo).
- `unmanaged`: when NetworkManager lets go the link may go down too; then the engine switches the link on first and
  hands the device back next (earlier runs found `net.unmanaged` directly). Both ways end `fixed`.

Dropped:
- **wrong_password**: `GuestWiFi` is an open network. Adding a PSK to its profile would be a security mismatch, not a
  wrong password, and no other network here may be used. The engine's password path (now a 0600 passwd-file, see
  below) is unit-tested only.
- **ssid_absent**, **captive_portal**: need a second access point; not available.
- **nm_stopped**: needs a NetworkManager restart, which also carries eno1 (the SSH path); not in the requested set.

## Phase 2: Ethernet faults (`--iface eno1`)

SSH moves to the Jetson's own Tailscale address (rides WiFi; WiFi, its profile, `tailscale0` and WiFi DNS/routes
are then untouchable), checked before the first eno1 inject. eno1 has no internet of its own, so for `--iface eno1`
"healthy" in the lab means the snapshot address plus the jumphost (192.168.2.50) answering ping from eno1; the engine's
own last word on eno1 is always "internet unreachable" (its default route via the jumphost leads nowhere).

| fault | injection |
|---|---|
| eth_link_down | `ip link set dev eno1 down` (stands in for "cable unplugged": real carrier loss can't be made in software) |
| eth_unmanaged | `nmcli device set eno1 managed no` |
| eth_autoconnect_off | profile `connection.autoconnect no` + `nmcli device disconnect eno1` |
| eth_disconnected | `nmcli device disconnect eno1` |
| eth_profile_missing | `nmcli connection delete` of `Wired connection 1` |
| eth_static_ip_bad | `ipv4.addresses 192.168.77.60/24`, `ipv4.gateway 192.168.77.50` + `connection up` |
| eth_gateway_wrong | `ipv4.gateway 192.168.2.254` (nobody there) + `connection up` |
| eth_dhcp_no_server | fixed setup switched to `ipv4.method auto` on a LAN without a DHCP server |
| eth_nft_drop | table `inet ahlab`, output hook, `oifname "eno1" drop` |

Results (final build, `--iface eno1`; "lab check" = `check eth` right after the engine):

| fault | broken after inject | engine root cause | actions | status | s | lab check after fix | restored | expected |
|---|---|---|---|---|---|---|---|---|
| eth_link_down | yes | adapter.disabled | bring_link_up:applied | failed* | 39 | yes | yes | repaired |
| eth_disconnected | yes | net.not_connected | renew_dhcp:applied (`connection up`) | failed* | 50 | yes | yes | repaired |
| eth_autoconnect_off | yes | net.autoconnect_off | set_autoconnect:applied | failed* | 45 | yes | yes | repaired |
| eth_nft_drop | yes | fw.outbound_block | disable_block_rules:applied | failed* | 47 | yes | yes | repaired |
| eth_static_ip_bad | yes | ip.static_bad | use_dhcp:failed (no DHCP server; fixed setup put back) | failed | 35 | no | yes | can't know the right fixed address |
| eth_dhcp_no_server | yes | ip.dhcp_failed | renew_dhcp:failed | not_your_fault | 51 | no | yes | can't know the old fixed address |
| eth_profile_missing | yes | ip.dhcp_failed | renew_dhcp:failed (NM made a DHCP profile; no server) | not_your_fault | 51 | no | yes | can't recreate a fixed setup |

\* repaired, then `internet.unreachable` (see below).

Every engine run on eno1 ends with `internet.unreachable` (eno1's default route via the jumphost leads nowhere), so a
successful repair still reports `failed` ("I switched ... back on. The internet behind the router is down."); the
lab check is what shows the repair worked. The first phase-2 run (before the two eno1 fixes) read `eth_disconnected`
and `eth_autoconnect_off` as `ip.dhcp_failed` (it still reconnected, but left autoconnect off), and stopped
`eth_link_down` at `link.no_carrier` (needs_user) while the port was still negotiating.

Dropped:
- **eth_unmanaged**: `managed no` leaves eno1's address and link as they are, so nothing is broken (the engine still
  reports `net.unmanaged` and hands the port back). Not faithful here.
- **eth_gateway_wrong**: the LAN (and the SSH path) works without the gateway and eno1 has no internet to lose, so the
  lab check can't see it. The engine did diagnose it (`ip.static_bad`), tried DHCP, found none and put the fixed
  setup back.
- **bad DNS on eno1**: eno1's DNS servers are unreachable in the healthy baseline too (no internet behind the jumphost).
- **cable unplugged**: no software way to drop the carrier; `eth_link_down` stands in for it.

## Category faults (`lab/cat-linux.sh`)

Faults of the rules categories besides internet, as the user at the screen (`nvidia`, GNOME/X11) where a user did it.
Every fault is bounded: hogs run under `timeout 1500`; the box keeps at least 11 GiB free disk and 4 GiB available
memory. Because of that floor a disk fault can't reach the engine's real 10 GB bar, so lab builds read
`AUTOHEAL_LAB_DISK_MIN_GB` (12, from `cat-linux.sh list`; only with the `lab` cargo feature) and the loop passes it to
the disk faults only. Since 2026-11-29 the box's own free space (~11.3 GiB) sits under that bar, so `restore` waits
for the disk checks only after a disk fault, and `disk_full`/`trash_full` can't be run until space is freed.
Run: `CAT=slow AH=~/autoheal-dev/bin/autoheal-cats [ROLLBACK=1] tools/linux-loop.sh <fault>...`

| fault | injection | restore |
|---|---|---|
| cpu_hog | python3 as the user, sha256 threads on 3/4 of the cores (one process, ~75% of the machine) | `pkill` by its marker |
| memory_hog | python3 as the user holding all but 4 GiB of MemAvailable (refuses under 6 GiB available) | `pkill` |
| disk_full | `/tmp/autoheal-lab-fill/filler.bin` (`fallocate`, free down to 11 GiB) with mtime/atime 30 days back; refuses if /tmp already holds files the cleanup would delete | `rm -rf` the folder |
| trash_full | a file of the same size in the user's home, then `gio trash` as the user; only into an empty Trash | removes only that file from Trash `files/` + `info/` |
| power_saver | `powerprofilesctl set power-saver` (only from balanced) | `powerprofilesctl set balanced` |

Results 2026-11-28 (lab build of `linux-cats`, `--local`):

| fault | broken after inject | engine root cause | actions | status | s | lab check after fix | rollback | restored |
|---|---|---|---|---|---|---|---|---|
| power_saver | yes | slow.power_saver | balanced_power:applied | fixed | 4 | yes | fault back | yes |
| cpu_hog | yes | slow.cpu_hog | lower_priority:applied (9 threads to nice 19) | fixed | 4 | yes | fault back | yes |
| disk_full | yes | slow.disk_full | clean_temp_files:applied | fixed | 2 | yes | nothing journaled | yes |
| trash_full | yes | slow.disk_full | clean_temp_files:skipped, empty_trash → `confirm_empty_trash`; yes: empty_trash:applied (`gio trash --empty` in the session) | needs_user, then fixed | 1 | yes | nothing journaled | yes |
| memory_hog | yes | slow.memory_low | - (steps only) | needs_user | 1 | no (expected) | - | yes |

`quick-check --category slow` with `cpu_hog` injected: the `slow.cpu_hog` flag ("One program is keeping the computer
busy") in 638 ms; healthy: about 680 ms. open-webui stayed healthy through `memory_hog`. Not lab-made: swap thrashing
(no PSI on this L4T kernel; the swap-rate path is unit-tested), the `powersave` governor and a non-MAXN Jetson power
mode (never changed here: NVIDIA power modes are left alone; parsing is unit-tested).

### printer, battery, driver (branch `linux-pbd`)

Installed as `/var/lib/autoheal-lab/cat-linux-pbd.sh` (same lock, dead-man unit and state dir; the script now finds its
own path, so a branch copy can sit next to the shared `cat-linux.sh` while other agents use theirs).
Run: `LAB=/var/lib/autoheal-lab/cat-linux-pbd.sh CAT=<printer|battery|driver> AH=~/autoheal-dev/src-pbd/autoheal-pbd tools/linux-loop.sh <fault>`

| fault | injection | restore |
|---|---|---|
| no_cups | nothing (observation): refuses when cups.service exists. CUPS is not installed on the Jetson and was not installed for the lab | - |
| no_battery | nothing (observation): refuses when a `Battery` power supply exists (the Jetson has two USB-C supplies only) | - |
| module_blacklisted | `cuse` (needs only fuse, unused) wanted at startup in `/etc/modules-load.d/lab-autoheal-cuse.conf` and blocked by `/etc/modprobe.d/lab-autoheal-blacklist-cuse.conf` (not an `autoheal-*` name: the engine must treat it as someone else's file); only while cuse is unloaded | remove both files; `rmmod cuse` if the lab saw it unloaded |

Results 2026-11-28 (lab build of `linux-pbd`, cross-built, `--local`):

| fault | broken after inject | engine root cause | actions | status | lab check after fix | rollback | restored |
|---|---|---|---|---|---|---|---|
| no_cups | - (observation) | printer.no_cups | - (steps only) | needs_user | - | - | yes |
| no_battery | - (observation) | battery.none | - (steps only) | needs_user | - | - | yes |
| module_blacklisted | yes | driver.blacklisted | unblacklist_module:skipped (not Autoheal's file), load_module → `confirm_load_driver`; yes: load_module:applied | needs_user, then fixed | yes | fault back (`rmmod cuse`) | yes |

`quick-check --category driver` with `module_blacklisted` in: the `driver.blacklisted` flag ("A device's driver is
switched off") in 12 ms; healthy quick checks: printer 17-27 ms, battery 0 ms, driver 11-14 ms. Not lab-made: the CUPS faults (stopped/disabled, paused, rejecting, stuck job, default): no CUPS on the
Jetson, unit-tested with `lpstat -t`/systemctl fixtures. Device-backed driver faults: the only unbindable devices are the
WiFi (never touched) and the Bluetooth radio (another agent's category), so unbound-device paths, kernel-log failures and
DKMS are unit-tested. Battery health/charging/saver: no battery, unit-tested with sysfs fixtures.

### GNOME settings faults (display, keyboard, pointer)

The Jetson runs a GNOME/X11 session with no monitor, touchpad or mouse attached, so only GSettings faults are faithful
here. Before a fault touches a key, `snap` keeps its `dconf read` value in `/var/lib/autoheal-lab/cat/dconf` (empty =
never set); `restore` writes each value back (`dconf write`) or resets it (`dconf reset`), whatever the engine changed.
Run with `LAB=<the installed copy>` (the dead-man restores with the copy that injected).

| fault | category | injection (as the user, dconf) | restore |
|---|---|---|---|
| touchpad_off | pointer | `peripherals/touchpad/send-events 'disabled'` | key back |
| night_light | display | Night Light on, manual schedule from 2 h ago to 3 h ahead (4 keys); waits for gsd-color's `Temperature` < 5500 K | 4 keys back |
| text_scale | display | `interface/text-scaling-factor 2.5` | key back |
| sticky_keys | keyboard | `a11y/keyboard/stickykeys-enable true` (all 7 helper keys kept: Mouse Keys is on in this box's baseline) | 7 keys back |
| input_source | keyboard | `input-sources/sources [us, it]`, `mru-sources [it, us]` | both back |

Results 2026-11-28 (lab build of `linux-dkp`, `--local`, `ROLLBACK=1`):

| fault | broken after inject | engine root cause | actions | status | lab check after fix | rollback | restored |
|---|---|---|---|---|---|---|---|
| touchpad_off | yes | pointer.touchpad_off | turn_on_touchpad:applied | needs_user (the re-check then finds no pointer at all: true here) | yes | fault back | yes |
| night_light | yes | display.night_light | turn_off_night_light:applied | fixed | yes | fault back | yes |
| text_scale | yes | display.scaling_odd | - (steps only) | needs_user | no (expected) | - | yes |
| sticky_keys | yes | keyboard.accessibility_on | `confirm_accessibility_off` ("Sticky Keys and Mouse Keys are switched on…"); yes: reset_accessibility_toggle:applied | needs_user, then fixed | yes | fault back (both) | yes (Mouse Keys on again) |
| input_source | yes | keyboard.wrong_layout | - (steps only) | needs_user | no (expected) | - | yes |

`quick-check` with the fault in: `display.scaling_odd` 105 ms, `keyboard.wrong_layout` 32 ms, `pointer.touchpad_off`
48 ms; `sticky_keys` and `night_light` give no flag (by design). Healthy: display ~100-130 ms, keyboard ~40 ms, pointer
~60 ms. Not lab-made (no output, backlight, touchpad or mouse; unit-tested with X11 and Wayland fixtures instead):
rotation, an unused monitor, brightness, xinput-disabled devices, USB mouse without driver. Left out on purpose:
`idle-delay` under a minute (on this idle headless session GNOME would blank and lock the screen at once) and the
screen reader / Zoom (Orca would start speaking on the shared box).

### Audio, Bluetooth, camera (branch `linux-av`)

Hardware on the Jetson: sound = PulseAudio 15.99.1 (pipewire + pipewire-media-session also run; no wireplumber, no
pipewire-pulse) with one real output/input, the APE card's "Built-in Audio Analog Stereo" (the HDA card's HDMI outputs
have no sink with the display unplugged); Bluetooth = hci0 (USB, BlueZ 5.64, rfkill1), no Bluetooth devices paired;
camera = none (no /dev/video*, no USB video interface); browsers = snap Chromium and snap Firefox installed but never
started (no profile). Sound faults act on the default sink/source as the user (`pactl`), saving the exact mute and
per-channel raw volume; privacy faults save the user's own dconf value (empty = never set: `gsettings reset` on restore).

| fault | injection | restore |
|---|---|---|
| speaker_muted | `pactl set-sink-mute <default sink> 1` | mute + per-channel volume back |
| speaker_volume_zero | `pactl set-sink-volume <default sink> 0` | same |
| mic_muted | `pactl set-source-mute <default source> 1` | same |
| wrong_output | `pactl load-module module-null-sink sink_name=autoheal_lab_null` made the default (the "Dummy Output" case) | default back, module unloaded |
| sound_server_stopped | `systemctl --user stop pulseaudio.socket pulseaudio.service` (pipewire-pulse units where that is the server) | `systemctl --user start` them |
| mic_privacy / camera_privacy | `gsettings set org.gnome.desktop.privacy disable-microphone true` (or `disable-camera`) | saved dconf value, or `gsettings reset` |
| bt_service_stopped | `systemctl stop bluetooth.service` | `systemctl start` |
| bt_rfkill | `rfkill block <bluetooth id>` (only the Bluetooth entry; WiFi never touched) | `rfkill unblock`, then power on if needed |
| bt_powered_off | `busctl set-property org.bluez /org/bluez/hci0 org.bluez.Adapter1 Powered b false` | `... Powered b true` |

Results 2026-11-28 (lab build of `linux-av`, `~/autoheal-dev/src-av/autoheal-av`, lab copy
`/var/lib/autoheal-lab/cat-linux-av.sh`, `ROLLBACK=1`); every fault broken after inject and restored after:

| fault | engine root cause | actions | status | s | lab check after fix | rollback | quick-check flag |
|---|---|---|---|---|---|---|---|
| speaker_muted | audio.speaker_muted | unmute_speakers:applied | fixed | 1 | yes | fault back | yes, 221 ms |
| speaker_volume_zero | audio.speaker_volume_low | turn_up_speakers:applied | fixed | 0 | yes | fault back | yes, 221 ms |
| mic_muted | audio.mic_muted | unmute_microphone:applied | fixed | 1 | yes | fault back | yes, 228 ms |
| wrong_output | audio.wrong_output | choose_speakers:applied | fixed | 0 | yes | fault back | yes, 219 ms |
| sound_server_stopped | audio.service_stopped | restart_sound_service:applied | fixed | 4 | yes | nothing journaled | yes, 170 ms |
| mic_privacy | audio.mic_blocked | allow_microphone:applied | fixed | 0 | yes | fault back | yes, 321 ms |
| camera_privacy | camera.blocked | allow_camera:applied, then camera.missing (no camera) | needs_user (expected) | 0 | yes | fault back (manual `rollback`) | yes, 54 ms |
| bt_service_stopped | bluetooth.service_stopped | start_bluetooth_service:applied | fixed | 2 | yes | fault back | yes, 17 ms |
| bt_rfkill | bluetooth.off | bluetooth_on:applied | fixed | 2 | yes | fault back | yes, 36 ms |
| bt_powered_off | bluetooth.off | bluetooth_on:applied | fixed | 0 | yes | fault back | yes, 40 ms |

Healthy quick checks: audio ~190 ms, bluetooth ~20 ms, camera ~40 ms (no flag: `camera.missing` is never flagged).
Found by the lab: `busctl --auto-start=no get-property` still D-Bus-activates a stopped bluetoothd (systemd 249); the
quick check started the service it was checking. Reads now use `busctl --auto-start=no call ... Properties Get`.
PulseAudio rewrites `~/.config/pulse/*-device-volumes.tdb` on every mute/volume change even when the values end up the
same: it was backed up before the faults (`vault/av`) and copied back byte-identical with the server stopped.
Not lab-made: browser site blocks (no browser profile on the Jetson: unit tests with Chromium and Firefox fixtures),
airplane mode (would soft-block WiFi), a hard rfkill block, missing drivers (btusb/uvcvideo), no sound card,
wpctl-only systems, every camera fault but the privacy switch (no camera).

## Engine fixes from this lab

- **Legacy iptables was invisible**: with nft installed the firewall probe only read the nft ruleset; Docker hosts on
  Ubuntu 22.04 use the legacy backend, so `iptables -A OUTPUT -o wlP1p1s0 -j DROP` ended as "internet down, not your
  fault". Now `iptables -S OUTPUT` is read too when `iptables -V` says `legacy`.
- **Wrong fixed address read as "router down"**: a coherent but foreign static setup (192.168.77.23/24 via
  192.168.77.1) passed the subnet check, so the engine renewed DHCP and blamed the router. A fixed address whose router
  answers neither ping nor ARP is now `ip.static_bad` (fix: `use_dhcp`).
- **Proxy fix undid itself**: under sudo, pam_env copies `/etc/environment` into the engine's own environment, so after
  `disable_proxy` the re-check still saw the dead proxy and backed the correct fix out. As root the engine no longer
  reads its own environment for proxies (the file is the source).
- **DNS from cache looked healthy**: systemd-resolved kept answering the probe name from its cache with every DNS
  server dead, so `dns_bad` came back "healthy" when it ran right after another fault. When the network's servers fail,
  an uncached `resolvectl query --cache=no` now decides.
- **No saved WiFi joined whatever was strongest**: after `profile_missing` the engine targeted the strongest network
  in range: once the open `GuestWiFi`, once the secured `OfficeWiFi` (a password question for someone else's WiFi). Like
  Windows, it now targets the SSID the newest saved report saw connected, else the strongest *secured* network, and
  never joins an unknown open network.
- **Transient states judged at once**: the Linux rules had no `wait` lines, so right after reloading the WiFi
  driver (no scan yet) the engine reported the saved network out of range and stopped. The Windows set of waits was
  added (`wlan.no_profile`, `wlan.ssid_absent`, `ip.dhcp_failed`, `ip.gateway_unreachable`, `dns.unreachable`,
  `internet.unreachable`), plus `link.no_carrier`: eno1 switched on needs a few seconds to negotiate, and the engine
  had stopped at "no cable" (needs_user) in between.
- **One lost ping blamed the router**: the gateway probe sent a single echo; on the busy WiFi one loss sent the
  engine into a needless reconnect. Now three echoes 0.2 s apart (any answer counts).
- **Idle cable port read as a DHCP failure**: eno1 disconnected by hand (or with autoconnect off) showed up as "the
  router gave no address". A NetworkManager cable port that is idle (state 30) while a profile for it is saved is now
  `net.not_connected` (reconnect) or `net.autoconnect_off` (`set_autoconnect`).
- **WiFi password on the command line**: the key now goes to `nmcli connection up ... passwd-file <0600 file>` (nmcli(1);
  NetworkManager saves agent-supplied system secrets), deleted right after; a new profile is added without the key
  first. Left: a rollback writes the *old* key back with `nmcli connection modify` (argv), only on undo.
- **One access point read as a crowd** (2026-11-29): enterprise access points send several network names from one
  radio (here four on channel 40), and the crowding count took each name for a neighbour, so every Internet click in
  the office ended "Many nearby WiFi networks use the same radio channel" (needs_user), even after a good repair. The
  scan now reads BSSIDs (`nmcli -f IN-USE,BSSID,CHAN,SIGNAL`) and counts names whose BSSID differs only in the last hex
  digit once per channel.
