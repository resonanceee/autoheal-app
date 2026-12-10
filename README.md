# Autoheal

Autoheal fixes PC and home network problems for people who are not technical. You click the problem, Autoheal finds
the cause and fixes it, and every fix can be undone.

Download: <https://autoheal.app/download/>

## What it fixes

- **Internet and WiFi.** WiFi off, wrong settings, broken drivers, DNS and proxy problems, and more. When the fault is
  not on your computer, Autoheal checks the router and the line to say so plainly: "is it even my computer?"
- **Sound**, **printers**, **Bluetooth**, **trackpad or mouse**, **battery**, **display**, **keyboard** and a
  **slow computer**.
- **Deleted files and folders** (Windows): finds them in the Recycle Bin, restore points and File History, and copies
  them back.

Every fix is journaled, so **Undo** puts things back as they were.

Right after install Autoheal runs a first scan, read-only, and offers to fix what it found. For a slow or older computer
a health sweep ranks what slows it down and offers the top fixes in one question. High processor use from a Microsoft
Defender scan gets a plain explanation, and hung apps on Windows are detected.

A small dot in the tray watches in the background. It flags problems it notices, and it never changes a setting you
may have chosen on purpose (WiFi or Bluetooth switched off, a dark screen): it only asks.

**Ask Autoheal** is a plain-language assistant for problems the built-in rules don't cover. Describe the problem in
your own words. It looks at the computer, then offers a one-line fix and does it only after you say Yes. It can close
stuck apps, several at once, or force quit one that no longer responds, again only after asking. It fixes an app that
isn't allowed to use the microphone or camera, and it answers follow-up questions about its last reply. Asked about
updates, it checks first and never says "up to date" without having looked. A simple greeting gets a reply without
running any checks.

You can also speak instead of typing. Speech to text runs on your computer with
[Whisper](https://github.com/ggml-org/whisper.cpp): the speech model is downloaded once, and your voice never leaves
the computer.

Languages: English, Italian, German, Russian.

## Platforms

| | Status |
|---|---|
| Windows 10 and 11 | Installer (`Autoheal_<version>_x64-setup.exe`). |
| macOS | Disk image. The app is self-signed, so the first launch needs one extra step: open it, then in System Settings > Privacy & Security click "Open Anyway". On first start it asks for your password once to set up its helper service. |
| Linux (Ubuntu, Debian) | `.deb` package, experimental. |

## Beta and the AI assistant

Autoheal is free during the beta. The rules engine works offline and needs no account.

Ask Autoheal uses a hosted AI service. During the beta that service needs an invite code, which the app asks for the
first time you use it.

You can also bring your own [OpenRouter](https://openrouter.ai/) key instead. Put one line in a file named
`openrouter.env`:

```
OPENROUTER_API_KEY=sk-or-v1-...
```

| OS | Key file |
|---|---|
| Windows | `C:\ProgramData\Autoheal\openrouter.env` |
| macOS | `/Library/Application Support/Autoheal/openrouter.env` |
| Linux | `/var/lib/autoheal/openrouter.env` (owned by root, mode 0600) |

The service reads the key from there (or from the `OPENROUTER_API_KEY` environment variable) and then talks to
OpenRouter directly. With a key of your own no invite code is needed.

## How it works

| Path | What |
|---|---|
| `crates/core` | The rules engine: probes that read the computer, fixes that change it, and a journal that makes every change undoable. Per-OS code in `win/`, `macos/`, `linux/`. |
| `crates/agent` | The AI tier behind Ask Autoheal: typed tools, filtered shell commands, and a judge that blocks risky ones. |
| `crates/cli` | The `autoheal` binary: the privileged background service (Windows service, launchd daemon, systemd unit), the watcher, and a command line for testing. |
| `app/` | The GUI: Tauri v2 and Svelte 5. It talks to the service; it never runs repairs itself. |
| `rules/` | The rules, in TOML: which finding leads to which fix, and the plain-language text people see. Translations in `locales/`. |
| `lab/` | Fault-injection scripts used to test fixes on real machines. |
| `eval/` | Scenarios and fixtures for testing the AI tier. `eval/gate/` is the release gate: reported conversations replayed on a simulated machine with the real models before a version is tagged. |
| `tools/` | Build and packaging scripts. |

Design notes: [docs/DESIGN.md](docs/DESIGN.md).

## Building from source

You need [Rust](https://rustup.rs/) (stable), [Node](https://nodejs.org/) and [pnpm](https://pnpm.io/), plus the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS. Speech to text builds whisper.cpp, so
you also need [CMake](https://cmake.org/) and a C/C++ compiler: on Windows install [LLVM](https://llvm.org/) (for
libclang), on Linux `cmake clang libasound2-dev`. macOS builds target macOS 10.15 or later.

Engine and tests:

```
cargo build
cargo test --workspace
```

Try a repair from the command line (needs admin or root):

```
cargo run -p autoheal -- fix --category internet --local
```

GUI in development mode:

```
cd app
pnpm install
pnpm tauri dev
```

Release packages:

| OS | Command | Output |
|---|---|---|
| macOS | `tools/build-macos.sh` (optional: `tools/macos/make-signing-identity.sh` once, for a stable signing identity) | `target/macos/` |
| Windows | `pnpm build` in `app\`, then `tools\build-installer.ps1` | `app\src-tauri\target\release\bundle\nsis\` |
| Linux | `bash tools/linux/build-deb.sh` | `app/src-tauri/target/release/bundle/deb/` |

## Privacy

The rules engine runs on your computer and sends nothing anywhere. What Ask Autoheal sends, and what it doesn't:
<https://autoheal.app/privacy/>

## License

Copyright (C) 2026 Resonance

This program is free software: you can redistribute it and/or modify it under the terms of the GNU Affero General
Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any
later version.

This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied
warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU Affero General Public License for more
details.

You should have received a copy of the GNU Affero General Public License along with this program (see
[LICENSE](LICENSE)). If not, see <https://www.gnu.org/licenses/>.

In plain words: free to use, change and share. If you share a changed version, you must share its source too.

The app shows its license, a link to its source code and the third-party notices in Settings. Third-party software
and its licenses: [app/static/THIRD_PARTY_LICENSES.txt](app/static/THIRD_PARTY_LICENSES.txt), regenerated (with a
license compatibility check) by `tools/licenses.sh`.

The hosted AI service for Ask Autoheal is a separate program and is not part of this repository.

## Trademarks

"Autoheal" and the "ah." logo are trademarks of the project owner. The AGPL license covers the code, not the name or
the logo: you may fork and share the code under the license, but a fork you distribute must use a different name and
logo, so that nobody mistakes it for Autoheal. Saying truthfully that your fork is "based on Autoheal" is fine.

## Maintainer

Autoheal is written and maintained by Yaroslav Rivny ([@resonanceee](https://github.com/resonanceee)).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).
