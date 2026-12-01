#!/bin/bash
# Builds the macOS downloads: the service exe (release, never the `lab` feature), the GUI (Tauri .app) with the service
# exe inside it, both signed with one identity, then
#   Autoheal-<version>.dmg  what people download: the app and an Applications link to drag it onto. No installer runs,
#                           so the app sets up its helper (the root launchd service) itself on first start, after the
#                           macOS password prompt (app/src-tauri/src/helper.rs). Signed with the same identity.
#   Autoheal-<version>.pkg  the same app as an Installer package whose postinstall runs `autoheal service install`
#                           (tools/macos/scripts/postinstall): for scripted and managed installs (`sudo installer`,
#                           ssh to the lab Macs), where nobody is at the screen to answer the app's prompt.
# Needs Xcode command line tools (codesign, swift for the DMG's Finder layout), cargo, pnpm; hdiutil and tiffutil ship
# with macOS. Output: $OUT (default target/macos/).
#
# SIGNING: AUTOHEAL_SIGN_IDENTITY (default "Autoheal Local Signing", made by tools/macos/make-signing-identity.sh;
# "-" = ad hoc, privacy permissions then reset on every build). The same identity on every build keeps macOS privacy
# permissions across rebuilds.
# APPLE DEVELOPER ID (parked, notarization off): set AUTOHEAL_SIGN_IDENTITY="Developer ID Application: <name> (<team>)"
# (secure timestamps are added for it, the DMG included); then sign the pkg with `productsign --sign "Developer ID
# Installer: ..."` and notarize the DMG and the pkg with `xcrun notarytool submit <file> --keychain-profile <profile>
# --wait` + `xcrun stapler staple <file>`. With a Team ID the daemon could also move to SMAppService
# (docs/DESIGN.md).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
id=${AUTOHEAL_SIGN_IDENTITY:-Autoheal Local Signing}
version=${1:-$(/usr/bin/plutil -extract version raw -o - "$root/app/src-tauri/tauri.conf.json")}
target=${CARGO_TARGET_DIR:-$root/target}
out=${OUT:-$root/target/macos}

# One id for the service and the app built here: the app sets its helper up again when the running service is another
# build, so dragging a new app over an older one of the same version also updates the helper (helper.rs).
export AUTOHEAL_BUILD
now=$(date -u +%Y%m%d%H%M%S)
AUTOHEAL_BUILD="$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo local)-$now"
# CFBundleVersion grows with every build (date.time, two integers as Apple wants), so LaunchServices sees a new app and
# Finder, the Dock and the app switcher pick up a changed icon; CFBundleShortVersionString stays the version.
bundle_version="${now:0:8}.$((10#${now:8}))"
cargo build --release -p autoheal --manifest-path "$root/Cargo.toml"
exe="$target/release/autoheal"
# Release gate: a lab build lets the lab pause the watcher with a LAB_LOCK file and serve other sockets.
for bad in LAB_LOCK autoheal-lab AUTOHEAL_PIPE; do
  if LC_ALL=C grep -q -a -F "$bad" "$exe"; then echo "$exe contains '$bad': that is a lab build, refusing to ship it" >&2; exit 1; fi
done

if [ "$id" != - ] && ! security find-identity -p codesigning | grep -q -F "\"$id\""; then
  echo "No code signing identity \"$id\": run tools/macos/make-signing-identity.sh (or AUTOHEAL_SIGN_IDENTITY=- for ad hoc)" >&2
  exit 1
fi
ts=--timestamp=none
case "$id" in "Developer ID Application:"*) ts=--timestamp ;; esac

mkdir -p "$out"
stage=$(mktemp -d "$out/stage.XXXXXX")
mnt="$stage/mnt"
trap '[ -d "$mnt" ] && hdiutil detach -quiet -force "$mnt" 2>/dev/null; rm -rf "$stage"' EXIT

# The service exe is signed before the app is built: the app carries the SHA-256 of the exact files it may run as root
# (the signed exe and uninstall.sh) and checks root's own copy against them first (helper.rs).
cp "$exe" "$stage/autoheal"
chmod 755 "$stage/autoheal"
codesign --force --options runtime $ts --identifier com.autoheal.service --sign "$id" "$stage/autoheal"
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
export AUTOHEAL_HELPER_SHA256 AUTOHEAL_UNINSTALL_SHA256
AUTOHEAL_HELPER_SHA256=$(sha "$stage/autoheal")
AUTOHEAL_UNINSTALL_SHA256=$(sha "$root/tools/macos/uninstall.sh")

