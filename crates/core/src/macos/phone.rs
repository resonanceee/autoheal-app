//! Category "phone": an iPhone plugged into this Mac over USB, read only (idevice 0.1.68 through macOS's usbmuxd and
//! the pair record the Mac already has, so no new trust prompt; no Developer Mode). Lockdown values (model, iOS, the
//! com.apple.disk_usage and com.apple.mobile.battery domains), the IOPMPowerSource registry entry over
//! DiagnosticsRelay (CycleCount; DesignCapacity, NominalChargeCapacity, AppleRawMaxCapacity in BatteryData), and the
//! crash report names (panic-full, ResetCounter) over crashreportcopymobile, never removed. Checked on an iPhone16,1
//! with iOS 27.2.1 (phone_iphone15pro.json, personal data and app names left out). Hardware outcomes end with the user.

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

fn probe(_: &mut Ctx) -> Vec<Finding> {
    let today = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64 / 86_400);
    findings_of(read(), today)
}

/// The phone's values in the shape of phone_iphone15pro.json ({basic, disk, battery, ioreg, crashes}); Err: the id of
/// the finding saying why it can't be read.
fn read() -> Result<Value, &'static str> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| "phone.none")?;
    // A phone that stops answering is locked or showing a prompt.
    rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(30), read_async()).await.unwrap_or(Err("phone.locked")) })
}

async fn read_async() -> Result<Value, &'static str> {
    use idevice::{
        IdeviceError as E, IdeviceService, crashreportcopymobile::CrashReportCopyMobileClient, diagnostics_relay::DiagnosticsRelayClient,
        lockdown::LockdownClient, provider::IdeviceProvider,
        usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection},
    };
    let why = |e: E| match e {
        E::InvalidHostID => "phone.not_trusted",
        _ => "phone.locked",
    };
    let devs = UsbmuxdConnection::default().await.map_err(|_| "phone.none")?.get_devices().await.map_err(|_| "phone.none")?;
    let dev = devs.iter().find(|d| matches!(d.connection_type, Connection::Usb)).ok_or("phone.none")?;
    let p = dev.to_provider(UsbmuxdAddr::default(), "autoheal");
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
    let _ = dr.goodbye().await;
    let mut cr = CrashReportCopyMobileClient::connect(&p).await.map_err(why)?;
    let mut crashes = cr.ls(None).await.map_err(why)?;
    crashes.extend(cr.ls(Some("Retired")).await.unwrap_or_default().into_iter().map(|n| format!("Retired/{n}")));
    Ok(json!({"basic": basic, "disk": disk, "battery": battery, "ioreg": ioreg, "crashes": crashes}))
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

/// What the phone's values mean: the phone itself, then the causes in the order they are reported (a phone that
/// panics needs service before anything else; a worn battery; full storage).
pub fn findings_of(r: Result<Value, &str>, today: i64) -> Vec<Finding> {
    let l = Layer::Local;
    let p = match r {
        Ok(p) => p,
        Err("phone.not_trusted") => return vec![Finding::bad("phone.not_trusted", l, "The iPhone doesn't trust this Mac yet.", json!({}))],
        Err("phone.locked") => return vec![Finding::bad("phone.locked", l, "The iPhone is locked, so it can't be read.", json!({}))],
        Err(_) => return vec![Finding::bad("phone.none", l, "No iPhone is plugged into this Mac.", json!({}))],
    };
    let model = model_name(p["basic"]["ProductType"].as_str().unwrap_or(""));
    let ios = p["basic"]["ProductVersion"].as_str().unwrap_or("?");
    let device = Finding::ok("phone.found", l, &format!("{model} with iOS {ios}."), json!({"model": model, "ios": ios, "build": p["basic"]["BuildVersion"]}));
    vec![device, crashes_of(&p, model, today), battery_of(&p, model), storage_of(&p, model)]
}

