# macOS fault lab

Fault injection on the user's own Mac (MacBook, arm64, macOS 26.7.3, Wi-Fi only), mirroring `lab.sh` /
`cat-linux.sh`. It is a daily machine shared by several agents: no network change ever, every fault restored and
diffed against a snapshot, faults kept small (lab-only engine knobs instead of filling the disk or the memory).

## Files

| file | what |
|---|---|
| `lab/macos/lab.sh` | dispatcher: `snapshot [<category>]`, `inject <fault>`, `restore [<category>]`, `check [<category>]`, `status`, `list`, `undo-all`. JSON out. Sources every `cat-*.sh`. |
| `lab/macos/catlib.sh` | shared helpers for the cat files (`as_user`, `save_once`/`saved`/`has_saved`/`forget`, `user_default`/`restore_default`) |
| `lab/macos/cat-<category>.sh` | faults of one category (contract below); this branch: `audio`, `printer`, `slow`, `internet` (guard only) |
| `lab/macos/ah-audio.swift` | Core Audio helper (`get`, `set <out\|in> <uid> mute\|vol <v>`), compiled into the lab dir on first use |
| `lab/macos/root-batch.sh` | per fault: snapshot, inject, `diagnose` + `quick-check`, `fix` (a `confirm_*` question answered yes in a second run), check, `rollback` of both runs, check, restore + diff. Needs root for the fix half (`sudo bash lab/macos/root-batch.sh [fault...]`); without root it runs the diagnose half only. |

Engine: `cargo build -p autoheal --features autoheal/lab` in the worktree; `target/debug/autoheal`. Lab runs set
`AUTOHEAL_DATA` to `<lab dir>/engine-data` (journal and reports), never `/Library/Application Support/Autoheal`.

## Protocol