# tauri.conf.json's beforeBuildCommand builds the frontend (pnpm build).
(cd "$root/app" && pnpm install --frozen-lockfile && pnpm tauri build --ci --bundles app --no-sign \
  --config "{\"bundle\":{\"macOS\":{\"bundleVersion\":\"$bundle_version\"}}}")
app="$root/app/src-tauri/target/release/bundle/macos/Autoheal.app"
[ -n "${CARGO_TARGET_DIR:-}" ] && app="$CARGO_TARGET_DIR/release/bundle/macos/Autoheal.app"
cp "$stage/autoheal" "$app/Contents/MacOS/autoheal"
cp "$root/tools/macos/uninstall.sh" "$app/Contents/Resources/uninstall.sh"
chmod 755 "$app/Contents/MacOS/autoheal" "$app/Contents/Resources/uninstall.sh"
# The bundle's seal covers the (already signed) service exe and the uninstall script. The entitlement lets the hardened
# runtime use the microphone (chat speech to text).
codesign --force --options runtime $ts --entitlements "$root/tools/macos/entitlements.plist" --sign "$id" "$app"
codesign --verify --strict --deep --verbose=1 "$app"
[ "$(sha "$app/Contents/MacOS/autoheal")" = "$AUTOHEAL_HELPER_SHA256" ] || { echo "signing the app changed the service exe" >&2; exit 1; }

# pkg
mkdir -p "$stage/root/Applications"
# Without extended attributes (provenance, quarantine): pkgbuild would ship them as ._* AppleDouble entries.
ditto --norsrc --noextattr --noqtn "$app" "$stage/root/Applications/Autoheal.app"
pkgbuild --analyze --root "$stage/root" "$stage/component.plist"
# Never "relocate" the install to wherever another copy of the app was found (a dev build): always /Applications.
/usr/bin/plutil -replace 0.BundleIsRelocatable -bool NO "$stage/component.plist"
pkgbuild --root "$stage/root" --component-plist "$stage/component.plist" --scripts "$root/tools/macos/scripts" \
  --identifier com.autoheal.pkg --version "$version" --install-location / "$stage/Autoheal-component.pkg"
productbuild --identifier com.autoheal.pkg --version "$version" --package "$stage/Autoheal-component.pkg" "$out/Autoheal-$version.pkg"

# DMG: the app, an Applications link and a hidden background picture (1x + 2x in one TIFF) on an HFS+ volume. Finder's
# window layout (.DS_Store) is written by tools/macos/dmg/layout.swift on the mounted read-write image, which is then
# compressed (UDZO: any macOS version) and signed. Positions are icon centres in the 660x400 window, high enough that
# the labels still show when Finder adds its toolbar, path bar and status bar (the user's settings may keep them on).
dmg="$stage/dmg"
mkdir -p "$dmg/.background"
ditto --norsrc --noextattr --noqtn "$app" "$dmg/Autoheal.app"
ln -s /Applications "$dmg/Applications"
tiffutil -cathidpicheck "$root/tools/macos/dmg/background.png" "$root/tools/macos/dmg/background@2x.png" \
  -out "$dmg/.background/background.tiff"
hdiutil create -quiet -ov -fs HFS+ -volname Autoheal -srcfolder "$dmg" -format UDRW "$stage/rw.dmg"
mkdir "$mnt"
hdiutil attach -quiet -readwrite -noverify -noautoopen -nobrowse -mountpoint "$mnt" "$stage/rw.dmg"
swift "$root/tools/macos/dmg/layout.swift" "$mnt" .background/background.tiff 660 400 Autoheal.app 170 200 Applications 490 200
hdiutil detach -quiet "$mnt" || hdiutil detach -quiet -force "$mnt"
rmdir "$mnt"
hdiutil convert -quiet "$stage/rw.dmg" -format UDZO -imagekey zlib-level=9 -ov -o "$out/Autoheal-$version.dmg"
codesign --force $ts --identifier com.autoheal.dmg --sign "$id" "$out/Autoheal-$version.dmg"
codesign --verify --verbose=1 "$out/Autoheal-$version.dmg"
# The Tauri bundle left in target/ has the app's bundle id: macOS may launch it instead of /Applications/Autoheal.app,
# and that stale app then "updates" the helper back to its own older build. Unregister and remove it.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -u "$app" 2>/dev/null || true
rm -rf "$app"
echo "$out/Autoheal-$version.dmg"
echo "$out/Autoheal-$version.pkg"
