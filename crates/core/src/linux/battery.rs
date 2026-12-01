//! Category "battery" on Linux: the kernel's power-supply class (/sys/class/power_supply/<name>/: type, scope, present,
//! status, capacity, energy_* in µWh or charge_* in µAh with voltage_min_design in µV, online,
//! charge_control_end_threshold; Documentation/ABI/testing/sysfs-class-power). UPower reads the same files and only
//! prints them as text (`upower -d`), so they are read directly. DMI's chassis type tells a desktop from a laptop whose
//! battery is missing. Battery saver: power-profiles-daemon's profile (`powerprofilesctl get`). The plausibility and
//! wear judgements are Windows' (`winlogic`), so a battery the computer can't read, worn out or not charging ends with
//! the user the same way: Autoheal can't fix hardware. Charge limits (charge_control_end_threshold) are reported only.

use super::{Ctx, slow};
use crate::engine::{Fix, Probe};
use crate::winlogic::{self, BatteryInfo};
use crate::{Finding, Layer};
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/linux/battery.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "battery_device", description: "Checking the battery is found", run: device },
    Probe { name: "battery_health", description: "Reading the battery's health", run: health },
    Probe { name: "battery_charging", description: "Checking the battery charges", run: charging },
    Probe { name: "battery_saver", description: "Checking the battery saver setting", run: saver },
];

pub const FIXES: &[Fix<Ctx>] = &[Fix { name: "balanced_power", description: "Set the power mode back to Balanced", run: slow::balanced_power }];

/// Quick check: like Windows, no health reading in the background (a worn battery is hardware, not a passing fault).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    let f = device(c);
    if f.iter().any(|x| !x.ok) {
        return f;
    }
    [f, charging(c), saver(c)].concat()
}

const DIR: &str = "/sys/class/power_supply";
/// SMBIOS chassis types of portable computers: portable, laptop, notebook, sub-notebook, tablet, convertible, detachable.
const PORTABLE: &[u32] = &[8, 9, 10, 14, 30, 31, 32];
/// Below this charge, plugged in and not charging is a fault; above it it may be a charge limit (same as Windows).
const NOT_CHARGING_BELOW: u64 = winlogic::NOT_CHARGING_BELOW as u64;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Supply {
    pub name: String,
    pub kind: String,
    pub scope: String,
    pub present: bool,
    pub online: bool,
    pub status: String,
    pub capacity: Option<u64>,
    /// Design and full-charge capacity in mWh (from energy_*, or charge_* × voltage_min_design).
    pub design: Option<u64>,
    pub full: Option<u64>,
    pub technology: String,
    pub end_threshold: Option<u64>,
}

impl Supply {
    /// A battery that powers the computer (not a mouse's or a UPS's).
    pub fn system_battery(&self) -> bool {
        self.kind == "Battery" && self.scope != "Device"
    }
    pub fn info(&self) -> BatteryInfo {
        // shortcut: a driver without a technology file counts as "Unknown" (a valid value), not as unreadable.
        let chemistry = if self.technology.is_empty() { "Unknown".into() } else { self.technology.clone() };
        BatteryInfo { id: self.name.clone(), chemistry, design: self.design, full: self.full, ..Default::default() }
    }
}

fn num(c: &Ctx, dir: &str, f: &str) -> Option<u64> {
    c.read(&format!("{dir}/{f}")).trim().parse().ok()
}

pub fn supplies(c: &Ctx) -> Vec<Supply> {
    let mut names: Vec<String> = std::fs::read_dir(c.path(DIR)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
        .into_iter()
        .map(|n| {
            let d = format!("{DIR}/{n}");
            let mwh = |e: &str, ch: &str| {
                num(c, &d, e).map(|uwh| uwh / 1000).or_else(|| Some(num(c, &d, ch)? * num(c, &d, "voltage_min_design")? / 1_000_000_000))
            };
            Supply {
                kind: c.read(&format!("{d}/type")),
                scope: c.read(&format!("{d}/scope")),
                // `present` is optional in the ABI: a battery without it is there.
                present: num(c, &d, "present") != Some(0),
                online: num(c, &d, "online").is_some_and(|o| o > 0),
                status: c.read(&format!("{d}/status")),
                capacity: num(c, &d, "capacity"),
                design: mwh("energy_full_design", "charge_full_design"),
                full: mwh("energy_full", "charge_full"),
                technology: c.read(&format!("{d}/technology")),
                end_threshold: num(c, &d, "charge_control_end_threshold"),
                name: n,
            }
        })
        .collect()
}

fn present(all: &[Supply]) -> Vec<&Supply> {
    all.iter().filter(|s| s.system_battery() && s.present).collect()
}

fn ev(all: &[Supply]) -> Value {
    json!(all.iter().map(|s| json!({"name": s.name, "type": s.kind, "scope": s.scope, "present": s.present, "online": s.online, "status": s.status,
        "capacity": s.capacity, "design_mwh": s.design, "full_mwh": s.full, "technology": s.technology, "end_threshold": s.end_threshold})).collect::<Vec<_>>())
}

fn device(c: &mut Ctx) -> Vec<Finding> {
    let all = supplies(c);
    let chassis: Option<u32> = c.read("/sys/class/dmi/id/chassis_type").trim().parse().ok();
    let portable = chassis.is_some_and(|t| PORTABLE.contains(&t));
    let v = json!({"supplies": ev(&all), "chassis_type": chassis});
    c.bad = v.clone();
    let l = Layer::Local;
    vec![if !present(&all).is_empty() {
        Finding::ok("battery.device", l, "The computer finds its battery.", v)
    } else if portable || all.iter().any(Supply::system_battery) {
        Finding::bad("battery.not_found", l, "The computer can't find the laptop's battery.", v)
    } else {
        Finding::bad("battery.none", l, "This computer has no battery.", v)
    }]
}

/// Why the battery's values can't be right (Windows' judgement plus a charge level above 100%), empty when plausible.
pub fn unreadable(b: &Supply) -> Vec<&'static str> {
    let mut why = winlogic::implausible(&b.info());
    if b.capacity.is_some_and(|p| p > 100) {
        why.push("charge level above 100%");
    }
    why
}

