# Code signing and notarization

macOS: Apple Developer ID (individual membership) + notarization. Windows: Certum "Open Source Code Signing in the
Cloud" (SimplySign). Linux: unchanged (the .deb files carry only the updater's minisign signature).

Until the certificates are issued nothing changes: the Mac builds with "Autoheal Local Signing" (notarization skipped,
with a message) and the Windows setup ships unsigned (see "Before the certificates" below).

## One-time setup (owner)

### Apple

1. Certificates (you are the Account Holder, the only role that may create them). In Xcode: Settings > Accounts > add
   your Apple Account > select the team > Manage Certificates > **+** > **Developer ID Application**, then **+** >
   **Developer ID Installer**. Both go into the login keychain with their private keys. (Or on developer.apple.com:
   Certificates > + > Developer ID, with a CSR from Keychain Access > Certificate Assistant > Request a Certificate
   From a Certificate Authority, saved to disk; double-click the downloaded .cer.)
2. Check: `security find-identity -v` lists `Developer ID Application: <Name> (<TEAMID>)` and
   `Developer ID Installer: <Name> (<TEAMID>)`.
3. Back up both identities (Keychain Access > My Certificates > select > Export, .p12 with a strong password) somewhere
   safe and offline. A lost key means new certificates; grants then still survive (they follow the Team ID), but you
   lose time.
4. App-specific password: account.apple.com > Sign-In and Security > App-Specific Passwords > generate one named
   `autoheal-notary`.
5. Store it for notarytool (it asks for the password itself, validates it and keeps it in your keychain; it never goes
   into a file or the shell history):

   ```
   xcrun notarytool store-credentials autoheal-notary --apple-id <your Apple ID email> --team-id <TEAMID>
   xcrun notarytool history --keychain-profile autoheal-notary     # test: lists past submissions (none yet)
   ```

6. In `~/.zshrc` (or per release): `export AUTOHEAL_SIGN_IDENTITY="Developer ID Application: <Name> (<TEAMID>)"`.

### Certum (Windows)

1. Activate the certificate as Certum's activation email and manual say
   (files.certum.eu, "Open Source Code Signing in the cloud: Certificate activation").
