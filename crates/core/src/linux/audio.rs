//! Category "audio" on Linux: sound and microphone of the person at the screen. Sound hardware from /proc/asound/cards;
//! the sound server (PulseAudio, or PipeWire through pipewire-pulse) with `pactl -f json` in their session, or `wpctl`
//! (mute and volume of the defaults only) where pactl isn't installed; their sound units from `systemctl --user show`;
//! GNOME's microphone privacy switch (gsettings org.gnome.desktop.privacy disable-microphone); browser site
//! permissions (`browser.rs`).

use super::session::{self, Session};
use super::{Ctx, browser};
use crate::browsers::{Media, Verdict};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/linux/audio.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "sound_card", description: "Checking the computer has sound hardware", run: card },
    Probe { name: "sound_service", description: "Checking the sound service is running", run: server },
    Probe { name: "speakers", description: "Checking the speakers are chosen, not muted or turned all the way down", run: speakers },
    Probe { name: "microphone", description: "Checking the microphone is not muted or turned all the way down", run: microphone },
    Probe { name: "microphone_privacy", description: "Checking the desktop lets apps use the microphone", run: privacy },
    Probe { name: "browser_microphone", description: "Checking web browsers let video-call websites use the microphone", run: browsers },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "restart_sound_service", description: "Start (or restart) the user's sound service: PipeWire and its session manager, or PulseAudio", run: restart_service },
    Fix { name: "choose_speakers", description: "Make working speakers the sound output instead of a dummy or unplugged one", run: choose_speakers },
    Fix { name: "unmute_speakers", description: "Unmute the speakers", run: unmute_speakers },
    Fix { name: "turn_up_speakers", description: "Turn the speaker volume up to 50%", run: turn_up_speakers },
    Fix { name: "unmute_microphone", description: "Unmute the microphone", run: unmute_microphone },
    Fix { name: "turn_up_microphone", description: "Turn the microphone level up to 80%", run: turn_up_microphone },
    Fix { name: "allow_microphone", description: "Allow apps to use the microphone (GNOME privacy setting, as the user)", run: allow_microphone },
    Fix { name: "unblock_site_microphone", description: "Remove a web browser's block on the microphone for video-call websites (asks before closing the browser)", run: unblock_site_microphone },
];

/// Every probe (a few pactl/systemctl/gsettings runs in the user's session and the browser files: well under 1 s).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [card(c), server(c), speakers(c), microphone(c), privacy(c), browsers(c)].concat()
}

/// Below this an output or input counts as "turned all the way down" (as on Windows): 5% of 65536 (= 100%).
const QUIET: u64 = 3277;

fn nobody(id: &str) -> Vec<Finding> {
    vec![Finding::ok(id, Layer::Local, "Nobody is signed in at the screen, so there were no sound settings to check.", json!({}))]
}

/// `bin` is installed (the PATH programs run with).
fn has(c: &Ctx, bin: &str) -> bool {
    ["/usr/local/bin", "/usr/bin", "/bin"].iter().any(|d| c.path(&format!("{d}/{bin}")).exists())
}

fn card(c: &mut Ctx) -> Vec<Finding> {
    let cards = c.read("/proc/asound/cards");
    let v = json!({"cards": cards.lines().filter(|l| l.starts_with(|ch: char| ch == ' ' || ch.is_ascii_digit()) && l.contains("]:")).count()});
    if c.path("/proc/asound").is_dir() && (cards.is_empty() || cards.contains("no soundcards")) {
        vec![Finding::bad("audio.no_sound_card", Layer::Local, "The computer can't find any sound hardware (no sound driver is loaded).", v)]
    } else {
        vec![Finding::ok("audio.sound_card", Layer::Local, "The sound hardware is there.", v)]
    }
}

