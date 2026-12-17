# "Do it for me" recipes (Android)

A recipe changes one setting in Android's own Settings app for the user, after they said yes in Autoheal. Recipes are
data: `app/src/main/assets/recipes/<recipe>.<variant>.json`, one file per variant. Adding a brand or a model is adding a
file; the matcher (`Recipes.kt`) and the runner (`AutohealAccessibility.kt`) don't change.

Official intents come first (`Settings.Panel`, `ACTION_*_SETTINGS`, app details, uninstall): a recipe is only for a
change no intent can make (Android lets no app switch Wi-Fi itself since API 29).

## File format

```json
{
  "recipe": "wifi_on",
  "variant": "aosp",
  "note": "Where it was tested, or why it is unverified.",
  "match": {},
  "verify": "wifi_enabled",
  "steps": [
    { "open": "wifi_settings", "timeout_ms": 5000 },
    { "toggle": { "want": true, "role": "switch",
                  "texts": { "en": ["Use Wi-Fi"], "de": ["WLAN verwenden"], "*": ["Wi-Fi", "WLAN"] },
                  "ids": ["com.android.settings:id/switchWidget"] },
      "timeout_ms": 5000 },
    { "back": true }
  ]
}
```

| Field | Meaning |
|---|---|
| `recipe` | What it does (`wifi_on`, `bluetooth_on`); the Rust fix asks for it by this name. |
| `variant` | Name for reports and telemetry (`aosp`, `samsung-oneui`, `xiaomi-hyperos-14`). |
| `match` | Which phones the variant is for; all fields optional, all must hold. Empty: the AOSP default. |
| `verify` | The platform check that says it worked (`AutohealPlugin.verify`): `wifi_enabled`, `bluetooth_enabled`. Never the tap. |
| `steps` | Run in order; the first that fails stops the recipe. |
| `note` | Free text for people; ignored by the code. |

`match` fields: `manufacturer`, `brand` (lists, any case, `Build.MANUFACTURER` / `Build.BRAND`), `skin` (list; an entry
matches the start of the detected skin, e.g. `"oneui"` fits `"oneui 7.0"`; skins come from system properties:
`oneui`, `miui`, `hyperos`, `coloros`, `emui`, `magicos`, empty on AOSP/Pixel), `model` (list of regexes on
`Build.MODEL`), `min_sdk`, `max_sdk`.

The most specific fitting variant wins: model 8, skin 4, manufacturer or brand 2, SDK bounds 1; ties go to the first
file. Every recipe must have an AOSP default (`RecipesTest.shippedRecipesParseAndHaveADefault`).

Steps:

| Step | Does |
|---|---|
| `{"open": "<screen>"}` | Starts an intent (`AutohealPlugin.intentsFor`: `wifi_settings`, `bluetooth_settings`, `wifi_panel`, `internet_panel`, ...) and waits for its window. |
| `{"toggle": {selector, "want": true}}` | Finds the switch and sets it to `want`; no tap when it already is. |
| `{"click": {selector}}` | Finds a node and clicks it (a row that opens a sub page). |
| `{"back": true}` | Android's Back. |

`timeout_ms` (default 4000) is how long a step looks for its node.

Selector: `texts` are labels per language (the phone's language first, then `"*"`), compared whole with the node's text
or content description, case and dash style ignored (Android writes "Wi‑Fi" with a non-breaking hyphen). `ids` are
resource ids, tried after the labels. `role: "switch"` means the checkable node in the label's row (up to three levels
up); `"any"` the node itself. `scroll: true` scrolls the list forward while it isn't on screen. Never coordinates: a
tap on the found node's bounds is used only when its row offers no click action (Android 16's Internet page).

## When a recipe fails

The runner answers `{recipe, variant, verified, failed_step, step_kind, reason, device}` (`reason`: `not_found`,
`click_failed`, `no_window`, `no_screen`, `not_verified`, `no_service`, `no_recipe`, `already`). Then:

1. The app opens the setting's own panel and the result's steps say what to tap there (rules/android/internet.toml).
2. The report keeps one technical line, e.g. `Recipe wifi_on (aosp) stopped at step 1 (toggle: not_found) on Xiaomi
   23090RA98G, Android 14 (API 34, hyperos OS1.0).` (History, saved report).
3. If the user shares with the beta (Settings, on by default), the same JSON goes to the proxy's telemetry as a
   `recipe_failed` event (`crates/android/src/lib.rs`, `send_recipes`); the proxy refuses it until the device has an
   invite code. logcat tag `Autoheal` also prints the screen's outline on `not_found`: what to write the new
   variant from.

## Testing on the emulator

```sh
adb shell svc wifi disable && adb shell svc data disable   # then Internet in Autoheal, answer Yes
adb shell settings get global wifi_on                      # 1 = the recipe worked
cd app/src-tauri/gen/android && ./gradlew :app:testUniversalDebugUnitTest   # matcher tests
```

## Open questions

- `isAccessibilityTool` is now `false` (res/xml/autoheal_accessibility.xml, #65): with `true`, Play Protect shows its
  "Deceptive Accessibility Tool" warning (developers.google.com/android/play-protect/warning-dev-guidance) and Play
  allows it only for apps built for people with disabilities. Cost: Android 14+ hides views marked
  `accessibilityDataSensitive` from non-tool services, and Android 16's Wi-Fi switch is one, so there the recipe finds
  no Wi-Fi row (API 36 emulator, 2026-12-01) and the Wi-Fi panel opens with the rule's steps.
- Any declared accessibility service gets a sideloaded APK hard-blocked ("App blocked to protect your device") in the
  markets with Play Protect's enhanced fraud protection when it is installed from a browser, messaging app or file
  manager (same page). `adb install` and Play installs are not those sources.
- Android 13+ "restricted settings": a sideloaded APK's accessibility switch (and, on 15+, usage access) is grey until
  the user taps App info, the three dots, "Allow restricted settings". The setup screen shows those steps; `adb install`
  builds are not restricted, store and session installs are not either.
- Every non-AOSP variant needs a real phone: `wifi_on.samsung.json` is written from screenshots and unverified.