fn health(c: &mut Ctx) -> Vec<Finding> {
    let all = supplies(c);
    let bats = present(&all);
    let why: Vec<&str> = bats.iter().flat_map(|b| unreadable(b)).collect();
    let worst = bats.iter().filter_map(|b| b.info().health_pct()).min();
    let mut v = json!({"batteries": ev(&bats.iter().map(|b| (*b).clone()).collect::<Vec<_>>()), "health_pct": worst});
    let l = Layer::Local;
    let f = if !why.is_empty() {
        v["why"] = json!(why);
        Finding::bad("battery.unreadable", l, "The computer can't read the battery properly: the values it reports can't be right.", v.clone())
    } else if let Some(h) = worst.filter(|h| *h < winlogic::WORN_PCT) {
        Finding::bad("battery.worn", l, &format!("The battery holds only {h}% of the charge it held when new."), v.clone())
    } else {
        Finding::ok("battery.health", l, "The battery reports sensible values and holds most of its original charge.", v.clone())
    };
    c.bad = v;
    vec![f]
}

/// Plugged in, not charging and below half: a fault. Higher up, or at a charge limit the user set: reported only.
pub fn not_charging(b: &Supply, ac: bool) -> Option<bool> {
    let stalled = ac && matches!(b.status.as_str(), "Discharging" | "Not charging");
    let pct = b.capacity?;
    stalled.then_some(pct < NOT_CHARGING_BELOW && b.end_threshold.is_none_or(|t| pct + 5 < t))
}

fn charging(c: &mut Ctx) -> Vec<Finding> {
    let all = supplies(c);
    let ac = all.iter().any(|s| matches!(s.kind.as_str(), "Mains" | "USB" | "Wireless") && s.online);
    let v = json!({"ac_online": ac, "supplies": ev(&all)});
    c.bad = v.clone();
    let l = Layer::Local;
    let bats = present(&all);
    match bats.iter().find_map(|b| not_charging(b, ac).map(|bad| (b, bad))) {
        Some((b, true)) => vec![Finding::bad("battery.not_charging", l, &format!("The laptop is plugged in, but the battery is not charging (at {}%).", b.capacity.unwrap_or(0)), v)],
        Some((b, false)) => vec![Finding::ok(
            "battery.charge_limit",
            l,
            &format!("Plugged in and not charging at {}%: probably a battery-care setting that stops charging early (left as it is).", b.capacity.unwrap_or(0)),
            v,
        )],
        None => vec![Finding::ok("battery.charging", l, "The battery charges normally.", v)],
    }
}