/// The user's sound units, sockets first (they start their service on demand).
const UNITS: &[&str] = &[
    "pipewire.socket",
    "pipewire-pulse.socket",
    "pulseaudio.socket",
    "pipewire.service",
    "pipewire-pulse.service",
    "wireplumber.service",
    "pipewire-media-session.service",
    "pulseaudio.service",
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Unit {
    pub id: String,
    /// Installed and switched on (not masked or disabled): it should run.
    pub wanted: bool,
    pub active: bool,
}

/// `systemctl show -p Id -p LoadState -p ActiveState -p UnitFileState` of several units (blank-line separated).
pub fn parse_units(text: &str) -> Vec<Unit> {
    text.split("\n\n")
        .filter_map(|b| {
            let p = session::props(b);
            Some(Unit {
                id: p.get("Id")?.to_string(),
                wanted: p.get("LoadState") == Some(&"loaded") && matches!(p.get("UnitFileState").copied(), Some("enabled" | "enabled-runtime" | "static" | "linked" | "linked-runtime" | "alias")),
                active: matches!(p.get("ActiveState").copied(), Some("active" | "activating" | "reloading")),
            })
        })
        .collect()
}

/// Units that should run but don't. A service started on demand by its socket only counts when that socket is down too;
/// PipeWire's session manager (no socket) only while PipeWire itself runs.
pub fn down(units: &[Unit]) -> Vec<String> {
    let up = |id: &str| units.iter().any(|u| u.id == id && u.active);
    let wanted = |id: &str| units.iter().any(|u| u.id == id && u.wanted);
    units
        .iter()
        .filter(|u| u.wanted && !u.active)
        .filter(|u| match u.id.strip_suffix(".service") {
            Some("wireplumber" | "pipewire-media-session") => up("pipewire.service"),
            Some(base) => !(wanted(&format!("{base}.socket")) && up(&format!("{base}.socket"))),
            None => true,
        })
        .map(|u| u.id.clone())
        .collect()
}

fn units(c: &mut Ctx, s: &Session) -> Vec<Unit> {
    let mut argv = vec!["systemctl", "--user", "show"];
    argv.extend(UNITS);
    argv.extend(["-p", "Id", "-p", "LoadState", "-p", "ActiveState", "-p", "UnitFileState"]);
    parse_units(&session::run_as(c, s, &argv).unwrap_or_default())
}

/// The sound server answers the user's programs.
fn answers(c: &mut Ctx, s: &Session) -> bool {
    if has(c, "pactl") { session::run_as(c, s, &["pactl", "-f", "json", "info"]).is_ok() } else { session::run_as(c, s, &["wpctl", "status"]).is_ok() }
}

fn server(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return nobody("audio.service") };
    if !has(c, "pactl") && !has(c, "wpctl") {
        return vec![Finding::ok("audio.service", Layer::Local, "No sound tools (pactl or wpctl) are installed, so the sound service was not checked.", json!({}))];
    }
    let (ok, units) = (answers(c, &s), units(c, &s));
    let down = down(&units);
    let v = json!({"answers": ok, "units": units, "down": down});
    c.bad = v.clone();
    if !ok || !down.is_empty() {
        vec![Finding::bad("audio.service_stopped", Layer::Local, "The sound service is not running for you.", v)]
    } else {
        vec![Finding::ok("audio.service", Layer::Local, "The sound service is running.", v)]
    }
}

/// One output (sink) or input (source).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Dev {
    pub name: String,
    pub description: String,
    pub muted: bool,
    /// Per channel, in channel-map order; 65536 = 100%.
    pub volume: Vec<u64>,
    /// The "Dummy Output" of a server that found no hardware, or a null sink.
    pub dummy: bool,
    /// Not a dummy and its active port isn't unplugged.
    pub usable: bool,
}

/// Sinks or sources of `pactl -f json list sinks|sources` (monitors of outputs left out).
pub fn parse_devs(v: &Value) -> Vec<Dev> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["properties"]["device.class"] != "monitor" && d["monitor_of_sink"].as_str().is_none_or(str::is_empty))
        .filter_map(|d| {
            let name = d["name"].as_str()?.to_string();
            let dummy = d["driver"] == "module-null-sink.c" || name == "auto_null";
            let port = d["ports"].as_array().into_iter().flatten().find(|p| d["active_port"].as_str().is_some_and(|a| p["name"] == a));
            let unplugged = port.is_some_and(|p| p["availability"] == "not available");
            let volume = d["channel_map"].as_str().unwrap_or("").split(',').filter_map(|ch| d["volume"][ch]["value"].as_u64()).collect();
            Some(Dev { description: d["description"].as_str().unwrap_or(&name).to_string(), name, muted: d["mute"] == true, volume, usable: !dummy && !unplugged, dummy })
        })
        .collect()
}