2. Phone: the SimplySign app, logged in (it shows the one-time codes).
3. Lab laptop, in your own desktop session (not over ssh): install SimplySign Desktop (Certum's support downloads),
   then tray icon > **Connect to SimplySign** > your ID + the code from the phone. A card PIN, if you set one, is asked
   at the first signature.
4. signtool, if the check below says it is missing: `winget install -e --id Microsoft.WindowsSDK.10.0.26100`.
5. Optional: the thumbprint (SimplySign tray > Manage certificates > the certificate > Details > Thumbprint) in
   `setx AUTOHEAL_SIGN_THUMBPRINT <thumbprint>`. Without it the sign script picks the one valid code signing
   certificate whose subject contains "Open Source Developer".
6. Check without signing anything: `powershell -ExecutionPolicy Bypass -File C:\autoheal-dev\sign-<version>.ps1 -Check`
   (any build's script; it lists what is missing).

Limits: 5000 signatures a month (a release uses about 10: the service exe, the GUI exe, NSIS's plugin DLLs, the
uninstaller, the setup). The Open Source certificate is for open source, non-commercial software.

## Every release

macOS, on the release Mac:

```
tools/build-macos.sh            # AUTOHEAL_SIGN_IDENTITY = the Developer ID
```

It signs the service exe and the app (hardened runtime, secure timestamp, the microphone entitlement only), notarizes
the app (as a zip) and staples it, then builds the pkg (signed with the Developer ID Installer identity), the update
package (`.app.tar.gz` of the stapled app + `.sig`) and the DMG, notarizes and staples the pkg and the DMG, and ends
with Gatekeeper's verdict (`spctl`) on the app, the DMG and the pkg. Three notarizations: usually a few minutes each.
A failed one stops the build and prints Apple's log.

Windows:

1. Build as today (`tools\build-installer.ps1`, remotely). Output: the unsigned setup and
   `C:\autoheal-dev\sign-<version>.ps1`.
2. At the laptop: connect SimplySign Desktop (phone code), then in PowerShell:
   `powershell -ExecutionPolicy Bypass -File C:\autoheal-dev\sign-<version>.ps1`
   It checks SimplySign, the certificate and that the build is unchanged, signs `autoheal.exe` with signtool, bundles
   the setup again with Tauri signing the GUI exe, the uninstaller, the plugin DLLs and the setup (SHA-256, RFC 3161
   timestamp from http://time.certum.pl), runs `signtool verify /pa`, and writes `C:\autoheal-dev\sign-<version>.json`.
   Needs the internet (the timestamp).
3. On the Mac: `tools/windows-setup.sh <version> ../autoheal-site/src/static/download` fetches the signed setup,
   checks it against the laptop's record and only then makes its update signature (`tools/sign-update.sh`, which
   refuses a setup without an Authenticode signature).

Then as before: `tools/latest-json.sh`, version.json, deploy.

### Before the certificates

- Mac: `tools/build-macos.sh` with the default local identity, as today.
- Windows: copy the unsigned setup over and sign the update with `AUTOHEAL_UNSIGNED_SETUP=1 tools/sign-update.sh
  <setup.exe> <version>`.

## First Developer ID release: what users will see (release notes)

macOS permissions are tied to the app's signature. The new signature is Apple's, so permissions given to earlier
versions have to be given once more. Later releases keep them (they follow the Developer ID team, also across
certificate renewals).

Text for the release notes:

> **Autoheal is now signed and notarized by Apple** (Mac) **and signed with a code signing certificate** (Windows).
> New downloads open normally on a Mac, with no "Open Anyway" step.
>
> On a Mac, after updating:
> - Autoheal asks for your password once to update its helper, as with every update.
> - macOS asks again for the microphone the first time you speak to Autoheal.
> - If you let Autoheal change settings for you (Accessibility) or look for deleted files (Full Disk Access), give
>   that permission again when Autoheal asks. If System Settings already shows Autoheal (or "autoheal") switched on,
>   select it, click **–** to remove it, then add it again with **+** and switch it on.
> - macOS may show "Background Items Added" for Autoheal once.
>
> On Windows nothing changes, except that the installer and the update prompt now show the publisher's name.

Windows note (not for users): SmartScreen reputation is earned per certificate over time, so "Windows protected your
PC" can still appear for a while after the first signed release.

## Release test: Accessibility survives an update (issue #37)

On a real Mac, before publishing. The check (from 0.8.5 on):

```
open -n -W -g --stdout "$PWD/a11y.json" -a /Applications/Autoheal.app --args --a11y-status; cat a11y.json
# {"trusted":true,"path":"/Applications/Autoheal.app"}
```

`--a11y-status` prints AXIsProcessTrusted and the running bundle, then exits (no window, tray or single-instance
handover). Started through `open` (Launch Services, `-n` even while Autoheal runs) the app answers for itself; run
directly from a shell, macOS checks the shell's terminal app instead (TCC's responsible process).

The published previous release asks autoheal.app for updates, so the test uses that version rebuilt from its tag as a
test build: same Developer ID (so the same grant as the DMG), the release key, and a local update server.

1. `git worktree add ../prev v<previous>`, there `AUTOHEAL_UPDATE_BASE=http://127.0.0.1:8765 tools/build-macos.sh`.
   Install its DMG into /Applications, grant Accessibility once in System Settings, and check: the command above says
   `trusted` true (a previous release without the flag: one Ask Autoheal take-control run works).
2. Serve the release candidate (this repo's `tools/build-macos.sh` output, signed with the release key):

   ```
   mkdir -p ~/rc-site/download && cp target/macos/Autoheal-<rc>.app.tar.gz* ~/rc-site/download/
   AUTOHEAL_UPDATE_BASE=http://127.0.0.1:8765 tools/latest-json.sh <rc> ~/rc-site/download > ~/rc-site/latest.json
   # version.json: the site's, with macos.version = <rc>
   python3 -m http.server 8765 -d ~/rc-site
   ```

   In the previous app: "Update now".
3. Without touching System Settings: the command says `trusted` true and `path` `/Applications/Autoheal.app`, one
   take-control run works, and TCC logged no stale requirement:
   `log show --last 15m --predicate 'subsystem == "com.apple.TCC"' | grep -c "Failed to match existing code requirement"`
   says 0.
4. Again from step 1 with old Autoheal DMGs mounted (`open` two or three, one of them 0.7.x): the grant must still
   follow /Applications/Autoheal.app.

Also before publishing: `codesign -dr - <candidate>.app` must print the same designated requirement as the published
release (`identifier "com.autoheal.app" and anchor apple generic and ... certificate leaf[subject.OU] = "8986PYU3W7"`).
TCC stores it with the grant: a build with another one (0.6.0 and 0.7.0 were signed with the self-signed "Autoheal
Local Signing") finds the switch on but AXIsProcessTrusted false, and turning the switch off and on does not help; only
removing the row with − and adding the app again does (the guide says so after "I did it", issue #37).

## Technical notes

- Entitlements (`tools/macos/entitlements.plist`): only `com.apple.security.device.audio-input` (speech to text).
  Accessibility and Full Disk Access are user grants in TCC, with no entitlement. The app sends no Apple Events itself
  (the helper prompt runs `/usr/bin/osascript` `do shell script`, which drives no other app). WKWebView runs JavaScript
  in its own WebContent process, so no JIT entitlement.
- TCC clients: the app (`com.autoheal.app`: microphone, Accessibility) and the root service
  (`/Library/PrivilegedHelperTools/autoheal`, identifier `com.autoheal.service`: Full Disk Access). Both had the
  designated requirement `certificate root = H"<Autoheal Local Signing>"`; Developer ID makes it
  `anchor apple generic … certificate leaf[subject.OU] = <TEAMID>`, so the old grants don't match (Apple TN3127). macOS
  may keep showing the old entries switched on; `tccutil reset <service> com.autoheal.app` or remove-and-add clears
  them.
- Helper: nothing pins a signing identity. The app checks root's copy of the service exe by its SHA-256 compiled into
  the app (`helper.rs`), and the service checks callers by uid (`getpeereid`). The first Developer ID app finds a
  service of another build (`AUTOHEAL_BUILD`) and sets the helper up again behind the usual password prompt, which
  rewrites `/Library/PrivilegedHelperTools/autoheal` with the Developer ID-signed exe and restarts the daemon.
- Updater: it checks the minisign signature only. On macOS it unpacks the `.app.tar.gz` itself (no quarantine), and
  that archive holds the notarized, stapled app.
- notarytool's exit status on a rejected submission is undocumented; `build-macos.sh` reads the JSON `status` and
  treats anything but `Accepted` as a failure.
- Signing over ssh: SimplySign Desktop is a tray app in the logged-in session. Whether signtool reaches it from ssh or
  a scheduled task is untested, hence the sign script at the laptop.

## Phones

**Android (sideloaded APK on autoheal.app, Google Play later).** The release key is
`~/.config/autoheal/android-release.jks` (PKCS12, alias `autoheal`, RSA 4096, 10000 days), its password in
`~/.config/autoheal/android-keystore.properties` (`password`, `keyAlias`, `storeFile`); both outside the repo, mode
600. `app/src-tauri/gen/android/app/build.gradle.kts` reads that file (or the one `AUTOHEAL_ANDROID_SIGNING` names);
without it the release APK is unsigned. Back both files up offline: an APK signed with another key can't update an
installed one, so losing them means every tester reinstalls. Build: `cd app && pnpm tauri android build --apk --target
aarch64` (needs `JAVA_HOME` of JDK 17, `ANDROID_HOME`, `NDK_HOME`); check with `apksigner verify --print-certs`. For
Google Play, enroll this key as the upload key (Play App Signing).

**iPhone (App Store).** Automatic signing with the App Store Connect API key (Team 8986PYU3W7): `APPLE_API_ISSUER`,
`APPLE_API_KEY` (Key ID) and `APPLE_API_KEY_PATH` (`~/.appstoreconnect/private_keys/AuthKey_<KEYID>.p8`), then
`pnpm tauri ios build --export-method app-store-connect --build-number <n>` and `xcrun altool --upload-app --type ios
--file src-tauri/gen/apple/build/arm64/Autoheal.ipa --apiKey <KEYID> --apiIssuer <ISSUER>`. Every upload needs a new
build number.
