//! `app_media_access {app, device}`: one app the user names may not use the microphone or the camera. Asks first
//! (one line), then does it and asks the user whether it works:
//! - macOS: TCC can't be granted from outside, but `tccutil reset Microphone|Camera <bundle id>` (as the console user:
//!   the user TCC database) clears the app's decision so it asks again; the app is quit (`repair::close_app`) and
//!   reopened (`open -b`); it asks the next time it uses the device (a call, not at launch), and the user clicks
//!   Allow. If that doesn't help, `step: settings` gives the next step, never the same fix (`next_step`).
//! - Windows: the signed-in user's consent store (ConsentStore\microphone|webcam): the app's own key (a Store app by
//!   package family name, a desktop app under NonPackaged by its path with `#` for `\`) set to Allow, and the privacy
//!   switches that are off turned on (`allow_microphone` / `camera_on`). A policy (AppPrivacy) is reported, never
//!   changed.
//! - Linux: a Flatpak app's camera permission in the portal's permission store; anything else goes to the audio and
//!   camera rules (a muted stream, the wrong microphone).
//!
//! Runs through `Exec` with pseudo commands each machine maps (and the simulator answers from its scenario):
//! `@list` (the user's processes, as `close_app`), `@bundle PATH` (CFBundleIdentifier), `@installed ID` (the path of the
//! installed app with that bundle id; an error when none is), `@tcc SERVICE ID` (allowed,
//! denied or nothing), `@open ID`, `@consent STORE` (JSON, `consent_script`), `@switches STORE`, `@allow STORE SID KEY
//! OLD` (journaled, `set_script`), `@allow-camera APP_ID OLD` (journaled); real commands: `tccutil`, `flatpak`.

use crate::repair::Exec;
use serde_json::{Value, json};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Mic,
    Camera,
}

impl Device {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "mic" | "microphone" => Some(Device::Mic),
            "camera" | "webcam" => Some(Device::Camera),
            _ => None,
        }
    }
    /// The device the user's own words name (en/it/de/ru): Some only when they name exactly one. Never the model's
    /// words or Autoheal's own replies: those echo whatever device was offered.
    pub fn named(text: &str) -> Option<Self> {
        static MIC: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(concat!(
                r"(?i)\b(hear|hears|heard|hearing|sound|sounds|voice|mic|mics|microphone|microphones|audio|mute|muted|talk|talking|speak|speaking)\b",
                r"|\b(sent(o|e|i|ono|ire|ito|iamo)|microfono|microfoni|voce|parl(o|a|are|ando)|muto)\b",
                r"|\b(h(ö|oe)r(en|t|e|st)?|geh(ö|oe)rt|mikrofon|mikrophon|ton|stimme|sprech(en|e)?|stumm)\b",
                r"|(слыш|микрофон|звук|голос|говор)",
            ))
            .expect("MIC is valid")
        });
        static CAMERA: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(concat!(
                r"(?i)\b(see (me|us|my)|seeing me|camera|cameras|webcam|video|black screen|screen is black)\b",
                r"|\b(vedono|vedermi|mi vede|fotocamera|telecamera|videocamera|schermo nero)\b",
                r"|\b(sehen mich|sieht mich|mich sehen|kamera|schwarzes bild|bild ist schwarz)\b",
                r"|(видят|видно|видит меня|камер|вебкам|видео|ч[её]рный экран)",
            ))
            .expect("CAMERA is valid")
        });
        // Recording in an audio app is the microphone, though no device is named (issue #39: "audacity returns a
        // problem when I try to record").
        static AUDIO: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)\b(audacity|garageband)\b.*\b(record\w*|registr\w*|aufn(e|a)hm\w*|aufnahme\w*)|(?i)\b(record\w*|registr\w*|aufn(e|a)hm\w*|aufnahme\w*)\b.*\b(audacity|garageband)\b|(?i)(audacity|garageband).*запис|запис.*(audacity|garageband)").expect("AUDIO is valid")
        });
        match (MIC.is_match(text), CAMERA.is_match(text)) {
            (true, false) => Some(Device::Mic),
            (false, true) => Some(Device::Camera),
            (false, false) if AUDIO.is_match(text) => Some(Device::Mic),
            _ => None,
        }
    }
    /// The device a conversation is about: the first of the user's messages that names exactly one (later ones often
    /// only echo what Autoheal offered: "it didn't ask to use the camera").
    pub fn said<'a>(user: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        user.into_iter().find_map(Self::named)
    }
    pub fn arg(self) -> &'static str {
        match self {
            Device::Mic => "mic",
            Device::Camera => "camera",
        }
    }
    /// tccutil's service name.
    fn tcc(self) -> &'static str {
        match self {
            Device::Mic => "Microphone",
            Device::Camera => "Camera",
        }
    }
    /// The consent store's key name on Windows.
    pub fn store(self) -> &'static str {
        match self {
            Device::Mic => "microphone",
            Device::Camera => "webcam",
        }
    }
    /// The AppPrivacy policy's name part (LetAppsAccessMicrophone...).
    fn policy(self) -> &'static str {
        match self {
            Device::Mic => "Microphone",
            Device::Camera => "Camera",
        }
    }
}

/// Letters and digits only, lowercase: "Microsoft Teams" and "MSTeams" compare by what they spell.
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// `want` names `name`: the same letters, or a part of it of 3+ letters.
fn names(name: &str, want: &str) -> bool {
    let (n, w) = (norm(name), norm(want));
    !w.is_empty() && (n == w || (w.len() >= 3 && n.contains(&w)))
}

/// A CFBundleIdentifier: reverse-DNS, letters, digits, hyphens and dots (Apple's rule), never an option.
static BUNDLE_ID: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$").expect("BUNDLE_ID is valid"));

pub fn valid_bundle_id(id: &str) -> bool {
    id.len() <= 155 && !id.starts_with('-') && BUNDLE_ID.is_match(id)
}

/// Call apps by bundle id, for one that isn't running or in /Applications under its name (`macos::tcc::CALL_APPS`),
/// when it is installed (`@installed`).
const MAC_IDS: &[(&str, &str)] = &[
    ("org.whispersystems.signal-desktop", "Signal"),
    ("us.zoom.xos", "Zoom"),
    ("com.microsoft.teams2", "Microsoft Teams"),
    ("com.hnc.Discord", "Discord"),
    ("com.tinyspeck.slackmacgap", "Slack"),
    ("net.whatsapp.WhatsApp", "WhatsApp"),
    ("ru.keepcoder.Telegram", "Telegram"),
    ("com.skype.skype", "Skype"),
    ("Cisco-Systems.Spark", "Webex"),
    ("com.apple.FaceTime", "FaceTime"),
];

/// The running app `want` names, from `ps -x -o pid=,comm=`: (its bundle path, its name). A helper inside another
/// app belongs to the outer one.
pub fn mac_running(ps: &str, want: &str) -> Option<(String, String)> {
    let apps: Vec<(String, String)> = ps
        .lines()
        .filter_map(|l| {
            let path = l.trim().split_once(' ')?.1.trim();
            let end = path.find(".app/")? + 4;
            let bundle = &path[..end];
            let name = bundle.rsplit('/').next()?.trim_end_matches(".app").to_string();
            (!bundle.starts_with("/System/")).then(|| (bundle.to_string(), name))
        })
        .collect();
    let exact = apps.iter().find(|(_, n)| norm(n) == norm(want));
    exact.or_else(|| apps.iter().find(|(_, n)| names(n, want))).cloned()
}

/// Where an app the user names may be installed, when it isn't running: /Applications under that name (a plain
/// name only: no path characters).
fn mac_paths(want: &str) -> Vec<String> {
    let w = want.trim();
    if w.is_empty() || w.len() > 60 || w.contains(['/', '\\', '\0']) || w.starts_with('.') {
        return vec![];
    }
    vec![format!("/Applications/{w}.app")]
}