/// `wpctl get-volume`: "Volume: 0.40" or "Volume: 0.40 [MUTED]"; None when there is no default device.
pub fn parse_wpctl(out: &str, name: &str) -> Option<Dev> {
    let rest = out.lines().find_map(|l| l.trim().strip_prefix("Volume: "))?;
    let vol: f64 = rest.split_whitespace().next()?.parse().ok()?;
    Some(Dev { name: name.into(), description: String::new(), muted: rest.contains("[MUTED]"), volume: vec![(vol * 65536.0).round() as u64], dummy: false, usable: true })
}

pub enum Level {
    Missing,
    /// The default isn't usable; this one is.
    Wrong(Dev),
    Muted,
    Low,
    Ok,
}

pub fn level(devs: &[Dev], default: &str) -> Level {
    let cur = devs.iter().find(|d| d.name == default && d.usable);
    match (cur, devs.iter().find(|d| d.usable)) {
        (_, None) => Level::Missing,
        (None, Some(b)) => Level::Wrong(b.clone()),
        (Some(d), _) if d.muted => Level::Muted,
        (Some(d), _) if d.volume.iter().max().is_some_and(|v| *v < QUIET) => Level::Low,
        _ => Level::Ok,
    }
}

/// Outputs (`sink`) or inputs of the user's sound server and the current default's name. None: nothing answers.
fn devices(c: &mut Ctx, s: &Session, sink: bool) -> Option<(&'static str, Vec<Dev>, String)> {
    if has(c, "pactl") {
        let info: Value = serde_json::from_str(&session::run_as(c, s, &["pactl", "-f", "json", "info"]).ok()?).ok()?;
        let list: Value = serde_json::from_str(&session::run_as(c, s, &["pactl", "-f", "json", "list", if sink { "sinks" } else { "sources" }]).ok()?).ok()?;
        let default = info[if sink { "default_sink_name" } else { "default_source_name" }].as_str().unwrap_or("").to_string();
        Some(("pactl", parse_devs(&list), default))
    } else {
        let name = if sink { "@DEFAULT_AUDIO_SINK@" } else { "@DEFAULT_AUDIO_SOURCE@" };
        let out = session::run_as(c, s, &["wpctl", "get-volume", name]).ok()?;
        Some(("wpctl", parse_wpctl(&out, name).into_iter().collect(), name.to_string()))
    }
}

/// Shared by the speaker and microphone probes; leaves what the fixes need in `c.bad`.
fn check(c: &mut Ctx, sink: bool) -> Option<(Level, Value)> {
    let s = c.session()?;
    let Some((tool, devs, default)) = devices(c, &s, sink) else {
        c.bad = Value::Null;
        // The sound service probe reports a server that doesn't answer.
        return Some((Level::Ok, json!({"answers": false})));
    };
    let lv = level(&devs, &default);
    let cur = devs.iter().find(|d| d.name == default);
    let better = if let Level::Wrong(b) = &lv { Some(b.clone()) } else { None };
    let v = json!({"tool": tool, "sink": sink, "default": default, "dev": cur, "better": better, "name": better.as_ref().or(cur).map(|d| d.description.clone())});
    c.bad = v.clone();
    Some((lv, v))
}

fn speakers(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let Some(r) = check(c, true) else { return nobody("audio.speaker") };
    vec![match r {
        (Level::Missing, v) => Finding::bad("audio.no_speaker", l, "No working speakers or headphones are connected.", v),
        (Level::Wrong(b), v) => Finding::bad("audio.wrong_output", l, &format!("Sound goes to an output that can't play it, while \"{}\" is available.", b.description), v),
        (Level::Muted, v) => Finding::bad("audio.speaker_muted", l, "The sound is muted.", v),
        (Level::Low, v) => Finding::bad("audio.speaker_volume_low", l, "The volume is turned all the way down.", v),
        (Level::Ok, v) => Finding::ok("audio.speaker", l, "The speakers are on and audible.", v),
    }]
}

fn microphone(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let Some(r) = check(c, false) else { return nobody("audio.mic") };
    vec![match r {
        // shortcut: an unusable default microphone next to a working one is reported as missing, not switched over;
        // add a choose_microphone fix if that shows up.
        (Level::Missing | Level::Wrong(_), v) => Finding::bad("audio.no_mic", l, "No working microphone is connected.", v),
        (Level::Muted, v) => Finding::bad("audio.mic_muted", l, "The microphone is muted.", v),
        (Level::Low, v) => Finding::bad("audio.mic_volume_low", l, "The microphone is turned all the way down.", v),
        (Level::Ok, v) => Finding::ok("audio.mic", l, "The microphone is on.", v),
    }]
}

