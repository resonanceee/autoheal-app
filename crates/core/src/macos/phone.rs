//! Category "phone": an iPhone plugged into this Mac over USB, read only (idevice 0.1.68 through macOS's usbmuxd and
//! the pair record the Mac already has, so no new trust prompt; no Developer Mode). Lockdown values (model, iOS, the
//! com.apple.disk_usage and com.apple.mobile.battery domains), two registry entries over DiagnosticsRelay
//! (IOPMPowerSource: CycleCount, DesignCapacity and NominalChargeCapacity in BatteryData, the charger and the charging
//! state; AppleSmartBatteryPack: the battery's temperature), and the crash report names over crashreportcopymobile
//! (names only: never copied, never removed, never the mover). Apple's public catalog (gdmf.apple.com) says whether
//! iOS is the newest. The reads work on a locked iPhone once it was unlocked after its last restart (#64). Checked on
//! an iPhone16,1 with iOS 27.2.1 (phone_iphone15pro.json, personal data and app names left out). App names stay on
//! this Mac (`evidence.local`, see `crate::without_local`). Hardware outcomes end with the user.

use super::Ctx;
use crate::engine::{Fix, Probe};
use crate::{Finding, Layer};
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/macos/phone.toml");

pub const PROBES: &[Probe<Ctx>] = &[Probe { name: "phone", description: "Reading the iPhone plugged into this Mac", run: probe }];

pub const FIXES: &[Fix<Ctx>] = &[];

/// No background check: a session every few minutes would wake the phone, and nobody asked about it.
pub fn quick(_: &mut Ctx) -> Vec<Finding> {
    vec![]
}

/// Below 80% of its design capacity a battery counts as worn (where iOS starts recommending service).
const WORN_BELOW: f64 = 80.0;
/// Kernel panics in the last DAYS from which the phone counts as faulty hardware.
const PANICS_FROM: usize = 3;
const DAYS: i64 = 30;
/// Storage this full (%) slows the phone down and makes updates fail.
const FULL_FROM: f64 = 90.0;
/// A battery this hot (°C) is a problem (the Android check's limit too, phone_android.rs).
const HOT_FROM: f64 = 45.0;
/// Below this charge (%) a plugged-in iPhone that doesn't charge is a problem; above it iOS may hold the charge on
/// purpose (Optimized Battery Charging, the charging limit of 80 to 100%).
const CHARGES_BELOW: i64 = 80;
/// Apps the crash line names.
const TOP_APPS: usize = 3;

fn probe(_: &mut Ctx) -> Vec<Finding> {
    let today = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64 / 86_400);
    let mut r = read();
    if let Ok(p) = r.as_mut() {
        p["catalog"] = catalog();
    }
    findings_of(r, today)
}

/// Apple's public list of the iOS versions it offers now (what Software Update asks): `PublicAssetSets.iOS`, each with
/// ProductVersion, Build, PostingDate and SupportedDevices. Nothing about the phone is sent. Null offline: no finding.
fn catalog() -> Value {
    let out = super::run("/usr/bin/curl", &["-sf", "-m", "8", "https://gdmf.apple.com/v2/pmv"]).unwrap_or_default();
    serde_json::from_str::<Value>(&out).map(|v| v["PublicAssetSets"]["iOS"].clone()).unwrap_or_default()
}

/// The phone's values in the shape of phone_iphone15pro.json ({basic, disk, battery, ioreg, pack, crashes}); Err: the
/// id of the finding saying why it can't be read.
fn read() -> Result<Value, &'static str> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| "phone.none")?;
    // A phone that stops answering: a cable that came loose, a flat battery (#64).
    rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(30), read_async()).await.unwrap_or(Err("phone.no_answer")) })
}

/// Why a phone that is there can't be read, from idevice's error as debug text (lockdown's own error names; without
/// idevice's "pair" feature some come only inside UnknownErrorType): not trusted yet (the Trust prompt open or
/// declined, a pair record the phone doesn't know), not unlocked since its restart (its keys are still locked), else
/// no answer (a dropped connection).
pub fn cause_of(err: &str) -> &'static str {
    const NOT_TRUSTED: &[&str] = &["InvalidHostID", "PairingDialogResponsePending", "UserDeniedPairing", "NotPaired"];
    const NOT_UNLOCKED: &[&str] = &["PasswordProtected", "DeviceLocked", "EscrowLocked"];
    if NOT_TRUSTED.iter().any(|k| err.contains(k)) {
        "phone.not_trusted"
    } else if NOT_UNLOCKED.iter().any(|k| err.contains(k)) {
        "phone.not_unlocked"
    } else {
        "phone.no_answer"
    }
}

