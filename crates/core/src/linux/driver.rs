//! Category "driver" on Linux: kernel drivers (modules) of the computer's devices. Sources, all machine-readable:
//! sysfs (`/sys/bus/pci/devices/*` and USB interfaces `/sys/bus/usb/devices/*:*`: `driver` link, `class`, `modalias`),
//! `modprobe -R <modalias>` (kmod: the module names an alias resolves to, blacklist not applied), `/sys/module/<m>` and
//! `modules.builtin` (loaded or built in), the modprobe.d blacklists (modprobe.d(5) directories, a same-named file in an
//! earlier directory shadows a later one), the modules wanted at startup (modules-load.d(5)), the kernel log of this
//! boot (`journalctl -k -b 0 -p warning -o cat`, last 2000 lines: "Unknown symbol" / "disagrees about version"), DKMS
//! (`dkms status`) and /lib/modules for kernel changes. PCI devices count when they are storage, network, display,
//! multimedia, USB controllers or wireless (bridges and system peripherals often have no driver on purpose); a USB
//! interface counts when a driver exists for it. Network devices are only reported (the internet repair owns them).
//!
//! Fixes: load a missing module (`modprobe`; undo `rmmod`, journaled only when it wasn't loaded before; a module that a
//! file Autoheal didn't write blocks is loaded only after the user says yes, and stays blocked at the next start),
//! remove a block from Autoheal's own `/etc/modprobe.d/autoheal-*.conf` (distro and admin files are never edited), and
//! ask the kernel to look for drivers again (PCI rescan + drivers_probe). Network, NVIDIA and Tegra modules (the Jetson's
//! WiFi, Ethernet, GPU and display) are never loaded or unloaded here.
//!
//! HOOK(ai-tier, online only): "a newer driver is available from the maker" needs the internet and the maker's site;
//! nothing is downloaded here (same hook as crates/core/src/win/driver.rs).

use super::{Ctx, fixes};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/linux/driver.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "driver_devices", description: "Checking the computer's devices have a working driver", run: devices },
    Probe { name: "driver_startup", description: "Checking the drivers set to load at startup are loaded", run: startup },
    Probe { name: "driver_errors", description: "Checking the system log for drivers that failed to load", run: load_errors },
    Probe { name: "driver_dkms", description: "Checking added drivers were built for this system version", run: dkms },
    Probe { name: "driver_recent", description: "Checking which drivers changed recently", run: recent },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "unblacklist_module", description: "Remove a block on a driver that Autoheal itself had set (undoable)", run: unblacklist_module },
    Fix { name: "load_module", description: "Load a missing driver (undoable; asks first when a setting blocks it)", run: load_module },
    Fix { name: "rescan_hardware", description: "Ask the computer to look for devices and their drivers again", run: rescan_hardware },
];

/// Quick check: devices, startup modules and the kernel log (DKMS is a slow shell script; kernel changes are info).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [devices(c), startup(c), load_errors(c)].concat()
}

/// Module name prefixes never loaded or unloaded: network (incl. the Jetson's rtl8822ce/rtl88x2ce, nvethernet) and the
/// NVIDIA/Tegra GPU and display stack.
const PROTECTED: &[&str] = &["rtl88", "rtw88", "rtw89", "r8168", "r8169", "nvethernet", "eqos", "nvgpu", "nvmap", "nvidia", "tegra", "host1x"];
const MODPROBE_D: &[&str] = &["/etc/modprobe.d", "/run/modprobe.d", "/usr/local/lib/modprobe.d", "/lib/modprobe.d", "/usr/lib/modprobe.d"];
const MODULES_LOAD_D: &[&str] = &["/etc/modules-load.d", "/run/modules-load.d", "/usr/local/lib/modules-load.d", "/usr/lib/modules-load.d", "/lib/modules-load.d"];
/// PCI class prefixes that need a driver: storage, network, display, multimedia, USB controller, wireless.
const PCI_NEEDS_DRIVER: &[&str] = &["0x01", "0x02", "0x03", "0x04", "0x0c03", "0x0d"];
const DAY: u64 = 86400;