/// The one-line question. On a Mac the app asks only when it next uses the device, not when it starts.
fn question(os: crate::agent::Os, app: &str, dev: Device, denied: bool) -> String {
    use crate::agent::Os::MacOs;
    // A recording or other app has no call to end (issue #39); an unsaved project is asked about when it quits.
    if os == MacOs && !call_app(app) {
        return match (dev, denied) {
            (Device::Mic, true) => format!("{app} isn't allowed to use the microphone. Fix it? {app} will restart."),
            (Device::Mic, false) => format!("{app} may not be allowed to use the microphone. Fix it? {app} will restart."),
            (Device::Camera, true) => format!("{app} isn't allowed to use the camera. Fix it? {app} will restart."),
            (Device::Camera, false) => format!("{app} may not be allowed to use the camera. Fix it? {app} will restart."),
        };
    }
    match (os, dev, denied) {
        (MacOs, Device::Mic, true) => format!("{app} isn't allowed to use the microphone. Fix it? {app} will restart, ending any call."),
        (MacOs, Device::Mic, false) => format!("{app} may not be allowed to use the microphone. Fix it? {app} will restart, ending any call."),
        (MacOs, Device::Camera, true) => format!("{app} isn't allowed to use the camera. Fix it? {app} will restart, ending any call."),
        (MacOs, Device::Camera, false) => format!("{app} may not be allowed to use the camera. Fix it? {app} will restart, ending any call."),
        (_, Device::Mic, _) => format!("{app} isn't allowed to use the microphone. Allow it?"),
        (_, Device::Camera, _) => format!("{app} isn't allowed to use the camera. Allow it?"),
    }
}

/// The Mac's permission question (`question`) when the app shows an error now (issue #40): the app's own words
/// first, its first sentence cut short, so the one-line question stays short. None: a question without "Fix it?".
pub fn popup_question(q: &str, app: &str, text: &str) -> Option<String> {
    // Only the Mac's question that restarts the app (`question`).
    if !(q.ends_with(" will restart.") || q.ends_with(", ending any call.")) {
        return None;
    }
    let text = text.strip_prefix(&format!("{app}: ")).unwrap_or(text);
    let first = text.split(['.', '\n']).next()?.trim();
    let mut short = String::new();
    for w in first.split_whitespace() {
        if short.chars().count() + w.chars().count() > 44 {
            if !short.is_empty() {
                short.push('…');
            }
            break;
        }
        short = if short.is_empty() { w.to_string() } else { format!("{short} {w}") };
    }
    if short.is_empty() {
        return None;
    }
    Some(match (q.contains("camera"), q.ends_with("ending any call.")) {
        (false, false) => format!("{app} shows \"{short}\". Fix its microphone permission? {app} will restart."),
        (true, false) => format!("{app} shows \"{short}\". Fix its camera permission? {app} will restart."),
        (false, true) => format!("{app} shows \"{short}\". Fix its microphone permission? {app} will restart, ending any call."),
        (true, true) => format!("{app} shows \"{short}\". Fix its camera permission? {app} will restart, ending any call."),
    })
}

/// The check after the change, asked of the user (`agent::answer_action`: `works`). `ask_app`: a Mac app whose
/// permission was reset, which asks the next time it uses the device.
fn works(dev: Device, ask_app: Option<&str>) -> String {
    match (dev, ask_app) {
        (Device::Mic, Some(app)) if !call_app(app) => format!("Now use the microphone in {app} again. When it asks for the microphone, click Allow. Does it work now?"),
        (Device::Camera, Some(app)) if !call_app(app) => format!("Now use the camera in {app} again. When it asks for the camera, click Allow. Does it work now?"),
        (Device::Mic, Some(app)) => format!("Now start a call or a mic test in {app}. When it asks for the microphone, click Allow. Can they hear you now?"),
        (Device::Camera, Some(app)) => format!("Now start a video call in {app}. When it asks for the camera, click Allow. Can they see you now?"),
        (Device::Mic, None) => "Can they hear you now?".into(),
        (Device::Camera, None) => "Can they see you now?".into(),
    }
}

/// The app may use the device: what is left is choosing it in the app's own settings.
pub fn choose_in_app(app: &str, dev: Device) -> String {
    match dev {
        Device::Mic => format!("{app} may use the microphone now. In {app}'s settings, choose the microphone you use."),
        Device::Camera => format!("{app} may use the camera now. In {app}'s settings, choose the camera you use."),
    }
}

/// "Does it work now?" about the device, after the user says they did the step (`good`: their step went through).
pub fn works_question(dev: Option<Device>, good: bool) -> &'static str {
    match (dev, good) {
        (Some(Device::Mic), true) => "Good. Can they hear you now?",
        (Some(Device::Camera), true) => "Good. Can they see you now?",
        (None, true) => "Good. Does it work now?",
        (Some(Device::Mic), false) => "Can they hear you now?",
        (Some(Device::Camera), false) => "Can they see you now?",
        (None, false) => "Does it work now?",
    }
}

/// A call app (`caps::MEDIA_APPS`): its fix ends any call, and its check is a call.
fn call_app(app: &str) -> bool {
    crate::caps::MEDIA_APPS.iter().any(|(_, a)| a.eq_ignore_ascii_case(app))
}

/// When the user's words name neither device (or both).
pub const WHICH: &str = "Microphone or camera?";

/// What the user still sees after a no to `works`.
pub fn still(app: &str, device: &str) -> String {
    match Device::parse(device) {
        Some(Device::Camera) => format!("{app} still can't use the camera."),
        _ => format!("{app} still can't use the microphone."),
    }
}

fn ask(os: crate::agent::Os, app: &str, dev: Device, denied: bool) -> Value {
    let q = question(os, app, dev, denied);
    json!({"outcome": "needs_user", "summary": q, "needs_user": {"kind": crate::agent::ACTION_OFFER, "prompt": q, "offer": {"tool": "app_media_access", "args": {"app": app, "device": dev.arg()}, "app": app}}})
}

fn unsure(dev: Device, ask_app: Option<&str>) -> Value {
    let w = works(dev, ask_app);
    json!({"outcome": "unsure", "summary": w, "works": w})
}

/// For the model, when the app's permission is not what is wrong.
const NEXT: &str = "Permission is not the cause: look at the app's own settings and the audio or camera checks (run_rules audio / camera).";

fn refused(s: String) -> Value {
    json!({"outcome": "refused", "summary": s})
}

/// The user names a call app and the microphone or camera in it (`caps::media_candidates`; `device` from their own
/// words): that app's permission is checked, and offered, before any other cause. The call (for the trace), and the
/// question when it asks one; without one it is not the cause (the model gets the result). None: no app named, the
/// tool isn't here, or this conversation already offered or ran it (a no is never asked again; a fix that didn't
/// help has its next step).
pub fn first(m: &mut dyn crate::agent::Machine, said: &str, device: Option<Device>, earlier: Option<&crate::convo::Convo>, can: &[String]) -> Option<(Value, Option<Value>)> {
    let ours = |v: &Value| v["tool"] == "app_media_access" || v["offer"]["tool"] == "app_media_access";
    let before = earlier.is_some_and(|c| c.applied().any(ours) || c.turns.iter().any(|t| t.offer.as_ref().is_some_and(ours)));
    if before || !can.iter().any(|n| n == "app_media_access") {
        return None;
    }
    let args = crate::caps::media_candidates(said, device?).into_iter().next()?;
    let r = m.call("app_media_access", &args);
    let asks = r["needs_user"].as_object().filter(|n| n.get("kind").and_then(Value::as_str).is_some_and(|k| k.starts_with("confirm_"))).map(|n| Value::Object(n.clone()));
    Some((json!({"tool": "app_media_access", "args": args, "result": r}), asks))
}

/// The tool on `os`. Without `agreed` (only the user's yes sets it) it only reads and asks.
pub fn app_media_access(os: crate::agent::Os, args: &Value, exec: &mut Exec, pause: std::time::Duration) -> Value {
    let want = args["app"].as_str().unwrap_or("").trim().to_string();
    let Some(dev) = args["device"].as_str().and_then(Device::parse) else { return json!({"error": "device must be mic or camera"}) };
    if want.is_empty() || want.len() > 60 {
        return json!({"error": "app must name one app, such as Signal"});
    }
    if args["step"] == "settings" {
        return next_step(os, &want, dev, exec, args["ui"] == true);
    }
    match os {
        crate::agent::Os::MacOs => mac(&want, dev, args["agreed"] == true, &args["press"], exec, pause),
        crate::agent::Os::Windows => windows(&want, dev, args["agreed"] == true, exec),
        crate::agent::Os::Linux => linux(&want, dev, args["agreed"] == true, exec),
    }
}