async fn read_async() -> Result<Value, &'static str> {
    use idevice::{
        IdeviceError as E, IdeviceService, crashreportcopymobile::CrashReportCopyMobileClient, diagnostics_relay::DiagnosticsRelayClient,
        lockdown::LockdownClient, provider::IdeviceProvider,
        usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection},
    };
    let why = |e: E| cause_of(&format!("{e:?}"));
    let devs = UsbmuxdConnection::default().await.map_err(|_| "phone.none")?.get_devices().await.map_err(|_| "phone.none")?;
    let dev = devs.iter().find(|d| matches!(d.connection_type, Connection::Usb)).ok_or("phone.none")?;
    let p = dev.to_provider(UsbmuxdAddr::default(), "autoheal");
    // No pair record on this Mac: the iPhone never trusted it.
    let pair = p.get_pairing_file().await.map_err(|_| "phone.not_trusted")?;
    let mut ld = LockdownClient::connect(&p).await.map_err(why)?;
    ld.start_session(&pair).await.map_err(why)?;
    let mut basic = json!({});
    for k in ["ProductType", "ProductVersion", "BuildVersion", "DeviceClass"] {
        if let Ok(v) = ld.get_value(Some(k), None).await {
            basic[k] = js(&v);
        }
    }
    let disk = ld.get_value(None, Some("com.apple.disk_usage")).await.map(|v| js(&v)).unwrap_or_default();
    let battery = ld.get_value(None, Some("com.apple.mobile.battery")).await.map(|v| js(&v)).unwrap_or_default();
    let mut dr = DiagnosticsRelayClient::connect(&p).await.map_err(why)?;
    let mut ioreg = Value::Null;
    for class in ["IOPMPowerSource", "AppleSmartBattery"] {
        if let Ok(Some(d)) = dr.ioregistry(None, None, Some(class)).await {
            ioreg = js(&d);
            break;
        }
    }
    // The battery's temperature is only here, not in IOPMPowerSource (#64).
    let mut pack = dr.ioregistry(None, None, Some("AppleSmartBatteryPack")).await.ok().flatten().map_or(Value::Null, |d| js(&d));
    let _ = dr.goodbye().await;
    // Serial numbers never leave the phone's read.
    for o in [&mut ioreg, &mut pack].into_iter().filter_map(Value::as_object_mut) {
        o.remove("Serial");
        if let Some(d) = o.get_mut("BatteryData").and_then(Value::as_object_mut) {
            d.remove("Serial");
        }
    }
    let mut cr = CrashReportCopyMobileClient::connect(&p).await.map_err(why)?;
    let mut crashes = cr.ls(None).await.map_err(why)?;
    crashes.extend(cr.ls(Some("Retired")).await.unwrap_or_default().into_iter().map(|n| format!("Retired/{n}")));
    Ok(json!({"basic": basic, "disk": disk, "battery": battery, "ioreg": ioreg, "pack": pack, "crashes": crashes}))
}

/// plist values (registry dictionaries, lockdown domains) as JSON; Null when one can't be.
fn js(v: &impl serde::Serialize) -> Value {
    serde_json::to_value(v).unwrap_or_default()
}

/// The marketing name of an iPhone's ProductType, "iPhone" when it isn't in the list.
// shortcut: iPhone 11 to 16 only; add newer ProductTypes as they ship.
pub fn model_name(product_type: &str) -> &'static str {
    match product_type {
        "iPhone12,1" => "iPhone 11",
        "iPhone12,3" => "iPhone 11 Pro",
        "iPhone12,5" => "iPhone 11 Pro Max",
        "iPhone12,8" => "iPhone SE (2nd generation)",
        "iPhone13,1" => "iPhone 12 mini",
        "iPhone13,2" => "iPhone 12",
        "iPhone13,3" => "iPhone 12 Pro",
        "iPhone13,4" => "iPhone 12 Pro Max",
        "iPhone14,4" => "iPhone 13 mini",
        "iPhone14,5" => "iPhone 13",
        "iPhone14,2" => "iPhone 13 Pro",
        "iPhone14,3" => "iPhone 13 Pro Max",
        "iPhone14,6" => "iPhone SE (3rd generation)",
        "iPhone14,7" => "iPhone 14",
        "iPhone14,8" => "iPhone 14 Plus",
        "iPhone15,2" => "iPhone 14 Pro",
        "iPhone15,3" => "iPhone 14 Pro Max",
        "iPhone15,4" => "iPhone 15",
        "iPhone15,5" => "iPhone 15 Plus",
        "iPhone16,1" => "iPhone 15 Pro",
        "iPhone16,2" => "iPhone 15 Pro Max",
        "iPhone17,3" => "iPhone 16",
        "iPhone17,4" => "iPhone 16 Plus",
        "iPhone17,1" => "iPhone 16 Pro",
        "iPhone17,2" => "iPhone 16 Pro Max",
        "iPhone17,5" => "iPhone 16e",
        _ => "iPhone",
    }
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's days_from_civil).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The day of a crash report name like "panic-full-2026-12-01-101010.0002.ips".
fn day_of(name: &str) -> Option<i64> {
    let p: Vec<&str> = name.split(['-', '.']).collect();
    p.windows(3).find_map(|w| {
        if w[0].len() != 4 || w[1].len() != 2 || w[2].len() != 2 {
            return None;
        }
        Some(days(w[0].parse().ok()?, w[1].parse().ok()?, w[2].parse().ok()?))
    })
}