- **Lab dir** `~/Library/Application Support/autoheal-lab/` of the console user (also when run as root): `LAB_LOCK`,
  `state/` (fault state, `snapshot/<category>.txt`, `engine.env`), `CHANGES.md`, `bin/` (compiled helpers, script
  copies), `results/`. Root runs give everything back to the user except `engine-data/` (the engine refuses a data
  folder root doesn't own).
- **Lock** `LAB_LOCK`: line 1 fault, 2 UTC time, 3 owner (`AH_OWNER`, default the git branch), 4 category. Created
  atomically (`set -C`); `inject` refuses while it exists, `restore` removes it only when the check is healthy and
  the snapshot diff is empty.
- **Snapshot** per category (`snapshot <category>`, required before its first inject): the optional
  `snapshot_<category>` text (exact Core Audio mute/volume per default device; queue name + paused + accepting from
  `lpoptions`; `pmset -g custom` lowpowermode per source, hog count, filler) plus the check.
- **Dead-man**: `inject` arms a restore after `AH_DEADMAN_MIN` minutes (20). As the user: a LaunchAgent
  `~/Library/LaunchAgents/com.autoheal.lab.deadman.plist` bootstrapped into `gui/<uid>` (`RunAtLoad`, no
  `KeepAlive`; it polls the wall clock, so time asleep counts, and a reboot re-runs it at login). As root: a
  background process. It runs `lab.sh restore` from a copy of the scripts (`bin/<owner>/`), so a branch switch can't
  break it; a normal restore boots it out and deletes the plist. Tested: with `AH_DEADMAN_MIN=1` and no restore, it
  put the speaker volume back to the exact float after 60 s.
- **Change log** `CHANGES.md`: `- <UTC> | <owner> | <what> | undo: <command>` for every inject (undo: `restore
  <category>`), the dead-man plist and the lab print queue. `lab.sh undo-all` replays every undo, newest first (all
  idempotent), then drops the lock.
- **needs-root**: `# needs-root` directly above `inject_<fault>()`; `lab.sh` refuses it unless run as root. There is
  no sudo password for agents: root faults and every engine fix go through `root-batch.sh`, run once by the user.

### Category file contract

`cat-<category>.sh` sources `catlib.sh`, then only defines functions (the LAB test in
`crates/core/src/macos/categories.rs` checks the shape):

- `faults_<category>() {` one `printf 'fault_id\tdescription\n'` line per fault, in the order of the `inject_`
  functions
- `inject_<fault>() {` makes the fault, saving what restore needs under `$LAB_STATE/`; non-zero = not injected
  (lab.sh then runs the category's restores); errors on stderr
- `restore_<fault>() {` puts back what inject saved whatever the engine did; idempotent, a no-op without its state;
  prints one line per action
- `check_<category>() {` prints one JSON object with `healthy` true/false and details; read-only
- optional `snapshot_<category>`: restorable state as stable text, diffed by `restore`
- `log_change "<what>" "<undo>"` for changes besides the fault state
- lab-only engine knobs go to `$LAB_STATE/engine.env` (`NAME=value` lines); `root-batch.sh` passes them to the engine

## Internet faults: plan only (not run on this Mac)

The lab Mac reaches everything over Wi-Fi, so these are **not implemented**: `cat-internet.sh` lists them and every
inject refuses unless the default route leaves through a wired interface (`route -n get default` vs the Wi-Fi port of
`networksetup -listallhardwareports`), and then still says "not implemented". On a wired lab Mac: run the engine with
`--iface en0` so it never touches the Ethernet service; snapshot `networksetup -getinfo/-getdnsservers/-getwebproxy/
-getsecurewebproxy/-getsocksfirewallproxy/-getautoproxyurl`, `/etc/hosts`, `pfctl -s info`, `netstat -rnf inet`;
never `networksetup -setairportpower` on a Mac reached over Wi-Fi. Internet was verified diagnose-only (below).

Expected root cause -> first fix:

| fault | inject | restore | expected |
|---|---|---|---|
| `wifi_off` | `networksetup -setairportpower en0 off` | `... on` | `wlan.radio_off` -> `radio_on`, fixed |
| `service_disabled` | `networksetup -setnetworkserviceenabled Wi-Fi off` | `... on` | `adapter.disabled` -> `enable_wifi_service`, fixed |
| `service_removed` | `networksetup -removenetworkservice Wi-Fi` | `networksetup -createnetworkservice Wi-Fi en0` | `adapter.no_service` -> `add_wifi_service`, fixed |
| `ipv4_off` | `networksetup -setv4off Wi-Fi` | `networksetup -setdhcp Wi-Fi` | `ip.ipv4_off` -> `use_dhcp`, fixed |
| `static_ip_bad` | `networksetup -setmanual Wi-Fi 10.9.9.9 255.255.255.0 10.9.9.1` | `-setdhcp Wi-Fi` | `ip.static_bad` -> `use_dhcp`, fixed |
| `dns_bad` | `networksetup -setdnsservers Wi-Fi 192.0.2.53` | `-setdnsservers Wi-Fi Empty` | `dns.unreachable` -> `reset_dns`, fixed |
| `proxy_bad` | `networksetup -setwebproxy Wi-Fi 127.0.0.1 9` (+ `-setsecurewebproxy`) | `-setwebproxystate Wi-Fi off` | `proxy.dead` -> `disable_proxy`, fixed |
| `pac_bad` | `networksetup -setautoproxyurl Wi-Fi http://127.0.0.1:9/p.pac` | `-setautoproxystate Wi-Fi off` | `proxy.dead` -> `disable_proxy`, fixed |
| `hosts_hijack` | append `10.9.9.9 captive.apple.com www.apple.com` to `/etc/hosts` | copy back snapshot | `dns.hosts_hijack` -> `clean_hosts`, fixed |
| `route_hijack` | `route -n add -net 0.0.0.0/1 <dead on-link ip>` + `128.0.0.0/1` (`-ifscope` not used) | `route -n delete ...` | `ip.route_hijack` -> `remove_bad_routes`, fixed |
| `pf_block` | `echo 'block drop out quick on en0 all' \| pfctl -a com.apple/autoheal-lab -f -` then `pfctl -E` | `pfctl -a com.apple/autoheal-lab -F all`; `pfctl -X <token>` | `fw.outbound_block` -> `disable_packet_filter`, fixed |
| `disassociated` | `sudo wdutil` has no disassociate; use a tiny CoreWLAN helper (`CWInterface.disassociate`) | auto-join, or `networksetup -setairportnetwork` | `wlan.not_connected` -> `connect_wifi`, fixed |
| `wrong_password` | change the router's PSK on a lab AP (or a phone hotspot) | change it back | `wlan.not_connected` -> `connect_wifi` -> needs_user `wifi_password`, fixed with `--answer` |
| `network_forgotten` | `networksetup -removepreferredwirelessnetwork en0 <SSID>` + disassociate, with only an out-of-range network saved | re-add by joining | `wlan.ssid_absent`, not_your_fault |
| `vpn_dead` | a utun with unscoped `0/1`+`128.0/1` to a dead peer (e.g. WireGuard with an unreachable endpoint) | disconnect the VPN | `ip.vpn_blocking`, needs_user |
| `upstream_no_internet` | phone hotspot with mobile data off | | `internet.unreachable`, not_your_fault |

## Category faults (`cat-audio.sh`, `cat-printer.sh`, `cat-slow.sh`)

| fault | injection | restore |
|---|---|---|
| `speaker_muted` | Core Audio `kAudioDevicePropertyMute` = 1 on the default output (`ah-audio`) | exact mute + float volume saved before |
| `speaker_volume_zero` | `kAudioHardwareServiceDeviceProperty_VirtualMainVolume` = 0 on the default output | same |
| `mic_muted` | mute = 1 on the default input (the built-in mic has a mute control) | same |
| `mic_volume_zero` | virtual main volume = 0 on the default input | same |
| `printer_paused` | throwaway queue `autoheal_lab` (`lpadmin -p autoheal_lab -v socket://127.0.0.1:9 -P Generic.ppd -E`), then `cupsdisable` | `cancel -a`, `lpadmin -x` |
| `printer_rejecting` | the same queue, `cupsreject` | same |
| `print_job_stuck` | the same queue enabled, `lp` a one-line page; the socket backend keeps retrying the closed port, so the job stays "processing" (state 5) until it passes the engine's 10 minutes; inject waits 630 s | same |
| `cpu_hog` (root) | `autoheal-lab-hog cpu 7` (C, threads on 70% of the 10 cores) as the user, `renice 0` (agent shells run at nice 5-10 and the hog inherits it; the engine rightly ignores a hog at nice > 0); exits by itself after 5 min | `pkill` |
| `memory_hog` | `autoheal-lab-hog mem 6144` (a quarter of the RAM, `arc4random_buf` so the compressor can't shrink it) as the user, exits after 5 min; knob `AUTOHEAL_LAB_MEM_LEVEL` = level after + 5 | `pkill` |
| `disk_full` | `mkfile 2g` in `~/Library/Caches/autoheal-lab-fill/` dated 30 days back; knob `AUTOHEAL_LAB_DISK_MIN_GB` = free after + 2 | `rm -rf` the folder |
| `low_power_mode` (root) | `pmset -c lowpowermode 1` (on the charger) | `pmset -b/-c lowpowermode` back to the saved per-source values |

No sudo needed for the CUPS tools: as a member of `admin`/`_lpadmin`, `lpadmin`, `cupsdisable`, `cupsreject`,
`cupsenable`, `cupsaccept` and `cancel` all work on the lab queue. `lpstat` text is localized even with `LC_ALL=C`
(CUPS follows the user's language: German here), so the lab reads `lpoptions -p <queue>` (raw `printer-state`,
`printer-is-accepting-jobs`) and `lpstat -e` (names only).

Not lab-made here: `cups_disabled` (`launchctl bootout system/org.cups.cupsd` is a system service on the user's Mac;
the engine's `start_cups` also writes a launchd override under /var/db), `slow.too_hot`, `audio.no_speaker` /
`audio.no_mic` (unplug by hand), `printer.none` (the user has a printer). The `disk_full` fix is not run here:
`clean_temp_files` deletes every cache/temp file older than a week in `/private/var/tmp`, `/Library/Caches` and
`~/Library/Caches` (the user's real ones too), and `empty_trash` empties the user's Trash: diagnose only.

### Results 2026-11-28 (lab build of `mac-lab`, `root-batch.sh` run by the user with sudo, on the charger)

"rollback" = `autoheal rollback <run_id>` of the fix runs; "fault back" = the lab check is broken again.
Every fault was broken after inject, and after `restore` the check was healthy with an empty snapshot diff
(speaker 0.37500003 and mic 0.5254902 back to the exact float).

| fault | engine root cause | actions | status | lab check after fix | rollback | diagnose ms | quick-check flag, ms |
|---|---|---|---|---|---|---|---|
| speaker_muted | audio.speaker_muted | unmute_speakers:applied | fixed | yes | fault back | 48 | yes, 45 |
| speaker_volume_zero | audio.speaker_volume_low | turn_up_speakers:applied (0.0 -> 0.5) | fixed | yes | fault back | 52 | yes, 50 |
| mic_muted | audio.mic_muted | unmute_microphone:applied | fixed | yes | fault back | 45 | yes, 56 |
| mic_volume_zero | audio.mic_volume_low | turn_up_microphone:applied (0.0 -> 0.8) | fixed | yes | fault back | 53 | yes, 50 |
| cpu_hog | slow.cpu_hog | lower_priority:applied (renice 20) | fixed | yes | fault back | 237 | yes, 199 |
| memory_hog | slow.memory_low | 1st run: close_app:skipped (see engine fixes). Re-run 11-29 with the footprint: `confirm_close_app` asked; yes: close_app:applied (hog quit) | failed (memory not back yet at the re-check; `wait` added) | yes | nothing journaled (a quit program can't come back) | 76 | yes, 100 |
| disk_full | slow.disk_full | - (diagnose only) | - | - | - | 27 | yes, 81 |
| low_power_mode | slow.power_saver | low_power_off:applied (`pmset -c` only) | fixed | yes | fault back | 152 | yes, 139 |
| printer_paused | printer.paused | resume_printer:applied | fixed | yes* | fault back | 74 | no (by design) |
| printer_rejecting | printer.rejecting | accept_jobs:applied | fixed | yes* | fault back | 72 | no (by design) |
| print_job_stuck | printer.stuck_jobs | clear_stuck_jobs:applied | fixed | yes | nothing journaled (a cancelled job can't come back) | 74 | yes, 18 |

\* the first batch printed `null`: the printer check then counted the lab queue itself as a symptom (the engine's
fix leaves the queue in place, correctly). The check now looks at symptoms only and the snapshot diff catches a
leftover queue; the re-run 2026-11-29 read `yes` for both.

A re-run once printed `fix: null` for every fault: the root engine refused its data folder (`engine-data` was owned
by the user because older `lab.sh` copies in `bin/<owner>/` chown the whole lab dir on exit). The engine prints such
errors as `{"error": ...}` on stdout; `root-batch.sh` now shows them and gives `engine-data` back to root first.

The audio fixes ran as root (sudo from the user's Terminal) and Core Audio accepted the writes: that answers the
open question for root under sudo, not yet for a launchd daemon with no session.

Healthy Mac, the lab build as the user (3 runs): `diagnose` internet 760 ms (13 findings, all ok), audio 70 ms,
printer 96 ms, slow 218 ms; `quick-check` audio 51-56 ms, printer 5-25 ms, slow 95-138 ms, internet 0 ms (no
macOS internet quick check yet: `quick::quick_check` returns nothing for internet on macOS). The printer quick check
leaves paused/refusing queues to the full check (mac-cats-1's choice, as on Linux).

### Engine fixes from this lab

- **The program holding the memory was invisible** (`memory_hog`): the probe ranked programs by resident size
  (`ps rss`). Under pressure macOS compresses and pages out an app's idle memory, so the hog holding 6 GB showed
  375 MB resident and `close_app` found no program to offer (`skipped`, run `failed`). The probe now uses the
  physical footprint (`proc_pid_rusage` `ri_phys_footprint`, Activity Monitor's "Memory" column): the hog shows
  6171 MB and is named. Test: `footprint_counts_memory_held`.
- **Memory "not freed" right after quitting the hog**: the re-check ran at once, before macOS had taken the memory
  back, so a successful quit read `failed`. `slow.memory_low` now has a `wait` line ("Waiting for the memory to be
  freed…", it/de/ru too): the engine re-checks every 2 s for up to 30 s after the fix.
- **Low Power Mode fix switched off the battery setting too**: `low_power_off` ran `pmset -a lowpowermode 0`. This Mac
  keeps Low Power Mode on for battery only (the user's choice); a fix made on the charger cleared it. It now turns off
  only the source in use (`pmset -g ps`), all that are on when unknown. Test: `low_power_off_keeps_the_other_source`.
- Lab knobs (lab builds only): `AUTOHEAL_LAB_DISK_MIN_GB` and `AUTOHEAL_LAB_MEM_LEVEL` in `macos/slow.rs`, like the
  Linux disk knob.

Found by the lab, not changed: on battery this Mac's own Low Power Mode is active, so `diagnose --category slow`
reports `slow.power_saver` and the quick check flags it every round while unplugged; per the user-intent rule it
probably belongs in NOT_FLAGGED (or `maybe_deliberate`). Agent shells run at nice 5-10, so anything a background
agent starts is invisible to `cpu_hog` (correct for the engine; the lab renices its hog as root).

## Open questions

- Does `networksetup -setairportnetwork en0 <SSID>` (no password) join with the System keychain password
  when run as root from a daemon? (`connect_wifi` relies on it; otherwise it asks for the password.)
- Does a root process get `scanForNetworksWithName` results (names hidden) usable for `associateToNetwork`?
- Does `pfctl -a '*' -s rules` list rules of anchors loaded under `com.apple/*`?
- Does a service switched off with `-setnetworkserviceenabled ... off` show `__INACTIVE__` under
  `Setup:/Network/Service/<id>` in the dynamic store (what `adapter.disabled` reads), and does
  `-setv4off` leave `ConfigMethod` absent or `Off` (what `ip.ipv4_off` reads)?
- Does Core Audio accept `kAudioHardwareServiceDeviceProperty_VirtualMainVolume` writes from root
  (no user session audio context)? Under sudo from the user's Terminal: yes (all four audio fixes). From the
  launchd daemon: still open (the mac-service daemon run).
