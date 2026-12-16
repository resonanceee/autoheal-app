//! Read-only diagnosis of an Android phone plugged into this computer with USB debugging on (run_rules phone): the
//! adb protocol straight over USB (`adb_client`, no Google adb). Rules decide the findings; the model gets the facts:
//! counts and app package names only. Crash contents are never read (`dumpsys dropbox` without --print lists each
//! entry's first line only).

use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The read-only shell commands' outputs, as the phone printed them.
#[derive(Default)]
pub struct Raw {
    pub props: String,
    pub battery: String,
    /// `dumpsys activity broadcasts | grep CYCLE_COUNT`, Android 14 and later (empty before).
    pub cycles: String,
    pub df: String,
    pub diskstats: String,
    pub batterystats: String,
    pub packages: String,
    pub netstats: String,
    pub dropbox: String,
}

const PROPS: &str = "getprop ro.product.manufacturer; getprop ro.product.model; getprop ro.build.version.release; getprop ro.build.version.sdk; getprop ro.build.version.security_patch";

/// A battery this hot (°C) or this many charge cycles is reported.
const HOT_C: f64 = 45.0;
const WORN_CYCLES: u64 = 800;
const FULL_PCT: u64 = 90;
/// One app using this share of the battery in the background, out of at least `HOG_MIN_MAH` used since the last charge.
const HOG_SHARE: f64 = 0.15;
const HOG_MIN_MAH: f64 = 100.0;
/// One app using this much mobile data in 30 days (MB), and at least half of all of it.
const DATA_HOG_MB: u64 = 500;
/// Crashes and freezes of one app among the entries the phone keeps (a few days).
const CRASHES: u64 = 3;

fn re(p: &str) -> regex::Regex {
    regex::Regex::new(p).expect("valid pattern")
}

fn num<T: std::str::FromStr>(m: Option<regex::Match>) -> Option<T> {
    m?.as_str().parse().ok()
}

fn props(out: &str) -> Value {
    let l: Vec<&str> = out.lines().map(str::trim).collect();
    let g = |i: usize| l.get(i).copied().unwrap_or("");
    json!({"manufacturer": g(0), "model": g(1), "android": g(2), "sdk": g(3).parse::<u32>().ok(), "security_patch": g(4)})
}

/// The first `key: number` of `dumpsys battery` (OEMs print sections of their own before Android's).
fn field(out: &str, key: &str) -> Option<i64> {
    out.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix(':')?.trim().parse().ok())
}

const STATUS: [&str; 6] = ["", "unknown", "charging", "discharging", "not_charging", "full"];
const HEALTH: [&str; 8] = ["", "unknown", "good", "overheat", "dead", "over_voltage", "failure", "cold"];