/// GNOME's privacy switch `key` (org.gnome.desktop.privacy) blocks the device for the person at the screen. False when
/// the desktop has no such switch.
pub fn privacy_blocks(c: &mut Ctx, s: &Session, key: &str) -> bool {
    session::run_as(c, s, &["gsettings", "get", "org.gnome.desktop.privacy", key]).is_ok_and(|o| o.trim() == "true")
}

fn privacy(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return nobody("audio.mic_allowed") };
    if privacy_blocks(c, &s, "disable-microphone") {
        vec![Finding::bad("audio.mic_blocked", Layer::Local, "The desktop's privacy settings block apps from using the microphone.", json!({"key": "disable-microphone"}))]
    } else {
        vec![Finding::ok("audio.mic_allowed", Layer::Local, "Apps are allowed to use the microphone.", json!({}))]
    }
}

fn browsers(c: &mut Ctx) -> Vec<Finding> {
    let (verdict, ev) = browser::verdict(c, Media::Mic);
    let (b, s, l) = (ev["browser"].as_str().unwrap_or("").to_string(), ev["site"].as_str().unwrap_or("").to_string(), Layer::Local);
    vec![match verdict {
        Verdict::AllSites => Finding::bad("audio.browser_mic_off_for_all_sites", l, &format!("{b} is set to block the microphone for every website."), ev),
        Verdict::Site => Finding::bad("audio.site_mic_blocked", l, &format!("{b} blocks the microphone for {s}."), ev),
        Verdict::Policy => Finding::bad("audio.browser_mic_policy", l, &format!("A policy on this computer stops {b} from using the microphone."), ev),
        Verdict::Ok => Finding::ok("audio.browser_mic", l, "No web browser blocks the microphone for video-call websites.", ev),
    }]
}

/// Journal `undo` (run in the user's session), then run `cmd` there.
fn in_session(c: &mut Ctx, s: &Session, j: &mut Journal, fix: &str, undo: &[&str], cmd: &[&str], done: &str) -> FixOutcome {
    if let Err(e) = j.record(fix, Undo::Exec { cmds: vec![s.argv(undo, session::TIMEOUT_SECS, c.admin)] }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    match session::run_as(c, s, cmd) {
        Ok(_) => Applied(done.into()),
        Err(e) => Failed(format!("Changing the sound setting failed: {e}")),
    }
}

/// Nothing to journal: starting the user's sound service again is not something to undo. The units that should run
/// but don't, or (a server that runs but doesn't answer) all of them.
fn restart_service(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    let units: Vec<Unit> = serde_json::from_value(c.bad["units"].clone()).unwrap_or_default();
    let mut todo: Vec<String> = down(&units);
    if todo.is_empty() {
        todo = units.iter().filter(|u| u.wanted).map(|u| u.id.clone()).collect();
    }
    if todo.is_empty() {
        return Skipped("No sound service is set up for this account.".into());
    }
    let mut argv = vec!["systemctl", "--user", "restart"];
    argv.extend(todo.iter().map(String::as_str));
    if let Err(e) = session::run_as(c, &s, &argv) {
        return Failed(format!("Starting the sound service failed: {e}"));
    }
    c.sleep(1);
    Applied("Started the sound service again.".into())
}

fn choose_speakers(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (Some(better), Some(was)) = (c.bad["better"]["name"].as_str().map(String::from), c.bad["default"].as_str().map(String::from)) else {
        return Skipped("No better sound output to switch to.".into());
    };
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    let desc = c.bad["better"]["description"].as_str().unwrap_or(&better).to_string();
    in_session(c, &s, j, "choose_speakers", &["pactl", "set-default-sink", &was], &["pactl", "set-default-sink", &better], &format!("Sound now goes to \"{desc}\"."))
}

/// Unmutes (`mute`) or turns up to `pct` percent the device the probe found, journaling its old state.
fn adjust(c: &mut Ctx, j: &mut Journal, fix: &str, sink: bool, mute: bool, pct: u32, done: &str) -> FixOutcome {
    let Some(d) = serde_json::from_value::<Dev>(c.bad["dev"].clone()).ok().filter(|_| c.bad["sink"] == sink) else {
        return Skipped("No sound device to adjust.".into());
    };
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    let wp = c.bad["tool"] == "wpctl";
    let verb = |what: &str| if wp { format!("set-{what}") } else { format!("set-{}-{what}", if sink { "sink" } else { "source" }) };
    let tool = if wp { "wpctl" } else { "pactl" };
    let (undo, cmd): (Vec<String>, Vec<String>) = if mute {
        if !d.muted {
            return Skipped("It is not muted.".into());
        }
        (vec![tool.into(), verb("mute"), d.name.clone(), "1".into()], vec![tool.into(), verb("mute"), d.name.clone(), "0".into()])
    } else {
        // pactl: the raw value of each channel; wpctl: one linear factor.
        let old: Vec<String> = if wp { d.volume.iter().take(1).map(|v| format!("{:.4}", *v as f64 / 65536.0)).collect() } else { d.volume.iter().map(u64::to_string).collect() };
        if old.is_empty() {
            return Skipped("The volume could not be read.".into());
        }
        let new = if wp { format!("{:.2}", pct as f64 / 100.0) } else { format!("{pct}%") };
        ([vec![tool.into(), verb("volume"), d.name.clone()], old].concat(), vec![tool.into(), verb("volume"), d.name.clone(), new])
    };
    let (undo, cmd): (Vec<&str>, Vec<&str>) = (undo.iter().map(String::as_str).collect(), cmd.iter().map(String::as_str).collect());
    in_session(c, &s, j, fix, &undo, &cmd, done)
}

fn unmute_speakers(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "unmute_speakers", true, true, 0, "Unmuted the speakers.")
}