fn crashes_of(p: &Value, model: &str, today: i64) -> Finding {
    let names: Vec<&str> = p["crashes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let (panics, resets) = restarts_of(&names, today);
    let v = json!({"model": model, "panics": panics.to_string(), "resets": resets, "days": DAYS});
    let s = format!("Restarts by itself in the last 30 days: {panics}.");
    if panics >= PANICS_FROM { Finding::bad("phone.panics", Layer::Local, &s, v) } else { Finding::ok("phone.restarts", Layer::Local, &s, v) }
}

fn battery_of(p: &Value, model: &str) -> Finding {
    let (io, data) = (&p["ioreg"], &p["ioreg"]["BatteryData"]);
    let num = |k: &str| io[k].as_f64().or_else(|| data[k].as_f64()).filter(|n| *n > 0.0);
    let health = num("DesignCapacity").and_then(|design| Some((100.0 * num("NominalChargeCapacity").or_else(|| num("AppleRawMaxCapacity"))? / design).round()));
    let cycles = io["CycleCount"].as_i64().or_else(|| data["CycleCount"].as_i64());
    let level = p["battery"]["BatteryCurrentCapacity"].as_i64().or_else(|| io["CurrentCapacity"].as_i64());
    let charging = p["battery"]["BatteryIsCharging"].as_bool().or_else(|| io["IsCharging"].as_bool());
    let (h, n) = (health.map_or("?".into(), |h| format!("{h}%")), cycles.map_or("?".into(), |c| c.to_string()));
    let v = json!({"model": model, "health": h, "cycles": n, "level": level.map(|l| format!("{l}%")), "charging": charging});
    match health {
        None => Finding::ok("phone.battery_unknown", Layer::Local, "The iPhone doesn't report its battery health.", v),
        Some(x) if x < WORN_BELOW => Finding::bad("phone.battery_worn", Layer::Local, &format!("The battery is worn: it holds only {h} of its original charge ({n} charge cycles)."), v),
        Some(_) => Finding::ok("phone.battery", Layer::Local, &format!("The battery holds {h} of its original charge ({n} charge cycles)."), v),
    }
}

fn storage_of(p: &Value, model: &str) -> Finding {
    let d = &p["disk"];
    let total = d["TotalDataCapacity"].as_f64().unwrap_or(0.0);
    let free = d["TotalDataAvailable"].as_f64().or_else(|| d["AmountDataAvailable"].as_f64()).unwrap_or(0.0);
    if total <= 0.0 {
        return Finding::ok("phone.storage_unknown", Layer::Local, "The iPhone doesn't report its storage.", json!({"model": model}));
    }
    let used = (100.0 * (total - free) / total).round();
    let v = json!({"model": model, "used": format!("{used}%"), "free_gb": (free / 1e9).round(), "total_gb": (total / 1e9).round()});
    let s = format!("The iPhone's storage is {used}% full.");
    if used >= FULL_FROM { Finding::bad("phone.storage_full", Layer::Local, &s, v) } else { Finding::ok("phone.storage", Layer::Local, &s, v) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner's iPhone 15 Pro (iOS 27.2.1, 987 cycles), redacted: no name, serial, UDID or app names.
    fn phone() -> Value {
        serde_json::from_str(include_str!("phone_iphone15pro.json")).unwrap()
    }
    const TODAY: i64 = 20_802; // 2026-12-15

    fn ids(f: &[Finding]) -> Vec<(&str, bool)> {
        f.iter().map(|f| (f.id.as_str(), f.ok)).collect()
    }

    #[test]
    fn dates() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(days(2026, 12, 15), TODAY);
        assert_eq!(day_of("panic-full-2026-12-15-101010.0002.ips"), Some(TODAY));
        assert_eq!(day_of("Retired/ResetCounter-2026-12-14-090000.ips.synced"), Some(TODAY - 1));
        assert_eq!(day_of("Baseband"), None);
    }

    #[test]
    fn real_phone_is_healthy() {
        let f = findings_of(Ok(phone()), TODAY);
        assert_eq!(ids(&f), [("phone.found", true), ("phone.restarts", true), ("phone.battery", true), ("phone.storage", true)]);
        assert_eq!(f[0].summary, "iPhone 15 Pro with iOS 27.2.1.");
        assert_eq!((&f[2].evidence["health"], &f[2].evidence["cycles"], &f[2].evidence["level"]), (&json!("84%"), &json!("987"), &json!("54%")));
        assert_eq!(f[3].evidence["used"], "26%");
        assert_eq!(f[1].evidence["panics"], "0");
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

        p["disk"]["TotalDataAvailable"] = json!(12_000_000_000u64);
        assert_eq!(findings_of(Ok(p.clone()), TODAY)[3].id, "phone.storage_full");

        // Three panics this month (one with both a full and a base report), one too old, a reset: hardware.
        let c = p["crashes"].as_array_mut().unwrap();
        for n in ["panic-full-2026-12-14-101010.0002.ips", "panic-base-2026-12-14-101010.ips", "panic-full-2026-12-01-080000.ips.synced", "Retired/panic-full-2026-11-20-120000.ips", "panic-full-2026-10-01-120000.ips", "ResetCounter-2026-12-10-070000.ips"] {
            c.push(json!(n));
        }
        let f = findings_of(Ok(p), TODAY);
        assert_eq!((f[1].id.as_str(), &f[1].evidence["panics"], &f[1].evidence["resets"]), ("phone.panics", &json!("3"), &json!(1)));
    }

    #[test]
    fn cannot_read() {
        for id in ["phone.none", "phone.not_trusted", "phone.locked"] {
            assert_eq!(ids(&findings_of(Err(id), TODAY)), [(id, false)]);
        }
        let f = findings_of(Ok(json!({})), TODAY);
        assert_eq!(f[0].summary, "iPhone with iOS ?.");
        assert_eq!(ids(&f)[2..], [("phone.battery_unknown", true), ("phone.storage_unknown", true)]);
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