fn battery(out: &str, cycles: &str) -> Value {
    let word = |t: &[&'static str], k| field(out, k).and_then(|i| usize::try_from(i).ok()).and_then(|i| t.get(i).copied());
    json!({
        "level": field(out, "level"), "status": word(&STATUS, "status"), "health": word(&HEALTH, "health"),
        "temperature_c": field(out, "temperature").map(|t| t as f64 / 10.0),
        "cycle_count": num::<u64>(re(r"CYCLE_COUNT\D{0,3}(\d+)").captures(cycles).and_then(|c| c.get(1))),
    })
}

/// Storage of /data: `df` (1K blocks, toybox's default), else diskstats' Data-Free line; and what fills it.
fn storage(df: &str, diskstats: &str) -> Value {
    let gb = |b: u64| (b as f64 / 1e8).round() / 10.0;
    let f: Vec<&str> = df.lines().last().unwrap_or("").split_whitespace().collect();
    let from_df = f.iter().position(|x| x.ends_with('%')).filter(|&p| p >= 3).and_then(|p| {
        Some((f[p].trim_end_matches('%').parse::<u64>().ok()?, f[p - 3].parse::<u64>().ok()? * 1024, f[p - 1].parse::<u64>().ok()? * 1024))
    });
    let from_stats = || {
        let c = re(r"Data-Free: (\d+)K / (\d+)K total = (\d+)% free").captures(diskstats)?;
        Some((100 - num::<u64>(c.get(3))?.min(100), num::<u64>(c.get(2))? * 1024, num::<u64>(c.get(1))? * 1024))
    };
    let (pct, total, free) = from_df.or_else(from_stats).map_or((None, None, None), |(p, t, f)| (Some(p), Some(gb(t)), Some(gb(f))));
    let size = |k: &str| re(&format!(r"(?m)^{k}: (\d+)")).captures(diskstats).and_then(|c| num::<u64>(c.get(1))).map(gb);
    json!({
        "used_pct": pct, "total_gb": total, "free_gb": free,
        "apps_gb": size("App Size"), "app_data_gb": size("App Data Size"), "app_cache_gb": size("App Cache Size"),
        "photos_gb": size("Photos Size"), "videos_gb": size("Videos Size"), "audio_gb": size("Audio Size"), "downloads_gb": size("Downloads Size"),
    })
}

/// `u0a148` (user 0, app 148) → 10148; `1000` → 1000; isolated and SDK sandbox ids → None.
fn uid(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse() {
        return Some(n);
    }
    let (user, app) = s.strip_prefix('u')?.split_once('a')?;
    Some(user.parse::<u32>().ok()? * 100_000 + 10_000 + app.parse::<u32>().ok()?)
}

/// `pm list packages -U`: the package of each uid (the first, for a uid several share).
fn packages(out: &str) -> BTreeMap<u32, String> {
    let mut m = BTreeMap::new();
    for c in re(r"package:(\S+) uid:(\d+)").captures_iter(out) {
        if let Some(u) = num(c.get(2)) {
            m.entry(u).or_insert_with(|| c[1].to_string());
        }
    }
    m
}

/// `dumpsys batterystats --charged`, Estimated power use: the computed drain (mAh) and each uid's (total, background).
fn batterystats(out: &str) -> (Option<f64>, Vec<(u32, f64, f64)>) {
    let drain = num(re(r"Computed drain: ([\d.]+)").captures(out).and_then(|c| c.get(1)));
    let line = re(r"(?m)^\s*UID (\w+): ([\d.]+)([^(\n]*)");
    let part = |head: &str, k: &str| num::<f64>(re(&format!(r"\b{k}: ([\d.]+)")).captures(head).and_then(|c| c.get(1))).unwrap_or(0.0);
    let uids = line
        .captures_iter(out)
        .filter_map(|c| Some((uid(&c[1])?, num(c.get(2))?, part(&c[3], "bg") + part(&c[3], "cached"))))
        .collect();
    (drain, uids)
}

/// `dumpsys netstats detail`, UID stats: (mobile, other) bytes per uid in the 30 days before its newest entry.
fn netstats(out: &str) -> BTreeMap<u32, (u64, u64)> {
    let start = out.find(r"UID stats:").unwrap_or(out.len());
    let sect = &out[start..];
    let sect = &sect[..sect.find(r"UID tag stats:").unwrap_or(sect.len())];
    let (ident, bucket) = (re(r"uid=(-?\d+)"), re(r"st=(\d+) rb=(\d+) rp=\d+ tb=(\d+)"));
    let (mut cur, mut rows) = (None, vec![]);
    for l in sect.lines() {
        if l.contains("ident=") {
            // TYPE_MOBILE is 0.
            cur = ident.captures(l).and_then(|c| num::<u32>(c.get(1))).map(|u| (u, l.contains("{type=0,")));
        } else if let (Some(c), Some(b)) = (cur, bucket.captures(l)) {
            rows.push((c, num::<u64>(b.get(1)).unwrap_or(0), num::<u64>(b.get(2)).unwrap_or(0) + num::<u64>(b.get(3)).unwrap_or(0)));
        }
    }
    let since = rows.iter().map(|r| r.1).max().unwrap_or(0).saturating_sub(30 * 86_400);
    let mut m: BTreeMap<u32, (u64, u64)> = BTreeMap::new();
    for ((u, mobile), _, bytes) in rows.into_iter().filter(|r| r.1 >= since) {
        let e = m.entry(u).or_default();
        if mobile { e.0 += bytes } else { e.1 += bytes }
    }
    m
}

/// `dumpsys dropbox` entry list: crashes and freezes (ANRs) per app, by the package in each entry's first line.
fn crashes(out: &str) -> BTreeMap<String, u64> {
    let entry = re(r"(?m)^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d (\w+) \(.*\n\s*Process: ([A-Za-z0-9._:]+)");
    let mut m = BTreeMap::new();
    for c in entry.captures_iter(out).filter(|c| c[1].ends_with("_crash") || c[1].ends_with("_anr")) {
        *m.entry(c[2].to_string()).or_insert(0) += 1;
    }
    m
}

/// What the user calls an app: its name for common packages, else the package's own word ("com.viber.voip" -> "Viber");
/// the package stays in the evidence for the model.
pub fn app_name(pkg: &str) -> String {
    const KNOWN: &[(&str, &str)] = &[("com.google.android.youtube", "YouTube"), ("com.android.vending", "Google Play"), ("com.android.chrome", "Chrome"),
        ("com.google.android.gm", "Gmail"), ("com.google.android.apps.maps", "Google Maps"), ("com.google.android.apps.photos", "Google Photos"),
        ("com.whatsapp", "WhatsApp"), ("com.facebook.katana", "Facebook"), ("com.facebook.orca", "Messenger"), ("com.instagram.android", "Instagram"),
        ("com.zhiliaoapp.musically", "TikTok"), ("com.snapchat.android", "Snapchat"), ("org.telegram.messenger", "Telegram"), ("com.viber.voip", "Viber"),
        ("com.spotify.music", "Spotify"), ("com.netflix.mediaclient", "Netflix"), ("com.openai.chatgpt", "ChatGPT"), ("com.microsoft.teams", "Teams"),
        ("us.zoom.videomeetings", "Zoom"), ("com.discord", "Discord")];
    if let Some((_, n)) = KNOWN.iter().find(|(p, _)| *p == pkg) {
        return (*n).to_string();
    }
    const SKIP: &[&str] = &["com", "org", "net", "android", "app", "apps", "google", "mobile", "client", "free", "lite", "voip", "us", "de", "it", "ru"];
    let word = pkg.split('.').rev().find(|w| !SKIP.contains(w) && w.len() > 1).unwrap_or(pkg);
    let mut c = word.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn finding(id: &str, ok: bool, summary: String, evidence: Value) -> Value {
    json!({"id": id, "ok": ok, "summary": summary, "evidence": evidence})
}

/// The rules over what the phone printed: a rules report of category phone (platform android) with its facts.
pub fn report(raw: &Raw) -> Value {
    let (device, bat, store) = (props(&raw.props), battery(&raw.battery, &raw.cycles), storage(&raw.df, &raw.diskstats));
    let pkgs = packages(&raw.packages);
    let app = |u: u32| (u >= 10_000).then(|| pkgs.get(&u).cloned()).flatten();
    let mut found = vec![];

    let health = bat["health"].as_str().unwrap_or("");
    let temp = bat["temperature_c"].as_f64().unwrap_or(0.0);
    let cycles = bat["cycle_count"].as_u64().unwrap_or(0);
    found.push(match health {
        "dead" | "over_voltage" | "failure" => finding("phone.battery", false, "The phone reports that its battery is failing. Autoheal can't fix hardware: have the battery checked or replaced.".into(), bat.clone()),
        "cold" => finding("phone.battery", false, "The phone's battery is too cold to charge. Let the phone warm up to room temperature.".into(), bat.clone()),
        _ if health == "overheat" || temp >= HOT_C => finding("phone.battery", false, "The phone's battery is too hot. Take it out of its case, out of the sun and off the charger until it cools down.".into(), bat.clone()),
        _ if cycles >= WORN_CYCLES => finding("phone.battery", false, format!("The phone's battery is worn: it has been charged {cycles} times. A new battery makes it last longer again."), bat.clone()),
        _ => finding("phone.battery", true, String::new(), bat.clone()),
    });

    let pct = store["used_pct"].as_u64().unwrap_or(0);
    found.push(if pct > FULL_PCT {
        finding("phone.storage", false, format!("The phone's storage is {pct}% full. Delete apps, photos or videos you don't need, or copy them to a computer first."), store.clone())
    } else {
        finding("phone.storage", true, String::new(), store.clone())
    });

    let (drain, uses) = batterystats(&raw.batterystats);
    let drain = drain.or_else(|| Some(uses.iter().map(|u| u.1).sum::<f64>())).filter(|d| *d > 0.0).unwrap_or(f64::INFINITY);
    let mut by_bg: Vec<_> = uses.iter().filter_map(|&(u, total, bg)| Some((app(u)?, total, bg))).collect();
    let top_battery: Vec<Value> = by_bg.iter().take(5).map(|(a, t, bg)| json!({"app": a, "pct": (t / drain * 100.0).round(), "background_pct": (bg / drain * 100.0).round()})).collect();
    by_bg.sort_by(|a, b| b.2.total_cmp(&a.2));
    found.push(match by_bg.first().filter(|(_, _, bg)| drain >= HOG_MIN_MAH && drain.is_finite() && bg / drain >= HOG_SHARE) {
        Some((a, _, bg)) => {
            let share = (bg / drain * 100.0).round();
            finding("phone.battery_hog", false, format!("{a} used {share}% of the battery in the background since the last full charge.", a = app_name(a)), json!({"app": a, "background_pct": share}))
        }
        None => finding("phone.battery_hog", true, String::new(), json!({})),
    });

    let net = netstats(&raw.netstats);
    let mb = |b: u64| b / 1_000_000;
    let mobile_total: u64 = net.values().map(|v| v.0).sum();
    let mut data: Vec<_> = net.iter().filter_map(|(&u, &(m, o))| Some((app(u)?, m, o))).collect();
    data.sort_by_key(|(_, m, o)| std::cmp::Reverse(m + o));
    let top_data: Vec<Value> = data.iter().take(5).map(|(a, m, o)| json!({"app": a, "mobile_mb": mb(*m), "wifi_mb": mb(*o)})).collect();
    data.sort_by_key(|(_, m, _)| std::cmp::Reverse(*m));
    found.push(match data.first().filter(|(_, m, _)| mb(*m) >= DATA_HOG_MB && m * 2 >= mobile_total) {
        Some((a, m, _)) => {
            let (used, share) = (mb(*m), m * 100 / mobile_total.max(1));
            finding("phone.data_hog", false, format!("{a} used {used} MB of mobile data in the last 30 days, {share}% of all the phone's mobile data.", a = app_name(a)), json!({"app": a, "mobile_mb": used, "pct": share}))
        }
        None => finding("phone.data_hog", true, String::new(), json!({"mobile_mb_30d": mb(mobile_total)})),
    });

    let crashed = crashes(&raw.dropbox);
    let mut worst: Vec<_> = crashed.iter().collect();
    worst.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    found.push(match worst.first().filter(|(_, n)| **n >= CRASHES) {
        Some((a, n)) => finding("phone.crashes", false, format!("{a} crashed or stopped responding {n} times in the last few days. Update it in the Play Store; if it keeps happening, clear its cache or reinstall it.", a = app_name(a)), json!({"app": a, "count": n})),
        None => finding("phone.crashes", true, String::new(), json!({})),
    });

    let bad: Vec<&Value> = found.iter().filter(|f| f["ok"] == false).collect();
    json!({
        "category": "phone", "platform": "android",
        "status": if bad.is_empty() { "healthy" } else { "needs_user" },
        "root_cause": bad.first().map(|f| f["id"].clone()),
        "summary": if bad.is_empty() { "The phone looks healthy: its battery, storage and apps are fine.".to_string() } else { bad.iter().filter_map(|f| f["summary"].as_str()).collect::<Vec<_>>().join(" ") },
        "findings": found, "actions": [],
        "phone": {
            "platform": "android", "device": device, "battery": bat, "storage": store, "top_battery": top_battery, "top_data_30d": top_data,
            "crashes": worst.iter().take(5).map(|(a, n)| json!({"app": a, "count": n})).collect::<Vec<_>>(),
        },
    })
}

/// Why the phone could not be read.
#[derive(Debug, PartialEq)]
pub enum Fail {
    /// No phone with USB debugging on is plugged in.
    NotFound,
    /// The phone has not allowed this computer (its "Allow USB debugging?" question).
    NotAllowed,
    /// Another program (an adb server: adb, Android Studio, scrcpy) holds the phone.
    Busy,
    /// Windows: no USB driver for the phone's debugging interface.
    NoDriver,
    Other(String),
}

const ENABLE: [&str; 3] = [
    "On the phone, open Settings, then About phone (on some phones: Software information or Version), and tap Build number 7 times.",
    "Go back to Settings, open Developer options (under System or Additional settings) and switch on USB debugging.",
    "Plug the phone into this computer with its USB cable, unlock it, tick \"Always allow from this computer\" and tap Allow.",
];

/// The rules report of a phone that could not be read: what to do, in a few steps.
pub fn not_read(f: &Fail) -> Value {
    let (id, summary, steps): (&str, String, Vec<&str>) = match f {
        Fail::NotFound => ("phone.not_found", "No Android phone with USB debugging is plugged in. Switch USB debugging on once, then plug the phone in:".into(), ENABLE.to_vec()),
        Fail::NotAllowed => ("phone.not_allowed", "The phone has not allowed this computer yet.".into(), ENABLE[2..].to_vec()),
        Fail::Busy => ("phone.busy", "Another program on this computer is using the phone (Android tools). Close it, then check again.".into(), vec![]),
        Fail::NoDriver => (
            "phone.no_driver",
            "Windows has no driver for the phone's USB debugging.".into(),
            vec!["Install the phone maker's USB driver (or Google's USB driver), then unplug the phone and plug it in again.", "Phones with Android 10 or later need no driver: update the phone if you can."],
        ),
        Fail::Other(_) => ("phone.unreadable", "Autoheal could not read the phone.".into(), vec!["Unplug the phone, plug it in again and unlock it, then try again."]),
    };
    // The library's own error text is for Details (History, the report), never the answer's line.
    let evidence = match f {
        Fail::Other(e) => json!({"error": e}),
        _ => json!({}),
    };
    json!({
        "category": "phone", "platform": "android", "status": "needs_user", "root_cause": id, "summary": summary,
        "findings": [finding(id, false, summary.clone(), evidence)], "actions": [], "steps_for_user": steps,
    })
}

/// Progress line while the phone shows its "Allow USB debugging?" question.
pub const ALLOW: &str = "Unlock the phone and tap Allow on its USB debugging question (tick \"Always allow\")";

/// Reads a phone plugged in now and reports on it (`report`, or `not_read`). `say`: progress lines for the user.
#[cfg(any(target_os = "macos", windows))]
pub fn check(say: &mut dyn FnMut(&str)) -> Value {
    match usb::read(&autoheal_core::data_dir(), say) {
        Ok(raw) => report(&raw),
        Err(f) => not_read(&f),
    }
}

#[cfg(any(target_os = "macos", windows))]
mod usb {
    use super::{ALLOW, Fail, PROPS, Raw};
    use adb_client::usb::{ADBUSBDevice, find_all_connected_adb_devices};
    use adb_client::{ADBDeviceExt, RustADBError};
    use std::path::{Path, PathBuf};

    /// The port an adb server listens on (adb itself, Android Studio, scrcpy all start one).
    pub(super) const ADB_PORT: u16 = 5037;

    /// An adb server runs on this computer: it holds the phone's USB interface, so libusb gets Access denied or Busy.
    pub(super) fn adb_server(port: u16) -> bool {
        std::net::TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, port).into(), std::time::Duration::from_millis(300)).is_ok()
    }

    /// What an adb_client error means for the user. `windows`: a USB interface libusb can't open there has no WinUSB
    /// driver bound (Android 10 and later bind it by themselves). `adb`: an adb server runs here (`adb_server`).
    pub(super) fn fail_of(e: &RustADBError, windows: bool, adb: bool) -> Fail {
        use rusb::Error as U;
        match e {
            RustADBError::DeviceNotFound(_) | RustADBError::USBDeviceNotFound(..) | RustADBError::UsbError(U::NoDevice) => Fail::NotFound,
            RustADBError::DeviceBusy | RustADBError::UsbError(U::Busy) => Fail::Busy,
            // issue #49: an adb server holding the interface, not missing permissions or a driver.
            RustADBError::UsbError(U::Access | U::Io | U::Other | U::NotSupported | U::NotFound) if adb => Fail::Busy,
            // The phone waits for the user's Allow (10 s per try), or answered the key with another AUTH.
            RustADBError::UsbError(rusb::Error::Timeout) | RustADBError::WrongResponseReceived(..) | RustADBError::ADBRequestFailed(_) => Fail::NotAllowed,
            RustADBError::UsbError(rusb::Error::NotSupported | rusb::Error::NotFound | rusb::Error::Access) if windows => Fail::NoDriver,
            e => Fail::Other(e.to_string()),
        }
    }

    /// Autoheal's own adb key in its data folder (only SYSTEM/root may read it), made once: the phone's "Always allow"
    /// remembers it. adb_client would make a new one on every run.
    pub(super) fn key(data: &Path) -> Result<PathBuf, String> {
        use rsa::pkcs8::{EncodePrivateKey, LineEnding};
        let p = data.join("adbkey");
        if !p.exists() {
            let k = rsa::PrivateKey::new(&mut rand::rngs::SysRng, 2048).map_err(|e| e.to_string())?;
            let pem = k.to_pkcs8_pem(LineEnding::LF).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(data).and_then(|_| std::fs::write(&p, pem.as_bytes())).map_err(|e| e.to_string())?;
        }
        Ok(p)
    }

    fn sh(d: &ADBUSBDevice, cmd: &str) -> String {
        let mut out = vec![];
        // A command an OEM lacks prints nothing useful: its parser then finds nothing.
        let _ = d.shell_command(cmd, Some(&mut out), None);
        String::from_utf8_lossy(&out).into_owned()
    }

    pub(super) fn read(data: &Path, say: &mut dyn FnMut(&str)) -> Result<Raw, Fail> {
        let windows = cfg!(windows);
        let key = key(data).map_err(Fail::Other)?;
        let phones = find_all_connected_adb_devices().map_err(|e| fail_of(&e, windows, adb_server(ADB_PORT)))?;
        let p = phones.first().ok_or(Fail::NotFound)?;
        // About a minute for the user to unlock the phone and tap Allow.
        let mut tries = 0;
        let d = loop {
            match ADBUSBDevice::new_with_custom_private_key(p.vendor_id, p.product_id, &key) {
                Ok(d) => break d,
                Err(e) => match fail_of(&e, windows, adb_server(ADB_PORT)) {
                    Fail::NotAllowed if tries < 6 => {
                        tries += 1;
                        say(ALLOW);
                    }
                    f => return Err(f),
                },
            }
        };
        let props = sh(&d, PROPS);
        let sdk: u32 = props.lines().nth(3).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        Ok(Raw {
            battery: sh(&d, "dumpsys battery"),
            // BATTERY_CHANGED carries the cycle count from Android 14 (SDK 34).
            cycles: if sdk >= 34 { sh(&d, "dumpsys activity broadcasts | grep -m1 CYCLE_COUNT") } else { String::new() },
            df: sh(&d, "df /data"),
            diskstats: sh(&d, "dumpsys diskstats"),
            batterystats: sh(&d, "dumpsys batterystats --charged"),
            packages: sh(&d, "pm list packages -U"),
            netstats: sh(&d, "dumpsys netstats detail"),
            dropbox: sh(&d, "dumpsys dropbox"),
            props,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! fixture {
        ($f:literal) => {
            include_str!(concat!("../tests/fixtures/android-oppo-a74/", $f)).to_string()
        };
    }

    fn oppo() -> Raw {
        Raw {
            props: fixture!("props.txt"),
            battery: fixture!("battery.txt"),
            cycles: String::new(),
            df: fixture!("df.txt"),
            diskstats: fixture!("diskstats.txt"),
            batterystats: fixture!("batterystats.txt"),
            packages: fixture!("packages.txt"),
            netstats: fixture!("netstats.txt"),
            dropbox: fixture!("dropbox.txt"),
        }
    }

    /// The owner's Oppo A74 (Android 13): healthy, YouTube on top (watched for hours, not in the background).
    #[test]
    fn oppo_a74_is_read_and_healthy() {
        let r = report(&oppo());
        let p = &r["phone"];
        assert_eq!((r["status"].as_str(), r["platform"].as_str()), (Some("healthy"), Some("android")), "{r:#}");
        assert_eq!(p["device"], json!({"manufacturer": "OPPO", "model": "CPH2219", "android": "13", "sdk": 33, "security_patch": "2026-01-01"}));
        assert_eq!(p["battery"], json!({"level": 61, "status": "charging", "health": "good", "temperature_c": 23.6, "cycle_count": null}));
        assert_eq!((p["storage"]["used_pct"].as_u64(), p["storage"]["total_gb"].as_f64(), p["storage"]["videos_gb"].as_f64()), (Some(24), Some(115.9), Some(0.7)));
        assert_eq!(p["top_battery"][0], json!({"app": "com.google.android.youtube", "pct": 56.0, "background_pct": 0.0}));
        assert_eq!(p["top_data_30d"][0]["app"], "com.google.android.youtube");
        assert_eq!(p["top_data_30d"][0]["mobile_mb"], 0, "WiFi only");
        assert!(p["crashes"].as_array().unwrap().is_empty(), "system_server_wtf is no app crash");
        assert!(r["findings"].as_array().unwrap().iter().all(|f| f["ok"] == true));
    }

    #[test]
    fn rules_report_what_is_wrong() {
        let mut raw = oppo();
        raw.battery = raw.battery.replace("health: 2", "health: 4");
        raw.df = "Filesystem 1K-blocks Used Available Use% Mounted on\n/dev/block/dm-5 1000000 950000 50000 95% /data\n".into();
        raw.batterystats = "    Capacity: 4000, Computed drain: 900, actual drain: 800-900\n    UID u0a284: 300 fg: 20 bg: 200 cached: 40 ( cpu=250 (1h) )\n".into();
        raw.netstats = "UID stats:\n  ident=[{type=0, ratType=COMBINED, metered=true}] uid=10284 set=DEFAULT tag=0x0\n      st=1797000000 rb=700000000 rp=1 tb=10000000 tp=1 op=0\n  ident=[{type=0, ratType=COMBINED}] uid=10148 set=DEFAULT tag=0x0\n      st=1797000000 rb=100000000 rp=1 tb=0 tp=1 op=0\nUID tag stats:\n".into();
        // AOSP's entry list, as `dumpsys dropbox` prints it (Oppo had no crash to capture).
        raw.dropbox = "2026-12-14 09:00:01 data_app_crash (text, 4211 bytes)\n    Process: com.viber.voip/PID: 123/Flags: 0x38c83e44 ...\n".repeat(3)
            + "2026-12-14 10:00:01 data_app_anr (text, 9000 bytes)\n    Process: com.whatsapp/PID: 9/Flags: 0x0 ...\n";
        let r = report(&raw);
        let bad: Vec<(&str, &str)> = r["findings"].as_array().unwrap().iter().filter(|f| f["ok"] == false).map(|f| (f["id"].as_str().unwrap(), f["summary"].as_str().unwrap())).collect();
        assert_eq!(r["status"], "needs_user");
        assert_eq!(bad[0].0, "phone.battery");
        assert!(bad[1].1.contains("95% full"), "{bad:?}");
        assert_eq!(bad[2], ("phone.battery_hog", "Viber used 27% of the battery in the background since the last full charge."));
        assert_eq!(bad[3], ("phone.data_hog", "Viber used 710 MB of mobile data in the last 30 days, 87% of all the phone's mobile data."));
        assert!(bad[4].1.starts_with("Viber crashed or stopped responding 3 times"), "{bad:?}");
        assert_eq!((app_name("com.viber.voip"), app_name("com.example.weatherpro"), app_name("org.mozilla.firefox")), ("Viber".into(), "Weatherpro".into(), "Firefox".into()));
        assert!(!r.to_string().contains("PID"), "nothing of a crash entry but the package");
    }

    #[test]
    fn battery_parsing_is_loose() {
        let b = battery("  level: 80\n  health: 3\n  temperature: 470\n", "   android.os.extra.CYCLE_COUNT=812, android.os.extra.CHARGING_STATUS=1");
        assert_eq!(b, json!({"level": 80, "status": null, "health": "overheat", "temperature_c": 47.0, "cycle_count": 812}));
        assert_eq!(battery("", "")["level"], Value::Null);
        assert_eq!(storage("", "Data-Free: 1000K / 20000K total = 5% free\n")["used_pct"], 95);
        assert_eq!((uid("u0a148"), uid("u10a5"), uid("1000"), uid("u0i346")), (Some(10148), Some(1_010_005), Some(1000), None));
    }

    #[test]
    fn a_phone_that_cannot_be_read_gets_steps() {
        let r = not_read(&Fail::NotFound);
        assert_eq!((r["category"].as_str(), r["status"].as_str(), r["root_cause"].as_str()), (Some("phone"), Some("needs_user"), Some("phone.not_found")));
        assert!(r["steps_for_user"][0].as_str().unwrap().contains("Build number 7 times"));
        assert_eq!(not_read(&Fail::NoDriver)["steps_for_user"].as_array().unwrap().len(), 2);
        // issue #49: the library's error never is the answer's line, only Details' evidence.
        let r = not_read(&Fail::Other("USB Error: Access denied (insufficient permissions)".into()));
        assert_eq!(r["summary"], "Autoheal could not read the phone.");
        assert_eq!(r["findings"][0]["evidence"]["error"], "USB Error: Access denied (insufficient permissions)");
        // Another program holds the phone: closing it is the step, so no unplugging steps.
        let r = not_read(&Fail::Busy);
        assert!(r["summary"].as_str().unwrap().starts_with("Another program on this computer is using the phone"));
        assert!(r["steps_for_user"].as_array().unwrap().is_empty());
    }

    /// The Windows branches, checked on any OS: libusb errors of an interface without WinUSB mean a missing driver.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn usb_errors_mean_what_the_user_must_do() {
        use adb_client::RustADBError as E;
        assert_eq!(usb::fail_of(&E::UsbError(rusb::Error::NotSupported), true, false), Fail::NoDriver);
        assert_eq!(usb::fail_of(&E::UsbError(rusb::Error::Access), true, false), Fail::NoDriver);
        assert!(matches!(usb::fail_of(&E::UsbError(rusb::Error::Access), false, false), Fail::Other(_)));
        assert_eq!(usb::fail_of(&E::DeviceBusy, false, false), Fail::Busy);
        assert_eq!(usb::fail_of(&E::UsbError(rusb::Error::Timeout), true, false), Fail::NotAllowed);
        assert_eq!(usb::fail_of(&E::DeviceNotFound("x".into()), true, false), Fail::NotFound);
        // issue #49: an adb server running (the owner's Mac) makes Access denied mean another program, on any OS.
        assert_eq!(usb::fail_of(&E::UsbError(rusb::Error::Access), false, true), Fail::Busy);
        assert_eq!(usb::fail_of(&E::UsbError(rusb::Error::Access), true, true), Fail::Busy);
        assert_eq!(usb::fail_of(&E::UsbError(rusb::Error::Timeout), false, true), Fail::NotAllowed, "a phone waiting for Allow stays that");
    }

    /// An adb server is seen by its listening port; nothing listening: none.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn an_adb_server_is_seen_by_its_port() {
        let l = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(usb::adb_server(port));
        drop(l);
        assert!(!usb::adb_server(port));
    }

    /// The key is made once and kept: the phone's "Always allow" remembers it.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn adb_key_is_made_once_in_the_data_folder() {
        let d = std::env::temp_dir().join(format!("autoheal-adbkey-{}", std::process::id()));
        let p = usb::key(&d).unwrap();
        let first = std::fs::read_to_string(&p).unwrap();
        assert!(p.starts_with(&d) && first.starts_with("-----BEGIN PRIVATE KEY-----"));
        assert_eq!(std::fs::read_to_string(usb::key(&d).unwrap()).unwrap(), first);
        let _ = std::fs::remove_dir_all(d);
    }
}