/// Kernel panics and resets in the last DAYS: distinct timestamps of panic-full/panic-base and ResetCounter reports
/// (a panic can leave both a full and a base report).
pub fn restarts_of(names: &[&str], today: i64) -> (usize, usize) {
    let recent = |prefix: &str| {
        let mut stamps: Vec<&str> = names
            .iter()
            .map(|n| n.rsplit('/').next().unwrap_or(n))
            .filter(|n| n.starts_with(prefix) && day_of(n).is_some_and(|d| today - d < DAYS))
            .map(|n| n.trim_start_matches(|c: char| !c.is_ascii_digit()).split('.').next().unwrap_or(n))
            .collect();
        stamps.sort_unstable();
        stamps.dedup();
        stamps.len()
    };
    (recent("panic-"), recent("ResetCounter"))
}

/// Report kinds that aren't an app crash: a report's name starts with its process, or with its kind.
// shortcut: the kinds seen on iOS 27 (#64) and common older ones; add one when a real phone shows a new kind.
const NOT_APPS: &[&str] = &["JetsamEvent", "SiriSearchFeedback", "stacks", "WiFiLQMMetrics", "ResetCounter", "ForceResetTailspins", "Baseband", "LowBatteryLog", "SFA", "xp_amp_app_usage_dnu"];
const NOT_APP_PREFIXES: &[&str] = &["panic", "ExcUserFault", "Analytics", "log-", "ProxiedDevice"];

/// A crash report name's process, time stamp and day: "Retired/SomeApp-iOS-2026-12-09-103614.ips.synced" ->
/// ("SomeApp-iOS", "2026-12-09-103614", day). None for folders and names with no date after a dash.
fn report_of(name: &str) -> Option<(&str, &str, i64)> {
    let n = name.rsplit('/').next()?;
    n.match_indices('-').find_map(|(i, _)| {
        let rest = &n[i + 1..];
        let b = rest.as_bytes();
        let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
        if !(b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && digits(0..4) && digits(5..7) && digits(8..10)) {
            return None;
        }
        Some((&n[..i], rest.split('.').next()?, days(rest[..4].parse().ok()?, rest[5..7].parse().ok()?, rest[8..10].parse().ok()?)))
    })
}

/// App crashes and memory kills in the last DAYS, from the report names only: crashes per process (most first, then
/// by name) and how many times iOS closed apps to free memory (JetsamEvent; its name doesn't say which app). Resource
/// reports ("x.cpu_resource") and system reports aren't crashes; a report saved twice (".000", ".0002") counts once.
pub fn app_crashes(names: &[&str], today: i64) -> (Vec<(String, usize)>, usize) {
    let mut seen = std::collections::BTreeSet::new();
    let mut per = std::collections::BTreeMap::<&str, usize>::new();
    let mut kills = 0;
    for (process, stamp, day) in names.iter().filter_map(|n| report_of(n)) {
        if today - day >= DAYS || !seen.insert((process, stamp)) {
            continue;
        }
        if process == "JetsamEvent" {
            kills += 1;
        } else if !process.contains('.') && !NOT_APPS.contains(&process) && !NOT_APP_PREFIXES.iter().any(|p| process.starts_with(p)) {
            *per.entry(process).or_default() += 1;
        }
    }
    let mut apps: Vec<(String, usize)> = per.into_iter().map(|(p, n)| (p.to_string(), n)).collect();
    apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    (apps, kills)
}

/// "27.2.1" -> [27, 2, 1], compared part by part ([27, 2] < [27, 2, 1] < [27, 3]).
fn version(s: &str) -> Vec<u32> {
    s.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// The newest iOS Apple's catalog offers for `product_type`. The catalog comes from the network: only plain dotted
/// numbers count.
pub fn latest_ios(catalog: &Value, product_type: &str) -> Option<String> {
    let plain = |v: &&str| v.len() <= 16 && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()));
    let fits = |e: &&Value| e["SupportedDevices"].as_array().is_some_and(|d| d.iter().any(|d| d == product_type));
    catalog.as_array()?.iter().filter(fits).filter_map(|e| e["ProductVersion"].as_str()).filter(plain).max_by_key(|v| version(v)).map(String::from)
}