pub fn protected(m: &str) -> bool {
    PROTECTED.iter().any(|p| m.starts_with(p))
}

/// Module names use `_` (modprobe accepts both).
fn norm(m: &str) -> String {
    m.trim().replace('-', "_")
}

/// A device without a bound driver.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Unbound {
    /// "pci" or "usb"
    pub bus: String,
    /// PCI slot (0000:01:00.0) or USB interface (1-3:1.0)
    pub id: String,
    pub class: String,
    pub name: String,
    /// What its modalias resolves to.
    pub modules: Vec<String>,
}

impl Unbound {
    pub fn network(&self) -> bool {
        self.bus == "pci" && (self.class.starts_with("0x02") || self.class.starts_with("0x0d"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Network,
    /// module, the file that blocks it
    Blacklisted(String, String),
    Missing(String),
    /// its module is loaded but did not take the device
    ProbeFailed(String),
    NoDriver,
}

/// What is wrong with an unbound device; None when it is fine without a driver.
pub fn classify(d: &Unbound, loaded: &dyn Fn(&str) -> bool, black: &[(String, String)]) -> Option<Verdict> {
    if d.network() {
        return Some(Verdict::Network);
    }
    if d.modules.is_empty() {
        return (d.bus == "pci").then_some(Verdict::NoDriver);
    }
    if let Some(m) = d.modules.iter().find(|m| loaded(m)) {
        return Some(Verdict::ProbeFailed(m.clone()));
    }
    let m = &d.modules[0];
    Some(match black.iter().find(|(b, _)| b == m) {
        Some((_, file)) => Verdict::Blacklisted(m.clone(), file.clone()),
        None => Verdict::Missing(m.clone()),
    })
}

fn release(c: &Ctx) -> String {
    c.read("/proc/sys/kernel/osrelease")
}

/// Loaded as a module, or built into the kernel (modules.builtin: `kernel/…/name.ko`).
fn loaded_fn(c: &Ctx) -> impl Fn(&str) -> bool + use<> {
    let builtin: Vec<String> = c
        .read(&format!("/lib/modules/{}/modules.builtin", release(c)))
        .lines()
        .filter_map(|l| Some(norm(l.rsplit('/').next()?.strip_suffix(".ko")?)))
        .collect();
    let root = c.path("/sys/module");
    move |m: &str| builtin.iter().any(|b| b == m) || root.join(m).exists()
}

/// `*.conf` files of config directories in precedence order; a name seen earlier shadows the same name later.
fn conf_files(c: &Ctx, dirs: &[&str]) -> Vec<String> {
    let mut seen: Vec<String> = vec![];
    let mut out = vec![];
    for d in dirs {
        let mut names: Vec<String> =
            std::fs::read_dir(c.path(d)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".conf")).collect();
        names.sort();
        for n in names {
            if !seen.contains(&n) {
                out.push(format!("{d}/{n}"));
                seen.push(n);
            }
        }
    }
    out
}

/// (module, file) for every `blacklist <module>` line.
/// shortcut: `modprobe.blacklist=` on the kernel command line is not read; add /proc/cmdline if it shows up in the field.
pub fn blacklist(c: &Ctx) -> Vec<(String, String)> {
    let mut v = vec![];
    for f in conf_files(c, MODPROBE_D) {
        for l in c.read(&f).lines() {
            if let ["blacklist", m] = l.split_whitespace().collect::<Vec<_>>()[..] {
                v.push((norm(m), f.clone()));
            }
        }
    }
    v
}

fn resolve(c: &mut Ctx, alias: &str) -> Vec<String> {
    if alias.is_empty() {
        return vec![];
    }
    c.run(&["modprobe", "-R", alias]).unwrap_or_default().lines().map(norm).filter(|m| !m.is_empty()).collect()
}

/// `lspci -mm -s <slot>`: `slot "Class" "Vendor" "Device" …` -> "Vendor Device".
pub fn lspci_name(out: &str) -> Option<String> {
    let f: Vec<&str> = out.lines().next()?.split('"').collect();
    Some(format!("{} {}", f.get(3)?, f.get(5)?))
}

pub fn unbound(c: &mut Ctx) -> Vec<Unbound> {
    let list = |c: &Ctx, d: &str| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(c.path(d)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    let mut out = vec![];
    for slot in list(c, "/sys/bus/pci/devices") {
        let d = format!("/sys/bus/pci/devices/{slot}");
        let class = c.read(&format!("{d}/class"));
        if c.path(&format!("{d}/driver")).exists() || !PCI_NEEDS_DRIVER.iter().any(|p| class.starts_with(p)) {
            continue;
        }
        let alias = c.read(&format!("{d}/modalias"));
        let modules = resolve(c, &alias);
        let name = c.run(&["lspci", "-mm", "-s", &slot]).ok().and_then(|o| lspci_name(&o)).unwrap_or_else(|| format!("PCI device {slot}"));
        out.push(Unbound { bus: "pci".into(), id: slot, class, name, modules });
    }
    for intf in list(c, "/sys/bus/usb/devices").into_iter().filter(|n| n.contains(':')) {
        let d = format!("/sys/bus/usb/devices/{intf}");
        if c.path(&format!("{d}/driver")).exists() {
            continue;
        }
        let alias = c.read(&format!("{d}/modalias"));
        let modules = resolve(c, &alias);
        if modules.is_empty() {
            continue; // vendor-specific interfaces without any driver are normal
        }
        let dev = intf.split(':').next().unwrap_or_default();
        let product = c.read(&format!("/sys/bus/usb/devices/{dev}/product"));
        let name = if product.is_empty() { format!("USB device {dev}") } else { product };
        out.push(Unbound { bus: "usb".into(), id: intf.clone(), class: c.read(&format!("{d}/bInterfaceClass")), name, modules });
    }
    out
}

fn bad_module(c: &mut Ctx, v: &Verdict, devices: Vec<Unbound>) {
    let (module, file) = match v {
        Verdict::Blacklisted(m, f) => (m.clone(), f.clone()),
        Verdict::Missing(m) | Verdict::ProbeFailed(m) => (m.clone(), String::new()),
        _ => (String::new(), String::new()),
    };
    c.bad = json!({"module": module, "blacklist_file": file, "devices": devices});
}

fn devices(c: &mut Ctx) -> Vec<Finding> {
    let all = unbound(c);
    let (loaded, black) = (loaded_fn(c), blacklist(c));
    let judged: Vec<(Unbound, Verdict)> = all.iter().filter_map(|d| Some((d.clone(), classify(d, &loaded, &black)?))).collect();
    let l = Layer::Local;
    // The first problem decides; the devices sharing its verdict go with it.
    let Some((_, v)) = judged.first().cloned() else {
        c.bad = Value::Null;
        return vec![Finding::ok("driver.devices", l, "Every device that needs a driver has one.", json!({"unbound": all}))];
    };
    let same: Vec<Unbound> = judged.iter().filter(|(_, x)| *x == v).map(|(d, _)| d.clone()).collect();
    let names = same.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ");
    bad_module(c, &v, same);
    let ev = c.bad.clone();
    vec![match v {
        Verdict::Network => Finding::bad("driver.network_problem", l, &format!("A network device has no working driver: {names}."), ev),
        Verdict::Blacklisted(m, f) => Finding::bad("driver.blacklisted", l, &format!("The driver \"{m}\" for {names} is blocked by the setting file {f}."), ev),
        Verdict::Missing(m) => Finding::bad("driver.module_missing", l, &format!("The driver \"{m}\" for {names} is not loaded."), ev),
        Verdict::ProbeFailed(m) => Finding::bad("driver.probe_failed", l, &format!("The driver \"{m}\" is loaded but did not take {names}."), ev),
        Verdict::NoDriver => Finding::bad("driver.no_driver", l, &format!("No driver is installed for {names}."), ev),
    }]
}

/// Modules named in modules-load.d (comments start with # or ;).
pub fn startup_modules(c: &Ctx) -> Vec<(String, String)> {
    let mut v = vec![];
    for f in conf_files(c, MODULES_LOAD_D) {
        for l in c.read(&f).lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(';')) {
            v.push((norm(l), f.clone()));
        }
    }
    v
}

fn startup(c: &mut Ctx) -> Vec<Finding> {
    let (loaded, black) = (loaded_fn(c), blacklist(c));
    let want = startup_modules(c);
    let l = Layer::Local;
    for (m, from) in want.iter().filter(|(m, _)| !loaded(m)) {
        let device = Unbound { bus: "startup".into(), id: from.clone(), name: format!("the startup list {from}"), modules: vec![m.clone()], ..Default::default() };
        if resolve(c, m).is_empty() {
            c.bad = json!({"modules": [m], "listed_in": from});
            return vec![Finding::bad("driver.load_failed", l, &format!("The driver \"{m}\" set to load at startup doesn't exist for this system version."), c.bad.clone())];
        }
        let v = match black.iter().find(|(b, _)| b == m) {
            Some((_, f)) => Verdict::Blacklisted(m.clone(), f.clone()),
            None => Verdict::Missing(m.clone()),
        };
        bad_module(c, &v, vec![device]);
        let ev = c.bad.clone();
        return vec![match v {
            Verdict::Blacklisted(_, f) => Finding::bad("driver.blacklisted", l, &format!("The driver \"{m}\" set to load at startup is blocked by the setting file {f}."), ev),
            _ => Finding::bad("driver.module_missing", l, &format!("The driver \"{m}\" set to load at startup is not loaded."), ev),
        }];
    }
    vec![Finding::ok("driver.startup", l, "Every driver set to load at startup is loaded.", json!({"modules": want.iter().map(|(m, _)| m).collect::<Vec<_>>()}))]
}

/// Modules the kernel refused this boot: `<module>: Unknown symbol …` or `<module>: disagrees about version of symbol …`.
pub fn refused_modules(log: &str) -> Vec<String> {
    let mut v: Vec<String> = log
        .lines()
        .filter_map(|l| {
            let (m, rest) = l.split_once(": ")?;
            (rest.starts_with("Unknown symbol ") || rest.starts_with("disagrees about version of symbol ")).then(|| norm(m))
        })
        .filter(|m| !m.contains(' '))
        .collect();
    v.dedup();
    v
}

fn load_errors(c: &mut Ctx) -> Vec<Finding> {
    let log = c.run(&["journalctl", "-k", "-b", "0", "-p", "warning", "-o", "cat", "--no-pager", "-q", "-n", "2000"]).unwrap_or_default();
    let loaded = loaded_fn(c);
    // A module that loaded fine later (after a fix or a retry) is not a problem any more.
    let failed: Vec<String> = refused_modules(&log).into_iter().filter(|m| !loaded(m)).collect();
    if failed.is_empty() {
        return vec![Finding::ok("driver.log", Layer::Local, "No driver failed to load since the computer started.", json!({}))];
    }
    c.bad = json!({"modules": failed});
    vec![Finding::bad("driver.load_failed", Layer::Local, &format!("The driver \"{}\" failed to load since the computer started.", failed.join("\", \"")), c.bad.clone())]
}

/// `dkms status` lines (dkms 3: `name/version, kernel, arch: status`; dkms 2: `name, version, kernel, arch: status`;
/// only `name/version: added` before any build): the modules not installed for `kernel`, with their state there.
pub fn dkms_broken(out: &str, kernel: &str) -> Vec<(String, String)> {
    let mut seen: Vec<(String, String)> = vec![];
    for l in out.lines() {
        let Some((left, status)) = l.rsplit_once(": ") else { continue };
        let f: Vec<&str> = left.split(", ").collect();
        let (name, k) = match f[..] {
            [nv, k, _] => (nv.split('/').next().unwrap_or(nv), Some(k)),
            [n, _, k, _] => (n, Some(k)),
            [nv] => (nv.split('/').next().unwrap_or(nv), None),
            _ => continue,
        };
        let state = if k == Some(kernel) { status.split_whitespace().next().unwrap_or("").to_string() } else { "not built".into() };
        match seen.iter_mut().find(|(n, _)| n == name) {
            Some(e) if state != "not built" => e.1 = state,
            Some(_) => {}
            None => seen.push((name.to_string(), state)),
        }
    }
    seen.into_iter().filter(|(_, s)| s != "installed").collect()
}

fn dkms(c: &mut Ctx) -> Vec<Finding> {
    let Ok(out) = c.run(&["dkms", "status"]) else {
        return vec![Finding::ok("driver.dkms", Layer::Local, "No added drivers to build (DKMS is not used).", json!({}))];
    };
    let kernel = release(c);
    let broken = dkms_broken(&out, &kernel);
    let v = json!({"kernel": kernel, "modules": broken.iter().map(|(n, s)| json!({"name": n, "state": s})).collect::<Vec<_>>()});
    if broken.is_empty() {
        vec![Finding::ok("driver.dkms", Layer::Local, "Every added driver is built for this system version.", v)]
    } else {
        c.bad = v.clone();
        let names = broken.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
        vec![Finding::bad("driver.dkms_failed", Layer::Local, &format!("The added driver {names} was not built for this system version ({kernel})."), v)]
    }
}

fn age_days(c: &Ctx, p: &str) -> Option<u64> {
    Some(std::fs::metadata(c.path(p)).ok()?.modified().ok()?.elapsed().ok()?.as_secs() / DAY)
}

/// Info only: other kernels installed (a newer one waits for a restart) and how recently this kernel's modules changed.
fn recent(c: &mut Ctx) -> Vec<Finding> {
    let running = release(c);
    let mut kernels: Vec<(u64, String)> = std::fs::read_dir(c.path("/lib/modules"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter_map(|k| Some((age_days(c, &format!("/lib/modules/{k}/modules.dep"))?, k)))
        .collect();
    kernels.sort();
    let changed = age_days(c, &format!("/lib/modules/{running}/modules.dep"));
    let newer = kernels.first().map(|(_, k)| k.clone()).filter(|k| *k != running);
    let v = json!({"running": running, "installed": kernels.iter().map(|(_, k)| k).collect::<Vec<_>>(), "newer_installed": newer, "modules_changed_days_ago": changed});
    let text = match (&newer, changed) {
        (Some(k), _) => format!("A newer system version ({k}) is installed and is used after the next restart."),
        (None, Some(d)) if d <= 14 => format!("Drivers changed {d} day(s) ago."),
        _ => "No driver changed in the last two weeks.".into(),
    };
    vec![Finding::ok("driver.recent_changes", Layer::Local, &text, v)]
}

fn devices_of(c: &Ctx) -> Vec<Unbound> {
    serde_json::from_value(c.bad["devices"].clone()).unwrap_or_default()
}

/// Autoheal's own blacklist files (nothing else is ever edited).
fn ours(file: &str) -> bool {
    file.starts_with("/etc/modprobe.d/autoheal-") && file.ends_with(".conf")
}

fn unblacklist_module(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (m, file) = (c.bad["module"].as_str().unwrap_or("").to_string(), c.bad["blacklist_file"].as_str().unwrap_or("").to_string());
    if m.is_empty() || file.is_empty() {
        return Skipped("No driver is blocked.".into());
    }
    if !ours(&file) {
        return Skipped(format!("The driver \"{m}\" is blocked by {file}, which Autoheal didn't write, so that file is left as it is."));
    }
    let line = format!("blacklist {m}");
    match fixes::comment_out(c, j, "unblacklist_module", &file, |l| l.split_whitespace().map(norm).collect::<Vec<_>>().join(" ") == line) {
        Ok(_) => Applied(format!("Removed Autoheal's own block on the driver \"{m}\".")),
        Err(e) => e,
    }
}

/// Loads the module the probe named. A block in a file Autoheal didn't write is somebody's choice: ask first, and load
/// for this session only (an explicit `modprobe <name>` ignores blacklists; the file still applies at the next start).
fn load_module(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (m, file) = (c.bad["module"].as_str().unwrap_or("").to_string(), c.bad["blacklist_file"].as_str().unwrap_or("").to_string());
    if m.is_empty() {
        return Skipped("No driver to load.".into());
    }
    if protected(&m) {
        return Skipped(format!("\"{m}\" is a network or graphics driver; Autoheal leaves those to the internet repair and to you."));
    }
    if loaded_fn(c)(&m) {
        return Skipped(format!("The driver \"{m}\" is already loaded."));
    }
    let what = devices_of(c).iter().map(|d| d.name.clone()).collect::<Vec<_>>().join(", ");
    if !file.is_empty() && !ours(&file) {
        const KIND: &str = "confirm_load_driver";
        let prompt = format!("The driver \"{m}\" for {what} is switched off on purpose by the setting file {file}. Load it anyway until the next restart?");
        if c.answers.get(KIND).is_some_and(|a| !crate::is_yes(a)) {
            let _ = crate::take_question(KIND);
            return Skipped(format!("You chose to keep the driver \"{m}\" switched off."));
        }
        if !crate::approved(c.answers.get(KIND), KIND, &prompt) {
            crate::ask(KIND, &prompt);
            return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
        }
    }
    // Only reached when it wasn't loaded: rmmod (this module only, not its dependencies) puts the old state back.
    if let Err(e) = j.record("load_module", Undo::Exec { cmds: vec![vec!["rmmod".into(), m.clone()]] }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    match c.run(&["modprobe", &m]) {
        Ok(_) => {
            c.sleep(1);
            let still = if file.is_empty() { String::new() } else { format!(" It is still switched off in {file} for the next start.") };
            Applied(format!("Loaded the driver \"{m}\".{still}"))
        }
        Err(e) => Failed(format!("Loading the driver \"{m}\" failed: {e}")),
    }
}

/// Nothing to undo: a rescan only finds hardware that is there, and drivers_probe binds a device to its own driver as at
/// startup.
fn rescan_hardware(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    if let Err(e) = std::fs::write(c.path("/sys/bus/pci/rescan"), "1") {
        return Failed(format!("Could not look for hardware again: {e}"));
    }
    for d in devices_of(c).iter().filter(|d| d.bus == "pci" || d.bus == "usb") {
        let _ = std::fs::write(c.path(&format!("/sys/bus/{}/drivers_probe", d.bus)), &d.id);
    }
    c.sleep(2);
    Applied("Asked the computer to look for the device's driver again.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::tests::Fake;

    fn pci(f: &Fake, slot: &str, class: &str, alias: &str) {
        f.file(&format!("/sys/bus/pci/devices/{slot}/class"), class).file(&format!("/sys/bus/pci/devices/{slot}/modalias"), alias);
    }

    fn base(f: &Fake) {
        f.file("/proc/sys/kernel/osrelease", "5.15.148-tegra\n");
        f.file("/lib/modules/5.15.148-tegra/modules.builtin", "kernel/drivers/hwmon/pwm-fan.ko\nkernel/fs/isofs/isofs.ko\n");
        // Bound devices (the Jetson's PCIe port and WiFi) are skipped.
        pci(f, "0001:00:00.0", "0x060400\n", "pci:v000010DEd0000229E");
        pci(f, "0001:01:00.0", "0x028000\n", "pci:v000010ECd0000C822");
        f.file("/sys/bus/pci/devices/0001:01:00.0/driver/bind", "");
        f.file("/sys/bus/usb/devices/1-3:1.0/driver/x", "").file("/sys/bus/usb/devices/1-3:1.0/modalias", "usb:v13D3p3549");
    }

    #[test]
    fn classifies_unbound_devices() {
        let d = |bus: &str, class: &str, m: &[&str]| Unbound { bus: bus.into(), class: class.into(), modules: m.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        let loaded = |m: &str| m == "snd_hda_intel";
        let black = vec![("nouveau".to_string(), "/etc/modprobe.d/denylist-nouveau.conf".to_string())];
        assert_eq!(classify(&d("pci", "0x028000", &["rtl88x2ce"]), &loaded, &black), Some(Verdict::Network));
        assert_eq!(classify(&d("pci", "0x030000", &["nouveau"]), &loaded, &black), Some(Verdict::Blacklisted("nouveau".into(), "/etc/modprobe.d/denylist-nouveau.conf".into())));
        assert_eq!(classify(&d("pci", "0x040300", &["snd_hda_intel"]), &loaded, &black), Some(Verdict::ProbeFailed("snd_hda_intel".into())));
        assert_eq!(classify(&d("usb", "0e", &["uvcvideo"]), &loaded, &black), Some(Verdict::Missing("uvcvideo".into())));
        assert_eq!(classify(&d("pci", "0x030000", &[]), &loaded, &black), Some(Verdict::NoDriver));
        assert!(protected("rtl8822ce") && protected("nvidia_drm") && protected("nvethernet") && !protected("cuse"));
        assert_eq!(lspci_name("01:00.0 \"Audio device\" \"Intel Corporation\" \"Cannon Lake PCH cAVS\" -r10 \"\" \"\"\n").as_deref(), Some("Intel Corporation Cannon Lake PCH cAVS"));
    }

    #[test]
    fn healthy_jetson_and_a_missing_camera_driver() {
        let f = Fake::new("drv-dev");
        base(&f);
        let mut c = f.ctx();
        assert_eq!(devices(&mut c)[0].id, "driver.devices");
        f.file("/sys/bus/usb/devices/1-2:1.0/modalias", "usb:v046Dp0825ic0Eisc01").file("/sys/bus/usb/devices/1-2:1.0/bInterfaceClass", "0e");
        f.file("/sys/bus/usb/devices/1-2/product", "Webcam C270");
        f.on("modprobe -R usb:v046Dp0825ic0Eisc01", Ok("uvcvideo\n"));
        let found = devices(&mut c);
        assert_eq!((found[0].id.as_str(), c.bad["module"].as_str()), ("driver.module_missing", Some("uvcvideo")));
        assert!(found[0].summary.contains("Webcam C270"));
        f.file("/etc/modprobe.d/blacklist-camera.conf", "# no cameras\nblacklist uvcvideo\n");
        assert_eq!(devices(&mut c)[0].id, "driver.blacklisted");
        f.file("/sys/module/uvcvideo/refcnt", "0");
        assert_eq!(devices(&mut c)[0].id, "driver.probe_failed");
    }

    #[test]
    fn startup_modules_builtins_and_blacklists() {
        let f = Fake::new("drv-start");
        base(&f);
        f.file("/etc/modules-load.d/nv.conf", "nvmap\n\npwm-fan\n# x\n").file("/usr/lib/modules-load.d/nv.conf", "shadowed\n");
        f.file("/sys/module/nvmap/refcnt", "1");
        let mut c = f.ctx();
        assert_eq!(startup_modules(&c), vec![("nvmap".into(), "/etc/modules-load.d/nv.conf".into()), ("pwm_fan".into(), "/etc/modules-load.d/nv.conf".into())]);
        assert_eq!(startup(&mut c)[0].id, "driver.startup", "pwm-fan is built in");
        f.file("/etc/modules-load.d/lab-cuse.conf", "cuse\n").file("/etc/modprobe.d/lab-blacklist-cuse.conf", "blacklist cuse\n");
        f.on("modprobe -R cuse", Ok("cuse\n"));
        assert_eq!(startup(&mut c)[0].id, "driver.blacklisted");
        assert_eq!(c.bad["blacklist_file"], "/etc/modprobe.d/lab-blacklist-cuse.conf");
        f.on("modprobe -R cuse", Err("exit 1: modprobe: FATAL: Module cuse not found"));
        assert_eq!(startup(&mut c)[0].id, "driver.load_failed");
    }

    #[test]
    fn a_blocked_driver_is_loaded_only_after_a_yes_and_unloaded_on_undo() {
        let f = Fake::new("drv-load");
        base(&f);
        f.on("modprobe cuse", Ok(""));
        let mut c = f.ctx();
        c.bad = json!({"module": "cuse", "blacklist_file": "/etc/modprobe.d/lab-blacklist-cuse.conf", "devices": []});
        let mut j = Journal::new("t", None);
        assert!(matches!(unblacklist_module(&mut c, &mut j), Skipped(_)), "not Autoheal's file");
        c.answers.insert("confirm_load_driver".into(), "no".into());
        assert!(matches!(load_module(&mut c, &mut j), Skipped(s) if s.starts_with("You chose")));
        assert!(j.entries.is_empty() && !f.calls().contains(&"modprobe cuse".to_string()));
        // Not blocked: loaded straight away, rmmod journaled first.
        c.answers.clear();
        c.bad["blacklist_file"] = json!("");
        assert!(matches!(load_module(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![vec!["rmmod".into(), "cuse".into()]] });
        f.file("/sys/module/cuse/refcnt", "0");
        assert!(matches!(load_module(&mut c, &mut j), Skipped(_)), "already loaded: no rmmod journaled");
        c.bad["module"] = json!("rtl8822ce");
        assert!(matches!(load_module(&mut c, &mut j), Skipped(_)), "the WiFi driver is never touched");
        assert_eq!(j.entries.len(), 1);
    }

    #[test]
    fn autoheal_s_own_block_is_commented_out_with_a_backup() {
        let f = Fake::new("drv-unbl");
        f.file("/etc/modprobe.d/autoheal-blacklist.conf", "blacklist uvcvideo\nblacklist other\n");
        let mut c = f.ctx();
        c.bad = json!({"module": "uvcvideo", "blacklist_file": "/etc/modprobe.d/autoheal-blacklist.conf"});
        let mut j = Journal::new("t", None);
        assert!(matches!(unblacklist_module(&mut c, &mut j), Applied(_)));
        assert!(matches!(j.entries[0].undo, Undo::File { .. }));
        assert_eq!(blacklist(&c), vec![("other".into(), "/etc/modprobe.d/autoheal-blacklist.conf".into())]);
    }

    #[test]
    fn kernel_log_and_dkms() {
        let log = "usbcore: registered new interface driver btusb\nwl: Unknown symbol cfg80211_scan_done (err -2)\nwl: Unknown symbol x (err -2)\nnv-x: disagrees about version of symbol y\nfoo bar: Unknown symbol z\n";
        assert_eq!(refused_modules(log), ["wl", "nv_x"]);
        let f = Fake::new("drv-log");
        base(&f);
        f.on("journalctl -k -b 0 -p warning -o cat --no-pager -q -n 2000", Ok(log));
        f.file("/sys/module/wl/refcnt", "0");
        let mut c = f.ctx();
        assert_eq!(load_errors(&mut c)[0].id, "driver.load_failed");
        assert_eq!(c.bad["modules"], json!(["nv_x"]), "wl loaded later");
        let k = "6.5.0-35-generic";
        let s3 = "nvidia/535.171.04, 6.5.0-28-generic, x86_64: installed\nnvidia/535.171.04, 6.5.0-35-generic, x86_64: built\nv4l2loopback/0.12.7: added\nzfs/2.2.0, 6.5.0-35-generic, x86_64: installed (WARNING! Diff between built and installed module!)\n";
        assert_eq!(dkms_broken(s3, k), vec![("nvidia".to_string(), "built".to_string()), ("v4l2loopback".to_string(), "not built".to_string())]);
        assert_eq!(dkms_broken("bcmwl, 6.30.223.271, 6.5.0-35-generic, x86_64: installed\nold, 1.0, 6.5.0-28-generic, x86_64: installed\n", k), vec![("old".to_string(), "not built".to_string())]);
    }
}