/// Two names: (bundle id, app name) or (bundle path, app name).
type Pair = Option<(String, String)>;

/// The app `want` names on a Mac: its bundle id and name, and its bundle path and name when it runs.
fn mac_app(want: &str, exec: &mut Exec) -> (Pair, Pair) {
    let ps = exec(&["@list".to_string()]).unwrap_or_default();
    let running = mac_running(&ps, want);
    let bundle = |exec: &mut Exec, path: &str| exec(&["@bundle".to_string(), path.to_string()]).ok().map(|s| s.trim().to_string()).filter(|s| valid_bundle_id(s));
    let found = match &running {
        Some((path, name)) => bundle(exec, path).map(|id| (id, name.clone())),
        None => mac_paths(want).iter().find_map(|p| bundle(exec, p).map(|id| (id, p.rsplit('/').next().unwrap_or("").trim_end_matches(".app").to_string()))),
    }
    .or_else(|| MAC_IDS.iter().find(|(id, n)| names(n, want) && exec(&["@installed".to_string(), id.to_string()]).is_ok_and(|p| !p.trim().is_empty())).map(|(id, n)| (id.to_string(), n.to_string())));
    (found, running)
}

/// The app the user names isn't on this computer (issue #23: no cause or offer for it): `missing` tells the assistant
/// to ask whether they use it in a web browser (`agent::web_ask`).
fn missing(os: crate::agent::Os, want: &str) -> Value {
    let s = match os {
        crate::agent::Os::MacOs => format!("{want} isn't installed on this Mac."),
        _ => format!("{want} isn't installed on this computer."),
    };
    json!({"outcome": "refused", "summary": s, "missing": true})
}

/// `press`: "save" or "discard", the user's pick for the app's own "Save changes?" (`close_app`), else Null.
fn mac(want: &str, dev: Device, agreed: bool, press: &Value, exec: &mut Exec, pause: std::time::Duration) -> Value {
    let (found, running) = mac_app(want, exec);
    let Some((id, app)) = found else { return missing(crate::agent::Os::MacOs, want) };
    let state = exec(&["@tcc".to_string(), dev.tcc().into(), id.clone()]).unwrap_or_default();
    if state.trim() == "allowed" {
        return json!({"outcome": "skipped", "summary": match dev {
            Device::Mic => format!("macOS already lets {app} use the microphone."),
            Device::Camera => format!("macOS already lets {app} use the camera."),
        }, "next": NEXT});
    }
    if !agreed {
        return ask(crate::agent::Os::MacOs, &app, dev, state.trim() == "denied");
    }
    if let Err(e) = exec(&["tccutil".to_string(), "reset".into(), dev.tcc().into(), id.clone()]) {
        return json!({"outcome": "failed", "summary": format!("Autoheal could not reset {app}'s permission."), "details": e});
    }
    // Quit it so the next start asks; a closed app is opened all the same. A popup that kept it open (`close_app`
    // reads it) is said first; the permission is already reset, so the user is told how it asks again.
    let close = if running.is_none() { json!({"outcome": "applied"}) } else { crate::repair::close_app(&json!({"name": app, "agreed": true, "press": press}), exec, pause) };
    // "Save changes?" kept it open (issue #39): the user picks Save, Don't save or Cancel; the pick presses that button,
    // quits and reopens the app (never chosen by Autoheal); the permission reset stays as is until then.
    if close["outcome"] == "needs_user" {
        let q = format!("{app} asks whether to save your work before it restarts. Save it, or don't save?");
        let cancel = format!("Nothing was pressed in {app}. Quit and reopen {app} yourself once your work is saved, then click Allow when it asks.");
        return json!({"outcome": "needs_user", "summary": q, "details": close["details"], "popup": close["popup"],
            "needs_user": crate::repair::save_choice(&q, &app, json!({"tool": "app_media_access", "args": {"app": want, "device": dev.arg()}}), &cancel)});
    }
    // The popup buttons pressed on the way (issue #40), for "What Autoheal changed".
    let pressed: Vec<&str> = close["pressed"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if close["outcome"] != "applied" || exec(&["@open".to_string(), id.clone()]).is_err() {
        let again = match (call_app(&app), dev) {
            (true, _) => format!("Autoheal could not restart {app}. Quit {app}, open it again, start a call and click Allow when it asks."),
            (false, Device::Mic) => format!("Autoheal could not restart {app}. Quit {app}, open it again, use the microphone in it and click Allow when it asks."),
            (false, Device::Camera) => format!("Autoheal could not restart {app}. Quit {app}, open it again, use the camera in it and click Allow when it asks."),
        };
        // A popup in the way: what it asks of the user is the whole line (it ends with "then try again").
        let summary = match close["summary"].as_str().filter(|_| close.get("popup").is_some()) {
            Some(why) => why.to_string(),
            None => again,
        };
        let mut r = json!({"outcome": "failed", "summary": summary, "verified": false});
        if !pressed.is_empty() {
            r["changed"] = json!(pressed.join(" "));
        }
        return r;
    }
    let mut r = unsure(dev, Some(&app));
    // What changed, for "What Autoheal changed": the answer itself is the check question (issue #43: shown twice).
    let reset = match dev {
        Device::Mic => format!("Reset {app}'s permission for the microphone."),
        Device::Camera => format!("Reset {app}'s permission for the camera."),
    };
    r["changed"] = json!([reset.as_str()].into_iter().chain(pressed.iter().copied()).collect::<Vec<_>>().join(" "));
    // An error alert it showed was read and closed on the way (issue #40): said in the (one short line) question, its
    // text in the details (it is often the real error).
    if let Some(alerts) = close["alerts"].as_array().filter(|a| !a.is_empty()) {
        let q = format!("Autoheal closed an error message in {app} and restarted it. Click Allow when it asks. Does it work now?");
        (r["summary"], r["works"]) = (json!(q), json!(q));
        r["details"] = json!(alerts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "));
    }
    r
}

/// `step: settings`: the fix was applied and the user says it still doesn't work (or the app never asked). Never the
/// same fix again: on a Mac, Privacy & Security opened at the device for the user to switch the app on, or why the
/// app isn't there yet; on Windows, what the privacy settings say now. Changes nothing. `outcome` `user`: the user's
/// move; `failed`: permission is not the cause (`next`). `ui` (a Mac where Autoheal may operate Settings): the switch
/// is offered to the user as Autoheal's to turn on (`grant`), nothing opened yet.
fn next_step(os: crate::agent::Os, want: &str, dev: Device, exec: &mut Exec, ui: bool) -> Value {
    let user = |s: String| json!({"outcome": "user", "summary": s});
    let other = |s: String| json!({"outcome": "failed", "summary": s, "next": NEXT});
    match os {
        crate::agent::Os::MacOs => {
            let (found, _) = mac_app(want, exec);
            let Some((id, app)) = found else { return missing(os, want) };
            let state = exec(&["@tcc".to_string(), dev.tcc().into(), id]);
            match (state.as_deref().map(str::trim), dev) {
                (Ok("allowed"), _) => return other(choose_in_app(&app, dev)),
                // No entry: the app never asked macOS since the reset, so Settings doesn't list it yet.
                (Ok(""), Device::Mic) => return user(format!("{app} hasn't asked macOS for the microphone yet, so Settings doesn't list it. Start a call in {app} to make it ask.")),
                (Ok(""), Device::Camera) => return user(format!("{app} hasn't asked macOS for the camera yet, so Settings doesn't list it. Start a video call in {app} to make it ask.")),
                _ => {}
            }
            // Denied, or unreadable (no Full Disk Access): the switch itself, the user's or, with their yes, Autoheal's.
            let known = state.is_ok();
            if ui {
                return json!({"outcome": "user", "summary": format!("Turn on {app} for you?"), "grant": {"app": app, "device": dev.arg()}});
            }
            match (exec(&["@settings".to_string(), dev.tcc().into()]).is_ok(), known, dev) {
                (true, true, _) => user(format!("Turn on {app} here.")),
                (true, false, _) => user(format!("Turn on {app} here. If {app} isn't listed, start a call in {app} first.")),
                (false, _, Device::Mic) => user(format!("Open System Settings, Privacy & Security, Microphone, and turn on {app}.")),
                (false, _, Device::Camera) => user(format!("Open System Settings, Privacy & Security, Camera, and turn on {app}.")),
            }
        }
        crate::agent::Os::Windows => {
            let v = exec(&["@consent".to_string(), dev.store().into()]).map(|o| serde_json::from_str::<Value>(o.trim()).unwrap_or_default()).unwrap_or_default();
            match (win_plan(&v, want, dev), dev) {
                (Ok(_), Device::Mic) => user(format!("Windows still blocks {want} from the microphone. In Settings, Privacy & security, Microphone, turn on {want}.")),
                (Ok(_), Device::Camera) => user(format!("Windows still blocks {want} from the camera. In Settings, Privacy & security, Camera, turn on {want}.")),
                (Err(e), _) if e.contains("already lets") => other(match dev {
                    Device::Mic => format!("{want} may use the microphone now. In {want}'s settings, choose the microphone you use."),
                    Device::Camera => format!("{want} may use the camera now. In {want}'s settings, choose the camera you use."),
                }),
                (Err(e), _) => other(e),
            }
        }
        crate::agent::Os::Linux => other(still(want, dev.arg())),
    }
}

/// The user says the fix didn't help: it still doesn't work, it never asked (en/it/de/ru).
pub fn not_fixed(text: &str) -> bool {
    static NO: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)n['’]t|\b(no|not|nope|still|never|nothing|nobody|no one|didnt|doesnt|cant|non|ancora|niente|nessun[oa]?|mai|nicht|kein\w*|noch|nichts|nie)\b|(^|\s)(не|нет|ничего|никто|всё ещё|все еще|по-прежнему)(\s|$|[.,!?])")
            .expect("NO is valid")
    });
    NO.is_match(text)
}