/// What the phone's values mean: the phone itself, then the causes in the order they are reported (a phone that
/// panics needs service before anything else; a worn battery; a hot battery; one that doesn't charge; full storage;
/// an old iOS), then information only (the apps that crash).
pub fn findings_of(r: Result<Value, &str>, today: i64) -> Vec<Finding> {
    let l = Layer::Local;
    let p = match r {
        Ok(p) => p,
        Err("phone.not_trusted") => return vec![Finding::bad("phone.not_trusted", l, "The iPhone doesn't trust this Mac yet.", json!({}))],
        Err("phone.not_unlocked") => return vec![Finding::bad("phone.not_unlocked", l, "The iPhone needs to be unlocked once after its restart.", json!({}))],
        Err("phone.no_answer") => return vec![Finding::bad("phone.no_answer", l, "The iPhone doesn't answer this Mac.", json!({}))],
        Err(_) => return vec![Finding::bad("phone.none", l, "No iPhone is plugged into this Mac.", json!({}))],
    };
    let model = model_name(p["basic"]["ProductType"].as_str().unwrap_or(""));
    let ios = p["basic"]["ProductVersion"].as_str().unwrap_or("?");
    let device = Finding::ok("phone.found", l, &format!("{model} with iOS {ios}."), json!({"model": model, "ios": ios, "build": p["basic"]["BuildVersion"]}));
    let mut f = vec![device, crashes_of(&p, model, today), battery_of(&p, model)];
    f.extend(heat_of(&p, model));
    f.extend(charging_of(&p, model));
    f.push(storage_of(&p, model));
    f.extend(ios_of(&p, model));
    f.push(apps_of(&p, today));
    f
}