/// Power saver on while the battery is not low (power-profiles-daemon; GNOME switches it on by itself only when low).
fn saver(c: &mut Ctx) -> Vec<Finding> {
    let profile = c.run(&["powerprofilesctl", "get"]).ok().map(|s| s.trim().to_string());
    let all = supplies(c);
    let level = present(&all).iter().filter_map(|b| b.capacity).min();
    let v = json!({"profile": profile, "battery_pct": level});
    c.bad = v.clone();
    if profile.as_deref() == Some("power-saver") && level.is_some_and(|p| p > 20) {
        vec![Finding::bad("battery.saver_on", Layer::Local, "Power saver is on although the battery is not low.", v)]
    } else {
        vec![Finding::ok("battery.saver", Layer::Local, "Power saver is off, or on only because the battery is low.", v)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::tests::Fake;

    fn laptop(f: &Fake, status: &str, cap: &str, full: &str) {
        let b = "/sys/class/power_supply/BAT0";
        f.file(&format!("{b}/type"), "Battery\n").file(&format!("{b}/present"), "1\n").file(&format!("{b}/status"), status);
        f.file(&format!("{b}/capacity"), cap).file(&format!("{b}/energy_full_design"), "57000000\n").file(&format!("{b}/energy_full"), full);
        f.file(&format!("{b}/technology"), "Li-ion\n").file(&format!("{b}/scope"), "Unknown\n");
        f.file("/sys/class/power_supply/AC/type", "Mains\n").file("/sys/class/power_supply/AC/online", "1\n");
        f.file("/sys/class/dmi/id/chassis_type", "10\n");
    }

    #[test]
    fn a_desktop_board_has_no_battery() {
        // The Jetson: two USB-C supplies, no DMI chassis type.
        let f = Fake::new("bat-none");
        f.file("/sys/class/power_supply/ucsi-source-psy-1-00081/type", "USB\n").file("/sys/class/power_supply/ucsi-source-psy-1-00081/online", "0\n");
        f.file("/sys/class/power_supply/ucsi-source-psy-1-00082/type", "USB\n").file("/sys/class/power_supply/ucsi-source-psy-1-00082/online", "1\n");
        let mut c = f.ctx();
        assert_eq!(device(&mut c)[0].id, "battery.none");
        assert_eq!(quick(&mut c).len(), 1, "nothing else is judged without a battery");
        f.file("/sys/class/dmi/id/chassis_type", "9\n");
        assert_eq!(device(&mut c)[0].id, "battery.not_found", "a laptop without its battery");
    }

    #[test]
    fn health_wear_and_unreadable() {
        let f = Fake::new("bat-health");
        laptop(&f, "Charging\n", "80\n", "54000000\n");
        let mut c = f.ctx();
        assert_eq!(device(&mut c)[0].id, "battery.device");
        assert_eq!(health(&mut c)[0].id, "battery.health");
        f.file("/sys/class/power_supply/BAT0/energy_full", "20000000\n");
        assert_eq!(health(&mut c)[0].id, "battery.worn");
        f.file("/sys/class/power_supply/BAT0/energy_full", "0\n");
        assert_eq!(health(&mut c)[0].id, "battery.unreadable");
        // charge_* in µAh with the design voltage: 4000 mAh × 11.4 V = 45600 mWh.
        let s = Supply { design: None, full: None, ..Default::default() };
        assert!(!unreadable(&s).is_empty());
        f.file("/sys/class/power_supply/BAT0/energy_full", "").file("/sys/class/power_supply/BAT0/energy_full_design", "");
        f.file("/sys/class/power_supply/BAT0/charge_full_design", "4000000\n").file("/sys/class/power_supply/BAT0/charge_full", "3800000\n");
        f.file("/sys/class/power_supply/BAT0/voltage_min_design", "11400000\n");
        let b = &supplies(&c)[1];
        assert_eq!((b.design, b.full), (Some(45600), Some(43320)));
        assert_eq!(health(&mut c)[0].id, "battery.health");
    }

    #[test]
    fn not_charging_and_charge_limits() {
        let b = |status: &str, cap: u64, t: Option<u64>| Supply { status: status.into(), capacity: Some(cap), end_threshold: t, ..Default::default() };
        assert_eq!(not_charging(&b("Not charging", 30, None), true), Some(true));
        assert_eq!(not_charging(&b("Not charging", 30, None), false), None, "on battery");
        assert_eq!(not_charging(&b("Not charging", 70, None), true), Some(false), "probably a charge limit");
        assert_eq!(not_charging(&b("Not charging", 40, Some(40)), true), Some(false), "the user's own limit");
        assert_eq!(not_charging(&b("Charging", 30, None), true), None);
        let f = Fake::new("bat-charge");
        laptop(&f, "Not charging\n", "30\n", "54000000\n");
        assert_eq!(charging(&mut f.ctx())[0].id, "battery.not_charging");
    }

    #[test]
    fn saver_on_with_a_charged_battery_is_set_back_to_balanced() {
        let f = Fake::new("bat-saver");
        laptop(&f, "Discharging\n", "80\n", "54000000\n");
        f.on("powerprofilesctl get", Ok("power-saver\n")).on("powerprofilesctl set balanced", Ok(""));
        let mut c = f.ctx();
        assert_eq!(saver(&mut c)[0].id, "battery.saver_on");
        let mut j = crate::journal::Journal::new("t", None);
        assert!(matches!((FIXES[0].run)(&mut c, &mut j), crate::engine::FixOutcome::Applied(_)));
        assert_eq!(j.entries.len(), 1);
        f.file("/sys/class/power_supply/BAT0/capacity", "15\n");
        assert_eq!(saver(&mut c)[0].id, "battery.saver", "low battery: GNOME's own power saver");
    }
}