/// The app and device of the last `app_media_access` fix the user said yes to in this conversation, when the latest
/// message says it didn't help and its next step (`step: settings`) wasn't given yet. Not when the user's own words
/// name the other device: that one is still to offer.
pub fn next_due(c: &crate::convo::Convo, text: &str) -> Option<(String, String)> {
    // "It didn't ask to use the camera" names the camera, not a new problem: only another subject is one.
    let other = crate::agent::subjects(text).iter().any(|s| !matches!(*s, "audio" | "camera"));
    if !not_fixed(text) || (other && !crate::convo::same_problem(text, c)) {
        return None;
    }
    let applied: Vec<&Value> = c.applied().filter(|a| a["tool"] == "app_media_access").collect();
    let last = applied.iter().rev().find(|a| a["args"]["step"].is_null())?;
    let (app, dev) = (last["args"]["app"].as_str()?, last["args"]["device"].as_str()?);
    let given = applied.iter().any(|a| a["args"]["step"] == "settings" && a["args"]["app"] == app && a["args"]["device"] == dev);
    let said = Device::said(c.turns.iter().map(|t| t.user.as_str()).chain([text]));
    (!given && said.is_none_or(|d| d.arg() == dev)).then(|| (app.to_string(), dev.to_string()))
}

/// The app and device when the latest message says it still doesn't work after that fix's next step (`step: settings`)
/// was given too, and what is left in the app (`step: app`, `in_app_answer`) wasn't yet. Same limits as `next_due`.
pub fn in_app_due(c: &crate::convo::Convo, text: &str) -> Option<(String, String)> {
    let other = crate::agent::subjects(text).iter().any(|s| !matches!(*s, "audio" | "camera"));
    if !not_fixed(text) || (other && !crate::convo::same_problem(text, c)) {
        return None;
    }
    let applied: Vec<&Value> = c.applied().filter(|a| a["tool"] == "app_media_access").collect();
    let last = applied.iter().rev().find(|a| a["args"]["step"] == "settings")?;
    let (app, dev) = (last["args"]["app"].as_str()?, last["args"]["device"].as_str()?);
    let given = applied.iter().any(|a| a["args"]["step"] == "app" && a["args"]["app"] == app && a["args"]["device"] == dev);
    let said = Device::said(c.turns.iter().map(|t| t.user.as_str()).chain([text]));
    (!given && said.is_none_or(|d| d.arg() == dev)).then(|| (app.to_string(), dev.to_string()))
}

/// Nothing on the computer is left to change for the app: the device and mute inside it, as steps, without a model loop
/// (one ran into the time limit here). Kept as applied (`step: app`) so it is given once; after it the fix model looks.
pub fn in_app_answer(app: &str, device: &str, out: &mut crate::agent::Outcome) {
    out.status = "needs_user".into();
    out.root_cause = Some("app.settings".into());
    out.summary = crate::agent::nothing_blocks(app);
    out.steps_for_user = crate::agent::in_app_steps(app);
    (out.needs_user, out.steps_reason, out.os_limit) = (None, None, false);
    out.applied.push(json!({"tool": "app_media_access", "args": {"app": app, "device": device, "step": "app"}}));
}

/// The step after an `app_media_access` fix that didn't help (`step: settings`) as the answer, kept as applied so the
/// conversation never gets it twice either.
pub fn next_step_answer(m: &mut dyn crate::agent::Machine, app: &str, device: &str, out: &mut crate::agent::Outcome) {
    let args = json!({"app": app, "device": device, "step": "settings"});
    let mut call = args.clone();
    call["ui"] = json!(m.ui_on() && m.os() == crate::agent::Os::MacOs);
    let r = m.call("app_media_access", &call);
    out.trace.push(json!({"tool": "app_media_access", "args": call, "result": r}));
    out.applied.push(json!({"tool": "app_media_access", "args": args}));
    out.status = if r["outcome"] == "user" { "needs_user" } else { "failed" }.into();
    out.summary = r["summary"].as_str().map_or_else(|| still(app, device), String::from);
    out.os_limit = m.os() == crate::agent::Os::MacOs && r["outcome"] == "user" && r["grant"].is_null();
    (out.needs_user, out.steps_for_user, out.steps_reason) = (None, vec![], None);
    // "Turn on Signal for you?": a yes switches it on through the GUI (`grant_answer`), a no gives the manual step.
    if r["grant"].is_object() {
        out.needs_user = Some(json!({"kind": crate::ui::UI_OFFER, "prompt": out.summary, "offer": {"grant": r["grant"]}}));
    }
}

/// The user's answer to "Turn on Signal for you?" (`next_step_answer`; `g`: the app and device kept with it). Yes: the
/// GUI switches the app on in Privacy & Security (the driver's `grant`, checked by reading the switch again). No, or
/// when the GUI can't: Privacy & Security opened for the user, as without the offer.
pub fn grant_answer(m: &mut dyn crate::agent::Machine, yes: bool, g: &Value, category: &str) -> crate::agent::Outcome {
    let mut out = crate::agent::Outcome { category: category.into(), ..Default::default() };
    let (app, device) = (g["app"].as_str().unwrap_or(""), g["device"].as_str().unwrap_or(""));
    let dev = Device::parse(device);
    out.trace.push(json!({"intent": crate::ui::UI_OFFER, "grant": g, "yes": yes}));
    if yes && dev.is_some() && !app.is_empty() {
        let req = json!({"op": "grant", "device": device, "app": app});
        let r = m.ui(&req).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": e}));
        out.trace.push(json!({"tool": "ui", "args": req, "result": r}));
        if r["ok"] == true {
            out.status = "fixed".into();
            out.summary = match (dev, r["restart"] == true) {
                // One sentence: the chat shows the first only, and quitting the app is what the user must do.
                (Some(Device::Camera), true) => format!("{app} may use the camera once you quit it and open it again."),
                (Some(Device::Camera), false) => format!("{app} may use the camera now."),
                (_, true) => format!("{app} may use the microphone once you quit it and open it again."),
                (_, false) => format!("{app} may use the microphone now."),
            };
            return out;
        }
        if r["error"] == "not_found" {
            out.status = "needs_user".into();
            out.summary = match dev {
                Some(Device::Camera) => format!("{app} hasn't asked macOS for the camera yet, so Settings doesn't list it. Start a video call in {app} to make it ask."),
                _ => format!("{app} hasn't asked macOS for the microphone yet, so Settings doesn't list it. Start a call in {app} to make it ask."),
            };
            out.os_limit = true;
            return out;
        }
    }
    let r = m.call("app_media_access", &json!({"app": app, "device": device, "step": "settings"}));
    out.status = if r["outcome"] == "user" { "needs_user" } else { "failed" }.into();
    out.summary = r["summary"].as_str().map_or_else(|| still(app, device), String::from);
    out.os_limit = r["outcome"] == "user";
    out
}