fn crashes_of(p: &Value, model: &str, today: i64) -> Finding {
    let names: Vec<&str> = p["crashes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let (panics, resets) = restarts_of(&names, today);
    let v = json!({"model": model, "panics": panics.to_string(), "resets": resets, "days": DAYS});
    let s = format!("Restarts by itself in the last 30 days: {panics}.");
    if panics >= PANICS_FROM { Finding::bad("phone.panics", Layer::Local, &s, v) } else { Finding::ok("phone.restarts", Layer::Local, &s, v) }
}

fn level_of(p: &Value) -> Option<i64> {
    p["battery"]["BatteryCurrentCapacity"].as_i64().or_else(|| p["ioreg"]["CurrentCapacity"].as_i64())
}

fn battery_of(p: &Value, model: &str) -> Finding {
    let (io, data) = (&p["ioreg"], &p["ioreg"]["BatteryData"]);
    let num = |k: &str| io[k].as_f64().or_else(|| data[k].as_f64()).filter(|n| *n > 0.0);
    let health = num("DesignCapacity").and_then(|design| Some((100.0 * num("NominalChargeCapacity").or_else(|| num("AppleRawMaxCapacity"))? / design).round()));
    let cycles = io["CycleCount"].as_i64().or_else(|| data["CycleCount"].as_i64());
    let level = level_of(p);
    let charging = p["battery"]["BatteryIsCharging"].as_bool().or_else(|| io["IsCharging"].as_bool());
    let (h, n) = (health.map_or("?".into(), |h| format!("{h}%")), cycles.map_or("?".into(), |c| c.to_string()));
    let v = json!({"model": model, "health": h, "cycles": n, "level": level.map(|l| format!("{l}%")), "charging": charging});
    match health {
        None => Finding::ok("phone.battery_unknown", Layer::Local, "The iPhone doesn't report its battery health.", v),
        Some(x) if x < WORN_BELOW => Finding::bad("phone.battery_worn", Layer::Local, &format!("The battery is worn: it holds only {h} of its original charge ({n} charge cycles)."), v),
        Some(_) => Finding::ok("phone.battery", Layer::Local, &format!("The battery holds {h} of its original charge ({n} charge cycles)."), v),
    }
}

/// The battery's temperature now (AppleSmartBatteryPack, in hundredths of a degree Celsius: 2950 is 29.5 °C).
fn heat_of(p: &Value, model: &str) -> Option<Finding> {
    let c = p["pack"]["BatteryData"]["Temperature"].as_f64().or_else(|| p["ioreg"]["Temperature"].as_f64()).filter(|t| *t != 0.0)? / 100.0;
    let temp = format!("{c:.0} °C");
    let v = json!({"model": model, "temp": temp});
    Some(if c >= HOT_FROM {
        Finding::bad("phone.battery_hot", Layer::Local, &format!("The battery is too hot: {temp}."), v)
    } else {
        Finding::ok("phone.temperature", Layer::Local, &format!("The battery is at {temp}."), v)
    })
}

/// The charger (IOPMPowerSource: AdapterDetails, ChargerData) and whether the iPhone charges. A problem only when it
/// is plugged in, not full and below CHARGES_BELOW, yet doesn't charge.
fn charging_of(p: &Value, model: &str) -> Option<Finding> {
    let (io, b, cd) = (&p["ioreg"], &p["battery"], &p["ioreg"]["ChargerData"]);
    let plugged = io["ExternalConnected"].as_bool().or_else(|| b["ExternalConnected"].as_bool())?;
    let charging = io["IsCharging"].as_bool().or_else(|| b["BatteryIsCharging"].as_bool()).unwrap_or(false);
    let full = io["FullyCharged"].as_bool().or_else(|| b["FullyCharged"].as_bool()).unwrap_or(false);
    let level = level_of(p);
    let watts = io["AdapterDetails"]["Watts"].as_i64().filter(|w| *w > 0);
    let warm = cd["TimeChargingThermallyLimited"].as_i64().is_some_and(|t| t > 0);
    let pct = level.map_or("?".into(), |l| format!("{l}%"));
    let v = json!({"model": model, "level": pct, "charging": charging, "watts": watts, "wireless": io["AdapterDetails"]["IsWireless"],
        "not_charging_reason": cd["NotChargingReason"], "slow_charging_reason": cd["SlowChargingReason"], "thermally_limited": cd["TimeChargingThermallyLimited"]});
    let s = match () {
        _ if !plugged => "The iPhone is not on a charger.".to_string(),
        _ if full => "The iPhone is fully charged.".into(),
        _ if charging && warm => "The iPhone charges slowly because the battery is warm.".into(),
        _ if charging => watts.map_or("The iPhone is charging.".into(), |watts| format!("The iPhone is charging at up to {watts} W.")),
        _ if level.is_some_and(|l| l < CHARGES_BELOW) => return Some(Finding::bad("phone.not_charging", Layer::Local, &format!("The iPhone is plugged in but doesn't charge, at {pct}."), v)),
        _ => format!("The iPhone is plugged in and holds its charge at {pct}."),
    };
    Some(Finding::ok("phone.charging", Layer::Local, &s, v))
}

fn storage_of(p: &Value, model: &str) -> Finding {
    let d = &p["disk"];
    let total = d["TotalDataCapacity"].as_f64().unwrap_or(0.0);
    // AmountDataAvailable is what is free; TotalDataAvailable counts more than that (#64: 183.5 GB "free" of 243.6 GB on
    // a phone whose photos and apps alone took 125 GB; AmountDataAvailable said 41.9 GB, as Settings does).
    let free = d["AmountDataAvailable"].as_f64().or_else(|| d["TotalDataAvailable"].as_f64()).unwrap_or(0.0);
    if total <= 0.0 {
        return Finding::ok("phone.storage_unknown", Layer::Local, "The iPhone doesn't report its storage.", json!({"model": model}));
    }
    let used = (100.0 * (total - free) / total).round();
    let v = json!({"model": model, "used": format!("{used}%"), "free_gb": (free / 1e9).round(), "total_gb": (total / 1e9).round()});
    let s = format!("The iPhone's storage is {used}% full.");
    if used >= FULL_FROM { Finding::bad("phone.storage_full", Layer::Local, &s, v) } else { Finding::ok("phone.storage", Layer::Local, &s, v) }
}

/// "Is my iPhone up to date?" against Apple's catalog; None when it wasn't reachable or doesn't list this iPhone.
fn ios_of(p: &Value, model: &str) -> Option<Finding> {
    let ios = p["basic"]["ProductVersion"].as_str()?;
    let latest = latest_ios(&p["catalog"], p["basic"]["ProductType"].as_str()?)?;
    let v = json!({"model": model, "ios": ios, "latest": latest});
    Some(if version(ios) < version(&latest) {
        Finding::bad("phone.ios_old", Layer::Local, &format!("The iPhone has iOS {ios}; iOS {latest} is available."), v)
    } else {
        Finding::ok("phone.ios", Layer::Local, "The iPhone has the newest iOS.", v)
    })
}

/// Information only: the apps that crashed most and how often iOS closed apps for memory. The app names show on this
/// Mac only (`local`); telemetry, problem reports and the AI get `shared` in place of the summary.
fn apps_of(p: &Value, today: i64) -> Finding {
    let names: Vec<&str> = p["crashes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let (apps, kills) = app_crashes(&names, today);
    let total: usize = apps.iter().map(|a| a.1).sum();
    let top = apps.iter().take(TOP_APPS).map(|(a, n)| format!("{a} ({n})")).collect::<Vec<_>>().join(", ");
    let memory = (kills > 0).then(|| format!("Apps closed to free memory in the last 30 days: {kills}."));
    let with_memory = |s: String| [Some(s), memory.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let mut v = json!({"crashes": total, "apps": apps.len(), "memory_kills": kills, "days": DAYS});
    let s = if total == 0 {
        with_memory("No app crashed in the last 30 days.".into())
    } else {
        v["local"] = json!({"apps": apps.iter().take(TOP_APPS).map(|(a, n)| json!({"app": a, "crashes": n})).collect::<Vec<_>>()});
        v["shared"] = json!(with_memory(format!("App crashes in the last 30 days: {total}.")));
        with_memory(format!("Crashes in the last 30 days: {top}."))
    };
    Finding::ok("phone.app_crashes", Layer::Local, &s, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner's iPhone 15 Pro (iOS 27.2.1, 987 cycles), redacted: no name, serial, UDID or app names (other apps'
    /// reports are "SomeApp"). The charger and the battery temperature are the #64 probe's; `catalog` is Apple's
    /// catalog of 17 Dec 2026, cut to this iPhone's entries and one other device's.
    fn phone() -> Value {
        serde_json::from_str(include_str!("phone_iphone15pro.json")).unwrap()
    }
    const TODAY: i64 = 20_802; // 2026-12-15

    fn ids(f: &[Finding]) -> Vec<(&str, bool)> {
        f.iter().map(|f| (f.id.as_str(), f.ok)).collect()
    }

    fn find<'f>(f: &'f [Finding], prefix: &str) -> &'f Finding {
        f.iter().find(|f| f.id.starts_with(prefix)).unwrap_or_else(|| panic!("no {prefix}: {:?}", ids(f)))
    }

    #[test]
    fn dates() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(days(2026, 12, 15), TODAY);
        assert_eq!(day_of("panic-full-2026-12-15-101010.0002.ips"), Some(TODAY));
        assert_eq!(day_of("Retired/ResetCounter-2026-12-14-090000.ips.synced"), Some(TODAY - 1));
        assert_eq!(day_of("Baseband"), None);
        assert_eq!(report_of("Retired/SomeApp-iOS-2026-12-09-103614.ips.synced"), Some(("SomeApp-iOS", "2026-12-09-103614", TODAY - 6)));
        assert_eq!(report_of("panic-full-2026-12-15-101010.0002.ips").map(|r| r.0), Some("panic-full"));
        assert_eq!(report_of("XCTestTesting.2026-12-15-11:54:31.spindump.txt"), None);
        assert_eq!(report_of("DiagnosticLogs"), None);
    }

    /// 0.9.2: the right storage (#64: 0.9.1 said 26%), the battery's temperature, the charger, iOS against Apple's
    /// catalog, the apps that crash.
    #[test]
    fn real_phone() {
        let f = findings_of(Ok(phone()), TODAY);
        assert_eq!(
            ids(&f),
            [
                ("phone.found", true),
                ("phone.restarts", true),
                ("phone.battery", true),
                ("phone.temperature", true),
                ("phone.charging", true),
                ("phone.storage", true),
                ("phone.ios_old", false),
                ("phone.app_crashes", true)
            ]
        );
        assert_eq!(f[0].summary, "iPhone 15 Pro with iOS 27.2.1.");
        assert_eq!((&f[2].evidence["health"], &f[2].evidence["cycles"], &f[2].evidence["level"]), (&json!("84%"), &json!("987"), &json!("54%")));
        assert_eq!(f[1].evidence["panics"], "0");
        assert_eq!(find(&f, "phone.temperature").summary, "The battery is at 30 °C.");
        assert_eq!(find(&f, "phone.charging").summary, "The iPhone is charging at up to 15 W.");
        assert_eq!((find(&f, "phone.storage").summary.as_str(), &find(&f, "phone.storage").evidence["free_gb"]), ("The iPhone's storage is 83% full.", &json!(41.0)));
        let ios = find(&f, "phone.ios");
        assert_eq!((ios.summary.as_str(), &ios.evidence["latest"]), ("The iPhone has iOS 27.2.1; iOS 27.3 is available.", &json!("27.3")));
        // Safari 12, the redacted apps 6 and 3; the resource reports, Siri feedback and SpringBoard's user faults
        // aren't app crashes. 14 memory kills, all in the last 30 days.
        let a = find(&f, "phone.app_crashes");
        assert_eq!(a.summary, "Crashes in the last 30 days: MobileSafari (12), SomeApp (6), SomeApp-iOS (3). Apps closed to free memory in the last 30 days: 14.");
        assert_eq!((&a.evidence["crashes"], &a.evidence["apps"], &a.evidence["local"]["apps"][0]["app"]), (&json!(21), &json!(3), &json!("MobileSafari")));
        assert_eq!(a.evidence["shared"], "App crashes in the last 30 days: 21. Apps closed to free memory in the last 30 days: 14.");
        // Sentence by sentence into the user's language, the names as they are.
        assert_eq!(
            crate::i18n::tr(&a.summary, "it"),
            "Chiusure impreviste negli ultimi 30 giorni: MobileSafari (12), SomeApp (6), SomeApp-iOS (3). App chiuse per liberare memoria negli ultimi 30 giorni: 14."
        );
        assert_eq!(crate::i18n::tr(&find(&f, "phone.charging").summary, "de"), "Das iPhone lädt mit bis zu 15 W.");
    }

    /// The app names never leave this Mac: what goes out has the shared line and no names.
    #[test]
    fn app_names_stay_local() {
        let mut v = serde_json::to_value(findings_of(Ok(phone()), TODAY)).unwrap();
        assert!(v.to_string().contains("MobileSafari"));
        crate::without_local(&mut v);
        let a = v.as_array().unwrap().iter().find(|f| f["id"] == "phone.app_crashes").unwrap();
        assert_eq!(a["summary"], "App crashes in the last 30 days: 21. Apps closed to free memory in the last 30 days: 14.");
        assert!(!v.to_string().contains("MobileSafari") && !v.to_string().contains("SomeApp"), "{v}");
        // Nothing crashed: nothing local to take out.
        let f = apps_of(&json!({"crashes": ["JetsamEvent-2026-12-13-171324.ips"]}), TODAY);
        assert_eq!((f.summary.as_str(), f.evidence.get("local")), ("No app crashed in the last 30 days. Apps closed to free memory in the last 30 days: 1.", None));
        assert_eq!(apps_of(&json!({}), TODAY).summary, "No app crashed in the last 30 days.");
    }

    #[test]
    fn crash_names() {
        let names = [
            "Retired/X-2026-12-07-094031.ips",
            "X-2026-12-07-094031.000.ips.synced", // the same crash saved twice
            "X-2026-11-01-080000.ips",            // too old
            "Y-2026-12-14-080000.ips",
            "x.cpu_resource-2026-12-07-094031.ips",
            "ExcUserFault_SpringBoard-2026-12-07-094031.ips",
            "JetsamEvent-2026-12-13-171324.ips",
            "JetsamEvent-2026-10-01-000000.ips",
            "Retired",
        ];
        assert_eq!(app_crashes(&names, TODAY), (vec![("X".to_string(), 1), ("Y".to_string(), 1)], 1));
    }

    #[test]
    fn causes() {
        let mut p = phone();
        p["ioreg"]["BatteryData"]["NominalChargeCapacity"] = json!(2400);
        let f = findings_of(Ok(p.clone()), TODAY);
        assert_eq!((f[2].id.as_str(), &f[2].evidence["health"]), ("phone.battery_worn", &json!("74%")));
        // AppleRawMaxCapacity when there is no NominalChargeCapacity; nothing to compare: unknown, not worn.
        p["ioreg"]["BatteryData"].as_object_mut().unwrap().remove("NominalChargeCapacity");
        assert_eq!(findings_of(Ok(p.clone()), TODAY)[2].evidence["health"], "85%");
        p["ioreg"]["BatteryData"]["DesignCapacity"] = json!(0);
        assert_eq!(findings_of(Ok(p.clone()), TODAY)[2].id, "phone.battery_unknown");

        p["disk"]["AmountDataAvailable"] = json!(12_000_000_000u64);
        assert_eq!(find(&findings_of(Ok(p.clone()), TODAY), "phone.storage").id, "phone.storage_full");
        // Only TotalDataAvailable (an older iOS): that one.
        p["disk"].as_object_mut().unwrap().remove("AmountDataAvailable");
        assert_eq!(find(&findings_of(Ok(p.clone()), TODAY), "phone.storage").evidence["used"], "26%");

        // Three panics this month (one with both a full and a base report), one too old, a reset: hardware.
        let c = p["crashes"].as_array_mut().unwrap();
        for n in ["panic-full-2026-12-14-101010.0002.ips", "panic-base-2026-12-14-101010.ips", "panic-full-2026-12-01-080000.ips.synced", "Retired/panic-full-2026-11-20-120000.ips", "panic-full-2026-10-01-120000.ips", "ResetCounter-2026-12-10-070000.ips"] {
            c.push(json!(n));
        }
        let f = findings_of(Ok(p), TODAY);
        assert_eq!((f[1].id.as_str(), &f[1].evidence["panics"], &f[1].evidence["resets"]), ("phone.panics", &json!("3"), &json!(1)));
        assert!(!find(&f, "phone.app_crashes").summary.contains("panic"), "panics aren't app crashes");
    }

    #[test]
    fn heat_and_charger() {
        let p = phone();
        let with = |f: &dyn Fn(&mut Value)| {
            let mut p = p.clone();
            f(&mut p);
            findings_of(Ok(p), TODAY)
        };
        let hot = with(&|p| p["pack"]["BatteryData"]["Temperature"] = json!(4630));
        assert_eq!((find(&hot, "phone.battery_hot").ok, find(&hot, "phone.battery_hot").evidence["temp"].as_str()), (false, Some("46 °C")));
        assert_eq!(ids(&with(&|p| p["pack"] = Value::Null)).iter().filter(|i| i.0.contains("temp") || i.0.contains("hot")).count(), 0, "no temperature: no line");

        let line = |f: &dyn Fn(&mut Value)| {
            let c = with(f).into_iter().find(|x| x.id == "phone.charging" || x.id == "phone.not_charging").unwrap();
            (c.id, c.ok, c.summary)
        };
        let s = |id: &str, ok: bool, s: &str| (id.to_string(), ok, s.to_string());
        // Plugged in at 54%, not charging: a problem; at 85% iOS may hold it on purpose; full; slowed by heat; unplugged.
        assert_eq!(line(&|p| p["ioreg"]["IsCharging"] = json!(false)), s("phone.not_charging", false, "The iPhone is plugged in but doesn't charge, at 54%."));
        assert_eq!(
            line(&|p| {
                p["ioreg"]["IsCharging"] = json!(false);
                p["battery"]["BatteryCurrentCapacity"] = json!(85);
            }),
            s("phone.charging", true, "The iPhone is plugged in and holds its charge at 85%.")
        );
        assert_eq!(line(&|p| p["ioreg"]["FullyCharged"] = json!(true)), s("phone.charging", true, "The iPhone is fully charged."));
        assert_eq!(line(&|p| p["ioreg"]["ChargerData"]["TimeChargingThermallyLimited"] = json!(120)), s("phone.charging", true, "The iPhone charges slowly because the battery is warm."));
        assert_eq!(line(&|p| p["ioreg"]["ExternalConnected"] = json!(false)), s("phone.charging", true, "The iPhone is not on a charger."));
        assert_eq!(
            line(&|p| {
                p["ioreg"].as_object_mut().unwrap().remove("AdapterDetails");
            }),
            s("phone.charging", true, "The iPhone is charging.")
        );
    }

    #[test]
    fn ios_against_apples_catalog() {
        let p = phone();
        assert_eq!(latest_ios(&p["catalog"], "iPhone16,1").as_deref(), Some("27.3"));
        assert_eq!(latest_ios(&p["catalog"], "iPhone99,9"), None);
        assert_eq!(latest_ios(&json!([{"ProductVersion": "28.0<script>", "SupportedDevices": ["iPhone16,1"]}]), "iPhone16,1"), None, "only plain versions");
        assert!(version("27.2") < version("27.2.1") && version("27.2.1") < version("27.3") && version("9.9") < version("27.0"));
        let mut q = p.clone();
        q["basic"]["ProductVersion"] = json!("27.3");
        assert_eq!(find(&findings_of(Ok(q.clone()), TODAY), "phone.ios").id, "phone.ios");
        // Apple not reachable (no catalog): no line, never an error.
        q["catalog"] = Value::Null;
        assert!(!ids(&findings_of(Ok(q), TODAY)).iter().any(|i| i.0.starts_with("phone.ios")));
    }

    #[test]
    fn cannot_read() {
        for id in ["phone.none", "phone.not_trusted", "phone.not_unlocked", "phone.no_answer"] {
            assert_eq!(ids(&findings_of(Err(id), TODAY)), [(id, false)]);
        }
        let f = findings_of(Ok(json!({})), TODAY);
        assert_eq!(f[0].summary, "iPhone with iOS ?.");
        assert_eq!(ids(&f)[2..], [("phone.battery_unknown", true), ("phone.storage_unknown", true), ("phone.app_crashes", true)]);
        // idevice's errors (debug text) to the reason.
        assert_eq!(cause_of("InvalidHostID"), "phone.not_trusted");
        assert_eq!(cause_of("UnknownErrorType(\"PairingDialogResponsePending\")"), "phone.not_trusted");
        assert_eq!(cause_of("UnknownErrorType(\"PasswordProtected\")"), "phone.not_unlocked");
        assert_eq!(cause_of("DeviceLocked"), "phone.not_unlocked");
        assert_eq!(cause_of("Socket(Os { code: 54, kind: ConnectionReset })"), "phone.no_answer");
        assert_eq!(cause_of("NoEstablishedConnection"), "phone.no_answer");
    }

    /// With an iPhone plugged in and trusted: `cargo test -p autoheal-core --lib reads_a_plugged_in_iphone -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reads_a_plugged_in_iphone() {
        let f = probe(&mut Ctx::new(None, Default::default()));
        println!("{}", serde_json::to_string_pretty(&f).unwrap());
        assert_eq!(f[0].id, "phone.found");
    }
}