fn turn_up_speakers(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "turn_up_speakers", true, false, 50, "Turned the speaker volume up to half.")
}

fn unmute_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "unmute_microphone", false, true, 0, "Unmuted the microphone.")
}

fn turn_up_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "turn_up_microphone", false, false, 80, "Turned the microphone level up.")
}

/// Switches GNOME's privacy `key` off for the person at the screen (undo: back on).
pub fn allow(c: &mut Ctx, j: &mut Journal, fix: &str, key: &str, done: &str) -> FixOutcome {
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    if !privacy_blocks(c, &s, key) {
        return Skipped("It is already allowed.".into());
    }
    let schema = "org.gnome.desktop.privacy";
    in_session(c, &s, j, fix, &["gsettings", "set", schema, key, "true"], &["gsettings", "set", schema, key, "false"], done)
}

fn allow_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    allow(c, j, "allow_microphone", "disable-microphone", "Allowed apps to use the microphone again.")
}

fn unblock_site_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    browser::unblock(c, j, Media::Mic, "unblock_site_microphone")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::session::tests::{AS_USER, gnome_x11};
    use crate::linux::tests::Fake;

    /// The Jetson's `pactl -f json list sinks` (trimmed) plus a null sink as the default.
    const SINKS: &str = r#"[{"index":0,"state":"SUSPENDED","name":"alsa_output.platform-sound.analog-stereo","description":"Built-in Audio Analog Stereo","driver":"module-alsa-card.c","channel_map":"front-left,front-right","mute":false,"volume":{"front-left":{"value":65536,"value_percent":"100%","db":"0.00 dB"},"front-right":{"value":32768,"value_percent":"50%","db":"-18.06 dB"}},"monitor_source":"alsa_output.platform-sound.analog-stereo.monitor","properties":{"device.class":"sound"},"ports":[{"name":"analog-output","availability":"availability unknown"}],"active_port":"analog-output"},
{"index":1,"name":"lab_null","description":"Null Output","driver":"module-null-sink.c","channel_map":"front-left,front-right","mute":false,"volume":{"front-left":{"value":65536},"front-right":{"value":65536}},"properties":{"device.class":"abstract"},"ports":[],"active_port":null}]"#;
    const SOURCES: &str = r#"[{"name":"alsa_output.platform-sound.analog-stereo.monitor","driver":"module-alsa-card.c","channel_map":"mono","mute":false,"volume":{"mono":{"value":65536}},"monitor_of_sink":"alsa_output.platform-sound.analog-stereo","properties":{"device.class":"monitor"},"ports":[]},
{"name":"alsa_input.platform-sound.analog-stereo","description":"Built-in Audio Analog Stereo","driver":"module-alsa-card.c","channel_map":"front-left,front-right","mute":true,"volume":{"front-left":{"value":0},"front-right":{"value":0}},"monitor_of_sink":null,"properties":{"device.class":"sound"},"ports":[{"name":"analog-input","availability":"availability unknown"}],"active_port":"analog-input"}]"#;

    fn pulse(f: &Fake, default_sink: &str) -> Ctx {
        gnome_x11(f);
        f.file("/usr/bin/pactl", "");
        f.on(&format!("{AS_USER} pactl -f json info"), Ok(&format!(r#"{{"server_name":"pulseaudio","default_sink_name":"{default_sink}","default_source_name":"alsa_input.platform-sound.analog-stereo"}}"#)));
        f.on(&format!("{AS_USER} pactl -f json list sinks"), Ok(SINKS));
        f.on(&format!("{AS_USER} pactl -f json list sources"), Ok(SOURCES));
        f.ctx()
    }

    #[test]
    fn parses_pactl_and_wpctl() {
        let sinks = parse_devs(&serde_json::from_str(SINKS).unwrap());
        assert_eq!((sinks[0].volume.clone(), sinks[0].usable, sinks[1].dummy, sinks[1].usable), (vec![65536, 32768], true, true, false));
        let sources = parse_devs(&serde_json::from_str(SOURCES).unwrap());
        assert_eq!((sources.len(), sources[0].muted), (1, true), "the output's monitor is not a microphone");
        assert_eq!(parse_wpctl("Volume: 0.40 [MUTED]\n", "@DEFAULT_AUDIO_SINK@").map(|d| (d.muted, d.volume)), Some((true, vec![26214])));
        assert_eq!(parse_wpctl("", "x"), None);
        let unplugged = r#"[{"name":"hdmi","driver":"module-alsa-card.c","channel_map":"mono","mute":false,"volume":{"mono":{"value":1}},"ports":[{"name":"hdmi-output-0","availability":"not available"}],"active_port":"hdmi-output-0","properties":{}}]"#;
        assert!(!parse_devs(&serde_json::from_str(unplugged).unwrap())[0].usable);
    }

    #[test]
    fn levels() {
        let d = |name: &str, muted, vol: u64, usable: bool| Dev { name: name.into(), description: name.into(), muted, volume: vec![vol, 10], dummy: !usable, usable };
        assert!(matches!(level(&[], "x"), Level::Missing));
        assert!(matches!(level(&[d("null", false, 65536, false)], "null"), Level::Missing), "only a dummy output");
        assert!(matches!(level(&[d("null", false, 65536, false), d("hw", false, 65536, true)], "null"), Level::Wrong(b) if b.name == "hw"));
        assert!(matches!(level(&[d("hw", true, 65536, true)], "hw"), Level::Muted));
        assert!(matches!(level(&[d("hw", false, 3000, true)], "hw"), Level::Low));
        assert!(matches!(level(&[d("hw", false, 30000, true)], "hw"), Level::Ok));
    }

    #[test]
    fn units_down() {
        let show = |id: &str, load: &str, active: &str, file: &str| format!("Id={id}\nLoadState={load}\nActiveState={active}\nUnitFileState={file}\n");
        let jetson = [
            show("pulseaudio.socket", "loaded", "inactive", "enabled"),
            show("pipewire.service", "loaded", "active", "enabled"),
            show("pipewire-media-session.service", "loaded", "inactive", "enabled"),
            show("wireplumber.service", "not-found", "inactive", ""),
            show("pulseaudio.service", "loaded", "inactive", "enabled"),
        ]
        .join("\n");
        assert_eq!(down(&parse_units(&jetson)), ["pulseaudio.socket", "pipewire-media-session.service", "pulseaudio.service"]);
        let on_demand = [show("pipewire.socket", "loaded", "active", "enabled"), show("pipewire.service", "loaded", "inactive", "enabled"), show("wireplumber.service", "loaded", "inactive", "enabled")].join("\n");
        assert!(down(&parse_units(&on_demand)).is_empty(), "PipeWire not started yet by its socket is fine");
        assert!(down(&parse_units(&show("pulseaudio.service", "masked", "inactive", "masked"))).is_empty());
    }

    #[test]
    fn wrong_output_then_choose_speakers_with_undo() {
        let f = Fake::new("audio-wrong");
        let mut c = pulse(&f, "lab_null");
        let found = speakers(&mut c);
        assert_eq!(found[0].id, "audio.wrong_output");
        f.on(&format!("{AS_USER} pactl set-default-sink alsa_output.platform-sound.analog-stereo"), Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(choose_speakers(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), format!("{AS_USER} pactl set-default-sink lab_null"));
    }

    #[test]
    fn muted_microphone_and_low_volume_fixes_journal_the_old_values() {
        let f = Fake::new("audio-mic");
        let mut c = pulse(&f, "alsa_output.platform-sound.analog-stereo");
        assert_eq!(speakers(&mut c)[0].id, "audio.speaker");
        assert_eq!(microphone(&mut c)[0].id, "audio.mic_muted");
        let src = "alsa_input.platform-sound.analog-stereo";
        f.on(&format!("{AS_USER} pactl set-source-mute {src} 0"), Ok("")).on(&format!("{AS_USER} pactl set-source-volume {src} 80%"), Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(unmute_microphone(&mut c, &mut j), Applied(_)));
        assert!(matches!(turn_up_microphone(&mut c, &mut j), Applied(_)));
        assert!(matches!(unmute_speakers(&mut c, &mut j), Skipped(_)), "the probe's device is the microphone");
        let undo: Vec<String> = j.entries.iter().map(|e| if let Undo::Exec { cmds } = &e.undo { cmds[0].join(" ") } else { panic!() }).collect();
        assert_eq!(undo, [format!("{AS_USER} pactl set-source-mute {src} 1"), format!("{AS_USER} pactl set-source-volume {src} 0 0")]);
    }

    #[test]
    fn wpctl_only_and_server_down() {
        let f = Fake::new("audio-wp");
        gnome_x11(&f);
        f.file("/usr/bin/wpctl", "");
        f.on(&format!("{AS_USER} wpctl get-volume @DEFAULT_AUDIO_SINK@"), Ok("Volume: 0.00\n"));
        let mut c = f.ctx();
        assert_eq!(speakers(&mut c)[0].id, "audio.speaker_volume_low");
        f.on(&format!("{AS_USER} wpctl set-volume @DEFAULT_AUDIO_SINK@ 0.50"), Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(turn_up_speakers(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), format!("{AS_USER} wpctl set-volume @DEFAULT_AUDIO_SINK@ 0.0000"));
        // wpctl status fails: the server is down; its units say which.
        let units = "systemctl --user show pipewire.socket pipewire-pulse.socket pulseaudio.socket pipewire.service pipewire-pulse.service wireplumber.service pipewire-media-session.service pulseaudio.service -p Id -p LoadState -p ActiveState -p UnitFileState";
        f.on(&format!("{AS_USER} {units}"), Ok("Id=pipewire.socket\nLoadState=loaded\nActiveState=inactive\nUnitFileState=enabled\n\nId=pipewire.service\nLoadState=loaded\nActiveState=inactive\nUnitFileState=enabled\n"));
        assert_eq!(server(&mut c)[0].id, "audio.service_stopped");
        f.on(&format!("{AS_USER} systemctl --user restart pipewire.socket pipewire.service"), Ok(""));
        assert!(matches!(restart_service(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries.len(), 1, "a restart is not journaled");
    }

    #[test]
    fn gnome_microphone_privacy() {
        let f = Fake::new("audio-priv");
        gnome_x11(&f);
        let get = format!("{AS_USER} gsettings get org.gnome.desktop.privacy disable-microphone");
        f.on(&get, Ok("true\n")).on(&format!("{AS_USER} gsettings set org.gnome.desktop.privacy disable-microphone false"), Ok(""));
        let mut c = f.ctx();
        assert_eq!(privacy(&mut c)[0].id, "audio.mic_blocked");
        let mut j = Journal::new("t", None);
        assert!(matches!(allow_microphone(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), format!("{AS_USER} gsettings set org.gnome.desktop.privacy disable-microphone true"));
        f.on(&get, Err("exit 1: No such schema"));
        assert_eq!(privacy(&mut c)[0].id, "audio.mic_allowed", "no GNOME: nothing to block");
    }

    #[test]
    fn no_sound_card() {
        let f = Fake::new("audio-card");
        f.file("/proc/asound/cards", "--- no soundcards ---\n");
        assert_eq!(card(&mut f.ctx())[0].id, "audio.no_sound_card");
        f.file("/proc/asound/cards", " 0 [HDA            ]: tegra-hda - NVIDIA Jetson AGX Orin HDA\n                      NVIDIA Jetson AGX Orin HDA at 0x3518000 irq 124\n");
        let found = card(&mut f.ctx());
        assert_eq!((found[0].id.as_str(), found[0].evidence["cards"].as_u64()), ("audio.sound_card", Some(1)));
    }
}