/// The consent store's state, read as SYSTEM from the signed-in user's hive (HKU\SID): the switches (machine, user:
/// all apps, desktop: desktop apps), every app key (a Store app by package family name, a desktop app as
/// `NonPackaged\<path with #>`) with its Value, and the AppPrivacy policy values of this device. One JSON object.
pub fn consent_script(dev: Device) -> String {
    format!(
        r#"$sid = $null; $u = (Get-CimInstance Win32_ComputerSystem).UserName
if ($u) {{ $sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value }}
$c = 'SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{store}'
function V($k) {{ "$((Get-ItemProperty $k -EA SilentlyContinue).Value)" }}
$keys = @()
if ($sid) {{
  $keys += @(Get-ChildItem "Registry::HKU\$sid\$c" -EA SilentlyContinue | ? {{ $_.PSChildName -ne 'NonPackaged' }} | % {{ @{{key=$_.PSChildName; value=(V $_.PSPath)}} }})
  $keys += @(Get-ChildItem "Registry::HKU\$sid\$c\NonPackaged" -EA SilentlyContinue | % {{ @{{key="NonPackaged\$($_.PSChildName)"; value=(V $_.PSPath)}} }})
}}
$pol = @(); $p = Get-ItemProperty 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy' -EA SilentlyContinue
if ($p) {{ $pol = @($p.PSObject.Properties | ? {{ $_.Name -like 'LetAppsAccess{policy}*' }} | % {{ @{{name=$_.Name; value="$($_.Value)"}} }}) }}
@{{sid=$sid; machine=V "HKLM:\$c"; user=$(if ($sid) {{ V "Registry::HKU\$sid\$c" }}); desktop=$(if ($sid) {{ V "Registry::HKU\$sid\$c\NonPackaged" }}); keys=$keys; policy=$pol}}"#,
        store = dev.store(),
        policy = dev.policy()
    )
}

/// A signed-in user's SID (the only kind whose hive holds app consent).
fn valid_sid(s: &str) -> bool {
    s.len() <= 100 && s.starts_with("S-1-5-21-") && s[9..].split('-').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Sets one app key's Value in the user's consent store (as SYSTEM, in HKU\SID: the same hive the user's HKCU is).
/// `key` is a consent store subkey as `consent_script` read it; `value` Allow, or the old value for the undo.
pub fn set_script(dev: Device, sid: &str, key: &str, value: &str) -> Option<String> {
    if !valid_sid(sid) || key.is_empty() || key.contains("..") || !["Allow", "Deny", "Prompt"].contains(&value) {
        return None;
    }
    let path = format!(r"Registry::HKU\{sid}\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{}\{key}", dev.store());
    Some(format!("Set-ItemProperty -LiteralPath {} -Name Value -Value {} -Type String", autoheal_core::q(&path), autoheal_core::q(value)))
}

/// A desktop app's consent key: its full path with `#` for `\` (C:#Program Files#Signal#Signal.exe), under NonPackaged.
pub fn nonpackaged_key(path: &str) -> String {
    format!("NonPackaged\\{}", path.replace('\\', "#"))
}

/// The app a consent key belongs to: a desktop app's file name without .exe, a Store app's package name without
/// its publisher id and vendor prefix (MSTeams_8wekyb3d8bbwe -> MSTeams, Microsoft.WindowsCamera_... -> WindowsCamera).
pub fn key_app(key: &str) -> String {
    match key.strip_prefix("NonPackaged\\") {
        Some(p) => {
            let f = p.rsplit('#').next().unwrap_or(p);
            f.strip_suffix(".exe").or(f.strip_suffix(".EXE")).unwrap_or(f).to_string()
        }
        None => {
            let pkg = key.split('_').next().unwrap_or(key);
            pkg.rsplit('.').next().unwrap_or(pkg).to_string()
        }
    }
}

/// What a yes changes on Windows, from `consent_script`'s output. Err: why not (policy, already allowed), for the model.
#[derive(Debug, PartialEq)]
pub struct WinPlan {
    pub sid: String,
    /// The app's keys set to Deny.
    pub denied: Vec<String>,
    /// A privacy switch the app needs is off (`allow_microphone` / `camera_on` turns them on).
    pub switches: bool,
}

/// The organisation's AppPrivacy policy decides this device for apps (force deny, or a force-deny list): what to say.
fn org_policy(v: &Value, dev: Device) -> Option<String> {
    let policy = autoheal_core::winlogic::ps_items(&v["policy"]);
    let managed = policy.iter().any(|p| {
        let (n, val) = (p["name"].as_str().unwrap_or(""), p["value"].as_str().unwrap_or("").trim());
        (n == format!("LetAppsAccess{}", dev.policy()) && val == "2") || (n.contains("ForceDeny") && !val.is_empty() && val != "0")
    });
    managed.then(|| match dev {
            Device::Mic => "Your organisation set which apps may use the microphone. Ask your IT department.".into(),
            Device::Camera => "Your organisation set which apps may use the camera. Ask your IT department.".into(),
    })
}

pub fn win_plan(v: &Value, want: &str, dev: Device) -> Result<WinPlan, String> {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    if let Some(e) = org_policy(v, dev) {
        return Err(e);
    }
    let sid = s("sid");
    if !valid_sid(&sid) {
        return Err("Nobody is signed in to Windows.".into());
    }
    let keys: Vec<(String, String)> = autoheal_core::winlogic::ps_items(&v["keys"]).iter().filter_map(|k| Some((k["key"].as_str()?.to_string(), k["value"].as_str().unwrap_or("").to_string()))).filter(|(k, _)| names(&key_app(k), want)).collect();
    // A Store app needs only "let apps"; a desktop app (or one Windows hasn't seen yet) also "let desktop apps".
    let desktop = keys.is_empty() || keys.iter().any(|(k, _)| k.starts_with("NonPackaged\\"));
    let switches = s("machine") == "Deny" || s("user") == "Deny" || (desktop && s("desktop") == "Deny");
    let denied: Vec<String> = keys.into_iter().filter(|(_, val)| val == "Deny").map(|(k, _)| k).collect();
    if denied.is_empty() && !switches {
        return Err(match dev {
            Device::Mic => format!("Windows already lets {want} use the microphone."),
            Device::Camera => format!("Windows already lets {want} use the camera."),
        });
    }
    Ok(WinPlan { sid, denied, switches })
}

/// An installed program or Store app whose name has `want` (`@app-info`, as `app_info` reads it). Unreadable: installed,
/// never a guess that it isn't.
fn win_installed(want: &str, exec: &mut Exec) -> bool {
    let n = crate::appinfo::needle(want);
    let Ok(out) = exec(&["@app-info".to_string(), n.clone()]) else { return true };
    let v: Value = serde_json::from_str(out.trim()).unwrap_or_default();
    autoheal_core::winlogic::ps_items(&v["apps"]).iter().any(|a| a["name"].as_str().is_some_and(|s| names(s, &n)))
}

fn windows(want: &str, dev: Device, agreed: bool, exec: &mut Exec) -> Value {
    let v = match exec(&["@consent".to_string(), dev.store().into()]).map(|o| serde_json::from_str::<Value>(o.trim()).unwrap_or_default()) {
        Ok(v) => v,
        Err(e) => return refused(format!("Autoheal could not read the Windows privacy settings: {e}")),
    };
    // The organisation's policy first: whether the app is installed or not, nothing here can change it.
    if let Some(e) = org_policy(&v, dev) {
        return json!({"outcome": "refused", "summary": e, "policy": true, "next": NEXT});
    }
    // No consent key: Windows never saw the app use the device; then it must at least be installed.
    let seen = autoheal_core::winlogic::ps_items(&v["keys"]).iter().any(|k| k["key"].as_str().is_some_and(|k| names(&key_app(k), want)));
    if !seen && !win_installed(want, exec) {
        return missing(crate::agent::Os::Windows, want);
    }
    let p = match win_plan(&v, want, dev) {
        Ok(p) => p,
        Err(e) => return json!({"outcome": "refused", "summary": e, "next": NEXT}),
    };
    if !agreed {
        return ask(crate::agent::Os::Windows, want, dev, true);
    }
    if p.switches && exec(&["@switches".to_string(), dev.store().into()]).is_err() {
        return json!({"outcome": "failed", "summary": format!("Autoheal could not allow {want} to use it."), "verified": false});
    }
    for k in &p.denied {
        if exec(&["@allow".to_string(), dev.store().into(), p.sid.clone(), k.clone(), "Deny".into()]).is_err() {
            return json!({"outcome": "failed", "summary": format!("Autoheal could not allow {want} to use it."), "verified": false});
        }
    }
    unsure(dev, None)
}

/// `flatpak list --app --columns=application,name`: the app id of the app `want` names.
pub fn flatpak_id(list: &str, want: &str) -> Option<String> {
    let rows: Vec<(&str, &str)> = list.lines().filter_map(|l| l.split_once('\t').map(|(a, n)| (a.trim(), n.trim()))).collect();
    let hit = rows.iter().find(|(a, n)| norm(n) == norm(want) || norm(a.rsplit('.').next().unwrap_or("")) == norm(want)).or_else(|| rows.iter().find(|(_, n)| names(n, want)));
    hit.map(|(a, _)| a.to_string()).filter(|a| crate::repair::valid_name(crate::repair::Manager::Flatpak, a))
}

/// `flatpak permission-show APP_ID` (Table Object App Permissions Data): the camera entry ("yes", "no"; "" none).
pub fn flatpak_camera(show: &str, id: &str) -> String {
    show.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|f| f.len() >= 4 && f[0] == "devices" && f[1] == "camera" && f[2] == id).map(|f| f[3].to_string()).unwrap_or_default()
}

fn linux(want: &str, dev: Device, agreed: bool, exec: &mut Exec) -> Value {
    let list = exec(&["flatpak", "list", "--app", "--columns=application,name"].map(String::from)).unwrap_or_default();
    let id = flatpak_id(&list, want);
    let (Device::Camera, Some(id)) = (dev, id) else {
        // Linux has no per-app microphone permission outside Flatpak's portal; a muted stream or the wrong device is.
        return refused(match dev {
            Device::Mic => format!("Linux has no per-app microphone permission for {want}: run_rules audio checks a muted app stream and the wrong microphone."),
            Device::Camera => format!("{want} is no Flatpak app, so it has no camera permission to change: run_rules camera checks the camera itself."),
        });
    };
    let old = flatpak_camera(&exec(&["flatpak".to_string(), "permission-show".into(), id.clone()]).unwrap_or_default(), &id);
    if old == "yes" {
        return json!({"outcome": "skipped", "summary": format!("{want} may already use the camera."), "next": NEXT});
    }
    if !agreed {
        return ask(crate::agent::Os::Linux, want, dev, true);
    }
    match exec(&["@allow-camera".to_string(), id, old]) {
        Ok(_) => unsure(dev, None),
        Err(_) => json!({"outcome": "failed", "summary": format!("Autoheal could not allow {want} to use it."), "verified": false}),
    }
}

/// The argv that sets (`Some`) or removes (`None`, there was no entry) a Flatpak app's camera permission.
pub fn flatpak_camera_argv(id: &str, value: Option<&str>) -> Vec<String> {
    match value.filter(|v| !v.is_empty()) {
        Some(v) => ["flatpak", "permission-set", "devices", "camera", id, v].map(String::from).to_vec(),
        None => ["flatpak", "permission-remove", "devices", "camera", id].map(String::from).to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Os;

    /// Issue #40: the app's error on screen starts the question, cut short so the line stays short, in every language.
    #[test]
    fn the_apps_error_starts_the_question() {
        let q = question(Os::MacOs, "Audacity", Device::Mic, false);
        let p = popup_question(&q, "Audacity", "Error opening recording device. Error code: -9986 Internal PortAudio error").unwrap();
        assert_eq!(p, "Audacity shows \"Error opening recording device\". Fix its microphone permission? Audacity will restart.");
        assert!(p.chars().count() <= 120);
        let long = popup_question(&question(Os::MacOs, "Zoom", Device::Camera, true), "Zoom", "Zoom: The camera could not be started because another application is using it").unwrap();
        assert_eq!(long, "Zoom shows \"The camera could not be started because…\". Fix its camera permission? Zoom will restart, ending any call.");
        assert_eq!(popup_question(&question(Os::Windows, "Zoom", Device::Mic, false), "Zoom", "Error"), None, "Windows asks no restart");
        for l in ["it", "de", "ru"] {
            assert_ne!(autoheal_core::i18n::tr(&p, l), p, "{l}");
            assert_ne!(autoheal_core::i18n::tr(&long, l), long, "{l}");
        }
    }

    #[test]
    fn recording_apps_get_their_own_words() {
        use crate::agent::Os::MacOs;
        assert_eq!(Device::named("audacity returns a problem when I try to record"), Some(Device::Mic));
        assert_eq!(Device::named("GarageBand non registra"), Some(Device::Mic));
        assert_eq!(Device::named("I want to record a video in audacity"), Some(Device::Camera), "a named device wins");
        assert_eq!(question(MacOs, "Audacity", Device::Mic, false), "Audacity may not be allowed to use the microphone. Fix it? Audacity will restart.");
        assert!(question(MacOs, "Zoom", Device::Mic, false).ends_with("ending any call."));
        assert!(works(Device::Mic, Some("Audacity")).starts_with("Now use the microphone in Audacity again."));
        assert_eq!(crate::caps::media_candidates("audacity returns a problem when I try to record", Device::Mic), [json!({"app": "Audacity", "device": "mic"})]);
    }

    #[test]
    fn mac_bundle_lookup() {
        let ps = "  1 /System/Library/CoreServices/Finder.app/Contents/MacOS/Finder\n 20 /Applications/Signal.app/Contents/MacOS/Signal\n 21 /Applications/Signal.app/Contents/Frameworks/Signal Helper (Renderer).app/Contents/MacOS/Signal Helper (Renderer)\n 30 /Applications/zoom.us.app/Contents/MacOS/zoom.us\n 40 /usr/libexec/trustd\n";
        assert_eq!(mac_running(ps, "Signal"), Some(("/Applications/Signal.app".into(), "Signal".into())));
        assert_eq!(mac_running(ps, "signal").unwrap().0, "/Applications/Signal.app", "the outer app, not its helper");
        assert_eq!(mac_running(ps, "zoom").unwrap().1, "zoom.us");
        assert_eq!(mac_running(ps, "Finder"), None, "Apple's own system parts are left out");
        assert_eq!(mac_running(ps, "Teams"), None);
        assert_eq!(mac_paths("Signal"), ["/Applications/Signal.app"]);
        assert!(mac_paths("../x").is_empty() && mac_paths("a/b").is_empty() && mac_paths("").is_empty());
        assert!(valid_bundle_id("org.whispersystems.signal-desktop") && valid_bundle_id("us.zoom.xos") && valid_bundle_id("Cisco-Systems.Spark"));
        for bad in ["-x.y", "signal", "a b.c", "a;b.c", "a..b", ""] {
            assert!(!valid_bundle_id(bad), "{bad}");
        }
        // Not running, not in /Applications under that name: the known call apps, when installed elsewhere.
        let mut exec = |a: &[String]| -> Result<String, String> {
            match (a[0].as_str(), a.get(1).map(String::as_str)) {
                ("@list", _) => Ok(String::new()),
                ("@installed", Some("org.whispersystems.signal-desktop")) => Ok("/Applications/Chat/Signal.app".into()),
                _ => Err("no".into()),
            }
        };
        let r = app_media_access(Os::MacOs, &json!({"app": "Signal", "device": "mic"}), &mut exec, std::time::Duration::ZERO);
        assert_eq!(r["needs_user"]["prompt"], "Signal may not be allowed to use the microphone. Fix it? Signal will restart, ending any call.");
        // Issue #23: a known call app that isn't installed gets no cause and no offer, also at its next step.
        for args in [json!({"app": "Discord", "device": "camera"}), json!({"app": "Discord", "device": "camera", "step": "settings"}), json!({"app": "Nothing", "device": "mic"})] {
            let r = app_media_access(Os::MacOs, &args, &mut exec, std::time::Duration::ZERO);
            assert_eq!((r["outcome"].as_str(), r["missing"].as_bool()), (Some("refused"), Some(true)), "{args}");
        }
        assert_eq!(app_media_access(Os::MacOs, &json!({"app": "Discord", "device": "camera"}), &mut exec, std::time::Duration::ZERO)["summary"], "Discord isn't installed on this Mac.");
    }

    #[test]
    fn mac_asks_then_resets_restarts_and_asks_if_it_works() {
        let mut ran: Vec<String> = vec![];
        let mut alive = true;
        let mut exec = |a: &[String]| -> Result<String, String> {
            ran.push(a.join(" "));
            match a[0].as_str() {
                "@list" => Ok(if alive { " 20 /Applications/Signal.app/Contents/MacOS/Signal\n".into() } else { String::new() }),
                "@bundle" => Ok("org.whispersystems.signal-desktop\n".into()),
                "@tcc" => Ok("denied".into()),
                "@close" => {
                    alive = false;
                    Ok(String::new())
                }
                _ => Ok(String::new()),
            }
        };
        let z = std::time::Duration::ZERO;
        let r = app_media_access(Os::MacOs, &json!({"app": "signal", "device": "mic"}), &mut exec, z);
        let q = "Signal isn't allowed to use the microphone. Fix it? Signal will restart, ending any call.";
        assert_eq!((r["needs_user"]["prompt"].as_str(), r["needs_user"]["offer"]["args"].clone()), (Some(q), json!({"app": "Signal", "device": "mic"})));
        let r = app_media_access(Os::MacOs, &json!({"app": "Signal", "device": "mic", "agreed": true}), &mut exec, z);
        assert_eq!((r["outcome"].as_str(), r["works"].as_str()), (Some("unsure"), Some("Now start a call or a mic test in Signal. When it asks for the microphone, click Allow. Can they hear you now?")));
        let changes: Vec<&String> = ran.iter().filter(|a| !a.starts_with("@list") && !a.starts_with("@bundle") && !a.starts_with("@tcc") && !a.starts_with("@hung")).collect();
        assert_eq!(changes, ["tccutil reset Microphone org.whispersystems.signal-desktop", "@close Signal 20", "@open org.whispersystems.signal-desktop"]);
        let mut allowed = |a: &[String]| -> Result<String, String> { Ok(if a[0] == "@tcc" { "allowed" } else if a[0] == "@bundle" { "us.zoom.xos" } else { "" }.into()) };
        let r = app_media_access(Os::MacOs, &json!({"app": "Zoom", "device": "camera"}), &mut allowed, z);
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str()), (Some("skipped"), Some("macOS already lets Zoom use the camera.")));
    }

    /// Issue #13: the device is what the user's words name, in every language; neither (or both): None, never the camera.
    #[test]
    fn device_from_the_users_words() {
        for t in ["people say they can't hear me on Signal", "nobody hears me on Zoom", "my voice doesn't come through", "the mic is dead in Teams", "they say there's no sound from me",
            "non mi sentono su Signal", "il microfono non va su Zoom", "man hört mich auf Signal nicht", "mein Mikrofon geht in Teams nicht", "меня не слышат в Signal", "микрофон не работает"] {
            assert_eq!(Device::named(t), Some(Device::Mic), "{t}");
        }
        for t in ["they can't see me on Zoom", "the camera is black in Teams", "webcam not working", "black screen in the video call",
            "non mi vedono su Signal", "la fotocamera è nera", "man sieht mich nicht auf Zoom", "die Kamera ist schwarz", "меня не видят в Zoom", "камера не работает"] {
            assert_eq!(Device::named(t), Some(Device::Camera), "{t}");
        }
        for t in ["Signal doesn't work in calls", "they can't hear or see me", "Zoom ist kaputt", ""] {
            assert_eq!(Device::named(t), None, "{t}");
        }
        // The first message that names one wins: later ones echo what was offered.
        assert_eq!(Device::said(["people say they can't hear me on Signal", "Yes, go ahead.", "it didn't ask to use the camera"]), Some(Device::Mic));
        assert_eq!(Device::said(["Signal is broken in calls", "the microphone"]), Some(Device::Mic));
        for (t, no) in [("it didn't ask to use the camera", true), ("still nothing", true), ("non ha chiesto niente", true), ("es hat nicht gefragt", true), ("не спросил", true), ("It's still not working.", true), ("great, thanks", false)] {
            assert_eq!(not_fixed(t), no, "{t}");
        }
        let all = [question(Os::MacOs, "Microsoft Teams", Device::Mic, false), works(Device::Mic, Some("Microsoft Teams")), works(Device::Camera, Some("Microsoft Teams"))];
        assert!(all.iter().all(|q| q.len() <= autoheal_core::SHORT_LINE && !q.contains("once")), "{all:?}");
    }

    /// "It didn't ask to use the camera" after the microphone fix is that fix not helping, not a new camera problem;
    /// another subject, a yes, or the next step already given is not.
    #[test]
    fn a_no_after_the_fix_is_due_its_next_step() {
        use crate::convo::{Convo, Turn};
        let mut c = Convo::default();
        c.push(Turn::new("people say they can't hear me on Signal", &json!({"category": "audio", "status": "needs_user"})));
        c.push(Turn::new("Yes, go ahead.", &json!({"category": "audio", "status": "needs_user", "applied": [{"tool": "app_media_access", "args": {"app": "Signal", "device": "mic"}}]})));
        let due = Some(("Signal".to_string(), "mic".to_string()));
        for t in ["it didn't ask to use the camera", "it didn't ask for the microphone", "non mi ha chiesto niente", "Es hat nicht gefragt", "still nothing"] {
            assert_eq!(next_due(&c, t), due, "{t}");
        }
        assert_eq!(next_due(&c, "great, it works"), None);
        assert_eq!(next_due(&c, "now the printer doesn't print"), None);
        c.push(Turn::new("still nothing", &json!({"status": "needs_user", "applied": [{"tool": "app_media_access", "args": {"app": "Signal", "device": "mic", "step": "settings"}}]})));
        assert_eq!(next_due(&c, "still nothing"), None, "given once");
    }

    /// After the fix, "it didn't ask": Privacy & Security at the microphone when macOS denies it, why the app isn't
    /// listed when it never asked, and on Windows what the privacy settings say now. Nothing changes.
    #[test]
    fn the_next_step_after_the_fix() {
        let z = std::time::Duration::ZERO;
        let step = |tcc: Result<&'static str, String>| {
            let mut ran: Vec<String> = vec![];
            let mut exec = |a: &[String]| -> Result<String, String> {
                ran.push(a.join(" "));
                match a[0].as_str() {
                    "@list" => Ok(" 20 /Applications/Signal.app/Contents/MacOS/Signal\n".into()),
                    "@bundle" => Ok("org.whispersystems.signal-desktop".into()),
                    "@tcc" => tcc.clone().map(String::from),
                    _ => Ok(String::new()),
                }
            };
            let r = app_media_access(Os::MacOs, &json!({"app": "Signal", "device": "mic", "step": "settings"}), &mut exec, z);
            (r["outcome"].as_str().unwrap_or("").to_string(), r["summary"].as_str().unwrap_or("").to_string(), ran)
        };
        let (o, s, ran) = step(Ok("denied"));
        assert_eq!((o.as_str(), s.as_str()), ("user", "Turn on Signal here."));
        assert!(ran.contains(&"@settings Microphone".to_string()) && !ran.iter().any(|a| a.starts_with("tccutil") || a.starts_with("@close")), "{ran:?}");
        let (o, s, ran) = step(Ok(""));
        assert_eq!((o.as_str(), s.as_str()), ("user", "Signal hasn't asked macOS for the microphone yet, so Settings doesn't list it. Start a call in Signal to make it ask."));
        assert!(!ran.iter().any(|a| a.starts_with("@settings")));
        assert_eq!(step(Err("no access".into())).1, "Turn on Signal here. If Signal isn't listed, start a call in Signal first.");
        assert_eq!(step(Ok("allowed")).0, "failed");
        let consent = json!({"sid": "S-1-5-21-1-2-3-1001", "machine": "Allow", "user": "Allow", "desktop": "Allow", "keys": [{"key": "MSTeams_8wekyb3d8bbwe", "value": "Allow"}]}).to_string();
        let mut exec = |a: &[String]| -> Result<String, String> { Ok(if a[0] == "@consent" { consent.clone() } else { String::new() }) };
        let r = app_media_access(Os::Windows, &json!({"app": "Teams", "device": "mic", "step": "settings"}), &mut exec, z);
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str()), (Some("failed"), Some("Teams may use the microphone now. In Teams's settings, choose the microphone you use.")));
    }

    #[test]
    fn windows_nonpackaged_key_encoding_and_plan() {
        assert_eq!(nonpackaged_key(r"C:\Users\alice\AppData\Local\Programs\signal-desktop\Signal.exe"), r"NonPackaged\C:#Users#alice#AppData#Local#Programs#signal-desktop#Signal.exe");
        assert_eq!(key_app(r"NonPackaged\C:#Users#alice#AppData#Local#Programs#signal-desktop#Signal.exe"), "Signal");
        assert_eq!(key_app("MSTeams_8wekyb3d8bbwe"), "MSTeams");
        assert_eq!(key_app("Microsoft.WindowsCamera_8wekyb3d8bbwe"), "WindowsCamera");
        let sid = "S-1-5-21-1-2-3-1001";
        let v = |machine: &str, desktop: &str, keys: Value, policy: Value| json!({"sid": sid, "machine": machine, "user": "Allow", "desktop": desktop, "keys": keys, "policy": policy});
        let signal = json!([{"key": nonpackaged_key(r"C:\Program Files\Signal\Signal.exe"), "value": ""}, {"key": "MSTeams_8wekyb3d8bbwe", "value": "Deny"}]);
        assert_eq!(win_plan(&v("Allow", "Deny", signal.clone(), Value::Null), "Signal", Device::Mic), Ok(WinPlan { sid: sid.into(), denied: vec![], switches: true }));
        assert!(win_plan(&v("Allow", "Allow", signal.clone(), Value::Null), "Signal", Device::Mic).unwrap_err().starts_with("Windows already lets Signal"));
        assert_eq!(win_plan(&v("Allow", "Deny", signal.clone(), Value::Null), "Teams", Device::Mic), Ok(WinPlan { sid: sid.into(), denied: vec!["MSTeams_8wekyb3d8bbwe".into()], switches: false }), "a Store app needs no desktop switch; only its own key changes");
        assert!(win_plan(&v("Allow", "Deny", signal.clone(), json!({"name": "LetAppsAccessMicrophone", "value": "2"})), "Signal", Device::Mic).unwrap_err().contains("organisation"));
        assert!(win_plan(&v("Allow", "Deny", signal.clone(), json!([{"name": "LetAppsAccessCamera_ForceDenyTheseNamespaces", "value": "x"}])), "Signal", Device::Camera).unwrap_err().contains("organisation"));
        assert!(win_plan(&v("Allow", "Deny", signal, json!([{"name": "LetAppsAccessMicrophone", "value": "0"}])), "Signal", Device::Mic).is_ok(), "user in control");
        assert!(win_plan(&json!({"sid": null, "machine": "Deny"}), "Signal", Device::Mic).is_err());
        assert_eq!(
            set_script(Device::Mic, sid, "MSTeams_8wekyb3d8bbwe", "Allow").unwrap(),
            r"Set-ItemProperty -LiteralPath 'Registry::HKU\S-1-5-21-1-2-3-1001\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone\MSTeams_8wekyb3d8bbwe' -Name Value -Value 'Allow' -Type String"
        );
        assert!(set_script(Device::Mic, "S-1-5-18", "x", "Allow").is_none() && set_script(Device::Mic, sid, "x", "Yes").is_none() && set_script(Device::Mic, sid, r"..\x", "Allow").is_none());
        assert!(set_script(Device::Camera, sid, "it's", "Allow").unwrap().contains(r"\webcam\it''s'"), "quoted for PowerShell");
        assert!(consent_script(Device::Camera).contains(r"ConsentStore\webcam'") && consent_script(Device::Camera).contains("'LetAppsAccessCamera*'"));
    }

    /// Issue #23 on Windows: no consent key and not installed is a missing app; installed without a key still asks.
    #[test]
    fn windows_missing_app() {
        let consent = json!({"sid": "S-1-5-21-1-2-3-1001", "machine": "Allow", "user": "Allow", "desktop": "Deny", "keys": []}).to_string();
        let run = |apps: &'static str| {
            let c = consent.clone();
            let mut exec = move |a: &[String]| -> Result<String, String> { Ok(match a[0].as_str() { "@consent" => c.clone(), "@app-info" => apps.into(), _ => String::new() }) };
            app_media_access(Os::Windows, &json!({"app": "Discord", "device": "camera"}), &mut exec, std::time::Duration::ZERO)
        };
        let r = run(r#"{"apps": []}"#);
        assert_eq!((r["missing"].as_bool(), r["summary"].as_str()), (Some(true), Some("Discord isn't installed on this computer.")));
        assert_eq!(run(r#"{"apps": [{"name": "Discord"}]}"#)["needs_user"]["prompt"], "Discord isn't allowed to use the camera. Allow it?");
    }

    #[test]
    fn windows_asks_then_allows_only_that_app() {
        let sid = "S-1-5-21-1-2-3-1001";
        let consent = json!({"sid": sid, "machine": "Allow", "user": "Deny", "desktop": "Allow", "keys": [{"key": "MSTeams_8wekyb3d8bbwe", "value": "Deny"}, {"key": "Other_x", "value": "Deny"}]}).to_string();
        let mut ran: Vec<String> = vec![];
        let mut exec = |a: &[String]| -> Result<String, String> {
            ran.push(a.join(" "));
            Ok(if a[0] == "@consent" { consent.clone() } else { String::new() })
        };
        let r = app_media_access(Os::Windows, &json!({"app": "Teams", "device": "mic"}), &mut exec, std::time::Duration::ZERO);
        assert_eq!(r["needs_user"]["prompt"], "Teams isn't allowed to use the microphone. Allow it?");
        let r = app_media_access(Os::Windows, &json!({"app": "Teams", "device": "mic", "agreed": true}), &mut exec, std::time::Duration::ZERO);
        assert_eq!((r["outcome"].as_str(), r["works"].as_str()), (Some("unsure"), Some("Can they hear you now?")));
        assert_eq!(ran[1..], ["@consent microphone", "@switches microphone", &format!("@allow microphone {sid} MSTeams_8wekyb3d8bbwe Deny")]);
    }

    #[test]
    fn linux_flatpak_camera_or_the_rules() {
        let list = "org.signal.Signal\tSignal\ncom.discordapp.Discord\tDiscord\n";
        assert_eq!(flatpak_id(list, "signal"), Some("org.signal.Signal".into()));
        assert_eq!(flatpak_id(list, "zoom"), None);
        assert_eq!(flatpak_camera("Table\tObject\tApp\tPermissions\tData\ndevices\tcamera\torg.signal.Signal\tno\t0x00\n", "org.signal.Signal"), "no");
        assert_eq!(flatpak_camera_argv("org.signal.Signal", None), ["flatpak", "permission-remove", "devices", "camera", "org.signal.Signal"]);
        let mut ran: Vec<String> = vec![];
        let mut exec = |a: &[String]| -> Result<String, String> {
            ran.push(a.join(" "));
            Ok(if a[1] == "list" { list.into() } else { String::new() })
        };
        let z = std::time::Duration::ZERO;
        assert_eq!(app_media_access(Os::Linux, &json!({"app": "Signal", "device": "mic"}), &mut exec, z)["outcome"], "refused");
        assert_eq!(app_media_access(Os::Linux, &json!({"app": "Signal", "device": "camera"}), &mut exec, z)["needs_user"]["prompt"], "Signal isn't allowed to use the camera. Allow it?");
        assert_eq!(app_media_access(Os::Linux, &json!({"app": "Signal", "device": "camera", "agreed": true}), &mut exec, z)["outcome"], "unsure");
        assert_eq!(ran.last().unwrap(), "@allow-camera org.signal.Signal ");
    }
}
